<#
.SYNOPSIS
  Compare idle footprint of several desktop apps: N runs each, whole process tree, MiB units.
.DESCRIPTION
  For each app: kill it, launch it, time until a window handle exists, settle, sample the window
  open, minimize it (SW_MINIMIZE, then FORCEMINIMIZE if needed), require IsIconic before the
  minimized sample (warns and tags the Note column if not), sample again, kill it. Repeat -Runs
  times, then print a markdown table. CSV includes min_verified. Writes timestamped
  compare-runs-<stamp>.csv / compare-table-<stamp>.md and copies them to the unstamped
  names so a later -Only run cannot erase the prior record.
  CPU is total CPU seconds consumed / wall time / cores, so it resolves far below the 1% tick of a
  single sample. Run 1 is labelled "first start" (the script cannot flush the OS file cache; reboot
  first if you need a true cold start). Window handle is not first paint.
.NOTES
  Test on one app first (-Only Vector -Runs 1 -Minutes 1).
  It force-kills each app between runs, so save your work. Edit the $Apps block for your installs.
  Prepare each app the same way first: ~50 tasks, signed in, synced, same window size and view.
  Exe-launched apps are stopped by the PID this script started (or by exact Launch path before the
  first launch). Store apps still use process-name kills. That keeps a soak running from a
  renamed temp copy (`vector-soak-*.exe`) alive.
#>
param(
  [string[]]$Only,
  [int]$Runs = 3,
  [int]$Minutes = 5,
  [int]$IntervalSec = 5,
  [int]$SettleSec = 30,
  [string]$OutDir = ".\results"
)

# ---- EDIT: one entry per app. Verify process names in Task Manager > Details. ----
$Apps = @(
  @{ Label = "Vector"; Launch = (Join-Path $PSScriptRoot "..\target\release\vector.exe"); Names = @("vector"); Note = "native, egui" },
  @{ Label = "Todoist"; Launch = "shell:AppsFolder\88449BC3.TodoistPlannerCalendarMSIX_71ef4824z52ta!BC3.TodoistPlannerCalendarMSIX";
     Names = @("Todoist"); StoreApp = $true; Note = "MSIX/Store install; Electron helpers may use other names — check Details" },
  @{ Label = "Notion"; Launch = "$env:LOCALAPPDATA\Programs\Notion\Notion.exe"; Names = @("Notion"); Note = "Electron; check helper process names" },
  @{ Label = "Obsidian"; Launch = "$env:LOCALAPPDATA\Programs\Obsidian\Obsidian.exe"; Names = @("Obsidian"); Note = "check path" },
  @{ Label = "Microsoft To Do"; Launch = "shell:AppsFolder\Microsoft.Todos_8wekyb3d8bbwe!App"; Names = @("Todo", "Todos"); StoreApp = $true;
     Note = "Store app, suspended when minimized: minimized numbers not comparable; verify AppsFolder id and process name" }
)

