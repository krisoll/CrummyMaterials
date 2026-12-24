from __future__ import annotations

from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent


def _text_files():
    for sub in ("app", "blender_addon", "scripts"):
        for path in (ROOT / sub).rglob("*"):
            if path.is_file() and path.suffix.lower() in {".py", ".js", ".css", ".html", ".toml", ".md", ".txt"}:
                if "__pycache__" not in path.parts:
                    yield path
    for name in (
        "README.md",
        "THIRD_PARTY_NOTICES.md",
        "install.ps1",
        "install.cmd",
        "run.ps1",
        "run.cmd",
        "requirements.txt",
        "requirements-bg-v2.txt",
    ):
        path = ROOT / name
        if path.is_file():
            yield path


def test_brand_is_crummy_materials_everywhere():
    # Build the retired names from fragments so this test file does not match itself.
    retired = [
        "Local" + " Studio",
        "PBR" + " Studio",
        "local" + "_studio",
        "Local" + "Studio",
        "local" + "studio",
        "pbr" + "-studio",
        "PBR" + "_MODEL_DIR",
        "PBR" + "_OUTPUT_DIR",
    ]
    for path in _text_files():
        text = path.read_text(encoding="utf-8", errors="ignore")
        for token in retired:
            assert token not in text, f"retired name {token!r} still in {path.relative_to(ROOT)}"

    index = (ROOT / "app" / "static" / "index.html").read_text(encoding="utf-8")
    assert "<title>CrummyMaterials — Texture Generator &amp; Background Remover</title>" in index
    assert '<div class="brand-name">CrummyMaterials</div>' in index
    assert 'data-tool="pbr">Texture Generator</button>' in index
    assert 'data-tool="bg">Background Remover</button>' in index

    perspective = (ROOT / "app" / "static" / "perspective.js").read_text(encoding="utf-8")
    assert "window.CrummyMaterialsPerspective" in perspective
    app_js = (ROOT / "app" / "static" / "app.js").read_text(encoding="utf-8")
    assert "CrummyMaterialsPerspective" in app_js

    manifest = (ROOT / "blender_addon" / "blender_manifest.toml").read_text(encoding="utf-8")
    assert 'id = "crummy_materials_blender"' in manifest
    assert 'name = "CrummyMaterials"' in manifest
    assert 'maintainer = "CrummyMaterials"' in manifest

    main_py = (ROOT / "app" / "main.py").read_text(encoding="utf-8")
    assert 'FastAPI(title="CrummyMaterials"' in main_py
    assert '"app": "CrummyMaterials"' in main_py
    pack = (ROOT / "app" / "addon_package.py").read_text(encoding="utf-8")
    assert 'ADDON_ID = "crummy_materials_blender"' in pack
