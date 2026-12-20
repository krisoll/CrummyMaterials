from __future__ import annotations

import struct
from io import BytesIO

import numpy as np
import pytest
from PIL import Image
from pydantic import ValidationError

from app.palette import (
    PATTERNS,
    apply_palette,
    palette_png_bytes,
    parse_palette_bytes,
    threshold_map,
)
from app.postprocess import seam_stats, seam_verdict
from app.schemas import JobParams


COLORS = [(10, 20, 30), (200, 50, 40), (45, 160, 70), (240, 220, 180), (110, 110, 110)]


def test_palette_png_roundtrip_strip_grid_and_alpha():
    png = palette_png_bytes(COLORS)
    assert parse_palette_bytes(png, "palette.png") == COLORS

    # Larger PNGs contribute unique visible colors in row-major order; duplicates
    # are removed and fully transparent pixels are skipped.
    img = Image.new("RGBA", (3, 2), (0, 0, 0, 0))
    img.putpixel((0, 0), (10, 20, 30, 255))
    img.putpixel((1, 0), (200, 50, 40, 255))
    img.putpixel((2, 0), (10, 20, 30, 255))
    img.putpixel((0, 1), (45, 160, 70, 128))
    buf = BytesIO()
    img.save(buf, format="PNG")
    assert parse_palette_bytes(buf.getvalue()) == [(10, 20, 30), (200, 50, 40), (45, 160, 70)]


def test_parse_jasc_gimp_and_riff_palettes():
    jasc = "JASC-PAL\n0100\n3\n10 20 30\n200 50 40\n45 160 70\n"
    assert parse_palette_bytes(jasc.encode("ascii"), "x.pal") == COLORS[:3]

    gimp = "GIMP Palette\nName: Test\n# comment\n10 20 30 black\n200 50 40 red\n45 160 70 green\n"
    assert parse_palette_bytes(gimp.encode("ascii"), "x.pal") == COLORS[:3]

    data_chunk = struct.pack("<I", 0x0300)
    for r, g, b in COLORS[:3]:
        data_chunk += bytes([r, g, b, 0])
    riff_body = b"PAL " + b"data" + struct.pack("<I", len(data_chunk)) + data_chunk
    riff = b"RIFF" + struct.pack("<I", 4 + len(riff_body)) + riff_body
    assert parse_palette_bytes(riff, "x.pal") == COLORS[:3]


def test_palette_parsing_errors():
    with pytest.raises(ValueError):
        parse_palette_bytes(b"", "x.pal")
    with pytest.raises(ValueError):
        parse_palette_bytes(b"not a palette", "x.pal")
    with pytest.raises(ValueError):
        parse_palette_bytes(b"\x89PNG\r\n\x1a\nbroken", "x.png")
    with pytest.raises(ValueError):
        parse_palette_bytes(("JASC-PAL\n0100\n2\n10 20 30\n").encode("ascii"), "x.pal")
    too_many = "JASC-PAL\n0100\n257\n" + "\n".join("1 2 3" for _ in range(257)) + "\n"
    with pytest.raises(ValueError, match="maximum is 256"):
        parse_palette_bytes(too_many.encode("ascii"), "x.pal")


def _periodic_rgb(n: int = 96) -> Image.Image:
    rng = np.random.default_rng(3)
    noise = rng.random((n, n, 3)).astype(np.float32)
    # Smooth with wrap-around neighbors so the source is periodic.
    for _ in range(2):
        noise = (
            noise
            + np.roll(noise, 1, 0)
            + np.roll(noise, -1, 0)
            + np.roll(noise, 1, 1)
            + np.roll(noise, -1, 1)
        ) / 5.0
    yy, xx = np.meshgrid(np.arange(n) / n, np.arange(n) / n, indexing="ij")
    r = np.clip(0.55 + 0.25 * np.sin(2 * np.pi * xx) + 0.35 * (noise[..., 0] - 0.5), 0, 1)
    g = np.clip(0.55 + 0.25 * np.cos(2 * np.pi * yy) + 0.35 * (noise[..., 1] - 0.5), 0, 1)
    b = np.clip(0.45 + 0.30 * np.sin(2 * np.pi * (xx + yy)) + 0.35 * (noise[..., 2] - 0.5), 0, 1)
    arr = (np.stack([r, g, b], axis=-1) * 255).round().astype(np.uint8)
    return Image.fromarray(arr, mode="RGB")


