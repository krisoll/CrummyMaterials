"""FastAPI application for CrummyMaterials."""

from __future__ import annotations

import json
import threading
import time
from concurrent.futures import ThreadPoolExecutor
from contextlib import asynccontextmanager
from io import BytesIO
from pathlib import Path

import numpy as np
from fastapi import FastAPI, File, Form, HTTPException, UploadFile
from fastapi.responses import FileResponse, JSONResponse, Response
from fastapi.staticfiles import StaticFiles
from PIL import Image
from starlette.concurrency import run_in_threadpool

from . import __version__
from .addon_package import addon_filename, addon_zip_bytes
from .bg_removal import (
    BG_MODEL_NAME,
    BiRefNetEngine,
    BgModelMissingError,
    decode_image_bytes,
    model_present as bg_model_present,
    start_download_and_load,
)
from .bg_store import (
    BGStore,
    cutout_filename,
    mask_filename,
    validate_edges,
)
from .config import (
    BG_OUTPUT_DIR,
    DEFAULT_GUIDE_STRENGTH,
    DEFAULT_NEGATIVE_PROMPT,
    DEFAULT_SIZE,
    MAX_BG_UPLOAD_BYTES,
    MAX_CANDIDATES,
    MAX_UPLOAD_BYTES,
    MODEL_DIR,
    MODEL_README_URL,
    MODEL_REPO_ID,
    MODEL_REVISION,
    NATIVE_SIZE,
    OUTPUT_DIR,
    STATIC_DIR,
    SUPPORTED_SIZES,
)
from .engine import ModelEngine
from .jobs import JobStore, _replace_with_retry, _write_manifest_text, run_job
from .palette import (
    MAX_PALETTE_BYTES,
    PATTERNS,
    apply_palette,
    palette_png_bytes,
    parse_palette_bytes,
    read_palette_png,
)
from .postprocess import seam_stats, seam_verdict
from .schemas import JobParams

OUTPUT_DIR.mkdir(parents=True, exist_ok=True)

gpu_lock = threading.RLock()
engine = ModelEngine(gpu_lock=gpu_lock)
bg_engine = BiRefNetEngine(gpu_lock=gpu_lock)
store = JobStore()
bg_store = BGStore()
executor = ThreadPoolExecutor(max_workers=1, thread_name_prefix="pbr-worker")


def _warm_up() -> None:
    if (MODEL_DIR / "model_index.json").is_file():
        try:
            engine.load("lcm")
        except Exception as exc:  # noqa: BLE001 - surfaced through /api/health
            print(f"[startup] model warm-up failed: {exc}")


@asynccontextmanager
async def lifespan(_: FastAPI):
    threading.Thread(target=_warm_up, daemon=True).start()
    yield
    executor.shutdown(wait=False, cancel_futures=True)
    engine.unload()
    bg_engine.unload()


app = FastAPI(title="CrummyMaterials", version=__version__, lifespan=lifespan)
app.mount("/static", StaticFiles(directory=str(STATIC_DIR)), name="static")
app.mount("/outputs", StaticFiles(directory=str(OUTPUT_DIR)), name="outputs")


@app.middleware("http")
async def cache_headers(request, call_next):
    response = await call_next(request)
    path = request.url.path
    if path == "/" or path.startswith("/static/") or path.startswith("/api/") or path.startswith("/outputs/"):
        response.headers["Cache-Control"] = "no-store"
    return response


@app.get("/")
def index() -> FileResponse:
    return FileResponse(STATIC_DIR / "index.html")


