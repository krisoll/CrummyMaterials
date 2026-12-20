from __future__ import annotations

import importlib.util
import io
import json
import threading
import zipfile
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

import pytest
from PIL import Image

from app import __version__
from app.addon_package import (
    ADDON_DIR,
    addon_filename,
    addon_files,
    addon_zip_bytes,
    manifest_version,
)
from app.jobs import _flatten_reference_rgb

ROOT = Path(__file__).resolve().parent.parent
CLIENT_PATH = ROOT / "blender_addon" / "client.py"

_spec = importlib.util.spec_from_file_location("ls_blender_client", CLIENT_PATH)
ls_client = importlib.util.module_from_spec(_spec)
assert _spec.loader is not None
_spec.loader.exec_module(ls_client)


def test_addon_package_manifest_and_zip():
    assert manifest_version(ADDON_DIR) == __version__ == "0.15.0"
    manifest_text = (ADDON_DIR / "blender_manifest.toml").read_text(encoding="utf-8")
    assert 'id = "crummy_materials_blender"' in manifest_text
    assert 'blender_version_min = "5.2.0"' in manifest_text
    assert "SPDX:GPL-3.0-or-later" in manifest_text
    assert "network" in manifest_text

    files = addon_files(ADDON_DIR)
    rels = {p.relative_to(ADDON_DIR).as_posix() for p in files}
    for expected in (
        "__init__.py",
        "blender_manifest.toml",
        "client.py",
        "materials.py",
        "operators.py",
        "properties.py",
        "state.py",
        "ui.py",
        "worker.py",
    ):
        assert expected in rels
    assert not any("__pycache__" in rel or rel.endswith(".pyc") for rel in rels)

    # Static syntax check of every module (bpy is only available inside Blender).
    for path in files:
        if path.suffix == ".py":
            compile(path.read_text(encoding="utf-8"), str(path), "exec")

    # The streamlined loader should not keep generation / palette editing UI.
    ui_text = (ADDON_DIR / "ui.py").read_text(encoding="utf-8")
    ops_text = (ADDON_DIR / "operators.py").read_text(encoding="utf-8")
    for retired in ("crummy.generate", "crummy.palette_apply", "crummy.bg_remove", "choose_palette"):
        assert retired not in ui_text + ops_text
    for kept in ("crummy.refresh", "crummy.load_candidate", "crummy.load_bg_result"):
        assert kept in ops_text

    data = addon_zip_bytes(ADDON_DIR)
    with zipfile.ZipFile(io.BytesIO(data)) as zf:
        assert sorted(zf.namelist()) == sorted(rels)
        assert "blender_manifest.toml" in zf.namelist()
        assert "__init__.py" in zf.namelist()
        assert zf.read("blender_manifest.toml").decode("utf-8") == manifest_text
        assert zf.testzip() is None
    assert addon_filename("0.15.0") == "crummy_materials_blender-0.15.0.zip"


def test_client_helpers_paths():
    cl = ls_client.CrummyMaterialsClient("127.0.0.1:8765/", timeout=5, long_timeout=60)
    assert cl.base_url == "http://127.0.0.1:8765"
    assert cl.absolute_url("/api/health") == "http://127.0.0.1:8765/api/health"
    assert cl.absolute_url("outputs/x.png") == "http://127.0.0.1:8765/outputs/x.png"
    assert cl.absolute_url("http://example.test/y") == "http://example.test/y"
    # The loader client is read-only: no multipart/POST helpers remain.
    assert not hasattr(cl, "create_job")
    assert not hasattr(cl, "palette_apply")
    assert not hasattr(cl, "bg_remove")


@pytest.fixture()
def stub_server():
    state = {"requests": []}

    class Handler(BaseHTTPRequestHandler):
        def log_message(self, *_args):
            return

        def do_GET(self):
            state["requests"].append({"method": "GET", "path": self.path})
            if self.path == "/api/fail":
                payload = json.dumps({"detail": "Result not found."}).encode()
                self.send_response(404)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(payload)))
                self.end_headers()
                self.wfile.write(payload)
                return
            if self.path == "/api/png":
                payload = b"\x89PNG\r\n\x1a\nstub"
                self.send_response(200)
                self.send_header("Content-Type", "image/png")
                self.send_header("Content-Length", str(len(payload)))
                self.end_headers()
                self.wfile.write(payload)
                return
            if self.path == "/api/break":
                payload = b"this is not json"
                self.send_response(200)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(payload)))
                self.end_headers()
                self.wfile.write(payload)
                return
            payload = json.dumps({"ok": True, "method": "GET", "path": self.path}).encode()
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(payload)))
            self.end_headers()
            self.wfile.write(payload)

    server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    try:
        yield f"http://127.0.0.1:{server.server_address[1]}", state
    finally:
        server.shutdown()
        server.server_close()
        thread.join(timeout=5)


