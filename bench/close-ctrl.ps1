<#
.SYNOPSIS
  2-minute control: verify sessions.log records close_requested for minimized and open windows.
.EXAMPLE
  .\close-ctrl.ps1 -Exe ..\target\release\vector.exe
.NOTES
  Requires no other Vector GUI (Windows session mutex). Uses throwaway VECTOR_DATA_DIR.
  Close is sent via Process.CloseMainWindow (WM_CLOSE), same path as taskbar "Close window".
#>
param(
  [string]$Exe = (Join-Path $PSScriptRoot "..\target\release\vector.exe")
)
$ErrorActionPreference = "Stop"
$Exe = (Resolve-Path -LiteralPath $Exe).Path
Add-Type @"
using System; using System.Runtime.InteropServices;
public class Win32CloseCtrl {
  [DllImport("user32.dll")] public static extern bool ShowWindowAsync(IntPtr h, int c);
  [DllImport("user32.dll")] public static extern bool IsIconic(IntPtr h);
}
"@
function Wait-MainWindow([System.Diagnostics.Process]$p, [int]$ms = 20000) {
  $sw = [Diagnostics.Stopwatch]::StartNew()
  while ($sw.ElapsedMilliseconds -lt $ms) {
    $p.Refresh()
    if ($p.MainWindowHandle -ne [IntPtr]::Zero) { return $true }
    Start-Sleep -Milliseconds 100
  }
  return $false
}
function Run-Case([string]$Label, [bool]$Minimize) {
  $dir = Join-Path $env:TEMP ("vector-close-ctrl-{0}-{1}" -f $Label, (Get-Date -Format "HHmmss"))
  New-Item -ItemType Directory -Force -Path $dir | Out-Null
  $env:VECTOR_DATA_DIR = $dir
  $p = Start-Process -FilePath $Exe -PassThru
  if (-not (Wait-MainWindow $p)) { throw "${Label}: no window (is another Vector running?)" }
  Start-Sleep -Seconds 2
  $p.Refresh()
  if ($Minimize) {
    if ($p.MainWindowHandle -eq [IntPtr]::Zero) { throw "${Label}: lost window handle before minimize" }
    [void][Win32CloseCtrl]::ShowWindowAsync($p.MainWindowHandle, 6)
    Start-Sleep -Seconds 2
    $p.Refresh()
    Write-Host ("{0} iconic={1}" -f $Label, [Win32CloseCtrl]::IsIconic($p.MainWindowHandle))
  }
  if ($p.HasExited) { throw "${Label}: exited before close" }
  $ok = $p.CloseMainWindow()
  Write-Host ("{0} CloseMainWindow={1}" -f $Label, $ok)
  $deadline = (Get-Date).AddSeconds(15)
  while (-not $p.HasExited -and (Get-Date) -lt $deadline) { Start-Sleep -Milliseconds 200 }
  if (-not $p.HasExited) { Stop-Process -Id $p.Id -Force; throw "${Label}: did not exit after close" }
  $log = Join-Path $dir "sessions.log"
  Write-Host "=== ${Label} sessions.log ($dir) ==="
  if (-not (Test-Path -LiteralPath $log)) { throw "${Label}: no sessions.log" }
  Get-Content -LiteralPath $log
  $text = Get-Content -LiteralPath $log -Raw
  if ($text -notmatch "kind=close_requested") { throw "${Label}: missing close_requested" }
  if ($Minimize -and $text -notmatch "minimized=true") { throw "${Label}: expected minimized=true" }
  if (-not $Minimize -and $text -notmatch "minimized=false") { throw "${Label}: expected minimized=false" }
  if ($text -notmatch "kind=exit.*result=ok") { throw "${Label}: missing exit result=ok" }
  Write-Host "${Label}: OK"
}
try {
  Write-Host "minimized close..."
  Run-Case "min" $true
  Start-Sleep -Seconds 2
  Write-Host "open close..."
  Run-Case "open" $false
  Write-Host "close-ctrl: both cases passed"
} finally {
  Remove-Item Env:VECTOR_DATA_DIR -ErrorAction SilentlyContinue
}
