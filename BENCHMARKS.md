# Vector benchmarks

Goal: show, with numbers anyone can reproduce, that Vector is light when idle and stays fast with a lot of data.
These measure footprint and speed only. They say nothing about features or quality, so don't compare those here.

Scripts live in [`bench/`](bench/). Result CSVs go under `bench/results/` (gitignored).

## Rules

- Same machine, same power plan (plugged in, "Balanced"), nothing else running, Defender scans idle.
- 3 runs per scenario; report the **median**. Record machine specs once.
- Measure the **whole process tree** (WebView2/Electron helper processes count toward the app).
- Report both Working Set (what's in RAM, double counts shared pages across processes) and Private bytes (what the app alone allocated).
- Compare against 2–3 apps you actually consider alternatives, under the same conditions and the same window state.

## Machine

| CPU | RAM | OS | Power plan | Date | Vector version |
|---|---|---|---|---|---|
| 12th Gen Intel Core i7-1255U | 15.7 GB | Windows 11 Home | Balanced | 2026-12-10 | 0.1.15 |

## Scenarios and commands

From the `bench` folder, after `cargo build --release`:

| ID | Scenario | How |
|---|---|---|
| S1 | Cold start to visible window | `.\measure.ps1 -Exe ..\target\release\vector.exe -Label s1 -Minutes 1` (10 runs, drop the first, median `cold_start_ms`) |
| S2 | Idle, window open, 10 min | `.\measure.ps1 -Exe <exe> -Label s2 -Minutes 10` |
| S3 | Idle, minimized, 10 min | add `-Minimize` |
| S4 | Vector timer running, 10 min | start a timer in the app, then `.\measure.ps1 -Name vector -Label s4 -Minutes 10` |
| S5 | 8-hour soak, minimized (memory growth) | `-Minutes 480 -IntervalSec 30` |
| S6 | Data scale: 0 / 1k / 10k / 50k tasks | `.\gen_template.ps1 -Goals 50 -TasksPerGoal 200`, import via Data → Import into a fresh DB, repeat S1 and S2; plus the `perf_cache_load_scales` test |
| S7 | Closed-app reminder | confirm no `vector.exe` process while closed; compare toast time to the scheduled time in Task Scheduler history |

Microbench (no GUI):

```
cargo test --release perf_ -- --ignored --nocapture
```

`Cache::load` times include a full `list_tasks` scan; the in-memory cache then keeps only open tasks plus those done today.

## Results

| App | Version | Exe MB | Cold start ms | Idle CPU % (mean / p95) | Idle WS MB | Idle private MB | Minimized WS MB | Procs |
|---|---|---|---|---|---|---|---|---|
| Vector | 0.1.15 | 7.68 | 92 | 0.008 / 0 | 113.6 | 52.4 | 92.7 | 1 |
| App B | — | | | | | | | |
| App C | — | | | | | | | |

Notes for this fill:

- **S1** cold start: 10 runs `[938, 41, 34, 43, 45, 92, 392, 550, 204, 221]` ms; drop first → median **92** ms.
- **S2** idle window open 10 min: cpu mean 0.008% (p95 0 — most samples were 0; max 1%), WS mean 113.6 MB, private mean 52.4 MB, 1 process.
- **S3** idle minimized 10 min: cpu mean 0%, WS mean 92.7 MB, private mean 56.5 MB.
- **S4** timer running 10 min: cpu mean 0%, WS mean 112.2 MB, private mean 50.7 MB (same ballpark as idle open).
- **S5** 8-hour soak: not run.
- **S7** after quit: **0** `vector.exe` processes. Toast-vs-scheduler latency not timed this pass.
- Competitors (App B / C): not measured.

### Data scale (Vector)

| Tasks | Cache::load median ms | Cold start ms | Idle WS MB |
|---|---|---|---|
| 0 | | | |
| 1,000 | 7.27 | | |
| 10,000 | 42.29 | | |
| 50,000 | 167.59 | | |

`Cache::load` from `cargo test --release perf_cache_load_scales -- --ignored --nocapture` (p95: 11.06 / 67.73 / 310.58 ms). GUI cold start / idle WS at those scales not re-measured this pass.

## Reading the numbers

- Idle CPU should be ~0.0%. A steady non-zero value means something is repainting or polling.
- Memory that grows across S5 points to a leak.
- Report limits honestly: single machine, Windows only, no sync or network cost measured.
