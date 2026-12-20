"""Job storage and a single-GPU background worker."""

from __future__ import annotations

import json
import re
import secrets
import shutil
import threading
import time
import traceback
import zipfile
from dataclasses import dataclass, field
from datetime import datetime, timezone
from io import BytesIO
from pathlib import Path
from typing import Any

from PIL import Image

from . import __version__
from .config import MODEL_README_URL, MODEL_REPO_ID, MODEL_REVISION, OUTPUT_DIR
from .engine import ModelEngine
from .faithful import generate_faithful_material
from .postprocess import save_material
from .schemas import JobParams


def utc_now() -> str:
    return datetime.now(timezone.utc).isoformat(timespec="seconds")


def _replace_with_retry(tmp: Path, path: Path, attempts: int = 6) -> None:
    """Replace a file with retries for transient SMB permission errors."""
    for attempt in range(attempts):
        try:
            tmp.replace(path)
            return
        except PermissionError:
            if attempt == attempts - 1:
                path.write_bytes(tmp.read_bytes())
                try:
                    tmp.unlink()
                except OSError:
                    pass
                return
            time.sleep(0.12 * (attempt + 1))


def _write_manifest_text(path: Path, text: str, attempts: int = 6) -> None:
    """Write a manifest atomically, with retries for transient SMB locks.

    On a NAS share, replacing a file that another client (indexer, antivirus,
    Explorer preview) briefly holds open can fail with WinError 5 even though
    the temp file is complete. Retry the rename, then fall back to an in-place
    write so a finished job is not marked failed after generation succeeded.
    """
    tmp = path.with_name(path.name + ".tmp")
    for attempt in range(attempts):
        try:
            tmp.write_text(text, encoding="utf-8")
            tmp.replace(path)
            return
        except PermissionError:
            if attempt == attempts - 1:
                try:
                    path.write_text(text, encoding="utf-8")
                finally:
                    try:
                        tmp.unlink()
                    except OSError:
                        pass
                return
            time.sleep(0.12 * (attempt + 1))


def slugify(text: str, fallback: str = "material") -> str:
    slug = re.sub(r"[^a-zA-Z0-9]+", "-", text.strip().lower()).strip("-")
    return slug[:40] or fallback


def _flatten_reference_rgb(image: Image.Image) -> Image.Image:
    """Return an opaque RGB reference, compositing transparency onto white."""
    if image.mode in ("RGBA", "LA") or "transparency" in image.info:
        rgba = image.convert("RGBA")
        white = Image.new("RGBA", rgba.size, (255, 255, 255, 255))
        white.alpha_composite(rgba)
        return white.convert("RGB")
    return image.convert("RGB")


@dataclass
class Job:
    id: str
    params: JobParams
    folder: str
    status: str = "queued"
    phase: str = "Queued"
    progress: float = 0.0
    created_at: str = field(default_factory=utc_now)
    updated_at: str = field(default_factory=utc_now)
    candidates: list[dict[str, Any]] = field(default_factory=list)
    error: str | None = None
    zip_name: str | None = None

    @property
    def output_dir(self) -> Path:
        return OUTPUT_DIR / self.folder

    @property
    def download_url(self) -> str | None:
        if self.status == "complete" and self.zip_name:
            return f"/api/jobs/{self.id}/download"
        return None

    def public(self) -> dict[str, Any]:
        return {
            "id": self.id,
            "status": self.status,
            "phase": self.phase,
            "progress": round(float(self.progress), 4),
            "created_at": self.created_at,
            "updated_at": self.updated_at,
            "params": self.params.model_dump(),
            "candidates": self.candidates,
            "error": self.error,
            "download_url": self.download_url,
            "output_folder": self.folder,
        }

    def manifest(self) -> dict[str, Any]:
        return {
            "app": "CrummyMaterials",
            "app_version": __version__,
            "job_id": self.id,
            "status": self.status,
            "params": self.params.model_dump(),
            "created_at": self.created_at,
            "updated_at": self.updated_at,
            "candidates": self.candidates,
            "error": self.error,
            "zip_name": self.zip_name,
            "download_url": self.download_url,
            "model": {
                "repo_id": MODEL_REPO_ID,
                "revision": MODEL_REVISION,
                "model_card": MODEL_README_URL,
                "license_note": "StableMaterials is tagged OpenRAIL on Hugging Face. Review the model card before use.",
            },
        }


