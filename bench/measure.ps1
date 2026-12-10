<#
.SYNOPSIS
  Measure cold start, idle CPU and memory of a desktop app, counting the whole process tree.
.EXAMPLE
  .\measure.ps1 -Exe "C:\path\vector.exe" -Label vector-idle -Minutes 10
  .\measure.ps1 -Exe "C:\path\vector.exe" -Label vector-min -Minutes 10 -Minimize
  .\measure.ps1 -Name "Todoist" -Label todoist-idle -Minutes 10     # app already running
.NOTES
  Test once on your machine before trusting numbers.
  Run from a normal (non-elevated) PowerShell. Leave the mouse and keyboard alone while sampling.
#>
param(
  [string]$Exe,
  [string]$Name,
  [string]$Label = "run",
  [int]$Minutes = 10,
  [int]$IntervalSec = 5,
  [int]$SettleSec = 30,
  [switch]$Minimize,
  [switch]$KeepRunning,
  [string]$OutDir = ".\results"
)
if (-not $Exe -and -not $Name) { throw "Give -Exe (start it) or -Name (already running)." }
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
  if ($s.Count -eq 0) { return [pscustomobject]@{ mean = 0; p95 = 0; max = 0 } }
  $i = [math]::Min($s.Count - 1, [int][math]::Ceiling(0.95 * $s.Count) - 1)
  [pscustomobject]@{
    mean = [math]::Round(($s | Measure-Object -Average).Average, 3)
    p95  = [math]::Round($s[$i], 3)
    max  = [math]::Round($s[$s.Count - 1], 3)
  }
}

$coldMs = $null; $exeMB = $null; $rootProc = $null
if ($Exe) {
  $exeMB = [math]::Round((Get-Item $Exe).Length / 1MB, 2)
  $sw = [Diagnostics.Stopwatch]::StartNew()
  $rootProc = Start-Process -FilePath $Exe -PassThru
  while ($sw.Elapsed.TotalSeconds -lt 30) {
    $rootProc.Refresh()
    if ($rootProc.MainWindowHandle -ne [IntPtr]::Zero) { break }
    Start-Sleep -Milliseconds 10
  }
  $coldMs = [int]$sw.Elapsed.TotalMilliseconds
  $roots = @($rootProc.Id)
} else {
  $roots = @(Get-Process -Name $Name -ErrorAction Stop | ForEach-Object { $_.Id })
}

Write-Host "Settling for $SettleSec s..."
Start-Sleep -Seconds $SettleSec
if ($Minimize -and $rootProc) {
  $rootProc.Refresh()
  [void][Win32Show]::ShowWindowAsync($rootProc.MainWindowHandle, 6)  # SW_MINIMIZE
  Start-Sleep -Seconds 5
}

$cores = [Environment]::ProcessorCount
$n = [int]([math]::Floor($Minutes * 60 / $IntervalSec))
$rows = @()
$prevCpu = $null; $prevT = $null
for ($k = 0; $k -lt $n; $k++) {
  $ids = Get-TreeIds $roots
  $procs = @(Get-Process -Id @($ids) -ErrorAction SilentlyContinue)
  $cpu = ($procs | ForEach-Object { $_.TotalProcessorTime.TotalSeconds } | Measure-Object -Sum).Sum
  $ws  = ($procs | Measure-Object WorkingSet64 -Sum).Sum
  $pv  = ($procs | Measure-Object PrivateMemorySize64 -Sum).Sum
  $now = Get-Date
  if ($null -ne $prevCpu) {
    $pct = [math]::Max(0, ($cpu - $prevCpu) / (($now - $prevT).TotalSeconds) / $cores * 100)
    $rows += [pscustomobject]@{
      t_sec = [int]($k * $IntervalSec); procs = $procs.Count
      cpu_pct = [math]::Round($pct, 3)
      working_set_mb = [math]::Round($ws / 1MB, 1)
      private_mb = [math]::Round($pv / 1MB, 1)
    }
  }
  $prevCpu = $cpu; $prevT = $now
  Start-Sleep -Seconds $IntervalSec
}

$rows | Export-Csv -NoTypeInformation -Path (Join-Path $OutDir "$Label-samples.csv")
$cpuS = Stat ($rows.cpu_pct); $wsS = Stat ($rows.working_set_mb); $pvS = Stat ($rows.private_mb)
$sum = [pscustomobject]@{
  label = $Label; when = (Get-Date -Format s); minutes = $Minutes; minimized = [bool]$Minimize
  exe_mb = $exeMB; cold_start_ms = $coldMs; processes = ($rows | Select-Object -Last 1).procs
  cpu_mean_pct = $cpuS.mean; cpu_p95_pct = $cpuS.p95; cpu_max_pct = $cpuS.max
  ws_mean_mb = $wsS.mean; ws_max_mb = $wsS.max; private_mean_mb = $pvS.mean; private_max_mb = $pvS.max
  cpu = (Get-CimInstance Win32_Processor | Select-Object -First 1).Name
  ram_gb = [math]::Round((Get-CimInstance Win32_ComputerSystem).TotalPhysicalMemory / 1GB, 1)
  os = (Get-CimInstance Win32_OperatingSystem).Caption
}
$sum | Export-Csv -NoTypeInformation -Append -Path (Join-Path $OutDir "summary.csv")
$sum | Format-List
if ($rootProc -and -not $KeepRunning) { Stop-Process -Id $rootProc.Id -Force -ErrorAction SilentlyContinue }
