<#
.SYNOPSIS
  Checklist helper for closed-app toast delivery (Done / Snooze / latency).
.EXAMPLE
  .\toast-check.ps1
  .\toast-check.ps1 -DueInMin 3
.NOTES
  You still create the task and click the toast; this prints the protocol and
  can show the VectorNotifyWake task's next run time.
#>
param(
  [double]$DueInMin = 3,
  [string]$Exe = (Join-Path $env:USERPROFILE "Desktop\vector.exe")
)
$ErrorActionPreference = "Continue"
if (-not (Test-Path -LiteralPath $Exe)) {
  $Exe = (Resolve-Path (Join-Path $PSScriptRoot "..\target\release\vector.exe")).Path
}

$due = (Get-Date).AddMinutes($DueInMin)
Write-Host @"

=== Vector closed-app toast checklist ===
Exe (expected handler): $Exe
Suggested due time: $($due.ToString('yyyy-MM-dd HH:mm'))  (+$DueInMin min)

1. Open Vector from that exe (so AUMID + vector:// + wake retarget it).
2. Create a one-off task due at the time above (title e.g. ToastProbe-Done).
3. Quit Vector completely (no tray / no process). Confirm: Get-Process vector
4. Wait for the toast.
   - Header must say **Vector** (not PowerShell).
   - Note wall-clock when it appears vs due time (latency).
5. Click **Done**. Re-open Vector; task should be completed.
6. Repeat with a new task; click **Snooze 1h**. Confirm snooze in DB / no immediate re-toast;
   or advance by editing snooze_until if you need a faster re-fire check.
7. Optional lid: schedule due while lid closed ~10 min; open lid; toast should appear on wake
   (Task Scheduler usually does not fire during Modern Standby — document, don't "fix").

"@

Write-Host "--- registration ---"
$aumid = Get-ItemProperty "HKCU:\SOFTWARE\Classes\AppUserModelId\com.utdady.vector" -EA SilentlyContinue
$proto = (Get-ItemProperty "HKCU:\SOFTWARE\Classes\vector\shell\open\command" -EA SilentlyContinue).'(default)'
Write-Host ("DisplayName={0}" -f $aumid.DisplayName)
Write-Host ("Protocol={0}" -f $proto)
if ($proto -and ($proto -notlike "*$([IO.Path]::GetFileName($Exe))*") -and ($proto -notlike "*vector.exe*")) {
  Write-Warning "Protocol handler does not look like vector.exe — launch the intended build once."
}

Write-Host "`n--- VectorNotifyWake (schtasks) ---"
schtasks /Query /TN "VectorNotifyWake" /V /FO LIST 2>$null | Select-String -Pattern "Task Name|Status|Next Run|Task To Run|Start Time|Start Date"

Write-Host @"

--- after the run, useful checks ---
Get-WinEvent -LogName 'Microsoft-Windows-TaskScheduler/Operational' -MaxEvents 30 |
  Where-Object { `$_.Message -match 'VectorNotifyWake' }
# sessions.log / notification log in %APPDATA%\Vector if present

"@
