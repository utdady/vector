<#
.SYNOPSIS
  Measure start time, idle CPU and memory of a desktop app (whole process tree), in MiB.
.EXAMPLE
  .\measure.ps1 -Exe "..\target\release\vector.exe" -Label s2 -Minutes 10 -Runs 3
  .\measure.ps1 -Exe "..\target\release\vector.exe" -Label s3 -Minutes 10 -Minimize -Runs 3
  .\measure.ps1 -Name "Todoist" -Label todoist-idle -Minutes 10   # app already running
.NOTES
  Run 1's start_ms is "first start" (window handle, not first paint; reboot for a true cold start).
  Runs 2+ are warm. CPU is total CPU seconds / wall / cores (resolves below a single 1% sample).
  PowerShell's 1MB is a MiB; columns are labelled MiB.
#>
param(
  [string]$Exe,
  [string]$Name,
  [string]$Label = "run",
  [int]$Minutes = 10,
  [int]$IntervalSec = 5,
  [int]$SettleSec = 30,
  [int]$Runs = 1,
  [switch]$Minimize,
  [switch]$KeepRunning,
  [string]$OutDir = ".\results"
)
if (-not $Exe -and -not $Name) { throw "Give -Exe (start it) or -Name (already running)." }
if ($Runs -lt 1) { throw "-Runs must be >= 1" }
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
$OutDir = (Resolve-Path $OutDir).Path

Add-Type @"
using System; using System.Runtime.InteropServices;
public class Win32Show { [DllImport("user32.dll")] public static extern bool ShowWindowAsync(IntPtr h, int c); }
"@

function Get-TreeIds([int[]]$RootPids) {
  $all = Get-CimInstance Win32_Process | Select-Object ProcessId, ParentProcessId
  $ids = New-Object 'System.Collections.Generic.HashSet[int]'
  foreach ($r in $RootPids) { [void]$ids.Add($r) }
  $added = $true
  while ($added) {
    $added = $false
    foreach ($p in $all) {
      if ($ids.Contains([int]$p.ParentProcessId) -and -not $ids.Contains([int]$p.ProcessId)) {
        [void]$ids.Add([int]$p.ProcessId); $added = $true
      }
    }
  }
  return ,$ids
}

function Stat($values) {
  $s = @($values | Sort-Object)
  if ($s.Count -eq 0) { return [pscustomobject]@{ mean = 0; p95 = 0; max = 0; min = 0; median = 0 } }
  $i = [math]::Min($s.Count - 1, [int][math]::Ceiling(0.95 * $s.Count) - 1)
  $m = [int][math]::Floor($s.Count / 2)
  $med = if ($s.Count % 2) { $s[$m] } else { ($s[$m - 1] + $s[$m]) / 2 }
  [pscustomobject]@{
    mean = [math]::Round(($s | Measure-Object -Average).Average, 3)
    p95  = [math]::Round($s[$i], 3)
    max  = [math]::Round($s[$s.Count - 1], 3)
    min  = [math]::Round($s[0], 3)
    median = [math]::Round($med, 3)
  }
}

