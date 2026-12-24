"""Download the BiRefNet-V2-DIS5K background-removal model.

BiRefNet-V2 is MIT licensed (with a DINOv3-licensed backbone). The pinned
snapshot is public on Hugging Face, so no token or mirror is needed. Weights
are downloaded locally and are never bundled in the distributable ZIP.
"""

from __future__ import annotations

import argparse
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT))

from app.config import (  # noqa: E402
    BG_MODEL_DIR,
    BG_MODEL_LICENSE_NAME,
    BG_MODEL_LICENSE_URL,
    BG_MODEL_REPO_ID,
    BG_MODEL_REVISION,
)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--force", action="store_true", help="re-download/verify files")
    args = parser.parse_args()

    from app.bg_removal import download_bi_refnet_model, model_present

    print("Background Remover model: BiRefNet-V2-DIS5K (full)")
    print(f"License: {BG_MODEL_LICENSE_NAME}")
    print(f"Model card: {BG_MODEL_LICENSE_URL}")
    print(f"Repository: {BG_MODEL_REPO_ID} @ {BG_MODEL_REVISION}")
    print(f"Destination: {BG_MODEL_DIR}")

    if model_present() and not args.force:
        print("BiRefNet-V2-DIS5K is already downloaded.")
        return 0

    try:
        path = download_bi_refnet_model(force=args.force)
    except Exception as exc:  # noqa: BLE001 - clean first-run error
        print(f"\nModel download failed: {exc}", file=sys.stderr)
        print(
            "Check internet access, then run download_bg_model.py again to resume.",
            file=sys.stderr,
        )
        return 1

    files = sorted(p for p in Path(path).rglob("*") if p.is_file())
    total = sum(p.stat().st_size for p in files)
    print(f"Done. BiRefNet-V2-DIS5K is at {path} ({len(files)} files, {total / 1024**2:.1f} MB)")
    print(f"Model page: {BG_MODEL_LICENSE_URL}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
