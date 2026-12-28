#requires -Version 5.1
# Builds the release binaries, packs them into dist\spyglass-<version>-x64.zip (portable, with install.ps1),
# builds dist\spyglass-<version>-setup-x64.exe (Inno Setup) and writes dist\SHA256SUMS.txt.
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
    $out = @($zip)

    # The setup wizard, when Inno Setup 6 is installed (winget install JRSoftware.InnoSetup).
    $iscc = @((Get-Command ISCC.exe -ErrorAction SilentlyContinue).Source,
        "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe", "$env:ProgramFiles\Inno Setup 6\ISCC.exe") |
        Where-Object { $_ -and (Test-Path $_) } | Select-Object -First 1
    if ($iscc) {
        & $iscc /Q "/DAppVersion=$version" (Join-Path $root 'installer\spyglass.iss')
        if ($LASTEXITCODE -ne 0) { throw 'ISCC failed' }
        $setup = Join-Path $root "dist\spyglass-$version-setup-x64.exe"
        Write-Host "$setup ($([math]::Round((Get-Item $setup).Length / 1MB, 1)) MB)"
        $out += $setup
    } else {
        Write-Warning 'Inno Setup 6 not found: no setup wizard built (winget install JRSoftware.InnoSetup)'
    }
    $sums = $out | ForEach-Object { "$((Get-FileHash $_ -Algorithm SHA256).Hash.ToLower())  $(Split-Path $_ -Leaf)" }
    Set-Content -Path (Join-Path $root 'dist\SHA256SUMS.txt') -Value $sums -Encoding ASCII
}
finally { Pop-Location }
