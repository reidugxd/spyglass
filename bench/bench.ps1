<#
 Spyglass benchmark driver. Run from an ELEVATED Windows PowerShell:

   powershell -ExecutionPolicy Bypass -File bench\bench.ps1 [-Sections cold,stress,build,soak] [-Exe <path>]

 Writes ONLY summaries and scrubbed stats to bench\results\<date>\ (summary-<sections>.md/.json, stats\*.txt).
 Raw JSONL traces live in %TEMP%\spyglass-bench while a run is in progress and are deleted right after
 their numbers are extracted: they contain paths of everything on the machine and must never be committed.
 Nothing is printed to the console (the Ctrl+C helper detaches from it); read summary.md.
#>
param(
  [string[]]$Sections = @('cold','stress','build','soak'),
  [string]$Exe = (Join-Path (Split-Path $PSScriptRoot -Parent) 'target\release\spyglass.exe'),
  [int]$SoakSeconds = 600,
  [switch]$SkipRipgrep
)
$ErrorActionPreference = 'Continue'
# `-File` passes `-Sections a,b` as ONE string: split it.
$Sections = @($Sections | ForEach-Object { $_ -split ',' } | ForEach-Object { $_.Trim() } | Where-Object { $_ })
$repo   = Split-Path $PSScriptRoot -Parent
$stamp  = (Get-Date).ToString('yyyy-MM-dd')
$out    = Join-Path $PSScriptRoot "results\$stamp"
$scratch= Join-Path $env:TEMP 'spyglass-bench'
$cargo  = Join-Path $env:USERPROFILE '.cargo\bin\cargo.exe'
New-Item -ItemType Directory -Force "$out\stats" | Out-Null
New-Item -ItemType Directory -Force $scratch | Out-Null
$tag = ($Sections -join '-')
Remove-Item "$out\.done-$tag" -ErrorAction SilentlyContinue
$md = New-Object System.Collections.Generic.List[string]
$json = @{}

