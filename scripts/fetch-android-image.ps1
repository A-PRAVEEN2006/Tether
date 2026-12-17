<#
.SYNOPSIS
Creates a blank QCOW2 disk image for the default Tether VM profile (Milestone 1).
To boot Android-x86_64 / BlissOS, pass -IsoUrl or -IsoPath to attach an installer ISO.
#>
param(
    [string]$ProfileDir = "$PSScriptRoot\..\data\profiles\default",
    [string]$DiskSize = "32G"
)

$ErrorActionPreference = "Stop"
New-Item -ItemType Directory -Force -Path $ProfileDir | Out-Null

$qemuImg = "C:\Program Files\qemu\qemu-img.exe"
if (-not (Test-Path $qemuImg)) {
    throw "qemu-img.exe not found at $qemuImg. Install QEMU first."
}

$diskPath = Join-Path $ProfileDir "android.qcow2"
if (-not (Test-Path $diskPath)) {
    & $qemuImg create -f qcow2 $diskPath $DiskSize
    Write-Host "Created QCOW2 disk at $diskPath ($DiskSize)" -ForegroundColor Green
} else {
    Write-Host "Disk already exists at $diskPath" -ForegroundColor Yellow
}
