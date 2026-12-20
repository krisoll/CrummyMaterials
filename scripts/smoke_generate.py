"""Generate a single material set without the web server (useful for smoke tests)."""

from __future__ import annotations

import argparse
import json
import sys
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT))

from app.config import (  # noqa: E402
    DEFAULT_NEGATIVE_PROMPT,
    DEFAULT_SIZE,
    MODEL_DIR,
    OUTPUT_DIR,
    SUPPORTED_SIZES,
    size_plan,
)
from app.engine import ModelEngine  # noqa: E402
from app.postprocess import save_material  # noqa: E402


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument(
        "--prompt",
        default="Weathered red brick wall with pale mortar and subtle moss",
    )
    parser.add_argument("--seed", type=int, default=0)
    parser.add_argument("--mode", choices=["lcm", "standard"], default="lcm")
    parser.add_argument("--steps", type=int, default=0)
    parser.add_argument("--guidance", type=float, default=7.5)
    parser.add_argument("--size", type=int, default=DEFAULT_SIZE, choices=SUPPORTED_SIZES)
    parser.add_argument("--reference", type=Path, default=None)
    parser.add_argument("--out", type=Path, default=None)
    args = parser.parse_args()

    steps = args.steps or (4 if args.mode == "lcm" else 50)
    plan = size_plan(args.size)
    out_dir = args.out or (OUTPUT_DIR / f"smoke-{time.strftime('%Y%m%d-%H%M%S')}")
    out_dir.mkdir(parents=True, exist_ok=True)

    engine = ModelEngine(MODEL_DIR)
    print(
        f"device={engine.device} mode={args.mode} steps={steps} seed={args.seed} "
        f"size={args.size} render={plan['render_size']} patched={plan['patched']}"
    )
    engine.load(args.mode)
    print("model loaded")

    started = time.perf_counter()
    maps, elapsed, info = engine.generate(
        prompt=args.prompt,
        negative_prompt=DEFAULT_NEGATIVE_PROMPT,
        mode=args.mode,
        steps=steps,
        guidance=args.guidance,
        seed=args.seed,
        reference_path=args.reference,
        size=args.size,
    )
    print(f"generated in {elapsed:.2f}s; saving to {out_dir}")
    result = save_material(maps, out_dir)
    (out_dir / "smoke.json").write_text(
        json.dumps(
            {
                "prompt": args.prompt,
                "size": args.size,
                "info": info,
                "elapsed_seconds": round(elapsed, 3),
                "total_seconds": round(time.perf_counter() - started, 3),
                "normal": result["normal"],
                "seam": result["seam"],
                "files": result["files"],
            },
            indent=2,
        ),
        encoding="utf-8",
    )
    print(json.dumps({"normal": result["normal"], "seam": result["seam"]}, indent=2))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
