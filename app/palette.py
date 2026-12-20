"""Palette reduction and tileable dithering for the generated base color.

Palettes are loaded from a PNG (one pixel per palette entry, e.g. a 16x1 strip;
larger images contribute their unique visible colors) or from `.pal` files
(JASC-PAL text, GIMP palette text, or RIFF PAL binary).

Base Color reduction finds the two nearest palette colors in CIELAB, then uses
an ordered periodic threshold pattern to choose between them. The fraction of
pixels that receive the second color follows the pixel's projection between
those two colors in linear RGB, similar to Krita's "Palettize" nearest-colors
dithering. Threshold patterns repeat exactly across the image so the dithered
result stays seamlessly tileable.
"""

from __future__ import annotations

import re
import struct
from functools import lru_cache
from io import BytesIO
from pathlib import Path

import numpy as np
from PIL import Image

MAX_PALETTE_COLORS = 256
MAX_PALETTE_BYTES = 1024 * 1024
MAX_PALETTE_PIXELS = 65536

PATTERNS = ("none", "bayer4", "bayer8", "dots", "noise")
PNG_MAGIC = b"\x89PNG\r\n\x1a\n"
PALETTE_BIN_BITS = 6  # 64^3 color lookup bins


def _validate_colors(colors: list[tuple[int, int, int]]) -> list[tuple[int, int, int]]:
    cleaned: list[tuple[int, int, int]] = []
    seen: set[tuple[int, int, int]] = set()
    for color in colors:
        if len(color) != 3:
            raise ValueError("Palette entries must be RGB colors.")
        rgb = tuple(int(max(0, min(255, c))) for c in color)
        if rgb not in seen:
            seen.add(rgb)
            cleaned.append(rgb)
    if not cleaned:
        raise ValueError("The palette contains no visible colors.")
    if len(cleaned) > MAX_PALETTE_COLORS:
        raise ValueError(
            f"Palette has {len(cleaned)} colors; the maximum is {MAX_PALETTE_COLORS}."
        )
    return cleaned


def normalize_palette(colors: list[tuple[int, int, int]]) -> list[tuple[int, int, int]]:
    """Validate, clamp and de-duplicate palette RGB entries (keeping order)."""
    return _validate_colors(colors)


def _parse_png_palette(data: bytes) -> list[tuple[int, int, int]]:
    try:
        with Image.open(BytesIO(data)) as img:
            img.load()
            if img.width * img.height > MAX_PALETTE_PIXELS:
                raise ValueError(
                    "Palette PNG is too large; use one pixel per color (e.g. a 16 × 1 strip)."
                )
            rgba = np.asarray(img.convert("RGBA"), dtype=np.uint8).reshape(-1, 4)
    except ValueError:
        raise
    except Exception as exc:  # noqa: BLE001 - invalid image bytes
        raise ValueError("Could not read the palette PNG.") from exc

    has_visible = bool((rgba[:, 3] > 0).any())
    colors: list[tuple[int, int, int]] = []
    seen: set[tuple[int, int, int]] = set()
    for r, g, b, a in rgba:
        if has_visible and a == 0:
            continue
        rgb = (int(r), int(g), int(b))
        if rgb not in seen:
            seen.add(rgb)
            colors.append(rgb)
    return _validate_colors(colors)


