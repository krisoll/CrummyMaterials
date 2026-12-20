"""Read-only HTTP client for the CrummyMaterials Blender loader add-on.

The add-on only lists and loads results that were generated and palette-edited
in the CrummyMaterials web UI. This module has no bpy dependency so it can be
unit-tested with plain Python.
"""

from __future__ import annotations

import json
import os
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path

DEFAULT_SERVER_URL = "http://127.0.0.1:8765"
USER_AGENT = "CrummyMaterials-Blender-Loader"


class CrummyMaterialsError(RuntimeError):
    """User-facing error from a CrummyMaterials request."""

    def __init__(self, message: str, status: int | None = None, detail: str | None = None) -> None:
        super().__init__(message)
        self.status = status
        self.detail = detail


def _extract_error_detail(raw: bytes) -> str:
    try:
        data = json.loads(raw.decode("utf-8", "replace"))
    except Exception:
        return ""
    if isinstance(data, dict):
        detail = data.get("detail")
        if isinstance(detail, str):
            return detail
        if isinstance(detail, list):
            parts = []
            for item in detail:
                if isinstance(item, dict):
                    parts.append(str(item.get("msg") or item))
                else:
                    parts.append(str(item))
            return "; ".join(parts)
    return ""


class CrummyMaterialsClient:
    """Synchronous read-only client for the CrummyMaterials FastAPI server."""

    def __init__(
        self,
        base_url: str = DEFAULT_SERVER_URL,
        timeout: float = 30.0,
        long_timeout: float = 900.0,
    ) -> None:
        base = (base_url or DEFAULT_SERVER_URL).strip().rstrip("/")
        if not base:
            base = DEFAULT_SERVER_URL
        if not base.startswith(("http://", "https://")):
            base = "http://" + base
        self.base_url = base
        self.timeout = max(1.0, float(timeout))
        self.long_timeout = max(self.timeout, float(long_timeout))

    def absolute_url(self, path: str) -> str:
        if not path:
            return self.base_url
        if path.startswith(("http://", "https://")):
            return path
        if not path.startswith("/"):
            path = "/" + path
        return self.base_url + path

    def _get(self, path: str, timeout: float | None = None) -> bytes:
        request = urllib.request.Request(
            self.absolute_url(path),
            headers={"Accept": "application/json, image/png, */*", "User-Agent": USER_AGENT},
            method="GET",
        )
        try:
            with urllib.request.urlopen(request, timeout=timeout or self.timeout) as response:
                return response.read()
        except urllib.error.HTTPError as exc:
            raw = exc.read()
            detail = _extract_error_detail(raw)
            message = detail or f"Server returned HTTP {exc.code}."
            raise CrummyMaterialsError(
                message,
                status=exc.code,
                detail=detail or raw.decode("utf-8", "replace")[:500],
            ) from exc
        except urllib.error.URLError as exc:
            reason = getattr(exc, "reason", exc)
            raise CrummyMaterialsError(
                f"Cannot reach CrummyMaterials at {self.base_url}: {reason}"
            ) from exc
        except TimeoutError as exc:
            raise CrummyMaterialsError(f"CrummyMaterials request timed out ({self.base_url}).") from exc
        except OSError as exc:
            raise CrummyMaterialsError(f"CrummyMaterials request failed: {exc}") from exc

    def _json(self, path: str, timeout: float | None = None):
        data = self._get(path, timeout=timeout)
        try:
            return json.loads(data.decode("utf-8"))
        except Exception as exc:  # noqa: BLE001
            raise CrummyMaterialsError("CrummyMaterials returned an invalid JSON response.") from exc

    # ------------------------------------------------------------- endpoints

    def health(self) -> dict:
        return self._json("/api/health", timeout=min(self.timeout, 10.0))

    def list_jobs(self) -> list:
        return self._json("/api/jobs", timeout=min(self.timeout, 15.0))

    def get_job(self, job_id: str) -> dict:
        return self._json(
            f"/api/jobs/{urllib.parse.quote(job_id, safe='')}",
            timeout=min(self.timeout, 20.0),
        )

    def bg_list_results(self) -> list:
        return self._json("/api/bg/results", timeout=min(self.timeout, 15.0))

    def bg_get_result(self, result_id: str) -> dict:
        return self._json(
            f"/api/bg/results/{urllib.parse.quote(result_id, safe='')}",
            timeout=min(self.timeout, 15.0),
        )

    # --------------------------------------------------------------- payloads

    def fetch_bytes(self, path_or_url: str, timeout: float | None = None) -> bytes:
        return self._get(path_or_url, timeout=timeout or min(self.long_timeout, 240.0))

    def download_to(self, path_or_url: str, dest: Path | str, timeout: float | None = None) -> Path:
        dest_path = Path(dest)
        dest_path.parent.mkdir(parents=True, exist_ok=True)
        data = self._get(path_or_url, timeout=timeout or min(self.long_timeout, 240.0))
        tmp = dest_path.with_name(dest_path.name + ".part")
        tmp.write_bytes(data)
        os.replace(tmp, dest_path)
        return dest_path

    def bg_cutout(self, result_id: str, erode: int = 0, feather: float = 0.0, dl: bool = False) -> bytes:
        params: dict[str, str] = {}
        if int(erode):
            params["erode"] = str(int(erode))
        if float(feather) > 0:
            params["feather"] = f"{float(feather):g}"
        if dl:
            params["dl"] = "1"
        query = urllib.parse.urlencode(params)
        path = f"/api/bg/results/{urllib.parse.quote(result_id, safe='')}/cutout"
        if query:
            path += "?" + query
        return self.fetch_bytes(path)