# ---- helpers -------------------------------------------------------------------------------
function Scrub([string]$t){
  if(-not $t){ return $t }
  $t = $t.Replace($env:USERPROFILE,'%USERPROFILE%').Replace($env:COMPUTERNAME,'<host>')
  $t = [regex]::Replace($t,'(?i)C:\\Users\\[^\\\s]+','%USERPROFILE%')
  return $t
}
function M($s){ $md.Add((Scrub $s)) }
function Median($a){ $s=@($a | Sort-Object); if($s.Count -eq 0){return $null}; $n=$s.Count; if($n%2){ return $s[($n-1)/2] } else { return ($s[$n/2-1]+$s[$n/2])/2 } }
function Pct($a,$p){ $s=@($a | Sort-Object); if($s.Count -eq 0){return $null}; return $s[[math]::Min($s.Count-1,[math]::Ceiling($p/100*$s.Count)-1)] }
function Fmt($v,$d=1){ if($null -eq $v){ return 'n/a' } return ([math]::Round([double]$v,$d)).ToString([Globalization.CultureInfo]::InvariantCulture) }
$script:StopFile = Join-Path $scratch 'stop.flag'
function Spy-Start($argList){   # always with a stop file: no console tricks needed to end the run gracefully
  Ensure-NoSession
  Remove-Item $script:StopFile -ErrorAction SilentlyContinue
  $p = Start-Process $Exe -ArgumentList ($argList + @('--stop-file',$script:StopFile)) -PassThru -RedirectStandardError "$scratch\err.txt" -RedirectStandardOutput "$scratch\o.txt" -WindowStyle Hidden; $null=$p.Handle
  return $p
}
function Stop-Spy($p){          # graceful stop (stats printed); kill only if it does not exit
  Set-Content -Path $script:StopFile -Value 'stop'
  if(-not $p.WaitForExit(60000)){ Stop-Process $p -Force }
  Remove-Item $script:StopFile -ErrorAction SilentlyContinue
}
function Parse-Stats([string]$e){
  $g = { param($rx,$i=1) $m=[regex]::Match($e,$rx); if($m.Success){ $m.Groups[$i].Value } else { $null } }
  $num = { param($v) if($null -eq $v){ $null } else { [double]$v } }
  [pscustomobject]@{
    window_s      = & $num (& $g '--- stats \(([\d.]+) s\)')
    process_ev    = & $num (& $g 'Kernel-Process\s+(\d+)')
    file_ev       = & $num (& $g 'Kernel-File\s+(\d+)')
    registry_ev   = & $num (& $g 'Kernel-Registry\s+(\d+)')
    total_ev      = & $num (& $g 'total\s+(\d+)')
    etw_lost      = & $num (& $g 'ETW lost: events=(\d+)')
    etw_lost_rt   = & $num (& $g 'realtime_buffers=(\d+)')
    forwarded     = & $num (& $g 'forwarded=(\d+)')
    dropped       = & $num (& $g 'dropped=(\d+)')
    peak_queue_mb = & $num (& $g 'peak_queue_mb=([\d.]+)')
    received      = & $num (& $g 'received=(\d+)')
    skipped       = & $num (& $g 'skipped_prefilter=(\d+)')
    fast_closes   = & $num (& $g 'fast_closes=(\d+)')
    decoded       = & $num (& $g ' decoded=(\d+)')
    decode_err    = & $num (& $g ' errors=(\d+)')
    us_per_event  = & $num (& $g '\(([\d.]+) us/event\)')
    ws_mb         = & $num (& $g 'working_set=([\d.]+) MB')
    peak_ws_mb    = & $num (& $g 'peak_working_set=([\d.]+) MB')
    session_ms    = & $num (& $g 'session_ready=([\d.]+) ms')
    snapshot_ms   = & $num (& $g 'snapshot_done=([\d.]+) ms')
    first_ev_ms   = & $num (& $g 'first_event=([\d.]+) ms')
  }
}
function Ensure-NoSession(){   # a stale session from a killed run would be stopped by the next start and spoil it
  for($i=0;$i -lt 20;$i++){ if(-not (logman query -ets | Select-String 'Spyglass-Trace')){ return }; logman stop Spyglass-Trace -ets | Out-Null; Start-Sleep -Milliseconds 500 }
}
function Flush-Summary(){
  Set-Content -Path "$out\summary-$tag.md" -Value ($md -join "`r`n") -Encoding UTF8
}
trap { M ("**ERROR** " + $_.Exception.Message + " (script line " + $_.InvocationInfo.ScriptLineNumber + ")"); Flush-Summary; continue }
function Save-Stats($name,[string]$text){ Set-Content -Path "$out\stats\$name.txt" -Value (Scrub $text) -Encoding UTF8 }
function Sample($p){ try{ $p.Refresh(); return @{cpu=$p.TotalProcessorTime.TotalSeconds; peak=$p.PeakWorkingSet64; ws=$p.WorkingSet64} }catch{ return $null } }

# ---- environment -----------------------------------------------------------------------------
$cpu = Get-CimInstance Win32_Processor | Select-Object -First 1
$os  = Get-CimInstance Win32_OperatingSystem
$exeInfo = Get-Item $Exe
$git = try { (& git -C $repo rev-parse --short HEAD) } catch { 'unknown' }
$rustc = try { (& rustc +1.98.1-x86_64-pc-windows-msvc --version) } catch { 'unknown' }
M "# Benchmark run $stamp"
M ""
M "- machine: $($cpu.Name.Trim()), $($cpu.NumberOfCores) cores / $($cpu.NumberOfLogicalProcessors) threads, $([math]::Round($os.TotalVisibleMemorySize/1MB,1)) GB RAM, $($os.Caption) build $($os.BuildNumber)"
M "- spyglass: commit $git, release build, $([math]::Round($exeInfo.Length/1KB)) KB; $rustc"
M "- sections: $($Sections -join ', '); command: ``powershell -ExecutionPolicy Bypass -File bench\bench.ps1 -Sections $($Sections -join ',')``"
M "- Windows Defender and other software were running as usual; nothing was stopped or excluded."
M ""