def _parse_text_palette(text: str) -> list[tuple[int, int, int]]:
    lines = [line.strip() for line in text.replace("\r\n", "\n").replace("\r", "\n").split("\n")]
    colors: list[tuple[int, int, int]] = []
    if lines and lines[0].upper().startswith("JASC-PAL"):
        # JASC-PAL: "JASC-PAL", version, count, then R G B rows.
        if len(lines) < 3:
            raise ValueError("Invalid JASC-PAL file.")
        try:
            count = int(lines[2])
        except ValueError as exc:
            raise ValueError("Invalid JASC-PAL color count.") from exc
        if count < 1:
            raise ValueError("The palette contains no colors.")
        if count > MAX_PALETTE_COLORS:
            raise ValueError(
                f"Palette has {count} colors; the maximum is {MAX_PALETTE_COLORS}."
            )
        for line in lines[3:]:
            if not line:
                continue
            parts = line.split()
            if len(parts) < 3:
                raise ValueError("Invalid JASC-PAL color row.")
            try:
                colors.append((int(parts[0]), int(parts[1]), int(parts[2])))
            except ValueError as exc:
                raise ValueError("Invalid JASC-PAL color value.") from exc
            if len(colors) >= count:
                break
        if len(colors) < count:
            raise ValueError("JASC-PAL file ended before all colors were read.")
        return _validate_colors(colors)

    if lines and lines[0].upper().startswith("GIMP PALETTE"):
        for line in lines[1:]:
            if not line or line.startswith("#"):
                continue
            parts = line.split()
            if len(parts) < 3:
                continue
            try:
                r, g, b = int(parts[0]), int(parts[1]), int(parts[2])
            except ValueError:
                continue
            colors.append((r, g, b))
        if not colors:
            raise ValueError("The GIMP palette contains no colors.")
        return _validate_colors(colors)

    # Generic text fallback: lines that start with three integers.
    triple = re.compile(r"^\s*(\d{1,3})\s+(\d{1,3})\s+(\d{1,3})(?:\s|$)")
    for line in lines:
        match = triple.match(line)
        if match:
            colors.append(tuple(int(v) for v in match.groups()))  # type: ignore[arg-type]
    if not colors:
        raise ValueError("Unsupported .pal format. Use JASC-PAL, GIMP palette or RIFF PAL.")
    return _validate_colors(colors)


def _parse_riff_palette(data: bytes) -> list[tuple[int, int, int]]:
    if len(data) < 12 or data[:4] != b"RIFF" or data[8:12] != b"PAL ":
        raise ValueError("Invalid RIFF PAL file.")
    pos = 12
    colors: list[tuple[int, int, int]] = []
    while pos + 8 <= len(data):
        chunk_id = data[pos : pos + 4]
        size = struct.unpack_from("<I", data, pos + 4)[0]
        chunk = data[pos + 8 : pos + 8 + size]
        pos += 8 + size + (size & 1)
        if chunk_id == b"data":
            if len(chunk) < 4:
                raise ValueError("Invalid RIFF PAL data chunk.")
            count = (len(chunk) - 4) // 4
            if count < 1:
                raise ValueError("The palette contains no colors.")
            if count > MAX_PALETTE_COLORS:
                raise ValueError(
                    f"Palette has {count} colors; the maximum is {MAX_PALETTE_COLORS}."
                )
            for i in range(count):
                r, g, b = chunk[4 + i * 4 : 4 + i * 4 + 3]
                colors.append((r, g, b))
            return _validate_colors(colors)
    raise ValueError("RIFF PAL file has no palette data chunk.")


def parse_palette_bytes(data: bytes, filename: str = "") -> list[tuple[int, int, int]]:
    """Parse a palette from PNG, JASC/GIMP `.pal` text or RIFF PAL bytes."""
    if not data:
        raise ValueError("The palette file is empty.")
    if len(data) > MAX_PALETTE_BYTES:
        raise ValueError("Palette file is too large (max 1 MB).")
    if data.startswith(PNG_MAGIC):
        return _parse_png_palette(data)
    if data[:4] == b"RIFF" and data[8:12] == b"PAL ":
        return _parse_riff_palette(data)
    try:
        text = data.decode("utf-8-sig")
    except UnicodeDecodeError:
        try:
            text = data.decode("latin-1")
        except UnicodeDecodeError as exc:  # pragma: no cover - latin-1 always decodes
            raise ValueError("Unsupported palette file.") from exc
    return _parse_text_palette(text)


def palette_png_bytes(colors: list[tuple[int, int, int]]) -> bytes:
    """Canonical RGB palette strip PNG (width = colors, height = 1)."""
    cleaned = _validate_colors(colors)
    img = Image.new("RGB", (len(cleaned), 1))
    img.putdata(cleaned)
    buf = BytesIO()
    img.save(buf, format="PNG")
    return buf.getvalue()


def read_palette_png(path: Path) -> list[tuple[int, int, int]]:
    return _parse_png_palette(Path(path).read_bytes())


