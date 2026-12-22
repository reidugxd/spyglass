#requires -Version 5.1
# Builds the release binaries and packs them with the installer into dist\spyglass-<version>-x64.zip.
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot
Push-Location $root
try {
    cargo build --release -q -p tracer-cli -p tracer-gui
    if ($LASTEXITCODE -ne 0) { throw 'cargo build failed' }
    $version = (cargo metadata --no-deps --format-version 1 | ConvertFrom-Json).packages |
        Where-Object name -EQ 'tracer-cli' | Select-Object -ExpandProperty version
    $stage = Join-Path $root 'dist\stage'
    New-Item -ItemType Directory -Force $stage | Out-Null
    Copy-Item 'target\release\spyglass.exe', 'target\release\spyglass-gui.exe', 'README.md', 'installer\install.ps1' $stage -Force
    $zip = Join-Path $root "dist\spyglass-$version-x64.zip"
    Compress-Archive -Path "$stage\*" -DestinationPath $zip -Force
    Write-Host "$zip ($([math]::Round((Get-Item $zip).Length / 1MB, 1)) MB)"
}
finally { Pop-Location }
