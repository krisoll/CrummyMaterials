"""Isolated BiRefNet-V2 inference helper launched by ``app.bg_removal``.

Runs with the worker venv's Python + PyTorch, but with newer
transformers / timm / huggingface_hub / einops on ``PYTHONPATH`` from
``<venv>/bg-v2-deps`` so the StableMaterials diffusers stack stays pinned.

Protocol: newline-delimited JSON on stdin/stdout; logs go to stderr.
"""

from __future__ import annotations

import json
import os
import sys
import threading
import time
import traceback

# Reserve fd 1 for protocol frames; redirect library prints/tqdm to stderr.
_proto_fd = os.dup(1)
os.dup2(2, 1)
_proto = os.fdopen(_proto_fd, "w", encoding="utf-8", buffering=1, newline="\n")
_write_lock = threading.Lock()


def send(payload: dict) -> None:
    line = json.dumps(payload, ensure_ascii=False, separators=(",", ":"))
    with _write_lock:
        try:
            _proto.write(line + "\n")
            _proto.flush()
        except Exception:
            pass


def _load_model(model_dir: str):
    import torch
    from transformers import AutoModelForImageSegmentation

    device = "cuda" if torch.cuda.is_available() else "cpu"
    model = AutoModelForImageSegmentation.from_pretrained(
        model_dir,
        trust_remote_code=True,
        local_files_only=True,
    )
    model.eval()
    if device == "cuda":
        model = model.bfloat16().to(device)
        torch.cuda.empty_cache()
    else:
        model = model.float().to(device)
    return model, device


def _input_transform(model):
    from torchvision import transforms

    size = getattr(model.config, "size", (1024, 1024))
    if not isinstance(size, (list, tuple)) or len(size) != 2:
        size = (1024, 1024)
    width, height = int(size[0]), int(size[1])
    transform = transforms.Compose(
        [
            transforms.Resize((height, width)),
            transforms.ToTensor(),
            transforms.Normalize([0.485, 0.456, 0.406], [0.229, 0.224, 0.225]),
        ]
    )
    return transform, (width, height)


def main() -> None:
    model = None
    transform = None
    device = "cuda" if __import__("torch").cuda.is_available() else "cpu"
    run_size = (1024, 1024)

    for raw in sys.stdin:
        line = raw.strip()
        if not line:
            continue
        try:
            request = json.loads(line)
        except Exception:
            continue
        request_id = str(request.get("id", ""))
        op = request.get("op")
        try:
            if op == "load":
                import torch

                if model is None:
                    model_dir = str(request["model_dir"])
                    model, device = _load_model(model_dir)
                    transform, run_size = _input_transform(model)
                dtype = "bfloat16" if device == "cuda" else "float32"
                send(
                    {
                        "id": request_id,
                        "ok": True,
                        "result": {
                            "device": device,
                            "dtype": dtype,
                            "size": [run_size[0], run_size[1]],
                        },
                    }
                )
            elif op == "remove":
                if model is None or transform is None:
                    raise RuntimeError("BiRefNet-V2 model is not loaded.")
                import numpy as np
                import torch
                from PIL import Image

                with Image.open(str(request["input_path"])) as source:
                    source.load()
                    rgb = source.convert("RGB")
                started = time.perf_counter()
                with torch.inference_mode():
                    tensor = transform(rgb).unsqueeze(0).to(device)
                    if device == "cuda":
                        tensor = tensor.bfloat16()
                    preds = model(tensor)
                    pred = preds[-1].float().sigmoid().cpu()[0, 0]
                arr = (pred.clamp(0.0, 1.0).numpy() * 255.0 + 0.5).astype(np.uint8)
                mask = Image.fromarray(arr, mode="L")
                mask.save(str(request["mask_path"]), format="PNG", optimize=False)
                elapsed = time.perf_counter() - started
                if device == "cuda":
                    torch.cuda.empty_cache()
                send(
                    {
                        "id": request_id,
                        "ok": True,
                        "result": {"seconds": round(float(elapsed), 4)},
                    }
                )
            elif op == "shutdown":
                send({"id": request_id, "ok": True, "result": {"bye": True}})
                break
            else:
                raise ValueError(f"Unknown BiRefNet-V2 helper operation: {op}")
        except Exception as exc:  # noqa: BLE001 - reported to the client
            traceback.print_exc()
            sys.stderr.flush()
            send(
                {
                    "id": request_id,
                    "ok": False,
                    "error": f"{type(exc).__name__}: {exc}"[:900],
                }
            )


if __name__ == "__main__":
    try:
        import einops
        import huggingface_hub
        import timm
        import torch
        import torchvision
        import transformers

        send(
            {
                "event": "ready",
                "torch": torch.__version__,
                "transformers": transformers.__version__,
                "timm": timm.__version__,
                "huggingface_hub": huggingface_hub.__version__,
                "einops": einops.__version__,
            }
        )
    except Exception as exc:  # noqa: BLE001 - reported to the client
        traceback.print_exc()
        sys.stderr.flush()
        send({"event": "error", "error": f"{type(exc).__name__}: {exc}"[:900]})
        raise SystemExit(1)
    try:
        main()
    except Exception:  # noqa: BLE001
        traceback.print_exc()
        sys.stderr.flush()
        raise SystemExit(1)