class JobStore:
    def __init__(self) -> None:
        self.jobs: dict[str, Job] = {}
        self.lock = threading.RLock()
        self._load_history()

    def _load_history(self) -> None:
        if not OUTPUT_DIR.exists():
            return
        manifests = sorted(
            OUTPUT_DIR.glob("*/manifest.json"),
            key=lambda p: p.stat().st_mtime,
            reverse=True,
        )
        for path in manifests[:50]:
            try:
                data = json.loads(path.read_text(encoding="utf-8"))
                job_id = data["job_id"]
                params = JobParams(**data["params"])
                status = data.get("status", "complete")
                job = Job(
                    id=job_id,
                    params=params,
                    folder=job_id,
                    status="complete" if status == "complete" else "error",
                    phase="Complete" if status == "complete" else "Interrupted",
                    progress=1.0 if status == "complete" else 0.0,
                    created_at=data.get("created_at", utc_now()),
                    updated_at=data.get("updated_at", utc_now()),
                    candidates=data.get("candidates", []),
                    error=data.get("error"),
                    zip_name=data.get("zip_name"),
                )
                zip_path = OUTPUT_DIR / job_id / (job.zip_name or "")
                if job.status == "complete" and (not job.zip_name or not zip_path.is_file()):
                    job.zip_name = self._build_zip(job).name
                self.jobs[job.id] = job
            except Exception:
                continue

    def _write_json(self, job: Job) -> None:
        job.output_dir.mkdir(parents=True, exist_ok=True)
        _write_manifest_text(job.output_dir / "manifest.json", json.dumps(job.manifest(), indent=2))

    def write_manifest(self, job: Job) -> None:
        with self.lock:
            job.updated_at = utc_now()
            data = job.manifest()
            if job.zip_name:
                data["zip_name"] = job.zip_name
            _write_manifest_text(job.output_dir / "manifest.json", json.dumps(data, indent=2))

    def create(
        self,
        params: JobParams,
        reference_bytes: bytes | None = None,
    ) -> Job:
        with self.lock:
            job_id = time.strftime("%Y%m%d-%H%M%S") + "-" + secrets.token_hex(3)
            folder = job_id
            job_dir = OUTPUT_DIR / folder
            job_dir.mkdir(parents=True, exist_ok=True)

            has_reference = reference_bytes is not None
            params = params.model_copy(update={"has_reference": has_reference})

            if reference_bytes is not None:
                raw = Image.open(BytesIO(reference_bytes))
                raw.load()
                _flatten_reference_rgb(raw).save(job_dir / "reference.png", format="PNG")

            (job_dir / "request.json").write_text(
                json.dumps(params.model_dump(), indent=2), encoding="utf-8"
            )
            job = Job(id=job_id, params=params, folder=folder)
            self.jobs[job_id] = job
            self._write_json(job)
            return job

    def get(self, job_id: str) -> Job | None:
        with self.lock:
            return self.jobs.get(job_id)

    def public_job(self, job_id: str) -> dict[str, Any] | None:
        with self.lock:
            job = self.jobs.get(job_id)
            return job.public() if job else None

    def list_public(self, limit: int = 20) -> list[dict[str, Any]]:
        with self.lock:
            jobs = sorted(self.jobs.values(), key=lambda j: j.created_at, reverse=True)
            return [job.public() for job in jobs[:limit]]

    def add_candidate(self, job_id: str, candidate: dict[str, Any]) -> None:
        with self.lock:
            job = self.jobs[job_id]
            job.candidates.append(candidate)
            job.updated_at = utc_now()
            self.write_manifest(job)

    def update(self, job_id: str, **fields: Any) -> None:
        with self.lock:
            job = self.jobs[job_id]
            for key, value in fields.items():
                setattr(job, key, value)
            job.updated_at = utc_now()

    @staticmethod
    def zip_name_for(job: Job) -> str:
        return f"crummy-materials-{slugify(job.params.prompt, job.id)}-{job.id}.zip"

    @staticmethod
    def _build_zip(job: Job) -> Path:
        zip_name = JobStore.zip_name_for(job)
        zip_path = job.output_dir / zip_name
        tmp_path = zip_path.with_suffix(".zip.tmp")
        model_notice = (
            "CrummyMaterials material export\n"
            "==========================\n\n"
            f"Model: {MODEL_REPO_ID}\n"
            f"Revision: {MODEL_REVISION}\n"
            f"Model card: {MODEL_README_URL}\n\n"
            "StableMaterials is tagged OpenRAIL on Hugging Face. Review its model card\n"
            "and license before using the model or its outputs. The model weights are not\n"
            "included in this archive.\n"
        )
        with zipfile.ZipFile(tmp_path, "w", compression=zipfile.ZIP_DEFLATED) as zf:
            zf.writestr("MODEL_NOTICE.txt", model_notice)
            for path in sorted(job.output_dir.rglob("*")):
                if not path.is_file():
                    continue
                if path == zip_path or path == tmp_path:
                    continue
                if ".source" in path.relative_to(job.output_dir).parts:
                    continue
                if path.name == "manifest.json":
                    # Archive a copy under a clearer name, with derived file names.
                    data = job.manifest()
                    data["zip_name"] = zip_name
                    zf.writestr(
                        "material_manifest.json",
                        json.dumps(data, indent=2),
                    )
                    continue
                zf.write(path, path.relative_to(job.output_dir).as_posix())
        _replace_with_retry(tmp_path, zip_path)
        return zip_path

    def rebuild_archive(self, job: Job) -> Path:
        """Rewrite manifests and the ZIP after post-generation edits."""
        with self.lock:
            job.updated_at = utc_now()
            self.write_manifest(job)
            zip_path = self._build_zip(job)
            job.zip_name = zip_path.name
            self.write_manifest(job)
            return zip_path

    def build_download(self, job: Job) -> Path:
        with self.lock:
            zip_path = job.output_dir / (job.zip_name or "")
            if job.zip_name and zip_path.is_file():
                return zip_path
            zip_path = self._build_zip(job)
            job.zip_name = zip_path.name
            self.write_manifest(job)
            return zip_path


