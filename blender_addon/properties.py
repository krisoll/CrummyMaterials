"""Add-on preferences for the Local Studio Blender loader."""

from __future__ import annotations

import bpy

from .client import DEFAULT_SERVER_URL

HEIGHT_MODE_ITEMS = (
    ("BUMP", "Bump", "Use a Bump node with the Height map"),
    ("DISPLACEMENT", "Displacement", "Drive Material Output displacement with the Height map"),
    ("NONE", "Ignore", "Do not use the Height map"),
)


class LOCALSTUDIO_AP_preferences(bpy.types.AddonPreferences):
    bl_idname = __package__

    server_url: bpy.props.StringProperty(
        name="Server URL",
        description="Address of the local Local Studio server",
        default=DEFAULT_SERVER_URL,
    )
    cache_dir: bpy.props.StringProperty(
        name="Cache folder",
        description="Where loaded maps and cutouts are cached. Leave empty for the default local app cache folder.",
        default="",
        subtype="DIR_PATH",
    )
    assign_to_object: bpy.props.BoolProperty(
        name="Assign material to selected object",
        description="Apply a loaded material to the active object if it can hold materials",
        default=True,
    )
    mark_asset: bpy.props.BoolProperty(
        name="Mark materials as assets",
        description="Add loaded materials to the Asset Browser with description, tags and preview",
        default=True,
    )
    pack_support_maps: bpy.props.BoolProperty(
        name="Pack supporting maps into .blend",
        description="Pack Normal, Roughness, Metallic, Height and AO images into the .blend; Base Color stays linked to the cache file",
        default=False,
    )
    ao_multiply: bpy.props.BoolProperty(
        name="Multiply AO into Base Color",
        description="Multiply the derived AO map into the Principled Base Color",
        default=True,
    )
    normal_strength: bpy.props.FloatProperty(
        name="Normal strength", default=1.0, min=0.0, max=10.0, step=10
    )
    height_mode: bpy.props.EnumProperty(
        name="Height usage", items=HEIGHT_MODE_ITEMS, default="BUMP"
    )
    bump_strength: bpy.props.FloatProperty(
        name="Bump strength", default=1.0, min=0.0, max=10.0, step=10
    )
    bump_distance: bpy.props.FloatProperty(
        name="Bump distance", default=0.02, min=0.0, max=1.0, step=1
    )
    displacement_scale: bpy.props.FloatProperty(
        name="Displacement scale", default=0.05, min=0.0, max=10.0, step=10
    )

    def draw(self, context):
        layout = self.layout
        col = layout.column()
        col.prop(self, "server_url")
        col.prop(self, "cache_dir")
        col.separator()
        col.label(text="Material loading")
        col.prop(self, "assign_to_object")
        col.prop(self, "mark_asset")
        col.prop(self, "pack_support_maps")
        col.separator()
        col.label(text="Material graph")
        col.prop(self, "ao_multiply")
        col.prop(self, "normal_strength")
        col.prop(self, "height_mode")
        if self.height_mode == "BUMP":
            col.prop(self, "bump_strength")
            col.prop(self, "bump_distance")
        elif self.height_mode == "DISPLACEMENT":
            col.prop(self, "displacement_scale")


CLASSES = (LOCALSTUDIO_AP_preferences,)


def register():
    for cls in CLASSES:
        bpy.utils.register_class(cls)


def unregister():
    for cls in reversed(CLASSES):
        try:
            bpy.utils.unregister_class(cls)
        except Exception:
            pass