def test_client_requests_against_http_stub(stub_server, tmp_path: Path):
    base_url, state = stub_server
    cl = ls_client.CrummyMaterialsClient(base_url, timeout=5, long_timeout=30)

    health = cl.health()
    assert health["ok"] is True and state["requests"][-1]["path"] == "/api/health"

    jobs = cl.list_jobs()
    assert jobs["ok"] is True and state["requests"][-1]["path"] == "/api/jobs"

    cl.get_job("20261216-123456-abc")
    assert state["requests"][-1]["path"] == "/api/jobs/20261216-123456-abc"

    results = cl.bg_list_results()
    assert results["ok"] is True and state["requests"][-1]["path"] == "/api/bg/results"

    meta = cl.bg_get_result("20261216-123456-dead")
    assert meta["ok"] is True
    assert state["requests"][-1]["path"] == "/api/bg/results/20261216-123456-dead"

    with pytest.raises(ls_client.CrummyMaterialsError) as exc:
        cl._json("/api/fail")
    assert exc.value.status == 404 and "Result not found." in str(exc.value)

    with pytest.raises(ls_client.CrummyMaterialsError) as exc:
        cl._json("/api/break")
    assert "invalid JSON" in str(exc.value)

    assert cl.fetch_bytes("/api/png") == b"\x89PNG\r\n\x1a\nstub"
    out = tmp_path / "nested" / "image.png"
    cl.download_to("/api/png", out)
    assert out.is_file() and out.read_bytes() == b"\x89PNG\r\n\x1a\nstub"
    assert not out.with_name(out.name + ".part").exists()
    assert state["requests"][-1]["path"] == "/api/png"

    cl.bg_cutout("res-1", erode=2, feather=1.5)
    assert state["requests"][-1]["path"] == "/api/bg/results/res-1/cutout?erode=2&feather=1.5"
    cl.bg_cutout("res-1")
    assert state["requests"][-1]["path"] == "/api/bg/results/res-1/cutout"
    cl.bg_cutout("res-1", dl=True)
    assert state["requests"][-1]["path"] == "/api/bg/results/res-1/cutout?dl=1"


def test_client_unreachable_server_raises_clean_error():
    cl = ls_client.CrummyMaterialsClient("http://127.0.0.1:1", timeout=2, long_timeout=2)
    with pytest.raises(ls_client.CrummyMaterialsError) as exc:
        cl.health()
    assert "Cannot reach CrummyMaterials" in str(exc.value) or "request failed" in str(exc.value).lower()


def test_flatten_reference_composites_transparency_on_white():
    rgba = Image.new("RGBA", (2, 2), (255, 0, 0, 0))
    rgba.putpixel((0, 0), (0, 255, 0, 255))
    rgb = _flatten_reference_rgb(rgba)
    assert rgb.mode == "RGB"
    assert rgb.getpixel((0, 0)) == (0, 255, 0)
    assert rgb.getpixel((1, 1)) == (255, 255, 255)

    opaque = Image.new("RGB", (2, 2), (10, 20, 30))
    assert _flatten_reference_rgb(opaque).getpixel((0, 0)) == (10, 20, 30)

    # A flattened background-remover cutout keeps the subject and whitens transparent pixels.
    cutout = Image.new("RGBA", (3, 1), (0, 0, 0, 0))
    cutout.putpixel((1, 0), (200, 100, 50, 255))
    cutout.putpixel((2, 0), (40, 80, 120, 128))
    flat = _flatten_reference_rgb(cutout)
    assert flat.getpixel((0, 0)) == (255, 255, 255)
    assert flat.getpixel((1, 0)) == (200, 100, 50)
    r, g, b = flat.getpixel((2, 0))
    assert 145 <= r <= 152 and 165 <= g <= 172 and 185 <= b <= 192