New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
$OutDir = (Resolve-Path $OutDir).Path
$cores = [Environment]::ProcessorCount
Add-Type @"
using System; using System.Runtime.InteropServices;
public class Win32Min {
  [DllImport("user32.dll")] public static extern bool ShowWindowAsync(IntPtr h, int c);
  [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr h, int c);
  [DllImport("user32.dll")] public static extern bool IsIconic(IntPtr h);
  [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
  [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr h, uint msg, IntPtr wParam, IntPtr lParam);
  public const uint WM_SYSCOMMAND = 0x0112;
  public static readonly IntPtr SC_MINIMIZE = (IntPtr)0xF020;
}
"@

function Med($a) {
  $s = @($a | Where-Object { $null -ne $_ } | Sort-Object)
  if ($s.Count -eq 0) { return $null }
  $m = [int][math]::Floor($s.Count / 2)
  if ($s.Count % 2) { $s[$m] } else { ($s[$m - 1] + $s[$m]) / 2 }
}
function P95($a) {
  $s = @($a | Sort-Object)
  if ($s.Count -eq 0) { return 0 }
  $s[[math]::Min($s.Count - 1, [int][math]::Ceiling(0.95 * $s.Count) - 1)]
}
function Mean($a) {
  $x = @($a)
  if ($x.Count -eq 0) { 0 } else { ($x | Measure-Object -Average).Average }
}

function Get-Roots($names) { @(Get-Process -Name $names -ErrorAction SilentlyContinue) }
function Get-Tree($names) {
  $roots = Get-Roots $names
  if ($roots.Count -eq 0) { return @() }
  $all = Get-CimInstance Win32_Process | Select-Object ProcessId, ParentProcessId
  $ids = New-Object 'System.Collections.Generic.HashSet[int]'
  foreach ($r in $roots) { [void]$ids.Add($r.Id) }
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
function Stop-App($app, $RootPid) {
  if ($app.StoreApp) {
    Get-Process -Name $app.Names -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
  } elseif ($null -ne $RootPid) {
    foreach ($p in (Get-TreeFromPid ([int]$RootPid))) {
      Stop-Process -Id $p.Id -Force -ErrorAction SilentlyContinue
    }
  } elseif (-not ($app.Launch -like "shell:*") -and (Test-Path -LiteralPath $app.Launch)) {
    # Pre-first-run cleanup: only the Launch path, never every process named "vector".
    $launch = (Resolve-Path -LiteralPath $app.Launch).Path
    Get-Process -Name $app.Names -ErrorAction SilentlyContinue | Where-Object {
      try { $_.Path -and ($_.Path -ieq $launch) } catch { $false }
    } | Stop-Process -Force -ErrorAction SilentlyContinue
  } else {
    Get-Process -Name $app.Names -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
  }
  Start-Sleep -Seconds 5
}
function Start-App($app) {
  $sw = [Diagnostics.Stopwatch]::StartNew()
  $launchedPid = $null
  if ($app.Launch -like "shell:*") {
    Start-Process explorer.exe $app.Launch
  } else {
    $p = Start-Process -FilePath $app.Launch -PassThru
    $launchedPid = $p.Id
  }
  while ($sw.Elapsed.TotalSeconds -lt 60) {
    if (@(Get-Roots $app.Names | Where-Object { $_.MainWindowHandle -ne [IntPtr]::Zero }).Count -gt 0) {
      return @{ ms = [int]$sw.Elapsed.TotalMilliseconds; pid = $launchedPid }
    }
    Start-Sleep -Milliseconds 10
  }
  if ($null -ne $launchedPid) { Stop-Process -Id $launchedPid -Force -ErrorAction SilentlyContinue }
  return $null
}
# Minimize each top-level window; returns the HWND list (MainWindowHandle often clears after minimize).
function Minimize-App($names) {
  $hwnds = @()
  foreach ($p in (Get-Tree $names)) {
    $p.Refresh()
    if ($p.MainWindowHandle -eq [IntPtr]::Zero) { continue }
    $hwnd = $p.MainWindowHandle
    $hwnds += $hwnd
    # egui/winit: ShowWindow(SW_MINIMIZE) alone often leaves IsIconic=false; SC_MINIMIZE works.
    [void][Win32Min]::SetForegroundWindow($hwnd)
    Start-Sleep -Milliseconds 200
    [void][Win32Min]::PostMessage($hwnd, [Win32Min]::WM_SYSCOMMAND, [Win32Min]::SC_MINIMIZE, [IntPtr]::Zero)
    Start-Sleep -Milliseconds 800
    if (-not [Win32Min]::IsIconic($hwnd)) {
      [void][Win32Min]::ShowWindow($hwnd, 6)  # SW_MINIMIZE
      Start-Sleep -Milliseconds 500
    }
    if (-not [Win32Min]::IsIconic($hwnd)) {
      [void][Win32Min]::ShowWindow($hwnd, 11) # SW_FORCEMINIMIZE
      Start-Sleep -Milliseconds 500
      [void][Win32Min]::ShowWindow($hwnd, 6)
      Start-Sleep -Milliseconds 500
    }
  }
  return ,$hwnds
}

# True only if every captured HWND is iconic. Do not use MainWindowHandle after minimize.
function Test-Minimized([IntPtr[]]$Hwnds) {
  if (-not $Hwnds -or $Hwnds.Count -eq 0) { return $false }
  foreach ($hwnd in $Hwnds) {
    if ($hwnd -eq [IntPtr]::Zero) { return $false }
    if (-not [Win32Min]::IsIconic($hwnd)) { return $false }
  }
  return $true
}
function Measure-Window($names, [int]$Seconds, [int]$Interval) {
  $prev = @{}; $cpuTotal = 0.0; $wall = 0.0; $ws = @(); $pv = @(); $cpuS = @(); $maxProcs = 0
  $last = Get-Date; $end = $last.AddSeconds($Seconds)
  while ((Get-Date) -lt $end) {
    $procs = Get-Tree $names
    $now = Get-Date; $dt = ($now - $last).TotalSeconds; $last = $now
    $cur = @{}; $delta = 0.0
    foreach ($p in $procs) {
      try { $c = $p.TotalProcessorTime.TotalSeconds } catch { continue }
      $cur[$p.Id] = $c
      if ($prev.ContainsKey($p.Id)) { $delta += [math]::Max(0, $c - $prev[$p.Id]) }
    }
    if ($prev.Count -gt 0 -and $dt -gt 0) {
      $cpuTotal += $delta; $wall += $dt; $cpuS += ($delta / $dt / $cores * 100)
    }
    $prev = $cur
    $ws += (($procs | Measure-Object WorkingSet64 -Sum).Sum / 1MB)
    $pv += (($procs | Measure-Object PrivateMemorySize64 -Sum).Sum / 1MB)
    $maxProcs = [math]::Max($maxProcs, $procs.Count)
    Start-Sleep -Seconds $Interval
  }
  [pscustomobject]@{
    cpu_pct = if ($wall -gt 0) { [math]::Round($cpuTotal / $wall / $cores * 100, 4) } else { 0 }
    cpu_p95 = [math]::Round((P95 $cpuS), 3)
    ws_mib = [math]::Round((Mean $ws), 1); private_mib = [math]::Round((Mean $pv), 1); procs = $maxProcs
  }
}

$rows = @(); $flat = @()
foreach ($app in $Apps) {
  if ($Only -and $Only -notcontains $app.Label) { continue }
  if (-not $app.StoreApp -and -not (Test-Path $app.Launch)) {
    Write-Warning "$($app.Label): not found at $($app.Launch). Skipping."
    continue
  }
  # Use $appRuns — PowerShell parameters are case-insensitive, so $runs would clobber $Runs.
  $appRuns = @()
  $lastPid = $null
  for ($r = 1; $r -le $Runs; $r++) {
    Write-Host "== $($app.Label) run $r/$Runs"
    Stop-App $app $lastPid
    $lastPid = $null
    $start = Start-App $app
    if ($null -eq $start) {
      Write-Warning "$($app.Label): no window within 60 s (check Names). Skipping."
      break
    }
    $lastPid = $start.pid
    Start-Sleep -Seconds $SettleSec
    $open = Measure-Window $app.Names ($Minutes * 60) $IntervalSec
    $hwnds = Minimize-App $app.Names
    Start-Sleep -Seconds 5
    $minOk = Test-Minimized $hwnds
    if (-not $minOk) {
      Write-Warning ("{0} run {1}: IsIconic=false after minimize — minimized samples may be wrong." -f $app.Label, $r)
    } else {
      Write-Host ("{0} run {1}: min_verified=true ({2} hwnd)" -f $app.Label, $r, $hwnds.Count)
    }
    $min = Measure-Window $app.Names ($Minutes * 60) $IntervalSec
    Stop-App $app $lastPid
    $lastPid = $null
    $appRuns += [pscustomobject]@{ run = $r; start_ms = $start.ms; open = $open; min = $min; min_verified = $minOk }
    $flat += [pscustomobject]@{
      app = $app.Label; run = $r; start_ms = $start.ms
      open_cpu = $open.cpu_pct; open_ws = $open.ws_mib; open_private = $open.private_mib; open_procs = $open.procs
      min_cpu = $min.cpu_pct; min_ws = $min.ws_mib; min_private = $min.private_mib; min_verified = $minOk
    }
  }
  if ($appRuns.Count -eq 0) { continue }
  $warm = @($appRuns | Where-Object { $_.run -gt 1 } | ForEach-Object { $_.start_ms })
  $warmTxt = if ($warm.Count) {
    "{0} ({1}-{2})" -f [int](Med $warm), ($warm | Measure-Object -Minimum).Minimum, ($warm | Measure-Object -Maximum).Maximum
  } else { "n/a" }
  $allMinOk = (@($appRuns | Where-Object { -not $_.min_verified }).Count -eq 0)
  $minNote = if ($allMinOk) { $app.Note } else { ($app.Note + "; min NOT verified").TrimStart(';').Trim() }
  $rows += "| {0} | {1} | {2} | {3} | {4:N3} | {5:N3} | {6:N1} | {7:N1} | {8:N1} | {9} | {10} |" -f `
    $app.Label, $appRuns.Count, $appRuns[0].start_ms, $warmTxt,
    (Med ($appRuns | ForEach-Object { $_.open.cpu_pct })), (Med ($appRuns | ForEach-Object { $_.min.cpu_pct })),
    (Med ($appRuns | ForEach-Object { $_.open.ws_mib })), (Med ($appRuns | ForEach-Object { $_.open.private_mib })),
    (Med ($appRuns | ForEach-Object { $_.min.ws_mib })),
    (($appRuns | ForEach-Object { $_.open.procs } | Measure-Object -Maximum).Maximum), $minNote
}

# Timestamped files are the record; compare-runs.csv / compare-table.md are copies of the latest run.
$stamp = Get-Date -Format "yyyyMMdd-HHmmss"
$flat | Export-Csv -NoTypeInformation -Path (Join-Path $OutDir "compare-runs-$stamp.csv")
Copy-Item (Join-Path $OutDir "compare-runs-$stamp.csv") (Join-Path $OutDir "compare-runs.csv") -Force
$md = @(
  "| App | Runs | First start ms | Warm start median (min-max) ms | Idle CPU % open | Idle CPU % minimized | WS MiB open | Private MiB open | WS MiB minimized | Procs | Note |",
  "|---|---|---|---|---|---|---|---|---|---|---|"
) + $rows
$md | Set-Content -Encoding utf8 (Join-Path $OutDir "compare-table-$stamp.md")
Copy-Item (Join-Path $OutDir "compare-table-$stamp.md") (Join-Path $OutDir "compare-table.md") -Force
$md | ForEach-Object { Write-Host $_ }
Write-Host "`nMachine: $((Get-CimInstance Win32_Processor | Select-Object -First 1).Name), $([math]::Round((Get-CimInstance Win32_ComputerSystem).TotalPhysicalMemory/1GB,1)) GB, $((Get-CimInstance Win32_OperatingSystem).Caption)"
Write-Host "Wrote compare-runs-$stamp.csv and compare-table-$stamp.md (also copied to unstamped names)."
