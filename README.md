# CrummyMaterials

A local creative workbench with two independent tools that share only the
local server and GPU, plus a Blender 5.2 add-on that talks to them:

1. **Texture Generator** — a small-texture PBR material generator built on
   [StableMaterials](https://huggingface.co/gvecchio/StableMaterials).
2. **Background Remover** — local image cutouts with the full
   [BiRefNet-V2-DIS5K](https://huggingface.co/ZhengPeng7/BiRefNet-V2-DIS5K).
3. **CrummyMaterials for Blender 5.2** — a lightweight loader extension that
   imports recent Texture Generator materials and Background Remover cutouts
   (with palette edits already applied) into Blender.

Switch tools with the tabs in the top-left of the header.

## Rust + Tauri app (0.20.0)

The primary desktop/headless runtime is now **Rust**, with a native **Tauri 2**
window. The original Python FastAPI app remains in `app/` as the reference
implementation and supplies the GPU worker modules. Git repository:
<https://github.com/krisoll/CrummyMaterials>.

| Piece | Where | Role |
| --- | --- | --- |
| HTTP server | `crates/crummy-server/` | Axum API compatible with the Python server: jobs, manifests, ZIPs, palette parsing/reduction/dithering, Background Remover storage/edge refinement, Blender add-on packaging, static UI, worker bridge |
| Desktop shell | `src-tauri/` | Starts the Rust server in-process and opens `http://127.0.0.1:<port>/` in a Tauri WebView2 window (first free port from 8765) |
| Frontend | `app/static/` | The same plain HTML/CSS/JS UI, embedded in the Rust executable — no Node, no frontend build step |
| GPU worker | `worker/crummy_worker.py` | Local Python sidecar for StableMaterials and BiRefNet-V2 inference (StableMaterials has no Rust/ONNX export, so quality and Standard/LCM behavior stay identical; BiRefNet-V2 runs in an isolated helper subprocess). Also embedded in the Rust executable. |
| Reference app | `app/` + `run.ps1` / `install.ps1` | Original FastAPI server, still runnable and used by the Python tests |

The Rust palette engine is verified pixel-for-pixel against the Python
reference (CIELAB nearest-two lookup, Bayer 4/8, dots, deterministic noise,
scale, strength and seamless phase selection). The Rust server also passes
pixel-parity checks for Background Remover mask erosion and palette reduction.

### Studio interface (0.15.0)

The web/Tauri UI is laid out like a desktop studio workbench, still with the
CrummyMaterials orange/teal/blue identity and no frontend build step:

- **Menu bar** ? `File` (New/Open/Save/Save As project, export the selected
  material, copy the cache folder path, refresh history), `View` (toggle
  settings dock, inspector dock or candidate filmstrip, toggle 3 x 3 tiling,
  reset layout), `Tools` (Texture Generator, Photo Material, Background
  Remover, install the Blender add-on), `Help`
  (keyboard shortcuts, model card, GitHub repository). A project chip shows
  the active workspace project and whether it has unsaved changes.
- **Tool rail** ? Texture Generator, Photo Material and Background Remover as a
  vertical rail on the left (keys `1`, `3`, `2`).
- **Resizable docks** ? Settings on the left, viewport and candidate filmstrip
  in the center, and a right dock with the **Map Inspector** (map tabs, map
  preview, seam check), recent jobs and model status for Texture Generator;
  the Background Remover uses the same frame with cutout details, recent
  removals and BiRefNet-V2 model status on the right. Drag the thin dividers to
  resize, double-click a divider to reset it, click a panel header to collapse
  it. Dock widths, dock visibility and filmstrip state persist in
  `localStorage`; **View > Reset layout** restores the defaults.
- **Status bar** ? active model state, GPU/VRAM, job progress, server port and
  app version.
- **Keyboard shortcuts** ? `1` / `2` switch tools, `Ctrl+Enter` runs the
  primary action, `Ctrl+N` / `Ctrl+O` create/open a project, `Ctrl+S` saves the
  project, `Ctrl+Shift+S` saves as, `Ctrl+E` exports the selected material,
  `Ctrl+Shift+C` copies the selected cache folder path, `T` toggles 3 x 3
  tiling, `F5` refreshes history, `[` / `]` toggle the settings/inspector
  docks, `Ctrl+0` resets the layout, `?` opens the shortcut reference and
  `Esc` closes menus/dialogs. Shortcuts are ignored while typing in a field
  (except `Ctrl+Enter`, the project save/open shortcuts and `Ctrl+E`).
- The layout lives in `app/static/index.html`, `studio.css` and `layout.js`
  next to the existing `app.js` / `bg.js`; the Rust server embeds the new
  assets, and the Python reference server serves them from the same folder.

### Projects, exports and temporary cache (0.15.0)

Generated textures and cutouts are temporary session data by default. The Rust
server writes them to `%LOCALAPPDATA%\CrummyMaterialsData\cache\outputs` and
`...\cache\bg_outputs` (or `~/.local/share/CrummyMaterialsData/cache/...` on
Linux) and clears those folders when the app starts and exits. Nothing is kept
after closing the app unless you explicitly save or export it.

- **Projects** ? each workspace is a project. `File > Save Project` / `Save
  Project As...` opens a native Save dialog and writes a portable `.crummy`
  project file (a ZIP containing `project.json`, the generated maps or cutouts,
  `.source` base-color backups and BG metadata). `File > Open Project...` loads
  any `.crummy` file into its matching workspace, replacing that workspace's
  temporary cache. `File > New Project` clears the active workspace cache. The
  project chip in the menu bar shows the project name and an amber dot for
  unsaved changes; each workspace keeps its own project.
- **Exports** ? the result buttons are now export actions that open a native
  Save dialog: **Export material** saves the generated material ZIP; **Export
  cutout**, **Export mask** and **Export ZIP** save the Background Remover
  outputs (with current edge/palette values). Exports are copies written where
  you choose; the temporary cache is still cleared on exit.
- **Blender add-on** ? the loader continues to read the live session through
  `/api/jobs` and `/api/bg/results`, so it sees the materials and cutouts while
  the app is open. Save the project/export if you want to keep them afterward.
- **Native dialogs** ? use the Rust/Tauri desktop app (or `crummy-server` on a
  desktop session). In a browser pointing at the Python reference server, the
  export buttons fall back to normal browser downloads and project commands
  report that they need the desktop app.
- **Legacy overrides** ? `CRUMMY_OUTPUT_DIR` / `CRUMMY_BG_OUTPUT_DIR` remain
  explicit persistent overrides for tests or reference setups; when set, those
  folders are not treated as cache and are never auto-cleared.

### Generation resolution vs output resize (0.17.0)

Texture Generator now chooses a **Generation resolution** (512 native, 768 or 1024 patched) that only affects the StableMaterials render. Every candidate keeps untouched native maps in `.native/` and starts at that native size. **Output size** buttons in the inspector (64?2048) resize the finished material live from those originals, re-derive normals/AO/ORM and seam scores, and re-apply/dither the active palette at the new size; the model is not re-run and repeated resizes never compound. Job ZIPs exclude `.native`/`.source`; `.crummy` projects include them so resizing still works after reopening. Background Remover cutouts get a non-destructive **Output size** selector (longest side; original preserved, palette/edges re-applied after resize). In the crop editor, 256/512/1024 now resample a cached high-resolution perspective warp instead of re-warping each time.

### Real-time seamless settings (0.17.0)

Photo Material exposes a **Seamless settings** panel with live 2 x 2 tiled viewport preview: seam strength (0-100%), detail radius (1-10%), height mix, relief / normal strength, roughness base and AO strength. The preview is computed locally in Rust (`crates/crummy-server/src/photo.rs`: FFT periodic+smooth, periodic blurs, map derivation) through `POST /api/reference` + `POST /api/photo/preview`, so slider changes update the viewport without running the model or using the GPU worker. **Create seamless material** sends the current settings with the job, and faithful Photo Material jobs are now produced entirely by the same Rust pipeline (no Python worker involvement), so preview and final material match pixel-for-pixel. After a material exists, **Tune preview** opens the viewport preview from the stored reference photo, and **Re-apply to material** (`POST /api/jobs/{id}/candidates/{index}/photo-settings`) rebuilds the selected material in place with the new settings, preserving its output size and re-dithering the active palette. Settings are stored in job params, manifests and `material.json`.

### Seamless algorithm modes, auto strength and seeded variation (0.18.0)

Photo Material's seamless step is no longer a single strength knob, and the same photo can now produce controlled, reproducible variants:

- **Algorithm controls.** **Correction band** (5-100%) limits the Poisson correction to an outer band with a smoothstep **Edge taper** (0-50%) into an untouched centre; band 100% is the legacy full solve. **Color space** switches the solve between sRGB and linear light. **Preserve color** applies a continuous per-channel histogram match to the source after the solve and then polishes the wrap edge with the same band window, keeping the tiled result seamless while restoring contrast. **Align seam** rolls the tile to the best wrap edge before solving. **De-light** (0-100%) flattens large-scale illumination with an edge-clamped luminance gain before the solve.
- **Live seam verdict.** Every preview response carries `X-Seam-Verdict`, `X-Seam-Ratio` and `X-Seam-Ratio-Low` for the Base Color map, shown as a Good / Check / Bad badge in the preview. Near-perfectly smooth tiles with an absolute wrap-edge difference below ~3/255 are treated as good even when the relative ratio is high.
- **Auto strength** (`POST /api/photo/auto-strength`) binary-searches the lowest seam strength whose verdict is good for the current photo, seed and settings, then moves the slider there (rounded up to the next whole percent).
- **Presets** (`GET /api/photo/presets`): Natural, Strong seamless, Edge-only and Stylized set the algorithm fields while keeping the surface sliders, seed and variation. Any manual algorithm change returns the dropdown to Custom.
- **Seeded variation.** **Seed** plus **Reroll** and a **Variation** slider (0-100%) control variation. Variation 0 is byte-identical to the deterministic 0.17.0 output. Above 0, a deterministic splitmix64 PRNG seeded by the seed jitters detail radius, height mix, relief, roughness base, AO strength, correction band, edge taper, de-light and seam strength (up to 3% times variation) inside their clamped ranges, chooses among the top five near-optimal seam offsets when Align seam is on, and adds periodic multi-octave micro-detail to height/normal/AO (amplitude up to 2.5%). The same seed and settings always give the same result. Requested settings are stored in `photo`; the effective varied values are recorded in `generator.photo_effective` and `photo_effective` in `material.json`.
- **Variants per material.** Photo jobs accept 1, 2 or 4 variants. Each variant uses `seed + index`, gets its own folder and effective settings, and appears in the filmstrip as Variant 1..N; the result meta shows `variant N/M`, the seed, variation and active algorithm modes. Preview shows variant 1 for the current seed. With Variation 0 all variants are identical by design.
- **Rust pipeline details.** FFT plans and the Poisson eigen table are cached per size. Preview, auto strength, job creation and **Re-apply to material** all call the same Rust derivation, so preview and final Base Color match pixel-for-pixel. Re-apply persists the requested and effective settings, updates the candidate seed, preserves output size and re-dithers the active palette. AO strength now flows through the native resize pipeline too, so the AO slider matches the final AO map.

### Variants need variation (0.18.1)

Selecting 2 or 4 variants in Photo Material while **Variation** is 0 now automatically raises Variation to **40%**, so a multi-variant job produces distinct materials instead of identical copies. Dragging Variation back to 0 with 2 or 4 variants selected shows an inline warning and disables **Create seamless material** until Variants is set back to 1 or Variation is raised again. Single-variant Photo Material stays deterministic at Variation 0 by default. Reset restores Variation 0 and shows the warning if 2 or 4 variants are still selected. At the API level, faithful Photo Material jobs with 2-4 candidates and Variation 0 are rejected with HTTP 400; a single candidate at Variation 0 remains valid.

### Visible variation, cube and noised terrain preview shapes (0.19.0)

Photo Material **Variation** now changes how each variant looks, not only small derived-map offsets. With Variation above 0, each seed deterministically reframes the crop (seeded zoom into the photo and slide inside the available margin), applies a seeded pointwise color grade (brightness, contrast, saturation and hue rotation), varies the surface derivation more strongly (detail radius, height mix, relief, roughness base, AO strength, correction band, edge taper, de-light, seam strength and micro-detail) and adds richer periodic four-octave micro-detail (up to ~5% height amplitude at 100%). At 100% variation the framing zoom reaches 1.5x, brightness moves by up to 22%, contrast by up to 35%, saturation by up to 45% and hue by up to 28 degrees. Variation 0 remains byte-identical to the legacy deterministic pipeline, and a requested 100% seam strength is never reduced by variation jitter so variants stay seam-good. Requested settings stay in `photo`; the effective framing, grade and derivation values are written to `generator.photo_effective` and `material.json`. Preview, auto strength, job creation and re-apply share the same Rust path, so preview and final Base Color still match pixel-for-pixel. At the 40% auto variation used for multi-variant jobs, four variants differ clearly in Base Color, Normal, Roughness and AO.

The PBR preview now offers two extra test shapes alongside **Sphere** and **Tiled plane**:

- **Cube** (*Material cube*): a rounded, subdivided cube built from six welded faces with analytic tangents and bitangents, each face showing one tile of the material for inspecting hard edges and planar faces.
- **Noised terrain** (*Noised terrain*): a deterministic fractal-noise heightfield mesh (132 x 132 segments, five octave value-noise terrain with ridged crests, analytic normals/tangents and 2.5 x 2.5 repeated material tiles) for inspecting height displacement, normals and tiling on rolling slopes.

Both shapes are rendered by the existing WebGL 2 PBR viewer, respond to the Light, Relief and Roughness controls, drag-to-orbit and scroll-to-zoom, and keep the existing Point sampling toggle.

### BiRefNet-V2 background remover and download fix (0.20.0)

Background Remover now runs the full **BiRefNet-V2-DIS5K** model instead of BRIA RMBG-2.0 (RMBG-2.0 support and its gated-repo/mirror download path have been removed). BiRefNet-V2 is the successor to BiRefNet from the same author, with MIT-licensed code and weights and a DINOv3 backbone under the DINOv3 License, so no `HF_TOKEN` or mirror is required. On the tested RTX 3080 Ti the full model loads in roughly 8–10 s from a local disk and uses about 1.8 GB of VRAM at 1024 x 1024.

BiRefNet-V2 needs newer `transformers`/`timm`/`huggingface_hub`/`einops` versions than StableMaterials's pinned stack. To keep StableMaterials reproducible, those packages are installed into `<venv>\bg-v2-deps` from `requirements-bg-v2.txt` and loaded only by an isolated helper process (`app/bg_v2_runner.py`) that reuses the worker venv's PyTorch. The first-run/update `huggingface_hub` pin in `requirements.txt` is now `0.25.2`, fixing `SafeTensorsInfo.__init__() got an unexpected keyword argument 'totalFileSize'` during StableMaterials downloads. Existing worker environments are synchronized automatically on startup: new requirements are installed and `bg-v2-deps` is populated once. Old `models\bg-removal\RMBG-2.0` folders are ignored by the app and can be deleted manually.

### Auto-update (0.15.0)

The installed desktop app checks GitHub Releases automatically after startup
and every 45 seconds while idle (the check is a small `latest.json` request).
When a newer signed release exists:

- the menu bar shows **Update to <version>** (amber button);
- clicking it downloads the signed update in the background, shows progress,
  installs it (NSIS on Windows), and restarts CrummyMaterials;
- **Help > Check for updates...** runs the check on demand and reports
  "up to date" or any error.

Updates are verified with the minisign public key configured in
`src-tauri/tauri.conf.json` (`plugins.updater.pubkey`). CI injects the matching
private key through the `TAURI_SIGNING_PRIVATE_KEY` and
`TAURI_SIGNING_PRIVATE_KEY_PASSWORD` repository secrets, and `tauri-action`
publishes the signed bundles plus `latest.json` in each GitHub Release. The
endpoint is
`https://github.com/krisoll/CrummyMaterials/releases/latest/download/latest.json`.

Notes:

- Windows auto-update uses the signed NSIS `setup.exe` bundle. Linux releases
  publish a signed `.deb` updater artifact as well (`latest.json` includes
  `linux-x86_64-deb`); if the desktop portal/polkit cannot install the package
  automatically, download and install the `.deb` from the Releases page.
- 0.15.0 is the first release that contains the updater; 0.14.0 and earlier
  need a one-time manual install of 0.15.0 before automatic updates apply.
- 0.15.1 raises local image upload limits to 256 MB (reference and Background
  Remover) and disables Tauri's native drop handler so OS file drag-and-drop
  reaches the web UI in the desktop window.
- 0.17.0 moves the *Photo as base color* pipeline out of Texture Generator into
  its own sidebar tool, **Photo Material** (rail item / `Tools > Photo Material`
  / key `3`). It has its own workspace: a source-photo upload and crop panel, a
  focused **Create seamless material** action card (no AI mode, seeds, steps,
  guidance or generation-resolution controls), a separate recent-materials
  list, and the shared viewer, output resize, palette reduction, projects and
  export pipeline. The result header reads *Seamless photo material*. Texture
  Generator's Reference image mode now offers AI material only; the
  *Photo as base color* toggle was removed from it.

### Linux support

The Rust server and Tauri shell build and run on Linux as well as Windows.

```bash
# Debian/Ubuntu build and runtime packages for the Tauri desktop shell
sudo apt-get update
sudo apt-get install -y libwebkit2gtk-4.1-dev libappindicator3-dev librsvg2-dev patchelf \
  build-essential curl wget file libxdo-dev libssl-dev

cargo test -p crummy-server
cargo run -p crummy-server -- --port 8765 --no-open     # headless server
cargo build -p crummy-materials                        # desktop window
# or build packages (Debian .deb, RPM, AppImage, depending on host tools)
cargo install tauri-cli --version "^2" --locked
cargo tauri build
```

- Tagged releases (`v*`) publish Windows installers and a Linux `.deb` package
  from `.github/workflows/release.yml`.
- On first run the Linux desktop app provisions `uv`, Python 3.10, PyTorch
  (CUDA 12.4 wheels) and `requirements.txt` under
  `~/.local/share/CrummyMaterialsData/worker-venv`; `curl` or `wget`, `tar` and
  a desktop portal (for native save/open dialogs, e.g. `xdg-desktop-portal`)
  should be available. The generation model and BiRefNet-V2 weights are downloaded
  from Hugging Face on first use, exactly as on Windows.
- Linux GPU inference requires an NVIDIA GPU with a working CUDA 12.4 driver;
  the CPU fallback is selected automatically when CUDA is unavailable.

### Run from the checkout

```powershell
# headless server on http://127.0.0.1:8765 (omit --no-open to launch the browser)
cargo run -p crummy-server -- --port 8765 --no-open

# unit tests (palette parity, PAL parsers, patterns)
cargo test -p crummy-server

# native desktop window (debug)
cargo build -p crummy-materials
.\target\debug\crummy-materials.exe
```

In a source checkout the Rust server reuses `.venv`, `models/`, `outputs/` and
`bg_outputs/`, so existing jobs and model downloads are picked up immediately.
Set `CRUMMY_PYTHON` to use a different Python environment.

### Build Windows installers

Install the Tauri CLI once (`cargo install tauri-cli --version "^2" --locked`),
then from the repository root:

```powershell
cargo tauri build
```

Installers are written to `target\release\bundle\` (NSIS `*-setup.exe` and
MSI). Pushing a tag such as `v0.15.1` runs
`.github/workflows/release.yml`, which runs the Rust tests, builds the
installers on Windows, and publishes them to
[GitHub Releases](https://github.com/krisoll/CrummyMaterials/releases). Updates
are distributed from that repository/releases page (`git pull` for source
users, download the new installer for desktop users).

### First run of the installed desktop app

An installed copy has no checkout `.venv` or `models\` folder. On first launch
the Rust server provisions everything locally under
`%LOCALAPPDATA%\CrummyMaterialsData\` (nothing is bundled in the installer):

1. extracts the embedded worker (`%LOCALAPPDATA%\CrummyMaterialsData\worker\<version>\`);
2. downloads `uv` and creates a Python 3.10 worker environment in
   `worker-venv\`, installing PyTorch 2.5.1 (CUDA 12.4) and `requirements.txt`;
3. the GPU worker downloads the pinned StableMaterials snapshot (~8.3 GB,
   resumable) into `models\StableMaterials` and loads it;
4. use **Download model** in the Background Remover tab for the pinned
   BiRefNet-V2-DIS5K weights (~596 MB, MIT + DINOv3 License). The helper
   dependencies from `requirements-bg-v2.txt` are installed into
   `worker-venv\bg-v2-deps` automatically.

Setup progress is written to
`%LOCALAPPDATA%\CrummyMaterialsData\logs\worker-setup.log`; the UI polls
`/api/health` and shows **Loading StableMaterials…** until the generation
model is ready. Environment overrides (`CRUMMY_PYTHON`, `CRUMMY_MODEL_DIR`,
`CRUMMY_BG_MODEL_DIR`, `CRUMMY_OUTPUT_DIR`, `CRUMMY_BG_OUTPUT_DIR`,
`CRUMMY_DATA_DIR`, `CRUMMY_APP_DATA`, `CRUMMY_PORT`) work the same as before.
Set `CRUMMY_NO_AUTO_PROVISION=1` to disable automatic environment setup.

### Known gaps in the 0.20.0 Rust app

- Background Remover model download and BiRefNet-V2 inference still run through
  Python (inference uses an isolated helper subprocess reusing the worker venv's
  PyTorch and newer `bg-v2-deps` packages). The Rust store, edge refinement,
  palette engine, thumbnails and archives are already native.
- Gaussian feathering in Rust uses a clamped separable kernel; mask erosion,
  cutout composition and palette reduction match the Python reference exactly.
- The first-run StableMaterials auto-download has no progress bar; the UI shows
  **Loading StableMaterials?** while it runs.

---

The rest of this document describes the shared behavior and the Python
reference server.

## Texture Generator

Enter a material description (or a reference image), pick an output size from
64 to 2048 px, and get a seamless PBR material set:

- Base Color
- Normal (OpenGL + DirectX variants)
- Height (16-bit container + 8-bit preview)
- Roughness
- Metallic
- Ambient Occlusion (derived from height)
- Packed ORM (`R=AO, G=Roughness, B=Metallic`)
- JSON manifest with seed, prompt, model revision, and seam measurements

Everything runs locally. No cloud API, no telemetry, no CHORD dependency.

## Requirements

- Windows 10/11
- NVIDIA GPU with at least 8 GB VRAM recommended (tested on an RTX 3080 Ti,
  12 GB)
- ~21 GB free disk space (~4.5 GB virtual environment + ~8.3 GB StableMaterials
  snapshot + ~0.6 GB BiRefNet-V2-DIS5K weights, plus temporary download space)
- Python 3.10 and [uv](https://docs.astral.sh/uv/) (recommended; if uv is not
  installed, Python 3.10 with pip is used as a fallback)
- Internet access on first run (dependencies and model weights are downloaded)
- For the Background Remover tab: BiRefNet-V2-DIS5K code and weights are MIT
  licensed; its DINOv3 backbone is covered by the DINOv3 License (commercial use
  is permitted subject to its terms). The model repo is public; no `HF_TOKEN` or
  mirror is needed. See [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).

## Quick start

Extract the ZIP, then **double-click `run.cmd`** (or run `.\run.ps1` from a
PowerShell window in this folder). On first run it automatically:

1. creates `.venv` with Python 3.10,
2. installs the pinned PyTorch CUDA wheel, the packages in
   `requirements.txt`, and the isolated BiRefNet-V2 helper packages from
   `requirements-bg-v2.txt` into `.venv\bg-v2-deps`,
3. downloads the pinned StableMaterials snapshot (about 8.3 GB) into
   `models\StableMaterials`,
4. downloads the pinned BiRefNet-V2-DIS5K background-removal weights (about
   596 MB) into `models\bg-removal\BiRefNet-V2-DIS5K` (if this optional download
   fails, CrummyMaterials still installs; use **Download model** in the
   Background Remover tab later),
5. starts the local server and prints `http://127.0.0.1:8765`.

Open http://127.0.0.1:8765. First-run setup needs internet access and takes
several minutes; later runs skip setup and start immediately.

To install/download before starting the app, double-click `install.cmd` (or
run `.\install.ps1`):

```powershell
.\install.ps1              # environment, dependencies and both models
.\install.ps1 -SkipModel   # environment and dependencies only
.\install.ps1 -ForceDeps   # reinstall PyTorch, requirements and helper deps
```

If setup was interrupted (for example, a dropped connection while downloading
the model), just run `run.cmd` or `install.cmd` again — downloads resume.

The ZIP is intentionally small and contains only the app, scripts and tests.
`.venv`, `models`, `outputs`, caches and example jobs are not included.
`run.cmd`/`run.ps1` runs setup automatically whenever `.venv` or the model
snapshot is missing.

### Manual setup

If you prefer to run each step yourself:

```powershell
uv venv --python 3.10 .venv
uv pip install --python .venv\Scripts\python.exe torch==2.5.1 torchvision==0.20.1 --index-url https://download.pytorch.org/whl/cu124
uv pip install --python .venv\Scripts\python.exe -r requirements.txt
uv pip install --python .venv\Scripts\python.exe --target .venv\bg-v2-deps --no-deps -r requirements-bg-v2.txt
.venv\Scripts\python.exe scripts\download_model.py
.venv\Scripts\python.exe scripts\download_bg_model.py
```

`download_model.py` fetches a pinned revision of StableMaterials into
`models\StableMaterials` (about 8.3 GB). `download_bg_model.py` fetches the
pinned BiRefNet-V2-DIS5K files into `models\bg-removal\BiRefNet-V2-DIS5K`
(about 596 MB; public repo, no token or mirror needed). Both only need to run
once.

## Run

```powershell
.\run.cmd          # or: .\run.ps1
```

Open http://127.0.0.1:8765. The launcher checks that the environment and model
weights are present and runs setup first if anything is missing.

## Building the distributable ZIP

```powershell
.venv\Scripts\python.exe scripts\build_dist.py
```

This writes `dist\crummy-materials-<version>.zip` (roughly 165 KB) containing only
the whitelisted app, scripts, tests and docs; the virtual environment, model
weights, outputs and caches are excluded by design.

At startup the server warms up the LCM pipeline in the background (the status
pill in the top-right turns from "Loading model" to "Model ready"). The first
load takes roughly 15–40 s from a local disk; if the project folder is on a
NAS/SMB share it can take about 60–90 s longer because Python/torch startup
and the ~8.3 GB model load go over the network. The GPU inference itself runs
locally at the usual speed. After that:

Rough LCM times per candidate at the default 4 steps on an RTX 3080 Ti
(they vary with desktop GPU load):

- **LCM** (default, 4 steps): about 0.5–1.5 s at 512, 0.7–1.5 s across 768
  and 1024. Resampled sizes (64/128/256, 1536/2048) render at 512 or 1024 and
  then resample on the CPU. Large outputs also take longer to encode and zip:
  a 2048 job adds roughly 10 s of post-processing/export on top of generation.
  The first request also pays the model load.
- **Standard** (50 steps): about 4–5 s per candidate at 512 for image-only
  reference/text jobs; adding text guidance to a reference uses three UNet
  passes per step and takes about 9 s per candidate at 512. Larger sizes cost
  more. The first Standard job also reloads the non-LCM UNet weights (about
  55 s from the NAS share, much faster from a local disk); it stays loaded
  until you switch back to LCM or another job needs a different mode.

See [Texture sizes](#texture-sizes) for how each size is rendered.

Jobs run on a single background GPU worker, so the browser can be closed or
reloaded without losing a running job. Completed jobs are reloaded from
`outputs\` on restart.

`CRUMMY_MODEL_DIR`, `CRUMMY_OUTPUT_DIR`, `CRUMMY_BG_MODEL_DIR` and `CRUMMY_BG_OUTPUT_DIR`
can override the StableMaterials / BiRefNet-V2 model folders and the PBR /
Background Remover output folders. `CRUMMY_BG_V2_DEPS` can override the
isolated helper dependency directory (default: `<venv>\bg-v2-deps`). The
Background Remover no longer uses `HF_TOKEN`, `CRUMMY_RMBG_SOURCE` or any
RMBG-2.0 mirror.

## Using the workbench

- **Conditioning** — pick *Text prompt* (with example chips) or *Reference
  image* (drag-and-drop / browse; PNG, JPG, or WebP up to 256 MB). A new image
  opens the **reference crop editor** first. **Free transform** (default) lets
  you drag the four corners onto a surface in perspective, drag inside the quad
  to move it, and use the mouse wheel or `+`/`-` to scale it; press `1`-`4` or
  `Tab` to select a corner and use the arrow keys to nudge it (hold `Shift` for
  larger steps, `Alt` while dragging to disable edge/corner snapping). Folded
  or tiny quads are rejected and the last valid shape is kept. A live
  **Corrected preview** on the right rectifies the quad, with an optional
  **2 × 2** tiling preview and an **Output size** of 256, 512 or 1024 px
  (default 512). Quick buttons offer **Center**, **Full image** and **Reset**;
  **Square** switches to the classic axis-aligned crop with a Crop size slider
  and Center / Max square shortcuts (live preview still shown). Click **Use
  transformed crop** or **Use square crop**: the selected square PNG becomes
  the reference; **Adjust crop** reopens the editor with the last mode,
  corners/size and output size, and **Remove** clears it. Under **Reference
  output**, choose **AI material** (StableMaterials generates new maps from the
  reference) or **Photo as base color** (the cropped photo itself becomes the
  seamless Base Color, with derived maps; see below). In AI mode, **Text
  guidance (optional)** lets you describe the material alongside the
  reference; once text is entered a **Text guidance strength** slider appears
  (default 35% text / 65% image; 0% = image-only, 100% = text-only). An
  optional negative prompt is available under the collapsible section.
- **Generation** — choose LCM or Standard, output size, base seed, number of
  candidates (each candidate uses `seed + index`), step count, and guidance
  scale.
- **Palette reduction** (optional, post-generation) — upload a palette PNG strip
  (one pixel per color, e.g. a 16 × 1 strip; larger PNGs contribute their unique
  visible colors) or a `.pal` file (JASC-PAL, RIFF PAL, or GIMP palette).
  Swatches show the parsed colors. Choose a **Dither pattern** (`None` nearest
  colors, `Bayer 8 × 8`, `Bayer 4 × 4`, `Halftone dots`, `Noise`), **Dither
  scale** (1–8 px cells), and **Dither strength** (0–100%). The palette is
  **not sent with Generate**: tweaking a control or uploading a palette gives a
  live preview on the selected candidate's **Base Color only** (map inspector,
  candidate thumbnail and WebGL ball/plane update in real time; other maps and
  AO/ORM are untouched). **Apply to material** commits the palette to the
  candidate, updates its metadata, material.json, manifest and ZIP; **Reset**
  restores the original generated Base Color. Changing candidates or reopening
  jobs reloads their applied palette/settings; Remove drops the palette from
  the panel UI.
- **Results** — pick any candidate card, download the whole job as a ZIP, and
  inspect it:
  - Interactive WebGL 2 preview: PBR material ball or 3×3 tiled plane, drag to
    orbit, scroll to zoom, double-click to reset. Sliders adjust light angle,
    height relief, and roughness offset in the preview only. The **Point**
    button toggles unfiltered nearest-neighbour texture sampling (no linear or
    mipmap smoothing), so textures look blocky/pixelated when zoomed in.
  - Map inspector: Base Color, Normal, Height, Roughness, Metallic, derived AO,
    and packed ORM. Click the map or the `3 × 3` button to toggle between a
    single tile and a 3×3 tiling check.
  - Seam check table: click a row to jump to that map. The preview always uses
    the OpenGL normal map; both normal conventions are written to disk.
- **Recent jobs** — revisit earlier jobs from this `outputs\` folder. A job that
  was interrupted by a server restart is shown as failed/interrupted.

## Background Remover tab

The **Background Remover** tab is a separate tool with its own upload,
settings, history (`bg_outputs\`), model weights (`models\bg-removal\BiRefNet-V2-DIS5K`)
and endpoints. It does not read or modify Texture Generator jobs.

1. Open the **Background Remover** tab. If the BiRefNet-V2-DIS5K weights are
   not downloaded yet, click **Download model (596 MB)** in the model panel. The
   status pill and progress bar track the one-time download and the first load
   into VRAM. The model is loaded lazily on this tab; the Texture Generator
   model is not affected.
2. Upload an image by dropping it on the Image box, clicking to browse, or
   pasting with `Ctrl+V` (PNG, JPG, or WebP, up to 25 MB, max 8192 px per
   side). Images with existing transparency are flattened onto white before
   inference.
3. Click **Remove background**. BiRefNet-V2 segments the subject at 1024 × 1024
   and the resulting mask is upscaled (Lanczos) to the original resolution.
   The opaque RGB pixels are kept, so the output is a transparent RGBA PNG at
   the **original resolution**.
4. Preview the result:
   - **Before / after** — drag across the image to compare the source and the
     cutout (double-click resets the split to 50%).
   - **Cutout** — the transparent cutout over the selected backdrop.
   - **Mask** — the grayscale alpha mask after edge refinement.
   - **Backdrop** — checkerboard (transparency), white, black, or a custom
     colour. The backdrop is preview-only; downloads always keep transparency.
5. **Edge refinement** — non-destructive sliders that update live from the
   stored raw mask without re-running the model:
   - **Edge shift** (`-20` to `+20 px`): positive erodes the cutout (shrinks
     the foreground), negative dilates it (grows the foreground).
   - **Feather** (`0` to `20 px`): Gaussian blur on the alpha mask.
6. **Palette reduction** (optional) — upload a palette PNG strip or `.pal`
   file (JASC-PAL, RIFF PAL, or GIMP; up to 256 colors, same formats as the
   PBR palette panel). Choose a **Dither pattern** (`None`, `Bayer 8 × 8`,
   `Bayer 4 × 4`, `Halftone dots`, `Noise`), **Dither scale** (1–8 px) and
   **Dither strength** (0–100%). Once a cutout result is displayed, loading a
   palette or tweaking any control gives a **live preview** on the cutout
   layer (including in the before/after compare view), marked by a **Live
   palette preview** badge and status text. Dithering remaps the cutout's RGB
   colors to the palette with tileable ordered dithering; **transparency and
   the current edge refinement are preserved** (alpha is untouched). Edge
   sliders keep working during a live palette preview and the preview updates
   with the new alpha. Nothing on disk changes until **Apply to cutout**, which
   persists the normalized strip as `palette.png`, records the palette settings
   in the result metadata, regenerates the history / drop-zone thumbnail, adds
   `palette.png` to the ZIP, and makes the cutout PNG and ZIP downloads use the
   palette. **Reset** restores the original cutout colors and removes
   `palette.png`; the palette stays loaded in the panel so you can tweak and
   preview again. Reopening a result reloads its applied palette and settings.
   Removing the palette from the panel drops the live preview; an applied
   palette stays on the result until Reset.
7. Downloads always use the current edge values (and the applied palette, if
   any):
   - **Transparent PNG** — `<name>-nobg.png` (RGBA).
   - **Mask PNG** — `<name>-mask.png` (grayscale alpha).
   - **ZIP** — `<name>-cutout.zip` containing both PNGs (plus `palette.png`
     when a palette is applied).
8. **Recent removals** keeps processed images in `bg_outputs\` (stored input,
   raw mask, thumbnail, metadata). Click an entry to reopen it or `×` to delete
   it. Opening an old result resets the edge sliders to 0 and restores its
   applied palette if it had one.

The model is downloaded on first use from a pinned revision of
`ZhengPeng7/BiRefNet-V2-DIS5K` (public repo; no token or mirror needed). The
weights are about 596 MB and live in `models\bg-removal\BiRefNet-V2-DIS5K`.
BiRefNet-V2 inference also needs newer `transformers`/`timm`/`huggingface_hub`/
`einops` packages than StableMaterials uses; they live in `<venv>\bg-v2-deps`
(installed from `requirements-bg-v2.txt`) and are loaded only by the isolated
BiRefNet-V2 helper, so StableMaterials keeps its pinned diffusers stack.

On the tested RTX 3080 Ti the helper and full model load in roughly 8–10 s
from a local disk; a 768 × 768 cutout takes about 0.2–0.6 s warm (plus mask
and PNG export in the request). PBR generation and background removal share a
GPU lock, so a PBR job and a removal never run simultaneously on the GPU; one
waits for the other.

**License:** BiRefNet-V2 architecture and weights are MIT licensed; the DINOv3
backbone is covered by the DINOv3 License (commercial use is permitted subject
to its terms). See `THIRD_PARTY_NOTICES.md`. The weights are not bundled in the
repository or distributable ZIP.

**Limitations:** like any automatic segmentation model, BiRefNet-V2 can miss
glass or genuinely transparent objects, low-contrast subject/background
pairs, and very fine motion-blurred hair. Edge refinement helps clean halos;
there is no manual brush or click-to-select refinement in this version.

## CrummyMaterials for Blender 5.2

`blender_addon/` is a lightweight Blender **5.2+** extension (GPL-3.0-or-later)
with no extra pip dependencies. It is a **recent-results loader**: generate
materials, apply palette reduction/dithering, remove backgrounds and refine
edges in the web UI, then load the saved results into Blender with the palette
edits already applied. It uses Blender's bundled Python and talks to the local
server over HTTP (default `http://127.0.0.1:8765`). The server and Blender run
on the same computer; no model weights or PyTorch are needed inside Blender.

### Install and open

1. Start CrummyMaterials (`run.cmd`) so the server is running.
2. In the web UI click **Blender add-on** in the header — or use
   `dist\crummy_materials_blender-<version>.zip` from this folder. That downloads
   the extension package (same as `/api/blender/addon.zip`).
3. In Blender 5.2 open **Edit → Preferences → Get Extensions** (or
   **Add-ons**), open the top-right menu and choose **Install from Disk**,
   select the ZIP and enable **CrummyMaterials** if it is not already enabled.
4. In the 3D Viewport press `N` and open the **CrummyMaterials** tab.

Add-on preferences (Edit → Preferences → Add-ons → CrummyMaterials) set the
**Server URL**, **Cache folder** (default:
`%LOCALAPPDATA%\CrummyMaterialsData\blender_cache`), material-loading defaults
(assign to selected object, mark as asset, pack supporting maps) and
material-graph defaults (AO multiply, normal strength, height usage, bump
strength/distance, displacement scale). Loaded maps and cutouts are cached in
that folder.

### Inside Blender

The add-on adds one **CrummyMaterials** tab in the 3D Viewport `N`-panel:

- **Server** — edit the server URL, click **Refresh Recent Jobs**, and see
  `Connected - CrummyMaterials <version>` or the connection error. The two lists
  below show the newest 6 entries from the server; Refresh reloads them.
- **Background Remover** — lists recent cutouts from `/api/bg/results` with
  filename, dimensions and `Nc palette` when a palette was applied. **Load**
  downloads the stored cutout PNG (palette edits already applied, stored alpha)
  into the cache, creates/reuses the image datablock `LS_BG_<result-id>_cutout`
  and imports an XZ image plane at the 3D cursor, proportioned to the cutout
  aspect, with an alpha-blended Principled material. **Reload** refreshes that
  same plane; different results keep their own image and material even when
  the source filename matches. Edge shift/feather are live preview controls in
  the web UI and are not stored per result, so loaded cutouts use the stored
  alpha with the applied palette.
- **Texture Generator** — lists recent completed jobs from `/api/jobs` with
  prompt, output size and one button per candidate (`Seed 0`, or
  `Seed 0 · 12c` when a palette is applied). Clicking a candidate fetches that
  job **fresh** from the server, so palette Apply/Reset edits made in the web
  UI are included even before pressing Refresh, downloads all maps to the cache
  and builds/refreshes a Principled BSDF material:
  - **Base Color** (sRGB) → optionally multiplied by **AO** → Principled
    **Base Color**
  - **Normal (OpenGL)** → **Normal Map** (tangent space, adjustable strength)
    → Principled **Normal**
  - **Roughness** and **Metallic** (Non-Color) → Principled inputs directly
  - **Height** (Non-Color) → **Bump** node (default, chained after the normal
    map) **or** Material Output **Displacement** **or** ignored, chosen in the
    add-on preferences; ORM is downloaded to the cache for export workflows but
    not wired into Principled
  - The material is assigned to the active object if **Assign material to
    selected object** is enabled, marked in the Asset Browser when **Mark
    materials as assets** is on, and carries custom properties for job id,
    candidate, seed, title, prompt, model and applied palette tag. **Pack
    supporting maps into .blend** packs Normal/Roughness/Metallic/Height/AO;
    Base Color stays linked to its cache file. A checkmark marks the loaded
    candidate; **Reload** re-downloads it after palette edits.
- **Threading** — HTTP calls and downloads run on daemon worker threads;
  finished results are dispatched to Blender's main thread by a persistent
  `bpy.app.timers` callback, and only main-thread callbacks touch `bpy.data`.
  Loading shows a `Loading material...` / `Loading cutout...` line without
  freezing Blender; errors appear in the panel.

Generation, palette reduction, edge refinement, background removal, model
downloads and saving files stay in the web UI. The add-on no longer contains
generation, palette editing or Background Remover controls.

### Build the add-on package

```powershell
.venv\Scripts\python.exe scripts\build_blender_addon.py   # dist\crummy_materials_blender-<version>.zip
.venv\Scripts\python.exe scripts\build_dist.py           # main ZIP, includes blender_addon/
```

`scripts/build_blender_addon.py` writes the standalone extension ZIP (manifest
and modules at the archive root) to `dist/`. The main distributable ZIP also
contains `blender_addon/`, and the app serves the same package dynamically at
`/api/blender/addon.zip`, so the **Blender add-on** header link always matches
the running app version.

## How it works

```
text prompt ──────────────┐
                          ├─ StableMaterials (tileable=True) ── 5 maps
reference image (CLIP) ───┤
+ optional text guidance ─┘
                                      │
                                      ├─ seam measurement
                                      ├─ normal convention detection
                                      ├─ AO from periodic height
                                      ├─ ORM packing
                                      └─ ZIP + manifest
```

StableMaterials is asked for `tileable=True`, which rolls convolutional features
late in denoising and pads the VAE decode. The app still measures the wrap seam
on every channel, because "tileable" is a model behavior, not a guarantee.

The reference-image path first crops/rectifies the chosen image to a square
PNG (256, 512 or 1024 px, default 512 × 512) and sends that crop as the
reference. Free transform computes a homography from the dragged quad to the
square and inverse-warps the source (bilinear sampling, 2 × 2 supersampling on
downscaled exports); Square mode keeps the axis-aligned crop. The rectified
image's StableMaterials CLIP image embedding guides the material's appearance;
it is **not** an img2img or ControlNet pass and does not preserve the
reference's layout. Without text guidance the reference replaces the text
prompt for positive conditioning.

With **Text guidance**, both the image and text condition the model:

- **Standard mode** runs each UNet step for three conditions — unconditional
  (negative prompt), reference image, and text — and combines their CFG
  directions weighted by the slider: `eps = eps_uncond + s * [(1-w)(eps_img -
  eps_uncond) + w(eps_txt - eps_uncond)]`. In tests this kept colors, material
  type and seams closer to the reference than a plain embedding mix; 25–40%
  text was the sweet spot, and the negative prompt still applies.
- **LCM mode** cannot use CFG (its UNet uses guidance-scale embeddings), so
  the two CLIP projections are blended directly: `(1-w) * image_emb + w *
  text_emb`. It is faster but less predictable; Standard mode is
  recommended when combining reference + text.

A higher text share steers the material, color and pattern more strongly away
from the reference, while 0% reproduces the image-only behaviour. In LCM mode
the negative prompt is ignored (LCM uses guidance-scale embedding instead of
classifier-free guidance); Standard mode uses it.

### Photo as base color (faithful mode)

Some references — grass and clover lawns, foliage, intricate photos — are too
detailed for a single CLIP embedding. **Photo as base color** skips the
diffusion model and builds the map set deterministically from the cropped
photo:

1. The square reference crop (resampled to 512 × 512) is made seamlessly
   tileable with a periodic + smooth decomposition (Moisan, 2011): the boundary
   jump is removed by subtracting a smooth correction, so texture detail is
   preserved without mirror blending or duplicated features at the edges.
2. Base Color is that seamless photo.
3. Height combines normalized luminance with periodic high-pass detail;
   Normal is derived from the height's periodic gradients (OpenGL +Y up);
   Roughness varies matte (0.35–0.98) from luminance/detail; Metallic is 0
   (non-metal). AO and ORM are derived as usual from height/roughness/metallic.
4. Other output sizes resample the 512 map set with the same wrap-aware
   Lanczos path (so >512 outputs upscale the 512 source rather than generating
   new detail).

This mode is deterministic, finishes in well under a second, ignores the
quality mode, seed, steps, guidance, text guidance and negative prompt, and
always produces one map set (candidate titled `Photo`). The quality mode/steps
controls stay visible but unused; Candidates is locked to 1 while this mode is
selected. It is ideal for fidelity-first textures like grass; it is not
suitable for metals or for adding new pattern variation.

### Palette reduction and dithering

Palette reduction is a **post-generation** step on an already generated
material, for both AI and Photo-as-base-color jobs (text jobs too). Palettes
may hold up to 256 colors and are supplied as a PNG (one pixel per color for
strips, or unique visible colors of a small swatch image) or a `.pal` file in
JASC-PAL text, GIMP palette text, or RIFF PAL binary format. When applied, the
normalized palette is saved as `palette.png` (an N × 1 RGB strip) in that
candidate's folder and ZIP. Every candidate keeps an untouched original Base
Color in a hidden `.source/T_Material_BaseColor.png` backup (excluded from the
ZIP), so palette edits and Reset always start from the generated image rather
than compounding quantization.

In the UI, loading a palette and moving **Pattern**, **Scale** or **Strength**
posts to a preview endpoint that processes the backup Base Color and returns
a PNG in a few tens of milliseconds (plus profile latency); the map inspector,
active candidate thumbnail and WebGL viewer update live with “live palette
preview” markers. Nothing on disk changes until **Apply to material**, which
rewrites the candidate's Base Color, recomputes its Base Color seam score,
writes `palette.png`, updates metadata/material.json/manifest and rebuilds the
ZIP. **Reset** (or `reset=true` on the API) copies the backup back, removes
`palette.png`/palette metadata and rebuilds the archive.

Reduction matches the generated pixels to the **two nearest palette colors in
CIELAB**. The pixel's projection between those two colors in linear RGB gives
a mix factor `t` (0 = nearest color, 1 = second color). An ordered threshold
map then selects the second color where `t * strength > threshold`; the
dithered region therefore averages toward the original color while every
output pixel is an exact palette entry. `strength = 0` or pattern `None` gives
plain nearest-color mapping.

Patterns: `bayer8` (8×8 Bayer), `bayer4` (4×4 Bayer), `dots` (8×8 clustered
halftone dots), `noise` (fixed 64×64 threshold noise), and `none`. `scale`
(1–16, UI 1–8) sets the approximate pixel size of a pattern cell; the pattern
grid repeats an integer number of times across the image so **dithering stays
tileable**. The chosen pattern phase minimizes the wrap-boundary contrast so
ordered patterns do not trip the seam score. Palette reduction is applied
only to Base Color; all other maps are untouched.

The model's raw normal maps matched the OpenGL (+Y up) convention in testing,
and the app also estimates the convention heuristically from the generated
height map. The preview always lights the OpenGL map; both
`T_Material_Normal_OpenGL.png` and `T_Material_Normal_DirectX.png` are exported
for every candidate.

## Outputs

Background Remover results are stored separately under `bg_outputs\<result-id>\`:

```
original.png               opaque RGB input at the original resolution
mask.png                   raw BiRefNet-V2 alpha mask (grayscale, original resolution)
thumb.png                  small cutout thumbnail for the history list
palette.png                normalized N × 1 palette strip (only when a palette is applied)
meta.json                  filename, dimensions, inference seconds, model, timestamp,
                           palette settings (or null) and thumbnail version
```

Edge refinement, cutout/mask renders and ZIP downloads are generated on demand
from `original.png`, `mask.png` and (if applied) `palette.png`, so they never
overwrite the stored original or raw mask. Palette previews use the same inputs
in memory and write nothing until **Apply to cutout** updates `meta.json`,
`palette.png` and `thumb.png`.

### Texture Generator outputs

Each PBR job creates `outputs\<job-id>\` containing:

```
request.json               submitted parameters
reference.png              the applied square reference crop (256/512/1024 px; reference jobs only)
manifest.json              job metadata for the UI/history
01_seed-<seed>\            one folder per candidate
  T_Material_BaseColor.png
  T_Material_Normal_OpenGL.png
  T_Material_Normal_DirectX.png
  T_Material_Height.png          16-bit PNG container
  T_Material_Height_8bit.png
  T_Material_Roughness.png
  T_Material_Metallic.png
  T_Material_AO.png              derived from height
  T_Material_ORM.png             R=AO, G=Roughness, B=Metallic
  palette.png                    normalized N × 1 palette strip (only when a palette is applied)
  material.json                  per-candidate metadata + seam stats + palette info
crummy-materials-<slug>-<job-id>.zip   everything above + MODEL_NOTICE.txt
```

Texture files are square at the selected output size. StableMaterials emits
8-bit height; the 16-bit PNG stores that height in a 16-bit container (8-bit
values scaled by 257) so game engines and DCC tools can import it as a 16-bit
map without banding changes. Derived AO and ORM are produced at the final
output size, with AO cavity radii scaled to match the resolution.

## Texture sizes

Choose the output size in the **Generation** panel. Each size is either a
native StableMaterials render or a wrap-aware Lanczos resample of one:

| Output | How it is made | Notes |
| --- | --- | --- |
| 64, 128, 256 | Rendered at 512, downscaled | Better seam behavior than a tiny native render |
| 512 | Native render | Training resolution; default and fastest |
| 768 | Native render, patched attention | More detail than 512 |
| 1024 | Native render, patched attention | Most native detail; heavier on VRAM |
| 1536, 2048 | Rendered at 1024, upscaled | Extra pixels for pipelines that expect a power-of-two size, not new generated detail |

Seam checks, normal convention detection, AO, ORM packing, manifests, exports,
and preview labels all use the selected output size. Resampling pads with a
3×3 wrapped copy and crops the center, so it does not introduce a new wrap
seam at the image border.

## Seam score

For each generated map (`basecolor`, `normal`, `height`, `roughness`,
`metallic`), the app compares the pixel difference across the wrap seam with the
difference between ordinary adjacent pixels, at full resolution and at a
reduced resolution (block-averaged 8×8):

- `good`: full-res ratio ≤ 1.25 and low-res ratio ≤ 1.35
- `check`: full-res ratio ≤ 1.8 and low-res ratio ≤ 2.0
- `bad`: anything higher

A score near 1.0 means the seam is statistically similar to the rest of the
image; below 1.0 means the seam is calmer than average. The score is
informational: the app does not hide or repair seams. On test generations the
model's `tileable=True` output scored ~0.7–1.25 across maps.

## API

- `GET /api/health` — model/GPU status, defaults (including `size`), supported
  `sizes`, busy flag, and `blender_addon` info (`version`, `url`, `filename`)
- `GET /api/blender/addon.zip` — downloads the Blender 5.2 extension ZIP
  (`crummy_materials_blender-<version>.zip`) built from `blender_addon/`
- `GET /api/jobs` — recent jobs (newest first)
- `POST /api/jobs` — multipart form: `prompt`, `negative_prompt`, `mode`
  (`lcm` or `standard`), `seed` (0–4294967295), `candidates` (1–8), `steps`
  (`1–12` for LCM, `10–60` for Standard, `0` or omitted for the default),
  `guidance` (1–20), `size` (`64`, `128`, `256`, `512`, `768`, `1024`, `1536`,
  or `2048`; default `512`), optional `reference` image file, optional
  `reference_mode` (`ai` default, or `faithful` for photo-as-base-color),
  optional `guide_prompt` (AI-mode text guidance, max 2000 chars; requires a
  reference), `guide_strength` (0–1 text share, default `0.35`). Palette
  reduction is not part of job creation. Returns `202` with the job.
  `faithful` requires a reference image, forces `candidates=1`, and clears
  prompt/guide fields. Per-candidate metadata records `reference_mode`,
  `guide_method` (`dual_cfg` or `embedding_blend`), `palette` (null until
  applied; then `colors`, `pattern`, `scale`, `strength`, `url`), and for
  faithful jobs `generator.method = "reference_faithful"`.
- `POST /api/jobs/{id}/candidates/{index}/palette-preview` — multipart
  `palette` (PNG/`.pal`; optional if the candidate already has a stored
  palette), `palette_pattern`, `palette_scale`, `palette_strength`; returns an
  `image/png` preview computed from the original Base Color backup without
  modifying files.
- `POST /api/jobs/{id}/candidates/{index}/palette` — same fields to apply the
  palette to the candidate (updates Base Color, seam score, metadata,
  material.json, manifest and ZIP and returns the updated job JSON), or
  `reset=true` to restore the original Base Color.
- `GET /api/jobs/{id}` — job status, phase, progress, and candidate metadata
- `GET /api/jobs/{id}/download` — ZIP of the completed job (rebuilt after
  palette edits)

Background Remover:

- `GET /api/bg/status` — BiRefNet-V2 download/load/inference status, device info,
  license metadata
- `POST /api/bg/model/download` — starts downloading BiRefNet-V2-DIS5K if
  missing (or loading it if already present) in a background thread; returns
  the status.
- `POST /api/bg/remove` — multipart `file` (PNG/JPG/WebP, max 256 MB); returns
  `201` with result metadata (`id`, `filename`, `width`, `height`, `seconds`,
  `created_at`, `urls`). Returns `409` if the model is not downloaded yet.
- `GET /api/bg/results` — recent results (newest first)
- `GET /api/bg/results/{id}` — result metadata
- `DELETE /api/bg/results/{id}` — delete a stored result
- `GET /api/bg/results/{id}/original` — stored opaque input PNG
- `GET /api/bg/results/{id}/thumb` — history thumbnail
- `GET /api/bg/results/{id}/cutout?erode=0&feather=0&dl=1` — rendered RGBA
  cutout PNG (`erode` -20…20, `feather` 0…20; `dl=1` adds an attachment
  filename). Includes the result's applied palette, if any. Omit `dl` for
  previews.
- `GET /api/bg/results/{id}/mask?erode=0&feather=0&dl=1` — rendered grayscale
  alpha mask PNG (never affected by palette reduction)
- `GET /api/bg/results/{id}/download?erode=0&feather=0` — ZIP with
  `<name>-nobg.png` and `<name>-mask.png` (plus `palette.png` when a palette is
  applied) using the current edge settings and applied palette
- `GET /api/bg/results/{id}/palette` — normalized `palette.png` strip of the
  applied palette (`404` if none is applied)
- `POST /api/bg/results/{id}/palette-preview` — multipart `palette` (PNG/`.pal`;
  optional if the result already has a stored palette), `palette_pattern`,
  `palette_scale`, `palette_strength`, plus optional `erode` / `feather`; returns
  an RGBA `image/png` preview computed from the stored original RGB + raw mask
  and current edge settings without modifying files. Alpha is preserved from
  edge refinement; only RGB is palette-reduced.
- `POST /api/bg/results/{id}/palette` — same palette fields to apply the palette
  to the result (writes `palette.png`, updates `meta.json`, thumbnail and ZIP
  contents and returns the updated result metadata), or `reset=true` to restore
  the original cutout colors and remove the applied palette.

## Tests

```powershell
.venv\Scripts\python.exe -m pytest -q
.venv\Scripts\python.exe scripts\smoke_generate.py --seed 0
```

`smoke_generate.py` generates one material straight to `outputs\smoke-...`
without the web server (useful to confirm the GPU/model setup). Pass
`--size 64` (or any supported size) to test a size.

`tests/test_blender_addon.py` covers the add-on package/zip structure, manifest
version matching, static syntax of every add-on module, the read-only HTTP
client (against a local stub server), retired generation/palette/BG operators
being absent and the reference-transparency helper. `tests/test_crop_editor.py`
checks the crop editor assets/wiring and runs the `perspective.js` homography
and warp tests with Node (skipped when Node is not installed). The add-on
target is Blender 5.2 (manifest `blender_version_min = "5.2.0"`); packaging can
be validated with Blender itself:

```powershell
& "C:\Program Files\Blender Foundation\Blender 5.2\blender.exe" --command extension validate --valid-tags="" dist\crummy_materials_blender-0.20.0.zip
```

## Notes and limitations

- StableMaterials is trained at 512×512. Native renders above that use the
  pipeline's patched-attention path. On the tested 12 GB RTX 3080 Ti, a native
  1536×1536 render did not complete, so 1536 and 2048 outputs are upscaled
  from a native 1024 render (extra pixels, not new detail), and 64/128/256 are
  downscaled from a native 512 render. Each candidate's manifest records
  `size`, `render_size`, `resampled`, and `resample_mode`.
- Downscaling to 64 px leaves little room for detail; the seam score can read
  `check` at that size even though the underlying 512 render is seamless.
- Pattern layout is controlled by prompt and seed. There is no ControlNet or
  height-map layout control. Reference images are CLIP-embedding conditioning,
  so they influence material family/color/motifs rather than copying pixel
  layout; text guidance adds a second semantic lever but does not make the
  output an image-to-image reconstruction. Use **Photo as base color** when
  the cropped photo itself must be preserved.
- **Photo as base color** treats the material as non-metal (Metallic = 0), has
  no seed variation, and derives height/normal/roughness heuristically from
  luminance; it is not a physically measured SVBRDF capture. Outputs above
  512 px upscale the 512 px derived set. Its periodic correction can slightly
  shift global lighting/color to close the tile seam.
- **Palette reduction** affects only Base Color and can be edited after
  generation, live, per candidate. Near-match colors are chosen in CIELAB and
  blending happens between each pixel's two nearest palette entries, so the
  palette itself controls how close the result can stay to the generated
  image; very small palettes posterize strongly by design. Live preview
  requests run on the CPU from the preserved original Base Color (tens of ms
  at 512 px, roughly half a second at 2048 px) and do not touch files until
  Apply. Original Base Color backups live in each candidate's hidden `.source`
  folder and are excluded from the ZIP.
- **Background Remover** uses BiRefNet-V2-DIS5K (MIT, with the DINOv3 backbone
  under the DINOv3 License; see `THIRD_PARTY_NOTICES.md`). It is automatic segmentation with no
  manual mask painting, and it flattens any input transparency onto white
  before inference. The output keeps the original RGB pixels under the mask
  without colour decontamination; erode/feather clean halos but do not
  reconstruct hidden detail. Palette reduction remaps only the opaque RGB
  colors of the cutout (alpha/transparency and edge refinement are preserved)
  and uses the same CIELAB nearest-two-colors + tileable ordered dithering
  engine as the Texture Generator; live previews reload the stored original/mask, so very
  large images take longer per preview update.
- **Reference crop (free transform)** — works on a copy of the source capped to
  2048 px on its long side, so editing stays responsive and exports of
  256/512/1024 px are sampled from at most 2048 px of source detail. Free
  transform only rectifies the plane chosen by the four corners; curved
  surfaces, lens distortion and objects sticking out of the plane are not
  un-warped. Quad corners must stay inside the image and the quad must remain
  convex with a minimum area; folded/tiny corners are rejected rather than
  producing garbage. Corner positions are remembered for the current session
  only (Adjust crop reopens them); the rectified PNG is what is uploaded.
- **Blender add-on** — targets Blender **5.2+** (extension manifest
  `blender_version_min = "5.2.0"`, GPL-3.0-or-later) and talks HTTP to a
  local-only server, so Blender must run on the same computer as CrummyMaterials.
  It is an extension package; do not install the `blender_addon/` folder as a
  legacy add-on. It only lists and loads the newest 6 recent Background
  Remover results and newest 6 completed Texture Generator jobs; generation,
  palette editing, edge refinement and background removal stay in the web UI.
  Palette Apply/Reset edits are picked up when loading a candidate or result,
  but a Refresh is needed to update the palette labels in the list. Loaded
  background cutouts use the stored alpha/palette result (edge shift/feather
  are not stored per result and load with default edges). Materials and
  cutout planes are created from worker-thread results after the operator
  returns, so Blender's Ctrl+Z may not undo them.
- The StableMaterials model is tagged OpenRAIL on Hugging Face. The weights of
  both models are downloaded, not bundled. Review the model cards and licenses
  before commercial use. See `THIRD_PARTY_NOTICES.md`.
- Ambient Occlusion is derived from the generated height map, not predicted by
  the model.
- Normal convention detection is heuristic; the preview uses the OpenGL map and
  both conventions are exported.
- The seam check is a statistical wrap-edge comparison, not a guarantee of
  visual seamlessness.
