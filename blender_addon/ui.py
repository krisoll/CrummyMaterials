"""Streamlined N-panel UI for the Local Studio Blender loader add-on."""

from __future__ import annotations

import bpy

from . import operators, state
from .state import runtime, short_error

CATEGORY = "Local Studio"
RECENT_LIMIT = 6
CANDIDATES_PER_ROW = 3


class LOCALSTUDIO_PT_main(bpy.types.Panel):
    bl_idname = "LOCALSTUDIO_PT_main"
    bl_label = "Local Studio"
    bl_space_type = "VIEW_3D"
    bl_region_type = "UI"
    bl_category = CATEGORY

    def draw(self, context):
        layout = self.layout
        prefs = operators._prefs(context)

        # ---- Server / refresh
        box = layout.box()
        col = box.column(align=True)
        col.label(text="Server", icon="WORLD")
        if prefs is not None:
            col.prop(prefs, "server_url", text="")
        conn = runtime.connection
        conn_state = conn.get("state")
        if conn_state == "ok":
            health = conn.get("health") or {}
            col.label(text=f"Connected - Local Studio {health.get('version', '?')}", icon="CHECKMARK")
        elif conn_state == "checking":
            col.label(text="Refreshing...", icon="TIME")
        elif conn_state == "error":
            col.label(text="Server unreachable", icon="ERROR")
            col.label(text=short_error(str(conn.get("error") or ""), 46))
        else:
            col.label(text="Not checked yet", icon="INFO")
        row = col.row(align=True)
        row.scale_y = 1.1
        row.operator("localstudio.refresh", text="Refresh Recent Jobs", icon="FILE_REFRESH")

        # ---- Background Remover recent results
        layout.separator()
        box = layout.box()
        col = box.column(align=True)
        col.label(text="Background Remover", icon="IMAGE_DATA")
        if runtime.bg_error:
            col.label(text=short_error(runtime.bg_error, 46), icon="ERROR")
        bg_results = runtime.bg_results or []
        if bg_results:
            for item in bg_results[:RECENT_LIMIT]:
                if not isinstance(item, dict):
                    continue
                result_id = str(item.get("id") or "")
                pal = item.get("palette") or {}
                colors = int(pal.get("colors") or 0)
                pal_tag = f" · {colors}c palette" if colors else ""
                text = (
                    f"{item.get('filename') or 'cutout'} · "
                    f"{item.get('width')}x{item.get('height')}{pal_tag}"
                )
                row = col.row(align=True)
                row.enabled = not runtime.bg_loading
                row.label(text=short_error(text, 38), icon="FILE")
                loaded = runtime.loaded_bg_id == result_id
                op = row.operator(
                    "localstudio.load_bg_result",
                    text="Reload" if loaded else "Load",
                )
                op.result_id = result_id
            if len(bg_results) > RECENT_LIMIT:
                col.label(text=f"Showing newest {RECENT_LIMIT} of {len(bg_results)} results.")
        else:
            col.label(text="No recent cutouts.")
        if runtime.bg_loading:
            col.label(text="Loading cutout...", icon="TIME")
        if runtime.bg_status:
            col.label(
                text=short_error(runtime.bg_status, 52),
                icon="ERROR" if runtime.bg_status_error else "INFO",
            )

        # ---- Texture Generator recent jobs
        layout.separator()
        box = layout.box()
        col = box.column(align=True)
        col.label(text="Texture Generator", icon="MATERIAL")
        if runtime.jobs_error:
            col.label(text=short_error(runtime.jobs_error, 46), icon="ERROR")
        jobs = [
            job
            for job in (runtime.jobs or [])
            if isinstance(job, dict)
            and job.get("status") == "complete"
            and (job.get("candidates") or [])
        ]
        if jobs:
            for job in jobs[:RECENT_LIMIT]:
                job_id = str(job.get("id") or "")
                params = job.get("params") or {}
                candidates = job.get("candidates") or []
                first = candidates[0] if isinstance(candidates[0], dict) else {}
                title = str(
                    params.get("prompt")
                    or params.get("guide_prompt")
                    or first.get("title")
                    or job_id
                )
                size = first.get("size") or params.get("size") or "?"
                job_box = col.box()
                job_box.label(text=short_error(f"{title} · {size}px", 36), icon="FILE")
                row = None
                for i, cand in enumerate(candidates):
                    if not isinstance(cand, dict):
                        continue
                    if i % CANDIDATES_PER_ROW == 0:
                        row = job_box.row(align=True)
                        row.enabled = not runtime.loading_material
                    pal = cand.get("palette") or {}
                    colors = int(pal.get("colors") or 0)
                    label = str(cand.get("title") or f"Seed {cand.get('seed', i)}")
                    if colors:
                        label = f"{label} · {colors}c"
                    loaded = (
                        runtime.material_job_id == job_id
                        and runtime.material_index == i
                    )
                    kwargs = {"text": label}
                    if loaded:
                        kwargs["icon"] = "CHECKMARK"
                    op = row.operator("localstudio.load_candidate", **kwargs)
                    op.job_id = job_id
                    op.index = i
            if len(jobs) > RECENT_LIMIT:
                col.label(text=f"Showing newest {RECENT_LIMIT} of {len(jobs)} jobs.")
        else:
            col.label(text="No completed texture jobs.")
        if runtime.loading_material:
            col.label(text="Loading material...", icon="TIME")
        if runtime.material_status:
            col.label(
                text=short_error(runtime.material_status, 52),
                icon="ERROR" if runtime.material_status_error else "INFO",
            )

        layout.separator()
        layout.label(text="Edit palettes in the web UI; Load uses saved results.", icon="INFO")


CLASSES = (LOCALSTUDIO_PT_main,)


def register():
    for cls in CLASSES:
        bpy.utils.register_class(cls)


def unregister():
    for cls in reversed(CLASSES):
        try:
            bpy.utils.unregister_class(cls)
        except Exception:
            pass
