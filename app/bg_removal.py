"""Local background removal with BRIA RMBG-2.0.

RMBG-2.0 is non-commercial (CC BY-NC 4.0) and the official Hugging Face repo is
gated. The downloader tries the official pinned revision first (using HF_TOKEN
if present), then a pinned community mirror of the same weights unless
CRUMMY_RMBG_SOURCE=official|mirror overrides the order. The weights are never
bundled in the distributable ZIP.
"""

from __future__ import annotations

import contextlib
import os
import threading
import time
import traceback
from io import BytesIO
from pathlib import Path
from typing import Any

from PIL import Image

from .config import (
    BG_MODEL_DIR,
    BG_MAX_SIDE,
    MAX_BG_UPLOAD_BYTES,
    RMBG_LICENSE_NAME,
    RMBG_LICENSE_URL,
    RMBG_MIRROR_REPO_ID,
    RMBG_MIRROR_REVISION,
    RMBG_REPO_ID,
    RMBG_REVISION,
)

MODEL_REQUIRED_FILES = (
    "config.json",
    "BiRefNet_config.py",
    "birefnet.py",
    "model.safetensors",
    "preprocessor_config.json",
)

_download_lock = threading.Lock()
_download_state: dict[str, Any] = {
    "state": "idle",  # idle | downloading | done | error
    "error": None,
    "source": None,
}


class RMBGModelMissingError(RuntimeError):
    pass


def model_present(model_dir: Path = BG_MODEL_DIR) -> bool:
    for rel in MODEL_REQUIRED_FILES:
        path = Path(model_dir) / rel
        if not path.is_file() or path.stat().st_size <= 0:
            return False
    return True


def download_state() -> dict[str, Any]:
    with _download_lock:
        return dict(_download_state)


def download_rmbg_model(force: bool = False, model_dir: Path | None = None) -> Path:
    """Download RMBG-2.0 files (one time) and return the model directory."""
    target = Path(model_dir or BG_MODEL_DIR)
    with _download_lock:
        if model_present(target) and not force:
            _download_state.update(state="done", error=None)
            return target
        _download_state.update(state="downloading", error=None, source=None)

    try:
        os.environ.setdefault("HF_HUB_DISABLE_TELEMETRY", "1")
        from huggingface_hub import snapshot_download

        target.mkdir(parents=True, exist_ok=True)
        source_pref = os.environ.get("CRUMMY_RMBG_SOURCE", "auto").strip().lower()
        token = (
            os.environ.get("HF_TOKEN")
            or os.environ.get("HUGGING_FACE_HUB_TOKEN")
            or os.environ.get("HUGGINGFACEHUB_API_TOKEN")
            or None
        )
        candidates: list[tuple[str, str, str, str | None]] = []
        if source_pref in ("auto", "official"):
            candidates.append(("official", RMBG_REPO_ID, RMBG_REVISION, token))
        if source_pref in ("auto", "mirror"):
            candidates.append(("mirror", RMBG_MIRROR_REPO_ID, RMBG_MIRROR_REVISION, None))
        if not candidates:
            raise ValueError("CRUMMY_RMBG_SOURCE must be auto, official or mirror.")

        errors: list[str] = []
        for label, repo_id, revision, use_token in candidates:
            try:
                snapshot_download(
                    repo_id=repo_id,
                    revision=revision,
                    local_dir=str(target),
                    local_dir_use_symlinks=False,
                    allow_patterns=list(MODEL_REQUIRED_FILES),
                    token=use_token,
                    resume_download=True,
                    max_workers=4,
                )
                if not model_present(target):
                    raise RuntimeError("download finished but required model files are missing")
                with _download_lock:
                    _download_state.update(state="done", error=None, source=label)
                return target
            except Exception as exc:  # noqa: BLE001 - try the next source
                errors.append(f"{label} ({repo_id}): {exc}")
        raise RuntimeError("; ".join(errors)[:900])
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


