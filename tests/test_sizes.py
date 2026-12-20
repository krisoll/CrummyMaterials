from __future__ import annotations

import numpy as np
import pytest
from PIL import Image
from pydantic import ValidationError

from app.config import SUPPORTED_SIZES, size_plan
from app.postprocess import (
    _ao_radii,
    _periodic_box_blur,
    derive_ao,
    resample_tileable,
    seam_stats,
    seam_verdict,
)
from app.schemas import JobParams


def _periodic_height(n: int = 512) -> np.ndarray:
    y, x = np.meshgrid(np.arange(n) / n, np.arange(n) / n, indexing="ij")
    h = np.full((n, n), 0.5, dtype=np.float32)
    terms = [
        (3, 2, 0.20, 0.17),
        (5, 7, 0.12, 0.41),
        (2, 6, 0.10, 0.73),
        (8, 3, 0.06, 0.29),
    ]
    for kx, ky, amp, phase in terms:
        h += amp * np.sin(2 * np.pi * (kx * x + ky * y) + phase)
    return np.clip(h, 0.0, 1.0).astype(np.float32)


def test_size_plan_covers_supported_sizes():
    assert SUPPORTED_SIZES == (64, 128, 256, 512, 768, 1024, 1536, 2048)

    for size in (64, 128, 256):
        plan = size_plan(size)
        assert plan["render_size"] == 512
        assert plan["resampled"] is True
        assert plan["resample_mode"] == "down"
        assert plan["patched"] is False

    for size in (512, 768, 1024):
        plan = size_plan(size)
        assert plan["render_size"] == size
        assert plan["resampled"] is False
        assert plan["resample_mode"] is None
        assert plan["patched"] is (size > 512)

    for size in (1536, 2048):
        plan = size_plan(size)
        assert plan["render_size"] == 1024
        assert plan["resampled"] is True
        assert plan["resample_mode"] == "up"
        assert plan["patched"] is True

    for bad in (0, 32, 100, 384, 4096):
        with pytest.raises(ValueError):
            size_plan(bad)


def test_job_params_size_defaults_and_validation():
    # Old manifests have no size field; they load as 512.
    assert JobParams().size == 512
    assert JobParams(prompt="x", size=64).size == 64
    for bad in (32, 100, 384, 4096):
        with pytest.raises(ValidationError):
            JobParams(prompt="x", size=bad)


def test_periodic_box_blur_matches_naive_mean():
    rng = np.random.default_rng(7)
    a = rng.random((37, 29), dtype=np.float32)
    radius = 5
    expected = np.zeros_like(a)
    for sy in range(-radius, radius + 1):
        for sx in range(-radius, radius + 1):
            expected += np.roll(np.roll(a, sy, axis=0), sx, axis=1)
    expected /= (2 * radius + 1) ** 2
    blurred = _periodic_box_blur(a, radius)
    assert np.allclose(blurred, expected, atol=1e-6)


def test_ao_radii_scale_with_size_and_stay_bounded():
    assert _ao_radii(512) == (4, 12, 28)
    assert _ao_radii(64) == (1, 2, 4)
    assert _ao_radii(2048) == (16, 48, 112)
    for size in (64, 256, 1024):
        ao = derive_ao(_periodic_height(size))
        assert ao.shape == (size, size)
        assert float(ao.min()) >= 0.0 and float(ao.max()) <= 1.0
        stats = seam_stats(ao)
        assert seam_verdict(stats["seam_ratio"], stats["seam_ratio_low"]) == "good", (size, stats)


def test_resample_tileable_keeps_size_mode_and_wrap():
    h = _periodic_height(512)
    gray = Image.fromarray(np.rint(h * 255).astype(np.uint8), mode="L")
    for size in (64, 128, 256, 1536, 2048):
        out = resample_tileable(gray, size)
        assert out.size == (size, size)
        assert out.mode == "L"
        stats = seam_stats(np.asarray(out, dtype=np.float32) / 255.0)
        assert stats["seam_ratio"] < 1.5, (size, stats)
        assert stats["seam_ratio_low"] < 1.2, (size, stats)

    # Plain (clamped-border) upscaling visibly damages the wrap seam; the
    # wrap-aware resampler keeps it seamless.
    plain = gray.resize((2048, 2048), Image.Resampling.LANCZOS)
    wrapped = resample_tileable(gray, 2048)
    plain_stats = seam_stats(np.asarray(plain, dtype=np.float32) / 255.0)
    wrapped_stats = seam_stats(np.asarray(wrapped, dtype=np.float32) / 255.0)
    assert plain_stats["seam_ratio"] > 2.0
    assert wrapped_stats["seam_ratio"] < 1.5

    rgb = Image.fromarray(
        np.repeat(np.rint(h * 255).astype(np.uint8)[..., None], 3, axis=-1),
        mode="RGB",
    )
    out_rgb = resample_tileable(rgb, 128)
    assert out_rgb.size == (128, 128) and out_rgb.mode == "RGB"
    # Same-size requests return the original image untouched.
    assert resample_tileable(gray, 512) is gray
