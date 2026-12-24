from __future__ import annotations

import io
import zipfile
from pathlib import Path

import numpy as np
import pytest
from PIL import Image

from app.bg_removal import (
    MODEL_REQUIRED_FILES,
    BiRefNetEngine,
    BgModelMissingError,
    apply_mask_alpha,
    decode_image_bytes,
    flatten_rgb,
    model_present,
)
from app.bg_store import (
    BGStore,
    cutout_filename,
    mask_filename,
    process_alpha,
    png_bytes,
    safe_stem,
    validate_edges,
    zip_filename,
)
from app.palette import read_palette_png

PALETTE = [(0, 0, 0), (255, 255, 255), (255, 0, 0), (0, 255, 0)]


def _square_mask(size: int = 32, lo: int = 11, hi: int = 20) -> Image.Image:
    arr = np.zeros((size, size), dtype=np.uint8)
    arr[lo : hi + 1, lo : hi + 1] = 255
    return Image.fromarray(arr, "L")


def _bbox(mask: Image.Image) -> tuple[int, int, int, int]:
    arr = np.asarray(mask)
    ys, xs = np.nonzero(arr > 127)
    assert len(xs) > 0
    return int(xs.min()), int(ys.min()), int(xs.max()), int(ys.max())


def test_flatten_rgb_composites_transparency_on_white():
    image = Image.new("RGBA", (2, 2), (255, 0, 0, 0))
    image.putpixel((0, 0), (0, 255, 0, 255))
    image.putpixel((1, 0), (0, 0, 0, 128))
    rgb = flatten_rgb(image)
    assert rgb.mode == "RGB"
    assert rgb.getpixel((0, 0)) == (0, 255, 0)
    assert rgb.getpixel((1, 1)) == (255, 255, 255)
    r, g, b = rgb.getpixel((1, 0))
    assert 120 <= r <= 135 and 120 <= g <= 135 and 120 <= b <= 135


def test_apply_mask_alpha_resizes_mask_to_image():
    rgb = Image.new("RGB", (8, 6), (10, 20, 30))
    mask = Image.new("L", (1, 1), 255)
    out = apply_mask_alpha(rgb, mask)
    assert out.size == (8, 6)
    assert out.mode == "RGBA"
    assert out.getchannel("A").getextrema() == (255, 255)


def test_decode_image_bytes_accepts_png_and_rejects_garbage():
    buf = io.BytesIO()
    Image.new("RGB", (5, 4), (200, 100, 50)).save(buf, format="PNG")
    image = decode_image_bytes(buf.getvalue())
    assert image.size == (5, 4)

    for bad in (b"", b"not an image"):
        with pytest.raises(ValueError):
            decode_image_bytes(bad)


def test_validate_edges_bounds():
    assert validate_edges(0, 0) == (0, 0.0)
    assert validate_edges(-20, 20.0) == (-20, 20.0)
    assert validate_edges(3, 1.5) == (3, 1.5)
    for erode, feather in ((21, 0), (-21, 0), (0, 20.5), (0, -0.5)):
        with pytest.raises(ValueError):
            validate_edges(erode, feather)
    with pytest.raises(ValueError):
        validate_edges(True, 0)  # type: ignore[arg-type]


def test_process_alpha_erode_shrinks_and_dilate_grows():
    mask = _square_mask()
    raw = _bbox(mask)
    eroded = process_alpha(mask, 2, 0)
    grown = process_alpha(mask, -2, 0)
    assert _bbox(eroded) == (raw[0] + 2, raw[1] + 2, raw[2] - 2, raw[3] - 2)
    assert _bbox(grown) == (raw[0] - 2, raw[1] - 2, raw[2] + 2, raw[3] + 2)
    assert process_alpha(mask, 0, 0).tobytes() == mask.tobytes()


def test_process_alpha_erode_beyond_subject_removes_it():
    mask = Image.new("L", (16, 16), 0)
    mask.putpixel((8, 8), 255)
    gone = process_alpha(mask, 2, 0)
    assert gone.getextrema() == (0, 0)


def test_process_alpha_feather_softens_edge():
    mask = _square_mask()
    soft = process_alpha(mask, 0, 2.0)
    arr = np.asarray(soft)
    assert arr.min() < 255
    assert ((arr > 0) & (arr < 255)).sum() > 20
    assert _bbox(soft) == _bbox(mask)


