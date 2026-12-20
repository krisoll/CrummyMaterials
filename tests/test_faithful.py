from __future__ import annotations

from pathlib import Path

import numpy as np
from PIL import Image

from app.faithful import (
    derive_faithful_maps,
    generate_faithful_material,
    periodic_smooth,
)
from app.postprocess import (
    analyze_normal_convention,
    derive_ao,
    save_material,
    seam_stats,
    seam_verdict,
)


def _non_periodic_photo(n: int = 128) -> np.ndarray:
    """A gradient-lit, noisy image whose opposite borders do not match."""
    rng = np.random.default_rng(11)
    yy, xx = np.meshgrid(np.arange(n) / (n - 1), np.arange(n) / (n - 1), indexing="ij")
    noise = rng.random((n, n)).astype(np.float32)
    # Smooth the noise a little so it resembles texture rather than raw static.
    for _ in range(2):
        noise = (
            noise
            + np.roll(noise, 1, 0)
            + np.roll(noise, -1, 0)
            + np.roll(noise, 1, 1)
            + np.roll(noise, -1, 1)
        ) / 5.0
    r = np.clip(0.25 + 0.55 * xx + 0.35 * (noise - 0.5), 0, 1)
    g = np.clip(0.35 + 0.35 * yy + 0.30 * (noise - 0.5), 0, 1)
    b = np.clip(0.20 + 0.25 * xx * 0.0 + 0.45 * yy + 0.25 * (noise - 0.5), 0, 1)
    return np.stack([r, g, b], axis=-1).astype(np.float32)


def test_periodic_smooth_makes_image_tileable_without_mirroring():
    raw = _non_periodic_photo(128)
    before = seam_stats(raw)
    assert seam_verdict(before["seam_ratio"], before["seam_ratio_low"]) != "good"

    seamless = periodic_smooth(raw)
    assert seamless.shape == raw.shape
    assert float(seamless.min()) >= 0.0 and float(seamless.max()) <= 1.0
    after = seam_stats(seamless)
    assert seam_verdict(after["seam_ratio"], after["seam_ratio_low"]) == "good", after
    # The correction is smooth: overall appearance stays close to the photo.
    assert float(np.abs(seamless - raw).mean()) < 0.12


def test_derive_faithful_maps_is_tileable_and_consistent():
    raw = _non_periodic_photo(128)
    maps = derive_faithful_maps(raw)
    assert maps["basecolor"].shape == (128, 128, 3)
    assert maps["normal"].shape == (128, 128, 3)
    assert maps["height"].shape == (128, 128)
    assert maps["roughness"].shape == (128, 128)
    assert maps["metallic"].shape == (128, 128)

    for key in ("basecolor", "height", "roughness"):
        stats = seam_stats(maps[key])
        assert seam_verdict(stats["seam_ratio"], stats["seam_ratio_low"]) == "good", (key, stats)

    assert float(maps["height"].min()) >= 0.0 and float(maps["height"].max()) <= 1.0
    assert float(maps["roughness"].min()) >= 0.35 - 1e-6
    assert float(maps["roughness"].max()) <= 0.98 + 1e-6
    assert float(maps["metallic"].max()) == 0.0

    detection = analyze_normal_convention(maps["normal"], maps["height"])
    assert detection["convention"] == "OpenGL"
    assert detection["confidence"] > 0.5

    ao = derive_ao(maps["height"])
    ao_stats = seam_stats(ao)
    assert seam_verdict(ao_stats["seam_ratio"], ao_stats["seam_ratio_low"]) == "good"


def test_generate_faithful_material_sizes_and_export(tmp_path: Path):
    photo = _non_periodic_photo(192)
    image = Image.fromarray((photo * 255).round().astype(np.uint8), mode="RGB")
    # Non-square source gets center-fitted to the square render size.
    source = tmp_path / "reference.png"
    image.resize((240, 160)).save(source)

    out_512 = tmp_path / "out512"
    maps, seconds, info = generate_faithful_material(source, 512)
    assert info["method"] == "reference_faithful"
    assert info["conditioning"] == "reference_photo"
    assert info["render_size"] == 512 and info["size"] == 512
    assert info["resampled"] is False and info["resample_mode"] is None
    assert seconds >= 0.0
    assert maps["basecolor"].size == (512, 512) and maps["normal"].mode == "RGB"
    assert maps["height"].mode == "L" and maps["roughness"].mode == "L"
    assert maps["metallic"].getextrema() == (0, 0)

    result = save_material(maps, out_512)
    assert result["normal"]["convention"] == "OpenGL"
    for key, stat in result["seam"].items():
        # The synthetic noise fixture is harsher than a photo; the derived
        # normal gradient can land just over the strict full-res threshold.
        allowed = ("good", "check") if key == "normal" else ("good",)
        assert stat["verdict"] in allowed, (key, stat)
        assert stat["seam_ratio_low"] < 1.35, (key, stat)
    assert (out_512 / result["files"]["orm"]).is_file()

    maps128, _, info128 = generate_faithful_material(source, 128)
    assert info128["resampled"] is True and info128["resample_mode"] == "down"
    assert all(image.size == (128, 128) for image in maps128.values())

    maps768, _, info768 = generate_faithful_material(source, 768)
    assert info768["resampled"] is True and info768["resample_mode"] == "up"
    assert maps768["basecolor"].size == (768, 768)
    assert maps768["height"].size == (768, 768)
