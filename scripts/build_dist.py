"""Build the streamlined distributable ZIP.

The archive contains the app, scripts and tests only. The virtual environment,
model weights, outputs, caches and local configuration are deliberately left
out; `install.ps1` / the first `run.cmd` downloads them on the target machine.
"""

from __future__ import annotations

import argparse
import re
import sys
import time
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
PREFIX = "crummy-materials"
SKIP_DIRS = {"__pycache__", ".pytest_cache", ".venv", "models", "outputs", "bg_outputs", "dist", ".git"}
SKIP_SUFFIXES = {".pyc", ".pyo", ".tmp"}

# Whitelist so local-only files (outputs, experiments, caches) never leak in.
INCLUDE = (
    "app",
    "blender_addon",
    "scripts/download_model.py",
    "scripts/download_bg_model.py",
    "scripts/build_blender_addon.py",
    "scripts/smoke_generate.py",
    "tests",
    "README.md",
    "THIRD_PARTY_NOTICES.md",
    "requirements.txt",
    "requirements-bg-v2.txt",
    ".gitignore",
    "run.ps1",
    "run.cmd",
    "install.ps1",
    "install.cmd",
)


def read_version() -> str:
    init = (ROOT / "app" / "__init__.py").read_text(encoding="utf-8")
    match = re.search(r'__version__\s*=\s*"([^"]+)"', init)
    if not match:
        raise SystemExit("Could not read __version__ from app/__init__.py")
    return match.group(1)


def collect_files() -> list[Path]:
    files: set[Path] = set()
    for entry in INCLUDE:
        path = ROOT / entry
        if not path.exists():
            raise SystemExit(f"Missing required release file: {entry}")
        if path.is_dir():
            for child in sorted(path.rglob("*")):
                if not child.is_file():
                    continue
                rel = child.relative_to(ROOT)
                if any(part in SKIP_DIRS for part in rel.parts):
                    continue
                if child.suffix.lower() in SKIP_SUFFIXES:
                    continue
                files.add(child)
        else:
            files.add(path)
    return sorted(files, key=lambda p: p.relative_to(ROOT).as_posix())


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--out-dir",
        type=Path,
        default=ROOT / "dist",
        help="output directory (default: dist/)",
    )
    parser.add_argument("--list", action="store_true", help="list archive contents")
    args = parser.parse_args()

    version = read_version()
    manifest = ROOT / "blender_addon" / "blender_manifest.toml"
    if manifest.is_file():
        match = re.search(r'^\s*version\s*=\s*"([^"]+)"', manifest.read_text(encoding="utf-8"), re.MULTILINE)
        if not match or match.group(1) != version:
            raise SystemExit(
                "blender_manifest.toml version does not match app/__init__.py version."
            )
    out_dir = args.out_dir.resolve()
    out_dir.mkdir(parents=True, exist_ok=True)
    zip_path = out_dir / f"{PREFIX}-{version}.zip"
    tmp_path = zip_path.with_suffix(".zip.tmp")
    files = collect_files()

    with zipfile.ZipFile(tmp_path, "w", compression=zipfile.ZIP_DEFLATED, compresslevel=9) as zf:
        for path in files:
            rel = path.relative_to(ROOT).as_posix()
            if any(part in SKIP_DIRS for part in path.relative_to(ROOT).parts):
                raise SystemExit(f"Refusing to package excluded path: {rel}")
            stamp = time.localtime(path.stat().st_mtime)[:6]
            info = zipfile.ZipInfo(f"{PREFIX}/{rel}", date_time=stamp)
            info.compress_type = zipfile.ZIP_DEFLATED
            info.external_attr = 0o644 << 16
            zf.writestr(info, path.read_bytes())
    tmp_path.replace(zip_path)

    total = zip_path.stat().st_size
    print(f"Built {zip_path}")
    print(f"{len(files)} files, {total / 1024:.1f} KB")

    with zipfile.ZipFile(zip_path) as zf:
        names = zf.namelist()
        bad = zf.testzip()
        if bad:
            raise SystemExit(f"Corrupt archive member: {bad}")
    if args.list:
        for name in names:
            print(f"  {name}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
