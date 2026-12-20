"""Blender material builders for CrummyMaterials PBR maps and cutout planes."""

from __future__ import annotations

import os
from pathlib import Path

import bpy

IMAGE_COLORSPACES = {
    "basecolor": "sRGB",
    "ao": "Non-Color",
    "normal": "Non-Color",
    "roughness": "Non-Color",
    "metallic": "Non-Color",
    "height": "Non-Color",
    "orm": "Non-Color",
}


def _slug(text: str, limit: int = 24) -> str:
    cleaned = "".join(ch if ch.isalnum() else "_" for ch in str(text or "")).strip("_")
    while "__" in cleaned:
        cleaned = cleaned.replace("__", "_")
    return (cleaned or "material")[:limit]


def set_colorspace(image: bpy.types.Image, name: str) -> None:
    try:
        image.colorspace_settings.name = name
    except Exception:
        pass


def load_or_reuse_image(name: str, path: str | os.PathLike, colorspace: str) -> bpy.types.Image:
    """Load an image from ``path`` or refresh an existing image datablock."""
    path_str = str(Path(path))
    image = bpy.data.images.get(name)
    if image is None:
        image = bpy.data.images.load(path_str, check_existing=False)
        image.name = name
    else:
        try:
            if image.packed_file is None:
                image.filepath = path_str
                image.reload()
            elif os.path.normcase(os.path.abspath(bpy.path.abspath(image.filepath))) != os.path.normcase(os.path.abspath(path_str)):
                try:
                    image.unpack(method="REMOVE")
                except Exception:
                    pass
                image.filepath = path_str
                image.reload()
        except Exception:
            try:
                image.filepath = path_str
            except Exception:
                pass
            try:
                image.reload()
            except Exception:
                pass
    try:
        image.filepath = path_str
    except Exception:
        pass
    set_colorspace(image, colorspace)
    try:
        image.use_fake_user = True
    except Exception:
        pass
    return image


def reload_image(image_name: str | None) -> bool:
    if not image_name:
        return False
    image = bpy.data.images.get(image_name)
    if image is None:
        return False
    try:
        if image.packed_file is not None:
            try:
                image.unpack(method="REMOVE")
            except Exception:
                pass
        image.reload()
        return True
    except Exception:
        return False


def write_bytes_atomic(path: str | os.PathLike, data: bytes) -> None:
    target = Path(path)
    target.parent.mkdir(parents=True, exist_ok=True)
    tmp = target.with_name(target.name + ".tmp")
    tmp.write_bytes(data)
    try:
        os.replace(tmp, target)
    except OSError:
        target.write_bytes(data)
        try:
            tmp.unlink()
        except OSError:
            pass


def material_name(job: dict, candidate: dict) -> str:
    params = job.get("params") or {}
    source = (
        params.get("prompt")
        or params.get("guide_prompt")
        or candidate.get("title")
        or "material"
    )
    title = _slug(candidate.get("title") or f"seed_{candidate.get('seed', 0)}", 18)
    return f"LS_{_slug(source, 28)}_{title}"


def palette_tag(palette: dict | None) -> str:
    if not palette or not int(palette.get("colors") or 0):
        return ""
    strength = round(float(palette.get("strength", 1.0)) * 100)
    return (
        f"{int(palette['colors'])}c {palette.get('pattern', '?')} "
        f"{int(palette.get('scale') or 1)}px {strength}%"
    )


def update_palette_props(mat: bpy.types.Material | None, candidate: dict | None) -> None:
    if mat is None:
        return
    pal = (candidate or {}).get("palette") or {}
    try:
        mat["crummy_materials_palette"] = palette_tag(pal)
    except Exception:
        pass


def find_material(job_id: str, index: int) -> bpy.types.Material | None:
    for mat in bpy.data.materials:
        try:
            if (
                mat.get("crummy_materials_job_id") == job_id
                and int(mat.get("crummy_materials_candidate", -1)) == int(index)
            ):
                return mat
        except Exception:
            continue
    return None


def _tex_node(nodes, name: str, image: bpy.types.Image, location: tuple[float, float]):
    node = nodes.new("ShaderNodeTexImage")
    node.name = name
    node.label = name
    node.image = image
    node.location = location
    node.extension = "REPEAT"
    node.interpolation = "Linear"
    return node