# ---- cold start ------------------------------------------------------------------------------
if($Sections -contains 'cold'){
  M "## Cold start"
  $wall=@(); $sess=@(); $snap=@()
  1..30 | ForEach-Object {
    $psi = New-Object Diagnostics.ProcessStartInfo $Exe,'-d 0 --stats'
    $psi.UseShellExecute=$false; $psi.RedirectStandardError=$true; $psi.RedirectStandardOutput=$true; $psi.CreateNoWindow=$true
    $sw=[Diagnostics.Stopwatch]::StartNew(); $p=[Diagnostics.Process]::Start($psi)
    $errTask=$p.StandardError.ReadToEndAsync(); $p.StandardOutput.ReadToEnd() | Out-Null; $p.WaitForExit(); $sw.Stop()
    $st = Parse-Stats $errTask.Result
    if($p.ExitCode -eq 0){ $wall += $sw.Elapsed.TotalMilliseconds; $sess += $st.session_ms; $snap += $st.snapshot_ms }
  }
  M "**`spyglass -d 0 --stats`** (process creation to exit: runtime start, elevation check, session start, process snapshot, shutdown), $($wall.Count) of 30 runs OK:"
  M ""
  M "| metric | median | p95 | min | max |"
  M "|---|---|---|---|---|"
  M "| wall time of the whole run (ms) | $(Fmt (Median $wall)) | $(Fmt (Pct $wall 95)) | $(Fmt ($wall | Measure-Object -Minimum).Minimum) | $(Fmt ($wall | Measure-Object -Maximum).Maximum) |"
  M "| session ready, from main (ms) | $(Fmt (Median $sess)) | $(Fmt (Pct $sess 95)) | $(Fmt ($sess | Measure-Object -Minimum).Minimum) | $(Fmt ($sess | Measure-Object -Maximum).Maximum) |"
  M "| snapshot done, from main (ms) | $(Fmt (Median $snap)) | $(Fmt (Pct $snap 95)) | $(Fmt ($snap | Measure-Object -Minimum).Minimum) | $(Fmt ($snap | Measure-Object -Maximum).Maximum) |"
  M ""
  $json.cold_wall_ms = @{ median=(Median $wall); p95=(Pct $wall 95); n=$wall.Count }
  # time to the first event line (ETW delivers in batches: this is dominated by the 1 s flush timer, not by spyglass)
  $first=@()
  1..15 | ForEach-Object {
    $psi = New-Object Diagnostics.ProcessStartInfo $Exe,'--json -d 4'
    $psi.UseShellExecute=$false; $psi.RedirectStandardError=$true; $psi.RedirectStandardOutput=$true; $psi.CreateNoWindow=$true
    $sw=[Diagnostics.Stopwatch]::StartNew(); $p=[Diagnostics.Process]::Start($psi)
    $null=$p.StandardError.ReadToEndAsync()
    $null=$p.StandardOutput.ReadLine()          # header
    $l=$p.StandardOutput.ReadLine(); $sw.Stop()  # first event
    if($l){ $first += $sw.Elapsed.TotalMilliseconds }
    if(-not $p.WaitForExit(15000)){ $p.Kill() }
  }
  M "**Time to the first event line** on stdout (process creation to the first event after the header; measures ETW delivery, which batches events on a 1 s flush timer, plus spyglass start), $($first.Count) of 15 runs:"
  M ""
  M "| median (ms) | p95 (ms) | min (ms) | max (ms) |"
  M "|---|---|---|---|"
  M "| $(Fmt (Median $first)) | $(Fmt (Pct $first 95)) | $(Fmt ($first | Measure-Object -Minimum).Minimum) | $(Fmt ($first | Measure-Object -Maximum).Maximum) |"
  M ""
  $json.first_event_ms = @{ median=(Median $first); p95=(Pct $first 95); n=$first.Count }
}

