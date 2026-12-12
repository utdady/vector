<#
.SYNOPSIS
  Data-scale benchmark for Vector: seed 0 / 1k / 10k / 50k tasks into a THROWAWAY data folder,
  start the app against it, and record start time, idle memory and idle CPU (median of -Runs).
.DESCRIPTION
  Uses VECTOR_DATA_DIR so your real database is never touched, and kills only the process it started.
  Seeding uses `vector --import` (headless). The script cannot click through the UI, so it measures
  the default view. For the views that matter (Inbox, Goals, Upcoming), run it once, then repeat a
  size by hand: open that view in a sandbox build and sample with compare.ps1 -Only Vector.
  Needs a build that has `--import` and VECTOR_DATA_DIR (the scale-bench patch).
.EXAMPLE
  .\scale.ps1 -Runs 1 -Minutes 1 -Sizes 0,1000          # smoke test first
  .\scale.ps1 -RunCargoBench                             # full run + Cache::load microbench
.NOTES
  NOT run by its author. Memory is reported in MiB (PowerShell 1MB = 1 MiB).
#>
param(
  [string]$Exe = (Join-Path $PSScriptRoot "..\target\release\vector.exe"),
  [int[]]$Sizes = @(0, 1000, 10000, 50000),
  [int]$Runs = 3,
  [int]$Minutes = 3,
  [int]$IntervalSec = 5,
  [int]$SettleSec = 30,
  [string]$OutDir = ".\results",
  [switch]$RunCargoBench
)
$Exe = (Resolve-Path $Exe).Path
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
$OutDir = (Resolve-Path $OutDir).Path
$Sandbox = Join-Path $env:TEMP "vector-scale"
$cores = [Environment]::ProcessorCount

function Med($a) {
  $s = @($a | Where-Object { $null -ne $_ } | Sort-Object)
  if ($s.Count -eq 0) { return $null }
  $m = [int][math]::Floor($s.Count / 2)
  if ($s.Count % 2) { $s[$m] } else { ($s[$m - 1] + $s[$m]) / 2 }
}
function Mean($a) {
  $x = @($a)
  if ($x.Count -eq 0) { 0 } else { ($x | Measure-Object -Average).Average }
}

function New-BenchTemplate([int]$TaskCount, [string]$Path) {
  # Avoid $n / $Sizes — PowerShell foreach variables are script-scoped and collide.
  $per = 200
  $goalCount = [int][math]::Ceiling($TaskCount / $per)
  $cats = "Career", "Education", "Fitness", "Personal", "Finance", "Social"
  $prio = "high", "medium", "low"
  $start = Get-Date
  $list = for ($g = 1; $g -le $goalCount; $g++) {
    $perGoal = [math]::Min($per, $TaskCount - ($g - 1) * $per)
    $taskRows = for ($t = 1; $t -le $perGoal; $t++) {
      @{ title = "Bench g$g task $t"; due_date = $start.AddDays($t % 90).ToString("yyyy-MM-dd"); priority = $prio[$t % 3] }
    }
    @{ title = "Bench goal $g"; category = $cats[$g % $cats.Count]; plan_days = 90
       milestones = @(@{ day = 30; title = "Milestone 30" })
       metrics = @(@{ name = "Metric $g"; unit = "u"; baseline = 0; target = 100; direction = "up" })
       habits = @(@{ name = "Habit $g"; target_per_week = 5 }); tasks = @($taskRows) }
  }
  $json = @{ version = 2; goals = @($list) } | ConvertTo-Json -Depth 8 -Compress
  [System.IO.File]::WriteAllText($Path, $json, (New-Object System.Text.UTF8Encoding($false)))  # no BOM
}
function Get-TreeFromPid([int]$RootPid) {
  $all = Get-CimInstance Win32_Process | Select-Object ProcessId, ParentProcessId
  $ids = New-Object 'System.Collections.Generic.HashSet[int]'; [void]$ids.Add($RootPid)
  do {
    $added = $false
    foreach ($p in $all) {
      if ($ids.Contains([int]$p.ParentProcessId) -and -not $ids.Contains([int]$p.ProcessId)) {
        [void]$ids.Add([int]$p.ProcessId); $added = $true
      }
    }
  } while ($added)
  @(Get-Process -Id ([int[]]@($ids)) -ErrorAction SilentlyContinue)
}
function Measure-Window([int]$RootPid, [int]$Seconds, [int]$Interval) {
  $prev = @{}; $cpuTotal = 0.0; $wall = 0.0; $ws = @(); $pv = @(); $maxProcs = 0
  $last = Get-Date; $end = $last.AddSeconds($Seconds)
  while ((Get-Date) -lt $end) {
    $procs = Get-TreeFromPid $RootPid
    $now = Get-Date; $dt = ($now - $last).TotalSeconds; $last = $now
    $cur = @{}; $delta = 0.0
    foreach ($p in $procs) {
      try { $c = $p.TotalProcessorTime.TotalSeconds } catch { continue }
      $cur[$p.Id] = $c
      if ($prev.ContainsKey($p.Id)) { $delta += [math]::Max(0, $c - $prev[$p.Id]) }
    }
    if ($prev.Count -gt 0 -and $dt -gt 0) { $cpuTotal += $delta; $wall += $dt }
    $prev = $cur
    $ws += (($procs | Measure-Object WorkingSet64 -Sum).Sum / 1MB)
    $pv += (($procs | Measure-Object PrivateMemorySize64 -Sum).Sum / 1MB)
    $maxProcs = [math]::Max($maxProcs, $procs.Count)
    Start-Sleep -Seconds $Interval
  }
  [pscustomobject]@{
    cpu = $(if ($wall -gt 0) { $cpuTotal / $wall / $cores * 100 } else { 0 })
    ws = (Mean $ws); pv = (Mean $pv); procs = $maxProcs
  }
}

