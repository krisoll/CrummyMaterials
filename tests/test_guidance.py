from __future__ import annotations

from pathlib import Path

import pytest
import torch
from pydantic import ValidationError

import app.jobs as jobs_module
from app.config import DEFAULT_GUIDE_STRENGTH
from app.engine import ModelEngine
from app.schemas import JobParams


def test_job_params_text_guidance_defaults_and_validation():
    params = JobParams()
    assert params.guide_prompt == ""
    assert params.guide_strength == DEFAULT_GUIDE_STRENGTH == 0.35
    assert params.reference_mode == "ai"

    params = JobParams(guide_prompt="gray concrete pavers", guide_strength=0.4)
    assert params.guide_prompt == "gray concrete pavers"
    assert params.guide_strength == 0.4

    for weight in (0.0, 0.5, 1.0):
        assert JobParams(guide_strength=weight).guide_strength == weight

    for bad_weight in (-0.01, 1.01):
        with pytest.raises(ValidationError):
            JobParams(guide_strength=bad_weight)


def test_blend_embeddings_is_weighted_mix():
    image = torch.tensor([[[2.0, 4.0, 0.0]]])
    text = torch.tensor([[[0.0, 4.0, 8.0]]])

    assert torch.equal(ModelEngine._blend_embeddings(image, text, 0.0), image)
    assert torch.equal(ModelEngine._blend_embeddings(image, text, 1.0), text)
    mixed = ModelEngine._blend_embeddings(image, text, 0.25)
    assert torch.allclose(mixed, torch.tensor([[[1.5, 4.0, 2.0]]]))
    assert torch.allclose(
        ModelEngine._blend_embeddings(image, text, 0.6),
        0.4 * image + 0.6 * text,
    )


def test_center_crop_tensor():
    t = torch.arange(6 * 8, dtype=torch.float32).reshape(1, 1, 6, 8)
    crop = ModelEngine._center_crop_tensor(t, 4, 4)
    assert crop.shape == (1, 1, 4, 4)
    assert int(crop[0, 0, 0, 0]) == 1 * 8 + 2
    assert int(crop[0, 0, 3, 3]) == 4 * 8 + 5
    assert torch.equal(ModelEngine._center_crop_tensor(t, 6, 8), t)


def test_manifest_write_retries_and_falls_back(tmp_path: Path, monkeypatch):
    target = tmp_path / "manifest.json"
    real_replace = Path.replace
    calls = {"replace": 0}
    monkeypatch.setattr(jobs_module.time, "sleep", lambda _seconds: None)

    def flaky_replace(self, destination):
        if self.parent == tmp_path and self.name == "manifest.json.tmp":
            calls["replace"] += 1
            if calls["replace"] < 3:
                raise PermissionError(5, "Access is denied")
        return real_replace(self, destination)

    monkeypatch.setattr(Path, "replace", flaky_replace)
    jobs_module._write_manifest_text(target, '{"status": "complete"}')
    assert calls["replace"] == 3
    assert target.read_text(encoding="utf-8") == '{"status": "complete"}'
    assert not (tmp_path / "manifest.json.tmp").exists()

    # If every rename fails (a reader holds the manifest), the fallback still
    # writes the final manifest and cleans up the temp file.
    def always_locked(self, destination):
        if self.parent == tmp_path and self.name == "manifest.json.tmp":
            raise PermissionError(5, "Access is denied")
        return real_replace(self, destination)

    monkeypatch.setattr(Path, "replace", always_locked)
    jobs_module._write_manifest_text(target, '{"status": "complete", "retry": true}', attempts=3)
    assert '"retry": true' in target.read_text(encoding="utf-8")
    assert not (tmp_path / "manifest.json.tmp").exists()