def test_safe_download_names():
    assert safe_stem("My Photo (final).png") == "My_Photo_final"
    assert safe_stem("") == "image"
    assert safe_stem("../../evil.png") == "evil"
    assert cutout_filename("Cat.JPG") == "Cat-nobg.png"
    assert mask_filename("Cat.JPG") == "Cat-mask.png"
    assert zip_filename("Cat.JPG") == "Cat-cutout.zip"


def test_bg_store_save_render_zip_and_delete(tmp_path: Path):
    store = BGStore(tmp_path / "bg_outputs")
    rgb = Image.new("RGB", (16, 12), (40, 120, 200))
    mask = Image.new("L", (16, 12), 0)
    mask.paste(255, (4, 3, 12, 9))

    meta = store.save(rgb, mask, filename="sample photo.png", seconds=0.1234)
    assert meta["filename"] == "sample photo.png"
    assert (meta["width"], meta["height"]) == (16, 12)
    assert meta["model"] == "BiRefNet-V2-DIS5K"
    assert meta["seconds"] == 0.123
    assert meta["urls"]["cutout"].endswith("/cutout")
    assert store.get_meta(meta["id"])["id"] == meta["id"]
    assert [item["id"] for item in store.list()] == [meta["id"]]

    raw_png, _ = store.cutout_png(meta["id"])
    raw_img = Image.open(io.BytesIO(raw_png))
    assert raw_img.mode == "RGBA" and raw_img.size == (16, 12)
    assert raw_img.getchannel("A").getpixel((0, 0)) == 0
    assert raw_img.getchannel("A").getpixel((5, 4)) == 255
    assert raw_img.getpixel((5, 4)) == (40, 120, 200, 255)

    alpha = np.asarray(Image.open(io.BytesIO(raw_png)).getchannel("A"))
    assert (alpha > 0).sum() == 8 * 6

    eroded_png, _ = store.cutout_png(meta["id"], erode=1)
    eroded = np.asarray(Image.open(io.BytesIO(eroded_png)).getchannel("A"))
    assert (eroded > 127).sum() == 6 * 4

    grown_png, _ = store.cutout_png(meta["id"], erode=-1)
    grown = np.asarray(Image.open(io.BytesIO(grown_png)).getchannel("A"))
    assert (grown > 127).sum() == 10 * 8

    soft_png, _ = store.cutout_png(meta["id"], erode=0, feather=1.5)
    soft_alpha = np.asarray(Image.open(io.BytesIO(soft_png)).getchannel("A"))
    assert ((soft_alpha > 0) & (soft_alpha < 255)).sum() > 0

    mask_png, _ = store.mask_png(meta["id"], erode=2)
    mask_arr = np.asarray(Image.open(io.BytesIO(mask_png)))
    assert mask_arr.shape == (12, 16) and mask_arr.max() == 255

    archive, _meta, filename = store.archive_zip(meta["id"], erode=1)
    assert filename == "sample_photo-cutout.zip"
    with zipfile.ZipFile(io.BytesIO(archive)) as zf:
        assert sorted(zf.namelist()) == ["sample_photo-mask.png", "sample_photo-nobg.png"]
        cutout = Image.open(io.BytesIO(zf.read("sample_photo-nobg.png")))
        assert cutout.mode == "RGBA" and cutout.size == (16, 12)

    assert store.delete(meta["id"]) is True
    assert store.list() == []
    with pytest.raises(KeyError):
        store.get_meta(meta["id"])


def test_bg_store_rejects_invalid_ids(tmp_path: Path):
    store = BGStore(tmp_path)
    for bad in ("../escape", "abc", "20260101-000000-zzzz", ""):
        with pytest.raises(KeyError):
            store.get_meta(bad)
        with pytest.raises(KeyError):
            store.load(bad)
    assert png_bytes(Image.new("RGB", (2, 2), (1, 2, 3))).startswith(b"\x89PNG")


def _gradient_rgb(width: int = 16, height: int = 12) -> Image.Image:
    arr = np.zeros((height, width, 3), dtype=np.uint8)
    arr[:, :, 0] = np.linspace(0, 255, width, dtype=np.uint8)[None, :]
    arr[:, :, 1] = np.linspace(0, 255, height, dtype=np.uint8)[:, None]
    arr[:, :, 2] = 96
    return Image.fromarray(arr, "RGB")