@app.get("/api/health")
def health() -> dict:
    jobs = store.list_public(limit=50)
    busy = any(job["status"] in ("queued", "running") for job in jobs)
    return {
        "app": "CrummyMaterials",
        "version": __version__,
        "model": engine.status(),
        "model_repo": MODEL_REPO_ID,
        "model_revision": MODEL_REVISION,
        "model_card": MODEL_README_URL,
        "native_size": NATIVE_SIZE,
        "sizes": list(SUPPORTED_SIZES),
        "busy": busy,
        "output_dir": str(OUTPUT_DIR),
        "bg_output_dir": str(BG_OUTPUT_DIR),
        "blender_addon": {
            "version": __version__,
            "url": "/api/blender/addon.zip",
            "filename": addon_filename(__version__),
        },
        "defaults": {
            "negative_prompt": DEFAULT_NEGATIVE_PROMPT,
            "guidance": 7.5,
            "candidates": min(4, MAX_CANDIDATES),
            "size": DEFAULT_SIZE,
            "guide_strength": DEFAULT_GUIDE_STRENGTH,
            "lcm_steps": 4,
            "standard_steps": 50,
        },
    }


@app.get("/api/jobs")
def list_jobs() -> list[dict]:
    return store.list_public(limit=30)


@app.post("/api/jobs")
async def create_job(
    prompt: str = Form(""),
    negative_prompt: str = Form(DEFAULT_NEGATIVE_PROMPT),
    mode: str = Form("lcm"),
    seed: int = Form(0),
    candidates: int = Form(4),
    steps: int = Form(0),
    guidance: float = Form(7.5),
    size: int = Form(DEFAULT_SIZE),
    reference_mode: str = Form("ai"),
    guide_prompt: str = Form(""),
    guide_strength: float = Form(DEFAULT_GUIDE_STRENGTH),
    tileable: bool = Form(True),
    reference: UploadFile | None = File(None),
) -> JSONResponse:
    prompt = prompt.strip()
    negative_prompt = negative_prompt.strip()
    reference_mode = reference_mode.strip().lower()
    guide_prompt = guide_prompt.strip()
    if reference_mode not in ("ai", "faithful"):
        raise HTTPException(
            status_code=400, detail="reference_mode must be 'ai' or 'faithful'."
        )
    if len(prompt) > 2000:
        raise HTTPException(status_code=400, detail="Prompt is too long (max 2000 chars).")
    if len(negative_prompt) > 2000:
        raise HTTPException(
            status_code=400, detail="Negative prompt is too long (max 2000 chars)."
        )
    if len(guide_prompt) > 2000:
        raise HTTPException(
            status_code=400, detail="Text guidance is too long (max 2000 chars)."
        )
    if not 0.0 <= guide_strength <= 1.0:
        raise HTTPException(
            status_code=400, detail="guide_strength must be between 0 and 1."
        )

    if mode not in ("lcm", "standard"):
        raise HTTPException(status_code=400, detail="mode must be 'lcm' or 'standard'.")
    if not 1 <= candidates <= MAX_CANDIDATES:
        raise HTTPException(
            status_code=400, detail=f"candidates must be between 1 and {MAX_CANDIDATES}."
        )
    if not 0 <= seed <= 0xFFFFFFFF:
        raise HTTPException(status_code=400, detail="seed must be between 0 and 4294967295.")
    if not 1.0 <= guidance <= 20.0:
        raise HTTPException(status_code=400, detail="guidance must be between 1 and 20.")
    if size not in SUPPORTED_SIZES:
        allowed = ", ".join(str(s) for s in SUPPORTED_SIZES)
        raise HTTPException(
            status_code=400, detail=f"size must be one of: {allowed}."
        )

    if steps <= 0:
        steps = 4 if mode == "lcm" else 50
    if mode == "lcm" and not 1 <= steps <= 12:
        raise HTTPException(status_code=400, detail="LCM steps must be between 1 and 12.")
    if mode == "standard" and not 10 <= steps <= 60:
        raise HTTPException(
            status_code=400, detail="Standard mode steps must be between 10 and 60."
        )

    reference_bytes: bytes | None = None
    if reference is not None and reference.filename:
        reference_bytes = await reference.read(MAX_UPLOAD_BYTES + 1)
        if len(reference_bytes) > MAX_UPLOAD_BYTES:
            raise HTTPException(status_code=413, detail="Reference image is too large (max 256 MB).")
        if not reference_bytes:
            reference_bytes = None

    if reference_mode == "faithful":
        if reference_bytes is None:
            raise HTTPException(
                status_code=400,
                detail="Photo as base color requires a reference image.",
            )
        candidates = 1
        prompt = ""
        guide_prompt = ""
        guide_strength = 0.0
    else:
        if not prompt and reference_bytes is None:
            raise HTTPException(
                status_code=400,
                detail="Enter a material prompt or upload a reference image.",
            )
        if reference_bytes is None:
            if guide_prompt:
                raise HTTPException(
                    status_code=400, detail="Text guidance requires a reference image."
                )
            guide_strength = 0.0
        elif not guide_prompt:
            guide_strength = 0.0

    params = JobParams(
        prompt=prompt,
        negative_prompt=negative_prompt,
        mode=mode,
        seed=seed,
        candidates=candidates,
        steps=steps,
        guidance=guidance,
        size=size,
        reference_mode=reference_mode,
        guide_prompt=guide_prompt,
        guide_strength=guide_strength,
        tileable=tileable,
    )

    try:
        job = store.create(params, reference_bytes=reference_bytes)
    except Exception as exc:  # noqa: BLE001 - invalid image bytes etc.
        # Keep the client message clean; the repr contains memory addresses.
        raise HTTPException(
            status_code=400,
            detail="Could not read the reference image. Upload a valid PNG, JPG, or WebP.",
        ) from exc

    executor.submit(run_job, job.id, store, engine)
    return JSONResponse(status_code=202, content=job.public())


