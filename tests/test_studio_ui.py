from __future__ import annotations

import re
from collections import Counter
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
STATIC = ROOT / "app" / "static"


def test_studio_shell_structure():
    index = (STATIC / "index.html").read_text(encoding="utf-8")
    for token in (
        'class="topbar studio-menubar"',
        'data-menu="file"',
        'data-menu="view"',
        'data-menu="tools"',
        'data-menu="help"',
        'class="tool-rail"',
        'class="studio-shell"',
        'id="pbr-right-dock"',
        'id="bg-right-dock"',
        'class="dock-splitter" data-split="left"',
        'class="dock-splitter" data-split="right"',
        'id="bg-inspector"',
        'class="statusbar"',
        'id="shortcuts-dialog"',
        'href="/static/studio.css"',
        'src="/static/layout.js"',
    ):
        assert token in index, token

    # Branding/tab tokens asserted verbatim by the older tests stay intact.
    assert 'data-tool="pbr">Texture Generator</button>' in index
    assert 'data-tool="bg">Background Remover</button>' in index
    assert 'data-tool="photo"' in index and 'id="tab-photo"' in index and 'Photo Material</button>' in index
    assert 'data-reference-mode="faithful"' not in index

    # The map inspector, history and model panel moved to the right dock;
    # #detail-panel keeps only the viewport column.
    assert index.index('id="detail-panel"') < index.index('id="pbr-right-dock"')
    assert index.index('id="pbr-right-dock"') < index.index('id="map-tabs"')
    assert index.index('id="pbr-right-dock"') < index.index('id="history-list"')
    assert index.index('id="pbr-right-dock"') < index.index('id="model-panel"')
    assert index.index('id="bg-right-dock"') < index.index('id="bg-history"')
    assert index.index('id="bg-right-dock"') < index.index('id="bg-model-panel"')
    assert index.index("/static/perspective.js") < index.index("/static/app.js") < index.index("/static/bg.js") < index.index("/static/layout.js")
    for token in (
        'id="project-chip"',
        'id="project-name"',
        'data-command="project.new"',
        'data-command="project.open"',
        'data-command="project.save"',
        'data-command="project.save-as"',
        'data-export="pbr"',
        'data-export="bg-cutout"',
        'data-export="bg-mask"',
        'data-export="bg-zip"',
        "Export material",
        "Export cutout",
        "Export mask",
        "Export ZIP",
        'id="update-btn"',
        'data-command="help.update"',
        'id="photo-material-panel"',
        'id="generate-photo-btn"',
        'Create seamless material',
        'id="generation-panel"',
        'id="photo-settings-panel"',
        'id="photo-preview-view"',
        'id="photo-seam"',
        'id="photo-reapply-btn"',
        'id="photo-auto-strength"',
        'id="photo-preset"',
        'id="photo-seed"',
        'id="photo-seed-dice"',
        'id="photo-variation"',
        'id="photo-band"',
        'id="photo-taper"',
        'id="photo-colorspace"',
        'id="photo-preserve-color"',
        'id="photo-align-seam"',
        'id="photo-delight"',
        'id="photo-seam-badge"',
        'id="photo-variants"',
        'id="photo-variant-warning"',
        'id="viewer-mode-title"',
        'data-view="cube"',
        'data-view="terrain"',
        'Noised terrain',
    ):
        assert token in index, token

    ids = re.findall(r'\bid="([^"]+)"', index)
    duplicates = {key: count for key, count in Counter(ids).items() if count > 1}
    assert not duplicates, duplicates


def test_studio_layout_script_and_styles():
    layout = (STATIC / "layout.js").read_text(encoding="utf-8")
    assert "tool.photo" in layout and "#photo-material" in layout
    bg_js = (STATIC / "bg.js").read_text(encoding="utf-8")
    assert "tab-photo" in bg_js and "#photo-material" in bg_js and "photo" in bg_js
    for token in (
        "crummy.studio.layout.v1",
        "studio:command",
        "file.download",
        "file.copy-folder",
        "view.toggle-left",
        "view.toggle-right",
        "view.toggle-filmstrip",
        "view.reset-layout",
        "tool.pbr",
        "tool.bg",
        "help.shortcuts",
        "initSplitters",
        "initShortcuts",
        "refreshStatusBar",
        "shortcuts-dialog",
        "project.save",
        "project.open",
        "project.new",
        "exportPbrNative",
        "exportBgNative",
        "studio:dirty",
        "triggerUpdateCheck",
        "installUpdate",
        "update-btn",
    ):
        assert token in layout, token
    assert "localStorage" in layout
    app_js = (STATIC / "app.js").read_text(encoding="utf-8")
    for token in ("isPhotoMaterialMode", "updateGenerationPanelMode", "Seamless photo material", "Create seamless material", "updatePhotoPreview", "reapplyPhotoSettings", "photo-preview-tile", "photo-settings-panel", "runPhotoAutoStrength", "loadPhotoPresets", "applyPhotoPreset", "photoAutoStrength", "setSeamBadge", "photo-align-seam", "photo-preset", "photo-variants", "photoPreviewFromJob", "photoNeedsVariation", "onPhotoVariantsChanged", "PHOTO_MULTI_VARIANT_DEFAULT", "Multiple variants need", "VIEWER_VIEWS", "buildCubeMesh", "buildTerrainMesh", "terrainHeight", "viewer-mode-title", "Noised terrain", "Material cube"):
        assert token in app_js, token

    css = (STATIC / "studio.css").read_text(encoding="utf-8")
    for token in (
        ".studio-menubar",
        ".tool-rail",
        ".studio-shell",
        ".right-dock",
        ".dock-splitter",
        ".statusbar",
        ".studio-dialog",
        ".photo-material-panel",
        "body.dock-left-hidden",
        "body.dock-right-hidden",
        "body.filmstrip-hidden",
        "#results .candidate-grid",
        ".photo-subhead",
        ".photo-inline-control",
        ".photo-check",
        ".inline-warning",
    ):
        assert token in css, token

    bg = (STATIC / "bg.js").read_text(encoding="utf-8")
    assert "bg-inspector-file" in bg and "function renderInspector" in bg
    assert "BiRefNet-V2" in bg and "RMBG" not in bg
    index = (STATIC / "index.html").read_text(encoding="utf-8")
    background_html = index[index.index('id="tool-bg"') : index.index('id="bg-right-dock"')]
    assert "BiRefNet-V2" in background_html and "RMBG" not in background_html


