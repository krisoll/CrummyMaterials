"""Post-processing, seam measurement, and export helpers.

All arrays are float32 in [0, 1] with shape (H, W) or (H, W, C) unless noted.
"""

from __future__ import annotations

from pathlib import Path
from typing import Any

import numpy as np
from PIL import Image

MAP_KEYS = ("basecolor", "normal", "height", "roughness", "metallic")


# ---------------------------------------------------------------------------
# Array conversion
# ---------------------------------------------------------------------------


def pil_to_rgb_array(image: Image.Image) -> np.ndarray:
    arr = np.asarray(image.convert("RGB"), dtype=np.float32) / 255.0
    return np.ascontiguousarray(arr)


def pil_to_gray_array(image: Image.Image) -> np.ndarray:
    if image.mode in ("I;16", "I;16B", "I;16L", "I"):
        arr = np.asarray(image, dtype=np.float32)
        if arr.size and float(arr.max()) > 255.0:
            arr = arr / 65535.0
        else:
            arr = arr / 255.0
        return np.ascontiguousarray(np.clip(arr, 0.0, 1.0))
    arr = np.asarray(image.convert("L"), dtype=np.float32) / 255.0
    return np.ascontiguousarray(arr)


def to_u8(arr: np.ndarray) -> np.ndarray:
    return np.clip(np.rint(arr * 255.0), 0, 255).astype(np.uint8)


# ---------------------------------------------------------------------------
# Seam analysis
# ---------------------------------------------------------------------------


def _edge_stats(a: np.ndarray) -> tuple[float, float, float, float]:
    """Return (seam_x, inner_x, seam_y, inner_y) mean abs differences."""
    dx_seam = float(np.mean(np.abs(a[:, 0, ...] - a[:, -1, ...])))
    dx_inner = float(np.mean(np.abs(a[:, 1:, ...] - a[:, :-1, ...])))
    dy_seam = float(np.mean(np.abs(a[0, :, ...] - a[-1, :, ...])))
    dy_inner = float(np.mean(np.abs(a[1:, :, ...] - a[:-1, :, ...])))
    return dx_seam, dx_inner, dy_seam, dy_inner


