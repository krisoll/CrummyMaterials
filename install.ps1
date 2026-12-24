param(
    [switch]$SkipModel,
    [switch]$ForceDeps
)

$ErrorActionPreference = "Continue"
$root = Split-Path -Parent $MyInvocation.MyCommand.Path
Set-Location -LiteralPath $root

$python = Join-Path $root ".venv\Scripts\python.exe"
$venvDir = Join-Path $root ".venv"
if ($env:CRUMMY_MODEL_DIR) { $modelRoot = $env:CRUMMY_MODEL_DIR } else { $modelRoot = Join-Path $root "models\StableMaterials" }

$modelFiles = @(
    "model_index.json",
    "pipeline.py",
    "text_encoder\model.safetensors",
    "unet\diffusion_pytorch_model.safetensors",
    "unet_lcm\diffusion_pytorch_model.safetensors",
    "vae\diffusion_pytorch_model.safetensors",
    "vision_encoder\model.safetensors"
)

function Test-ModelReady {
    foreach ($rel in $modelFiles) {
        $path = Join-Path $modelRoot $rel
        if (-not (Test-Path -LiteralPath $path -PathType Leaf)) { return $false }
        if ((Get-Item -LiteralPath $path).Length -le 0) { return $false }
    }
    return $true
}

function Fail([string]$Message) {
    Write-Host ""
    Write-Host "ERROR: $Message" -ForegroundColor Red
    exit 1
}

Write-Host "CrummyMaterials setup ($root)" -ForegroundColor Cyan

# 1. Virtual environment ------------------------------------------------------
if (-not (Test-Path -LiteralPath $python -PathType Leaf)) {
    Write-Host "==> Creating Python 3.10 virtual environment (.venv)" -ForegroundColor Cyan
    $uv = Get-Command uv -ErrorAction SilentlyContinue
    $created = $false

    if ($uv) {
        & $uv.Source venv --python 3.10 $venvDir
        if ($LASTEXITCODE -eq 0 -and (Test-Path -LiteralPath $python -PathType Leaf)) {
            $created = $true
        } else {
            Write-Host "uv could not create the environment; trying a system Python 3.10..." -ForegroundColor Yellow
            if (Test-Path -LiteralPath $venvDir) { Remove-Item -LiteralPath $venvDir -Recurse -Force -ErrorAction SilentlyContinue }
        }
    }

    if (-not $created) {
        $py = Get-Command py -ErrorAction SilentlyContinue
        if ($py) {
            & py -3.10 -m venv $venvDir
            if ($LASTEXITCODE -eq 0 -and (Test-Path -LiteralPath $python -PathType Leaf)) { $created = $true }
        }
    }

    if (-not $created) {
        $pythonCmd = Get-Command python -ErrorAction SilentlyContinue
        if ($pythonCmd) {
            & $pythonCmd.Source -c "import sys; raise SystemExit(0 if sys.version_info[:2] == (3, 10) else 1)" 2>$null
            if ($LASTEXITCODE -eq 0) {
                if (Test-Path -LiteralPath $venvDir) { Remove-Item -LiteralPath $venvDir -Recurse -Force -ErrorAction SilentlyContinue }
                & $pythonCmd.Source -m venv $venvDir
                if ($LASTEXITCODE -eq 0 -and (Test-Path -LiteralPath $python -PathType Leaf)) { $created = $true }
            }
        }
    }

    if (-not $created) {
        Fail "Could not create a Python 3.10 virtual environment. Install Python 3.10 (https://www.python.org/downloads/) or uv (https://docs.astral.sh/uv/), then run setup again."
    }
}

# 2. Python dependencies ------------------------------------------------------
$depsOk = $false
if (-not $ForceDeps) {
    & $python -c "import torch, torchvision, diffusers, transformers, accelerate, huggingface_hub, safetensors, timm, kornia, numpy, PIL, fastapi, uvicorn, multipart, pytest" 2>$null
    if ($LASTEXITCODE -eq 0) { $depsOk = $true }
}