def _cutout_mask(width: int = 16, height: int = 12) -> Image.Image:
    mask = Image.new("L", (width, height), 0)
    mask.paste(255, (4, 3, width - 4, height - 3))
    return mask


def _visible_palette_colors(image: Image.Image) -> set[tuple[int, int, int]]:
    arr = np.asarray(image.convert("RGBA"))
    opaque = arr[arr[:, :, 3] == 255][:, :3]
    return {tuple(int(v) for v in row) for row in np.unique(opaque, axis=0)}


def test_bg_palette_preview_uses_palette_colors_and_preserves_alpha(tmp_path: Path):
    store = BGStore(tmp_path)
    rgb = _gradient_rgb()
    mask = _cutout_mask()
    meta = store.save(rgb, mask, filename="photo.png", seconds=0.2)
    rid = meta["id"]

    preview_bytes = store.preview_palette_png(
        rid, PALETTE, "bayer8", 1, 1.0, erode=1, feather=0.0
    )
    preview = Image.open(io.BytesIO(preview_bytes))
    assert preview.mode == "RGBA" and preview.size == (16, 12)
    assert _visible_palette_colors(preview) <= set(PALETTE)
    assert len(_visible_palette_colors(preview)) >= 2
    expected_alpha = process_alpha(mask, 1, 0.0)
    assert preview.getchannel("A").tobytes() == expected_alpha.tobytes()

    # Preview never writes disk state.
    meta_after = store.get_meta(rid)
    assert meta_after["palette"] is None
    assert not (tmp_path / rid / "palette.png").exists()

    for pattern, strength in (("none", 1.0), ("bayer8", 0.0), ("dots", 0.5)):
        data = store.preview_palette_png(rid, PALETTE, pattern, 2, strength)
        image = Image.open(io.BytesIO(data))
        assert _visible_palette_colors(image) <= set(PALETTE)
        assert image.getchannel("A").tobytes() == mask.tobytes()

    with pytest.raises(ValueError):
        store.preview_palette_png(rid, PALETTE, "bogus", 1, 1.0)
    with pytest.raises(ValueError):
        store.preview_palette_png(rid, PALETTE, "bayer8", 99, 1.0)
    with pytest.raises(ValueError):
        store.preview_palette_png(rid, PALETTE, "bayer8", 1, 2.0)
    with pytest.raises(ValueError):
        store.preview_palette_png(rid, [], "bayer8", 1, 1.0)
    with pytest.raises(ValueError):
        store.preview_palette_png(rid, PALETTE, "bayer8", 1, 1.0, erode=99)


