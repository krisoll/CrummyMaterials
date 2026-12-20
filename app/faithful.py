"""Deterministic 'photo as base color' material builder.

Used by the Reference image -> Photo as base color mode. The cropped reference
photo becomes the base color after a periodic+smooth decomposition makes its
wrap boundaries seamless without mirroring the image. Height, normal,
roughness and AO are then derived from the photo's luminance/structure; the
material is treated as non-metal (metallic = 0). No diffusion model is used.
"""

from __future__ import annotations

import time
from pathlib import Path
from typing import Any

import numpy as np
from PIL import Image, ImageOps

from .config import NATIVE_SIZE
from .postprocess import _periodic_box_blur, resample_tileable, to_u8

RENDER_SIZE = NATIVE_SIZE


def square_rgb_array(image: Image.Image, size: int = RENDER_SIZE) -> np.ndarray:
    """Center-fit an image to a square RGB float array in [0, 1]."""
    rgb = image.convert("RGB")
    if rgb.size != (size, size):
        rgb = ImageOps.fit(
            rgb,
            (size, size),
            method=Image.Resampling.LANCZOS,
            centering=(0.5, 0.5),
        )
    return np.asarray(rgb, dtype=np.float32) / 255.0


def periodic_smooth(rgb: np.ndarray) -> np.ndarray:
    """Make an RGB image seamlessly tileable via periodic+smooth decomposition.

    Moisan (2011): subtract the smooth solution of the boundary-jump Poisson
    equation so the remaining periodic component wraps continuously. Unlike
    mirror blending this keeps the texture looking natural when tiled and does
    not duplicate features around the edges.
    """
    arr = np.asarray(rgb, dtype=np.float32)
    if arr.ndim != 3 or arr.shape[2] != 3:
        raise ValueError("periodic_smooth expects an RGB array of shape (H, W, 3).")
    h, w = arr.shape[:2]
    if h < 4 or w < 4:
        return np.clip(arr.copy(), 0.0, 1.0)

    a = arr.astype(np.float64)
    v = np.zeros_like(a)
    v[0, :, :] += a[0, :, :] - a[-1, :, :]
    v[-1, :, :] += a[-1, :, :] - a[0, :, :]
    v[:, 0, :] += a[:, 0, :] - a[:, -1, :]
    v[:, -1, :] += a[:, -1, :] - a[:, 0, :]

    ky = 2.0 * np.pi * np.arange(h) / h
    kx = 2.0 * np.pi * np.arange(w) / w
    eigen = 2.0 * np.cos(ky)[:, None] + 2.0 * np.cos(kx)[None, :] - 4.0
    eigen[0, 0] = 1.0  # zero-mean smooth correction

    out = np.empty_like(a)
    for c in range(3):
        freq = -np.fft.fft2(v[:, :, c]) / eigen
        freq[0, 0] = 0.0
        smooth = np.fft.ifft2(freq).real
        out[:, :, c] = a[:, :, c] - smooth

    # Pointwise clipping is 1-Lipschitz, so it cannot increase the wrap-edge
    # jumps of the periodic result; it only trims rare out-of-gamut extremes
    # without globally shifting the photo's colors.
    return np.clip(out, 0.0, 1.0).astype(np.float32)


def _robust_unit(values: np.ndarray, low: float = 1.0, high: float = 99.0) -> np.ndarray:
    lo, hi = np.percentile(values, [low, high])
    if hi - lo < 1e-6:
        return np.full_like(values, 0.5, dtype=np.float32)
    return np.clip((values - lo) / (hi - lo), 0.0, 1.0).astype(np.float32)


def derive_faithful_maps(square_rgb: np.ndarray) -> dict[str, np.ndarray]:
    """Derive the full PBR map set from a square RGB array in [0, 1].

    Returns basecolor (H, W, 3), normal (H, W, 3, OpenGL +Y), height (H, W),
    roughness (H, W) and metallic (H, W).
    """
    rgb = np.asarray(square_rgb, dtype=np.float32)
    if rgb.ndim != 3 or rgb.shape[2] != 3:
        raise ValueError("Expected an RGB array.")
    seamless = periodic_smooth(rgb)
    h, w = seamless.shape[:2]

    r, g, b = seamless[..., 0], seamless[..., 1], seamless[..., 2]
    lum = 0.2126 * r + 0.7152 * g + 0.0722 * b
    lum_n = _robust_unit(lum, 1.0, 99.0)

    # Local high-pass detail brings out blades/fibres/veins for height & normal.
    radius = max(2, int(round(min(h, w) * 0.03)))
    detail = lum - _periodic_box_blur(lum, radius)
    detail_n = _robust_unit(detail, 2.0, 98.0)

    height = np.clip(0.55 * lum_n + 0.45 * detail_n, 0.0, 1.0).astype(np.float32)

    # Periodic central differences -> OpenGL (+Y up) tangent-space normals.
    gx = (np.roll(height, -1, axis=1) - np.roll(height, 1, axis=1)) * 0.5
    gy = (np.roll(height, -1, axis=0) - np.roll(height, 1, axis=0)) * 0.5
    strength = 4.0
    nx = -gx * strength
    ny = gy * strength
    nz = np.ones_like(height, dtype=np.float32)
    inv = 1.0 / np.sqrt(nx * nx + ny * ny + nz * nz)
    normal = np.stack([nx * inv, ny * inv, nz * inv], axis=-1) * 0.5 + 0.5
    normal = np.clip(normal, 0.0, 1.0).astype(np.float32)

    # Matte organic surfaces: rough overall, slightly smoother on lighter
    # highlights and rougher in dark cavities; metallic is zero (non-metal).
    roughness = np.clip(
        0.78 + 0.14 * (1.0 - lum_n) + 0.06 * (detail_n - 0.5), 0.35, 0.98
    ).astype(np.float32)
    metallic = np.zeros_like(height, dtype=np.float32)

    return {
        "basecolor": np.clip(seamless, 0.0, 1.0).astype(np.float32),
        "normal": normal,
        "height": height,
        "roughness": roughness,
        "metallic": metallic,
    }


def _maps_to_pil(maps: dict[str, np.ndarray]) -> dict[str, Image.Image]:
    return {
        "basecolor": Image.fromarray(to_u8(maps["basecolor"]), mode="RGB"),
        "normal": Image.fromarray(to_u8(maps["normal"]), mode="RGB"),
        "height": Image.fromarray(to_u8(maps["height"]), mode="L"),
        "roughness": Image.fromarray(to_u8(maps["roughness"]), mode="L"),
        "metallic": Image.fromarray(to_u8(maps["metallic"]), mode="L"),
    }


def generate_faithful_material(
    reference_path: Path, output_size: int
) -> tuple[dict[str, Image.Image], float, dict[str, Any]]:
    """Build the map set deterministically from the saved reference photo."""
    started = time.perf_counter()
    with Image.open(reference_path) as source:
        source.load()
        square = square_rgb_array(source, RENDER_SIZE)

    maps = _maps_to_pil(derive_faithful_maps(square))
    target = int(output_size)
    resampled = target != RENDER_SIZE
    if resampled:
        maps = {key: resample_tileable(image, target) for key, image in maps.items()}
        resample_mode = "down" if target < RENDER_SIZE else "up"
    else:
        resample_mode = None

    info = {
        "method": "reference_faithful",
        "conditioning": "reference_photo",
        "render_size": RENDER_SIZE,
        "resampled": resampled,
        "resample_mode": resample_mode,
        "patched": False,
        "size": target,
    }
    return maps, time.perf_counter() - started, info
