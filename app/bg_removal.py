"""Local background removal with BiRefNet-V2-DIS5K.

BiRefNet-V2 is MIT licensed (with a DINOv3-licensed backbone). The pinned
weights are downloaded locally on first use and never bundled in the
distributable ZIP.

Inference runs in a small helper subprocess (``app/bg_v2_runner.py``) that
reuses the worker virtualenv's PyTorch but loads the newer transformers /
timm / huggingface_hub / einops packages from ``<venv>/bg-v2-deps``. That keeps
StableMaterials' pinned diffusers stack untouched.
"""

from __future__ import annotations

import json
import os
import subprocess
import sys
import tempfile
import threading
import time
import traceback
from io import BytesIO
from pathlib import Path
from typing import Any

from PIL import Image

from .config import (
    BG_MAX_SIDE,
    BG_MODEL_DIR,
    BG_MODEL_LICENSE_NAME,
    BG_MODEL_LICENSE_URL,
    BG_MODEL_REPO_ID,
    BG_MODEL_REVISION,
    BG_V2_DEPS_DIR,
    MAX_BG_UPLOAD_BYTES,
)

BG_MODEL_NAME = "BiRefNet-V2-DIS5K"
MODEL_REQUIRED_FILES = (
    "config.json",
    "modeling_birefnet_v2.py",
    "blocks_birefnet_v2.py",
    "configuration_birefnet_v2.py",
    "preprocessor_config.json",
    "model.safetensors",
)
MODEL_DOWNLOAD_PATTERNS = list(MODEL_REQUIRED_FILES) + [
    "LICENSE",
    "LICENSE-DINOv3.md",
    "requirements.txt",
]
_V2_REQUIRED_PACKAGES = ("transformers", "timm", "huggingface_hub", "einops", "tokenizers")

_download_lock = threading.Lock()
_download_state: dict[str, Any] = {
    "state": "idle",  # idle | downloading | done | error
    "error": None,
    "source": None,
}


class BgModelMissingError(RuntimeError):
    pass


class _HelperCrashed(RuntimeError):
    pass


def model_present(model_dir: Path = BG_MODEL_DIR) -> bool:
    for rel in MODEL_REQUIRED_FILES:
        path = Path(model_dir) / rel
        if not path.is_file() or path.stat().st_size <= 0:
            return False
    return True


def deps_present(deps_dir: Path = BG_V2_DEPS_DIR) -> bool:
    base = Path(deps_dir)
    if not base.is_dir():
        return False
    return all((base / name).exists() for name in _V2_REQUIRED_PACKAGES)


def download_state() -> dict[str, Any]:
    with _download_lock:
        return dict(_download_state)


def download_bi_refnet_model(
    force: bool = False, model_dir: Path | None = None
) -> Path:
    """Download the pinned BiRefNet-V2-DIS5K files and return the model dir."""
    target = Path(model_dir or BG_MODEL_DIR)
    with _download_lock:
        if model_present(target) and not force:
            _download_state.update(state="done", error=None, source="huggingface")
            return target
        _download_state.update(state="downloading", error=None, source="huggingface")

    try:
        os.environ.setdefault("HF_HUB_DISABLE_TELEMETRY", "1")
        from huggingface_hub import snapshot_download

        target.mkdir(parents=True, exist_ok=True)
        kwargs: dict[str, Any] = {
            "repo_id": BG_MODEL_REPO_ID,
            "revision": BG_MODEL_REVISION,
            "local_dir": str(target),
            "allow_patterns": list(MODEL_DOWNLOAD_PATTERNS),
            "max_workers": 4,
        }
        if force:
            kwargs["force_download"] = True
        snapshot_download(**kwargs)
        if not model_present(target):
            raise RuntimeError("download finished but required BiRefNet-V2 model files are missing")
        with _download_lock:
            _download_state.update(state="done", error=None, source="huggingface")
        return target
    except Exception as exc:  # noqa: BLE001 - surfaced in status/CLI
        with _download_lock:
            _download_state.update(state="error", error=str(exc)[:900])
        raise


def flatten_rgb(image: Image.Image) -> Image.Image:
    """Return an opaque RGB copy, compositing transparency onto white."""
    image.load()
    if image.mode in ("RGBA", "LA") or "transparency" in image.info:
        rgba = image.convert("RGBA")
        white = Image.new("RGBA", rgba.size, (255, 255, 255, 255))
        white.alpha_composite(rgba)
        return white.convert("RGB")
    return image.convert("RGB")