@app.get("/api/jobs/{job_id}")
def get_job(job_id: str) -> dict:
    job = store.public_job(job_id)
    if job is None:
        raise HTTPException(status_code=404, detail="Job not found.")
    return job


@app.get("/api/jobs/{job_id}/download")
def download_job(job_id: str) -> FileResponse:
    job = store.get(job_id)
    if job is None:
        raise HTTPException(status_code=404, detail="Job not found.")
    if job.status != "complete":
        raise HTTPException(status_code=409, detail="Job is not complete.")
    zip_path: Path = store.build_download(job)
    return FileResponse(
        zip_path,
        media_type="application/zip",
        filename=zip_path.name,
    )


# ---------------------------------------------------------------------------
# Post-generation palette reduction (live preview + apply)
# ---------------------------------------------------------------------------

SOURCE_DIR_NAME = ".source"


def _validate_palette_fields(
    palette_pattern: str, palette_scale: int, palette_strength: float
) -> tuple[str, int, float]:
    pattern = palette_pattern.strip().lower()
    if pattern not in PATTERNS:
        raise HTTPException(
            status_code=400,
            detail=f"palette_pattern must be one of: {', '.join(PATTERNS)}.",
        )
    if not 1 <= palette_scale <= 16:
        raise HTTPException(status_code=400, detail="palette_scale must be between 1 and 16.")
    if not 0.0 <= palette_strength <= 1.0:
        raise HTTPException(status_code=400, detail="palette_strength must be between 0 and 1.")
    return pattern, int(palette_scale), float(palette_strength)


def _get_completed_candidate(job_id: str, index: int):
    with store.lock:
        job = store.jobs.get(job_id)
        if job is None:
            raise HTTPException(status_code=404, detail="Job not found.")
        if job.status != "complete":
            raise HTTPException(status_code=409, detail="Job is not complete.")
        if index < 0 or index >= len(job.candidates):
            raise HTTPException(status_code=404, detail="Candidate not found.")
        return job, job.candidates[index]


def _candidate_dir(candidate: dict) -> Path:
    return OUTPUT_DIR / candidate["folder"]


def _basecolor_path(cand_dir: Path) -> Path:
    return cand_dir / "T_Material_BaseColor.png"


def _source_basecolor_path(cand_dir: Path) -> Path:
    return cand_dir / SOURCE_DIR_NAME / "T_Material_BaseColor.png"


