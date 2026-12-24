# Third-party notices

## StableMaterials (Texture Generator tab)

This project uses the **StableMaterials** model and its custom diffusion
pipeline.

- Model: https://huggingface.co/gvecchio/StableMaterials
- Author: Giuseppe Vecchio
- Paper: *StableMaterials: Enhancing Diversity in Material Generation via
  Semi-Supervised Learning* (arXiv:2406.09293)
- Model card license tag: **OpenRAIL**

The model weights are **not redistributed with this repository**. The download
script fetches a pinned snapshot from Hugging Face. Review the model card and
its license before using the model or its outputs, especially for commercial
work. The project does not include or depend on Ubisoft CHORD.

## StableMaterials pipeline code

The custom pipeline code is loaded from the pinned StableMaterials snapshot
(`pipeline.py`) when the model is loaded. It is not copied into this repository.

## BiRefNet-V2-DIS5K (Background Remover tab)

The Background Remover tab uses the full **BiRefNet-V2-DIS5K** model for local background removal.

- Model: https://huggingface.co/ZhengPeng7/BiRefNet-V2-DIS5K
- Author: Peng Zheng
- Paper: *BiRefNet-V2: Rethinking Bilateral Reference for High-Resolution Dichotomous Image Segmentation* (arXiv:2611.11272, 2026)
- Model card: https://huggingface.co/ZhengPeng7/BiRefNet-V2-DIS5K
- License: code and released weights are **MIT** licensed. The DINOv3 backbone embedded in the checkpoint is covered by the **DINOv3 License** (Meta). The DINOv3 License permits commercial use subject to its terms, including trade-control and acceptable-use restrictions; read both licenses before commercial use.

The model repository is public and ungated. The weights (~596 MB) are **not redistributed with this repository** and are not bundled in the distributable ZIP. On first use the app downloads the pinned revision `aac41a2f9b42a1a43b6b386f938c8dfbad41e91f` from Hugging Face. No `HF_TOKEN` or mirror is required. The model runs in an isolated helper process with `transformers 4.49.0`, `timm 1.0.30`, `huggingface_hub 0.36.0`, `tokenizers 0.21.4` and `einops 0.8.2` installed into `<venv>/bg-v2-deps`; PyTorch comes from the worker venv.

## Blender add-on

The `blender_addon/` extension code is licensed under **GPL-3.0-or-later** for
compatibility with Blender's Python API. It runs only inside Blender and
connects to the local CrummyMaterials server over HTTP; it contains no bundled
third-party code and no model weights. Its own Python modules use only
Blender's bundled Python standard library and `bpy`. See the
README section "CrummyMaterials for Blender 5.2" for details.

## Python packages

The app installs pinned versions from `requirements.txt` (and PyTorch CUDA
wheels separately). BiRefNet-V2's isolated helper dependencies are pinned in
`requirements-bg-v2.txt`. Notable packages:

- **transformers** (Apache-2.0), **huggingface_hub** (Apache-2.0),
  **tokenizers** (Apache-2.0), **safetensors** (Apache-2.0), **accelerate**
  (Apache-2.0) ? model loading and StableMaterials/BiRefNet-V2 support.
- **timm** (Apache-2.0), **einops** (MIT), **kornia** (Apache-2.0) ? required
  by the BiRefNet-V2 and StableMaterials model code.
- **Pillow** (HPND), **numpy** (BSD-3-Clause), **FastAPI** (MIT),
  **uvicorn** (BSD-3-Clause).

## Rust desktop/headless runtime (Cargo workspace)

The Rust server and Tauri shell statically link open-source crates declared in
`Cargo.lock`. Notable components:

- **Tauri** and **WRY/TAO** (Apache-2.0 or MIT) — native WebView2 desktop window.
- **Axum**, **Tokio**, **Tower/Hyper** (MIT) — local HTTP server.
- **image**, **png** (MIT or Apache-2.0), **zip** (MIT), **serde/serde_json**
  (MIT or Apache-2.0), **chrono** (MIT or Apache-2.0), **rand** (MIT or
  Apache-2.0), **form_urlencoded** (MIT or Apache-2.0).
- **uv** (Apache-2.0 or MIT), downloaded on first run of an installed desktop
  copy to provision the Python worker environment. It is not bundled in this
  repository.

The Rust executable embeds the same frontend HTML/CSS/JS from `app/static/`,
the Blender add-on sources from `blender_addon/`, and the Python GPU worker
bootstrapper (which reuses the Python modules in `app/`). No model weights are
embedded. On first run, the worker downloads the same pinned StableMaterials
and BiRefNet-V2-DIS5K snapshots described above from Hugging Face; their licenses and
non-redistribution terms are unchanged.
