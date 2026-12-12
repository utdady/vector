# Vector benchmarks

Goal: show, with numbers anyone can reproduce, that Vector stays near-zero CPU when idle and stays responsive with a lot of data.
These measure footprint and speed only. They say nothing about features or quality.

Scripts live in [`bench/`](bench/). Result CSVs go under `bench/results/` (gitignored).

| Script | Platform |
|---|---|
| `measure.ps1` | Windows |
| `compare.ps1` | Windows (Vector vs To Do / Todoist / Notion / Obsidian) |
| `scale.ps1` | Windows (0 / 1k / 10k / 50k via `VECTOR_DATA_DIR` + `--import`) |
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
| 12th Gen Intel Core i7-1255U | 15.7 GB | Windows 11 Home | Balanced | 2026-12-12 | 0.1.15 (working tree: scale/`--import`/cull; not a new tag) |

## Scenarios and commands

From `bench/`, after `cargo build --release`:

| ID | Scenario | How |
|---|---|---|
| S1 | First + warm start | `.\measure.ps1 -Exe ..\target\release\vector.exe -Label s1 -Minutes 1 -Runs 10` |
| S2 | Idle, window open | `.\measure.ps1 -Exe <exe> -Label s2 -Minutes 10 -Runs 3` |
| S3 | Idle, minimized | add `-Minimize -Runs 3` |
| S4 | Timer running | start a timer, then `.\measure.ps1 -Name vector -Label s4 -Minutes 10 -Runs 3` |
| S5 | 8-hour soak, minimized | `-Minutes 480 -IntervalSec 30` |
| S6 | Data scale | `.\scale.ps1 -Runs 1 -Minutes 1 -Sizes 0,1000` (smoke), then `.\scale.ps1 -RunCargoBench` |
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

Competitor rows use `compare.ps1` (−Runs 3 −Minutes 5). Vector competitor row is from that method (2026-12-11). Obsidian / Microsoft To Do were the same script earlier that day. Competitor datasets were whatever was already in each app (not matched ~50-task seeds).

| App | First start ms | Warm start median (min–max) ms | Idle CPU % open | Idle CPU % min | Idle WS MiB | Idle private MiB | Minimized WS MiB | Procs |
|---|---|---|---|---|---|---|---|---|
| Vector | 923 | 110 (69–151) | below resolution | below resolution | 96.1 | 52.0 | 83.3 | 1 |
| Microsoft To Do | 2018 | 2848 (2221–3474) | 0.056 | 0.084† | 208.9 | 109.7 | 193.2† | 1 |
| Todoist (MSIX) | 6957 | 5006 (4897–5116) | 1.546 | 0.028 | 980.3 | 611.8 | 917.8 | 6 |
| Notion | 1757 | 1467 (1298–1636) | 0.028 | 0.000 | 1121.1 | 923.4 | 1021.7 | 16 |
| Obsidian | 613 | 511 (381–641) | 0.028 | 0.000 | 565.0 | 453.5 | 434.4 | 4 |

†Microsoft To Do is a Store app and is **suspended when minimized** — minimized CPU/WS are not comparable as a win. Do **not** claim a 20–40 MiB RAM target. Store/AppsFolder starts (To Do, Todoist) include activation overhead. Do **not** claim fastest first start (Obsidian’s first start was lower).

On this machine, Vector’s idle working set and private bytes were lower than the Electron and Store apps tested above. That claim is single-machine and method-bound; re-run `compare.ps1` before repeating it elsewhere.

### Data scale (Vector)

`scale.ps1 -RunCargoBench` on 2026-12-12 (throwaway `VECTOR_DATA_DIR`, default view only, median of 3×3 min). All seeded tasks are open, so `Cache::load` still tracks **open-set size**, not completed history (see history microbench below).

| Tasks | DB MiB | Import s | Start ms | GUI idle WS MiB | Idle private MiB | Idle CPU % | Cache::load median ms |
|---|---|---|---|---|---|---|---|
| 0 | 0.2 | 0 | 110 | 87.4 | 51.0 | below resolution | |
| 1,000 | 0.3 | 1.1 | 245 | 87.6 | 51.1 | below resolution | 4.32 |
| 10,000 | 0.9 | 1.0 | 77 | 91.2 | 56.6 | below resolution | 21.22 |
| 50,000 | 3.9 | 1.1 | 46 | 106.2 | 74.1 | below resolution | 171.56 |

Pre-cull reviewer figure (~216 MiB at 10k) is superseded: **91.2 MiB** idle WS here at 10k on the default view. Inbox / Goals / Upcoming with the list scrolled were not auto-sampled — re-check those views by hand if needed. History-independence microbench: `Cache::load` light 0.26 ms vs 50k done history 0.32 ms. S5 soak and toast latency still unmeasured.

## Reading the numbers

- Idle CPU should read as near zero / below resolution. Steady non-zero means repaint or polling.
- Memory that grows across S5 points to a leak; mild growth with open-task count is expected.
- Report limits honestly: single machine, start ≠ first paint, no sync/network cost measured.
