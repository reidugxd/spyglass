<#
  M7 GUI measurements (release build). Scenarios run `spyglass-gui` with `--bench-log`, then the
  per-second lines are summarised (medians over seconds 6..end; the first seconds are warm-up).
    powershell -ExecutionPolicy Bypass -File bench\gui-bench.ps1 [-Sections startup,idle,feed,real] [-Secs 25]
  `real` needs an elevated shell (it starts a real capture with --autostart). Raw logs stay in
  %TEMP%\spyglass-bench-gui and are deleted; only the scrubbed summary is written to
  bench\results\<date>\summary-gui.md.
#>
param([string[]]$Sections = @('startup','idle','feed'), [int]$Secs = 25, [string]$Exe = "$PSScriptRoot\..\target\release\spyglass-gui.exe")
$ErrorActionPreference = 'Stop'
$Sections = @($Sections | ForEach-Object { $_ -split ',' } | Where-Object { $_ })
$Exe = (Resolve-Path $Exe).Path
$scratch = Join-Path $env:TEMP 'spyglass-bench-gui'; New-Item -ItemType Directory -Force $scratch | Out-Null
$date = Get-Date -Format 'yyyy-MM-dd'; $out = Join-Path $PSScriptRoot "results\$date"; New-Item -ItemType Directory -Force $out | Out-Null
$md = Join-Path $out 'summary-gui.md'
$commit = (git -C "$PSScriptRoot\.." rev-parse --short HEAD)
function M($s){ Add-Content -Path $md -Value $s -Encoding utf8; Write-Host $s }
if(-not (Test-Path $md)){ Set-Content $md "# GUI benchmark run $date`n`n- machine: $((Get-CimInstance Win32_Processor).Name), $((Get-CimInstance Win32_ComputerSystem).TotalPhysicalMemory/1GB -as [int]) GB RAM, $((Get-CimInstance Win32_OperatingSystem).Caption) build $((Get-CimInstance Win32_OperatingSystem).BuildNumber)`n- spyglass-gui: commit $commit, release build, $([math]::Round((Get-Item $Exe).Length/1MB,1)) MB`n- command: ``powershell -ExecutionPolicy Bypass -File bench\gui-bench.ps1``; Windows Defender and other software were running as usual.`n" -Encoding utf8 }
function Med($a){ $s = @($a | Sort-Object); if($s.Count -eq 0){ return $null }; $s[[int][math]::Floor(($s.Count-1)/2)] }
function Run-Gui([string]$name,[string[]]$guiArgs,[int]$secs,[switch]$killAfter){
  $log = Join-Path $scratch "$name.jsonl"; Remove-Item $log -ErrorAction SilentlyContinue
  $p = Start-Process -FilePath $Exe -ArgumentList (@('--bench-log',$log,'--quit-after',"$secs") + $guiArgs) -PassThru
  # A minimized window never redraws, so it cannot close itself: those scenarios (no capture) are ended by the script.
  if($killAfter){ Start-Sleep -Seconds $secs; $p.Kill(); $p.WaitForExit() }
  elseif(-not $p.WaitForExit(($secs + 30) * 1000)){ $p.Kill(); throw "$name did not exit" }
  $lines = Get-Content $log | ForEach-Object { $_ | ConvertFrom-Json }
  Remove-Item $log
  return $lines
}
function Ms($lines,$t,$f='since_main_ms'){ ($lines | Where-Object t -eq $t | Select-Object -First 1).$f }
if($Sections -contains 'startup'){
  M "## Startup (10 runs each; `since_process` counts from process creation, loader included; `since_main` from the first line of main)"
  M "| scenario | first frame submitted, since process (median / p95-ish max) | since main (median) | first event, since main (median) |"; M "|---|---|---|---|"
  foreach($sc in @(@{n='no feed (window only)';a=@()}, @{n='--synthetic 10000';a=@('--synthetic','10000')})){
    $fp=@();$fm=@();$fe=@()
    1..10 | ForEach-Object { $l = Run-Gui 'startup' ($sc.a) 3; $fp += Ms $l 'first_frame' 'since_process_ms'; $fm += Ms $l 'first_frame'; $e = Ms $l 'first_event'; if($e){ $fe += $e } }
    $fe2 = if($fe.Count){ ('{0:N0} ms' -f (Med $fe)) } else { 'n/a' }
    M ("| {0} | {1:N0} ms / {2:N0} ms | {3:N0} ms | {4} |" -f $sc.n,(Med $fp),(($fp | Measure-Object -Maximum).Maximum),(Med $fm),$fe2)
  }
  M ""
}
function Steady($name,$guiArgs,$label){
  $l = Run-Gui $name $guiArgs $Secs -killAfter:($guiArgs -contains '--minimized')
  $sec = @($l | Where-Object { $_.t -eq 'sec' -and $_.n -ge 6 })
  M ("| {0} | {1:N2} % | {2:N0} | {3:N0} | {4:N2} / {5:N2} ms | {6:N0} MB |" -f $label,(Med ($sec|%{$_.cpu_pct})),(Med ($sec|%{$_.frames})),(Med ($sec|%{$_.ui_calls})),(Med ($sec|%{$_.frame_cpu_ms_p50})),(($sec|%{$_.frame_cpu_ms_p99}|Measure-Object -Maximum).Maximum),(Med ($sec|%{$_.ws_mb})))
}
$hdr = "| scenario (seconds 6-$Secs, medians) | process CPU (% of one core) | frames/s | ui calls/s | frame CPU p50 / worst-second p99 | working set |`n|---|---|---|---|---|---|"
if($Sections -contains 'idle'){
  M "## Idle CPU (no events arrive, or the view is paused / minimized)"; M $hdr
  Steady 'idle' @() 'idle, window visible, no feed'
  Steady 'idle-min' @('--minimized') 'idle, minimized'
  Steady 'paused10k' @('--synthetic','10000','--paused') 'paused, 10k events/s still arriving'
  M ""
}
if($Sections -contains 'feed'){
  M "## Streaming (synthetic feed; its generator thread is part of the process CPU: the minimized rows show that cost without frames)"; M $hdr
  Steady 'feed10k' @('--synthetic','10000') '10k events/s'
  Steady 'feed10k-min' @('--synthetic','10000','--minimized') '10k events/s, minimized (feed + store only)'
  Steady 'feed50k' @('--synthetic','50000') '50k events/s'
  Steady 'feed50k-min' @('--synthetic','50000','--minimized') '50k events/s, minimized (feed + store only)'
  M ""
}
if($Sections -contains 'real'){
  M "## Real capture (elevated shell, --autostart)"
  $l = Run-Gui 'real' @('--autostart') 15
  M ("- first frame {0:N0} ms; capture ready {1:N0} ms after main (session {2} ms, process snapshot at {3} ms); first event {4:N0} ms after main" -f (Ms $l 'first_frame'),(Ms $l 'capture_ready'),(($l|? t -eq 'capture_ready').session_ms),(($l|? t -eq 'capture_ready').snapshot_ms),(Ms $l 'first_event'))
  Steady 'real-steady' @('--autostart') 'real capture, ambient load'
  M ""
}
