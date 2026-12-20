"""Blender operators for the streamlined Local Studio loader add-on."""

from __future__ import annotations

import re
import traceback
from pathlib import Path

import bpy

from . import materials, state, worker
from .client import LocalStudioClient, LocalStudioError
from .state import runtime, short_error


# --------------------------------------------------------------------- helpers


def _prefs(context=None):
    try:
        ctx = context if context is not None else bpy.context
        addon = ctx.preferences.addons.get(__package__)
        if addon is not None:
            return addon.preferences
    except Exception:
        pass
    try:
        addon = bpy.context.preferences.addons.get(__package__)
        if addon is not None:
            return addon.preferences
    except Exception:
        pass
    return None


def _make_client(context=None) -> LocalStudioClient:
    prefs = _prefs(context)
    if prefs is not None:
        try:
            raw = (prefs.server_url or "").strip()
            if raw:
                runtime.server_url = raw
        except Exception:
            pass
    return LocalStudioClient(runtime.server_url)


def _cache_root(context=None) -> Path:
    return state.cache_root(_prefs(context))


def _slug(text: str, limit: int = 24) -> str:
    cleaned = "".join(ch if ch.isalnum() else "_" for ch in str(text or "")).strip("_")
    while "__" in cleaned:
        cleaned = cleaned.replace("__", "_")
    return (cleaned or "item")[:limit]


def _bg_stem(name: str) -> str:
    stem = Path(name or "image").stem or "image"
    cleaned = re.sub(r"[^A-Za-z0-9._-]+", "_", stem).strip("._-")
    return (cleaned or "image")[:48]


def _candidate_from_job(job: dict | None, index: int) -> dict | None:
    if not isinstance(job, dict):
        return None
    candidates = job.get("candidates") or []
    if 0 <= int(index) < len(candidates):
        return candidates[int(index)]
    return None


def _merge_job(fresh: dict) -> None:
    job_id = fresh.get("id")
    for i, item in enumerate(runtime.jobs):
        if isinstance(item, dict) and item.get("id") == job_id:
            runtime.jobs[i] = fresh
            return
    runtime.jobs.insert(0, fresh)


def _merge_bg_result(meta: dict) -> None:
    result_id = meta.get("id")
    for i, item in enumerate(runtime.bg_results):
        if isinstance(item, dict) and item.get("id") == result_id:
            runtime.bg_results[i] = meta
            return
    runtime.bg_results.insert(0, meta)


# ----------------------------------------------------------------- connection


def refresh_async(context=None) -> None:
    """Fetch server health plus the recent PBR jobs and background results."""
    cl = _make_client(context)
    runtime.connect_token += 1
    token = runtime.connect_token
    runtime.connection["state"] = "checking"
    runtime.connection["error"] = None
    state.tag_redraw()

    def task():
        health = cl.health()
        jobs: list = []
        jobs_error = ""
        try:
            jobs = cl.list_jobs()
        except Exception as exc:  # noqa: BLE001
            jobs_error = str(exc)
        bg_results: list = []
        bg_error = ""
        try:
            bg_results = cl.bg_list_results()
        except Exception as exc:  # noqa: BLE001
            bg_error = str(exc)
        return health, jobs, jobs_error, bg_results, bg_error

    def done(result):
        if token != runtime.connect_token:
            return
        health, jobs, jobs_error, bg_results, bg_error = result
        runtime.connection.update(state="ok", health=health, error=None)
        runtime.jobs = jobs if isinstance(jobs, list) else []
        runtime.jobs_error = short_error(jobs_error, 80) if jobs_error else ""
        runtime.bg_results = bg_results if isinstance(bg_results, list) else []
        runtime.bg_error = short_error(bg_error, 80) if bg_error else ""
        state.tag_redraw()

    def fail(exc):
        if token != runtime.connect_token:
            return
        runtime.connection.update(state="error", error=str(exc), health=None)
        state.tag_redraw()

    worker.submit(task, done, fail)


def auto_refresh() -> None:
    try:
        prefs = _prefs(None)
        if prefs is not None:
            raw = (prefs.server_url or "").strip()
            if raw:
                runtime.server_url = raw
        refresh_async(None)
    except Exception:
        traceback.print_exc()


class LOCALSTUDIO_OT_refresh(bpy.types.Operator):
    bl_idname = "localstudio.refresh"
    bl_label = "Refresh Recent Jobs"
    bl_description = "Refresh the server status, recent texture jobs and recent cutouts"

    def execute(self, context):
        refresh_async(context)
        return {"FINISHED"}


# ------------------------------------------------------------ load PBR material


