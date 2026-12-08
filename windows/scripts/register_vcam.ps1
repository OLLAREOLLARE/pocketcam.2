# Requires Administrator privileges (elevated PowerShell)
$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
$dllSrc = Join-Path $root "target\release\pocketcam_vcam.dll"
if (-not (Test-Path $dllSrc)) {
    $dllSrc = Join-Path $root "target\debug\pocketcam_vcam.dll"
}
if (-not (Test-Path $dllSrc)) {
    throw "pocketcam_vcam.dll not found. Run scripts\build.ps1 first."
}

$installDir = "C:\ProgramData\PocketCam"
New-Item -ItemType Directory -Force -Path $installDir | Out-Null
$dllDst = Join-Path $installDir "pocketcam_vcam.dll"
Copy-Item -Force -LiteralPath $dllSrc -Destination $dllDst
icacls $installDir /grant "*S-1-1-0:(OI)(CI)RX" /T | Out-Null
& regsvr32.exe /s $dllDst
Write-Host "Registered PocketCam Virtual Camera COM DLL at $dllDst" -ForegroundColor Green
