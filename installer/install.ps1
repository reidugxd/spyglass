#requires -Version 5.1
<#
Installs (or with -Uninstall removes) Spyglass for all users. Run from the unpacked zip in an
Administrator PowerShell.

The program is run elevated, so it goes into Program Files: in a folder the user can write to, any
program of theirs could replace it and get administrator rights at the next start.

The parameters exist so the script can be tried into scratch folders without admin rights.
#>
param(
    [string]$Destination = (Join-Path $env:ProgramFiles 'Spyglass'),
    [string]$StartMenu = (Join-Path $env:ProgramData 'Microsoft\Windows\Start Menu\Programs'),
    [string]$UninstallKey = 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\Spyglass',
    [switch]$Uninstall
)
$ErrorActionPreference = 'Stop'
# Only these are ever copied or deleted: -Destination may hold other things.
$files = 'spyglass.exe', 'spyglass-gui.exe', 'README.md', 'install.ps1'
$shortcut = Join-Path $StartMenu 'Spyglass.lnk'

if ($Uninstall) {
    # "Installed apps" runs the uninstall command with a normal token: ask for an administrator one.
    $me = [Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()
    if ($UninstallKey -like 'HKLM:*' -and -not $me.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
        $again = "-NoProfile -ExecutionPolicy Bypass -File `"$PSCommandPath`" -Uninstall " +
            "-Destination `"$Destination`" -StartMenu `"$StartMenu`""
        Start-Process powershell -Verb RunAs -ArgumentList $again
        return
    }
    foreach ($f in $files) {
        $p = Join-Path $Destination $f
        if (Test-Path -LiteralPath $p) { Remove-Item -LiteralPath $p }
    }
    if ((Test-Path -LiteralPath $Destination) -and -not (Get-ChildItem -LiteralPath $Destination -Force)) {
        Remove-Item -LiteralPath $Destination
    }
    if (Test-Path -LiteralPath $shortcut) { Remove-Item -LiteralPath $shortcut }
    if (Test-Path -LiteralPath $UninstallKey) { Remove-Item -LiteralPath $UninstallKey }
    Write-Host 'Spyglass removed. Your settings in %APPDATA%\Spyglass were kept.'
    return
}

foreach ($f in $files) {
    if (-not (Test-Path -LiteralPath (Join-Path $PSScriptRoot $f))) { throw "missing from the package: $f" }
}
New-Item -ItemType Directory -Force $Destination | Out-Null
foreach ($f in $files) {
    Copy-Item -LiteralPath (Join-Path $PSScriptRoot $f) -Destination $Destination -Force
}
$link = (New-Object -ComObject WScript.Shell).CreateShortcut($shortcut)
$link.TargetPath = Join-Path $Destination 'spyglass-gui.exe'
$link.Save()

$script = Join-Path $Destination 'install.ps1'
$remove = "powershell -NoProfile -ExecutionPolicy Bypass -File `"$script`" -Uninstall -Destination `"$Destination`""
New-Item -Path $UninstallKey -Force | Out-Null
$entry = @{
    DisplayName     = 'Spyglass'
    DisplayIcon     = $link.TargetPath
    InstallLocation = $Destination
    UninstallString = $remove
}
foreach ($k in $entry.Keys) { Set-ItemProperty -LiteralPath $UninstallKey -Name $k -Value $entry[$k] }
Write-Host "Spyglass installed in $Destination (Start menu: Spyglass)."