def _ensure_source_backup(cand_dir: Path) -> Path:
    source = _source_basecolor_path(cand_dir)
    if not source.is_file():
        current = _basecolor_path(cand_dir)
        if not current.is_file():
            raise HTTPException(status_code=404, detail="Base Color image is missing.")
        source.parent.mkdir(parents=True, exist_ok=True)
        source.write_bytes(current.read_bytes())
    return source


async def _read_request_palette(palette: UploadFile | None, cand_dir: Path) -> list[tuple[int, int, int]]:
    if palette is not None and palette.filename:
        data = await palette.read(MAX_PALETTE_BYTES + 1)
        if len(data) > MAX_PALETTE_BYTES:
            raise HTTPException(status_code=413, detail="Palette file is too large (max 1 MB).")
        if data:
            try:
                return parse_palette_bytes(data, palette.filename)
            except ValueError as exc:
                raise HTTPException(status_code=400, detail=str(exc)) from exc
    stored = cand_dir / "palette.png"
    if stored.is_file():
        try:
            return read_palette_png(stored)
        except Exception:
            pass
    raise HTTPException(status_code=400, detail="Upload a palette PNG or .pal file.")


def _load_rgb(path: Path) -> Image.Image:
    try:
        with Image.open(path) as image:
            image.load()
            return image.convert("RGB")
    except Exception as exc:  # noqa: BLE001 - missing/corrupt output file
        raise HTTPException(status_code=404, detail="Base Color image is missing.") from exc


def _png_bytes(image: Image.Image) -> bytes:
    buf = BytesIO()
    image.save(buf, format="PNG", optimize=False)
    return buf.getvalue()


@app.post("/api/jobs/{job_id}/candidates/{index}/palette-preview")
async def palette_preview(
    job_id: str,
    index: int,
    palette_pattern: str = Form("bayer8"),
    palette_scale: int = Form(1),
    palette_strength: float = Form(1.0),
    palette: UploadFile | None = File(None),
) -> Response:
    pattern, scale, strength = _validate_palette_fields(
        palette_pattern, palette_scale, palette_strength
    )
    _job, candidate = _get_completed_candidate(job_id, index)
    cand_dir = _candidate_dir(candidate)
    colors = await _read_request_palette(palette, cand_dir)
    source = _source_basecolor_path(cand_dir)
    read_path = source if source.is_file() else _basecolor_path(cand_dir)
    base = _load_rgb(read_path)
    try:
        processed = apply_palette(base, colors, pattern, scale, strength)
    except ValueError as exc:
        raise HTTPException(status_code=400, detail=str(exc)) from exc
    return Response(
        content=_png_bytes(processed),
        media_type="image/png",
        headers={"Cache-Control": "no-store"},
    )


