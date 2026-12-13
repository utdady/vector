<#
.SYNOPSIS
  Wait for the overnight soak Vector PID to exit, then summarize, re-register, and verify protocol/schtasks.
#>
param(
  [int]$SoakPid = 30512,
  [string]$SeriesGlob = ".\results\soak-s5-20261212-224922.csv",
  [string]$Exe = (Join-Path $PSScriptRoot "..\target\release\vector.exe"),
  [int]$PollSec = 60
)
$ErrorActionPreference = "Continue"
Set-Location $PSScriptRoot
$outLog = Join-Path $PSScriptRoot "results\post-soak.log"
function Log([string]$m) {
  $line = "{0} {1}" -f (Get-Date -Format "yyyy-MM-dd HH:mm:ss"), $m
  Add-Content -Path $outLog -Value $line -Encoding utf8
  Write-Host $line
}
Log "post-soak watching pid=$SoakPid"
while (Get-Process -Id $SoakPid -ErrorAction SilentlyContinue) {
  Start-Sleep -Seconds $PollSec
}
Log "soak pid $SoakPid exited"
Start-Sleep -Seconds 15  # let soak.ps1 finish writing summary if it owns the wait

$series = Get-Item $SeriesGlob -ErrorAction SilentlyContinue
if (-not $series) {
  $series = Get-ChildItem .\results\soak-s5-*.csv | Sort-Object LastWriteTime -Descending | Select-Object -First 1
}
Log "series=$($series.FullName)"

# Prefer soak.ps1 summary if present
$sum = Get-ChildItem .\results\soak-s5-*-summary.txt -ErrorAction SilentlyContinue |
  Sort-Object LastWriteTime -Descending | Select-Object -First 1
if ($sum) {
  Log "summary already at $($sum.FullName)"
  Get-Content $sum.FullName | ForEach-Object { Log $_ }
} elseif ($series) {
  $raw = Import-Csv $series.FullName
  $rows = foreach ($r in $raw) {
    [pscustomobject]@{
      t_min = [double]($r.t_min -replace ',', '.')
      ws = [double](($r.ws_mib -replace ',', '.'))
      pv = [double](($r.private_mib -replace ',', '.'))
    }
  }
  $first = $rows[0]; $last = $rows[-1]
  $peakWs = ($rows | Measure-Object ws -Maximum).Maximum
  $peakPv = ($rows | Measure-Object pv -Maximum).Maximum
  $skip = [int][math]::Floor($rows.Count * 0.1)
  $fit = @($rows | Select-Object -Skip $skip)
  function Slope($list, $prop) {
    if ($list.Count -lt 2) { return $null }
    $mx = ($list | Measure-Object t_min -Average).Average
    $my = ($list | ForEach-Object { $_.$prop } | Measure-Object -Average).Average
    $n = 0.0; $q = 0.0
    foreach ($r in $list) { $dx = $r.t_min - $mx; $n += $dx * ($r.$prop - $my); $q += $dx * $dx }
    if ($q -eq 0) { return 0.0 }
    return ($n / $q) * 60.0
  }
  $sw = Slope $fit 'ws'; $sp = Slope $fit 'pv'
  $body = @"
label=s5
samples=$($rows.Count)
duration_min=$($last.t_min)
first_ws_mib=$([math]::Round($first.ws,1))
first_private_mib=$([math]::Round($first.pv,1))
last_ws_mib=$([math]::Round($last.ws,1))
last_private_mib=$([math]::Round($last.pv,1))
peak_ws_mib=$([math]::Round($peakWs,1))
peak_private_mib=$([math]::Round($peakPv,1))
delta_ws_mib=$([math]::Round($last.ws - $first.ws,1))
delta_private_mib=$([math]::Round($last.pv - $first.pv,1))
slope_ws_mib_per_hour=$([math]::Round($sw,2))
slope_private_mib_per_hour=$([math]::Round($sp,2))
grew=$($last.ws - $first.ws -gt 20 -or $last.pv - $first.pv -gt 20)
slope_grew=$($sp -gt 2)
series=$($series.FullName)
"@
  $sumPath = ($series.FullName -replace '\.csv$', '-summary.txt')
  [System.IO.File]::WriteAllText($sumPath, $body + "`r`n", (New-Object System.Text.UTF8Encoding $true))
  Log "wrote $sumPath"
  Log $body
}

# Re-register: launch real Vector briefly (no VECTOR_DATA_DIR)
Log "re-register via $Exe"
Remove-Item Env:VECTOR_DATA_DIR -ErrorAction SilentlyContinue
if (Test-Path -LiteralPath $Exe) {
  $v = Start-Process -FilePath $Exe -PassThru
  Start-Sleep -Seconds 8
  if (-not $v.HasExited) { Stop-Process -Id $v.Id -Force -ErrorAction SilentlyContinue }
  Start-Sleep -Seconds 2
  Log "re-register launch done"
} else {
  Log "WARN: exe missing $Exe"
}

# Registry vector://
try {
  $cmd = (Get-ItemProperty -Path 'HKCU:\SOFTWARE\Classes\vector\shell\open\command' -ErrorAction Stop).'(default)'
  Log "vector:// command=$cmd"
} catch {
  Log "WARN: vector:// registry missing: $_"
}

# schtasks
try {
  $xml = schtasks /Query /TN VectorNotifyWake /XML 2>&1 | Out-String
  if ($xml -match '<Command>([^<]+)</Command>') { Log "schtasks Command=$($Matches[1])" }
  else { Log "schtasks query:`n$xml" }
} catch {
  Log "WARN: schtasks: $_"
}

Log "SOAK_POST_COMPLETE"
Write-Host 'AGENT_LOOP_TICK_soak_done {"prompt":"Overnight soak finished. Read bench/results/post-soak.log and the soak-s5 summary/CSV, update BENCHMARKS.md, and report results."}'
