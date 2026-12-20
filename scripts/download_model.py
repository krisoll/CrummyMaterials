"""Download the pinned StableMaterials snapshot into models/StableMaterials.

The weights are not redistributed with the app; this script fetches the pinned
revision from Hugging Face on first run and resumes interrupted downloads.
"""

from __future__ import annotations

import os
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT))

os.environ.setdefault("HF_HUB_DISABLE_TELEMETRY", "1")

from app.config import MODEL_DIR, MODEL_REPO_ID, MODEL_REVISION  # noqa: E402

# Weight files and their configs. Individual files only appear at their final
# path once complete, so checking them also detects interrupted downloads.
REQUIRED_MODEL_FILES = (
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


def missing_model_files(model_dir: Path) -> list[str]:
    missing = []
    for rel in REQUIRED_MODEL_FILES:
        path = model_dir / rel
        if not path.is_file() or path.stat().st_size <= 0:
            missing.append(rel)
    return missing


def main() -> int:
    from huggingface_hub import snapshot_download

    MODEL_DIR.mkdir(parents=True, exist_ok=True)
    print(f"Downloading {MODEL_REPO_ID} @ {MODEL_REVISION}")
    print(f"Destination: {MODEL_DIR}")
    print("Size: about 8.3 GB (one time; interrupted downloads resume)")
    print("License: OpenRAIL - review the model card before use:")
    print(f"  https://huggingface.co/{MODEL_REPO_ID}")

    try:
        path = Path(
            snapshot_download(
                repo_id=MODEL_REPO_ID,
                revision=MODEL_REVISION,
                local_dir=str(MODEL_DIR),
                local_dir_use_symlinks=False,
                resume_download=True,
                max_workers=8,
            )
        )
    except Exception as exc:  # noqa: BLE001 - show a clean first-run error
        print(f"\nModel download failed: {exc}", file=sys.stderr)
        print(
            "Check your internet connection/proxy, then run download_model.py "
            "again to resume.",
            file=sys.stderr,
        )
        return 1

    missing = missing_model_files(path)
    if missing:
        print("Download finished but these required files are missing:", file=sys.stderr)
        for rel in missing:
            print(f"  {rel}", file=sys.stderr)
        print("Run download_model.py again to resume.", file=sys.stderr)
        return 1

    total = sum((path / rel).stat().st_size for rel in REQUIRED_MODEL_FILES)
    print(f"Done. Model snapshot is at {path} ({total / 1024**3:.2f} GB verified)")
    print("Start the app with run.cmd (or .\\run.ps1).")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