Flush-Summary
# ---- registry stress ---------------------------------------------------------------------------
function Run-Spy($name,$argList,[scriptblock]$during,$secs){
  $trace = Join-Path $scratch 'trace.jsonl'
  $p = Spy-Start $argList
  Start-Sleep -Milliseconds 1500
  $s0 = Get-Date; $max=@{cpu=0;peak=0;ws=0}
  $job = & $during
  $deadline = $s0.AddSeconds($secs)
  while(-not $p.HasExited -and ((-not $job.HasExited -and $secs -le 0) -or ($secs -gt 0 -and (Get-Date) -lt $deadline))){ $s=Sample $p; if($s){ $max=$s }; Start-Sleep -Milliseconds 250; if($secs -le 0 -and $job.HasExited){ break } }
  if(-not $p.HasExited){ Stop-Spy $p }
  $err = Get-Content "$scratch\err.txt" -Raw -ErrorAction SilentlyContinue
  $size = if(Test-Path $trace){ (Get-Item $trace).Length } else { 0 }
  Remove-Item $trace -ErrorAction SilentlyContinue; Remove-Item "$scratch\o.txt" -ErrorAction SilentlyContinue
  Save-Stats $name $err
  $st = Parse-Stats $err
  return [pscustomobject]@{ name=$name; stats=$st; cpu=$max.cpu; peak_sampled=$max.peak/1MB; out_mb=$size/1MB; exit=$p.ExitCode }
}
if($Sections -contains 'stress'){
  M "## Registry stress (extreme case: a PowerShell loop reading the registry as fast as it can)"
  $work = '$end=(Get-Date).AddSeconds(11); while((Get-Date) -lt $end){ Get-ItemProperty "HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion" -ErrorAction SilentlyContinue | Out-Null; Get-ChildItem "HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion" -ErrorAction SilentlyContinue | Out-Null }'
  $trace = Join-Path $scratch 'trace.jsonl'
  M "| variant | events/s | decode us/event | skipped or fast-closed before decode | CPU s / 10 s | peak RAM MB | peak queue MB | channel drops | ETW lost |"
  M "|---|---|---|---|---|---|---|---|---|"
  foreach($v in @(@{n='-o reg -p __none__';a=@('-o','reg','-p','__none__','--json','-d','10','--stats','--output',$trace)}, @{n='-o reg (prints everything)';a=@('-o','reg','--json','-d','10','--stats','--output',$trace)})){
    foreach($rep in 1..2){
      $during = { Start-Process powershell -ArgumentList '-NoProfile','-Command',$work -PassThru -WindowStyle Hidden }
      $r = Run-Spy ("stress-{0}-{1}" -f ($v.n -replace '[^\w]+','_'),$rep) $v.a $during 11
      $s=$r.stats
      M ("| {0} #{1} | {2} | {3} | {4} | {5} | {6} | {7} | {8} | {9} |" -f $v.n,$rep,(Fmt ($s.registry_ev/$s.window_s) 0),(Fmt $s.us_per_event 2),(Fmt ($s.skipped + $s.fast_closes) 0),(Fmt $r.cpu 2),(Fmt $s.peak_ws_mb),(Fmt $s.peak_queue_mb),(Fmt $s.dropped 0),(Fmt $s.etw_lost 0))
    }
  }
  M ""
}

Flush-Summary

