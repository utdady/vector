# Vector benchmarks

Goal: show, with numbers anyone can reproduce, that Vector stays near-zero CPU when idle and stays responsive with a lot of data.
These measure footprint and speed only. They say nothing about features or quality.

Scripts live in [`bench/`](bench/). Result CSVs go under `bench/results/` (gitignored).

| Script | Platform |
|---|---|
| `measure.ps1` | Windows |
| `compare.ps1` | Windows (Vector vs To Do / Todoist / Notion / Obsidian) |
| `scale.ps1` | Windows (0 / 1k / 10k / 50k via `VECTOR_DATA_DIR` + `--import`) |
| `inbox-at.ps1` | Windows (Inbox with N open tasks all due today; `VECTOR_SCREEN=inbox`) |
| `soak.ps1` | Windows (S5 series CSV + growth flag over hours) |
| `measure.py` | Linux / macOS (RSS and approximate CPU) |
| `linux.py` | Linux (S1–S6b, timer, soak; RSS + private memory, X11 start, minimize) |
| `macos.py` | macOS (S1–S6b, timer, soak; RSS + phys footprint, window start, minimize) |
| `gen_template.ps1` | Any (PowerShell); large import JSON |

## Rules

- Same machine, same power plan (plugged in, "Balanced"), nothing else running, Defender/antivirus idle.
- **3 runs** per scenario; report **median**, and for starts also **first run** + warm **min–max**.
- Measure the **whole process tree** (Electron GPU/render helpers count).
- Report Working Set / RSS **and** Private bytes where available. Units are **MiB** (PowerShell `1MB` is a MiB).
- Compare against apps you actually consider alternatives, under the same window state.
- Start timing is **window handle / process up**, not first paint. A true cold start needs a reboot; run 1 is only “first start” in a session.
- Idle CPU below ~0.05% window average is typically **below measurement resolution** — say so instead of over-precise percentages.

## Machine

| CPU | RAM | OS | Power plan | Date | Vector |
|---|---|---|---|---|---|
| 12th Gen Intel Core i7-1255U | 15.7 GB | Windows 11 Home | Balanced | 2026-12-18 | 0.1.21 (tag `v0.1.21`; multi-app table below still from 0.1.16-era builds) |

## Scenarios and commands

From `bench/`, after `cargo build --release`:

| ID | Scenario | How |
|---|---|---|
| S1 | First + warm start | `.\measure.ps1 -Exe ..\target\release\vector.exe -Label s1 -Minutes 1 -Runs 10` |
| S2 | Idle, window open | `.\measure.ps1 -Exe <exe> -Label s2 -Minutes 10 -Runs 3` |
| S3 | Idle, minimized | add `-Minimize -Runs 3` |
| S4 | Timer running | start a timer, then `.\measure.ps1 -Name vector -Label s4 -Minutes 10 -Runs 3` |
| S5 | 8-hour soak, minimized | `.\soak.ps1 -Exe <exe> -Hours 8 -Minimize -DataDir .\results\_soak` (1m series; peak + private MiB/h slope; exit 1 if Δ > 20 MiB or private slope > 2 MiB/h on runs ≥1h) |
| S6 | Data scale | `.\scale.ps1 -Runs 1 -Minutes 1 -Sizes 0,1000` (smoke), then `.\scale.ps1 -RunCargoBench` |
| S6b | Inbox @ 10k open | `.\inbox-at.ps1 -Tasks 10000 -Minutes 3` |
| S7 | Closed-app reminder | no `vector` process while closed; toast vs Task Scheduler history |

Linux (from `bench/`, after `cargo build --release`; needs an X11 `DISPLAY`, `x11-utils`, and `xdotool`):

```bash
python3 linux.py measure --exe ../target/release/vector --label s1 --minutes 1 --runs 10 --fresh
python3 linux.py measure --exe ../target/release/vector --label s2 --minutes 10 --runs 3 --fresh
python3 linux.py measure --exe ../target/release/vector --label s3 --minutes 10 --runs 3 --minimize --fresh
python3 linux.py timer --exe ../target/release/vector --minutes 10 --runs 3
python3 linux.py scale --exe ../target/release/vector --sizes 0,1000 --runs 1 --minutes 1
python3 linux.py scale --exe ../target/release/vector
python3 linux.py inbox --exe ../target/release/vector --tasks 10000 --minutes 3
python3 linux.py soak --exe ../target/release/vector --hours 0.05 --minimize
python3 linux.py soak --exe ../target/release/vector --hours 8 --minimize
```