def apply_mask_alpha(rgb_image: Image.Image, mask: Image.Image) -> Image.Image:
    """Return RGBA with the RGB kept and alpha taken from a grayscale mask."""
    out = rgb_image.convert("RGB").convert("RGBA")
    mask_l = mask.convert("L")
    if mask_l.size != out.size:
        mask_l = mask_l.resize(out.size, Image.Resampling.LANCZOS)
    out.putalpha(mask_l)
    return out


class BiRefNetEngine:
    """Lazily loads BiRefNet-V2-DIS5K in a helper process and removes backgrounds."""

    def __init__(
        self,
        model_dir: Path = BG_MODEL_DIR,
        gpu_lock: Any = None,
        deps_dir: Path = BG_V2_DEPS_DIR,
    ) -> None:
        import torch

        self.model_dir = Path(model_dir)
        self.deps_dir = Path(deps_dir)
        self.runner_path = Path(__file__).resolve().with_name("bg_v2_runner.py")
        self.device = "cuda" if torch.cuda.is_available() else "cpu"
        self._dtype = "bfloat16" if self.device == "cuda" else "float32"
        self.gpu_lock = gpu_lock if gpu_lock is not None else threading.RLock()
        self._lock = threading.RLock()
        self._load_thread: threading.Thread | None = None
        self._loaded = False
        self._proc: subprocess.Popen | None = None
        self._request_id = 0
        self.state = "idle"  # idle | loading | error
        self.error: str | None = None

    # ------------------------------------------------------------------ status

    def _device_info(self) -> dict[str, Any]:
        import torch

        info: dict[str, Any] = {"device": self.device, "dtype": self._dtype}
        if self.device == "cuda":
            try:
                info["gpu_name"] = torch.cuda.get_device_name(0)
                free, total = torch.cuda.mem_get_info(0)
                info["vram_free_gb"] = round(free / (1024**3), 2)
                info["vram_total_gb"] = round(total / (1024**3), 2)
            except Exception as exc:  # pragma: no cover - driver dependent
                info["gpu_error"] = str(exc)
        return info

    def _helper_alive(self) -> bool:
        return self._proc is not None and self._proc.poll() is None

    def status(self) -> dict[str, Any]:
        present = model_present(self.model_dir)
        deps_ready = deps_present(self.deps_dir)
        dl = download_state()
        with self._lock:
            loaded = self._loaded and self._helper_alive()
            load_state = self.state
            load_error = self.error
            loading = bool(self._load_thread and self._load_thread.is_alive())
        if loaded:
            state = "ready"
        elif dl["state"] == "downloading":
            state = "downloading"
        elif dl["state"] == "error":
            state = "error"
        elif loading or load_state == "loading":
            state = "loading"
        elif load_state == "error":
            state = "error"
        elif not present:
            state = "missing"
        else:
            state = "idle"
        error = load_error or dl.get("error")
        if state == "error" and not error and not deps_ready:
            error = (
                "BiRefNet-V2 dependencies are not installed yet. Restart CrummyMaterials "
                "or run install.ps1 to finish dependency setup."
            )
        return {
            "tool": "background-removal",
            "model": BG_MODEL_NAME,
            "model_dir": str(self.model_dir),
            "model_present": present,
            "deps_present": deps_ready,
            "loaded": loaded,
            "state": state,
            "error": error,
            "download": dl,
            "license": BG_MODEL_LICENSE_NAME,
            "license_url": BG_MODEL_LICENSE_URL,
            "repo_id": BG_MODEL_REPO_ID,
            "revision": BG_MODEL_REVISION,
            **self._device_info(),
        }

    # ------------------------------------------------------------ helper procs

    def _helper_env(self) -> dict[str, str]:
        env = os.environ.copy()
        existing = env.get("PYTHONPATH")
        env["PYTHONPATH"] = (
            str(self.deps_dir) + (os.pathsep + existing if existing else "")
        )
        env["HF_HUB_DISABLE_TELEMETRY"] = "1"
        env["PYTHONUNBUFFERED"] = "1"
        env["PYTHONIOENCODING"] = "utf-8"
        return env

    def _start_helper(self) -> None:
        if self._helper_alive():
            return
        if not deps_present(self.deps_dir):
            raise RuntimeError(
                "BiRefNet-V2 dependencies are missing from "
                f"{self.deps_dir}. Restart CrummyMaterials or run install.ps1 "
                "to finish dependency setup."
            )
        if not self.runner_path.is_file():
            raise RuntimeError(f"BiRefNet-V2 helper script is missing: {self.runner_path}")
        creationflags = 0
        if os.name == "nt":
            creationflags = getattr(subprocess, "CREATE_NO_WINDOW", 0)
        proc = subprocess.Popen(
            [sys.executable, str(self.runner_path)],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=None,
            text=True,
            encoding="utf-8",
            bufsize=1,
            env=self._helper_env(),
            cwd=str(Path(__file__).resolve().parent.parent),
            creationflags=creationflags,
        )
        line = proc.stdout.readline() if proc.stdout is not None else ""
        event: dict[str, Any] = {}
        if line:
            try:
                event = json.loads(line)
            except Exception:
                event = {}
        if event.get("event") != "ready":
            error = event.get("error") or (
                f"BiRefNet-V2 helper exited during startup (code {proc.poll()})."
            )
            try:
                proc.kill()
            except Exception:
                pass
            raise RuntimeError(str(error))
        self._proc = proc

    def _stop_helper(self) -> None:
        proc = self._proc
        self._proc = None
        if proc is None:
            return
        try:
            if proc.stdin is not None:
                proc.stdin.close()
        except Exception:
            pass
        try:
            proc.wait(timeout=2)
        except Exception:
            try:
                proc.kill()
            except Exception:
                pass

    def _helper_request(self, payload: dict[str, Any]) -> dict[str, Any]:
        proc = self._proc
        if proc is None or proc.poll() is not None or proc.stdin is None or proc.stdout is None:
            raise _HelperCrashed("BiRefNet-V2 helper is not running.")
        self._request_id += 1
        request_id = f"bg{self._request_id}"
        message = {"id": request_id, **payload}
        try:
            proc.stdin.write(
                json.dumps(message, ensure_ascii=False, separators=(",", ":")) + "\n"
            )
            proc.stdin.flush()
        except Exception as exc:
            raise _HelperCrashed(f"BiRefNet-V2 helper input closed: {exc}") from exc
        while True:
            try:
                line = proc.stdout.readline()
            except Exception as exc:
                raise _HelperCrashed(f"BiRefNet-V2 helper output failed: {exc}") from exc
            if not line:
                try:
                    code = proc.wait(timeout=2)
                except Exception:
                    code = proc.poll()
                raise _HelperCrashed(
                    f"BiRefNet-V2 helper stopped unexpectedly (exit code {code})."
                )
            line = line.strip()
            if not line:
                continue
            try:
                reply = json.loads(line)
            except Exception:
                continue
            if reply.get("id") != request_id:
                continue
            if reply.get("ok"):
                result = reply.get("result")
                return result if isinstance(result, dict) else {}
            raise RuntimeError(str(reply.get("error") or "BiRefNet-V2 inference failed."))

    # ------------------------------------------------------------- load/unload

    def start_load(self) -> dict[str, Any]:
        if not model_present(self.model_dir):
            raise BgModelMissingError(
                f"{BG_MODEL_NAME} model is not downloaded yet. Download it first."
            )
        with self._lock:
            if self._loaded and self._helper_alive():
                return self.status()
            if self._load_thread and self._load_thread.is_alive():
                return self.status()
            self.state = "loading"
            self.error = None
            self._load_thread = threading.Thread(
                target=self._load_worker, name="birefnet-v2-loader", daemon=True
            )
            self._load_thread.start()
        return self.status()

    def _load_worker(self) -> None:
        try:
            self._load_sync()
        except Exception:  # noqa: BLE001 - kept on engine status
            traceback.print_exc()

    def _load_sync(self) -> None:
        with self._lock:
            if self._loaded and self._helper_alive():
                return
            self.state = "loading"
            self.error = None
        try:
            with self.gpu_lock:
                if not model_present(self.model_dir):
                    raise BgModelMissingError(f"{BG_MODEL_NAME} model files are missing.")
                self._start_helper()
                result = self._helper_request(
                    {"op": "load", "model_dir": str(self.model_dir)}
                )
                self._dtype = str(result.get("dtype") or self._dtype)
                with self._lock:
                    self._loaded = True
                    self.state = "ready"
                    self.error = None
        except Exception as exc:  # noqa: BLE001 - surfaced through status/API
            self._stop_helper()
            with self._lock:
                self._loaded = False
                self.state = "error"
                self.error = str(exc)[:900]
            raise

    def _ensure_loaded(self) -> None:
        if not model_present(self.model_dir):
            raise BgModelMissingError(
                f"{BG_MODEL_NAME} model is not downloaded yet. Download it first."
            )
        with self._lock:
            if self._loaded and not self._helper_alive():
                self._loaded = False
                self.state = "idle"
                self.error = None
        self.start_load()
        thread = self._load_thread
        if thread is not None and thread is not threading.current_thread():
            thread.join()
        if not (self._loaded and self._helper_alive()):
            raise RuntimeError(self.error or f"{BG_MODEL_NAME} model could not be loaded.")

    def unload(self) -> None:
        with self._lock:
            self._loaded = False
            self.state = "idle"
            self.error = None
        self._stop_helper()

    # -------------------------------------------------------------- inference

    def remove_background_components(
        self, image: Image.Image
    ) -> tuple[Image.Image, Image.Image, float]:
        """Return (opaque RGB source, raw grayscale alpha mask, seconds)."""
        self._ensure_loaded()
        rgb = flatten_rgb(image)
        started = time.perf_counter()
        with tempfile.TemporaryDirectory(prefix="crummy-bg-") as tmp:
            input_path = Path(tmp) / "input.png"
            mask_path = Path(tmp) / "mask.png"
            rgb.save(input_path, format="PNG", optimize=False)
            with self.gpu_lock:
                try:
                    result = self._helper_request(
                        {
                            "op": "remove",
                            "input_path": str(input_path),
                            "mask_path": str(mask_path),
                        }
                    )
                except _HelperCrashed:
                    # Helper crashed: restart and reload once.
                    with self._lock:
                        self._loaded = False
                        self.state = "idle"
                        self.error = None
                    self._stop_helper()
                    self._load_sync()
                    result = self._helper_request(
                        {
                            "op": "remove",
                            "input_path": str(input_path),
                            "mask_path": str(mask_path),
                        }
                    )
            with Image.open(mask_path) as loaded_mask:
                loaded_mask.load()
                mask = loaded_mask.convert("L")
        elapsed = float(result.get("seconds") or (time.perf_counter() - started))
        if mask.size != rgb.size:
            mask = mask.resize(rgb.size, Image.Resampling.LANCZOS)
        try:
            import torch

            if torch.cuda.is_available():
                torch.cuda.empty_cache()
        except Exception:
            pass
        return rgb, mask, elapsed

    def remove_background(self, image: Image.Image) -> tuple[Image.Image, float]:
        """Return (RGBA cutout at original resolution, seconds)."""
        rgb, mask, elapsed = self.remove_background_components(image)
        return apply_mask_alpha(rgb, mask), elapsed


