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

## BRIA RMBG-2.0 (Background Remover tab)

The Background Remover tab uses **BRIA RMBG-2.0** for local background removal.

- Model: https://huggingface.co/briaai/RMBG-2.0
- Author: BRIA AI
- Paper: *BiRefNet: Bilateral Reference for High-Resolution Dichotomous Image
  Segmentation* (RMBG-2.0 is a BiRefNet-based model)
- License: **CC BY-NC 4.0** (non-commercial use). The official model card states
  that commercial use requires a separate license from BRIA AI.
- Model card: https://huggingface.co/briaai/RMBG-2.0

The official Hugging Face repository is gated. The model weights (~844 MB) are
**not redistributed with this repository** and are not bundled in the
distributable ZIP. On first use the app downloads a pinned revision from the
official repo when `HF_TOKEN` is available (after accepting the license), and
otherwise from a pinned mirror of the same files
(`camenduru/RMBG-2.0`). Review the BRIA RMBG-2.0 license before using the model
or its outputs; do not use the Background Remover tab for commercial work
without an appropriate license.

## Blender add-on

The `blender_addon/` extension code is licensed under **GPL-3.0-or-later** for
compatibility with Blender's Python API. It runs only inside Blender and
connects to the local CrummyMaterials server over HTTP; it contains no bundled
third-party code and no model weights. Its own Python modules use only
Blender's bundled Python standard library and `bpy`. See the
README section "CrummyMaterials for Blender 5.2" for details.

## Python packages

The app installs pinned versions from `requirements.txt` (and PyTorch CUDA
wheels separately). Notable packages used by the Background Remover tab:

- **transformers** / **huggingface_hub** / **safetensors** / **accelerate**
  (Apache-2.0) — loading the BiRefNet/RMBG-2.0 model files.
- **timm** (Apache-2.0) and **kornia** (Apache-2.0) — required by the RMBG-2.0
  modeling code.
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
and RMBG-2.0 snapshots described above from Hugging Face; their licenses and
non-redistribution terms are unchanged.