@app.post("/api/jobs/{job_id}/candidates/{index}/palette")
async def palette_apply(
    job_id: str,
    index: int,
    reset: bool = Form(False),
    palette_pattern: str = Form("bayer8"),
    palette_scale: int = Form(1),
    palette_strength: float = Form(1.0),
    palette: UploadFile | None = File(None),
) -> dict:
    pattern, scale, strength = _validate_palette_fields(
        palette_pattern, palette_scale, palette_strength
    )
    job, candidate = _get_completed_candidate(job_id, index)
    cand_dir = _candidate_dir(candidate)
    base_path = _basecolor_path(cand_dir)
    source_path = _source_basecolor_path(cand_dir)

    colors: list[tuple[int, int, int]] | None = None
    palette_seconds = 0.0
    if reset:
        if not source_path.is_file():
            raise HTTPException(
                status_code=409,
                detail="No original Base Color backup is available for this job.",
            )
        processed = _load_rgb(source_path)
    else:
        colors = await _read_request_palette(palette, cand_dir)
        if not source_path.is_file():
            # Jobs created before live palette editing: preserve their current
            # Base Color as the original before the first edit.
            source_path.parent.mkdir(parents=True, exist_ok=True)
            source_path.write_bytes(base_path.read_bytes())
        base = _load_rgb(source_path)
        started_palette = time.perf_counter()
        try:
            processed = apply_palette(base, colors, pattern, scale, strength)
        except ValueError as exc:
            raise HTTPException(status_code=400, detail=str(exc)) from exc
        palette_seconds = time.perf_counter() - started_palette

    # Stage the new Base Color on disk before taking the job lock.
    tmp_png = base_path.with_name(base_path.name + ".tmp")
    processed.save(tmp_png, format="PNG", optimize=False)

    with store.lock:
        _replace_with_retry(tmp_png, base_path)
        version = str(int(time.time() * 1000))
        candidate["maps"]["basecolor"] = (
            f"/outputs/{candidate['folder']}/T_Material_BaseColor.png?v={version}"
        )
        arr = np.asarray(processed, dtype=np.float32) / 255.0
        stats = seam_stats(arr)
        stats["verdict"] = seam_verdict(stats["seam_ratio"], stats["seam_ratio_low"])
        candidate["seam"]["basecolor"] = stats

        generator = candidate.get("generator")
        if reset:
            candidate["palette"] = None
            if isinstance(generator, dict):
                generator.pop("palette", None)
            old_palette = cand_dir / "palette.png"
            if old_palette.exists():
                old_palette.unlink()
        else:
            palette_info = {
                "colors": len(colors or []),
                "pattern": pattern,
                "scale": scale,
                "strength": strength,
                "seconds": round(palette_seconds, 3),
                "url": f"/outputs/{candidate['folder']}/palette.png?v={version}",
            }
            candidate["palette"] = palette_info
            if isinstance(generator, dict):
                generator["palette"] = {
                    k: v for k, v in palette_info.items() if k != "url"
                }
            pal_path = cand_dir / "palette.png"
            pal_tmp = pal_path.with_name("palette.png.tmp")
            pal_tmp.write_bytes(palette_png_bytes(colors or []))
            _replace_with_retry(pal_tmp, pal_path)

        material_path = cand_dir / "material.json"
        material_data: dict = {}
        if material_path.is_file():
            try:
                material_data = json.loads(material_path.read_text(encoding="utf-8"))
            except Exception:
                material_data = {}
        material_data["maps"] = candidate["maps"]
        material_data["seam"] = candidate["seam"]
        material_data["palette"] = candidate["palette"]
        _write_manifest_text(material_path, json.dumps(material_data, indent=2))
        store.rebuild_archive(job)
        return job.public()


# ---------------------------------------------------------------------------
# Background Remover (BiRefNet-V2-DIS5K, local only)
# ---------------------------------------------------------------------------


def _content_disposition(filename: str) -> str:
    safe = filename.replace('"', "").replace("\r", "").replace("\n", "")
    return f'attachment; filename="{safe}"'


def _bg_edges(erode: int, feather: float) -> tuple[int, float]:
    try:
        return validate_edges(erode, feather)
    except ValueError as exc:
        raise HTTPException(status_code=400, detail=str(exc)) from exc


def _bg_result_or_404(result_id: str) -> dict:
    try:
        return bg_store.get_meta(result_id)
    except KeyError as exc:
        raise HTTPException(status_code=404, detail="Result not found.") from exc


@app.get("/api/bg/status")
def bg_status() -> dict:
    return bg_engine.status()


@app.post("/api/bg/model/download")
def bg_model_download() -> dict:
    return start_download_and_load(bg_engine)


@app.get("/api/bg/results")
def bg_list_results() -> list[dict]:
    return bg_store.list()


