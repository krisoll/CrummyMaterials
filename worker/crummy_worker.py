"""CrummyMaterials GPU worker: newline-delimited JSON protocol over stdio.

The Rust server owns the HTTP API, job store, palette engine, Background
Remover store, archives and desktop shell. This process keeps the heavy model
inference (StableMaterials via diffusers, RMBG-2.0 via transformers) in the
existing Python code under ``app/`` so quality and standard/LCM behavior stay
identical. It is also the worker embedded inside the Rust executable.
"""

from __future__ import annotations

import json
import os
import shutil
import sys
import threading
import time
import traceback
from pathlib import Path

# Reserve fd 1 for protocol frames; redirect any library print()/tqdm output
# to stderr so it can never corrupt JSON lines.
_proto_fd = os.dup(1)
os.dup2(2, 1)
_proto = os.fdopen(_proto_fd, "w", encoding="utf-8", buffering=1, newline="\n")
_write_lock = threading.Lock()


def send(payload: dict) -> None:
    line = json.dumps(payload, ensure_ascii=False, separators=(",", ":"))
    with _write_lock:
        try:
            _proto.write(line + "\n")
            _proto.flush()
        except Exception:
            pass


def progress(request_id: str, phase: str, value: float) -> None:
    send(
        {
            "event": "progress",
            "request_id": request_id,
            "phase": phase,
            "progress": round(min(1.0, max(0.0, float(value))), 4),
        }
    )


_here = Path(__file__).resolve().parent
for candidate in (_here, _here.parent):
    text = str(candidate)
    if text not in sys.path:
        sys.path.insert(0, text)

try:
    from PIL import Image

    from app.bg_removal import (
        RMBGEngine,
        model_present as bg_model_present,
        start_download_and_load,
    )
    from app.engine import ModelEngine
    from app.faithful import generate_faithful_material
    from app.postprocess import save_material
except Exception as exc:  # noqa: BLE001 - reported as ready=false at startup
    send({"event": "worker_error", "error": f"{type(exc).__name__}: {exc}"})
    traceback.print_exc()
    sys.stdout.flush()
    sys.exit(1)


MODEL_DIR = Path(os.environ.get("CRUMMY_MODEL_DIR") or (_here.parent / "models" / "StableMaterials")).resolve()
BG_MODEL_DIR = Path(os.environ.get("CRUMMY_BG_MODEL_DIR") or (_here.parent / "models" / "bg-removal" / "RMBG-2.0")).resolve()
DEFAULT_GUIDE_STRENGTH = 0.35

gpu_lock = threading.RLock()
engine = ModelEngine(model_dir=MODEL_DIR, gpu_lock=gpu_lock)
bg_engine = RMBGEngine(model_dir=BG_MODEL_DIR, gpu_lock=gpu_lock)


def status_payload() -> dict:
    return {"model": engine.status(), "bg": bg_engine.status()}


MODEL_REQUIRED_FILES = (
    "model_index.json",
    "pipeline.py",
    "scheduler/scheduler_config.json",
    "text_encoder/config.json",
    "text_encoder/model.safetensors",
    "tokenizer/tokenizer_config.json",
    "tokenizer/vocab.json",
    "tokenizer/merges.txt",
    "unet/config.json",
    "unet/diffusion_pytorch_model.safetensors",
    "unet_lcm/config.json",
    "unet_lcm/diffusion_pytorch_model.safetensors",
    "vae/config.json",
    "vae/diffusion_pytorch_model.safetensors",
    "vision_encoder/config.json",
    "vision_encoder/model.safetensors",
)
MODEL_REPO_ID = "gvecchio/StableMaterials"
MODEL_REVISION = "4d452731535bd5c74261d6645623a573326f6f36"


def model_snapshot_ready() -> bool:
    for rel in MODEL_REQUIRED_FILES:
        path = MODEL_DIR / rel
        if not path.is_file() or path.stat().st_size <= 0:
            return False
    return True


