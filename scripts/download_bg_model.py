"""Download the RMBG-2.0 background-removal model for the Background Remover tab.

RMBG-2.0 is gated on Hugging Face and licensed for non-commercial use
(CC BY-NC 4.0). This script tries the official pinned revision first (set
HF_TOKEN after accepting the license on Hugging Face) and then a pinned
community mirror of the same files unless CRUMMY_RMBG_SOURCE=official|mirror.
"""

from __future__ import annotations

import argparse
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT))

from app.config import (  # noqa: E402
    BG_MODEL_DIR,
    RMBG_LICENSE_NAME,
    RMBG_LICENSE_URL,
    RMBG_MIRROR_REPO_ID,
    RMBG_REPO_ID,
)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--force", action="store_true", help="re-download/verify files")
    args = parser.parse_args()

    from app.bg_removal import download_rmbg_model, model_present

    print("Background Remover model: BRIA RMBG-2.0")
    print(f"License: {RMBG_LICENSE_NAME}")
    print(f"Model card: {RMBG_LICENSE_URL}")
    print("The official repo is gated; accept its license and set HF_TOKEN to use it.")
    print(f"Fallback mirror: {RMBG_MIRROR_REPO_ID}")
    print(f"Destination: {BG_MODEL_DIR}")

    if model_present() and not args.force:
        print("RMBG-2.0 is already downloaded.")
        return 0

    try:
        path = download_rmbg_model(force=args.force)
    except Exception as exc:  # noqa: BLE001 - clean first-run error
        print(f"\nModel download failed: {exc}", file=sys.stderr)
        print(
            "Check internet access / HF_TOKEN, then run download_bg_model.py again to resume.",
            file=sys.stderr,
        )
        return 1

    files = sorted(p for p in Path(path).rglob("*") if p.is_file())
    total = sum(p.stat().st_size for p in files)
    print(f"Done. RMBG-2.0 is at {path} ({len(files)} files, {total / 1024**2:.1f} MB)")
    print(f"Official repo: {RMBG_REPO_ID}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
