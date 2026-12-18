# Install the Kern CLI on Windows without requiring Rust (prebuilt release zip).
#
# Usage:
#   irm https://raw.githubusercontent.com/thepinkpolo/kern/main/scripts/install.ps1 | iex
#   .\scripts\install.ps1 [-InstallDir <dir>] [-Version latest|vX.Y.Z] [-BaseUrl <url>]
#   .\scripts\install.ps1 -FromSource [-NoBuild] [-InstallDir <dir>]
#   .\scripts\install.ps1 -Uninstall [-InstallDir <dir>]
#
# Default downloads the checksum-verified kern.exe for Windows x86_64 from
# GitHub Releases. -FromSource builds from a repository checkout and requires
# Rust/Cargo. Project data lives in <project>\.kern and is managed by
# `kern init` / `kern uninstall`, never by this script.
param(
    [string]$InstallDir = (Join-Path $env:USERPROFILE ".local\bin"),
    [string]$Version = "latest",
    [string]$BaseUrl = "",
    [switch]$FromSource,
    [switch]$NoBuild,
    [switch]$Uninstall
)

$ErrorActionPreference = "Stop"
$target = Join-Path $InstallDir "kern.exe"

if ($Uninstall) {
    if (Test-Path $target) {
        Remove-Item -Force $target
        Write-Host "Removed $target"
    } else {
        Write-Host "Nothing to remove at $target"
    }
    Write-Host "Note: project data lives in <project>\.kern; run 'kern uninstall' inside a project to remove it."
    exit 0
}

if ($FromSource) {
    if (-not $PSScriptRoot) {
        throw "-FromSource must be run from a repository checkout (.\scripts\install.ps1 -FromSource)"
    }
    $repoRoot = Split-Path -Parent $PSScriptRoot
    if (-not (Test-Path (Join-Path $repoRoot "Cargo.toml"))) {
        throw "-FromSource must be run from a repository checkout"
    }
    if (-not $NoBuild) {
        Write-Host "Building Kern from source (requires Rust)..."
        Push-Location $repoRoot
        try {
            cargo build --release -p kern-cli
            if ($LASTEXITCODE -ne 0) { throw "cargo build failed with exit code $LASTEXITCODE" }
        } finally {
            Pop-Location
        }
    }
    $source = Join-Path $repoRoot "target\release\kern.exe"
    if (-not (Test-Path $source)) {
        throw "Binary not found at $source (run without -NoBuild)"
    }
    New-Item -ItemType Directory -Force -Path $InstallDir | Out-Null
    Copy-Item -Force $source $target
    Write-Host "Installed Kern to $target"
} else {
    $arch = $env:PROCESSOR_ARCHITECTURE
    try {
        $arch = [System.Runtime.InteropServices.RuntimeInformation]::OSArchitecture.ToString()
    } catch { }
    if ($arch -notin @("X64", "AMD64")) {
        throw "No prebuilt Windows binary for architecture $arch yet. Build from source with -FromSource in a repository checkout."
    }
    $targetTriple = "x86_64-pc-windows-msvc"
    $assetName = "kern-$targetTriple.zip"

    if (-not $BaseUrl) {
        if ($Version -eq "latest") {
            $BaseUrl = "https://github.com/thepinkpolo/kern/releases/latest/download"
        } else {
            $BaseUrl = "https://github.com/thepinkpolo/kern/releases/download/$Version"
        }
    }
    $BaseUrl = $BaseUrl.TrimEnd("/")

    $tmp = Join-Path ([System.IO.Path]::GetTempPath()) ("kern-install-" + [Guid]::NewGuid().ToString("N"))
    New-Item -ItemType Directory -Force -Path $tmp | Out-Null
    try {
        $archive = Join-Path $tmp $assetName
        $checksumFile = Join-Path $tmp "$assetName.sha256"
        Write-Host "Downloading $assetName ($Version)..."
        try {
            [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
        } catch { }
        Invoke-WebRequest -UseBasicParsing -Uri "$BaseUrl/$assetName" -OutFile $archive
        Invoke-WebRequest -UseBasicParsing -Uri "$BaseUrl/$assetName.sha256" -OutFile $checksumFile
        $checksumText = [System.IO.File]::ReadAllText($checksumFile)
        $expected = ($checksumText -split '\s+')[0].ToLowerInvariant()
        if (-not $expected -or $expected.Length -ne 64) {
            throw "Checksum file $assetName.sha256 is empty or malformed"
        }
        $actual = (Get-FileHash -Algorithm SHA256 $archive).Hash.ToLowerInvariant()
        if ($actual -ne $expected) {
            throw "Checksum mismatch for $assetName (expected $expected, got $actual)"
        }
        $unpack = Join-Path $tmp "unpack"
        Expand-Archive -Path $archive -DestinationPath $unpack -Force
        $extracted = Join-Path $unpack "kern.exe"
        if (-not (Test-Path $extracted)) {
            throw "Archive $assetName did not contain kern.exe"
        }
        New-Item -ItemType Directory -Force -Path $InstallDir | Out-Null
        Copy-Item -Force $extracted $target
        Write-Host "Installed Kern to $target"
    } finally {
        Remove-Item -Recurse -Force $tmp -ErrorAction SilentlyContinue
    }
}

$userPath = [Environment]::GetEnvironmentVariable("Path", "User")
if (-not ($userPath -split ';' | Where-Object { $_ -eq $InstallDir })) {
    Write-Host "Note: $InstallDir is not on your user PATH. Add it to use 'kern' directly."
}
& $target --version