def test_bg_palette_apply_persists_zip_thumb_and_reset(tmp_path: Path):
    store = BGStore(tmp_path)
    rgb = _gradient_rgb()
    mask = _cutout_mask()
    meta = store.save(rgb, mask, filename="photo.png", seconds=0.5)
    rid = meta["id"]
    raw_cutout = Image.open(io.BytesIO(store.cutout_png(rid, 0, 0)[0]))
    assert len(_visible_palette_colors(raw_cutout)) > len(PALETTE)
    plain_thumb = (tmp_path / rid / "thumb.png").read_bytes()
    assert meta["palette"] is None and meta["urls"]["palette"].endswith("/palette")

    applied = store.apply_palette(rid, PALETTE, "bayer8", 2, 0.5)
    assert applied["palette"]["colors"] == 4
    assert applied["palette"]["pattern"] == "bayer8"
    assert applied["palette"]["scale"] == 2
    assert applied["palette"]["strength"] == 0.5
    assert applied["palette"]["seconds"] >= 0
    assert "?v=" in applied["palette"]["url"]
    assert "?v=" in applied["urls"]["thumb"]
    assert read_palette_png(tmp_path / rid / "palette.png") == PALETTE
    with Image.open(tmp_path / rid / "palette.png") as strip:
        assert strip.mode == "RGB" and strip.size == (4, 1)
    assert (tmp_path / rid / "thumb.png").read_bytes() != plain_thumb

    cut_bytes, _ = store.cutout_png(rid, erode=1, feather=0.0)
    cut = Image.open(io.BytesIO(cut_bytes))
    assert cut.mode == "RGBA" and cut.size == (16, 12)
    assert _visible_palette_colors(cut) <= set(PALETTE)
    assert len(_visible_palette_colors(cut)) >= 2
    assert cut.getchannel("A").tobytes() == process_alpha(mask, 1, 0.0).tobytes()

    preview_bytes = store.preview_palette_png(
        rid, PALETTE, "bayer8", 2, 0.5, erode=1, feather=0.0
    )
    assert np.array_equal(
        np.asarray(Image.open(io.BytesIO(preview_bytes))), np.asarray(cut)
    )

    archive, _m, name = store.archive_zip(rid, erode=1)
    assert name == "photo-cutout.zip"
    with zipfile.ZipFile(io.BytesIO(archive)) as zf:
        assert sorted(zf.namelist()) == ["palette.png", "photo-mask.png", "photo-nobg.png"]
        zc = Image.open(io.BytesIO(zf.read("photo-nobg.png")))
        assert _visible_palette_colors(zc) <= set(PALETTE)
        zp = Image.open(io.BytesIO(zf.read("palette.png")))
        assert zp.size == (4, 1)

    # Applied palette persists across a fresh store instance (reload).
    store2 = BGStore(tmp_path)
    reloaded = store2.get_meta(rid)
    assert reloaded["palette"]["colors"] == 4
    assert reloaded["palette"]["pattern"] == "bayer8"
    assert reloaded["palette"]["scale"] == 2
    reloaded_cut = Image.open(io.BytesIO(store2.cutout_png(rid)[0]))
    assert _visible_palette_colors(reloaded_cut) <= set(PALETTE)

    # Invalid apply leaves the saved palette untouched.
    with pytest.raises(ValueError):
        store.apply_palette(rid, PALETTE, "bogus", 1, 1.0)
    assert store.get_meta(rid)["palette"]["pattern"] == "bayer8"
    assert (tmp_path / rid / "palette.png").is_file()

    # Reset restores original pixels, removes palette.png and the ZIP strip.
    reset = store.reset_palette(rid)
    assert reset["palette"] is None
    assert "?v=" in reset["urls"]["thumb"]
    assert not (tmp_path / rid / "palette.png").exists()
    restored = Image.open(io.BytesIO(store.cutout_png(rid, 0, 0)[0]))
    assert np.array_equal(np.asarray(restored), np.asarray(raw_cutout))
    archive3, _m, _n = store.archive_zip(rid)
    with zipfile.ZipFile(io.BytesIO(archive3)) as zf:
        assert sorted(zf.namelist()) == ["photo-mask.png", "photo-nobg.png"]
    assert BGStore(tmp_path).get_meta(rid)["palette"] is None

    # Reset is safe to repeat; missing results raise KeyError.
    assert store.reset_palette(rid)["palette"] is None
    for missing in ("20260101-000000-dead", "../escape"):
        with pytest.raises(KeyError):
            store.apply_palette(missing, PALETTE)
        with pytest.raises(KeyError):
            store.reset_palette(missing)
        with pytest.raises(KeyError):
            store.preview_palette_png(missing, PALETTE)


def test_model_present_requires_birefnet_v2_files(tmp_path: Path):
    assert not model_present(tmp_path)
    for rel in MODEL_REQUIRED_FILES:
        path = tmp_path / rel
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(b"x")
    assert model_present(tmp_path)


def test_engine_reports_missing_birefnet_model(tmp_path: Path):
    engine = BiRefNetEngine(model_dir=tmp_path, deps_dir=tmp_path / "bg-v2-deps")
    status = engine.status()
    assert status["model"] == "BiRefNet-V2-DIS5K"
    assert status["state"] == "missing"
    assert status["model_present"] is False
    assert status["deps_present"] is False
    with pytest.raises(BgModelMissingError):
        engine.start_load()


def test_bounded_dependency_pins_for_hub_fix_and_bg_v2():
    root = Path(__file__).resolve().parent.parent
    requirements = (root / "requirements.txt").read_text(encoding="utf-8")
    assert "huggingface_hub==0.25.2" in requirements
    bg_requirements = (root / "requirements-bg-v2.txt").read_text(encoding="utf-8")
    for token in (
        "transformers==4.49.0",
        "huggingface_hub==0.36.0",
        "tokenizers==0.21.4",
        "timm==1.0.30",
        "einops==0.8.2",
    ):
        assert token in bg_requirements
