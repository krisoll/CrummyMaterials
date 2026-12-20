"""Transient runtime state and cache paths for the CrummyMaterials loader add-on."""

from __future__ import annotations

import os
import sys
from pathlib import Path

from .client import DEFAULT_SERVER_URL


class Runtime:
    def __init__(self) -> None:
        self.server_url = DEFAULT_SERVER_URL
        # connection + recent lists
        self.connect_token = 0
        self.connection = {"state": "unknown", "error": None, "health": None}
        self.jobs: list = []
        self.jobs_error = ""
        self.bg_results: list = []
        self.bg_error = ""
        # loaded PBR material
        self.load_token = 0
        self.loading_material = False
        self.material_name: str | None = None
        self.material_job_id: str | None = None
        self.material_index: int | None = None
        self.material_candidate: dict | None = None
        self.material_status = ""
        self.material_status_error = False
        # loaded background-remover cutout
        self.bg_token = 0
        self.bg_loading = False
        self.loaded_bg_id: str | None = None
        self.bg_status = ""
        self.bg_status_error = False


runtime = Runtime()


def reset_runtime() -> None:
    global runtime
    runtime = Runtime()


def default_cache_dir() -> Path:
    if sys.platform.startswith("win"):
        base = os.environ.get("LOCALAPPDATA") or str(Path.home() / "AppData" / "Local")
        return Path(base) / "CrummyMaterialsData" / "blender_cache"
    base = os.environ.get("XDG_CACHE_HOME") or str(Path.home() / ".cache")
    return Path(base) / "crummy" / "blender_cache"


def cache_root(prefs) -> Path:
    raw = ""
    try:
        raw = (prefs.cache_dir or "").strip() if prefs is not None else ""
    except Exception:
        raw = ""
    if raw:
        expanded = os.path.expandvars(os.path.expanduser(raw))
        path = Path(expanded)
        if not path.is_absolute():
            try:
                import bpy

                if bpy.data.filepath:
                    path = Path(bpy.path.abspath(expanded))
            except Exception:
                pass
        try:
            path = path.resolve()
        except OSError:
            pass
        return path
    return default_cache_dir()


def tag_redraw() -> None:
    try:
        import bpy

        wm = bpy.context.window_manager
        for window in wm.windows:
            try:
                window.tag_redraw()
            except Exception:
                pass
    except Exception:
        pass


def short_error(message: str, limit: int = 72) -> str:
    text = " ".join(str(message or "").split())
    if len(text) > limit:
        text = text[: limit - 1].rstrip() + "…"
    return text
