# Requires Administrator privileges (elevated PowerShell)
$ErrorActionPreference = "Stop"
$dllDst = "C:\ProgramData\PocketCam\pocketcam_vcam.dll"
if (Test-Path $dllDst) {
    & regsvr32.exe /u /s $dllDst
    Remove-Item -Force $dllDst
}
Write-Host "Unregistered PocketCam Virtual Camera." -ForegroundColor Yellow
