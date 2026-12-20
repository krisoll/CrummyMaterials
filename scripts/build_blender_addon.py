"""Build the standalone CrummyMaterials Blender 5.2 extension ZIP.

Writes ``dist/crummy_materials_blender-<version>.zip`` (manifest and modules at the
archive root, ready for Blender's "Install from Disk"). The same package is
served by the app at ``/api/blender/addon.zip``.
"""

from __future__ import annotations

import argparse
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT))

from app import __version__  # noqa: E402
from app.addon_package import (  # noqa: E402
    ADDON_DIR,
    addon_files,
    addon_filename,
    addon_zip_bytes,
    manifest_version,
)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--out-dir",
        type=Path,
        default=ROOT / "dist",
        help="output directory (default: dist/)",
    )
    args = parser.parse_args()

    addon_version = manifest_version(ADDON_DIR)
    if addon_version != __version__:
        raise SystemExit(
            f"blender_manifest.toml version ({addon_version}) does not match "
            f"app version ({__version__})."
        )

    out_dir = args.out_dir.resolve()
    out_dir.mkdir(parents=True, exist_ok=True)
    zip_path = out_dir / addon_filename(__version__)
    data = addon_zip_bytes(ADDON_DIR)
    zip_path.write_bytes(data)

    files = addon_files(ADDON_DIR)
    print(f"Built {zip_path}")
    print(f"{len(files)} files, {len(data) / 1024:.1f} KB")
    for path in files:
        print(f"  {path.relative_to(ADDON_DIR).as_posix()}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