class LOCALSTUDIO_OT_load_candidate(bpy.types.Operator):
    bl_idname = "localstudio.load_candidate"
    bl_label = "Load Material"
    bl_description = "Load this candidate's saved maps (including palette edits) as a Principled material"
    job_id: bpy.props.StringProperty(default="")
    index: bpy.props.IntProperty(default=0)

    def execute(self, context):
        job_id = (self.job_id or "").strip()
        if not job_id:
            self.report({"ERROR"}, "No texture job selected.")
            return {"CANCELLED"}
        if runtime.loading_material:
            return {"CANCELLED"}
        prefs = _prefs(context)
        if prefs is None:
            self.report({"ERROR"}, "Add-on preferences are unavailable.")
            return {"CANCELLED"}
        index = int(self.index)
        cl = _make_client(context)
        cache = str(_cache_root(context))
        runtime.load_token += 1
        token = runtime.load_token
        runtime.loading_material = True
        runtime.material_status_error = False
        runtime.material_status = "Loading material..."
        state.tag_redraw()

        def task():
            fresh = cl.get_job(job_id)
            if fresh.get("status") != "complete":
                raise LocalStudioError("That job is not complete yet.")
            cand = _candidate_from_job(fresh, index)
            if cand is None:
                raise LocalStudioError("Candidate not found.")
            maps = cand.get("maps") or {}
            folder = Path(cache) / "pbr" / job_id / str(cand.get("folder") or f"candidate-{index}")
            file_specs = (
                ("basecolor", "T_Material_BaseColor.png"),
                ("normal_opengl", "T_Material_Normal_OpenGL.png"),
                ("height", "T_Material_Height.png"),
                ("roughness", "T_Material_Roughness.png"),
                ("metallic", "T_Material_Metallic.png"),
                ("ao", "T_Material_AO.png"),
                ("orm", "T_Material_ORM.png"),
            )
            files: dict[str, str] = {}
            for key, filename in file_specs:
                url = maps.get(key)
                if not url:
                    raise LocalStudioError(f"Candidate map '{key}' is missing.")
                files[key] = str(cl.download_to(url, folder / filename))
            return fresh, cand, files

        def done(result):
            if token != runtime.load_token:
                return
            fresh, cand, files = result
            runtime.loading_material = False
            _merge_job(fresh)
            try:
                info = materials.build_candidate_material(fresh, cand, files, index, prefs)
            except Exception as exc:
                runtime.material_status_error = True
                runtime.material_status = short_error("Material build failed: " + str(exc), 84)
                state.tag_redraw()
                return
            mat = info["material"]
            runtime.material_name = mat.name
            runtime.material_job_id = job_id
            runtime.material_index = index
            runtime.material_candidate = cand
            runtime.material_status_error = False
            status = "Material loaded."
            if bool(getattr(prefs, "assign_to_object", True)):
                obj = materials.assign_to_active_object(mat)
                if obj is not None:
                    status = short_error(f"Material loaded on {obj.name}.", 80)
                else:
                    status = "Material created (no object selected)."
            runtime.material_status = status
            state.tag_redraw()

        def fail(exc):
            if token != runtime.load_token:
                return
            runtime.loading_material = False
            runtime.material_status_error = True
            runtime.material_status = short_error("Load failed: " + str(exc), 84)
            state.tag_redraw()

        worker.submit(task, done, fail)
        return {"FINISHED"}


# --------------------------------------------------------- load cutout result


class LOCALSTUDIO_OT_load_bg_result(bpy.types.Operator):
    bl_idname = "localstudio.load_bg_result"
    bl_label = "Load Cutout"
    bl_description = "Load this cutout (with applied palette) as a transparent image plane"
    result_id: bpy.props.StringProperty(default="")

    def execute(self, context):
        result_id = (self.result_id or "").strip()
        if not result_id:
            self.report({"ERROR"}, "No cutout result selected.")
            return {"CANCELLED"}
        if runtime.bg_loading:
            return {"CANCELLED"}
        cl = _make_client(context)
        cache_str = str(_cache_root(context))
        runtime.bg_token += 1
        token = runtime.bg_token
        runtime.bg_loading = True
        runtime.bg_status_error = False
        runtime.bg_status = "Loading cutout..."
        state.tag_redraw()

        def task():
            meta = cl.bg_get_result(result_id)
            cutout = cl.bg_cutout(result_id, 0, 0)
            return meta, cutout

        def done(result):
            if token != runtime.bg_token:
                return
            meta, cutout = result
            runtime.bg_loading = False
            _merge_bg_result(meta)
            try:
                stem = _bg_stem(str(meta.get("filename") or "image"))
                out_path = Path(cache_str) / "bg" / result_id / f"{stem}-nobg.png"
                materials.write_bytes_atomic(out_path, cutout)
                image_name = f"LS_BG_{_slug(result_id, 24)}_cutout"
                info = materials.build_cutout_plane(image_name, out_path, stem)
            except Exception as exc:
                runtime.bg_status_error = True
                runtime.bg_status = short_error("Cutout load failed: " + str(exc), 84)
                state.tag_redraw()
                return
            runtime.loaded_bg_id = result_id
            runtime.bg_status_error = False
            runtime.bg_status = short_error(f"Loaded cutout: {info['object'].name}", 80)
            state.tag_redraw()

        def fail(exc):
            if token != runtime.bg_token:
                return
            runtime.bg_loading = False
            runtime.bg_status_error = True
            runtime.bg_status = short_error("Load failed: " + str(exc), 84)
            state.tag_redraw()

        worker.submit(task, done, fail)
        return {"FINISHED"}


# ------------------------------------------------------------------- registry

CLASSES = (
    LOCALSTUDIO_OT_refresh,
    LOCALSTUDIO_OT_load_candidate,
    LOCALSTUDIO_OT_load_bg_result,
)


def register():
    for cls in CLASSES:
        bpy.utils.register_class(cls)


def unregister():
    for cls in reversed(CLASSES):
        try:
            bpy.utils.unregister_class(cls)
        except Exception:
            pass