# ---- burst (beyond the sustained rate) ---------------------------------------------------------
if($Sections -contains 'burst'){
  M "## Bursts: 8 parallel loops (registry reads, or file create/read/delete), several times the rate of one loop"
  $trace = Join-Path $scratch 'trace.jsonl'
  $workReg = '$end=(Get-Date).AddSeconds(11); while((Get-Date) -lt $end){ Get-ItemProperty "HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion" -ErrorAction SilentlyContinue | Out-Null; Get-ChildItem "HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion" -ErrorAction SilentlyContinue | Out-Null }'
  $workFile = '$d=Join-Path $env:TEMP ("sg-burst-"+[guid]::NewGuid().ToString("N").Substring(0,6)); New-Item -ItemType Directory $d | Out-Null; $end=(Get-Date).AddSeconds(11); $i=0; while((Get-Date) -lt $end){ $f=Join-Path $d ("f"+($i++ % 200)+".txt"); Set-Content $f "x"; Get-Content $f | Out-Null; Remove-Item $f -ErrorAction SilentlyContinue }; Remove-Item $d -Recurse -Force -ErrorAction SilentlyContinue'
  M "| workload | variant | events/s (ETW) | decode us/event | forwarded | channel drops | drop % | peak queue MB | peak RAM MB (stats) | CPU s / 10 s | ETW lost |"
  M "|---|---|---|---|---|---|---|---|---|---|---|"
  foreach($w in @(@{n='registry';ops='reg';work=$workReg}, @{n='file';ops='file';work=$workFile})){
    foreach($v in @(@{n='-p __none__';x=@('-p','__none__')}, @{n='prints everything';x=@()}, @{n='prints everything, queue budget 256 MB';x=@('--channel-capacity','256')})){
      foreach($rep in 1..2){
        $a = @('-o',$w.ops) + $v.x + @('--json','-d','10','--stats','--output',$trace)
        $wk = $w.work
        $during = { 1..8 | ForEach-Object { Start-Process powershell -ArgumentList '-NoProfile','-Command',$wk -WindowStyle Hidden } | Out-Null; Start-Process powershell -ArgumentList '-NoProfile','-Command','Start-Sleep 1' -PassThru -WindowStyle Hidden }
        $r = Run-Spy ("burst-{0}-{1}-{2}" -f $w.n,($v.n -replace '[^\w]+','_'),$rep) $a $during 11
        $s=$r.stats
        $evs = if($w.n -eq 'registry'){ $s.registry_ev } else { $s.file_ev }
        M ("| {0} | {1} #{2} | {3} | {4} | {5} | {6} | {7} | {8} | {9} | {10} | {11} |" -f $w.n,$v.n,$rep,(Fmt ($evs/$s.window_s) 0),(Fmt $s.us_per_event 2),(Fmt $s.forwarded 0),(Fmt $s.dropped 0),(Fmt (100*$s.dropped/[math]::Max(1,$s.dropped+$s.forwarded)) 1),(Fmt $s.peak_queue_mb),(Fmt $s.peak_ws_mb),(Fmt $r.cpu 2),(Fmt $s.etw_lost 0))
        Start-Sleep -Seconds 8
      }
    }
  }
  M ""
}
Flush-Summary

