"""Result storage, alpha refinement and palette reduction for the Background Remover."""

from __future__ import annotations

import io
import json
import re
import secrets
import shutil
import threading
import time
import zipfile
from datetime import datetime, timezone
from pathlib import Path

import numpy as np
from PIL import Image, ImageFilter

from .config import BG_OUTPUT_DIR
from .jobs import _replace_with_retry, _write_manifest_text
from .palette import (
    apply_palette as reduce_to_palette,
    normalize_palette,
    palette_png_bytes,
    read_palette_png,
)

RESULT_ID_RE = re.compile(r"^\d{8}-\d{6}-[0-9a-f]{4}$")

MAX_ERODE = 20
MAX_FEATHER = 20.0
THUMB_SIZE = 160
HISTORY_LIMIT = 40

_ASCII_SAFE = re.compile(r"[^A-Za-z0-9._-]+")


def validate_edges(erode: int, feather: float) -> tuple[int, float]:
    """Validate edge refinement values (pixels)."""
    if isinstance(erode, bool) or not isinstance(erode, (int, np.integer)):
        raise ValueError("erode must be an integer number of pixels.")
    erode = int(erode)
    try:
        feather = float(feather)
    except (TypeError, ValueError) as exc:
        raise ValueError("feather must be a number.") from exc
    if not -MAX_ERODE <= erode <= MAX_ERODE:
        raise ValueError(f"erode must be between -{MAX_ERODE} and {MAX_ERODE} pixels.")
    if not 0.0 <= feather <= MAX_FEATHER:
        raise ValueError(f"feather must be between 0 and {MAX_FEATHER:g} pixels.")
    return erode, feather


def _morph_axis(arr: np.ndarray, radius: int, axis: int, op: str) -> np.ndarray:
    """1-D sliding min/max with edge-replicated borders."""
    if radius <= 0:
        return arr
    pad = [(0, 0), (0, 0)]
    pad[axis] = (radius, radius)
    padded = np.pad(arr, pad, mode="edge")
    length = arr.shape[axis]
    reduce = np.minimum if op == "min" else np.maximum
    if axis == 0:
        out = padded[0:length].copy()
        for offset in range(1, 2 * radius + 1):
            reduce(out, padded[offset : offset + length], out=out)
    else:
        out = padded[:, 0:length].copy()
        for offset in range(1, 2 * radius + 1):
            reduce(out, padded[:, offset : offset + length], out=out)
    return out


def _morph(arr: np.ndarray, radius: int, op: str) -> np.ndarray:
    """Square-kernel grayscale erosion ("min") / dilation ("max"), separable."""
    return _morph_axis(_morph_axis(arr, radius, 0, op), radius, 1, op)


def process_alpha(mask: Image.Image, erode: int = 0, feather: float = 0.0) -> Image.Image:
    """Refine a raw alpha mask.

    ``erode > 0`` shrinks the foreground (dilates the transparent background),
    ``erode < 0`` grows the foreground. ``feather`` applies a Gaussian blur.
    Returns a new grayscale ("L") image.
    """
    erode, feather = validate_edges(erode, feather)
    alpha = mask.convert("L")
    if erode:
        arr = np.asarray(alpha, dtype=np.float32)
        arr = _morph(arr, abs(erode), "min" if erode > 0 else "max")
        alpha = Image.fromarray(np.clip(np.rint(arr), 0, 255).astype(np.uint8), "L")
    if feather > 0:
        alpha = alpha.filter(ImageFilter.GaussianBlur(radius=feather))
    return alpha


def cutout_image(
    rgb: Image.Image, mask: Image.Image, erode: int = 0, feather: float = 0.0
) -> Image.Image:
    """Combine an opaque RGB source with a refined alpha mask."""
    alpha = process_alpha(mask, erode, feather)
    out = rgb.convert("RGB").convert("RGBA")
    out.putalpha(alpha)
    return out


def safe_stem(filename: str | None) -> str:
    raw = Path(filename or "image").stem or "image"
    cleaned = _ASCII_SAFE.sub("_", raw).strip("._-")
    return (cleaned or "image")[:64]


def cutout_filename(filename: str | None) -> str:
    return f"{safe_stem(filename)}-nobg.png"


def mask_filename(filename: str | None) -> str:
    return f"{safe_stem(filename)}-mask.png"


