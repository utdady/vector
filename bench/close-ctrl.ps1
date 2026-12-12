<#
.SYNOPSIS
  Control test: verify sessions.log records close_requested for open (and minimized if possible).
.EXAMPLE
  .\close-ctrl.ps1 -Exe ..\target\release\vector.exe
.NOTES
  Requires per-dir Windows mutex (VECTOR_DATA_DIR) so it can run next to another Vector.
  Close via WM_CLOSE (same family as taskbar "Close window").
  Automated Win32 minimize often fails to stick on Vector's custom-chrome window; the open case
  is the reliable gate. If minimize doesn't take, the min case is skipped with a warning.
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
  [DllImport("user32.dll")] public static extern IntPtr SendMessage(IntPtr h, uint m, IntPtr w, IntPtr l);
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
  if (-not (Wait-MainWindow $p)) { throw "${Label}: no window" }
  Start-Sleep -Seconds 3
  $p.Refresh()
  $wantMin = $false
  if ($Minimize) {
    $hwnd = $p.MainWindowHandle
    [void][Win32CloseCtrl]::ShowWindowAsync($hwnd, 6)
    Start-Sleep -Seconds 2
    $p.Refresh()
    $wantMin = [Win32CloseCtrl]::IsIconic($p.MainWindowHandle)
    Write-Host ("{0} iconic={1} hwnd={2}" -f $Label, $wantMin, $p.MainWindowHandle)
    if (-not $wantMin) {
      Write-Warning "${Label}: Win32 minimize did not stick; skipping minimized close assertion (open case still gates logging)."
      if (-not $p.HasExited) { Stop-Process -Id $p.Id -Force -ErrorAction SilentlyContinue }
      return
    }
  }
  if ($p.HasExited) { throw "${Label}: exited before close" }
  [void][Win32CloseCtrl]::SendMessage($p.MainWindowHandle, 0x0010, [IntPtr]::Zero, [IntPtr]::Zero)
  Write-Host "${Label} WM_CLOSE sent"
  $deadline = (Get-Date).AddSeconds(15)
  while (-not $p.HasExited -and (Get-Date) -lt $deadline) { Start-Sleep -Milliseconds 200 }
  if (-not $p.HasExited) { Stop-Process -Id $p.Id -Force; throw "${Label}: did not exit after close" }
  $log = Join-Path $dir "sessions.log"
  Write-Host "=== ${Label} sessions.log ($dir) ==="
  if (-not (Test-Path -LiteralPath $log)) { throw "${Label}: no sessions.log" }
  Get-Content -LiteralPath $log
  $text = Get-Content -LiteralPath $log -Raw
  if ($text -notmatch "kind=close_requested") { throw "${Label}: missing close_requested" }
  if ($wantMin -and $text -notmatch "minimized=true") { throw "${Label}: expected minimized=true" }
  if (-not $Minimize -and $text -notmatch "minimized=false") { throw "${Label}: expected minimized=false" }
  if ($text -notmatch "kind=exit[\s\S]*result=ok") { throw "${Label}: missing exit result=ok" }
  Write-Host "${Label}: OK"
}
try {
  Write-Host "open close..."
  Run-Case "open" $false
  Start-Sleep -Seconds 2
  Write-Host "minimized close..."
  Run-Case "min" $true
  Write-Host "close-ctrl: done"
} finally {
  Remove-Item Env:VECTOR_DATA_DIR -ErrorAction SilentlyContinue
}