def _block_mean(a: np.ndarray, factor: int) -> np.ndarray:
    h, w = a.shape[:2]
    h2, w2 = (h // factor) * factor, (w // factor) * factor
    trimmed = a[:h2, :w2]
    if a.ndim == 2:
        return trimmed.reshape(h2 // factor, factor, w2 // factor, factor).mean(axis=(1, 3))
    return trimmed.reshape(
        h2 // factor, factor, w2 // factor, factor, a.shape[2]
    ).mean(axis=(1, 3))


def seam_stats(a: np.ndarray, low_factor: int = 8) -> dict[str, float]:
    """Compare wrap-seam differences with ordinary interior neighbor differences."""
    a = np.asarray(a, dtype=np.float32)
    dx_seam, dx_inner, dy_seam, dy_inner = _edge_stats(a)
    ratio = (dx_seam + dy_seam) / (dx_inner + dy_inner + 1e-8)

    low = _block_mean(a, low_factor)
    ldx_seam, ldx_inner, ldy_seam, ldy_inner = _edge_stats(low)
    ratio_low = (ldx_seam + ldy_seam) / (ldx_inner + ldy_inner + 1e-8)

    return {
        "seam_ratio": round(float(ratio), 3),
        "seam_ratio_low": round(float(ratio_low), 3),
        "seam_x": round(float(dx_seam), 5),
        "seam_y": round(float(dy_seam), 5),
    }


def seam_verdict(ratio: float, ratio_low: float) -> str:
    if ratio <= 1.25 and ratio_low <= 1.35:
        return "good"
    if ratio <= 1.8 and ratio_low <= 2.0:
        return "check"
    return "bad"


def seam_report(maps: dict[str, np.ndarray]) -> dict[str, dict[str, Any]]:
    report: dict[str, dict[str, Any]] = {}
    for key in MAP_KEYS:
        stats = seam_stats(maps[key])
        stats["verdict"] = seam_verdict(stats["seam_ratio"], stats["seam_ratio_low"])
        report[key] = stats
    return report


# ---------------------------------------------------------------------------
# Normal convention
# ---------------------------------------------------------------------------


def _pearson(a: np.ndarray, b: np.ndarray) -> float:
    a = a.astype(np.float64).ravel()
    b = b.astype(np.float64).ravel()
    a = a - a.mean()
    b = b - b.mean()
    denom = float(np.sqrt(np.sum(a * a) * np.sum(b * b)))
    if denom < 1e-12:
        return 0.0
    return float(np.sum(a * b) / denom)


def analyze_normal_convention(
    normal_rgb: np.ndarray, height: np.ndarray
) -> dict[str, Any]:
    """Guess whether a tangent-space normal map is OpenGL (+Y up) or DirectX (+Y down).

    Uses periodic height derivatives so the estimate is unaffected by the wrap seam:
    - n.x should follow -dh/dx for both conventions.
    - OpenGL n.y follows +dh/drow (row increases downward).
    - DirectX n.y follows -dh/drow.
    """
    n = normal_rgb.astype(np.float32) * 2.0 - 1.0
    nx, ny = n[..., 0], n[..., 1]

    gx = (np.roll(height, -1, axis=1) - np.roll(height, 1, axis=1)) * 0.5
    gy = (np.roll(height, -1, axis=0) - np.roll(height, 1, axis=0)) * 0.5

    corr_x = _pearson(nx, -gx)
    corr_gl = _pearson(ny, gy)
    corr_dx = _pearson(ny, -gy)

    if abs(corr_gl) < 1e-4 and abs(corr_dx) < 1e-4:
        return {
            "convention": "OpenGL",
            "confidence": 0.0,
            "corr_x": round(corr_x, 3),
            "corr_gl": 0.0,
            "corr_dx": 0.0,
        }

    convention = "OpenGL" if corr_gl >= corr_dx else "DirectX"
    confidence = float(max(abs(corr_gl), abs(corr_dx)))
    return {
        "convention": convention,
        "confidence": round(min(1.0, confidence), 3),
        "corr_x": round(corr_x, 3),
        "corr_gl": round(corr_gl, 3),
        "corr_dx": round(corr_dx, 3),
    }


def normal_variants(
    normal_rgb: np.ndarray, detection: dict[str, Any]
) -> dict[str, np.ndarray]:
    """Return normal maps with green channel flipped to match each convention."""
    flipped = normal_rgb.copy()
    flipped[..., 1] = 1.0 - flipped[..., 1]
    if detection["convention"] == "OpenGL":
        return {"opengl": normal_rgb, "directx": flipped}
    return {"opengl": flipped, "directx": normal_rgb}


# ---------------------------------------------------------------------------
# Ambient occlusion from height
# ---------------------------------------------------------------------------


def _periodic_box_blur(a: np.ndarray, radius: int) -> np.ndarray:
    """Wrap-around box blur along both axes (O(n) independent of radius)."""
    if radius <= 0:
        return a.astype(np.float32, copy=True)
    out = a.astype(np.float32, copy=False)
    window = 2 * radius + 1
    for axis in (0, 1):
        pad = [(0, 0), (0, 0)]
        pad[axis] = (radius, radius)
        padded = np.pad(out, pad, mode="wrap")
        csum = np.cumsum(padded, axis=axis, dtype=np.float64)
        zero_shape = list(csum.shape)
        zero_shape[axis] = 1
        csum = np.concatenate(
            [np.zeros(zero_shape, dtype=np.float64), csum], axis=axis
        )
        n = out.shape[axis]
        if axis == 0:
            hi = csum[window : window + n]
            lo = csum[:n]
        else:
            hi = csum[:, window : window + n]
            lo = csum[:, :n]
        out = ((hi - lo) / window).astype(np.float32)
    return out


def _ao_radii(size: int) -> tuple[int, int, int]:
    """Scale cavity radii with resolution so AO looks consistent at 64–2048."""
    scale = size / 512.0
    return (
        max(1, int(round(4 * scale))),
        max(2, int(round(12 * scale))),
        max(4, int(round(28 * scale))),
    )


def derive_ao(height: np.ndarray, strength: float = 0.75) -> np.ndarray:
    """Derive a tileable cavity AO map from a periodic height map."""
    h = np.asarray(height, dtype=np.float32)
    radii = _ao_radii(int(h.shape[0]))
    weights = (0.5, 0.3, 0.2)
    occlusion = np.zeros_like(h, dtype=np.float32)
    for radius, weight in zip(radii, weights):
        blurred = _periodic_box_blur(h, radius)
        occlusion += weight * np.clip(blurred - h, 0.0, None)

    scale = float(np.percentile(occlusion, 99.5))
    if scale > 1e-7:
        occlusion = np.clip(occlusion / scale, 0.0, 1.0)
    else:
        occlusion = np.zeros_like(occlusion)

    ao = np.clip(1.0 - strength * occlusion, 0.0, 1.0)
    return ao.astype(np.float32)


# ---------------------------------------------------------------------------
# Tileable resampling
# ---------------------------------------------------------------------------


def resample_tileable(image: Image.Image, size: int) -> Image.Image:
    """Resize a tileable map without breaking its wrap seam.

    PIL resizes with clamped borders, which introduces a mismatch between the
    left/right and top/bottom edges. Tiling a 3x3 copy, resizing, and cropping
    the centre makes every output pixel sample the wrapped source instead.
    """
    w, h = image.size
    if w == size and h == size:
        return image
    if w != h:
        raise ValueError("Tileable resampling expects a square image.")
    arr = np.asarray(image)
    if arr.ndim == 2:
        tiled = np.tile(arr, (3, 3))
    else:
        tiled = np.tile(arr, (3, 3) + (1,) * (arr.ndim - 2))
    pad = max(8, int(round(w * 0.0625)))
    source = Image.fromarray(tiled, mode=image.mode).crop(
        (w - pad, h - pad, 2 * w + pad, 2 * h + pad)
    )
    new_pad = int(round(pad * size / w))
    resized = source.resize(
        (size + 2 * new_pad, size + 2 * new_pad), Image.Resampling.LANCZOS
    )
    return resized.crop((new_pad, new_pad, new_pad + size, new_pad + size))


# ---------------------------------------------------------------------------
# Export
# ---------------------------------------------------------------------------


def _save_rgb(arr: np.ndarray, path: Path) -> None:
    Image.fromarray(to_u8(arr), mode="RGB").save(path, format="PNG", optimize=False)


def _save_gray8(arr: np.ndarray, path: Path) -> None:
    Image.fromarray(to_u8(arr), mode="L").save(path, format="PNG", optimize=False)


def _save_gray16(arr: np.ndarray, path: Path) -> None:
    data = np.clip(np.rint(arr * 65535.0), 0, 65535).astype(np.uint16)
    Image.fromarray(data, mode="I;16").save(path, format="PNG")


def save_material(
    images: dict[str, Image.Image],
    out_dir: Path,
) -> dict[str, Any]:
    """Post-process PIL maps and write the full map set to out_dir."""
    out_dir.mkdir(parents=True, exist_ok=True)

    maps: dict[str, np.ndarray] = {
        "basecolor": pil_to_rgb_array(images["basecolor"]),
        "normal": pil_to_rgb_array(images["normal"]),
        "height": pil_to_gray_array(images["height"]),
        "roughness": pil_to_gray_array(images["roughness"]),
        "metallic": pil_to_gray_array(images["metallic"]),
    }

    seams = seam_report(maps)
    detection = analyze_normal_convention(maps["normal"], maps["height"])
    normals = normal_variants(maps["normal"], detection)
    ao = derive_ao(maps["height"])
    orm = np.stack([ao, maps["roughness"], maps["metallic"]], axis=-1)

    files = {
        "basecolor": "T_Material_BaseColor.png",
        "normal_opengl": "T_Material_Normal_OpenGL.png",
        "normal_directx": "T_Material_Normal_DirectX.png",
        "height": "T_Material_Height.png",
        "height_8bit": "T_Material_Height_8bit.png",
        "roughness": "T_Material_Roughness.png",
        "metallic": "T_Material_Metallic.png",
        "ao": "T_Material_AO.png",
        "orm": "T_Material_ORM.png",
    }

    _save_rgb(maps["basecolor"], out_dir / files["basecolor"])
    _save_rgb(normals["opengl"], out_dir / files["normal_opengl"])
    _save_rgb(normals["directx"], out_dir / files["normal_directx"])
    _save_gray16(maps["height"], out_dir / files["height"])
    _save_gray8(maps["height"], out_dir / files["height_8bit"])
    _save_gray8(maps["roughness"], out_dir / files["roughness"])
    _save_gray8(maps["metallic"], out_dir / files["metallic"])
    _save_gray8(ao, out_dir / files["ao"])
    _save_rgb(orm, out_dir / files["orm"])

    return {
        "files": files,
        "seam": seams,
        "normal": detection,
        "size": int(maps["height"].shape[0]),
    }