Linux start time is milliseconds until an X11 window titled Vector appears. Memory is process-tree `VmRSS` plus `Private_Clean + Private_Dirty` from `smaps_rollup` (MiB). CPU is process-tree CPU seconds / wall / cores; the Ubuntu tables quote the median of 5 s samples after the first baseline sample. Minimize uses `xdotool windowminimize` and fails unless the window is `Iconic` with `_NET_WM_STATE_HIDDEN`. Every GUI run uses a throwaway `VECTOR_DATA_DIR`. `measure.py` remains the lighter RSS/CPU script and does not cover these Linux checks.

macOS (from `bench/`, after `cargo build --release`):

```bash
python3 macos.py measure --exe ../target/release/vector --label s1 --minutes 1 --runs 10 --fresh
python3 macos.py measure --exe ../target/release/vector --label s2 --minutes 10 --runs 3 --fresh
python3 macos.py measure --exe ../target/release/vector --label s3 --minutes 10 --runs 3 --minimize --fresh
python3 macos.py timer --exe ../target/release/vector --minutes 10 --runs 3
python3 macos.py scale --exe ../target/release/vector --sizes 0,1000 --runs 1 --minutes 1
python3 macos.py scale --exe ../target/release/vector
python3 macos.py inbox --exe ../target/release/vector --tasks 10000 --minutes 3
python3 macos.py soak --exe ../target/release/vector --hours 0.05 --minimize
python3 macos.py soak --exe ../target/release/vector --hours 8 --minimize
```

macOS start time is the first on-screen window. Memory is process-tree RSS plus `footprint` phys footprint (MiB). CPU is cumulative `ps` CPU time / wall / cores. Minimize clicks the window's minimize button. Every GUI run uses a throwaway `VECTOR_DATA_DIR`.

Competitors (Windows):

```powershell
.\compare.ps1 -Only Vector -Runs 1 -Minutes 1   # smoke first
.\compare.ps1 -Only @("Vector","Todoist","Notion") -Runs 3 -Minutes 5
```

Microbench (no GUI):

```
cargo test --release perf_ -- --ignored --nocapture
```

`Cache::load` uses SQL `list_cache_tasks` (open + done today). Long lists cull off-screen rows; keyboard selection below the fold still builds the selected row for `scroll_to_me`.

## Results (Windows laptop)

