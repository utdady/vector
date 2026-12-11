# Vector benchmarks

Goal: show, with numbers anyone can reproduce, that Vector stays near-zero CPU when idle and stays responsive with a lot of data.
These measure footprint and speed only. They say nothing about features or quality.

Scripts live in [`bench/`](bench/). Result CSVs go under `bench/results/` (gitignored).

| Script | Platform |
|---|---|
| `measure.ps1` | Windows |
| `compare.ps1` | Windows (Vector vs To Do / Todoist / Obsidian) |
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

| CPU | RAM | OS | Power plan | Date | Vector version |
|---|---|---|---|---|---|
| 12th Gen Intel Core i7-1255U | 15.7 GB | Windows 11 Home | Balanced | 2026-12-10 | 0.1.15 |

## Scenarios and commands

From `bench/`, after `cargo build --release`:

| ID | Scenario | How |
|---|---|---|
| S1 | First + warm start | `.\measure.ps1 -Exe ..\target\release\vector.exe -Label s1 -Minutes 1 -Runs 10` (report run 1 as first start; median of runs 2+ as warm) |
| S2 | Idle, window open | `.\measure.ps1 -Exe <exe> -Label s2 -Minutes 10 -Runs 3` |
| S3 | Idle, minimized | add `-Minimize -Runs 3` |
| S4 | Timer running | start a timer, then `.\measure.ps1 -Name vector -Label s4 -Minutes 10 -Runs 3` |
| S5 | 8-hour soak, minimized | `-Minutes 480 -IntervalSec 30` |
| S6 | Data scale | `.\gen_template.ps1 -Goals 50 -TasksPerGoal 200` → 10k tasks; `-Goals 250` → 50k. Import into a **fresh** DB, then S1/S2 + `perf_cache_load_scales` |
| S7 | Closed-app reminder | no `vector` process while closed; toast vs Task Scheduler history |

Linux / macOS:

```bash
python3 measure.py --exe ../target/release/vector --label s2 --minutes 10 --runs 3
```

Competitors (Windows):

```powershell
.\compare.ps1 -Only Vector -Runs 1 -Minutes 1   # smoke first
.\compare.ps1 -Runs 3 -Minutes 5                # edit $Apps paths first
```

Microbench (no GUI; dataset matches `gen_template.ps1` + `generate_recurrences`):

```
cargo test --release perf_ -- --ignored --nocapture
```

`Cache::load` uses SQL `list_cache_tasks` (open + done today). Long lists skip off-screen row layout (44px stride).

## Results (Windows laptop, 2026-12-10)

Caveats from that pass: S2–S4 were **one run** each (rules want three); start “median 92 ms” was **warm** after dropping the first run; CPU “0.008%” was one 1% tick — treat as **below resolution**.

| App | Version | Exe MiB | First start ms | Warm start median (min–max) ms | Idle CPU % open | Idle CPU % min | Idle WS MiB | Idle private MiB | Minimized WS MiB | Procs |
|---|---|---|---|---|---|---|---|---|---|---|
| Vector | 0.1.15 | 7.68 | 938 | 92 (34–550) | below resolution | below resolution | 113.6 | 52.4 | 92.7 | 1 |
| Microsoft To Do | (Store) | | 2018 | 2848 (2221–3474) | 0.056 | 0.084† | 208.9 | 109.7 | 193.2† | 1 |
| Todoist | | | | | | | | | | |
| Obsidian | | | 613 | 511 (381–641) | 0.028 | 0.000 | 565.0 | 453.5 | 434.4 | 4 |

Competitor pass: `compare.ps1 -Only @("Microsoft To Do","Obsidian") -Runs 3 -Minutes 5` on the same machine (2026-12-11). †Microsoft To Do is a Store app and is **suspended when minimized** — minimized CPU/WS are not comparable as a win. Do **not** claim a 20–40 MiB RAM target. Todoist not run this pass.

### Data scale (Vector)

| Tasks | Cache::load median ms | GUI idle WS MiB | Notes |
|---|---|---|---|
| 0 | | ~114 (this machine) | baseline idle |
| 1,000 | *(re-run after filter)* | | |
| 10,000 | *(re-run)* | ~216 (reviewer machine) | ~10 KiB/task WS growth observed elsewhere; re-measure after row culling |
| 50,000 | *(re-run; use `-Goals 250`)* | | |

Older microbench (pre SQL filter, tasks-only template, no warm-up): 7.27 / 42.29 / 167.59 ms at 1k / 10k / 50k (p95 311 ms at 50k). Those numbers measured **all-open** loads on the UI thread via `reload()` — still a reason to keep open-set size sane. Re-run `perf_` to refresh.

## Reading the numbers

- Idle CPU should read as near zero / below resolution. Steady non-zero means repaint or polling.
- Memory that grows across S5 points to a leak; memory that grows with **task count** is expected to some degree — check list virtualization if WS jumps hard.
- Report limits honestly: single machine, start ≠ first paint, no sync/network cost measured.