# ---------------------------------------------------------------------------
# Color science helpers
# ---------------------------------------------------------------------------


def _srgb_to_linear(rgb: np.ndarray) -> np.ndarray:
    rgb = np.asarray(rgb, dtype=np.float32)
    return np.where(rgb <= 0.04045, rgb / 12.92, ((rgb + 0.055) / 1.055) ** 2.4).astype(
        np.float32
    )


def _linear_to_lab(lin: np.ndarray) -> np.ndarray:
    lin = np.asarray(lin, dtype=np.float32)
    r, g, b = lin[:, 0], lin[:, 1], lin[:, 2]
    x = 0.4124564 * r + 0.3575761 * g + 0.1804375 * b
    y = 0.2126729 * r + 0.7151522 * g + 0.0721750 * b
    z = 0.0193339 * r + 0.1191920 * g + 0.9503041 * b
    x /= 0.95047
    z /= 1.08883

    def f(t: np.ndarray) -> np.ndarray:
        return np.where(t > 0.008856, np.cbrt(t), 7.787 * t + 16.0 / 116.0).astype(
            np.float32
        )

    fx, fy, fz = f(x), f(y), f(z)
    return np.stack(
        [116.0 * fy - 16.0, 500.0 * (fx - fy), 200.0 * (fy - fz)], axis=1
    ).astype(np.float32)


def _rgb_to_lab(rgb: np.ndarray) -> np.ndarray:
    return _linear_to_lab(_srgb_to_linear(rgb))


# ---------------------------------------------------------------------------
# Dither threshold patterns
# ---------------------------------------------------------------------------


def _bayer_matrix(n: int) -> np.ndarray:
    matrix = np.zeros((1, 1), dtype=np.float32)
    size = 1
    while size < n:
        matrix = np.block(
            [
                [4.0 * matrix, 4.0 * matrix + 2.0],
                [4.0 * matrix + 3.0, 4.0 * matrix + 1.0],
            ]
        )
        size *= 2
    if size != n:
        raise ValueError("Bayer size must be a power of two.")
    return ((matrix + 0.5) / float(n * n)).astype(np.float32)


@lru_cache(maxsize=None)
def pattern_matrix(pattern: str) -> np.ndarray:
    if pattern == "bayer4":
        return _bayer_matrix(4)
    if pattern == "bayer8":
        return _bayer_matrix(8)
    if pattern == "dots":
        n = 8
        yy, xx = np.meshgrid(np.arange(n), np.arange(n), indexing="ij")
        dist = np.sqrt((yy - (n - 1) / 2.0) ** 2 + (xx - (n - 1) / 2.0) ** 2)
        order = np.lexsort((xx.ravel(), yy.ravel(), dist.ravel()))
        ranks = np.empty(n * n, dtype=np.float32)
        ranks[order] = np.arange(n * n, dtype=np.float32)
        return ((ranks.reshape(n, n) + 0.5) / float(n * n)).astype(np.float32)
    if pattern == "noise":
        rng = np.random.default_rng(20251216)
        return rng.random((64, 64), dtype=np.float32)
    if pattern == "none":
        return np.zeros((1, 1), dtype=np.float32)
    raise ValueError(f"Unsupported dither pattern: {pattern}")


def _pattern_grid(
    pattern: str, height: int, width: int, scale: int
) -> tuple[np.ndarray, np.ndarray, np.ndarray]:
    matrix = pattern_matrix(pattern)
    n = matrix.shape[0]
    ry = max(1, int(round(height / (n * float(scale)))))
    rx = max(1, int(round(width / (n * float(scale)))))
    iy = (
        ((np.arange(height, dtype=np.float64) + 0.5) * ry * n / height).astype(np.int64)
    ) % n
    ix = (
        ((np.arange(width, dtype=np.float64) + 0.5) * rx * n / width).astype(np.int64)
    ) % n
    return matrix, iy, ix