The tables in this section are **Windows 11 only** on the machine above. macOS virtual-machine numbers are in [Results (macOS virtual machine)](#results-macos-virtual-machine). Ubuntu Cloud VM numbers are in [Results (Ubuntu)](#results-ubuntu).

Full `compare.ps1` run, 3 runs × 5 min per app, 2026-12-14 — **competitor rows and the original Vector row measured on ~0.1.16 / 0.1.17 builds** (before handoff, MCP, mutex, timer-on-done, and `ureq`). Vector, Todoist, Obsidian and Microsoft To Do come from the full run (summary rows kept in `bench/results/_compare_full.log`; the per-run CSV from that run was overwritten by the Notion-only re-run). Notion comes from the clean Notion-only re-run, because its full-run row was interrupted. Minimized columns use `SC_MINIMIZE` + `IsIconic` and were verified in every run except Microsoft To Do (run 2), which suspends when minimized anyway.

| App | First start ms | Warm start median (min-max) ms | Idle CPU % open / min | Idle WS MiB | Idle private MiB | Minimized WS MiB |
|---|---|---|---|---|---|---|
| Vector (0.1.16-era) | 153 | 118 (110-125) | below resolution / below resolution | 87.3 | 50.8 | 64.4 |
| Microsoft To Do | 1702 | 1546 (1295-1797) | 0.028 / 0 | 203.9 | 108.4 | n/a (suspends) |
| Obsidian | 1653 | 736 (663-808) | below resolution / 0.056 | 424.1 | 351.2 | 458.9 |
| Todoist (MSIX) | 5592 | 4113 (3866-4360) | 1.77 / 1.77 | 962.1 | 598.0 | 917.6 |
| Notion | 2447 | 1580 (1380-1780) | 0.14 / 0 | 1131.9 | 727.8 | 1123.1 |

#### Vector 0.1.21 footprint re-check (2026-12-18)

Same machine and method: `compare.ps1 -Only Vector -Runs 3 -Minutes 5` (30s settle), throwaway `VECTOR_DATA_DIR`, release `vector.exe` 0.1.21. Logs: `bench/results/_fp_off_*` / `_fp_on_*`.

| Update checks | First start ms | Warm start median (min-max) ms | Idle WS MiB open median (min-max) | Idle private MiB | Minimized WS MiB |
|---|---|---|---|---|---|
| Off (default) | 201 | 114 (101-126) | 93.5 (74.8-97.9) | 51.1 | 61.7 |
| On (quiet TLS due each launch) | 707 | 113 (102-124) | 72.6 (65.1-90.1) | 51.9 | 59.5 |

Notes:
- **Quote private bytes (~51 MiB)** — same as the 0.1.16-era 50.8 either way. A short (~5s) sample that showed ~126 WS / ~59 private was warm-up noise; settled private does not show a ~10+ MiB bump from `ureq`/TLS.
- **Working set: quote a range, not a single median.** Across these runs idle open WS was about **65–98 MiB**. The Off/On medians barely overlap (74.8–97.9 vs 65.1–90.1); do **not** claim that update checks lower memory — only that **private bytes are unchanged**. Off median is ~6 MiB above the old 87.3 row — under the “investigate if ≥10 above 87” bar.
- **First-start 707 vs 201 ms:** single first-run samples per batch (On after Off); not attributable to the update check (cache / Defender confound). Warm starts match (113 vs 114 ms), so a quiet check does not slow normal launches.
- **Exe size** grew (~8.1 → ~9.4 MiB on disk): distribution / download cost, not process RAM. Native OS TLS instead of bundled `rustls` would shrink that further only if size or supply chain bothers you.

Notes (multi-app table):
- **Memory is stable enough to quote; Obsidian is the exception.** Its working set was 565.0 MiB in an earlier session (this table: 424.1), so quote it as a range, about 420-565 MiB. Its minimized figure is above its open figure here: minimizing does not trim every app.
- **Start times vary a lot between sessions, so there is no first-start claim.** Earlier batch: Vector first 993 / warm 102 ms, Obsidian first 613 / warm 511 ms. This batch: Vector first 153 / warm 118 ms, Obsidian first 1653 / warm 736 ms. Vector's *warm* start was lower than every competitor's in both batches. Store/AppsFolder starts (To Do, Todoist) include activation overhead. "Start" here is window-handle time, not first paint.
- Process counts this batch (from full-run log / Notion re-run): Vector 1, To Do 1, Obsidian 4, Todoist 6, Notion 13.
- Do **not** claim a 20-40 MiB RAM target.

On this machine, in both batches, Vector's idle working set and private bytes were lower than every app tested: about 2× To Do, 5–7× Obsidian, 11× Todoist and 13–14× Notion (working set and private bytes). That claim is single-machine and method-bound: the competitors are cloud-synced apps with broader features, and datasets were not matched. Re-check private on 0.1.21 still supports the ranking vs those competitor rows.

### Data scale (Vector)

`scale.ps1 -RunCargoBench` on 2026-12-12 (throwaway `VECTOR_DATA_DIR`, default view only, median of 3×3 min). All seeded tasks are open, so `Cache::load` still tracks **open-set size**, not completed history (see history microbench below). **10k GUI idle** re-checked on the 0.1.16 build (2026-12-14, `-Runs 1 -Minutes 3`): **91.1 / 56.4 MiB**, start 313 ms — same ballpark as the table row.

| Tasks | DB MiB | Import s | Start ms | GUI idle WS MiB | Idle private MiB | Idle CPU % | Cache::load median ms |
|---|---|---|---|---|---|---|---|
| 0 | 0.2 | 0 | 110 | 87.4 | 51.0 | below resolution | |
| 1,000 | 0.3 | 1.1 | 245 | 87.6 | 51.1 | below resolution | 4.32 |
| 10,000 | 0.9 | 1.0 | 77 | 91.2 | 56.6 | below resolution | 21.22 |
| 50,000 | 3.9 | 1.1 | 46 | 106.2 | 74.1 | below resolution | 171.56 |

Pre-cull reviewer figure (~216 MiB at 10k) is superseded: **~91 MiB** idle WS at 10k on the default (Today) view. Start ms in the table is noisy (session cache / Defender); treat relative order loosely, not as a start-time claim. Design / comfort range for this build is roughly **≤10k open tasks** in the default view; 50k still idle-OK on this machine but `Cache::load` is ~172 ms.

### Inbox @ 10k (open, all due today)

`inbox-at.ps1 -Tasks 10000 -Minutes 3 -Runs 1` on 2026-12-12 (`VECTOR_SCREEN=inbox`, throwaway dir).

| Tasks | Idle WS MiB | Idle private MiB | Idle CPU % | Start ms |
|---|---|---|---|---|
| 10,000 | 90.1 | 57.1 | below resolution | 118 |

Same ballpark as default-view 10k (91.2 / 56.6). One run only.

### S5 soak

Two incomplete runs on 2026-12-12 both ended with `Vector exited during wait` (not a growth flag). Longest: ~4.2 h wall / 100 samples (`soak-s5-20261212-183333.csv`); ~154 min gap mid-run. Power-Troubleshooter Id=1 had no match, but **Kernel-Power 506/507 (Modern Standby)** did: enter Lid **20:07**, exit Lid **22:41** — brackets the gap. Process died minutes after resume (~22:47) with no Application Error. Lid/Modern Standby repros later (detached from the IDE) **survived** with `sessions.log` `start` only and no `crash.log`, so resume/GL is not the cause. Early exits match a **harness artifact**: Vector/soak started under Cursor/agent was killed when the host died (job object); no Application Error / no `exit` line. `soak.ps1` / `lid-test.ps1` now start via `Win32_Process.Create` + `cmd start`. Diagnostics: exit code + `crash.log` tail on soak fail; panics/`run_native` Err → `crash.log`; GUI start/exit → `sessions.log`; `VECTOR_DATA_DIR` skips global registration.

| Hours | Interval | First WS / private MiB | Last WS / private MiB | Peak WS / private | Private slope MiB/h | Grew? | Series |
|---|---|---|---|---|---|---|---|
| ~4.2 (partial) | 1 min | 87.4 / 51.2 | 53.8 / 47.8 | 87.4 / 51.2 | −1.01 | no | `soak-s5-20261212-183333.csv` |
| ~7.6 of 8 | 1 min | 87.4 / 51.2 | 58.2 / 51.2 | 87.4 / 51.2 | +0.83 | no | `soak-s5-20261212-224922.csv` (421 samples; one 29 min Modern Standby gap ~00:54–01:22; stopped ~06:26 with no soak.ps1 summary — host/Cursor likely gone; old binary so no `sessions.log`) |
| **8 (full)** | 1 min | 98.8 / 51.7 | 64.8 / 47.6 | 98.9 / 51.7 | **0** | **no** | `soak-s5-20261213-113618.csv` (477 samples; detached Vector + detached `soak.ps1` host; 0.1.15 binary with `sessions.log` / `crash.log`; Δ private −4.1 reads as flat, not a shrink; summary written 2026-12-13 19:36) |

#### Lid / Modern Standby (detached)

`lid-test.ps1` on 2026-12-13 (`target\release\vector.exe` 0.1.15). Close lid ~10 min, open, wait ~15. Both passes: process still alive, `sessions.log` = `start` only, no `crash.log`.

| Mode | Result | Data dir |
|---|---|---|
| Minimized | survived | `_lid_lid-min_20261213-102510` |
| Open window | survived | `_lid_lid-open_20261213-110139` |

History-independence microbench: `Cache::load` light 0.26 ms vs 50k done history 0.32 ms. Toast latency still unmeasured.

## Results (macOS virtual machine)

These tables are **this Apple M4 Pro virtual machine only**, not a physical Mac. Competitor apps were not installed here, so there is no Mac compare table. Windows private-byte and Task Scheduler numbers do not transfer: Mac reports RSS and phys footprint, and closed-app reminders on macOS are in-app banners rather than a scheduler wake.

| CPU | RAM | OS | Date | Vector |
|---|---|---|---|---|
| Apple M4 Pro (Virtual), 12 cores | 20.0 GB | macOS 26.6.2 | 2026-12-20 | 0.1.22 release `target/release/vector` (8.9 MiB) |

Throwaway `VECTOR_DATA_DIR`. Start is first on-screen window. Idle samples are 5 s apart after a 30 s settle. Logs: `bench/results/mac-20261220/` (gitignored).

### S1–S4

| Scenario | First start ms | Warm start median (min-max) ms | Idle CPU % | RSS MiB | Footprint MiB |
|---|---|---|---|---|---|
| S1 start, 10×1 min | 323 | 182 (150-338) | 0.287 | 106.1 | 35.9 |
| S2 idle open, 3×10 min | 328 | 174 (171-177) | 0.318 | 106.1 | 35.7 |
| S3 idle minimized, 3×10 min | 147 | 172 (170-175) | 0 | 106.9 | 40.5 |
| S4 timer running, 3×10 min | 143 | — | 0.754 | 109.1 | 37.1 |

Notes:
- Open-window idle CPU stayed near **0.32% of all cores** (about 4% of one core). A follow-up 10 s sample measured **0.42 CPU seconds while focused** and **0.00 while another app was frontmost**. Minimized S3 read **0**. Quote the focused open-window figure for S2; do not describe this Mac build as near-zero CPU while the window is focused and open.
- S4 median CPU is 0.754. Runs were 0.729, 0.754, and 2.070; the third window is an outlier, and memory stayed flat.
- S1 warm max 338 ms is run 2 only; the other warm starts were 150–191 ms.
- Minimized footprint (~40.5 MiB) is higher than open footprint (~35.7 MiB) on this machine. RSS stayed about 106–107 MiB either way.
- One Vector process in every run.

### Data scale (Vector)

`macos.py scale` median of 3×3 min, default Today view, all seeded tasks open.

| Tasks | DB MiB | Import s | Start ms | GUI idle RSS MiB | Idle footprint MiB | Idle CPU % | Cache::load median ms |
|---|---|---|---|---|---|---|---|
| 0 | 0.4 | 0.0 | 162 | 106.0 | 36.7 | 0.283 | |
| 1,000 | 0.5 | 0.0 | 178 | 107.2 | 36.6 | 0.304 | 1.47 |
| 10,000 | 1.2 | 0.1 | 169 | 112.7 | 41.9 | 0.259 | 10.27 |
| 50,000 | 4.5 | 0.3 | 333 | 134.8 | 61.4 | 0.380 | 59.73 |

`Cache::load` p95: 1.79 ms at 1k, 12.27 ms at 10k, 62.54 ms at 50k. History microbench: light 0.11 ms vs 50k done history 0.10 ms. 1k start median includes one 344 ms first run.

### Inbox @ 10k (open, all due today)

`macos.py inbox --tasks 10000 --minutes 3` (`VECTOR_SCREEN=inbox`). One run.

| Tasks | Idle RSS MiB | Idle footprint MiB | Idle CPU % | Start ms |
|---|---|---|---|---|
| 10,000 | 113.1 | 41.6 | 0.345 | 157 |

Same ballpark as default-view 10k (112.7 RSS / 41.9 footprint).

### S5 soak

Smoke (`--hours 0.05 --minimize`): 4 samples, RSS 107.2 MiB, footprint 40.8, slope 0, no growth.

A full 8-hour minimized soak did not finish on this VM. The machine rebooted during the long runs (`kern.boottime` moved; `sessions.log` has `start` only and no `crash.log`). The longest uninterrupted series is **7.09 hours**.

| Hours | Interval | First RSS / footprint MiB | Last RSS / footprint MiB | Peak RSS / footprint | Footprint slope MiB/h | Grew? | Series |
|---|---|---|---|---|---|---|---|
| 0.05 smoke | 1 min | 107.2 / 40.8 | 107.2 / 40.8 | 107.2 / 40.8 | 0 | no | smoke |
| 2.89 (reboot) | 1 min | 107.1 / 40.7 | 107.0 / 38.3 | 107.2 / 40.8 | 0 | no | first 8 h attempt, cut by reboot |
| **7.09 (reboot)** | 1 min | 107.2 / 40.6 | 107.0 / 38.6 | 107.2 / 40.6 | **−0.37** | **no** | longest series; VM reboot ~7.1 h |
| 0.18 (reboot) | 1 min | 106.8 / 40.7 | 106.8 / 40.8 | 106.8 / 40.8 | 0 | no | retry cut by reboot |
| 0.18 (reboot) | 1 min | 107.0 / 40.7 | 107.1 / 40.7 | 107.1 / 40.7 | 0 | no | later retry cut by reboot |

On the 7.09 h series, footprint slope uses samples after the first 10% warm-up. RSS stayed within 106.9–107.2 MiB. Footprint ended 2.0 MiB below the warm-up sample. That is flat-to-down, not growth. Do not quote an 8-hour Mac soak from this VM.

### S7 closed app

After the GUI benches, no `vector` process was running. This VM has no Windows toast / Task Scheduler path to time.

## Results (Ubuntu)

These tables are from one Cloud VM, not the Windows laptop or the macOS VM above. Do not compare the MiB figures across machines: Windows rows are Working Set / Private bytes, Mac rows are RSS / phys footprint, and these Linux rows are RSS / private memory from `/proc`.

| CPU | RAM | OS | Date | Vector |
|---|---|---|---|---|
| Intel Xeon, 4 cores | 15.6 GB | Ubuntu 24.04.5 LTS | 2026-12-20 / 2026-12-21 | 0.1.22, release binary 14.35 MiB |

Method for this pass: throwaway `VECTOR_DATA_DIR`, 30 s settle, 5 s samples. RSS is `VmRSS` of the process tree. Private memory is `Private_Clean + Private_Dirty` from `smaps_rollup`. CPU % is process-tree CPU seconds / wall / cores. Start time is milliseconds until an X11 window titled Vector appears. Quoted idle CPU is the median of samples after the first baseline sample. A few window averages were lowered when the VM paused; those sample medians stayed stable. Re-run with `linux.py` using the commands above.

### Footprint

| Scenario | Runs | First start ms | Warm start ms | Idle CPU % | RSS MiB | Private MiB |
|---|---|---|---|---|---|---|
| S1 start, window open | 10 × 1 min | 34 | median 50 (34–53) | 0.20 | 122.7 | 85.5 |
| S2 idle, window open | 3 × 10 min | 35 | 52–89 | 0.20 | 122.6 | 85.8 |
| S3 idle, minimized | 3 × 10 min | 52 | 54–65 | 0.00 | 122.6 | 86.8 |
| S4 timer running, window open | 3 × 10 min | 33 | 62–69 | 1.80 | 123.3 | 88.6 |

Each run was one process. Minimized runs were checked as `Iconic` with `_NET_WM_STATE_HIDDEN`. Minimized sample CPU peaked at 0.05%, the floor of this 5-second sample. S4 started a fresh timer on every run; the window showed the countdown and Stop timer. Open-window idle stayed near 0.20% of the machine. S1 first start (34 ms) was faster than the warm median (50 ms) on this VM. S2–S4 published warm min–max only; a `linux.py` rerun prints the warm median.

### Data scale

Today view, median of 3 × 3 min. All seeded tasks were open.

| Tasks | DB MiB | Import s | Start ms | GUI idle RSS MiB | Idle private MiB | Idle CPU % | Cache::load median ms |
|---|---|---|---|---|---|---|---|
| 0 | 0.4 | 0.0 | 50 | 122.6 | 86.8 | 0.20 | |
| 1,000 | 0.5 | 0.0 | 84 | 124.8 | 89.0 | 0.25 | 1.60 |
| 10,000 | 1.2 | 0.1 | 50 | 129.8 | 94.1 | 0.25 | 13.81 |
| 50,000 | 4.6 | 0.4 | 82 | 155.6 | 119.8 | 0.35 | 79.44 |

`Cache::load` p95 was 1.64 ms at 1k, 16.34 ms at 10k, and 83.91 ms at 50k. History microbench: light 0.14 ms, 50k done history 0.14 ms.

### Inbox @ 10k (open, all due today)

`VECTOR_SCREEN=inbox`, one run × 3 min.

| Tasks | Idle RSS MiB | Idle private MiB | Idle CPU % | Start ms |
|---|---|---|---|---|
| 10,000 | 128.5 | 93.8 | 0.25 | 67 |

One sample spiked to 4.54%, so the window average was 0.51%. The sample median stayed 0.25%.

### S5 soak

Minimized, 1-minute samples, 480 samples. Every sample was RSS 122.6 MiB and private 88.0 MiB. Private delta 0.0 MiB, private slope 0.0 MiB/h, growth flag clear. No `crash.log`. The VM paused early in the wall-clock window; the process stayed up and the 480 samples remained one minute apart. Soak private (88.0 MiB) is from a separate minimized run than S3 (86.8 MiB).

| Hours | Interval | First RSS / private MiB | Last RSS / private MiB | Peak RSS / private | Private slope MiB/h | Grew? |
|---|---|---|---|---|---|---|
| 8 | 1 min | 122.6 / 88.0 | 122.6 / 88.0 | 122.6 / 88.0 | 0 | no |

Competitor compare, lid suspend, and the closed-app reminder toast were not run on this Ubuntu VM.

## Reading the numbers

- Idle CPU should read as near zero / below resolution. Steady non-zero means repaint or polling.
- Memory that grows across S5 points to a leak; mild growth with open-task count is expected.
- Report limits honestly: single machine, start ≠ first paint, Start ms is noisy, no sync/network cost measured.
