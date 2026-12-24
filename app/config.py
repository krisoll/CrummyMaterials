from __future__ import annotations

import os
import sys
from pathlib import Path

BASE_DIR = Path(__file__).resolve().parent.parent

MODEL_REPO_ID = "gvecchio/StableMaterials"
# Pinned snapshot revision (Hugging Face main as of 2026-12).
MODEL_REVISION = "4d452731535bd5c74261d6645623a573326f6f36"
MODEL_DIR = Path(
    os.environ.get("CRUMMY_MODEL_DIR", str(BASE_DIR / "models" / "StableMaterials"))
).resolve()

# Background remover model: full BiRefNet-V2-DIS5K (MIT + DINOv3 License; not bundled).
BG_MODEL_DIR = Path(
    os.environ.get(
        "CRUMMY_BG_MODEL_DIR",
        str(BASE_DIR / "models" / "bg-removal" / "BiRefNet-V2-DIS5K"),
    )
).resolve()
BG_MODEL_REPO_ID = "ZhengPeng7/BiRefNet-V2-DIS5K"
BG_MODEL_REVISION = "aac41a2f9b42a1a43b6b386f938c8dfbad41e91f"
BG_MODEL_LICENSE_NAME = "MIT (with DINOv3-licensed backbone)"
BG_MODEL_LICENSE_URL = "https://huggingface.co/ZhengPeng7/BiRefNet-V2-DIS5K"
# Extra Python packages for the isolated BiRefNet-V2 helper live next to the
# active Python executable (normally <worker-venv>/bg-v2-deps).
BG_V2_DEPS_DIR = Path(
    os.environ.get(
        "CRUMMY_BG_V2_DEPS",
        str(Path(sys.executable).parent.parent / "bg-v2-deps"),
    )
)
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