function Measure-Once([string]$runLabel, [int]$runIndex) {
  $startMs = $null; $exeMiB = $null; $rootProc = $null; $roots = @()
  if ($Exe) {
    $exeMiB = [math]::Round((Get-Item $Exe).Length / 1MB, 2)
    if ($runIndex -gt 1) {
      Get-Process -Name ([IO.Path]::GetFileNameWithoutExtension($Exe)) -ErrorAction SilentlyContinue |
        Stop-Process -Force -ErrorAction SilentlyContinue
      Start-Sleep -Seconds 2
    }
    $sw = [Diagnostics.Stopwatch]::StartNew()
    $rootProc = Start-Process -FilePath $Exe -PassThru
    while ($sw.Elapsed.TotalSeconds -lt 30) {
      $rootProc.Refresh()
      if ($rootProc.MainWindowHandle -ne [IntPtr]::Zero) { break }
      Start-Sleep -Milliseconds 10
    }
    $startMs = [int]$sw.Elapsed.TotalMilliseconds
    $roots = @($rootProc.Id)
  } else {
    $roots = @(Get-Process -Name $Name -ErrorAction Stop | ForEach-Object { $_.Id })
  }

  Write-Host "Settling for $SettleSec s ($runLabel)..."
  Start-Sleep -Seconds $SettleSec
  if ($Minimize -and $rootProc) {
    $rootProc.Refresh()
    [void][Win32Show]::ShowWindowAsync($rootProc.MainWindowHandle, 6)
    Start-Sleep -Seconds 5
  }

  $cores = [Environment]::ProcessorCount
  $n = [int]([math]::Floor($Minutes * 60 / $IntervalSec))
  $rows = @()
  $prevCpu = $null; $prevT = $null
  $cpuTotal = 0.0; $wallTotal = 0.0
  for ($k = 0; $k -lt $n; $k++) {
    $ids = Get-TreeIds $roots
    $procs = @(Get-Process -Id @($ids) -ErrorAction SilentlyContinue)
    $cpu = ($procs | ForEach-Object { $_.TotalProcessorTime.TotalSeconds } | Measure-Object -Sum).Sum
    $ws  = ($procs | Measure-Object WorkingSet64 -Sum).Sum
    $pv  = ($procs | Measure-Object PrivateMemorySize64 -Sum).Sum
    $now = Get-Date
    if ($null -ne $prevCpu) {
      $dt = ($now - $prevT).TotalSeconds
      $delta = [math]::Max(0, $cpu - $prevCpu)
      if ($dt -gt 0) {
        $cpuTotal += $delta; $wallTotal += $dt
        $pct = $delta / $dt / $cores * 100
        $rows += [pscustomobject]@{
          t_sec = [int]($k * $IntervalSec); procs = $procs.Count
          cpu_pct = [math]::Round($pct, 4)
          working_set_mib = [math]::Round($ws / 1MB, 1)
          private_mib = [math]::Round($pv / 1MB, 1)
        }
      }
    }
    $prevCpu = $cpu; $prevT = $now
    Start-Sleep -Seconds $IntervalSec
  }

  $rows | Export-Csv -NoTypeInformation -Path (Join-Path $OutDir "$runLabel-samples.csv")
  $cpuWindow = if ($wallTotal -gt 0) { [math]::Round($cpuTotal / $wallTotal / $cores * 100, 4) } else { 0 }
  $cpuS = Stat ($rows.cpu_pct); $wsS = Stat ($rows.working_set_mib); $pvS = Stat ($rows.private_mib)
  $kind = if ($runIndex -eq 1) { "first_start" } else { "warm" }
  $sum = [pscustomobject]@{
    label = $runLabel; run = $runIndex; start_kind = $kind
    when = (Get-Date -Format s); minutes = $Minutes; minimized = [bool]$Minimize
    exe_mib = $exeMiB; start_ms = $startMs; processes = ($rows | Select-Object -Last 1).procs
    cpu_window_pct = $cpuWindow
    cpu_sample_mean_pct = $cpuS.mean; cpu_sample_p95_pct = $cpuS.p95; cpu_sample_max_pct = $cpuS.max
    ws_mean_mib = $wsS.mean; ws_max_mib = $wsS.max; private_mean_mib = $pvS.mean; private_max_mib = $pvS.max
    cpu = (Get-CimInstance Win32_Processor | Select-Object -First 1).Name
    ram_gb = [math]::Round((Get-CimInstance Win32_ComputerSystem).TotalPhysicalMemory / 1GB, 1)
    os = (Get-CimInstance Win32_OperatingSystem).Caption
  }
  $sum | Export-Csv -NoTypeInformation -Append -Path (Join-Path $OutDir "summary.csv")
  $sum | Format-List
  if ($rootProc -and -not $KeepRunning) {
    Stop-Process -Id $rootProc.Id -Force -ErrorAction SilentlyContinue
    Start-Sleep -Seconds 2
  }
  return $sum
}

$all = @()
for ($r = 1; $r -le $Runs; $r++) {
  $runLabel = if ($Runs -eq 1) { $Label } else { "$Label-r$r" }
  Write-Host "== $Label run $r/$Runs"
  $all += Measure-Once $runLabel $r
}

if ($Runs -gt 1) {
  $starts = @($all | ForEach-Object { $_.start_ms } | Where-Object { $null -ne $_ })
  $warm = @($all | Where-Object { $_.run -gt 1 } | ForEach-Object { $_.start_ms })
  $ws = Stat ($all.ws_mean_mib)
  $cpu = Stat ($all.cpu_window_pct)
  Write-Host ""
  Write-Host "Aggregate $Label ($Runs runs):"
  Write-Host ("  first_start_ms = {0}" -f $all[0].start_ms)
  if ($warm.Count) {
    $w = Stat $warm
    Write-Host ("  warm_start_ms median={0} min={1} max={2}" -f $w.median, $w.min, $w.max)
  }
  Write-Host ("  idle_cpu_window_pct median={0} (below ~0.05 is typically below sample resolution)" -f $cpu.median)
  Write-Host ("  ws_mean_mib median={0} min={1} max={2}" -f $ws.median, $ws.min, $ws.max)
}