def run_job(job_id: str, store: JobStore, engine: ModelEngine) -> None:
    """Worker entry point. Runs in the single-thread executor."""
    with store.lock:
        job = store.jobs.get(job_id)
    if job is None:
        return

    started = time.perf_counter()
    job_dir = job.output_dir
    ref_path = (job_dir / "reference.png") if job.params.has_reference else None
    total = job.params.candidates
    faithful_mode = job.params.reference_mode == "faithful"

    try:
        store.update(
            job_id,
            status="running",
            phase="Deriving PBR maps from photo" if faithful_mode else "Preparing model",
            progress=0.02,
            error=None,
        )
        store.write_manifest(job)

        for index in range(total):
            seed = job.params.seed + index
            store.update(
                job_id,
                phase=(
                    "Building faithful material maps"
                    if faithful_mode
                    else f"Generating {index + 1}/{total} · seed {seed}"
                ),
                progress=0.05 + 0.9 * (index / total),
            )
            store.write_manifest(job)

            if faithful_mode:
                if ref_path is None or not ref_path.is_file():
                    raise FileNotFoundError("Reference image is missing for faithful mode.")
                maps, elapsed, info = generate_faithful_material(ref_path, job.params.size)
                info = {
                    "mode": "faithful",
                    "steps": 0,
                    "guidance": 0.0,
                    "seed": seed,
                    **info,
                }
            else:
                maps, elapsed, info = engine.generate(
                    prompt=job.params.prompt,
                    negative_prompt=job.params.negative_prompt,
                    mode=job.params.mode,
                    steps=job.params.steps,
                    guidance=job.params.guidance,
                    seed=seed,
                    reference_path=ref_path,
                    size=job.params.size,
                    guide_prompt=job.params.guide_prompt,
                    guide_strength=job.params.guide_strength,
                )
            if store.get(job_id).status == "error":  # defensive
                return

            candidate_name = f"{index + 1:02d}_seed-{seed}"
            rel_folder = f"{job.folder}/{candidate_name}"
            candidate_dir = OUTPUT_DIR / rel_folder
            result = save_material(maps, candidate_dir)
            # Original Base Color for post-generation palette editing.
            source_dir = candidate_dir / ".source"
            source_dir.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(
                candidate_dir / result["files"]["basecolor"],
                source_dir / "T_Material_BaseColor.png",
            )

            files: dict[str, str] = result["files"]
            urls = {
                key: f"/outputs/{rel_folder}/{filename}"
                for key, filename in files.items()
            }
            detection = result["normal"]
            candidate = {
                "index": index,
                "seed": seed,
                "title": "Photo" if faithful_mode else f"Seed {seed}",
                "folder": rel_folder,
                "maps": urls,
                "seam": result["seam"],
                "normal_convention": detection["convention"],
                "normal_confidence": detection["confidence"],
                "normal_corr_x": detection.get("corr_x"),
                "generation_seconds": round(float(elapsed), 3),
                "size": int(result["size"]),
                "render_size": int(info.get("render_size", result["size"])),
                "resampled": bool(info.get("resampled", False)),
                "resample_mode": info.get("resample_mode"),
                "guide_method": info.get("guide_method"),
                "palette": None,
                "generator": info,
            }
            (candidate_dir / "material.json").write_text(
                json.dumps(
                    {
                        "prompt": job.params.prompt,
                        "negative_prompt": job.params.negative_prompt,
                        "seed": seed,
                        "size": result["size"],
                        "render_size": info.get("render_size"),
                        "resampled": info.get("resampled"),
                        "resample_mode": info.get("resample_mode"),
                        "reference_mode": job.params.reference_mode,
                        "guide_prompt": job.params.guide_prompt,
                        "guide_strength": job.params.guide_strength,
                        "guide_method": info.get("guide_method"),
                        "palette": None,
                        "maps": urls,
                        "seam": result["seam"],
                        "normal": detection,
                        "model": {
                            "repo_id": MODEL_REPO_ID,
                            "revision": MODEL_REVISION,
                        },
                    },
                    indent=2,
                ),
                encoding="utf-8",
            )
            store.add_candidate(job_id, candidate)
            store.update(
                job_id,
                progress=0.05 + 0.9 * ((index + 1) / total),
                phase=f"Finished {index + 1}/{total}",
            )
            store.write_manifest(job)

        zip_name = JobStore.zip_name_for(job)
        store.update(
            job_id,
            status="complete",
            phase="Complete",
            progress=1.0,
            zip_name=zip_name,
        )
        store.write_manifest(job)
        # Build the ZIP after the job is marked complete so the archived
        # material_manifest.json records the final state and download URL.
        store.build_download(job)
        total_seconds = time.perf_counter() - started
        with store.lock:
            data = job.manifest()
            data["zip_name"] = job.zip_name
            data["total_seconds"] = round(total_seconds, 2)
            _write_manifest_text(job.output_dir / "manifest.json", json.dumps(data, indent=2))
    except Exception as exc:  # noqa: BLE001 - surface any inference failure to the UI
        traceback.print_exc()
        store.update(
            job_id,
            status="error",
            phase="Failed",
            error=str(exc),
        )
        store.write_manifest(job)
