from __future__ import annotations

from pathlib import Path

import numpy as np
from PIL import Image

from app.postprocess import (
    analyze_normal_convention,
    derive_ao,
    normal_variants,
    save_material,
    seam_report,
    seam_stats,
)


def _periodic_height(n: int = 128, phase_x: float = 0.17, phase_y: float = 0.11) -> np.ndarray:
    # A generic (phase-shifted) periodic pattern, so the wrap seam is not
    # artificially placed on the maximum-gradient line of the pattern.
    y, x = np.meshgrid(
        np.arange(n, dtype=np.float32) / n + phase_y,
        np.arange(n, dtype=np.float32) / n + phase_x,
        indexing="ij",
    )
    h = 0.5 + 0.25 * np.sin(2 * np.pi * x) * np.cos(2 * np.pi * y)
    h += 0.1 * np.sin(4 * np.pi * x + 0.3) * np.cos(2 * np.pi * y)
    return h.astype(np.float32)


def _normal_from_height(height: np.ndarray, convention: str = "OpenGL", strength: float = 4.0):
    gx = (np.roll(height, -1, axis=1) - np.roll(height, 1, axis=1)) * 0.5
    gy = (np.roll(height, -1, axis=0) - np.roll(height, 1, axis=0)) * 0.5
    nx = -gx * strength
    ny = gy * strength if convention == "OpenGL" else -gy * strength
    nz = np.ones_like(height)
    n = np.stack([nx, ny, nz], axis=-1)
    n /= np.linalg.norm(n, axis=-1, keepdims=True)
    return (n * 0.5 + 0.5).astype(np.float32)


def test_seam_stats_low_on_periodic_pattern():
    h = _periodic_height()
    report = seam_report(
        {
            "basecolor": np.repeat(h[..., None], 3, axis=-1),
            "normal": _normal_from_height(h),
            "height": h,
            "roughness": h,
            "metallic": 1.0 - h,
        }
    )
    for key, stats in report.items():
        assert stats["verdict"] == "good", (key, stats)
        assert stats["seam_ratio"] < 1.25, (key, stats)
        assert stats["seam_ratio_low"] < 1.35, (key, stats)


def test_seam_detects_hard_edge():
    n = 128
    image = np.zeros((n, n), dtype=np.float32)
    image[:, -1] = 1.0
    stats = seam_stats(image)
    assert stats["seam_ratio"] > 20
    assert seam_stats(image)["seam_ratio"] > seam_stats(np.full((n, n), 0.5, np.float32))["seam_ratio"]


def test_normal_convention_detected_both_ways():
    h = _periodic_height()
    gl = _normal_from_height(h, "OpenGL")
    dx = _normal_from_height(h, "DirectX")

    det_gl = analyze_normal_convention(gl, h)
    det_dx = analyze_normal_convention(dx, h)
    assert det_gl["convention"] == "OpenGL", det_gl
    assert det_dx["convention"] == "DirectX", det_dx
    assert det_gl["confidence"] > 0.5
    assert det_dx["confidence"] > 0.5

    variants_gl = normal_variants(gl, det_gl)
    variants_dx = normal_variants(dx, det_dx)
    assert np.allclose(variants_gl["directx"][..., 1], dx[..., 1])
    assert np.allclose(variants_dx["opengl"][..., 1], gl[..., 1])


def test_ao_is_periodic_and_bounded():
    h = _periodic_height()
    ao = derive_ao(h)
    assert ao.shape == h.shape
    assert float(ao.min()) >= 0.0 and float(ao.max()) <= 1.0
    # A periodic, smooth height field should produce a periodic AO map.
    stats = seam_stats(ao)
    assert stats["seam_ratio"] < 1.3, stats


def test_save_material_writes_complete_set(tmp_path: Path):
    h = _periodic_height(512)
    maps = {
        "basecolor": _normal_from_height(h, strength=1.0),
        "normal": _normal_from_height(h),
        "height": h,
        "roughness": np.clip(0.3 + 0.4 * h, 0, 1),
        "metallic": np.clip(0.1 + 0.2 * h, 0, 1),
    }
    images = {key: Image.fromarray((np.clip(arr, 0, 1) * 255).astype(np.uint8)) for key, arr in maps.items()}
    # Height must be a grayscale image to hit the gray-array path.
    images["height"] = Image.fromarray((np.clip(h, 0, 1) * 255).astype(np.uint8), mode="L")

    result = save_material(images, tmp_path)
    files = result["files"]
    assert set(files) == {
        "basecolor",
        "normal_opengl",
        "normal_directx",
        "height",
        "height_8bit",
        "roughness",
        "metallic",
        "ao",
        "orm",
    }
    for filename in files.values():
        path = tmp_path / filename
        assert path.is_file() and path.stat().st_size > 0, filename

    # 16-bit height export.
    height = Image.open(tmp_path / files["height"])
    assert height.mode in ("I;16", "I;16L", "I;16B") or height.mode == "I"

    # ORM packing is R=AO, G=Roughness, B=Metallic.
    orm = np.asarray(Image.open(tmp_path / files["orm"]).convert("RGB"))
    ao = np.asarray(Image.open(tmp_path / files["ao"]).convert("L"))
    rough = np.asarray(Image.open(tmp_path / files["roughness"]).convert("L"))
    metal = np.asarray(Image.open(tmp_path / files["metallic"]).convert("L"))
    assert np.array_equal(orm[..., 0], ao)
    assert np.array_equal(orm[..., 1], rough)
    assert np.array_equal(orm[..., 2], metal)

    assert result["normal"]["convention"] == "OpenGL"
    assert set(result["seam"]) == {"basecolor", "normal", "height", "roughness", "metallic"}