# ---- RAM at rest (the two numbers compared with the 15 MB target) --------------------------------
if($Sections -contains 'rest'){
  M "## RAM at rest, release build (desktop idle apart from what runs by itself; ambient rate is in the table)"
  $trace = Join-Path $scratch 'trace.jsonl'
  M "| variant | ambient events/s | peak RAM MB (stats) | working set at exit MB | CPU s / 10 s | channel drops |"
  M "|---|---|---|---|---|---|"
  foreach($v in @(@{n='idle: all ops, nothing printed (-p __none__)';a=@('-p','__none__','--json','-d','10','--stats','--output',$trace)}, @{n='typical: all ops, JSON printed to a file';a=@('--json','-d','10','--stats','--output',$trace)})){
    foreach($rep in 1..5){
      $r = Run-Spy ("rest-{0}-{1}" -f ($v.n -replace '[^\w]+','_'),$rep) $v.a { Start-Process powershell -ArgumentList '-NoProfile','-Command','Start-Sleep 1' -PassThru -WindowStyle Hidden } 11
      $s=$r.stats
      M ("| {0} #{1} | {2} | {3} | {4} | {5} | {6} |" -f $v.n,$rep,(Fmt ($s.total_ev/$s.window_s) 0),(Fmt $s.peak_ws_mb),(Fmt $s.ws_mb),(Fmt $r.cpu 2),(Fmt $s.dropped 0))
    }
  }
  M ""
}
Flush-Summary
# ---- cargo build workloads ---------------------------------------------------------------------
function Run-Builds($label,$manifest,$cargoArgs){
  M "## cargo build --release workload: $label"
  M ""
  $targetDir = Join-Path $scratch 'target'
  $trace = Join-Path $scratch 'trace.jsonl'
  $configs = @(
    @{n='baseline (no spyglass)'; a=$null},
    @{n='(a) whole system, all ops'; a=@('--json','--stats','--output',$trace)},
    @{n='(b) -p cargo.exe --children -o file,reg,proc'; a=@('-p','cargo.exe','--children','-o','file,reg,proc','--json','--stats','--output',$trace)}
  )
  if($label -like 'spyglass*'){ $configs += @{n='(c) -p __none__ (pure filter cost)'; a=@('-p','__none__','--json','--stats','--output',$trace)} }
  M "| configuration | run | build s | exit | file events | registry events | process events | decode us/event | skipped or fast-closed before decode | drops | ETW lost | spyglass CPU s | spyglass peak RAM MB | peak queue MB |"
  M "|---|---|---|---|---|---|---|---|---|---|---|---|---|---|"
  $summ = @{}
  foreach($c in $configs){
    $times=@()
    foreach($rep in 1..3){
      Remove-Item $targetDir -Recurse -Force -ErrorAction SilentlyContinue
      [Environment]::SetEnvironmentVariable('CARGO_TARGET_DIR',$targetDir,'Process')
      $p=$null
      if($c.a){ $p = Spy-Start $c.a; Start-Sleep -Milliseconds 1500 }
      $sw=[Diagnostics.Stopwatch]::StartNew()
      $b = Start-Process $cargo -ArgumentList $cargoArgs -PassThru -WindowStyle Hidden -RedirectStandardError "$scratch\build.err" -RedirectStandardOutput "$scratch\build.out"; $null=$b.Handle
      $max=@{cpu=0;peak=0;ws=0}
      while(-not $b.HasExited){ if($p){ $s=Sample $p; if($s){ $max=$s } }; Start-Sleep -Milliseconds 250 }
      $sw.Stop(); $times += $sw.Elapsed.TotalSeconds
      $st=$null
      if($p){
        Stop-Spy $p
        $err = Get-Content "$scratch\err.txt" -Raw -ErrorAction SilentlyContinue
        Save-Stats ("build-{0}-{1}-{2}" -f ($label -replace '[^\w]+','_'),($c.n -replace '[^\w]+','_'),$rep) $err
        $st = Parse-Stats $err
        Remove-Item $trace -ErrorAction SilentlyContinue
      }
      if($st -and $null -ne $st.window_s){
        M ("| {0} | {1} | {2} | {3} | {4} | {5} | {6} | {7} | {8} | {9} | {10} | {11} | {12} | {13} |" -f $c.n,$rep,(Fmt $sw.Elapsed.TotalSeconds),$b.ExitCode,(Fmt $st.file_ev 0),(Fmt $st.registry_ev 0),(Fmt $st.process_ev 0),(Fmt $st.us_per_event 2),(Fmt ($st.skipped + $st.fast_closes) 0),(Fmt $st.dropped 0),(Fmt $st.etw_lost 0),(Fmt $max.cpu 1),(Fmt $st.peak_ws_mb),(Fmt $st.peak_queue_mb))
      } else {
        M ("| {0} | {1} | {2} | {3} | {4} |" -f $c.n,$rep,(Fmt $sw.Elapsed.TotalSeconds),$b.ExitCode,$(if($c.a){ 'NO STATS (spyglass did not exit gracefully): row invalid for spyglass columns' } else { '-' }))
      }
    }
    $summ[$c.n] = $times
  }
  M ""
  $base = Median $summ['baseline (no spyglass)']
  $parts = foreach($c2 in $configs){ $t=Median $summ[$c2.n]; "$($c2.n) = $(Fmt $t) s" + $(if($c2.a -and $base){ " ($(Fmt (100*($t-$base)/$base) 1)% vs baseline)" } else { '' }) }
  M ("Median build time: " + ($parts -join '; ') + ".")
  M ""
  Remove-Item $targetDir -Recurse -Force -ErrorAction SilentlyContinue
}
if($Sections -contains 'build'){
  Run-Builds 'spyglass workspace (clean target dir, fat LTO)' (Join-Path $repo 'Cargo.toml') @('+1.98.1-x86_64-pc-windows-msvc','build','--release','--manifest-path',(Join-Path $repo 'Cargo.toml'))
  if(-not $SkipRipgrep){
    $rg = Join-Path $scratch 'ripgrep'
    if(-not (Test-Path $rg)){ & git clone --depth 1 https://github.com/BurntSushi/ripgrep $rg 2>&1 | Out-Null }
    $rgTag = try { (& git -C $rg rev-parse --short HEAD) } catch { 'unknown' }
    & $cargo +1.98.1-x86_64-pc-windows-msvc fetch --manifest-path (Join-Path $rg 'Cargo.toml') 2>&1 | Out-Null
    Run-Builds "ripgrep @ $rgTag (public source, dependencies pre-fetched)" (Join-Path $rg 'Cargo.toml') @('+1.98.1-x86_64-pc-windows-msvc','build','--release','--manifest-path',(Join-Path $rg 'Cargo.toml'))
  }
}

Flush-Summary
# ---- soak --------------------------------------------------------------------------------------
if($Sections -contains 'soak'){
  M "## Soak at rest ($SoakSeconds s, all ops, JSON to a file, desktop idle)"
  M "(started 120 s after the previous section so that Defender scans of the build output and other aftermath settle; the desktop was otherwise not used)"
  Start-Sleep -Seconds 120
  $trace = Join-Path $scratch 'trace.jsonl'
  $p = Spy-Start @('--json','--stats','-d',"$SoakSeconds",'--output',$trace)
  $rows=@(); $t0=Get-Date
  while(-not $p.HasExited){
    $s=Sample $p; $sz= if(Test-Path $trace){ (Get-Item $trace).Length } else { 0 }
    if($s){ $rows += [pscustomobject]@{ t=((Get-Date)-$t0).TotalSeconds; ws=$s.ws/1MB; peak=$s.peak/1MB; cpu=$s.cpu; out=$sz/1MB } }
    Start-Sleep -Seconds 5
  }
  $p.WaitForExit(60000) | Out-Null
  $err = Get-Content "$scratch\err.txt" -Raw -ErrorAction SilentlyContinue
  Save-Stats 'soak' $err
  $rows | Export-Csv "$out\stats\soak-samples.csv" -NoTypeInformation
  Remove-Item $trace -ErrorAction SilentlyContinue
  $st = Parse-Stats $err
  if($null -eq $st.window_s){ M "**NO STATS** from the soak run: spyglass did not exit gracefully (exit code $($p.ExitCode)); the numbers below that come from stats are invalid." }
  $ws = $rows | ForEach-Object { $_.ws }
  $firstWs = Median ($rows | Where-Object { $_.t -le 120 } | ForEach-Object { $_.ws })
  $lastWs  = Median ($rows | Where-Object { $_.t -ge ($SoakSeconds-120) } | ForEach-Object { $_.ws })
  $cpuS = ($rows | Select-Object -Last 1).cpu
  M "- spyglass exit code: $($p.ExitCode); output written: $(Fmt ($rows | Select-Object -Last 1).out 0) MB"
  M "- samples: $($rows.Count) (every 5 s); working set MB: min $(Fmt ($ws | Measure-Object -Minimum).Minimum), median $(Fmt (Median $ws)), max $(Fmt ($ws | Measure-Object -Maximum).Maximum); peak working set at exit $(Fmt $st.peak_ws_mb) MB"
  M "- median working set of the first 2 minutes: $(Fmt $firstWs) MB; of the last 2 minutes: $(Fmt $lastWs) MB (growth $(Fmt ($lastWs-$firstWs)) MB)"
  M "- CPU: $(Fmt $cpuS 1) s over $SoakSeconds s ($(Fmt (100*$cpuS/$SoakSeconds) 2) % of one core); events: $(Fmt $st.total_ev 0) ($(Fmt ($st.total_ev/$st.window_s) 0)/s), channel drops $(Fmt $st.dropped 0), ETW lost $(Fmt $st.etw_lost 0), decode $(Fmt $st.us_per_event 2) us/event, peak queue $(Fmt $st.peak_queue_mb) MB"
  M ""
  $json.soak = @{ ws_first_2min=$firstWs; ws_last_2min=$lastWs; peak_ws_mb=$st.peak_ws_mb }
}

M "_Raw JSONL traces were deleted after the numbers were extracted; stats files in stats\ are scrubbed (user profile, host name)._"
Set-Content -Path "$out\summary-$tag.md" -Value ($md -join "`r`n") -Encoding UTF8
$json | ConvertTo-Json -Depth 5 | ForEach-Object { Scrub $_ } | Set-Content -Path "$out\summary-$tag.json" -Encoding UTF8
Remove-Item (Join-Path $scratch 'trace.jsonl') -ErrorAction SilentlyContinue
Set-Content -Path "$out\.done-$tag" -Value 'done'