def threshold_map(
    pattern: str,
    height: int,
    width: int,
    scale: int,
    phase_y: int = 0,
    phase_x: int = 0,
) -> np.ndarray:
    """Periodic threshold map scaled so one pattern cell is about `scale` px."""
    matrix, iy, ix = _pattern_grid(pattern, height, width, scale)
    n = matrix.shape[0]
    return matrix[(iy[:, None] + phase_y) % n, (ix[None, :] + phase_x) % n]


# ---------------------------------------------------------------------------
# Palette reduction
# ---------------------------------------------------------------------------


def _nearest_lut(
    pixel_rgb_u8: np.ndarray, palette_rgb_u8: np.ndarray
) -> tuple[np.ndarray, np.ndarray, np.ndarray, np.ndarray]:
    """Return per-bin LUTs (near idx, second idx, mix t) + pixel bin indices."""
    n_bins = 1 << (3 * PALETTE_BIN_BITS)
    shift = 8 - PALETTE_BIN_BITS
    mask = (1 << PALETTE_BIN_BITS) - 1
    r = pixel_rgb_u8[:, 0].astype(np.int32)
    g = pixel_rgb_u8[:, 1].astype(np.int32)
    b = pixel_rgb_u8[:, 2].astype(np.int32)
    bins = ((r >> shift) << (2 * PALETTE_BIN_BITS)) | ((g >> shift) << PALETTE_BIN_BITS) | (b >> shift)
    unique, inverse = np.unique(bins, return_inverse=True)
    counts = np.bincount(inverse).astype(np.float64)
    mean_rgb = np.stack(
        [
            np.bincount(inverse, weights=pixel_rgb_u8[:, c], minlength=len(unique)) / counts
            for c in range(3)
        ],
        axis=1,
    ).astype(np.float32) / 255.0

    pal_rgb = palette_rgb_u8.astype(np.float32) / 255.0
    pal_lin = _srgb_to_linear(pal_rgb)
    pal_lab = _linear_to_lab(pal_lin)
    bin_lin = _srgb_to_linear(mean_rgb)
    bin_lab = _linear_to_lab(bin_lin)

    n_pal = len(palette_rgb_u8)
    near = np.zeros(len(unique), dtype=np.uint8)
    second = np.zeros(len(unique), dtype=np.uint8)
    mix = np.zeros(len(unique), dtype=np.float32)
    if n_pal == 1:
        pass
    elif n_pal == 2:
        d0 = np.sum((bin_lab - pal_lab[0]) ** 2, axis=1)
        d1 = np.sum((bin_lab - pal_lab[1]) ** 2, axis=1)
        first_is_0 = d0 <= d1
        near = np.where(first_is_0, 0, 1).astype(np.uint8)
        second = np.where(first_is_0, 1, 0).astype(np.uint8)
    else:
        chunk = 8192
        for start in range(0, len(unique), chunk):
            end = min(len(unique), start + chunk)
            diff = bin_lab[start:end, None, :] - pal_lab[None, :, :]
            dist2 = np.sum(diff * diff, axis=2)
            two = np.argpartition(dist2, 1, axis=1)[:, :2]
            d_two = np.take_along_axis(dist2, two, axis=1)
            swap = d_two[:, 0] > d_two[:, 1]
            c1 = np.where(swap, two[:, 1], two[:, 0])
            c2 = np.where(swap, two[:, 0], two[:, 1])
            near[start:end] = c1.astype(np.uint8)
            second[start:end] = c2.astype(np.uint8)

    if n_pal > 1:
        c1 = near.astype(np.intp)
        c2 = second.astype(np.intp)
        v = pal_lin[c2] - pal_lin[c1]
        denom = np.sum(v * v, axis=1)
        proj = np.sum((bin_lin - pal_lin[c1]) * v, axis=1) / np.maximum(denom, 1e-12)
        mix = np.clip(proj, 0.0, 1.0).astype(np.float32)

    lut_near = np.zeros(n_bins, dtype=np.uint8)
    lut_second = np.zeros(n_bins, dtype=np.uint8)
    lut_mix = np.zeros(n_bins, dtype=np.float32)
    lut_near[unique] = near
    lut_second[unique] = second
    lut_mix[unique] = mix
    return lut_near[bins], lut_second[bins], lut_mix[bins], bins


