from __future__ import annotations

import json
import shutil
import subprocess
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parent.parent
STATIC = ROOT / "app" / "static"


def test_crop_editor_assets_and_wiring():
    index = (STATIC / "index.html").read_text(encoding="utf-8")
    app = (STATIC / "app.js").read_text(encoding="utf-8")
    perspective = (STATIC / "perspective.js").read_text(encoding="utf-8")
    css = (STATIC / "styles.css").read_text(encoding="utf-8")

    for token in (
        'id="crop-mode-tabs"',
        'data-crop-mode="free"',
        'data-crop-mode="square"',
        'id="crop-preview-canvas"',
        'id="crop-tile-toggle"',
        'id="crop-output-tabs"',
        'data-crop-output="256"',
        'data-crop-output="512"',
        'data-crop-output="1024"',
        'id="crop-square-size-field"',
        'id="crop-quick-square"',
        'id="crop-quick-free"',
        'id="crop-free-center"',
        'id="crop-free-full"',
        'id="crop-free-reset"',
    ):
        assert token in index, token
    assert index.index("/static/perspective.js") < index.index("/static/app.js")

    for token in (
        "homographyFromUnitSquare",
        "renderWarp",
        "isConvexQuad",
        "quadArea",
        "CrummyMaterialsPerspective",
    ):
        assert token in perspective, token

    for token in (
        "function setCropMode",
        "function setCropOutputSize",
        "function toggleCropTilePreview",
        "function renderCropPreview",
        "function scaleFreeQuad",
        "function cropToPngFile",
        "function onCropWheel",
    ):
        assert token in app, token
    assert "cropToSquareFile" not in app
    for token in ("crop-output-tabs", "crop-tile-toggle", "crop-free-full", "onCropWheel"):
        assert token in app, token

    for token in (
        ".crop-preview-card",
        ".crop-preview-stage",
        ".crop-mode-tabs",
        "#crop-preview-canvas",
        ".crop-output-tabs",
    ):
        assert token in css, token


def test_perspective_math_and_warp_with_node(tmp_path: Path):
    node = shutil.which("node")
    if not node:
        pytest.skip("node is not available")
    copied = tmp_path / "perspective.js"
    shutil.copyfile(STATIC / "perspective.js", copied)
    script = r"""
global.window = {};
require('./' + process.argv[1]);
const P = window.CrummyMaterialsPerspective;
function near(a, b, eps = 1e-6) { return Math.abs(a - b) <= eps; }
function fail(msg) { throw new Error(msg); }
const quad = [[100, 80], [700, 60], [620, 480], [80, 540]];
const H = P.homographyFromUnitSquare(quad);
if (!H) fail('homography failed');
const unit = [[0, 0], [1, 0], [1, 1], [0, 1]];
for (let i = 0; i < 4; i++) {
  const p = P.project(H, unit[i][0], unit[i][1]);
  if (!p || !near(p[0], quad[i][0], 1e-4) || !near(p[1], quad[i][1], 1e-4)) fail('corner ' + i);
}
if (!P.isConvexQuad(quad)) fail('quad should be convex');
if (P.isConvexQuad([[0, 0], [10, 10], [10, 0], [0, 10]])) fail('bowtie should not be convex');
if (P.quadArea([[0, 0], [4, 0], [4, 3], [0, 3]]) !== 12) fail('area');
// Identity warp through a 4x4 texture should reproduce every pixel exactly.
const sw = 4, sh = 4;
const data = new Uint8ClampedArray(sw * sh * 4);
for (let y = 0; y < sh; y++) {
  for (let x = 0; x < sw; x++) {
    const i = (y * sw + x) * 4;
    data[i] = x * 60 + 10;
    data[i + 1] = y * 60 + 10;
    data[i + 2] = 50;
    data[i + 3] = 255;
  }
}
let out = null;
const ctx = {
  createImageData: (w, h) => ({ width: w, height: h, data: new Uint8ClampedArray(w * h * 4) }),
  putImageData: (img) => { out = img; },
};
const ok = P.renderWarp(ctx, { data, sw, sh, scaleX: 1, scaleY: 1 }, [[0, 0], [4, 0], [4, 4], [0, 4]], 4, 4, 1);
if (!ok || !out || out.width !== 4 || out.height !== 4) fail('warp failed');
for (let y = 0; y < 4; y++) {
  for (let x = 0; x < 4; x++) {
    const i = (y * 4 + x) * 4;
    if (!near(out.data[i], x * 60 + 10, 2) || !near(out.data[i + 1], y * 60 + 10, 2) || out.data[i + 2] !== 50 || out.data[i + 3] !== 255) {
      fail('warp pixel ' + x + ',' + y);
    }
  }
}
// Degenerate quads cannot produce a homography.
if (P.homographyFromUnitSquare([[0, 0], [0, 0], [1, 1], [0, 1]]) !== null) fail('degenerate quad should fail');
console.log(JSON.stringify({ ok: true }));
"""
    proc = subprocess.run(
        [node, "-e", script, copied.name],
        capture_output=True,
        text=True,
        timeout=30,
        cwd=str(tmp_path),
    )
    assert proc.returncode == 0, proc.stderr or proc.stdout
    assert json.loads(proc.stdout.strip().splitlines()[-1])["ok"] is True
