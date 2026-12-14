# Overnight M5.1 gate run (elevated terminal, no RunAs): regression, 64 MB budget fill, 60-minute soak.
#   powershell -ExecutionPolicy Bypass -File bench\overnight.ps1 [-SoakSeconds 3600] [-SkipRegression]
# Writes a step log to %TEMP%\spyglass-bench\overnight.log (steps and exit codes only) and the usual scrubbed
# summaries to bench\results\<date>\ (via bench.ps1). Run it with nothing else going on: the soak measures RAM.
param(
  [int]$SoakSeconds = 3600,
  [switch]$SkipRegression,
  [switch]$SkipFill,
  [switch]$SkipSoak
)
$ErrorActionPreference = 'Continue'
$repo    = Split-Path $PSScriptRoot -Parent
$scratch = Join-Path $env:TEMP 'spyglass-bench'
New-Item -ItemType Directory -Force $scratch | Out-Null
$log   = Join-Path $scratch 'overnight.log'
$cargo = Join-Path $env:USERPROFILE '.cargo\bin\cargo.exe'
function L($m){ ('{0} {1}' -f (Get-Date).ToString('HH:mm:ss'), $m) | Add-Content -Path $log -Encoding UTF8 }
Set-Content -Path $log -Value '' -Encoding UTF8

$id = [Security.Principal.WindowsIdentity]::GetCurrent()
if(-not (New-Object Security.Principal.WindowsPrincipal $id).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)){
  L 'ABORT: not elevated'; exit 2
}
Set-Location $repo
$bench = Join-Path $PSScriptRoot 'bench.ps1'

function Stop-Leaked { & logman stop Spyglass-Trace -ets 2>$null | Out-Null }

if(-not $SkipRegression){
  L 'regression: fmt'
  & $cargo fmt --check 2>&1 | Out-Null; L "fmt exit $LASTEXITCODE"
  L 'regression: clippy'
  & $cargo clippy --workspace --all-targets -q -- -D warnings 2>&1 | Select-Object -Last 20 | Add-Content $log; L "clippy exit $LASTEXITCODE"
  L 'regression: tests (3 runs, unit + e2e)'
  foreach($i in 1..3){
    $t = & $cargo test --workspace -q 2>&1 | Select-String -Pattern 'test result|FAILED|failed|panicked' | Select-Object -Last 12
    $t | ForEach-Object { L ("  [$i] " + $_.Line) }
  }
  L 'regression: admin live tests (--ignored, 1 thread; M0-M4 acceptance)'
  Stop-Leaked
  $t = & $cargo test --workspace -q --release -- --ignored --test-threads=1 2>&1 | Select-String -Pattern 'test result|FAILED|failed|panicked|^test .* \.\.\. ' | Select-Object -Last 40
  $t | ForEach-Object { L ('  ' + $_.Line) }
  Stop-Leaked
  L (& logman query -ets 2>&1 | Select-String Spyglass | ForEach-Object { 'LEAKED SESSION: ' + $_.Line } | Out-String)
}

& $cargo build --release -q 2>&1 | Out-Null; L "release build exit $LASTEXITCODE"

if(-not $SkipFill){
  L 'fill: 64 MB budget burst'
  & powershell -NoProfile -ExecutionPolicy Bypass -File $bench -Sections fill -FillReps 2 2>&1 | Out-Null
  L "fill exit $LASTEXITCODE"; Stop-Leaked; Start-Sleep -Seconds 30
}

if(-not $SkipSoak){
  L "soak: $SoakSeconds s, mem-log on"
  & powershell -NoProfile -ExecutionPolicy Bypass -File $bench -Sections soak -SoakSeconds $SoakSeconds -MemLog 2>&1 | Out-Null
  L "soak exit $LASTEXITCODE"; Stop-Leaked
}
L 'DONE'
