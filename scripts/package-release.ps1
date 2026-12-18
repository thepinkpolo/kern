# Package a prebuilt Kern binary for a Windows target triple.
#
# Usage:
#   .\scripts\package-release.ps1 -Target x86_64-pc-windows-msvc [-OutDir dist]
#
# Expects target\<target>\release\kern.exe. Writes
# <OutDir>\kern-<target>.zip and a matching .sha256 file.
param(
    [Parameter(Mandatory = $true)]
    [string]$Target,
    [string]$OutDir = "dist"
)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
$binary = Join-Path $root "target\$Target\release\kern.exe"
if (-not (Test-Path $binary)) {
    throw "Binary not found at $binary (build with: cargo build --release -p kern-cli --target $Target)"
}

if ([System.IO.Path]::IsPathRooted($OutDir)) {
    $out = $OutDir
} else {
    $out = Join-Path $root $OutDir
}
New-Item -ItemType Directory -Force -Path $out | Out-Null

$stage = Join-Path ([System.IO.Path]::GetTempPath()) ("kern-pkg-" + [Guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Force -Path $stage | Out-Null
try {
    Copy-Item $binary (Join-Path $stage "kern.exe")
    Copy-Item (Join-Path $root "LICENSE") (Join-Path $stage "LICENSE")
    Copy-Item (Join-Path $root "README.md") (Join-Path $stage "README.md")

    $name = "kern-$Target.zip"
    $archive = Join-Path $out $name
    if (Test-Path $archive) { Remove-Item -Force $archive }
    if (Test-Path "$archive.sha256") { Remove-Item -Force "$archive.sha256" }
    Compress-Archive -Path (Join-Path $stage "*") -DestinationPath $archive

    $digest = (Get-FileHash -Algorithm SHA256 $archive).Hash.ToLowerInvariant()
    [System.IO.File]::WriteAllText("$archive.sha256", "$digest  $name`n", (New-Object System.Text.UTF8Encoding($false)))
    Write-Host "Packaged $archive ($digest)"
} finally {
    Remove-Item -Recurse -Force $stage -ErrorAction SilentlyContinue
}