def zip_filename(filename: str | None) -> str:
    return f"{safe_stem(filename)}-cutout.zip"


def png_bytes(image: Image.Image) -> bytes:
    buf = io.BytesIO()
    image.save(buf, format="PNG", optimize=False)
    return buf.getvalue()


def _unlink_with_retry(path: Path) -> None:
    for attempt in range(6):
        try:
            path.unlink()
            return
        except FileNotFoundError:
            return
        except PermissionError:
            if attempt == 5:
                raise
            time.sleep(0.08)


class BGStore:
    """Stores background-removal results under ``bg_outputs/``.

    Each result keeps the opaque input (``original.png``), the raw BiRefNet-V2 mask
    (``mask.png``), a small thumbnail and metadata. Edge refinement and palette
    reduction are applied non-destructively on read from the stored sources.
    An applied palette is recorded in ``meta.json`` together with its normalized
    strip (``palette.png``), so it survives reloads and is used by the cutout,
    thumbnail and ZIP downloads until it is reset.
    """

    def __init__(self, root: Path = BG_OUTPUT_DIR) -> None:
        self.root = Path(root)
        self.root.mkdir(parents=True, exist_ok=True)
        self.lock = threading.RLock()

    # ------------------------------------------------------------- helpers

    def _dir(self, result_id: str) -> Path:
        if not RESULT_ID_RE.match(result_id or ""):
            raise KeyError(result_id)
        return self.root / result_id

    def public(self, meta: dict) -> dict:
        rid = meta["id"]
        thumb_url = f"/api/bg/results/{rid}/thumb"
        if meta.get("thumb_version"):
            thumb_url += f"?v={meta['thumb_version']}"
        palette = meta.get("palette")
        return {
            **meta,
            "palette": palette,
            "urls": {
                "original": f"/api/bg/results/{rid}/original",
                "cutout": f"/api/bg/results/{rid}/cutout",
                "mask": f"/api/bg/results/{rid}/mask",
                "thumb": thumb_url,
                "download": f"/api/bg/results/{rid}/download",
                "palette": f"/api/bg/results/{rid}/palette",
            },
        }

    @staticmethod
    def _read_meta(folder: Path) -> dict:
        data = json.loads((folder / "meta.json").read_text(encoding="utf-8"))
        if not isinstance(data, dict) or not data.get("id"):
            raise ValueError("bad meta")
        return data

    @staticmethod
    def _write_meta(folder: Path, meta: dict) -> None:
        _write_manifest_text(folder / "meta.json", json.dumps(meta, indent=2))

    @staticmethod
    def _save_png(path: Path, image: Image.Image) -> None:
        tmp = path.with_name(path.name + ".tmp")
        image.save(tmp, format="PNG", optimize=False)
        _replace_with_retry(tmp, path)

    @staticmethod
    def _save_palette_png(path: Path, colors: list[tuple[int, int, int]]) -> None:
        tmp = path.with_name(path.name + ".tmp")
        tmp.write_bytes(palette_png_bytes(colors))
        _replace_with_retry(tmp, path)

    @staticmethod
    def _make_thumb(rgb: Image.Image, mask: Image.Image) -> Image.Image:
        thumb = rgb.convert("RGB").convert("RGBA")
        thumb.putalpha(mask.convert("L"))
        thumb.thumbnail((THUMB_SIZE, THUMB_SIZE), Image.Resampling.LANCZOS)
        return thumb

    def _stored_palette(self, folder: Path, meta: dict) -> tuple[list[tuple[int, int, int]], dict] | None:
        """Return (colors, palette_info) when a usable palette is applied."""
        info = meta.get("palette")
        if not isinstance(info, dict) or not info.get("colors"):
            return None
        path = folder / "palette.png"
        if not path.is_file():
            return None
        try:
            colors = read_palette_png(path)
            return colors, info
        except Exception:
            return None

    def _reduced_rgb(
        self, folder: Path, rgb: Image.Image, meta: dict
    ) -> tuple[Image.Image, list[tuple[int, int, int]] | None]:
        stored = self._stored_palette(folder, meta)
        if not stored:
            return rgb, None
        colors, info = stored
        try:
            reduced = reduce_to_palette(
                rgb,
                colors,
                str(info.get("pattern") or "bayer8"),
                int(info.get("scale") or 1),
                float(info.get("strength", 1.0)),
            )
            return reduced, colors
        except ValueError:
            return rgb, None

    @staticmethod
    def _version() -> str:
        return str(int(time.time() * 1000))

    # --------------------------------------------------------------- CRUD

    def save(
        self,
        rgb: Image.Image,
        mask: Image.Image,
        *,
        filename: str,
        seconds: float,
    ) -> dict:
        rgb = rgb.convert("RGB")
        mask = mask.convert("L")
        stamp = time.strftime("%Y%m%d-%H%M%S")
        with self.lock:
            self.root.mkdir(parents=True, exist_ok=True)
            folder: Path | None = None
            rid = ""
            for _ in range(50):
                rid = f"{stamp}-{secrets.token_hex(2)}"
                candidate = self.root / rid
                try:
                    candidate.mkdir(parents=False, exist_ok=False)
                    folder = candidate
                    break
                except FileExistsError:
                    continue
            if folder is None:
                raise RuntimeError("Could not allocate a result folder.")

            rgb.save(folder / "original.png", format="PNG", optimize=False)
            mask.save(folder / "mask.png", format="PNG", optimize=False)
            self._save_png(folder / "thumb.png", self._make_thumb(rgb, mask))

            meta = {
                "id": rid,
                "filename": filename or "image.png",
                "width": rgb.width,
                "height": rgb.height,
                "seconds": round(float(seconds), 3),
                "model": "BiRefNet-V2-DIS5K",
                "created_at": datetime.now(timezone.utc).isoformat(),
                "palette": None,
                "thumb_version": self._version(),
            }
            self._write_meta(folder, meta)
            return self.public(meta)

    def list(self, limit: int = HISTORY_LIMIT) -> list[dict]:
        with self.lock:
            if not self.root.is_dir():
                return []
            folders = [
                p
                for p in self.root.iterdir()
                if p.is_dir() and RESULT_ID_RE.match(p.name)
            ]
        items: list[dict] = []
        for folder in sorted(folders, key=lambda p: p.name, reverse=True):
            try:
                items.append(self.public(self._read_meta(folder)))
            except Exception:
                continue
            if len(items) >= limit:
                break
        return items

    def get(self, result_id: str) -> dict:
        folder = self._dir(result_id)
        if not folder.is_dir() or not (folder / "meta.json").is_file():
            raise KeyError(result_id)
        try:
            return self.public(self._read_meta(folder))
        except Exception as exc:  # corrupt metadata
            raise KeyError(result_id) from exc

    def delete(self, result_id: str) -> bool:
        folder = self._dir(result_id)
        with self.lock:
            if not folder.is_dir():
                return False
            shutil.rmtree(folder, ignore_errors=False)
            return True

    def load(self, result_id: str) -> tuple[Image.Image, Image.Image, dict]:
        folder = self._dir(result_id)
        try:
            meta = self._read_meta(folder)
            with Image.open(folder / "original.png") as image:
                image.load()
                rgb = image.convert("RGB")
            with Image.open(folder / "mask.png") as image:
                image.load()
                mask = image.convert("L")
        except Exception as exc:
            raise KeyError(result_id) from exc
        return rgb, mask, meta

    # ---------------------------------------------------------- rendering

    def get_meta(self, result_id: str) -> dict:
        return self.get(result_id)

    def palette_png_path(self, result_id: str) -> Path:
        return self._dir(result_id) / "palette.png"

    def render_cutout(
        self, result_id: str, erode: int = 0, feather: float = 0.0
    ) -> tuple[Image.Image, dict]:
        """Render the cutout, including palette reduction if one is applied."""
        erode, feather = validate_edges(erode, feather)
        folder = self._dir(result_id)
        rgb, mask, meta = self.load(result_id)
        base, _colors = self._reduced_rgb(folder, rgb, meta)
        alpha = process_alpha(mask, erode, feather)
        out = base.convert("RGBA")
        out.putalpha(alpha)
        return out, meta

    def render_mask(
        self, result_id: str, erode: int = 0, feather: float = 0.0
    ) -> tuple[Image.Image, dict]:
        erode, feather = validate_edges(erode, feather)
        _rgb, mask, meta = self.load(result_id)
        return process_alpha(mask, erode, feather), meta

    def cutout_png(
        self, result_id: str, erode: int = 0, feather: float = 0.0
    ) -> tuple[bytes, dict]:
        image, meta = self.render_cutout(result_id, erode, feather)
        return png_bytes(image), meta

    def mask_png(
        self, result_id: str, erode: int = 0, feather: float = 0.0
    ) -> tuple[bytes, dict]:
        image, meta = self.render_mask(result_id, erode, feather)
        return png_bytes(image), meta

    def preview_palette_png(
        self,
        result_id: str,
        colors: list[tuple[int, int, int]],
        pattern: str = "bayer8",
        scale: int = 1,
        strength: float = 1.0,
        erode: int = 0,
        feather: float = 0.0,
    ) -> bytes:
        """RGBA live preview: palette-reduced RGB + refined alpha (no disk writes)."""
        erode, feather = validate_edges(erode, feather)
        clean = normalize_palette(colors)
        rgb, mask, _meta = self.load(result_id)
        reduced = reduce_to_palette(rgb, clean, pattern, scale, strength)
        alpha = process_alpha(mask, erode, feather)
        out = reduced.convert("RGBA")
        out.putalpha(alpha)
        return png_bytes(out)

    def apply_palette(
        self,
        result_id: str,
        colors: list[tuple[int, int, int]],
        pattern: str = "bayer8",
        scale: int = 1,
        strength: float = 1.0,
    ) -> dict:
        """Persist palette settings for a result; returns updated public metadata."""
        folder = self._dir(result_id)
        with self.lock:
            rgb, mask, meta = self.load(result_id)
            clean = normalize_palette(colors)
            started = time.perf_counter()
            reduced = reduce_to_palette(rgb, clean, pattern, scale, strength)
            seconds = time.perf_counter() - started

            self._save_palette_png(folder / "palette.png", clean)
            version = self._version()
            palette_info = {
                "colors": len(clean),
                "pattern": str(pattern),
                "scale": int(scale),
                "strength": float(strength),
                "seconds": round(seconds, 3),
                "url": f"/api/bg/results/{result_id}/palette?v={version}",
            }
            meta["palette"] = palette_info
            meta["thumb_version"] = version
            self._save_png(folder / "thumb.png", self._make_thumb(reduced, mask))
            self._write_meta(folder, meta)
            return self.public(meta)

    def reset_palette(self, result_id: str) -> dict:
        """Remove the applied palette; returns updated public metadata."""
        folder = self._dir(result_id)
        with self.lock:
            rgb, mask, meta = self.load(result_id)
            meta["palette"] = None
            version = self._version()
            meta["thumb_version"] = version
            old = folder / "palette.png"
            if old.exists():
                _unlink_with_retry(old)
            self._save_png(folder / "thumb.png", self._make_thumb(rgb, mask))
            self._write_meta(folder, meta)
            return self.public(meta)

    def archive_zip(
        self, result_id: str, erode: int = 0, feather: float = 0.0
    ) -> tuple[bytes, dict, str]:
        erode, feather = validate_edges(erode, feather)
        folder = self._dir(result_id)
        rgb, mask, meta = self.load(result_id)
        base, colors = self._reduced_rgb(folder, rgb, meta)
        alpha = process_alpha(mask, erode, feather)
        cutout = base.convert("RGBA")
        cutout.putalpha(alpha)
        buf = io.BytesIO()
        with zipfile.ZipFile(buf, "w", compression=zipfile.ZIP_DEFLATED, compresslevel=6) as zf:
            zf.writestr(cutout_filename(meta.get("filename")), png_bytes(cutout))
            zf.writestr(mask_filename(meta.get("filename")), png_bytes(alpha))
            if colors:
                zf.writestr("palette.png", palette_png_bytes(colors))
        return buf.getvalue(), meta, zip_filename(meta.get("filename"))

    def original_path(self, result_id: str) -> Path:
        folder = self._dir(result_id)
        path = folder / "original.png"
        if not path.is_file():
            raise KeyError(result_id)
        return path

    def thumb_path(self, result_id: str) -> Path:
        folder = self._dir(result_id)
        path = folder / "thumb.png"
        if not path.is_file():
            raise KeyError(result_id)
        return path
