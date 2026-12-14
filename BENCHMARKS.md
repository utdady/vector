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
| `measure.py` | Linux / macOS |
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
| 12th Gen Intel Core i7-1255U | 15.7 GB | Windows 11 Home | Balanced | 2026-12-14 | 0.1.16 (6a0e683; tag `v0.1.16`) |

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

Linux / macOS:

```bash
python3 measure.py --exe ../target/release/vector --label s2 --minutes 10 --runs 3
```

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

All tables below are **Windows 11 only** on the machine above. CI compiles on macOS/Linux; those platforms have no soak or compare numbers here yet.

Competitor rows use `compare.ps1` (−Runs 3 −Minutes 5). **Vector** row re-measured on the 0.1.16 release build (2026-12-14); that run’s **59.5 MiB** minimized WS matches the soak’s ~55–65 MiB band (the older 83.3 figure was likely not truly minimized). Obsidian / Microsoft To Do / Todoist / Notion rows are from 2026-12-11 on the same machine and method (datasets were whatever was already in each app, not matched ~50-task seeds). Their minimized columns were taken with the pre-`IsIconic` script — treat as unverified until a full `compare.ps1` re-run. Current `compare.ps1` minimizes via `WM_SYSCOMMAND`/`SC_MINIMIZE` (egui often ignores plain `ShowWindow`), checks `IsIconic` on the **captured HWND** (`.MainWindowHandle` clears after minimize), retries `SW_FORCEMINIMIZE`, and writes `min_verified` to the CSV. A 1‑minute verified Vector smoke still sits near ~83 MiB WS until the working set trims; the published **59.5 MiB** is from the 5‑minute median.

| App | First start ms | Warm start median (min–max) ms | Idle CPU % open | Idle CPU % min | Idle WS MiB | Idle private MiB | Minimized WS MiB | Procs |
|---|---|---|---|---|---|---|---|---|
| Vector | 993 | 102 (92–112) | below resolution | below resolution | 86.5 | 50.8 | 59.5 | 1 |
| Microsoft To Do | 2018 | 2848 (2221–3474) | 0.056 | 0.084† | 208.9 | 109.7 | 193.2† | 1 |
| Todoist (MSIX) | 6957 | 5006 (4897–5116) | 1.546 | 0.028 | 980.3 | 611.8 | 917.8 | 6 |
| Notion | 1757 | 1467 (1298–1636) | 0.028 | 0.000 | 1121.1 | 923.4 | 1021.7 | 16 |
| Obsidian | 613 | 511 (381–641) | 0.028 | 0.000 | 565.0 | 453.5 | 434.4 | 4 |

†Microsoft To Do is a Store app and is **suspended when minimized** — minimized CPU/WS are not comparable as a win. Do **not** claim a 20–40 MiB RAM target. Store/AppsFolder starts (To Do, Todoist) include activation overhead. Do **not** claim fastest first start (Obsidian’s first start was lower).

On this machine, Vector’s idle working set and private bytes were lower than the Electron and Store apps tested above. That claim is single-machine and method-bound; competitor rows were not re-run for 0.1.16 — re-run full `compare.ps1` before repeating the comparison elsewhere.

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

## Reading the numbers

- Idle CPU should read as near zero / below resolution. Steady non-zero means repaint or polling.
- Memory that grows across S5 points to a leak; mild growth with open-task count is expected.
- Report limits honestly: single machine, start ≠ first paint, Start ms is noisy, no sync/network cost measured.
