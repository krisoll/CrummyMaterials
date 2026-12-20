"""CrummyMaterials Blender loader add-on entry point (Blender 5.2+ extension)."""

from __future__ import annotations

from . import operators, properties, state, ui, worker


def register():
    worker.start_timer()
    operators.register()
    properties.register()
    ui.register()
    try:
        operators.auto_refresh()
    except Exception:
        pass


def unregister():
    try:
        worker.stop_timer()
    except Exception:
        pass
    try:
        ui.unregister()
    except Exception:
        pass
    try:
        properties.unregister()
    except Exception:
        pass
    try:
        operators.unregister()
    except Exception:
        pass
    try:
        state.reset_runtime()
    except Exception:
        pass
