<#
.SYNOPSIS
  Long soak: sample Vector's process tree every N minutes and flag Working Set / private growth.
.EXAMPLE
  .\soak.ps1 -Exe ..\target\release\vector.exe -Hours 8 -Minimize
  .\soak.ps1 -Exe ..\target\release\vector.exe -Hours 0.05 -DataDir .\results\_soak_smoke   # ~3 min smoke
.NOTES
  Writes series CSV + summary (peak + MiB/h slope). Exit 1 if last−first exceeds -GrowthMiB
  (default 20), or if private slope exceeds -SlopeMiBPerHour (default 2) on runs of 1h+.
  Slope uses private bytes (WS is trimmed when minimized). First 10% of samples are warm-up.
  Uses VECTOR_DATA_DIR when -DataDir is set. Same tree/MiB rules as measure.ps1 / scale.ps1.
  Copies -Exe to a temp `vector-soak-*.exe` so the release binary stays unlocked for rebuilds and
  so compare.ps1 kill-by-name (`vector`) cannot take the soak down. Prefer -DataDir: with
  VECTOR_DATA_DIR set, Vector skips HKCU/protocol/Task Scheduler registration entirely.
  Starts the copy via Win32_Process.Create + cmd start so an IDE/agent job object closing does
  not kill the soak (earlier overnight runs died when the host went away).