def warm_up() -> None:
    """Download the pinned StableMaterials snapshot on first run, then load it."""
    if model_snapshot_ready():
        try:
            engine.load("lcm")
        except Exception:  # noqa: BLE001 - surfaced through engine.status()
            traceback.print_exc()
        return
    # Show the UI as "loading" while the one-time snapshot download runs.
    engine.state = "loading"
    engine.mode = "lcm"
    engine.error = None
    try:
        os.environ.setdefault("HF_HUB_DISABLE_TELEMETRY", "1")
        from huggingface_hub import snapshot_download

        MODEL_DIR.mkdir(parents=True, exist_ok=True)
        snapshot_download(
            repo_id=MODEL_REPO_ID,
            revision=MODEL_REVISION,
            local_dir=str(MODEL_DIR),
            local_dir_use_symlinks=False,
            resume_download=True,
            max_workers=4,
        )
        if not model_snapshot_ready():
            raise RuntimeError("download finished but required StableMaterials files are missing")
    except Exception as exc:  # noqa: BLE001 - surfaced through engine.status()
        traceback.print_exc()
        engine.state = "error"
        engine.error = f"Model download failed: {exc}"[:900]
        return
    try:
        engine.load("lcm")
    except Exception:  # noqa: BLE001 - surfaced through engine.status()
        traceback.print_exc()


# Announce readiness before model warm-up so /api/health stays responsive.
send({"event": "ready", "pid": os.getpid()})
threading.Thread(target=warm_up, name="warmup", daemon=True).start()


def _safe_send_error(request_id: str, exc: BaseException) -> None:
    message = str(exc).strip() or type(exc).__name__
    send({"id": request_id, "ok": False, "error": message[:900]})


def handle_generate(request_id: str, request: dict) -> None:
    try:
        job_id = str(request["job_id"])
        job_dir = Path(request["job_dir"])
        params = request["params"] or {}
        ref_raw = request.get("reference_path")
        reference_path = Path(ref_raw) if ref_raw else None

        render_size = int(params.get("render_size", params.get("size", 512)))
        if render_size not in (512, 768, 1024):
            render_size = 512
        size = render_size
        faithful = str(params.get("reference_mode", "ai")) == "faithful"
        total = int(params.get("candidates", 4))
        base_seed = int(params.get("seed", 0))
        prompt = str(params.get("prompt", ""))
        negative_prompt = str(params.get("negative_prompt", ""))
        mode = str(params.get("mode", "lcm"))
        steps = int(params.get("steps", 4))
        guidance = float(params.get("guidance", 7.5))
        guide_prompt = str(params.get("guide_prompt", ""))
        guide_strength = float(params.get("guide_strength", DEFAULT_GUIDE_STRENGTH))

        job_dir.mkdir(parents=True, exist_ok=True)
        progress(request_id, "Deriving PBR maps from photo" if faithful else "Preparing model", 0.02)

        for index in range(total):
            seed = base_seed + index
            progress(
                request_id,
                f"Building faithful material maps" if faithful else f"Generating {index + 1}/{total} · seed {seed}",
                0.05 + 0.9 * (index / total),
            )
            if faithful:
                if reference_path is None or not reference_path.is_file():
                    raise FileNotFoundError("Reference image is missing for faithful mode.")
                maps, elapsed, info = generate_faithful_material(reference_path, 512)
                info = {
                    "mode": "faithful",
                    "steps": 0,
                    "guidance": 0.0,
                    "seed": seed,
                    **info,
                }
            else:
                maps, elapsed, info = engine.generate(
                    prompt=prompt,
                    negative_prompt=negative_prompt,
                    mode=mode,
                    steps=steps,
                    guidance=guidance,
                    seed=seed,
                    reference_path=reference_path,
                    size=size,
                    guide_prompt=guide_prompt,
                    guide_strength=guide_strength,
                )

            candidate_name = f"{index + 1:02d}_seed-{seed}"
            rel_folder = f"{job_id}/{candidate_name}"
            candidate_dir = job_dir / candidate_name
            result = save_material(maps, candidate_dir)
            source_dir = candidate_dir / ".source"
            source_dir.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(
                candidate_dir / result["files"]["basecolor"],
                source_dir / "T_Material_BaseColor.png",
            )

            files: dict[str, str] = result["files"]
            urls = {key: f"/outputs/{rel_folder}/{filename}" for key, filename in files.items()}
            detection = result["normal"]
            candidate = {
                "index": index,
                "seed": seed,
                "title": "Photo" if faithful else f"Seed {seed}",
                "folder": rel_folder,
                "maps": urls,
                "seam": result["seam"],
                "normal_convention": detection["convention"],
                "normal_confidence": detection["confidence"],
                "normal_corr_x": detection.get("corr_x"),
                "generation_seconds": round(float(elapsed), 3),
                "size": int(result["size"]),
                "render_size": int(info.get("render_size", result["size"])),
                "resampled": bool(info.get("resampled", False)),
                "resample_mode": info.get("resample_mode"),
                "guide_method": info.get("guide_method"),
                "palette": None,
                "generator": info,
            }
            (candidate_dir / "material.json").write_text(
                json.dumps(
                    {
                        "prompt": prompt,
                        "negative_prompt": negative_prompt,
                        "seed": seed,
                        "size": result["size"],
                        "render_size": info.get("render_size"),
                        "resampled": info.get("resampled"),
                        "resample_mode": info.get("resample_mode"),
                        "reference_mode": params.get("reference_mode", "ai"),
                        "guide_prompt": guide_prompt,
                        "guide_strength": guide_strength,
                        "guide_method": info.get("guide_method"),
                        "palette": None,
                        "maps": urls,
                        "seam": result["seam"],
                        "normal": detection,
                        "model": {
                            "repo_id": "gvecchio/StableMaterials",
                            "revision": "4d452731535bd5c74261d6645623a573326f6f36",
                        },
                    },
                    indent=2,
                ),
                encoding="utf-8",
            )
            send({"event": "candidate", "request_id": request_id, "candidate": candidate})

        send({"id": request_id, "ok": True, "result": {"candidates": total}})
    except Exception as exc:  # noqa: BLE001 - surfaced to the job manifest/UI
        traceback.print_exc()
        _safe_send_error(request_id, exc)


