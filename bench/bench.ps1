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
  [switch]$SkipRipgrep,
  # Adds the hidden `--mem-log` to the soak and rest runs (the burstfile section always uses it).
  # It also turns on per-event attribution, so leave it off when comparing with older binaries or
  # with the published rest numbers.
  [switch]$MemLog,
  # `ab` section: the two binaries to compare, run interleaved (A,B,A,B...). Neither needs --stop-file:
  # their runs end by themselves (-d), so a pre-M5 binary can be compared with the current one.
  [string]$ExeA = '',
  [string]$ExeB = '',
  # `build` section: only these configurations (a, b, c; empty = all with the baseline) and this many runs each.
  [string[]]$BuildOnly = @(),
  [int]$BuildReps = 3,
  # Extra arguments for every spyglass run (e.g. `--no-heap-compact` for an A/B in the same session).
  [string[]]$SpyArgs = @(),
  # `fill` section: repetitions.
  [int]$FillReps = 2
)
$ErrorActionPreference = 'Continue'
# `-File` passes `-Sections a,b` as ONE string: split it.
$Sections = @($Sections | ForEach-Object { $_ -split ',' } | ForEach-Object { $_.Trim() } | Where-Object { $_ })
$BuildOnly = @($BuildOnly | ForEach-Object { $_ -split ',' } | ForEach-Object { $_.Trim() } | Where-Object { $_ })
$SpyArgs = @($SpyArgs | ForEach-Object { $_ -split ',' } | ForEach-Object { $_.Trim() } | Where-Object { $_ })
$repo   = Split-Path $PSScriptRoot -Parent
$stamp  = (Get-Date).ToString('yyyy-MM-dd')
$out    = Join-Path $PSScriptRoot "results\$stamp"
$scratch= Join-Path $env:TEMP 'spyglass-bench'
$cargo  = Join-Path $env:USERPROFILE '.cargo\bin\cargo.exe'
New-Item -ItemType Directory -Force "$out\stats" | Out-Null
New-Item -ItemType Directory -Force $scratch | Out-Null
$tag = ($Sections -join '-')
# Stats files are named <name>-<runId>.txt: two runs of the same section on one day no longer overwrite
# each other (the first soak's stats were lost that way).
$runId = (Get-Date).ToString('HHmmss')
# summary-<sections>.md/.json: never overwrite the summary of an earlier run of the same sections on the same
# day (a second soak run once replaced the committed M5 soak summary); a repeat gets the run id in its name.
$sumBase = if (Test-Path (Join-Path $out "summary-$tag.md")) { "summary-$tag-$runId" } else { "summary-$tag" }
$memLogPath = Join-Path $scratch 'mem.jsonl'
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
$script:UseStopFile = $true     # the `ab` section turns it off: a pre-M5 binary has no --stop-file
function Spy-Start($argList){   # normally with a stop file: no console tricks needed to end the run gracefully
  Ensure-NoSession
  Remove-Item $script:StopFile -ErrorAction SilentlyContinue
  $stopArgs = if($script:UseStopFile){ @('--stop-file',$script:StopFile) } else { @() }
  $p = Start-Process $Exe -ArgumentList ($argList + $stopArgs + $SpyArgs) -PassThru -RedirectStandardError "$scratch\err.txt" -RedirectStandardOutput "$scratch\o.txt" -WindowStyle Hidden; $null=$p.Handle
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
    private_mb    = & $num (& $g 'private=([\d.]+) MB')
    drops_file    = & $num (& $g 'drops by provider: process=\d+ file=(\d+)')
    session_ms    = & $num (& $g 'session_ready=([\d.]+) ms')
    snapshot_ms   = & $num (& $g 'snapshot_done=([\d.]+) ms')
    first_ev_ms   = & $num (& $g 'first_event=([\d.]+) ms')
  }
}
function Ensure-NoSession(){   # a stale session from a killed run would be stopped by the next start and spoil it
  for($i=0;$i -lt 20;$i++){ if(-not (logman query -ets | Select-String 'Spyglass-Trace')){ return }; logman stop Spyglass-Trace -ets | Out-Null; Start-Sleep -Milliseconds 500 }
}
function Flush-Summary(){
  Set-Content -Path "$out\$sumBase.md" -Value ($md -join "`r`n") -Encoding UTF8
}
trap { M ("**ERROR** " + $_.Exception.Message + " (script line " + $_.InvocationInfo.ScriptLineNumber + ")"); Flush-Summary; continue }
function Save-Stats($name,[string]$text){ Set-Content -Path "$out\stats\$name-$runId.txt" -Value (Scrub $text) -Encoding UTF8 }
function Sample($p){ try{ $p.Refresh(); return @{cpu=$p.TotalProcessorTime.TotalSeconds; peak=$p.PeakWorkingSet64; ws=$p.WorkingSet64} }catch{ return $null } }
# Reads a --mem-log file (JSONL, one line per second) and returns a SUMMARY: the raw log names processes
# and stays in %TEMP%. Container rows are [name,len,cap,est_bytes]; "seconds" are the busiest-process records.
function Summarize-MemLog([string]$path){
  if(-not (Test-Path $path)){ return $null }
  $rows = @(Get-Content $path -ErrorAction SilentlyContinue | Select-Object -Skip 1 | ForEach-Object { try{ $_ | ConvertFrom-Json }catch{} })
  if($rows.Count -eq 0){ return $null }
  $peak = $rows | Sort-Object ws_mb -Descending | Select-Object -First 1
  $last = $rows | Select-Object -Last 1
  $heapRows = @($rows | Where-Object { $null -ne $_.heap_live_mb })
  $maxHeap = if($heapRows.Count){ ($heapRows | Measure-Object heap_live_mb -Maximum).Maximum } else { $null }
  $maxPriv = ($rows | Measure-Object private_mb -Maximum).Maximum
  $L = New-Object System.Collections.Generic.List[string]
  $L.Add("mem-log: $($rows.Count) lines; working set max $($peak.ws_mb) MB at t=$($peak.t) s, last $($last.ws_mb) MB; private max $maxPriv MB; heap live max $(if($null -ne $maxHeap){ $maxHeap } else { 'n/a (no mem-profile)' }) MB")
  $ph = @($rows | Where-Object { $null -ne $_.pheap_commit_mb })
  if($ph.Count){
    $pc = $ph | Sort-Object pheap_commit_mb -Descending | Select-Object -First 1
    $pl = $ph | Select-Object -Last 1
    $L.Add("process heap (OS view): committed max $($pc.pheap_commit_mb) MB (allocated then $($pc.pheap_alloc_mb) MB, at t=$($pc.t) s); at the last line committed $($pl.pheap_commit_mb) MB, allocated $($pl.pheap_alloc_mb) MB; private max $maxPriv MB")
  }
  $L.Add("queue peak bytes $((($rows | ForEach-Object { $_.queue.peak_bytes }) | Measure-Object -Maximum).Maximum); drops at the end: file $($last.drops.file) registry $($last.drops.registry) process $($last.drops.process)")
  $L.Add("containers at the line with the highest working set (name len cap est_bytes), biggest first:")
  $peak.containers | Sort-Object { -[double]$_[3] } | Select-Object -First 8 | ForEach-Object { $L.Add(("  {0,-22} len={1,-8} cap={2,-8} ~{3:N0} KB" -f $_[0],$_[1],$_[2],([double]$_[3]/1KB))) }
  $secs = @($rows | ForEach-Object { $_.seconds } | Where-Object { $_ })
  if($secs.Count){
    $b = $secs | Sort-Object total -Descending | Select-Object -First 1
    $L.Add("busiest second: $($b.at) total=$($b.total) file=$($b.by_provider.file) registry=$($b.by_provider.registry) process=$($b.by_provider.process) pids=$($b.distinct_pids)")
    $b.top | Select-Object -First 3 | ForEach-Object { $L.Add("  pid $($_.pid) $($_.name) file=$($_.file) registry=$($_.registry) process=$($_.process)") }
  }
  # One row per second (numbers only): how the working set, private bytes, heap, queue and the biggest
  # containers move together. Written to stats\timeline-<name>-<runId>.csv by the caller.
  $cget = { param($row,$name,$idx) $c = $row.containers | Where-Object { $_[0] -eq $name } | Select-Object -First 1; if($c){ $c[$idx] } else { $null } }
  $timeline = @(foreach($r in $rows){
    [pscustomobject]@{
      t=$r.t; ws_mb=$r.ws_mb; private_mb=$r.private_mb; heap_live_mb=$r.heap_live_mb
      pheap_alloc_mb=$r.pheap_alloc_mb; pheap_commit_mb=$r.pheap_commit_mb
      queue_mb=[math]::Round($r.queue.bytes/1MB,1); eps_file=$r.eps.file; eps_reg=$r.eps.registry; drops_file_ps=$r.drops_ps.file
      est_mb=[math]::Round((($r.containers | ForEach-Object { [double]$_[3] }) | Measure-Object -Sum).Sum/1MB,1)
      keys_len=(& $cget $r 'file.keys' 1); keys_cap=(& $cget $r 'file.keys' 2)
      objects_len=(& $cget $r 'file.objects' 1); objects_cap=(& $cget $r 'file.objects' 2)
      tomb_order_len=(& $cget $r 'file.tombstones.order' 1); tomb_order_cap=(& $cget $r 'file.tombstones.order' 2)
      pend_order_len=(& $cget $r 'file.pending.order' 1); pend_order_cap=(& $cget $r 'file.pending.order' 2)
      interned=(& $cget $r 'file.interner' 1)
      etw_buffers=$r.etw_buffers.buffers; etw_free=$r.etw_buffers.free; etw_kb=$r.etw_buffers.kb
      vm_private=$r.vm.private; vm_mapped=$r.vm.mapped; vm_image=$r.vm.image; heaps_n=$r.vm.heaps; heaps_commit=$r.vm.heaps_commit; heaps_alloc=$r.vm.heaps_alloc; largest_private=$r.vm.largest_private
    }
  })
  [pscustomobject]@{ text=($L -join "`r`n"); ws_max=$peak.ws_mb; ws_last=$last.ws_mb; private_max=$maxPriv; heap_max=$maxHeap; rows=$rows.Count; timeline=$timeline }
}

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
  Remove-Item $memLogPath -ErrorAction SilentlyContinue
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
  $ml = Summarize-MemLog $memLogPath
  if($ml){ Save-Stats ("memlog-$name") $ml.text; $ml.timeline | Export-Csv "$out\stats\timeline-$name-$runId.csv" -NoTypeInformation }
  Remove-Item $memLogPath -ErrorAction SilentlyContinue
  return [pscustomobject]@{ name=$name; stats=$st; cpu=$max.cpu; peak_sampled=$max.peak/1MB; out_mb=$size/1MB; exit=$p.ExitCode; memlog=$ml }
}
if(($Sections -contains 'stress') -or ($Sections -contains 'stressview')){
  M "## Registry stress (extreme case: a PowerShell loop reading the registry as fast as it can)$(if($Sections -notcontains 'stress'){' through the view push (--debug-view-sink: the TUI/GUI path without a terminal)'})"
  $work = '$end=(Get-Date).AddSeconds(11); while((Get-Date) -lt $end){ Get-ItemProperty "HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion" -ErrorAction SilentlyContinue | Out-Null; Get-ChildItem "HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion" -ErrorAction SilentlyContinue | Out-Null }'
  $trace = Join-Path $scratch 'trace.jsonl'
  M "| variant | events/s | decode us/event | skipped or fast-closed before decode | CPU s / 10 s | peak RAM MB | peak queue MB | channel drops | ETW lost |"
  M "|---|---|---|---|---|---|---|---|---|"
  $variants = @(@{n='-o reg -p __none__';a=@('-o','reg','-p','__none__','--json','-d','10','--stats','--output',$trace)}, @{n='-o reg (prints everything)';a=@('-o','reg','--json','-d','10','--stats','--output',$trace)})
  if($Sections -notcontains 'stress'){ $variants = @(@{n='-o reg --debug-view-sink (everything pushed to the view)';a=@('-o','reg','--debug-view-sink','-d','10','--stats')}) }
  foreach($v in $variants){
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

# ---- file burst with drops (soak 1's conditions: all ops, no -p, JSON to a file) ----------------
# burstgen (crates\tracer-cli\examples) hammers Kernel-File from N threads for 11 s; spyglass keeps running
# 15 s more so the report shows how long the working set takes to come back. A small queue budget (8 MB)
# forces drops cheaply; 64 MB is the default. Needs `--mem-log`; with a `--features mem-profile` build the
# heap columns are filled too.
if($Sections -contains 'burstfile'){
  M "## File burst with drops (burstgen, 8 threads, 11 s; all ops, no -p, JSON to a file; spyglass runs 26 s)"
  $trace = Join-Path $scratch 'trace.jsonl'
  Push-Location $repo
  & $cargo build --release --example burstgen -p tracer-cli 2>&1 | Out-Null
  Pop-Location
  $gen = Join-Path $repo 'target\release\examples\burstgen.exe'
  if(-not (Test-Path $gen)){ M "**burstgen.exe was not built** ($gen); this section is skipped." }
  else {
    M "| queue budget MB | run | burstgen passes/s | file events/s (ETW) | forwarded | drops | drop % | peak queue MB | peak WS MB (sampled) | ws max / last MB (mem-log) | private max MB | heap live max MB | ETW lost |"
    M "|---|---|---|---|---|---|---|---|---|---|---|---|---|"
    foreach($budget in @(8,64)){
      foreach($rep in 1..2){
        $a = @('--json','-d','25','--stats','--output',$trace,'--channel-capacity',"$budget",'--mem-log',$memLogPath)
        $genOut = Join-Path $scratch 'gen.txt'
        $during = { Start-Process $gen -ArgumentList '--threads','8','--secs','11' -PassThru -WindowStyle Hidden -RedirectStandardOutput $genOut }
        $r = Run-Spy ("burstfile-b{0}-{1}" -f $budget,$rep) $a $during 26
        $s = $r.stats; $ml = $r.memlog
        $passes = $null; $gm = [regex]::Match((Get-Content $genOut -Raw -ErrorAction SilentlyContinue),'\(([\d.]+) passes/s\)'); if($gm.Success){ $passes = [double]$gm.Groups[1].Value }
        Remove-Item $genOut -ErrorAction SilentlyContinue
        M ("| {0} | #{1} | {2} | {3} | {4} | {5} | {6} | {7} | {8} | {9} / {10} | {11} | {12} | {13} |" -f $budget,$rep,(Fmt $passes 0),(Fmt ($s.file_ev/$s.window_s) 0),(Fmt $s.forwarded 0),(Fmt $s.dropped 0),(Fmt (100*$s.dropped/[math]::Max(1,$s.dropped+$s.forwarded)) 1),(Fmt $s.peak_queue_mb),(Fmt $r.peak_sampled),(Fmt $ml.ws_max),(Fmt $ml.ws_last),(Fmt $ml.private_max),(Fmt $ml.heap_max),(Fmt $s.etw_lost 0))
        Start-Sleep -Seconds 10
      }
    }
    M ""
    M "(per-run mem-log summaries: stats\memlog-burstfile-*.txt)"
    M ""
  }
}
# ---- fill: the 64 MB budget filled for real (M5.1 burst gate) --------------------------------------
# burstgen alone is slower than the decoder and never fills the queue, so the decode thread is held back
# with the hidden `--debug-stall 30` while real ETW events pile up; it is then released and drains. Gate:
# peak working set <= fixed 10.1 MB (-d 0) + budget + overhead F 8.4 MB (BENCHMARKS 10.6); drops counted.
if($Sections -contains 'fill'){
  M "## Budget fill (burstgen 8 threads 40 s, decode stalled for the first 30 s, default budget (32 MB since 2026-12-14; the 82.5 gate below was set for 64 MB), all ops, JSON to a file; spyglass runs 66 s)"
  $trace = Join-Path $scratch 'trace.jsonl'
  Push-Location $repo
  & $cargo build --release --example burstgen -p tracer-cli 2>&1 | Out-Null
  Pop-Location
  $gen = Join-Path $repo 'target\release\examples\burstgen.exe'
  if(-not (Test-Path $gen)){ M "**burstgen.exe was not built** ($gen); this section is skipped." }
  else {
    M "| run | file events/s (ETW) | forwarded | drops | drop % | peak queue MB | peak WS MB (sampled) | ws max / last MB (mem-log) | private max MB | ETW lost | gate (WS <= 82.5) |"
    M "|---|---|---|---|---|---|---|---|---|---|---|"
    foreach($rep in 1..$FillReps){
      $a = @('--json','-d','60','--stats','--output',$trace,'--debug-stall','30','--mem-log',$memLogPath)
      $during = { Start-Process $gen -ArgumentList '--threads','8','--secs','40' -PassThru -WindowStyle Hidden -RedirectStandardOutput (Join-Path $scratch 'gen.txt') }
      $r = Run-Spy ("fill-{0}" -f $rep) $a $during 66
      $s = $r.stats; $ml = $r.memlog
      Remove-Item (Join-Path $scratch 'gen.txt') -ErrorAction SilentlyContinue
      $gate = if($r.peak_sampled -le 82.5){ 'met' } else { 'NOT met' }
      M ("| #{0} | {1} | {2} | {3} | {4} | {5} | {6} | {7} / {8} | {9} | {10} | {11} |" -f $rep,(Fmt ($s.file_ev/$s.window_s) 0),(Fmt $s.forwarded 0),(Fmt $s.dropped 0),(Fmt (100*$s.dropped/[math]::Max(1,$s.dropped+$s.forwarded)) 1),(Fmt $s.peak_queue_mb),(Fmt $r.peak_sampled),(Fmt $ml.ws_max),(Fmt $ml.ws_last),(Fmt $ml.private_max),(Fmt $s.etw_lost 0),$gate)
      Start-Sleep -Seconds 10
    }
    M ""
  }
}
Flush-Summary

# ---- idle RAM, two binaries interleaved (M4 vs M5: methodology change or real growth?) -------------
# Same machine, same bench path, A,B,A,B... back to back so the ambient event rate drifts the same way for
# both. Each pair runs with and without the helper PowerShell that the `rest` section spawns during the run
# (it is itself a small burst of file/registry events). `-d 0` runs give the fixed part (image, runtime, snapshot).
if($Sections -contains 'ab'){
  M "## Idle RAM A/B (interleaved): A = $(Scrub $ExeA) ; B = $(Scrub $ExeB)"
  if(-not ((Test-Path $ExeA) -and (Test-Path $ExeB))){ M "**-ExeA / -ExeB missing**: this section is skipped." }
  else {
    $trace = Join-Path $scratch 'trace.jsonl'
    $exeOrig = $Exe; $script:UseStopFile = $false
    $helper = { Start-Process powershell -ArgumentList '-NoProfile','-Command','Start-Sleep 1' -PassThru -WindowStyle Hidden }
    $nothing = { $null }
    $ab = @()
    foreach($rep in 1..5){
      foreach($helperOn in @($true,$false)){
        foreach($which in @('A','B')){
          $Exe = if($which -eq 'A'){ $ExeA } else { $ExeB }
          $a = @('-p','__none__','--json','-d','10','--stats','--output',$trace)
          $r = Run-Spy ("ab-{0}-helper{1}-{2}" -f $which,[int]$helperOn,$rep) $a $(if($helperOn){ $helper } else { $nothing }) 11
          $s = $r.stats
          $ab += [pscustomobject]@{ exe=$which; helper=$helperOn; rep=$rep; eps=($s.total_ev/$s.window_s); peak=$s.peak_ws_mb; exit_ws=$s.ws_mb; cpu=$r.cpu; drops=$s.dropped }
        }
      }
    }
    M "| exe | helper PowerShell | run | ambient events/s | peak RAM MB | ws at exit MB | CPU s | drops |"
    M "|---|---|---|---|---|---|---|---|"
    foreach($x in $ab){ M ("| {0} | {1} | #{2} | {3} | {4} | {5} | {6} | {7} |" -f $x.exe,$(if($x.helper){'yes'}else{'no'}),$x.rep,(Fmt $x.eps 0),(Fmt $x.peak),(Fmt $x.exit_ws),(Fmt $x.cpu 2),(Fmt $x.drops 0)) }
    M ""
    M "| exe | helper | runs | median peak RAM MB | min-max | median ambient events/s |"
    M "|---|---|---|---|---|---|"
    foreach($g in ($ab | Group-Object { "$($_.exe)|$($_.helper)" } | Sort-Object Name)){
      $pk = @($g.Group | ForEach-Object { $_.peak }); $ev = @($g.Group | ForEach-Object { $_.eps })
      M ("| {0} | {1} | {2} | {3} | {4}-{5} | {6} |" -f $g.Group[0].exe,$(if($g.Group[0].helper){'yes'}else{'no'}),$g.Count,(Fmt (Median $pk)),(Fmt ($pk | Measure-Object -Minimum).Minimum),(Fmt ($pk | Measure-Object -Maximum).Maximum),(Fmt (Median $ev) 0))
    }
    M ""
    # Fixed part: `-d 0` (nothing but process start, session start, snapshot, shutdown), 5 runs each.
    M 'Fixed part (-d 0 --stats: loader, runtime, session, process snapshot, shutdown; peak working set at exit):'
    M ""
    M "| exe | median peak MB | min-max |"
    M "|---|---|---|"
    foreach($which in @('A','B')){
      $pk=@()
      foreach($rep in 1..5){
        $psi = New-Object Diagnostics.ProcessStartInfo $(if($which -eq 'A'){ $ExeA } else { $ExeB }),'-d 0 --stats'
        $psi.UseShellExecute=$false; $psi.RedirectStandardError=$true; $psi.RedirectStandardOutput=$true; $psi.CreateNoWindow=$true
        $p=[Diagnostics.Process]::Start($psi); $errTask=$p.StandardError.ReadToEndAsync(); $p.StandardOutput.ReadToEnd() | Out-Null; $p.WaitForExit()
        $st = Parse-Stats $errTask.Result
        if($p.ExitCode -eq 0 -and $null -ne $st.peak_ws_mb){ $pk += $st.peak_ws_mb }
      }
      M ("| {0} | {1} | {2}-{3} |" -f $which,(Fmt (Median $pk)),(Fmt ($pk | Measure-Object -Minimum).Minimum),(Fmt ($pk | Measure-Object -Maximum).Maximum))
    }
    M ""
    $Exe = $exeOrig; $script:UseStopFile = $true
  }
}
Flush-Summary

# ---- 60 s idle with a per-second memory log (where do the idle megabytes go?) --------------------
# Use a `--features mem-profile` build for the heap columns. The timeline CSV has one row per second.
if($Sections -contains 'idle60'){
  M "## Idle for 60 s with --mem-log (all ops, nothing printed: -p __none__)"
  $trace = Join-Path $scratch 'trace.jsonl'
  $a = @('-p','__none__','--json','-d','60','--stats','--output',$trace,'--mem-log',$memLogPath)
  $r = Run-Spy 'idle60' $a { Start-Process powershell -ArgumentList '-NoProfile','-Command','Start-Sleep 1' -PassThru -WindowStyle Hidden } 61
  $s = $r.stats
  M "- ambient events/s: $(Fmt ($s.total_ev/$s.window_s) 0); peak RAM (stats) $(Fmt $s.peak_ws_mb) MB; working set at exit $(Fmt $s.ws_mb) MB; private at exit $(Fmt $s.private_mb) MB; channel drops $(Fmt $s.dropped 0)"
  if($r.memlog){ M "- mem-log: max ws $(Fmt $r.memlog.ws_max) MB, last ws $(Fmt $r.memlog.ws_last) MB, private max $(Fmt $r.memlog.private_max) MB, heap live max $(Fmt $r.memlog.heap_max) MB (timeline: stats\timeline-idle60-$runId.csv)" }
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
      $restArgs = if($MemLog){ $v.a + @('--mem-log',$memLogPath) } else { $v.a }
      $r = Run-Spy ("rest-{0}-{1}" -f ($v.n -replace '[^\w]+','_'),$rep) $restArgs { Start-Process powershell -ArgumentList '-NoProfile','-Command','Start-Sleep 1' -PassThru -WindowStyle Hidden } 11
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
  if($BuildOnly.Count){ $configs = @($configs | Where-Object { $n=$_.n; @($BuildOnly | Where-Object { $n -like "($_)*" }).Count -gt 0 }) }
  M "| configuration | run | build s | exit | file events | registry events | process events | decode us/event | skipped or fast-closed before decode | drops | ETW lost | spyglass CPU s | spyglass peak RAM MB | peak queue MB |"
  M "|---|---|---|---|---|---|---|---|---|---|---|---|---|---|"
  $summ = @{}
  foreach($c in $configs){
    $times=@()
    foreach($rep in 1..$BuildReps){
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
  Remove-Item $memLogPath -ErrorAction SilentlyContinue
  $soakArgs = @('--json','--stats','-d',"$SoakSeconds",'--output',$trace)
  if($MemLog){ $soakArgs += @('--mem-log',$memLogPath) }
  $p = Spy-Start $soakArgs
  $rows=@(); $t0=Get-Date
  while(-not $p.HasExited){
    $s=Sample $p; $sz= if(Test-Path $trace){ (Get-Item $trace).Length } else { 0 }
    if($s){ $rows += [pscustomobject]@{ t=((Get-Date)-$t0).TotalSeconds; ws=$s.ws/1MB; peak=$s.peak/1MB; cpu=$s.cpu; out=$sz/1MB } }
    Start-Sleep -Seconds 1
  }
  $p.WaitForExit(60000) | Out-Null
  $err = Get-Content "$scratch\err.txt" -Raw -ErrorAction SilentlyContinue
  Save-Stats 'soak' $err
  $ml = Summarize-MemLog $memLogPath
  if($ml){ Save-Stats 'memlog-soak' $ml.text; $ml.timeline | Export-Csv "$out\stats\timeline-soak-$runId.csv" -NoTypeInformation }
  Remove-Item $memLogPath -ErrorAction SilentlyContinue
  $rows | Export-Csv "$out\stats\soak-samples-$runId.csv" -NoTypeInformation
  Remove-Item $trace -ErrorAction SilentlyContinue
  $st = Parse-Stats $err
  if($null -eq $st.window_s){ M "**NO STATS** from the soak run: spyglass did not exit gracefully (exit code $($p.ExitCode)); the numbers below that come from stats are invalid." }
  $ws = $rows | ForEach-Object { $_.ws }
  $firstWs = Median ($rows | Where-Object { $_.t -le 120 } | ForEach-Object { $_.ws })
  $lastWs  = Median ($rows | Where-Object { $_.t -ge ($SoakSeconds-120) } | ForEach-Object { $_.ws })
  $cpuS = ($rows | Select-Object -Last 1).cpu
  M "- spyglass exit code: $($p.ExitCode); output written: $(Fmt ($rows | Select-Object -Last 1).out 0) MB"
  # Least-squares slope of the working set between minutes 5 and 10 (the M5.1 flatness gate: |slope| <= 0.2 MB/min).
  $tail = @($rows | Where-Object { $_.t -ge 300 })
  $slope = $null
  if($tail.Count -ge 10){
    $n=$tail.Count; $sx=0.0;$sy=0.0;$sxy=0.0;$sxx=0.0
    foreach($r in $tail){ $x=$r.t/60.0; $sx+=$x; $sy+=$r.ws; $sxy+=$x*$r.ws; $sxx+=$x*$x }
    $den = $n*$sxx-$sx*$sx; if([math]::Abs($den) -gt 1e-9){ $slope = ($n*$sxy-$sx*$sy)/$den }
  }
  M "- working set slope, minutes 5-$([int]($SoakSeconds/60)): $(Fmt $slope 2) MB/min (least squares over $($tail.Count) 1-s samples)"
  if($ml){ M "- mem-log summary: stats\memlog-soak-$runId.txt (max ws $(Fmt $ml.ws_max) MB, private max $(Fmt $ml.private_max) MB)" }
  M "- samples: $($rows.Count) (every 1 s); working set MB: min $(Fmt ($ws | Measure-Object -Minimum).Minimum), median $(Fmt (Median $ws)), max $(Fmt ($ws | Measure-Object -Maximum).Maximum); peak working set at exit $(Fmt $st.peak_ws_mb) MB"
  M "- median working set of the first 2 minutes: $(Fmt $firstWs) MB; of the last 2 minutes: $(Fmt $lastWs) MB (growth $(Fmt ($lastWs-$firstWs)) MB)"
  M "- CPU: $(Fmt $cpuS 1) s over $SoakSeconds s ($(Fmt (100*$cpuS/$SoakSeconds) 2) % of one core); events: $(Fmt $st.total_ev 0) ($(Fmt ($st.total_ev/$st.window_s) 0)/s), channel drops $(Fmt $st.dropped 0), ETW lost $(Fmt $st.etw_lost 0), decode $(Fmt $st.us_per_event 2) us/event, peak queue $(Fmt $st.peak_queue_mb) MB"
  M ""
  $json.soak = @{ ws_first_2min=$firstWs; ws_last_2min=$lastWs; peak_ws_mb=$st.peak_ws_mb }
}

M "_Raw JSONL traces were deleted after the numbers were extracted; stats files in stats\ are scrubbed (user profile, host name)._"
Set-Content -Path "$out\$sumBase.md" -Value ($md -join "`r`n") -Encoding UTF8
$json | ConvertTo-Json -Depth 5 | ForEach-Object { Scrub $_ } | Set-Content -Path "$out\$sumBase.json" -Encoding UTF8
Remove-Item (Join-Path $scratch 'trace.jsonl') -ErrorAction SilentlyContinue
Set-Content -Path "$out\.done-$tag" -Value 'done'
