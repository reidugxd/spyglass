# Runs each spike in both modes (interleaved, $Reps times) and writes spikes\results\<date>.md (scrubbed numbers only).
param([int]$Secs = 30, [int]$Reps = 2)
$ErrorActionPreference = 'Continue'
$root = $PSScriptRoot
$exes = [ordered]@{
  egui  = Join-Path $root 'egui-spike\target\release\egui-spike.exe'
  slint = Join-Path $root 'slint-spike\target\release\slint-spike.exe'
}
$out = Join-Path $root 'results'; New-Item -ItemType Directory -Force $out | Out-Null
$scratch = Join-Path $env:TEMP 'spyglass-bench'; New-Item -ItemType Directory -Force $scratch | Out-Null
function Median($a){ $s=@($a | Sort-Object); if($s.Count -eq 0){return $null}; $n=$s.Count; if($n%2){ $s[($n-1)/2] } else { ($s[$n/2-1]+$s[$n/2])/2 } }
$rows = @()
foreach($rep in 1..$Reps){
  foreach($mode in 'live','scroll'){
    foreach($name in $exes.Keys){
      $o = Join-Path $scratch "spike-$name.txt"; Remove-Item $o -ErrorAction SilentlyContinue
      $p = Start-Process $exes[$name] -ArgumentList $mode,"$Secs" -PassThru -RedirectStandardOutput $o -RedirectStandardError (Join-Path $scratch "spike-$name-err.txt")
      $null = $p.Handle
      $t0 = Get-Date; $ws=@(); $priv=@(); $cpu10=$null; $cpuEnd=0; $peak=0
      while(-not $p.HasExited){
        try{ $p.Refresh(); $t=((Get-Date)-$t0).TotalSeconds
          if($t -ge 10){ $ws += $p.WorkingSet64/1MB; $priv += $p.PrivateMemorySize64/1MB; if($null -eq $cpu10){ $cpu10 = @{t=$t; c=$p.TotalProcessorTime.TotalSeconds} } }
          $cpuEnd = $p.TotalProcessorTime.TotalSeconds; $tEnd=$t; $peak=[math]::Max($peak,$p.PeakWorkingSet64/1MB)
        }catch{}
        Start-Sleep -Milliseconds 500
      }
      $res = (Get-Content $o -ErrorAction SilentlyContinue | Where-Object { $_ -like 'RESULT*' } | Select-Object -First 1)
      $kv = @{}; if($res){ $res -split ' ' | Where-Object { $_ -like '*=*' } | ForEach-Object { $k,$v = $_ -split '=',2; $kv[$k]=$v } }
      $cpuPct = if($cpu10){ 100*($cpuEnd-$cpu10.c)/[math]::Max(0.1,($tEnd-$cpu10.t)) } else { $null }
      $rows += [pscustomobject]@{ toolkit=$name; mode=$mode; rep=$rep; first_frame_ms=$kv['first_frame_ms']; ws_median_mb=[math]::Round((Median $ws),1); private_median_mb=[math]::Round((Median $priv),1); peak_ws_mb=[math]::Round($peak,1); cpu_pct_of_one_core=[math]::Round($cpuPct,1); frames=$kv['frames']; p50_ms=$kv['p50_ms']; p95_ms=$kv['p95_ms']; max_ms=$kv['max_ms']; rows=$kv['rows']; exit=$p.ExitCode }
      Start-Sleep -Seconds 3
    }
  }
}
$md = New-Object System.Collections.Generic.List[string]
$md.Add("# GUI framework spike, $((Get-Date).ToString('yyyy-MM-dd'))"); $md.Add("")
$md.Add("Run $Secs s each, interleaved, $Reps reps; RAM/CPU sampled from second 10 on; 1,000,000 preloaded rows plus a 10,000 events/s feed. Frame stats from second 8 on.`n")
$md.Add("| toolkit | mode | rep | first frame ms | WS median MB | private median MB | peak WS MB | CPU % of one core | frames | frame p50 / p95 / max ms | rows at end | exit |")
$md.Add("|---|---|---|---|---|---|---|---|---|---|---|---|")
foreach($r in $rows){ $md.Add("| $($r.toolkit) | $($r.mode) | $($r.rep) | $($r.first_frame_ms) | $($r.ws_median_mb) | $($r.private_median_mb) | $($r.peak_ws_mb) | $($r.cpu_pct_of_one_core) | $($r.frames) | $($r.p50_ms) / $($r.p95_ms) / $($r.max_ms) | $($r.rows) | $($r.exit) |") }
$md.Add("")
foreach($n in $exes.Keys){ $md.Add("- $n release binary: $([math]::Round((Get-Item $exes[$n]).Length/1MB,2)) MB") }
$md -join "`r`n" | Set-Content (Join-Path $out "summary-$((Get-Date).ToString('yyyy-MM-dd')).md") -Encoding UTF8
$rows | ConvertTo-Json | Set-Content (Join-Path $out "summary-$((Get-Date).ToString('yyyy-MM-dd')).json") -Encoding UTF8
$md | Select-Object -Skip 3
