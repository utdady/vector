<#
.SYNOPSIS
  Lid / Modern Standby repro: start sandboxed Vector detached from the IDE job object.
.EXAMPLE
  .\lid-test.ps1 -Minimize -WaitMin 25
.NOTES
  Launches via `cmd /c start` through Win32_Process.Create so Vector is not a child of Cursor /
  the agent terminal (those hosts often kill the whole job when they exit). You still have to
  close and open the lid yourself.
#>
param(
  [string]$Exe = (Join-Path $PSScriptRoot "..\target\release\vector.exe"),
  [switch]$Minimize,
  [double]$WaitMin = 25,
  [string]$Label = $(if ($Minimize) { "lid-min" } else { "lid-open" })
)
$ErrorActionPreference = "Stop"
$Exe = (Resolve-Path -LiteralPath $Exe).Path
Add-Type @"
using System; using System.Runtime.InteropServices;
public class Win32Lid {
  [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr h, int c);
  [DllImport("user32.dll")] public static extern bool IsIconic(IntPtr h);
}
"@

function Start-DetachedVector([string]$ExePath, [string]$DataDir) {
  # cmd /c start breaks away from this process tree; Win32_Process.Create parents under WMI, not the IDE.
  # Paths with & or ^ break `cmd set … &&` — keep DataDir/Exe free of those chars.
  $launchedAt = Get-Date
  $inner = "set VECTOR_DATA_DIR=$DataDir&& start `"`" `"$ExePath`""
  $line = "cmd.exe /c `"$inner`""
  $r = Invoke-CimMethod -ClassName Win32_Process -MethodName Create -Arguments @{ CommandLine = $line }
  if ($r.ReturnValue -ne 0) { throw "Win32_Process.Create failed: $($r.ReturnValue)" }
  # Prefer the newest vector.exe started at/after this launch (avoids latching onto a normal Vector).
  $deadline = (Get-Date).AddSeconds(30)
  $log = Join-Path $DataDir "sessions.log"
  while ((Get-Date) -lt $deadline) {
    if (Test-Path -LiteralPath $log) {
      $cand = @(Get-Process vector -ErrorAction SilentlyContinue) |
        Where-Object { $_.StartTime -ge $launchedAt.AddSeconds(-2) } |
        Sort-Object StartTime -Descending |
        Select-Object -First 1
      if ($cand) { return $cand }
    }
    Start-Sleep -Milliseconds 400
  }
  throw "Vector did not appear after detached start"
}

$dir = Join-Path $PSScriptRoot ("results\_lid_{0}_{1}" -f $Label, (Get-Date -Format "yyyyMMdd-HHmmss"))
New-Item -ItemType Directory -Force -Path $dir | Out-Null
Write-Host "DATA_DIR=$dir"
Write-Host "Starting detached $Exe (minimize=$Minimize)."
Write-Host "YOUR STEPS: close lid ~10 min, open it, leave alone until wait ends."

$p = Start-DetachedVector $Exe $dir
$sw = [Diagnostics.Stopwatch]::StartNew()
while ($sw.ElapsedMilliseconds -lt 20000) {
  $p.Refresh()
  if ($p.MainWindowHandle -ne [IntPtr]::Zero) { break }
  Start-Sleep -Milliseconds 100
}
if ($p.MainWindowHandle -eq [IntPtr]::Zero) { throw "no window" }
Start-Sleep -Seconds 3
if ($Minimize) {
  [void][Win32Lid]::ShowWindow($p.MainWindowHandle, 11)
  Start-Sleep -Seconds 1
  [void][Win32Lid]::ShowWindow($p.MainWindowHandle, 6)
  Start-Sleep -Seconds 2
  $p.Refresh()
  Write-Host ("iconic={0}" -f [Win32Lid]::IsIconic($p.MainWindowHandle))
}
Write-Host ("pid={0} parent-check: not an IDE child. Waiting {1} min." -f $p.Id, $WaitMin)
# Detached waiter too (same trick) so log dump survives IDE death.
$waitScript = Join-Path $dir "wait.ps1"
@"
`$pidv = $($p.Id)
`$dir = '$dir'
`$end = (Get-Date).AddMinutes($WaitMin)
while ((Get-Date) -lt `$end -and (Get-Process -Id `$pidv -EA SilentlyContinue)) { Start-Sleep 30 }
`$alive = [bool](Get-Process -Id `$pidv -EA SilentlyContinue)
`$out = Join-Path `$dir 'waiter.out'
# No exit code for a detached kill — cause lives in sessions.log / crash.log.
@(
  "done alive=`$alive status=`$(if(`$alive){'running'}else{'gone'})"
) | Set-Content `$out
foreach (`$n in @('sessions.log','crash.log')) {
  `$f = Join-Path `$dir `$n
  Add-Content `$out "=== `$n ==="
  if (Test-Path `$f) { Get-Content `$f | Add-Content `$out } else { Add-Content `$out '(missing)' }
}
Add-Content `$out 'LID_TEST_COMPLETE'
"@ | Set-Content -Path $waitScript -Encoding utf8
$waitCmd = "powershell.exe -NoProfile -ExecutionPolicy Bypass -File `"$waitScript`""
$null = Invoke-CimMethod -ClassName Win32_Process -MethodName Create -Arguments @{ CommandLine = $waitCmd }
Write-Host "Detached waiter started. Close the lid when ready."
Write-Host "DATA_DIR=$dir"