class RMBGEngine:
    """Lazily loads RMBG-2.0 and removes backgrounds on the local GPU."""

    def __init__(self, model_dir: Path = BG_MODEL_DIR, gpu_lock: Any = None) -> None:
        import torch

        self.model_dir = Path(model_dir)
        self.device = "cuda" if torch.cuda.is_available() else "cpu"
        self.gpu_lock = gpu_lock if gpu_lock is not None else threading.RLock()
        self._lock = threading.RLock()
        self._load_thread: threading.Thread | None = None
        self._model = None
        self._transform = None
        self.state = "idle"  # idle | loading | error
        self.error: str | None = None

    def _device_info(self) -> dict[str, Any]:
        info: dict[str, Any] = {"device": self.device}
        if self.device == "cuda":
            try:
                import torch

                info["gpu_name"] = torch.cuda.get_device_name(0)
                free, total = torch.cuda.mem_get_info(0)
                info["vram_free_gb"] = round(free / (1024**3), 2)
                info["vram_total_gb"] = round(total / (1024**3), 2)
            except Exception as exc:  # pragma: no cover - driver dependent
                info["gpu_error"] = str(exc)
        return info

    def status(self) -> dict[str, Any]:
        present = model_present(self.model_dir)
        dl = download_state()
        with self._lock:
            loaded = self._model is not None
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
        return {
            "tool": "background-removal",
            "model": "RMBG-2.0",
            "model_dir": str(self.model_dir),
            "model_present": present,
            "loaded": loaded,
            "state": state,
            "error": load_error or dl.get("error"),
            "download": dl,
            "license": RMBG_LICENSE_NAME,
            "license_url": RMBG_LICENSE_URL,
            "repo_id": RMBG_REPO_ID,
            "revision": RMBG_REVISION,
            **self._device_info(),
        }

    def start_load(self) -> dict[str, Any]:
        if not model_present(self.model_dir):
            raise RMBGModelMissingError(
                "RMBG-2.0 model is not downloaded yet. Download it first."
            )
        with self._lock:
            if self._model is not None:
                return self.status()
            if self._load_thread and self._load_thread.is_alive():
                return self.status()
            self.state = "loading"
            self.error = None
            self._load_thread = threading.Thread(
                target=self._load_worker, name="rmbg-loader", daemon=True
            )
            self._load_thread.start()
        return self.status()

    def _load_worker(self) -> None:
        try:
            self._load_sync()
        except Exception as exc:  # noqa: BLE001 - kept on engine status
            traceback.print_exc()

    def _load_sync(self) -> None:
        with self._lock:
            if self._model is not None:
                return
            self.state = "loading"
            self.error = None
        try:
            with self.gpu_lock:
                import torch
                from transformers import AutoModelForImageSegmentation
                from torchvision import transforms

                if not model_present(self.model_dir):
                    raise RMBGModelMissingError("RMBG-2.0 model files are missing.")
                model = AutoModelForImageSegmentation.from_pretrained(
                    str(self.model_dir),
                    trust_remote_code=True,
                    local_files_only=True,
                )
                model.eval()
                if self.device == "cuda":
                    model = model.half().to(self.device)
                else:
                    model = model.float().to(self.device)
                transform = transforms.Compose(
                    [
                        transforms.Resize((1024, 1024)),
                        transforms.ToTensor(),
                        transforms.Normalize(
                            [0.485, 0.456, 0.406], [0.229, 0.224, 0.225]
                        ),
                    ]
                )
                with self._lock:
                    self._model = model
                    self._transform = transform
                    self.state = "ready"
                    self.error = None
                if torch.cuda.is_available():
                    torch.cuda.empty_cache()
        except Exception as exc:  # noqa: BLE001 - surfaced through status/API
            with self._lock:
                self.state = "error"
                self.error = str(exc)[:900]
            raise

    def _ensure_loaded(self) -> None:
        if not model_present(self.model_dir):
            raise RMBGModelMissingError(
                "RMBG-2.0 model is not downloaded yet. Download it first."
            )
        self.start_load()
        thread = self._load_thread
        if thread is not None and thread is not threading.current_thread():
            thread.join()
        if self._model is None:
            raise RuntimeError(self.error or "RMBG-2.0 model could not be loaded.")

    def remove_background_components(
        self, image: Image.Image
    ) -> tuple[Image.Image, Image.Image, float]:
        """Return (opaque RGB source, raw grayscale alpha mask, seconds)."""
        self._ensure_loaded()
        import torch
        from torchvision.transforms import functional as TF

        rgb = flatten_rgb(image)
        started = time.perf_counter()
        assert self._model is not None and self._transform is not None
        with self.gpu_lock:
            tensor = self._transform(rgb).unsqueeze(0).to(self.device)
            if self.device == "cuda":
                tensor = tensor.half()
            with torch.inference_mode():
                preds = self._model(tensor)
                pred = preds[-1].sigmoid().cpu()[0, 0]
            mask = TF.to_pil_image(pred.clamp(0.0, 1.0))
            mask = mask.resize(rgb.size, Image.Resampling.LANCZOS)
        elapsed = time.perf_counter() - started
        if torch.cuda.is_available():
            torch.cuda.empty_cache()
        return rgb, mask, elapsed

    def remove_background(self, image: Image.Image) -> tuple[Image.Image, float]:
        """Return (RGBA cutout at original resolution, seconds)."""
        rgb, mask, elapsed = self.remove_background_components(image)
        return apply_mask_alpha(rgb, mask), elapsed


def start_download_and_load(engine: RMBGEngine) -> dict[str, Any]:
    """Kick off model download (or loading if present) in a background thread."""
    if model_present(engine.model_dir):
        try:
            engine.start_load()
        except RMBGModelMissingError:
            pass
        return engine.status()
    dl = download_state()
    if dl["state"] == "downloading":
        return engine.status()
    with _download_lock:
        _download_state.update(state="downloading", error=None, source=None)

    def worker() -> None:
        try:
            download_rmbg_model()
        except Exception:  # noqa: BLE001 - surfaced in download_state
            traceback.print_exc()
            return
        try:
            engine.start_load()
        except Exception:  # noqa: BLE001
            traceback.print_exc()

    threading.Thread(target=worker, name="rmbg-downloader", daemon=True).start()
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
