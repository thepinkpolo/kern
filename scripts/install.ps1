# Build and install the KERNEL binary on Windows.
#
# Usage:
#   .\scripts\install.ps1 [-InstallDir <dir>] [-NoBuild] [-Uninstall]
#
# Defaults to %USERPROFILE%\.local\bin. This script only manages the `kernel`
# executable; project data is created by `kernel init` inside each project.
param(
    [string]$InstallDir = (Join-Path $env:USERPROFILE ".local\bin"),
    [switch]$NoBuild,
    [switch]$Uninstall
)

$ErrorActionPreference = "Stop"
$target = Join-Path $InstallDir "kernel.exe"

if ($Uninstall) {
    if (Test-Path $target) {
        Remove-Item -Force $target
        Write-Host "Removed $target"
    } else {
        Write-Host "Nothing to remove at $target"
    }
    Write-Host "Note: project data lives in <project>\.kernel; run 'kernel uninstall' inside a project to remove it."
    exit 0
}

$repoRoot = Split-Path -Parent $PSScriptRoot
if (-not $NoBuild) {
    Write-Host "Building KERNEL (release)..."
    Push-Location $repoRoot
    try {
        cargo build --release -p kernel-cli
        if ($LASTEXITCODE -ne 0) { throw "cargo build failed with exit code $LASTEXITCODE" }
    } finally {
        Pop-Location
    }
}

$source = Join-Path $repoRoot "target\release\kernel.exe"
if (-not (Test-Path $source)) {
    throw "Binary not found at $source (run without -NoBuild)"
}

New-Item -ItemType Directory -Force -Path $InstallDir | Out-Null
Copy-Item -Force $source $target
Write-Host "Installed KERNEL to $target"

$userPath = [Environment]::GetEnvironmentVariable("Path", "User")
if (-not ($userPath -split ';' | Where-Object { $_ -eq $InstallDir })) {
    Write-Host "Note: $InstallDir is not on your user PATH. Add it to use 'kernel' directly."
}
& $target --version