def start_download_and_load(engine: BiRefNetEngine) -> dict[str, Any]:
    """Kick off model download (or loading if present) in a background thread."""
    if model_present(engine.model_dir):
        try:
            engine.start_load()
        except BgModelMissingError:
            pass
        return engine.status()
    dl = download_state()
    if dl["state"] == "downloading":
        return engine.status()
    with _download_lock:
        _download_state.update(state="downloading", error=None, source=None)

    def worker() -> None:
        try:
            download_bi_refnet_model()
        except Exception:  # noqa: BLE001 - surfaced in download_state
            traceback.print_exc()
            return
        try:
            engine.start_load()
        except Exception:  # noqa: BLE001
            traceback.print_exc()

    threading.Thread(target=worker, name="birefnet-v2-downloader", daemon=True).start()
    return engine.status()


def decode_image_bytes(data: bytes) -> Image.Image:
    """Load and validate an uploaded image; raise ValueError with a user message."""
    if not data:
        raise ValueError("Upload an image first.")
    if len(data) > MAX_BG_UPLOAD_BYTES:
        raise ValueError("Image is too large (max 256 MB).")
    try:
        with Image.open(BytesIO(data)) as image:
            image.load()
            width, height = image.size
            if width < 1 or height < 1:
                raise ValueError("The image has no pixels.")
            if max(width, height) > BG_MAX_SIDE:
                raise ValueError(f"Image is too large (max {BG_MAX_SIDE} px per side).")
            return image.copy()
    except ValueError:
        raise
    except Exception as exc:  # noqa: BLE001 - invalid image bytes
        raise ValueError("Could not read that image. Upload a valid PNG, JPG, or WebP.") from exc
