<#
.SYNOPSIS
  Seed N open tasks all due today into a throwaway VECTOR_DATA_DIR, open Inbox, sample idle MiB/CPU.
.EXAMPLE
  .\inbox-at.ps1 -Tasks 10000 -Minutes 3 -Runs 1
.NOTES
  Sets every task due_date to today so Inbox "Due today" holds the full open set.
  Uses VECTOR_SCREEN=inbox (requires a build that reads that env).
#>
param(
  [string]$Exe = (Join-Path $PSScriptRoot "..\target\release\vector.exe"),
  [int]$Tasks = 10000,
  [int]$Minutes = 3,
  [int]$Runs = 1,
  [int]$SettleSec = 30,
  [string]$OutDir = ".\results"
)
$ErrorActionPreference = "Stop"
$Exe = (Resolve-Path $Exe).Path
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
$OutDir = (Resolve-Path $OutDir).Path
$Sandbox = Join-Path $env:TEMP "vector-inbox-at"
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
  $per = 200
  $goalCount = [int][math]::Ceiling($TaskCount / $per)
  $cats = "Career", "Education", "Fitness", "Personal", "Finance", "Social"
  $prio = "high", "medium", "low"
  $today = (Get-Date).ToString("yyyy-MM-dd")
  $list = for ($g = 1; $g -le $goalCount; $g++) {
    $perGoal = [math]::Min($per, $TaskCount - ($g - 1) * $per)
    $taskRows = for ($t = 1; $t -le $perGoal; $t++) {
      @{ title = "InboxBench g$g task $t"; due_date = $today; priority = $prio[$t % 3] }
    }
    @{ title = "Inbox bench goal $g"; category = $cats[$g % $cats.Count]; plan_days = 90
       milestones = @(@{ day = 30; title = "M30" })
       metrics = @(@{ name = "M$g"; unit = "u"; baseline = 0; target = 100; direction = "up" })
       habits = @(@{ name = "H$g"; target_per_week = 5 }); tasks = @($taskRows) }
  }
  $json = @{ version = 2; goals = @($list) } | ConvertTo-Json -Depth 8 -Compress
  [System.IO.File]::WriteAllText($Path, $json, (New-Object System.Text.UTF8Encoding($false)))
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

if (Test-Path $Sandbox) { Remove-Item -Recurse -Force $Sandbox }
New-Item -ItemType Directory -Force -Path $Sandbox | Out-Null
$tpl = Join-Path $Sandbox "inbox.json"
Write-Host "Seeding $Tasks tasks (all due today)..."
New-BenchTemplate $Tasks $tpl
$env:VECTOR_DATA_DIR = $Sandbox
& $Exe --import $tpl
if ($LASTEXITCODE -ne 0) { throw "import failed: $LASTEXITCODE" }

# Ensure due today even if import normalized dates
$db = Join-Path $Sandbox "vector.db"
if (-not (Test-Path $db)) {
  $db = Get-ChildItem $Sandbox -Filter "*.db" -Recurse | Select-Object -First 1 -ExpandProperty FullName
}
if ($db) {
  $today = (Get-Date).ToString("yyyy-MM-dd")
  python -c "import sqlite3; c=sqlite3.connect(r'$db'); c.execute('UPDATE tasks SET due_date=?', ('$today',)); c.commit(); print('updated', c.total_changes)"
}

$env:VECTOR_SCREEN = "inbox"
$starts = @(); $cpus = @(); $wss = @(); $pvs = @()
try {
  for ($r = 1; $r -le $Runs; $r++) {
    Write-Host "Run $r/$Runs Inbox@$Tasks..."
    $sw = [Diagnostics.Stopwatch]::StartNew()
    $p = Start-Process -FilePath $Exe -PassThru
    while ($sw.ElapsedMilliseconds -lt 20000 -and -not $p.MainWindowHandle) { Start-Sleep -Milliseconds 100 }
    $starts += $sw.ElapsedMilliseconds
    Start-Sleep -Seconds $SettleSec
    $m = Measure-Window $p.Id ($Minutes * 60) 5
    $cpus += $m.cpu; $wss += $m.ws; $pvs += $m.pv
    Stop-Process -Id $p.Id -Force -ErrorAction SilentlyContinue
    Start-Sleep -Seconds 2
  }
} finally {
  Remove-Item Env:VECTOR_SCREEN -ErrorAction SilentlyContinue
  Remove-Item Env:VECTOR_DATA_DIR -ErrorAction SilentlyContinue
}

$cpuMed = Med $cpus
$cpuLabel = if ($cpuMed -lt 0.05) { "below resolution" } else { ("{0:N3}" -f $cpuMed) }
$line = "Inbox@$Tasks open (due today) | start_med_ms=$(Med $starts) | idle_WS_MiB=$([math]::Round((Med $wss),1)) | private_MiB=$([math]::Round((Med $pvs),1)) | CPU%=$cpuLabel | runs=$Runs minutes=$Minutes"
Write-Host $line
$out = Join-Path $OutDir ("inbox-at-{0}-{1}.txt" -f $Tasks, (Get-Date -Format "yyyyMMdd-HHmmss"))
Set-Content -Path $out -Value $line -Encoding utf8
Write-Host "wrote $out"