def _mix_multiply_rgba(nt, base_socket, ao_socket, location: tuple[float, float]):
    """Create a ShaderNodeMix(MULTIPLY, RGBA) and return its output socket."""
    nodes = nt.nodes
    mix = nodes.new("ShaderNodeMix")
    mix.data_type = "RGBA"
    mix.blend_type = "MULTIPLY"
    mix.location = location
    fac = next(
        (s for s in mix.inputs if s.enabled and s.type == "VALUE" and s.identifier.startswith("Factor")),
        None,
    )
    if fac is not None:
        fac.default_value = 1.0
    a_sock = next(s for s in mix.inputs if s.enabled and s.type == "RGBA" and s.identifier.startswith("A_"))
    b_sock = next(s for s in mix.inputs if s.enabled and s.type == "RGBA" and s.identifier.startswith("B_"))
    out_sock = next(o for o in mix.outputs if o.enabled and o.type == "RGBA")
    nt.links.new(base_socket, a_sock)
    nt.links.new(ao_socket, b_sock)
    return out_sock


def build_candidate_material(
    job: dict,
    candidate: dict,
    files: dict[str, str],
    index: int,
    prefs,
) -> dict:
    """Create (or refresh) the Principled BSDF material for a candidate.

    Runs on Blender's main thread. ``files`` maps map keys to cached local PNGs.
    """
    job_id = str(job.get("id") or "")
    folder = str(candidate.get("folder") or f"candidate-{index}")
    prefix = f"LS_{_slug(job_id, 20)}_{_slug(folder, 18)}"
    name = material_name(job, candidate)

    mat = find_material(job_id, index)
    if mat is None:
        mat = bpy.data.materials.new(name=name)
    else:
        try:
            existing = bpy.data.materials.get(name)
            if existing is None or existing == mat:
                mat.name = name
        except Exception:
            pass
    try:
        mat.use_nodes = True
    except Exception:
        pass
    nt = mat.node_tree
    nt.nodes.clear()

    out = nt.nodes.new("ShaderNodeOutputMaterial")
    out.location = (680, 0)
    bsdf = nt.nodes.new("ShaderNodeBsdfPrincipled")
    bsdf.location = (340, 0)
    nt.links.new(bsdf.outputs["BSDF"], out.inputs["Surface"])

    files = {k: str(v) for k, v in (files or {}).items() if v}

    # Base color (sRGB) + optional AO multiply
    base_name = f"{prefix}_BaseColor"
    base_img = load_or_reuse_image(base_name, files["basecolor"], IMAGE_COLORSPACES["basecolor"])
    base_tex = _tex_node(nt.nodes, "Base Color", base_img, (-640, 320))
    base_socket = base_tex.outputs["Color"]

    ao_img = None
    ao_tex = None
    if bool(getattr(prefs, "ao_multiply", True)) and files.get("ao"):
        ao_img = load_or_reuse_image(f"{prefix}_AO", files["ao"], IMAGE_COLORSPACES["ao"])
        ao_tex = _tex_node(nt.nodes, "AO", ao_img, (-640, 40))
        mix_out = _mix_multiply_rgba(nt, base_socket, ao_tex.outputs["Color"], (-280, 240))
        nt.links.new(mix_out, bsdf.inputs["Base Color"])
    else:
        nt.links.new(base_socket, bsdf.inputs["Base Color"])

    # Roughness / metallic
    rough_img = load_or_reuse_image(f"{prefix}_Roughness", files["roughness"], "Non-Color")
    rough_tex = _tex_node(nt.nodes, "Roughness", rough_img, (-640, -240))
    nt.links.new(rough_tex.outputs["Color"], bsdf.inputs["Roughness"])
    metal_img = load_or_reuse_image(f"{prefix}_Metallic", files["metallic"], "Non-Color")
    metal_tex = _tex_node(nt.nodes, "Metallic", metal_img, (-640, -520))
    nt.links.new(metal_tex.outputs["Color"], bsdf.inputs["Metallic"])

    # Normal (OpenGL +Y is Blender's tangent-space convention)
    normal_img = load_or_reuse_image(
        f"{prefix}_Normal", files["normal_opengl"], IMAGE_COLORSPACES["normal"]
    )
    normal_tex = _tex_node(nt.nodes, "Normal (OpenGL)", normal_img, (-640, -800))
    normal_map = nt.nodes.new("ShaderNodeNormalMap")
    normal_map.name = "Normal Map"
    normal_map.location = (-240, -720)
    try:
        normal_map.space = "TANGENT"
    except Exception:
        pass
    try:
        normal_map.inputs["Strength"].default_value = float(getattr(prefs, "normal_strength", 1.0))
    except Exception:
        pass
    nt.links.new(normal_tex.outputs["Color"], normal_map.inputs["Color"])
    normal_out = normal_map.outputs["Normal"]

    # Height -> Bump or Displacement (or ignored)
    height_img = None
    height_tex = None
    height_mode = str(getattr(prefs, "height_mode", "BUMP") or "BUMP")
    if height_mode != "NONE" and files.get("height"):
        height_img = load_or_reuse_image(f"{prefix}_Height", files["height"], "Non-Color")
        height_tex = _tex_node(nt.nodes, "Height", height_img, (-640, -1080))
        if height_mode == "DISPLACEMENT":
            disp = nt.nodes.new("ShaderNodeDisplacement")
            disp.name = "Height Displacement"
            disp.location = (340, -460)
            try:
                disp.inputs["Midlevel"].default_value = 0.5
                disp.inputs["Scale"].default_value = float(getattr(prefs, "displacement_scale", 0.05))
            except Exception:
                pass
            nt.links.new(height_tex.outputs["Color"], disp.inputs["Height"])
            nt.links.new(disp.outputs["Displacement"], out.inputs["Displacement"])
            if hasattr(mat, "displacement_method"):
                try:
                    mat.displacement_method = "DISPLACEMENT"
                except Exception:
                    pass
        else:
            bump = nt.nodes.new("ShaderNodeBump")
            bump.name = "Height Bump"
            bump.location = (40, -260)
            try:
                bump.inputs["Strength"].default_value = float(getattr(prefs, "bump_strength", 1.0))
                bump.inputs["Distance"].default_value = float(getattr(prefs, "bump_distance", 0.02))
            except Exception:
                pass
            nt.links.new(normal_out, bump.inputs["Normal"])
            nt.links.new(height_tex.outputs["Color"], bump.inputs["Height"])
            normal_out = bump.outputs["Normal"]
    nt.links.new(normal_out, bsdf.inputs["Normal"])

    # Pack supporting maps when requested (Base Color stays external for live previews).
    if bool(getattr(prefs, "pack_support_maps", False)):
        for img in (normal_img, rough_img, metal_img, height_img, ao_img):
            if img is None:
                continue
            try:
                if img.packed_file is None:
                    img.pack()
            except Exception:
                pass

    # Custom properties for identification / refresh
    params = job.get("params") or {}
    try:
        mat["crummy_materials_job_id"] = job_id
        mat["crummy_materials_candidate"] = int(index)
        mat["crummy_materials_seed"] = int(candidate.get("seed") or 0)
        mat["crummy_materials_title"] = str(candidate.get("title") or "")
        mat["crummy_materials_prompt"] = str(params.get("prompt") or "")
        mat["crummy_materials_model"] = "StableMaterials"
    except Exception:
        pass
    update_palette_props(mat, candidate)

    # Optional Asset Browser marking
    try:
        if bool(getattr(prefs, "mark_asset", True)):
            if mat.asset_data is None:
                mat.asset_mark()
            description = str(params.get("prompt") or "").strip() or "CrummyMaterials PBR material"
            mat.asset_data.description = description[:256]
            existing_tags = {tag.name for tag in mat.asset_data.tags}
            for tag_name in ("CrummyMaterials", "PBR"):
                if tag_name not in existing_tags:
                    try:
                        mat.asset_data.tags.new(tag_name)
                    except Exception:
                        pass
            try:
                mat.asset_generate_preview()
            except Exception:
                pass
        elif mat.asset_data is not None:
            mat.asset_clear()
    except Exception:
        pass

    return {
        "material": mat,
        "basecolor_image_name": base_img.name,
        "basecolor_path": files["basecolor"],
        "images": {
            "basecolor": base_img.name,
            "ao": ao_img.name if ao_img else None,
            "normal": normal_img.name,
            "roughness": rough_img.name,
            "metallic": metal_img.name,
            "height": height_img.name if height_img else None,
        },
    }


