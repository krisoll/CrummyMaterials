"""Package the CrummyMaterials Blender add-on (Blender 5.2+ extension)."""

from __future__ import annotations

import io
import re
import zipfile
from pathlib import Path

from .config import BASE_DIR

ADDON_ID = "crummy_materials_blender"
ADDON_DIR = BASE_DIR / "blender_addon"
SKIP_DIR_NAMES = {"__pycache__", ".git", ".pytest_cache", ".idea", ".vscode"}
SKIP_SUFFIXES = {".pyc", ".pyo", ".tmp", ".part"}


def manifest_version(addon_dir: Path = ADDON_DIR) -> str:
    manifest = Path(addon_dir) / "blender_manifest.toml"
    text = manifest.read_text(encoding="utf-8")
    match = re.search(r'^\s*version\s*=\s*"([^"]+)"', text, re.MULTILINE)
    if not match:
        raise RuntimeError("Could not read version from blender_manifest.toml")
    return match.group(1)


def addon_files(addon_dir: Path = ADDON_DIR) -> list[Path]:
    root = Path(addon_dir)
    if not (root / "blender_manifest.toml").is_file() or not (root / "__init__.py").is_file():
        raise FileNotFoundError("Blender add-on files are missing from the installation.")
    files: list[Path] = []
    for path in sorted(root.rglob("*")):
        if not path.is_file():
            continue
        rel = path.relative_to(root)
        if any(part in SKIP_DIR_NAMES for part in rel.parts):
            continue
        if path.suffix.lower() in SKIP_SUFFIXES:
            continue
        if path.name.startswith("."):
            continue
        files.append(path)
    return files


def addon_zip_bytes(addon_dir: Path = ADDON_DIR) -> bytes:
    """Build an installable extension ZIP (manifest and modules at archive root)."""
    root = Path(addon_dir)
    buf = io.BytesIO()
    with zipfile.ZipFile(buf, "w", compression=zipfile.ZIP_DEFLATED, compresslevel=9) as zf:
        for path in addon_files(root):
            rel = path.relative_to(root).as_posix()
            zf.writestr(rel, path.read_bytes())
    return buf.getvalue()


def addon_filename(version: str) -> str:
    return f"{ADDON_ID}-{version}.zip"