if (-not $depsOk) {
    $uv = Get-Command uv -ErrorAction SilentlyContinue
    if ($uv) {
        Write-Host "==> Installing PyTorch 2.5.1 (CUDA 12.4 wheels)" -ForegroundColor Cyan
        & $uv.Source pip install --python $python "torch==2.5.1" "torchvision==0.20.1" --index-url https://download.pytorch.org/whl/cu124
        if ($LASTEXITCODE -ne 0) { Fail "PyTorch installation failed." }

        Write-Host "==> Installing Python requirements" -ForegroundColor Cyan
        & $uv.Source pip install --python $python -r (Join-Path $root "requirements.txt")
        if ($LASTEXITCODE -ne 0) { Fail "Dependency installation failed." }
    } else {
        Write-Host "==> Installing pip, PyTorch 2.5.1 (CUDA 12.4 wheels) and requirements with pip" -ForegroundColor Cyan
        & $python -m ensurepip --upgrade
        & $python -m pip install "torch==2.5.1" "torchvision==0.20.1" --index-url https://download.pytorch.org/whl/cu124
        if ($LASTEXITCODE -ne 0) { Fail "PyTorch installation failed." }

        & $python -m pip install -r (Join-Path $root "requirements.txt")
        if ($LASTEXITCODE -ne 0) { Fail "Dependency installation failed." }
    }

    & $python -c "import torch, torchvision, diffusers, transformers, accelerate, huggingface_hub, safetensors, timm, kornia, numpy, PIL, fastapi, uvicorn, multipart, pytest" 2>$null
    if ($LASTEXITCODE -ne 0) { Fail "Dependencies were installed but could not be imported." }
} else {
    Write-Host "==> Python environment already installed"
}

# 2b. Isolated BiRefNet-V2 helper dependencies (newer transformers/timm stack) --
$bgDepsDir = Join-Path $venvDir "bg-v2-deps"
if ($ForceDeps -or -not (Test-Path -LiteralPath (Join-Path $bgDepsDir "transformers") -PathType Container)) {
    Write-Host "==> Installing BiRefNet-V2 background remover dependencies" -ForegroundColor Cyan
    if (Test-Path -LiteralPath $bgDepsDir) { Remove-Item -LiteralPath $bgDepsDir -Recurse -Force }
    $bgReq = Join-Path $root "requirements-bg-v2.txt"
    $uv = Get-Command uv -ErrorAction SilentlyContinue
    if ($uv) {
        & $uv.Source pip install --python $python --target $bgDepsDir --no-deps -r $bgReq
    } else {
        & $python -m ensurepip --upgrade | Out-Null
        & $python -m pip install --target $bgDepsDir --no-deps -r $bgReq
    }
    if ($LASTEXITCODE -ne 0) { Fail "BiRefNet-V2 dependency installation failed." }
}

# 3. Model weights (downloaded, not bundled) ----------------------------------
if (-not (Test-ModelReady)) {
    if ($SkipModel) {
        Write-Host "==> Model download skipped (-SkipModel)" -ForegroundColor Yellow
    } else {
        Write-Host "==> Downloading StableMaterials snapshot (~8.3 GB, one time; resumable)" -ForegroundColor Cyan
        Write-Host "    Source: https://huggingface.co/gvecchio/StableMaterials"
        & $python (Join-Path $root "scripts\download_model.py")
        if ($LASTEXITCODE -ne 0) {
            Fail "Model download failed. Check your internet connection, then run setup again to resume."
        }
        if (-not (Test-ModelReady)) {
            Fail "Model download finished but the expected StableMaterials weight files are missing."
        }
    }
} else {
    Write-Host "==> StableMaterials snapshot already downloaded"
}

# 4. Background Remover model (full BiRefNet-V2-DIS5K, MIT + DINOv3) ----------
if ($env:CRUMMY_BG_MODEL_DIR) { $bgModelDir = $env:CRUMMY_BG_MODEL_DIR } else { $bgModelDir = Join-Path $root "models\bg-removal\BiRefNet-V2-DIS5K" }
$bgModelFiles = @(
    "config.json",
    "modeling_birefnet_v2.py",
    "blocks_birefnet_v2.py",
    "configuration_birefnet_v2.py",
    "preprocessor_config.json",
    "model.safetensors"
)
$bgReady = $true
foreach ($rel in $bgModelFiles) {
    $path = Join-Path $bgModelDir $rel
    if (-not (Test-Path -LiteralPath $path -PathType Leaf)) { $bgReady = $false; break }
    if ((Get-Item -LiteralPath $path).Length -le 0) { $bgReady = $false; break }
}
if (-not $bgReady) {
    if ($SkipModel) {
        Write-Host "==> Background Remover model download skipped (-SkipModel)" -ForegroundColor Yellow
    } else {
        Write-Host "==> Downloading BiRefNet-V2-DIS5K background remover model (~596 MB, MIT + DINOv3 License)" -ForegroundColor Cyan
        & $python (Join-Path $root "scripts\download_bg_model.py")
        if ($LASTEXITCODE -ne 0) {
            Write-Host "Background Remover model download failed (optional). CrummyMaterials is installed; use the Download model button in the Background Remover tab later." -ForegroundColor Yellow
        }
    }
} else {
    Write-Host "==> BiRefNet-V2-DIS5K background remover model already downloaded"
}

Write-Host ""
if ($SkipModel -and -not (Test-ModelReady)) {
    Write-Host "CrummyMaterials environment is ready; the model will download on first run." -ForegroundColor Green
} else {
    Write-Host "CrummyMaterials is installed." -ForegroundColor Green
}
Write-Host "Start it with run.cmd (double-click) or .\run.ps1"
exit 0