$rows = @(); $flat = @()
try {
  foreach ($taskCount in $Sizes) {
    $dir = Join-Path $Sandbox "n$taskCount"
    if (Test-Path $dir) { Remove-Item -Recurse -Force $dir }
    New-Item -ItemType Directory -Force -Path $dir | Out-Null
    $env:VECTOR_DATA_DIR = $dir
    $importS = 0
    if ($taskCount -gt 0) {
      $tpl = Join-Path $dir "seed.json"; New-BenchTemplate $taskCount $tpl
      $sw = [Diagnostics.Stopwatch]::StartNew()
      $imp = Start-Process -FilePath $Exe -ArgumentList @("--import", "`"$tpl`"") -Wait -PassThru -NoNewWindow `
        -RedirectStandardOutput (Join-Path $dir "import.out") -RedirectStandardError (Join-Path $dir "import.err")
      $importS = [math]::Round($sw.Elapsed.TotalSeconds, 1)
      if ($imp.ExitCode -ne 0) {
        Write-Warning "Import failed for $taskCount tasks: $(Get-Content (Join-Path $dir 'import.err') -Raw)"
        continue
      }
    }
    $appRuns = @()
    for ($r = 1; $r -le $Runs; $r++) {
      Write-Host "== $taskCount tasks, run $r/$Runs"
      $sw = [Diagnostics.Stopwatch]::StartNew()
      $proc = Start-Process -FilePath $Exe -PassThru
      while ($sw.Elapsed.TotalSeconds -lt 60) {
        $proc.Refresh()
        if ($proc.MainWindowHandle -ne [IntPtr]::Zero) { break }
        Start-Sleep -Milliseconds 10
      }
      $startMs = [int]$sw.Elapsed.TotalMilliseconds
      Start-Sleep -Seconds $SettleSec
      $m = Measure-Window $proc.Id ($Minutes * 60) $IntervalSec
      Stop-Process -Id $proc.Id -Force -ErrorAction SilentlyContinue
      Start-Sleep -Seconds 3
      $appRuns += [pscustomobject]@{ start = $startMs; ws = $m.ws; pv = $m.pv; cpu = $m.cpu; procs = $m.procs }
      $flat += [pscustomobject]@{
        tasks = $taskCount; run = $r; start_ms = $startMs
        ws_mib = [math]::Round($m.ws, 1); private_mib = [math]::Round($m.pv, 1)
        cpu_pct = [math]::Round($m.cpu, 4)
      }
    }
    $dbMiB = [math]::Round(((Get-ChildItem $dir -Filter "vector.db*" | Measure-Object Length -Sum).Sum) / 1MB, 1)
    $rows += "| {0:N0} | {1} | {2} | {3} | {4:N1} | {5:N1} | {6:N3} | {7} |" -f $taskCount, $dbMiB, $importS,
      [int](Med ($appRuns | ForEach-Object { $_.start })),
      (Med ($appRuns | ForEach-Object { $_.ws })),
      (Med ($appRuns | ForEach-Object { $_.pv })),
      (Med ($appRuns | ForEach-Object { $_.cpu })),
      (($appRuns | ForEach-Object { $_.procs } | Measure-Object -Maximum).Maximum)
  }
}
finally { Remove-Item Env:VECTOR_DATA_DIR -ErrorAction SilentlyContinue }

$flat | Export-Csv -NoTypeInformation -Path (Join-Path $OutDir "scale-runs.csv")
$md = @(
  "| Tasks | DB MiB | Import s | Start ms | GUI idle WS MiB | Idle private MiB | Idle CPU % | Procs |",
  "|---|---|---|---|---|---|---|---|"
) + $rows
$md | Set-Content -Encoding utf8 (Join-Path $OutDir "scale-table.md")
$md | ForEach-Object { Write-Host $_ }
Write-Host "`nMachine: $((Get-CimInstance Win32_Processor | Select-Object -First 1).Name), $([math]::Round((Get-CimInstance Win32_ComputerSystem).TotalPhysicalMemory/1GB,1)) GB"
if ($RunCargoBench) {
  Push-Location (Join-Path $PSScriptRoot "..")
  cargo test --release perf_ -- --ignored --nocapture 2>&1 | Tee-Object -FilePath (Join-Path $OutDir "perf.txt")
  Pop-Location
}
