<#
.SYNOPSIS
Checks Windows Hypervisor Platform (WHPX), QEMU, Rust, and ADB prerequisites for Tether Milestone 1.
#>
$ErrorActionPreference = "Continue"

Write-Host "=== Tether Environment Check ===" -ForegroundColor Cyan

# 1. Check WHPX optional feature (may require elevation to query or enable)
try {
    $whpx = Get-WindowsOptionalFeature -Online -FeatureName HypervisorPlatform -ErrorAction Stop
    Write-Host "HypervisorPlatform: $($whpx.State)"
} catch {
    Write-Host "HypervisorPlatform: (Run elevated PowerShell to query/enable via Enable-WindowsOptionalFeature -Online -FeatureName HypervisorPlatform)" -ForegroundColor Yellow
}

# 2. Check QEMU
$qemu = @(
    "C:\Program Files\qemu\qemu-system-x86_64.exe",
    "$PSScriptRoot\..\deps\qemu\qemu-system-x86_64.exe"
) | Where-Object { Test-Path $_ } | Select-Object -First 1
if ($qemu) { Write-Host "[OK] QEMU: $qemu" -ForegroundColor Green } else { Write-Host "[MISSING] QEMU" -ForegroundColor Red }

# 3. Check ADB
$adb = @(
    "$env:LOCALAPPDATA\Android\Sdk\platform-tools\adb.exe",
    "$PSScriptRoot\..\deps\platform-tools\adb.exe"
) | Where-Object { Test-Path $_ } | Select-Object -First 1
if ($adb) { Write-Host "[OK] ADB: $adb" -ForegroundColor Green } else { Write-Host "[MISSING] ADB" -ForegroundColor Red }

# 4. Check Cargo
$cargo = @(
    "$env:USERPROFILE\.cargo\bin\cargo.exe"
) | Where-Object { Test-Path $_ } | Select-Object -First 1
if ($cargo) { Write-Host "[OK] Cargo: $cargo" -ForegroundColor Green } else { Write-Host "[MISSING] Cargo" -ForegroundColor Red }