def assign_to_active_object(mat: bpy.types.Material | None) -> bpy.types.Object | None:
    if mat is None:
        return None
    try:
        obj = bpy.context.object
    except Exception:
        obj = None
    if obj is None or getattr(obj, "data", None) is None:
        return None
    data = obj.data
    mats = getattr(data, "materials", None)
    if mats is None:
        return None
    try:
        if len(mats) == 0:
            mats.append(mat)
            try:
                obj.active_material_index = 0
            except Exception:
                pass
        else:
            idx = int(getattr(obj, "active_material_index", 0) or 0)
            idx = max(0, min(len(mats) - 1, idx))
            mats[idx] = mat
            try:
                obj.active_material_index = idx
            except Exception:
                pass
        return obj
    except Exception:
        return None


def build_cutout_plane(image_name: str, cutout_path: str, stem: str) -> dict:
    """Create (or refresh) an image plane showing a background-remover cutout."""
    img = load_or_reuse_image(image_name, cutout_path, "sRGB")
    try:
        width_px, height_px = int(img.size[0]), int(img.size[1])
    except Exception:
        width_px = height_px = 0
    aspect = (width_px / height_px) if width_px > 0 and height_px > 0 else 1.0

    existing = None
    for obj in bpy.data.objects:
        try:
            if obj.get("crummy_materials_bg_cutout") == image_name and obj.type == "MESH":
                existing = obj
                break
        except Exception:
            continue
    if existing is not None:
        mat = existing.active_material
        if mat is not None and mat.use_nodes and mat.node_tree is not None:
            for node in mat.node_tree.nodes:
                if node.bl_idname == "ShaderNodeTexImage":
                    node.image = img
            reload_image(img.name)
        try:
            for selected in list(bpy.context.selected_objects):
                selected.select_set(False)
            existing.select_set(True)
            bpy.context.view_layer.objects.active = existing
        except Exception:
            pass
        return {"object": existing, "material": mat, "image": img}

    # Materials are keyed by the cutout image (result id) so two cutouts with
    # the same source filename never share or overwrite each other's texture.
    mat = None
    for candidate_mat in bpy.data.materials:
        try:
            if candidate_mat.get("crummy_materials_bg_cutout") == image_name:
                mat = candidate_mat
                break
        except Exception:
            continue
    if mat is None:
        mat = bpy.data.materials.new(f"LS Cutout {stem}")
    try:
        mat.use_nodes = True
    except Exception:
        pass
    nt = mat.node_tree
    nt.nodes.clear()
    out = nt.nodes.new("ShaderNodeOutputMaterial")
    out.location = (420, 0)
    bsdf = nt.nodes.new("ShaderNodeBsdfPrincipled")
    bsdf.location = (100, 0)
    nt.links.new(bsdf.outputs["BSDF"], out.inputs["Surface"])
    tex = nt.nodes.new("ShaderNodeTexImage")
    tex.name = "Cutout"
    tex.label = "Cutout"
    tex.image = img
    tex.extension = "CLIP"
    tex.location = (-280, 40)
    nt.links.new(tex.outputs["Color"], bsdf.inputs["Base Color"])
    nt.links.new(tex.outputs["Alpha"], bsdf.inputs["Alpha"])
    try:
        mat.surface_render_method = "BLENDED"
    except Exception:
        try:
            mat.blend_method = "BLEND"
        except Exception:
            pass
    try:
        mat.use_backface_culling = False
        mat.show_transparent_back = True
    except Exception:
        pass
    try:
        mat["crummy_materials_bg_cutout"] = image_name
    except Exception:
        pass

    if aspect >= 1.0:
        width, height = 1.0, 1.0 / aspect
    else:
        width, height = aspect, 1.0
    verts = [
        (-width / 2.0, 0.0, -height / 2.0),
        (width / 2.0, 0.0, -height / 2.0),
        (width / 2.0, 0.0, height / 2.0),
        (-width / 2.0, 0.0, height / 2.0),
    ]
    mesh = bpy.data.meshes.new(f"LS Cutout {stem}")
    mesh.from_pydata(verts, [], [(0, 1, 2, 3)])
    mesh.update()
    try:
        uv_layer = mesh.uv_layers.new(name="UVMap")
        for loop_index, coords in enumerate(((0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0))):
            try:
                uv_layer.data[loop_index].uv = coords
            except Exception:
                pass
    except Exception:
        pass
    try:
        mesh.materials.append(mat)
    except Exception:
        pass

    obj = bpy.data.objects.new(f"LS Cutout {stem}", mesh)
    scene = bpy.context.scene
    try:
        collection = bpy.context.collection
        if collection is None:
            collection = scene.collection
        collection.objects.link(obj)
    except Exception:
        scene.collection.objects.link(obj)
    try:
        obj.location = scene.cursor.location.copy()
    except Exception:
        pass
    try:
        obj["crummy_materials_bg_cutout"] = image_name
    except Exception:
        pass
    try:
        for selected in list(bpy.context.selected_objects):
            selected.select_set(False)
        obj.select_set(True)
        bpy.context.view_layer.objects.active = obj
    except Exception:
        pass
    return {"object": obj, "material": mat, "image": img}
