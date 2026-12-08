$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
Push-Location $root
try {
    cargo build --release --workspace
    Write-Host ""
    Write-Host "Build complete:" -ForegroundColor Green
    Write-Host "  App: $root\target\release\pocketcam-app.exe"
    Write-Host "  DLL: $root\target\release\pocketcam_vcam.dll"
} finally {
    Pop-Location
}