def handle_bg_remove(request_id: str, request: dict) -> None:
    try:
        out_dir = Path(request["out_dir"])
        input_path = Path(request["input_path"])
        with Image.open(input_path) as source:
            source.load()
            image = source.copy()
        rgb, mask, seconds = bg_engine.remove_background_components(image)
        out_dir.mkdir(parents=True, exist_ok=True)
        rgb.save(out_dir / "original.png", format="PNG", optimize=False)
        mask.save(out_dir / "mask.png", format="PNG", optimize=False)
        # Remove the staging copy once the worker owns the original.
        try:
            if input_path.is_file():
                input_path.unlink()
        except OSError:
            pass
        send({"id": request_id, "ok": True, "result": {"seconds": round(float(seconds), 3)}})
    except Exception as exc:  # noqa: BLE001
        traceback.print_exc()
        _safe_send_error(request_id, exc)


def main() -> None:
    for raw in sys.stdin:
        line = raw.strip()
        if not line:
            continue
        try:
            request = json.loads(line)
        except Exception:  # noqa: BLE001
            continue
        request_id = str(request.get("id", ""))
        op = request.get("op")
        if op == "status":
            try:
                send({"id": request_id, "ok": True, "result": status_payload()})
            except Exception as exc:  # noqa: BLE001
                traceback.print_exc()
                _safe_send_error(request_id, exc)
        elif op == "generate":
            threading.Thread(
                target=handle_generate, args=(request_id, request), name="generate", daemon=True
            ).start()
        elif op == "bg_remove":
            threading.Thread(
                target=handle_bg_remove, args=(request_id, request), name="bg-remove", daemon=True
            ).start()
        elif op == "bg_download_model":
            try:
                result = start_download_and_load(bg_engine)
                send({"id": request_id, "ok": True, "result": result})
            except Exception as exc:  # noqa: BLE001
                traceback.print_exc()
                _safe_send_error(request_id, exc)
        elif op == "shutdown":
            send({"id": request_id, "ok": True, "result": {"bye": True}})
            break
        else:
            send({"id": request_id, "ok": False, "error": f"Unknown worker operation: {op}"})


if __name__ == "__main__":
    main()
