from __future__ import annotations

import os
from pathlib import Path

BASE_DIR = Path(__file__).resolve().parent.parent

MODEL_REPO_ID = "gvecchio/StableMaterials"
# Pinned snapshot revision (Hugging Face main as of 2026-12).
MODEL_REVISION = "4d452731535bd5c74261d6645623a573326f6f36"
MODEL_DIR = Path(
    os.environ.get("CRUMMY_MODEL_DIR", str(BASE_DIR / "models" / "StableMaterials"))
).resolve()

# Background remover model: BRIA RMBG-2.0 (gated/non-commercial; not bundled).
BG_MODEL_DIR = Path(
    os.environ.get("CRUMMY_BG_MODEL_DIR", str(BASE_DIR / "models" / "bg-removal" / "RMBG-2.0"))
).resolve()
RMBG_REPO_ID = "briaai/RMBG-2.0"
RMBG_REVISION = "6a88d6a65119856a743be87ec1e6bee6f08e1f93"
RMBG_MIRROR_REPO_ID = "camenduru/RMBG-2.0"
RMBG_MIRROR_REVISION = "00e2d9a92347d951e65d1c73f44fce8e04095189"
RMBG_LICENSE_NAME = "BRIA RMBG-2.0 (CC BY-NC 4.0, non-commercial use)"
RMBG_LICENSE_URL = "https://huggingface.co/briaai/RMBG-2.0"
MAX_BG_UPLOAD_BYTES = 256 * 1024 * 1024
BG_MAX_SIDE = 8192

OUTPUT_DIR = Path(os.environ.get("CRUMMY_OUTPUT_DIR", str(BASE_DIR / "outputs"))).resolve()
BG_OUTPUT_DIR = Path(
    os.environ.get("CRUMMY_BG_OUTPUT_DIR", str(BASE_DIR / "bg_outputs"))
).resolve()
STATIC_DIR = BASE_DIR / "app" / "static"

MODEL_README_URL = f"https://huggingface.co/{MODEL_REPO_ID}"

DEFAULT_NEGATIVE_PROMPT = (
    "blurry, low quality, distorted, visible seams, watermark, text, logo, "
    "strong directional lighting, hard shadows"
)

NATIVE_SIZE = 512
DEFAULT_SIZE = 512
DEFAULT_GUIDE_STRENGTH = 0.35

# Target output size -> resolution StableMaterials renders at before optional
# Lanczos resampling. 512 is the training resolution; 768 and 1024 render
# natively with the pipeline's patched-attention path. Smaller sizes are
# downscaled from 512 (better seams than a native small render); larger sizes
# are upscaled from 1024 (extra pixels, not new generated detail).
SIZE_RENDER_BASE = {
    64: 512,
    128: 512,
    256: 512,
    512: 512,
    768: 768,
    1024: 1024,
    1536: 1024,
    2048: 1024,
}
SUPPORTED_SIZES = tuple(SIZE_RENDER_BASE)

MAX_CANDIDATES = 8
MAX_UPLOAD_BYTES = 256 * 1024 * 1024


def size_plan(size: int) -> dict:
    """Return how a requested output size maps onto a StableMaterials render."""
    if size not in SIZE_RENDER_BASE:
        allowed = ", ".join(str(s) for s in SUPPORTED_SIZES)
        raise ValueError(f"Unsupported texture size {size}. Choose one of: {allowed}.")
    render_size = SIZE_RENDER_BASE[size]
    if size == render_size:
        resample_mode = None
    else:
        resample_mode = "down" if size < render_size else "up"
    return {
        "size": int(size),
        "render_size": int(render_size),
        "resampled": resample_mode is not None,
        "resample_mode": resample_mode,
        "patched": render_size > NATIVE_SIZE,
    }