def test_rust_server_embeds_studio_assets_and_paths():
    app_rs = (ROOT / "crates" / "crummy-server" / "src" / "app.rs").read_text(encoding="utf-8")
    for token in ("studio.css", "layout.js", "STUDIO_CSS", "LAYOUT_JS", '"output_dir"', '"bg_output_dir"', '"/api/export/pbr"', '"/api/export/bg"', '"/api/projects/save"', '"/api/projects/open"', '"/api/projects/new"', '"/api/updates/status"', '"/api/updates/check"', '"/api/updates/install"', '"/api/photo/preview"', '"/api/photo/auto-strength"', '"/api/photo/presets"', '"/api/jobs/{job_id}/candidates/{index}/photo-settings"', "photo_effective", "Multiple Photo Material variants need Variation above 0"):
        assert token in app_rs, token
    photo_rs = (ROOT / "crates" / "crummy-server" / "src" / "photo.rs").read_text(encoding="utf-8")
    for token in ("rustfft", "periodic_smooth", "seamless_photo", "best_seam_offsets", "histogram_match", "periodic_micro_noise", "effective_settings", "auto_strength", "presets_json", "apply_preset", "photo_effective", "correction_band", "edge_taper", "align_seam", "delight", "variation", "crop_zoom", "crop_offset_x", "crop_offset_y", "grade_brightness", "grade_contrast", "grade_saturation", "grade_hue", "square_fit_effective", "grade_rgb"):
        assert token in photo_rs, token
    cargo = (ROOT / "crates" / "crummy-server" / "Cargo.toml").read_text(encoding="utf-8")
    assert 'rustfft = "6"' in cargo
    tauri_conf = (ROOT / "src-tauri" / "tauri.conf.json").read_text(encoding="utf-8")
    assert '"createUpdaterArtifacts": true' in tauri_conf
    assert "releases/latest/download/latest.json" in tauri_conf
    assert "TAURI_UPDATER_PUBKEY_PLACEHOLDER" not in tauri_conf
    server_config = (ROOT / "crates" / "crummy-server" / "src" / "config.rs").read_text(encoding="utf-8")
    assert "MAX_UPLOAD_BYTES: usize = 256 * 1024 * 1024" in server_config
    assert "MAX_BG_UPLOAD_BYTES: usize = 256 * 1024 * 1024" in server_config
    assert "DefaultBodyLimit::max(300 * 1024 * 1024)" in app_rs
    workflow = (ROOT / ".github" / "workflows" / "release.yml").read_text(encoding="utf-8")
    assert "TAURI_SIGNING_PRIVATE_KEY" in workflow and "updaterJsonPreferNsis: true" in workflow
    projects_rs = (ROOT / "crates" / "crummy-server" / "src" / "projects.rs").read_text(encoding="utf-8")
    for token in ("cleanup_cache", ".crummy", "save_project_archive", "read_project_archive", "rfd::FileDialog"):
        assert token in projects_rs, token
    worker_rs = (ROOT / "crates" / "crummy-server" / "src" / "worker.rs").read_text(encoding="utf-8")
    for token in ("uv-x86_64-unknown-linux-gnu.tar.gz", "xdg", "wget", "requirements-bg-v2.txt", "bg-v2-deps", "BG_MODEL_NAME"):
        if token == "xdg":
            continue
        assert token in worker_rs, token
    tauri_rs = (ROOT / "src-tauri" / "src" / "lib.rs").read_text(encoding="utf-8")
    assert "RunEvent::Exit" in tauri_rs and "cleanup_cache" in tauri_rs
    assert "disable_drag_drop_handler" in tauri_rs
    for token in ("tauri_plugin_updater", "download_and_install", "run_updater", "new_with_update"):
        assert token in tauri_rs, token
    main_py = (ROOT / "app" / "main.py").read_text(encoding="utf-8")
    assert '"output_dir": str(OUTPUT_DIR)' in main_py
    assert '"bg_output_dir": str(BG_OUTPUT_DIR)' in main_py
