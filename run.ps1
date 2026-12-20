param(
    [switch]$NoInstall
)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $MyInvocation.MyCommand.Path
$python = Join-Path $root ".venv\Scripts\python.exe"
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

function Test-Ready {
    if (-not (Test-Path -LiteralPath $python -PathType Leaf)) { return $false }
    foreach ($rel in $modelFiles) {
        $path = Join-Path $modelRoot $rel
        if (-not (Test-Path -LiteralPath $path -PathType Leaf)) { return $false }
        if ((Get-Item -LiteralPath $path).Length -le 0) { return $false }
    }
    return $true
}

if (-not (Test-Ready)) {
    if ($NoInstall) {
        throw "CrummyMaterials is not installed yet. Run run.cmd or .\run.ps1 without -NoInstall."
    }
    Write-Host "CrummyMaterials is not installed yet. Running first-time setup..." -ForegroundColor Cyan
    $ErrorActionPreference = "Continue"
    & powershell.exe -NoProfile -ExecutionPolicy Bypass -File (Join-Path $root "install.ps1")
    if ($LASTEXITCODE -ne 0) {
        throw "Installation failed. Double-click install.cmd or run .\install.ps1 to see the details."
    }
    $ErrorActionPreference = "Stop"
    if (-not (Test-Ready)) {
        throw "Setup finished but CrummyMaterials is still incomplete. Run install.cmd to see the details."
    }
    Write-Host ""
}

Set-Location -LiteralPath $root
Write-Host "Starting CrummyMaterials at http://127.0.0.1:8765 (Ctrl+C to stop)" -ForegroundColor Green
# uvicorn logs to stderr. In Windows PowerShell 5.1, redirected stderr becomes
# an error record and ErrorActionPreference=Stop would kill the server, so
# relax it for the long-running command.
$ErrorActionPreference = "Continue"
& $python -m uvicorn app.main:app --host 127.0.0.1 --port 8765
exit $LASTEXITCODE
