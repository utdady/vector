<#
.SYNOPSIS
  Checklist for closed-app toast delivery (identity, Done / Snooze, scheduler).
.EXAMPLE
  .\toast-check.ps1
  ..\target\release\vector.exe --notify-test
  schtasks /Run /TN VectorNotifyWake
.NOTES
  Due dates are calendar days only — there is no "due in 3 minutes." Toasts appear when
  VectorNotifyWake runs `vector --notify` (one-shot after launch / daily ~08:00, plus planner
  windows such as evening review), subject to quiet hours and the daily cap (default 3).
#>
param(
  [string]$Exe = (Join-Path $env:USERPROFILE "Desktop\vector.exe")
)
$ErrorActionPreference = "Continue"
if (-not (Test-Path -LiteralPath $Exe)) {
  $Exe = (Resolve-Path (Join-Path $PSScriptRoot "..\target\release\vector.exe")).Path
}

Write-Host @"

=== Vector toast checklist ===
Exe (expected handler / wake target): $Exe

A) Identity + button path (preferred)
  1. Build/copy release to that path; launch once so AUMID + vector:// + wake retarget.
  2. Quit Vector completely:  Get-Process vector
  3. Run:  & '$Exe' --notify-test
     - Header must say **Vector** (AUMID com.utdady.vector).
     - Body click opens Vector only (does NOT complete the task).
     - **Done** / **Snooze 1h** go through vector:// → this exe → real DB.
     - Test task title is __vector_toast_test__; Done deletes task+log+Action Center toast.
       Snooze sets a real snooze_until, dismisses the toast, clears log rows; re-run cleans the task.
  4. Prefer relying on automatic Action Center dismiss; still glance at the tray if a toast lingers.

B) Real scheduler path (separate)
  schtasks /Run /TN VectorNotifyWake
  Fires the registered wake immediately (may show real due/evening toasts within cap).
  Check Task Scheduler Operational log for VectorNotifyWake start time vs toast time.

C) Lid / Modern Standby (optional)
  Due dates that pass while the lid is closed typically toast on wake — document, don't "fix".

Do NOT click Done/Snooze on toasts generated under VECTOR_DATA_DIR (sandbox): the handler
launches without that env var and mutates the real database.

"@

Write-Host "--- registration ---"
$aumid = Get-ItemProperty "HKCU:\SOFTWARE\Classes\AppUserModelId\com.utdady.vector" -EA SilentlyContinue
$proto = (Get-ItemProperty "HKCU:\SOFTWARE\Classes\vector\shell\open\command" -EA SilentlyContinue).'(default)'
Write-Host ("DisplayName={0}" -f $aumid.DisplayName)
Write-Host ("Protocol={0}" -f $proto)
$wake = schtasks /Query /TN "VectorNotifyWake" /V /FO LIST 2>$null |
  Select-String -Pattern "Task To Run|Next Run Time|Status"
Write-Host "`n--- VectorNotifyWake ---"
$wake

Write-Host @"

--- after ---
Get-WinEvent -LogName 'Microsoft-Windows-TaskScheduler/Operational' -MaxEvents 40 |
  Where-Object { `$_.Message -match 'VectorNotifyWake' }

"@
