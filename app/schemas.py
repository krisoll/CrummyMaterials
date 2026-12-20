from __future__ import annotations

from typing import Literal

from pydantic import BaseModel, Field

SupportedSize = Literal[64, 128, 256, 512, 768, 1024, 1536, 2048]


class JobParams(BaseModel):
    prompt: str = ""
    negative_prompt: str = ""
    mode: Literal["lcm", "standard"] = "lcm"
    seed: int = Field(default=0, ge=0, le=0xFFFFFFFF)
    candidates: int = Field(default=4, ge=1, le=8)
    steps: int = Field(default=4, ge=1, le=100)
    guidance: float = Field(default=7.5, ge=1.0, le=20.0)
    tileable: bool = True
    size: SupportedSize = 512
    reference_mode: Literal["ai", "faithful"] = "ai"
    guide_prompt: str = ""
    guide_strength: float = Field(default=0.35, ge=0.0, le=1.0)
    palette_pattern: Literal["none", "bayer4", "bayer8", "dots", "noise"] = "none"
    palette_scale: int = Field(default=1, ge=1, le=16)
    palette_strength: float = Field(default=1.0, ge=0.0, le=1.0)
    palette_colors: int = Field(default=0, ge=0, le=256)
    has_reference: bool = False


class SeamResult(BaseModel):
    seam_ratio: float
    seam_ratio_low: float
    seam_x: float
    seam_y: float
    verdict: Literal["good", "check", "bad"]


class CandidateInfo(BaseModel):
    index: int
    seed: int
    title: str
    folder: str
    maps: dict[str, str]
    seam: dict[str, SeamResult]
    normal_convention: str
    normal_confidence: float
    generation_seconds: float
    size: int = 512
    render_size: int = 512
    resampled: bool = False
    resample_mode: str | None = None
    guide_method: str | None = None


class JobSummary(BaseModel):
    id: str
    status: Literal["queued", "running", "complete", "error"]
    phase: str
    progress: float
    created_at: str
    updated_at: str
    params: JobParams
    candidates: list[CandidateInfo] = []
    error: str | None = None
    download_url: str | None = None
    output_folder: str