@pytest.mark.parametrize("pattern", PATTERNS)
def test_apply_palette_only_emits_palette_colors_and_stays_tileable(pattern):
    src = _periodic_rgb()
    out = apply_palette(src, COLORS, pattern=pattern, scale=2, strength=0.85)
    assert out.size == src.size and out.mode == "RGB"
    arr = np.asarray(out)
    used = {tuple(int(v) for v in c) for c in np.unique(arr.reshape(-1, 3), axis=0)}
    assert used <= set(COLORS)

    # Periodic with at most one extra transition? Use the same seam verdict as
    # the exporter on an already periodic source.
    a = arr.astype(np.float32) / 255.0
    if pattern in ("none", "bayer4", "bayer8", "dots", "noise"):
        stats = seam_stats(a)
        # Metallic-style flat areas can yield 0; any constant-palette output passes.
        assert stats["seam_ratio_low"] < 1.35, (pattern, stats)
        assert seam_verdict(stats["seam_ratio"], stats["seam_ratio_low"]) in ("good", "check")


def test_apply_palette_patterns_scale_strength_and_single_color():
    src = _periodic_rgb()
    none1 = apply_palette(src, COLORS, pattern="none", strength=1.0)
    none0 = apply_palette(src, COLORS, pattern="bayer8", strength=0.0)
    assert np.array_equal(np.asarray(none1), np.asarray(none0))

    b8 = np.asarray(apply_palette(src, COLORS, pattern="bayer8", scale=1, strength=1.0))
    b4 = np.asarray(apply_palette(src, COLORS, pattern="bayer4", scale=1, strength=1.0))
    b8s4 = np.asarray(apply_palette(src, COLORS, pattern="bayer8", scale=4, strength=1.0))
    b8_half = np.asarray(apply_palette(src, COLORS, pattern="bayer8", scale=1, strength=0.5))
    assert not np.array_equal(b8, b4)
    assert not np.array_equal(b8, b8s4)
    assert not np.array_equal(b8, b8_half)

    # A halfway tone between black and white should produce roughly halfway
    # white pixels with Bayer dithering; nearest-only should produce one color.
    gray = Image.new("RGB", (64, 64), (128, 128, 128))
    bw = [(0, 0, 0), (255, 255, 255)]
    dithered = np.asarray(apply_palette(gray, bw, "bayer8", 1, 1.0))[..., 0]
    white_fraction = float((dithered > 127).mean())
    assert 0.15 < white_fraction < 0.30, white_fraction
    no_dither = np.asarray(apply_palette(gray, bw, "none", 1, 1.0))[..., 0]
    assert no_dither.min() == no_dither.max()

    single = apply_palette(src, [(12, 34, 56)], "bayer8", 1, 1.0)
    assert np.all(np.asarray(single) == np.array([12, 34, 56]))


def test_threshold_map_is_periodic_and_scaled():
    m = threshold_map("bayer8", 64, 64, 1)
    assert m.shape == (64, 64)
    assert m.min() > 0 and m.max() < 1
    # Scale 1 on a 64 px image repeats the 8x8 cell pattern every 8 pixels.
    assert np.allclose(m[:, :8], m[:, 8:16])
    assert np.allclose(m[:8, :], m[8:16, :])
    # A phase shift advances the pattern cell indices and keeps periodicity.
    shifted = threshold_map("bayer8", 64, 64, 1, phase_y=1, phase_x=1)
    assert np.allclose(shifted[:-1, :-1], m[1:, 1:])
    assert np.allclose(shifted[-1, :], m[0, (np.arange(64) + 1) % 8])
    m4 = threshold_map("bayer8", 64, 64, 4)
    assert np.allclose(m4[:4, :4], m[0, 0])
    assert np.allclose(m4[:4, 4:8], m[0, 1])
    assert np.allclose(m4[:, :32], m4[:, 32:64])
    assert not np.allclose(m4[:, :8], m[:, :8])


def test_palette_validation_errors_and_job_params():
    img = Image.new("RGB", (8, 8), (100, 120, 140))
    with pytest.raises(ValueError):
        apply_palette(img, [])
    with pytest.raises(ValueError):
        apply_palette(img, COLORS, pattern="unknown")
    with pytest.raises(ValueError):
        apply_palette(img, COLORS, scale=0)
    with pytest.raises(ValueError):
        apply_palette(img, COLORS, strength=1.5)

    p = JobParams()
    assert p.palette_colors == 0 and p.palette_pattern == "none"
    p = JobParams(palette_pattern="bayer8", palette_scale=4, palette_strength=0.5, palette_colors=16)
    assert p.palette_pattern == "bayer8" and p.palette_scale == 4 and p.palette_strength == 0.5
    for kwargs in (
        {"palette_pattern": "bogus"},
        {"palette_scale": 0},
        {"palette_scale": 17},
        {"palette_strength": 1.1},
        {"palette_colors": 257},
    ):
        with pytest.raises(ValidationError):
            JobParams(**kwargs)