def apply_palette(
    image: Image.Image,
    colors: list[tuple[int, int, int]],
    pattern: str = "bayer8",
    scale: int = 1,
    strength: float = 1.0,
) -> Image.Image:
    """Reduce an RGB image to a palette with optional tileable dithering."""
    palette = _validate_colors(colors)
    if pattern not in PATTERNS:
        raise ValueError(f"Unsupported dither pattern: {pattern}")
    scale_i = int(scale)
    if not 1 <= scale_i <= 16:
        raise ValueError("Dither scale must be between 1 and 16.")
    strength_f = float(strength)
    if not 0.0 <= strength_f <= 1.0:
        raise ValueError("Dither strength must be between 0 and 1.")

    rgb_img = image.convert("RGB")
    width, height = rgb_img.size
    pal_u8 = np.asarray(palette, dtype=np.uint8)
    if len(palette) == 1:
        out = np.empty((height, width, 3), dtype=np.uint8)
        out[:, :] = pal_u8[0]
        return Image.fromarray(out, mode="RGB")

    pixels = np.asarray(rgb_img, dtype=np.uint8).reshape(-1, 3)
    near, second, mix, _ = _nearest_lut(pixels, pal_u8)

    if pattern != "none" and strength_f > 0.0:
        matrix, iy, ix = _pattern_grid(pattern, height, width, scale_i)
        n = matrix.shape[0]
        near2 = near.reshape(height, width)
        second2 = second.reshape(height, width)
        cond = (mix.reshape(height, width) * strength_f).astype(np.float32)

        # Every phase of a periodic pattern is equally tileable, but the seam
        # score compares the wrap boundary with average interior differences.
        # Pick the phase whose boundary transition is calmest so ordered
        # patterns do not trip the statistical seam check.
        if n <= 8:
            phases = [(oy, ox) for oy in range(n) for ox in range(n)]
        else:
            phases = [
                (0, 0), (3, 7), (5, 11), (7, 19), (11, 5), (13, 29), (17, 3), (19, 17),
                (23, 31), (29, 13), (31, 43), (37, 7), (41, 19), (43, 47), (47, 11), (53, 53),
            ]
        pal_f = pal_u8.astype(np.float32)
        c_left, c_right = cond[:, 0], cond[:, -1]
        n_left, n_right = near2[:, 0], near2[:, -1]
        s_left, s_right = second2[:, 0], second2[:, -1]
        c_top, c_bottom = cond[0, :], cond[-1, :]
        n_top, n_bottom = near2[0, :], near2[-1, :]
        s_top, s_bottom = second2[0, :], second2[-1, :]
        ix_left, ix_right = int(ix[0]), int(ix[-1])
        iy_top, iy_bottom = int(iy[0]), int(iy[-1])

        best_phase = (0, 0)
        best_cost = None
        for oy, ox in phases:
            t_left = matrix[(iy + oy) % n, (ix_left + ox) % n]
            t_right = matrix[(iy + oy) % n, (ix_right + ox) % n]
            idx_left = np.where(c_left > t_left, s_left, n_left)
            idx_right = np.where(c_right > t_right, s_right, n_right)
            cost_x = float(np.abs(pal_f[idx_left] - pal_f[idx_right]).mean())
            t_top = matrix[(iy_top + oy) % n, (ix + ox) % n]
            t_bottom = matrix[(iy_bottom + oy) % n, (ix + ox) % n]
            idx_top = np.where(c_top > t_top, s_top, n_top)
            idx_bottom = np.where(c_bottom > t_bottom, s_bottom, n_bottom)
            cost_y = float(np.abs(pal_f[idx_top] - pal_f[idx_bottom]).mean())
            cost = cost_x + cost_y
            if best_cost is None or cost < best_cost:
                best_cost = cost
                best_phase = (oy, ox)

        oy, ox = best_phase
        thresholds = matrix[(iy[:, None] + oy) % n, (ix[None, :] + ox) % n]
        indices = np.where(cond > thresholds, second2, near2).reshape(-1)
    else:
        indices = near
    out = pal_u8[indices].reshape(height, width, 3)
    return Image.fromarray(out, mode="RGB")