#>
param(
  [Parameter(Mandatory)][string]$Exe,
  [double]$Hours = 8,
  [int]$IntervalMin = 1,
  [int]$SettleSec = 30,
  [double]$GrowthMiB = 20,
  [double]$SlopeMiBPerHour = 2,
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
$utf8Bom = New-Object System.Text.UTF8Encoding $true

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

function Get-SlopePerHour($rows, [string]$YProp) {
  # Least-squares slope of Y vs t_min (minutes), then * 60 → MiB/h. Needs ≥2 points.
  if ($null -eq $rows -or @($rows).Count -lt 2) { return $null }
  $list = @($rows)
  $mx = ($list | Measure-Object t_min -Average).Average
  $my = ($list | ForEach-Object { $_.$YProp } | Measure-Object -Average).Average
  $num = 0.0; $den = 0.0
  foreach ($r in $list) {
    $dx = [double]$r.t_min - $mx
    $num += $dx * ([double]$r.$YProp - $my)
    $den += $dx * $dx
  }
  if ($den -eq 0) { return 0.0 }
  return ($num / $den) * 60.0
}
function Show-CrashLogTail([string]$Dir) {
  if (-not $Dir) { return }
  $p = Join-Path $Dir "crash.log"
  if (Test-Path -LiteralPath $p) {
    Write-Host "--- crash.log (tail) ---"
    Get-Content -LiteralPath $p -Tail 40
  } else {
    Write-Host "no crash.log under $Dir"
  }
}
function Fail-Soak([string]$Msg) {
  if ($DataDir) { Show-CrashLogTail ((Resolve-Path -LiteralPath $DataDir -ErrorAction SilentlyContinue).Path) }
  throw $Msg
}

$envBackup = $env:VECTOR_DATA_DIR
if ($DataDir) {
  New-Item -ItemType Directory -Force -Path $DataDir | Out-Null
  $env:VECTOR_DATA_DIR = (Resolve-Path $DataDir).Path
}

$proc = $null
$exitCode = 0
$runExe = $null
try {
  $Exe = (Resolve-Path -LiteralPath $Exe).Path
  $runExe = Join-Path $env:TEMP ("vector-soak-{0}.exe" -f $stamp)
  Copy-Item -LiteralPath $Exe -Destination $runExe -Force
  $dataEnv = if ($env:VECTOR_DATA_DIR) { "set VECTOR_DATA_DIR=$($env:VECTOR_DATA_DIR)&& " } else { "" }
  $screenEnv = if ($env:VECTOR_SCREEN) { "set VECTOR_SCREEN=$($env:VECTOR_SCREEN)&& " } else { "" }
  $launch = "cmd.exe /c `"$dataEnv$screenEnv" + "start `"`" `"$runExe`"`""
  $created = Invoke-CimMethod -ClassName Win32_Process -MethodName Create -Arguments @{ CommandLine = $launch }
  if ($created.ReturnValue -ne 0) { throw "detached start failed: $($created.ReturnValue)" }
  $sw = [Diagnostics.Stopwatch]::StartNew()
  $stem = [IO.Path]::GetFileNameWithoutExtension($runExe)
  $proc = $null
  while ($sw.ElapsedMilliseconds -lt 20000 -and -not $proc) {
    $cand = Get-Process -Name $stem -ErrorAction SilentlyContinue |
      Sort-Object StartTime -Descending | Select-Object -First 1
    if ($cand) { $proc = $cand; break }
    Start-Sleep -Milliseconds 200
  }
  if (-not $proc) { throw "detached Vector process not found ($stem)" }
  while ($sw.ElapsedMilliseconds -lt 25000 -and -not $proc.MainWindowHandle) {
    Start-Sleep -Milliseconds 100
    $proc.Refresh()
  }
  $startMs = $sw.ElapsedMilliseconds
  if ($Minimize -and $proc.MainWindowHandle) {
    [void][Win32Soak]::ShowWindowAsync($proc.MainWindowHandle, 6)
  }
  Start-Sleep -Seconds $SettleSec

  [System.IO.File]::WriteAllText($seriesPath, "t_min,ws_mib,private_mib,procs,flag`r`n", $utf8Bom)
  $samples = @()
  $end = (Get-Date).AddHours($Hours)
  $t0 = Get-Date
  Write-Host ("soak start: pid={0} hours={1} interval={2}m growth>{3} MiB slope>{4} MiB/h (private, ≥1h) series={5}" -f `
    $proc.Id, $Hours, $IntervalMin, $GrowthMiB, $SlopeMiBPerHour, $seriesPath)

  while ((Get-Date) -lt $end) {
    if ($proc.HasExited) { Fail-Soak "Vector exited early (code $($proc.ExitCode))" }
    $m = Get-TreeMem $proc.Id
    if (-not $m) { Fail-Soak "Process tree gone" }
    $tMin = [math]::Round(((Get-Date) - $t0).TotalMinutes, 2)
    $flag = ""
    if ($samples.Count -gt 0) {
      $base = $samples[0]
      $dWs = $m.ws - $base.ws
      $dPv = $m.pv - $base.pv
      if ($dWs -gt $GrowthMiB -or $dPv -gt $GrowthMiB) { $flag = "GROWTH" }
    }
    $row = [pscustomobject]@{ t_min = $tMin; ws = $m.ws; pv = $m.pv; procs = $m.procs }
    $line = "{0},{1:N1},{2:N1},{3},{4}" -f $tMin, $m.ws, $m.pv, $m.procs, $flag
    [System.IO.File]::AppendAllText($seriesPath, $line + "`r`n", $utf8Bom)
    Write-Host $line
    $samples += $row
    $next = (Get-Date).AddMinutes($IntervalMin)
    while ((Get-Date) -lt $next -and (Get-Date) -lt $end) {
      if ($proc.HasExited) { Fail-Soak "Vector exited during wait (code $($proc.ExitCode))" }
      Start-Sleep -Seconds 5
    }
  }

  $first = $samples[0]; $last = $samples[-1]
  $dWs = $last.ws - $first.ws; $dPv = $last.pv - $first.pv
  $grew = ($dWs -gt $GrowthMiB) -or ($dPv -gt $GrowthMiB)
  $peakWs = ($samples | Measure-Object ws -Maximum).Maximum
  $peakPv = ($samples | Measure-Object pv -Maximum).Maximum

  $skip = [int][math]::Floor($samples.Count * 0.1)
  $fit = @($samples | Select-Object -Skip $skip)
  $slopeWs = Get-SlopePerHour $fit "ws"
  $slopePv = Get-SlopePerHour $fit "pv"
  $slopeWsS = if ($null -eq $slopeWs) { "n/a" } else { [math]::Round($slopeWs, 2) }
  $slopePvS = if ($null -eq $slopePv) { "n/a" } else { [math]::Round($slopePv, 2) }

  $slopeFlagged = $false
  if ($Hours -ge 1 -and $null -ne $slopePv -and $slopePv -gt $SlopeMiBPerHour) {
    $slopeFlagged = $true
  }

  $summary = @"
label=$Label
start_ms=$startMs
samples=$($samples.Count)
first_ws_mib=$([math]::Round($first.ws,1))
first_private_mib=$([math]::Round($first.pv,1))
last_ws_mib=$([math]::Round($last.ws,1))
last_private_mib=$([math]::Round($last.pv,1))
peak_ws_mib=$([math]::Round($peakWs,1))
peak_private_mib=$([math]::Round($peakPv,1))
delta_ws_mib=$([math]::Round($dWs,1))
delta_private_mib=$([math]::Round($dPv,1))
slope_ws_mib_per_hour=$slopeWsS
slope_private_mib_per_hour=$slopePvS
growth_flag_mib=$GrowthMiB
slope_flag_mib_per_hour=$SlopeMiBPerHour
grew=$grew
slope_grew=$slopeFlagged
series=$seriesPath
"@
  [System.IO.File]::WriteAllText($summaryPath, $summary + "`r`n", $utf8Bom)
  Write-Host $summary
  if ($grew) {
    Write-Warning ("Growth over {0} MiB (WS Δ={1:N1} private Δ={2:N1})" -f $GrowthMiB, $dWs, $dPv)
    $exitCode = 1
  }
  if ($slopeFlagged) {
    Write-Warning ("Private slope {0:N2} MiB/h exceeds {1} (runs ≥1h)" -f $slopePv, $SlopeMiBPerHour)
    $exitCode = 1
  }
  if ($exitCode -eq 0) {
    Write-Host "OK: no growth / slope flag"
  }
} finally {
  if ($proc -and -not $proc.HasExited) { Stop-Process -Id $proc.Id -Force -ErrorAction SilentlyContinue }
  if ($runExe -and (Test-Path -LiteralPath $runExe)) {
    Start-Sleep -Seconds 1
    Remove-Item -LiteralPath $runExe -Force -ErrorAction SilentlyContinue
  }
  if ($null -ne $envBackup) { $env:VECTOR_DATA_DIR = $envBackup } else { Remove-Item Env:VECTOR_DATA_DIR -ErrorAction SilentlyContinue }
}
exit $exitCode
