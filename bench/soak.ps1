<#
.SYNOPSIS
  Long soak: sample Vector's process tree every N minutes and flag Working Set / private growth.
.EXAMPLE
  .\soak.ps1 -Exe ..\target\release\vector.exe -Hours 8 -Minimize
  .\soak.ps1 -Exe ..\target\release\vector.exe -Hours 0.05 -DataDir .\results\_soak_smoke   # ~3 min smoke
.NOTES
  Writes series CSV + summary. Exit 1 if WS growth (last − first) exceeds -GrowthMiB (default 20).
  Uses VECTOR_DATA_DIR when -DataDir is set. Same tree/MiB rules as measure.ps1 / scale.ps1.
#>
param(
  [Parameter(Mandatory)][string]$Exe,
  [double]$Hours = 8,
  [int]$IntervalMin = 1,
  [int]$SettleSec = 30,
  [double]$GrowthMiB = 20,
  [switch]$Minimize,
  [string]$DataDir,
  [string]$Label = "s5",
  [string]$OutDir = ".\results"
)
if ($Hours -le 0) { throw "-Hours must be > 0" }
if ($IntervalMin -lt 1) { throw "-IntervalMin must be >= 1" }
if (-not (Test-Path -LiteralPath $Exe)) { throw "Exe not found: $Exe" }
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
$OutDir = (Resolve-Path $OutDir).Path
$stamp = Get-Date -Format "yyyyMMdd-HHmmss"
$seriesPath = Join-Path $OutDir ("soak-{0}-{1}.csv" -f $Label, $stamp)
$summaryPath = Join-Path $OutDir ("soak-{0}-{1}-summary.txt" -f $Label, $stamp)

Add-Type @"
using System; using System.Runtime.InteropServices;
public class Win32Soak { [DllImport("user32.dll")] public static extern bool ShowWindowAsync(IntPtr h, int c); }
"@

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

function Get-TreeMem([int]$RootPid) {
  $procs = Get-TreeFromPid $RootPid
  if (-not $procs -or $procs.Count -eq 0) { return $null }
  [pscustomobject]@{
    ws = ($procs | Measure-Object WorkingSet64 -Sum).Sum / 1MB
    pv = ($procs | Measure-Object PrivateMemorySize64 -Sum).Sum / 1MB
    procs = $procs.Count
  }
}

$envBackup = $env:VECTOR_DATA_DIR
if ($DataDir) {
  New-Item -ItemType Directory -Force -Path $DataDir | Out-Null
  $env:VECTOR_DATA_DIR = (Resolve-Path $DataDir).Path
}

$proc = $null
$exitCode = 0
try {
  $sw = [Diagnostics.Stopwatch]::StartNew()
  $proc = Start-Process -FilePath $Exe -PassThru
  while ($sw.ElapsedMilliseconds -lt 15000 -and -not $proc.MainWindowHandle) { Start-Sleep -Milliseconds 100 }
  $startMs = $sw.ElapsedMilliseconds
  if ($Minimize -and $proc.MainWindowHandle) { [void][Win32Soak]::ShowWindowAsync($proc.MainWindowHandle, 6) }
  Start-Sleep -Seconds $SettleSec

  "t_min,ws_mib,private_mib,procs,flag" | Set-Content -Path $seriesPath -Encoding utf8
  $samples = @()
  $end = (Get-Date).AddHours($Hours)
  $t0 = Get-Date
  Write-Host ("soak start: pid={0} hours={1} interval={2}m growth_flag>{3} MiB series={4}" -f `
    $proc.Id, $Hours, $IntervalMin, $GrowthMiB, $seriesPath)

  while ((Get-Date) -lt $end) {
    if ($proc.HasExited) { throw "Vector exited early (code $($proc.ExitCode))" }
    $m = Get-TreeMem $proc.Id
    if (-not $m) { throw "Process tree gone" }
    $tMin = [math]::Round(((Get-Date) - $t0).TotalMinutes, 2)
    $flag = ""
    if ($samples.Count -gt 0) {
      $base = $samples[0]
      $dWs = $m.ws - $base.ws
      $dPv = $m.pv - $base.pv
      if ($dWs -gt $GrowthMiB -or $dPv -gt $GrowthMiB) { $flag = "GROWTH" }
    }
    $line = "{0},{1:N1},{2:N1},{3},{4}" -f $tMin, $m.ws, $m.pv, $m.procs, $flag
    Add-Content -Path $seriesPath -Value $line -Encoding utf8
    Write-Host $line
    $samples += $m
    $next = (Get-Date).AddMinutes($IntervalMin)
    while ((Get-Date) -lt $next -and (Get-Date) -lt $end) {
      if ($proc.HasExited) { throw "Vector exited during wait" }
      Start-Sleep -Seconds 5
    }
  }

  $first = $samples[0]; $last = $samples[-1]
  $dWs = $last.ws - $first.ws; $dPv = $last.pv - $first.pv
  $grew = ($dWs -gt $GrowthMiB) -or ($dPv -gt $GrowthMiB)
  $summary = @"
label=$Label
start_ms=$startMs
samples=$($samples.Count)
first_ws_mib=$([math]::Round($first.ws,1))
first_private_mib=$([math]::Round($first.pv,1))
last_ws_mib=$([math]::Round($last.ws,1))
last_private_mib=$([math]::Round($last.pv,1))
delta_ws_mib=$([math]::Round($dWs,1))
delta_private_mib=$([math]::Round($dPv,1))
growth_flag_mib=$GrowthMiB
grew=$grew
series=$seriesPath
"@
  Set-Content -Path $summaryPath -Value $summary -Encoding utf8
  Write-Host $summary
  if ($grew) {
    Write-Warning ("Growth over {0} MiB (WS Δ={1:N1} private Δ={2:N1})" -f $GrowthMiB, $dWs, $dPv)
    $exitCode = 1
  } else {
    Write-Host "OK: no growth flag"
  }
} finally {
  if ($proc -and -not $proc.HasExited) { Stop-Process -Id $proc.Id -Force -ErrorAction SilentlyContinue }
  if ($null -ne $envBackup) { $env:VECTOR_DATA_DIR = $envBackup } else { Remove-Item Env:VECTOR_DATA_DIR -ErrorAction SilentlyContinue }
}
exit $exitCode