@app.post("/api/bg/remove", status_code=201)
async def bg_remove(file: UploadFile = File(...)) -> JSONResponse:
    data = await file.read(MAX_BG_UPLOAD_BYTES + 1)
    if not data:
        raise HTTPException(status_code=400, detail="Upload an image first.")
    if len(data) > MAX_BG_UPLOAD_BYTES:
        raise HTTPException(status_code=413, detail="Image is too large (max 256 MB).")
    try:
        image = decode_image_bytes(data)
    except ValueError as exc:
        raise HTTPException(status_code=400, detail=str(exc)) from exc
    if not bg_model_present(bg_engine.model_dir):
        raise HTTPException(
            status_code=409,
            detail=f"{BG_MODEL_NAME} is not downloaded yet. Download the model first.",
        )
    try:
        rgb, mask, seconds = await run_in_threadpool(
            bg_engine.remove_background_components, image
        )
    except BgModelMissingError as exc:
        raise HTTPException(status_code=409, detail=str(exc)) from exc
    except Exception as exc:  # noqa: BLE001 - surfaced to the UI
        raise HTTPException(
            status_code=500, detail=f"Background removal failed: {str(exc)[:300]}"
        ) from exc
    meta = await run_in_threadpool(
        bg_store.save, rgb, mask, filename=file.filename or "image.png", seconds=seconds
    )
    return JSONResponse(status_code=201, content=meta)


@app.get("/api/bg/results/{result_id}")
def bg_get_result(result_id: str) -> dict:
    return _bg_result_or_404(result_id)


@app.delete("/api/bg/results/{result_id}")
def bg_delete_result(result_id: str) -> dict:
    try:
        deleted = bg_store.delete(result_id)
    except KeyError:
        deleted = False
    if not deleted:
        raise HTTPException(status_code=404, detail="Result not found.")
    return {"deleted": True, "id": result_id}


@app.get("/api/bg/results/{result_id}/original")
def bg_original(result_id: str) -> FileResponse:
    _bg_result_or_404(result_id)
    try:
        path = bg_store.original_path(result_id)
    except KeyError as exc:
        raise HTTPException(status_code=404, detail="Result not found.") from exc
    return FileResponse(path, media_type="image/png")


@app.get("/api/bg/results/{result_id}/thumb")
def bg_thumb(result_id: str) -> FileResponse:
    _bg_result_or_404(result_id)
    try:
        path = bg_store.thumb_path(result_id)
    except KeyError as exc:
        raise HTTPException(status_code=404, detail="Result not found.") from exc
    return FileResponse(path, media_type="image/png")


@app.get("/api/bg/results/{result_id}/cutout")
def bg_cutout(
    result_id: str, erode: int = 0, feather: float = 0.0, dl: bool = False
) -> Response:
    erode, feather = _bg_edges(erode, feather)
    _bg_result_or_404(result_id)
    try:
        data, meta = bg_store.cutout_png(result_id, erode, feather)
    except KeyError as exc:
        raise HTTPException(status_code=404, detail="Result not found.") from exc
    headers = None
    if dl:
        headers = {"Content-Disposition": _content_disposition(cutout_filename(meta.get("filename")))}
    return Response(content=data, media_type="image/png", headers=headers)


@app.get("/api/bg/results/{result_id}/mask")
def bg_mask(
    result_id: str, erode: int = 0, feather: float = 0.0, dl: bool = False
) -> Response:
    erode, feather = _bg_edges(erode, feather)
    _bg_result_or_404(result_id)
    try:
        data, meta = bg_store.mask_png(result_id, erode, feather)
    except KeyError as exc:
        raise HTTPException(status_code=404, detail="Result not found.") from exc
    headers = None
    if dl:
        headers = {"Content-Disposition": _content_disposition(mask_filename(meta.get("filename")))}
    return Response(content=data, media_type="image/png", headers=headers)


@app.get("/api/bg/results/{result_id}/download")
def bg_download(result_id: str, erode: int = 0, feather: float = 0.0) -> Response:
    erode, feather = _bg_edges(erode, feather)
    _bg_result_or_404(result_id)
    try:
        data, _meta, filename = bg_store.archive_zip(result_id, erode, feather)
    except KeyError as exc:
        raise HTTPException(status_code=404, detail="Result not found.") from exc
    return Response(
        content=data,
        media_type="application/zip",
        headers={"Content-Disposition": _content_disposition(filename)},
    )


# ---------------------------------------------------------------------------
# Background Remover — palette reduction + dithering (live preview + apply)
# ---------------------------------------------------------------------------


