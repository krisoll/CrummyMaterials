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

    # The map inspector, history and model panel moved to the right dock;
    # #detail-panel keeps only the viewport column.
    assert index.index('id="detail-panel"') < index.index('id="pbr-right-dock"')
    assert index.index('id="pbr-right-dock"') < index.index('id="map-tabs"')
    assert index.index('id="pbr-right-dock"') < index.index('id="history-list"')
    assert index.index('id="pbr-right-dock"') < index.index('id="model-panel"')
    assert index.index('id="bg-right-dock"') < index.index('id="bg-history"')
    assert index.index('id="bg-right-dock"') < index.index('id="bg-model-panel"')
    assert index.index("/static/perspective.js") < index.index("/static/app.js") < index.index("/static/bg.js") < index.index("/static/layout.js")

    ids = re.findall(r'\bid="([^"]+)"', index)
    duplicates = {key: count for key, count in Counter(ids).items() if count > 1}
    assert not duplicates, duplicates


def test_studio_layout_script_and_styles():
    layout = (STATIC / "layout.js").read_text(encoding="utf-8")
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
    ):
        assert token in layout, token
    assert "localStorage" in layout

    css = (STATIC / "studio.css").read_text(encoding="utf-8")
    for token in (
        ".studio-menubar",
        ".tool-rail",
        ".studio-shell",
        ".right-dock",
        ".dock-splitter",
        ".statusbar",
        ".studio-dialog",
        "body.dock-left-hidden",
        "body.dock-right-hidden",
        "body.filmstrip-hidden",
        "#results .candidate-grid",
    ):
        assert token in css, token

    bg = (STATIC / "bg.js").read_text(encoding="utf-8")
    assert "bg-inspector-file" in bg and "function renderInspector" in bg


def test_rust_server_embeds_studio_assets_and_paths():
    app_rs = (ROOT / "crates" / "crummy-server" / "src" / "app.rs").read_text(encoding="utf-8")
    for token in ('"studio.css"', '"layout.js"', "STUDIO_CSS", "LAYOUT_JS", '"output_dir"', '"bg_output_dir"'):
        assert token in app_rs, token
    main_py = (ROOT / "app" / "main.py").read_text(encoding="utf-8")
    assert '"output_dir": str(OUTPUT_DIR)' in main_py
    assert '"bg_output_dir": str(BG_OUTPUT_DIR)' in main_py