async def _read_bg_palette(
    palette: UploadFile | None, result_id: str
) -> list[tuple[int, int, int]]:
    if palette is not None and palette.filename:
        data = await palette.read(MAX_PALETTE_BYTES + 1)
        if len(data) > MAX_PALETTE_BYTES:
            raise HTTPException(status_code=413, detail="Palette file is too large (max 1 MB).")
        if data:
            try:
                return parse_palette_bytes(data, palette.filename)
            except ValueError as exc:
                raise HTTPException(status_code=400, detail=str(exc)) from exc
    try:
        stored = bg_store.palette_png_path(result_id)
        if stored.is_file():
            return read_palette_png(stored)
    except Exception:
        pass
    raise HTTPException(status_code=400, detail="Upload a palette PNG or .pal file.")


@app.get("/api/bg/results/{result_id}/palette")
def bg_palette_strip(result_id: str) -> FileResponse:
    _bg_result_or_404(result_id)
    try:
        path = bg_store.palette_png_path(result_id)
    except KeyError as exc:
        raise HTTPException(status_code=404, detail="Result not found.") from exc
    if not path.is_file():
        raise HTTPException(status_code=404, detail="No palette is applied to this result.")
    return FileResponse(path, media_type="image/png")


@app.post("/api/bg/results/{result_id}/palette-preview")
async def bg_palette_preview(
    result_id: str,
    erode: int = Form(0),
    feather: float = Form(0.0),
    palette_pattern: str = Form("bayer8"),
    palette_scale: int = Form(1),
    palette_strength: float = Form(1.0),
    palette: UploadFile | None = File(None),
) -> Response:
    _bg_result_or_404(result_id)
    erode, feather = _bg_edges(erode, feather)
    pattern, scale, strength = _validate_palette_fields(
        palette_pattern, palette_scale, palette_strength
    )
    colors = await _read_bg_palette(palette, result_id)
    try:
        data = await run_in_threadpool(
            bg_store.preview_palette_png,
            result_id,
            colors,
            pattern,
            scale,
            strength,
            erode,
            feather,
        )
    except KeyError as exc:
        raise HTTPException(status_code=404, detail="Result not found.") from exc
    except ValueError as exc:
        raise HTTPException(status_code=400, detail=str(exc)) from exc
    return Response(
        content=data,
        media_type="image/png",
        headers={"Cache-Control": "no-store"},
    )


@app.post("/api/bg/results/{result_id}/palette")
async def bg_palette_apply(
    result_id: str,
    reset: bool = Form(False),
    palette_pattern: str = Form("bayer8"),
    palette_scale: int = Form(1),
    palette_strength: float = Form(1.0),
    palette: UploadFile | None = File(None),
) -> dict:
    _bg_result_or_404(result_id)
    if reset:
        try:
            return await run_in_threadpool(bg_store.reset_palette, result_id)
        except KeyError as exc:
            raise HTTPException(status_code=404, detail="Result not found.") from exc
    pattern, scale, strength = _validate_palette_fields(
        palette_pattern, palette_scale, palette_strength
    )
    colors = await _read_bg_palette(palette, result_id)
    try:
        return await run_in_threadpool(
            bg_store.apply_palette, result_id, colors, pattern, scale, strength
        )
    except KeyError as exc:
        raise HTTPException(status_code=404, detail="Result not found.") from exc
    except ValueError as exc:
        raise HTTPException(status_code=400, detail=str(exc)) from exc


# ---------------------------------------------------------------------------
# Blender add-on download
# ---------------------------------------------------------------------------


@app.get("/api/blender/addon.zip")
def blender_addon_download() -> Response:
    try:
        data = addon_zip_bytes()
    except Exception as exc:  # noqa: BLE001 - surfaced to the UI
        raise HTTPException(
            status_code=500, detail=f"Could not build the Blender add-on package: {exc}"
        ) from exc
    filename = addon_filename(__version__)
    return Response(
        content=data,
        media_type="application/zip",
        headers={"Content-Disposition": _content_disposition(filename)},
    )
