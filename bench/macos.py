#!/usr/bin/env python3
"""macOS counterpart to the Windows bench scripts (measure / scale / inbox / soak).

Uses a throwaway VECTOR_DATA_DIR, times start until a window is on screen, and
samples the process tree. Memory is RSS (ps) plus phys footprint (footprint).
CPU is cumulative CPU seconds / wall / cores.

Examples (from bench/):
  python3 macos.py measure --exe ../target/release/vector --label s2 --minutes 10 --runs 3
  python3 macos.py measure --exe ../target/release/vector --label s3 --minutes 10 --runs 3 --minimize
  python3 macos.py scale --exe ../target/release/vector
  python3 macos.py inbox --exe ../target/release/vector --tasks 10000 --minutes 3
  python3 macos.py soak --exe ../target/release/vector --hours 0.05 --minimize
"""
from __future__ import annotations

import argparse
import csv
import json
import os
import shutil
import signal
import sqlite3
import statistics
import subprocess
import sys
import tempfile
import time
from dataclasses import dataclass
from datetime import datetime, timezone
from pathlib import Path

HERE = Path(__file__).resolve().parent
DEFAULT_OUT = HERE / "results"
HELPER_SRC = r"""
import CoreGraphics
import Foundation

let args = CommandLine.arguments
guard args.count >= 2, let pid = Int32(args[1]) else { exit(2) }
let timeout = args.count >= 3 ? (Double(args[2]) ?? 30) : 30
let deadline = Date().addingTimeInterval(timeout)
let opts: CGWindowListOption = [.optionOnScreenOnly, .excludeDesktopElements]
while Date() < deadline {
    if let list = CGWindowListCopyWindowInfo(opts, kCGNullWindowID) as? [[String: Any]] {
        for w in list {
            let owner = (w[kCGWindowOwnerPID as String] as? Int32)
                ?? (w[kCGWindowOwnerPID as String] as? Int).map { Int32($0) }
            let layer = w[kCGWindowLayer as String] as? Int ?? -1
            if owner == pid && layer == 0 {
                print("ok")
                exit(0)
            }
        }
    }
    usleep(10_000)
}
fputs("timeout\n", stderr)
exit(1)
"""


def cores() -> int:
    return os.cpu_count() or 1


def median(xs: list[float]) -> float:
    return float(statistics.median(xs)) if xs else 0.0


def mean(xs: list[float]) -> float:
    return float(sum(xs) / len(xs)) if xs else 0.0


def parse_ps_time(text: str) -> float:
    text = text.strip()
    days = 0
    if "-" in text:
        day_s, text = text.split("-", 1)
        days = int(day_s)
    parts = [float(p) for p in text.split(":")]
    sec = 0.0
    for part in parts:
        sec = sec * 60.0 + part
    return days * 86400.0 + sec


def read_ps(pid: int) -> tuple[float, int] | None:
    try:
        out = subprocess.check_output(
            ["ps", "-o", "time=,rss=", "-p", str(pid)],
            text=True,
            stderr=subprocess.DEVNULL,
        ).strip()
    except subprocess.CalledProcessError:
        return None
    if not out:
        return None
    parts = out.split()
    if len(parts) < 2:
        return None
    try:
        return parse_ps_time(parts[0]), int(parts[1]) * 1024
    except ValueError:
        return None


def children_pids(root: int) -> set[int]:
    ids = {root}
    frontier = [root]
    while frontier:
        parent = frontier.pop()
        try:
            out = subprocess.check_output(
                ["pgrep", "-P", str(parent)],
                text=True,
                stderr=subprocess.DEVNULL,
            ).strip()
        except subprocess.CalledProcessError:
            out = ""
        for line in out.splitlines():
            child = int(line.strip())
            if child not in ids:
                ids.add(child)
                frontier.append(child)
    return ids


def kill_tree(pids: set[int]) -> None:
    for pid in sorted(pids, reverse=True):
        try:
            os.kill(pid, signal.SIGTERM)
        except ProcessLookupError:
            pass
    time.sleep(0.6)
    for pid in sorted(pids, reverse=True):
        try:
            os.kill(pid, signal.SIGKILL)
        except ProcessLookupError:
            pass


def footprint_bytes(pid: int) -> int | None:
    try:
        out = subprocess.check_output(
            ["footprint", "-p", str(pid), "-f", "bytes", "--noCategories"],
            text=True,
            stderr=subprocess.DEVNULL,
        )
    except (subprocess.CalledProcessError, FileNotFoundError):
        return None
    for line in out.splitlines():
        if "Footprint:" in line:
            # "vector [pid]: 64-bit    Footprint: 12345 bytes (...)"
            after = line.split("Footprint:", 1)[1].strip()
            num = after.split()[0].replace(",", "")
            try:
                return int(num)
            except ValueError:
                return None
    return None


def helper_bin() -> Path:
    cache = Path(tempfile.gettempdir()) / "vector-macos-window-wait"
    src = Path(tempfile.gettempdir()) / "vector-macos-window-wait.swift"
    if cache.exists() and src.exists() and cache.stat().st_mtime >= src.stat().st_mtime:
        return cache
    src.write_text(HELPER_SRC, encoding="utf-8")
    subprocess.check_call(["swiftc", "-O", str(src), "-o", str(cache)])
    return cache


def wait_for_window(pid: int, timeout: float = 30.0) -> bool:
    helper = helper_bin()
    rc = subprocess.call(
        [str(helper), str(pid), str(timeout)],
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    )
    return rc == 0


def osascript(script: str) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        ["osascript", "-e", script],
        capture_output=True,
        text=True,
    )


def focus_pid(pid: int) -> None:
    osascript(
        f'tell application "System Events" to set frontmost of '
        f"(first process whose unix id is {pid}) to true"
    )


def minimize_pid(pid: int) -> bool:
    """winit windows reject `set miniaturized`; click the minimize button instead."""
    focus_pid(pid)
    time.sleep(0.2)
    result = osascript(
        "tell application \"System Events\"\n"
        f"  tell (first process whose unix id is {pid})\n"
        "    set frontmost to true\n"
        "    if (count of windows) is 0 then return \"false\"\n"
        "    click (first button of window 1 whose subrole is \"AXMinimizeButton\")\n"
        "    delay 0.6\n"
        "    return (value of attribute \"AXMinimized\" of window 1) as text\n"
        "  end tell\n"
        "end tell"
    )
    return result.returncode == 0 and "true" in result.stdout.lower()


def machine() -> dict[str, str]:
    cpu = subprocess.check_output(
        ["sysctl", "-n", "machdep.cpu.brand_string"], text=True
    ).strip()
    mem = int(subprocess.check_output(["sysctl", "-n", "hw.memsize"], text=True).strip())
    os_ver = subprocess.check_output(["sw_vers", "-productVersion"], text=True).strip()
    return {
        "cpu": cpu,
        "ram_gb": f"{mem / 1024 / 1024 / 1024:.1f}",
        "os": f"macOS {os_ver}",
        "cores": str(cores()),
    }


@dataclass
class WindowStats:
    cpu_pct: float
    rss_mib: float
    footprint_mib: float
    procs: int


def sample_tree(root: int) -> tuple[float, int, int, int]:
    """Return (cpu_seconds, rss_bytes, footprint_bytes, procs) for the tree."""
    tree = children_pids(root)
    cpu = 0.0
    rss = 0
    foot = 0
    live = 0
    for pid in tree:
        st = read_ps(pid)
        if st is None:
            continue
        live += 1
        cpu += st[0]
        rss += st[1]
        fb = footprint_bytes(pid)
        if fb is None:
            # A live pid with no footprint would otherwise publish 0 MiB.
            if read_ps(pid) is None:
                live -= 1
                cpu -= st[0]
                rss -= st[1]
                continue
            raise RuntimeError(f"footprint sample failed for pid {pid}")
        foot += fb
    return cpu, rss, foot, live


def measure_window(root: int, seconds: float, interval: float) -> WindowStats:
    n = max(1, int(seconds / interval))
    prev_cpu = None
    prev_t = time.time()
    cpu_total = 0.0
    wall_total = 0.0
    rss_vals: list[float] = []
    foot_vals: list[float] = []
    max_procs = 0
    for _ in range(n):
        time.sleep(interval)
        if read_ps(root) is None:
            raise RuntimeError("Vector exited during sampling")
        cpu, rss, foot, procs = sample_tree(root)
        if procs == 0:
            raise RuntimeError("Vector exited during sampling")
        now = time.time()
        dt = now - prev_t
        if prev_cpu is not None and dt > 0:
            cpu_total += max(0.0, cpu - prev_cpu)
            wall_total += dt
        prev_cpu = cpu
        prev_t = now
        rss_vals.append(rss / (1024 * 1024))
        foot_vals.append(foot / (1024 * 1024))
        max_procs = max(max_procs, procs)
    cpu_pct = (cpu_total / wall_total / cores() * 100.0) if wall_total > 0 else 0.0
    return WindowStats(
        cpu_pct=cpu_pct,
        rss_mib=mean(rss_vals),
        footprint_mib=mean(foot_vals),
        procs=max_procs,
    )


def launch(exe: Path, data_dir: Path, screen: str | None = None) -> subprocess.Popen:
    data_dir.mkdir(parents=True, exist_ok=True)
    env = os.environ.copy()
    env["VECTOR_DATA_DIR"] = str(data_dir)
    if screen:
        env["VECTOR_SCREEN"] = screen
    else:
        env.pop("VECTOR_SCREEN", None)
    return subprocess.Popen(
        [str(exe)],
        env=env,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
        start_new_session=True,
    )


def start_and_wait(exe: Path, data_dir: Path, screen: str | None = None) -> tuple[subprocess.Popen, int]:
    t0 = time.time()
    proc = launch(exe, data_dir, screen)
    ok = wait_for_window(proc.pid, 30.0)
    start_ms = int((time.time() - t0) * 1000)
    if proc.poll() is not None:
        raise RuntimeError(f"Vector exited during start (code {proc.returncode})")
    if not ok:
        kill_tree(children_pids(proc.pid))
        raise RuntimeError("Vector window did not appear within 30s")
    return proc, start_ms


def write_template(path: Path, goals: int, tasks_per_goal: int, due_today: bool) -> int:
    cats = ["Career", "Education", "Fitness", "Personal", "Finance", "Social"]
    prio = ["high", "medium", "low"]
    today = datetime.now().date()
    goal_list = []
    total = 0
    for g in range(1, goals + 1):
        tasks = []
        for t in range(1, tasks_per_goal + 1):
            if due_today:
                due = today.isoformat()
            else:
                due = today.fromordinal(today.toordinal() + (t % 90)).isoformat()
            tasks.append(
                {
                    "title": f"Bench g{g} task {t}",
                    "due_date": due,
                    "priority": prio[t % 3],
                }
            )
            total += 1
        goal_list.append(
            {
                "title": f"Bench goal {g}",
                "category": cats[g % len(cats)],
                "plan_days": 90,
                "milestones": [{"day": 30, "title": "Milestone 30"}],
                "metrics": [
                    {
                        "name": f"Metric {g}",
                        "unit": "u",
                        "baseline": 0,
                        "target": 100,
                        "direction": "up",
                    }
                ],
                "habits": [{"name": f"Habit {g}", "target_per_week": 5}],
                "tasks": tasks,
            }
        )
    path.write_text(json.dumps({"version": 2, "goals": goal_list}, separators=(",", ":")), encoding="utf-8")
    return total


def import_template(exe: Path, data_dir: Path, template: Path) -> float:
    data_dir.mkdir(parents=True, exist_ok=True)
    env = os.environ.copy()
    env["VECTOR_DATA_DIR"] = str(data_dir)
    t0 = time.time()
    proc = subprocess.run(
        [str(exe), "--import", str(template)],
        env=env,
        capture_output=True,
        text=True,
    )
    elapsed = time.time() - t0
    if proc.returncode != 0:
        raise RuntimeError(f"import failed ({proc.returncode}): {proc.stderr or proc.stdout}")
    return elapsed


def db_mib(data_dir: Path) -> float:
    total = 0
    for path in data_dir.glob("vector.db*"):
        total += path.stat().st_size
    return total / (1024 * 1024)


def cpu_label(pct: float) -> str:
    return "below resolution" if pct < 0.05 else f"{pct:.3f}"


def cmd_measure(args: argparse.Namespace) -> int:
    exe = Path(args.exe).resolve()
    out = Path(args.outdir)
    out.mkdir(parents=True, exist_ok=True)
    data_dir = Path(args.data_dir) if args.data_dir else out / f"_{args.label}"
    if args.fresh and data_dir.exists():
        shutil.rmtree(data_dir)
    data_dir.mkdir(parents=True, exist_ok=True)
    info = machine()
    rows = []
    helper_bin()
    for run in range(1, args.runs + 1):
        label = args.label if args.runs == 1 else f"{args.label}-r{run}"
        print(f"== {args.label} run {run}/{args.runs}", flush=True)
        proc, start_ms = start_and_wait(exe, data_dir, args.screen)
        minimized = False
        if args.minimize:
            minimized = minimize_pid(proc.pid)
            if not minimized:
                kill_tree(children_pids(proc.pid))
                raise RuntimeError("minimize failed")
        print(f"Settling for {args.settle}s ({label})...", flush=True)
        time.sleep(args.settle)
        if proc.poll() is not None:
            raise RuntimeError(f"Vector exited during settle (code {proc.returncode})")
        stats = measure_window(proc.pid, args.minutes * 60, args.interval)
        row = {
            "label": label,
            "run": run,
            "start_kind": "first_start" if run == 1 else "warm",
            "when": datetime.now(timezone.utc).astimezone().isoformat(timespec="seconds"),
            "minutes": args.minutes,
            "minimized": int(minimized),
            "start_ms": start_ms,
            "processes": stats.procs,
            "cpu_window_pct": round(stats.cpu_pct, 4),
            "rss_mean_mib": round(stats.rss_mib, 1),
            "footprint_mean_mib": round(stats.footprint_mib, 1),
            **info,
        }
        rows.append(row)
        for key, value in row.items():
            print(f"{key:24}= {value}")
        if not args.keep_running:
            kill_tree(children_pids(proc.pid))
            time.sleep(2)
    summary = out / "macos-summary.csv"
    write_header = not summary.exists()
    with summary.open("a", newline="", encoding="utf-8") as handle:
        writer = csv.DictWriter(handle, fieldnames=list(rows[0].keys()))
        if write_header:
            writer.writeheader()
        writer.writerows(rows)
    if args.runs > 1:
        starts = [r["start_ms"] for r in rows]
        warm = starts[1:]
        print(f"\nAggregate {args.label} ({args.runs} runs):")
        print(f"  first_start_ms = {starts[0]}")
        if warm:
            print(f"  warm_start_ms median={median(warm):.0f} min={min(warm)} max={max(warm)}")
        print(f"  idle_cpu_window_pct median={median([r['cpu_window_pct'] for r in rows])}")
        print(f"  rss_mean_mib median={median([r['rss_mean_mib'] for r in rows])}")
        print(f"  footprint_mean_mib median={median([r['footprint_mean_mib'] for r in rows])}")
    return 0


def cmd_timer(args: argparse.Namespace) -> int:
    """S4: seed one due-today task, start the timer with T, then sample."""
    exe = Path(args.exe).resolve()
    out = Path(args.outdir)
    out.mkdir(parents=True, exist_ok=True)
    data_dir = out / "_s4"
    if data_dir.exists():
        shutil.rmtree(data_dir)
    data_dir.mkdir(parents=True)
    template = data_dir / "seed.json"
    write_template(template, goals=1, tasks_per_goal=1, due_today=True)
    import_template(exe, data_dir, template)
    helper_bin()
    info = machine()
    rows = []
    proc, start_ms = start_and_wait(exe, data_dir, "today")
    try:
        focus_pid(proc.pid)
        time.sleep(0.8)
        # Today does not preselect a row; Down selects the first task, T starts its timer.
        osascript(
            'tell application "System Events"\n'
            "  key code 125\n"
            "  delay 0.2\n"
            '  keystroke "t"\n'
            "end tell"
        )
        time.sleep(0.8)
        db = data_dir / "vector.db"
        conn = sqlite3.connect(db)
        active = conn.execute(
            "SELECT COUNT(*) FROM focus_sessions WHERE seconds IS NULL"
        ).fetchone()[0]
        conn.close()
        if active < 1:
            raise RuntimeError("timer did not start after T; aborting S4")
        print(f"timer started; start_ms={start_ms}", flush=True)
        for run in range(1, args.runs + 1):
            print(f"== s4 run {run}/{args.runs}", flush=True)
            if run == 1:
                time.sleep(args.settle)
            if proc.poll() is not None:
                raise RuntimeError(f"Vector exited during S4 (code {proc.returncode})")
            stats = measure_window(proc.pid, args.minutes * 60, args.interval)
            row = {
                "label": f"s4-r{run}",
                "run": run,
                "start_ms": start_ms if run == 1 else "",
                "cpu_window_pct": round(stats.cpu_pct, 4),
                "rss_mean_mib": round(stats.rss_mib, 1),
                "footprint_mean_mib": round(stats.footprint_mib, 1),
                "processes": stats.procs,
                **info,
            }
            rows.append(row)
            for key, value in row.items():
                print(f"{key:24}= {value}")
    finally:
        kill_tree(children_pids(proc.pid))
    summary = out / "macos-s4.csv"
    with summary.open("w", newline="", encoding="utf-8") as handle:
        writer = csv.DictWriter(handle, fieldnames=list(rows[0].keys()))
        writer.writeheader()
        writer.writerows(rows)
    print(
        f"S4 median CPU {median([r['cpu_window_pct'] for r in rows])} "
        f"RSS {median([r['rss_mean_mib'] for r in rows])} "
        f"footprint {median([r['footprint_mean_mib'] for r in rows])}"
    )
    return 0


def sizes_for(task_count: int) -> tuple[int, int]:
    """Return (goals, tasks_per_goal) whose product equals task_count."""
    if task_count <= 0:
        return 0, 0
    if task_count <= 1000 and task_count % 10 == 0:
        return 10, task_count // 10
    if task_count > 1000 and task_count % 50 == 0:
        return 50, task_count // 50
    return 1, task_count


def cmd_scale(args: argparse.Namespace) -> int:
    exe = Path(args.exe).resolve()
    out = Path(args.outdir)
    out.mkdir(parents=True, exist_ok=True)
    sandbox = out / "_scale"
    helper_bin()
    flat = []
    table = [
        "| Tasks | DB MiB | Import s | Start ms | GUI idle RSS MiB | Idle footprint MiB | Idle CPU % | Procs |",
        "|---|---|---|---|---|---|---|---|",
    ]
    for task_count in args.sizes:
        data_dir = sandbox / f"n{task_count}"
        if data_dir.exists():
            shutil.rmtree(data_dir)
        data_dir.mkdir(parents=True)
        import_s = 0.0
        if task_count > 0:
            goals, per = sizes_for(task_count)
            template = data_dir / "seed.json"
            wrote = write_template(template, goals, per, due_today=False)
            if wrote != task_count:
                raise RuntimeError(f"seed wrote {wrote} tasks, expected {task_count}")
            import_s = import_template(exe, data_dir, template)
        runs = []
        for run in range(1, args.runs + 1):
            print(f"== {task_count} tasks, run {run}/{args.runs}", flush=True)
            proc, start_ms = start_and_wait(exe, data_dir)
            time.sleep(args.settle)
            if proc.poll() is not None:
                raise RuntimeError(f"Vector exited during settle (code {proc.returncode})")
            stats = measure_window(proc.pid, args.minutes * 60, args.interval)
            kill_tree(children_pids(proc.pid))
            time.sleep(2)
            runs.append((start_ms, stats))
            flat.append(
                {
                    "tasks": task_count,
                    "run": run,
                    "start_ms": start_ms,
                    "rss_mib": round(stats.rss_mib, 1),
                    "footprint_mib": round(stats.footprint_mib, 1),
                    "cpu_pct": round(stats.cpu_pct, 4),
                }
            )
        table.append(
            "| {:,} | {:.1f} | {:.1f} | {} | {:.1f} | {:.1f} | {} | {} |".format(
                task_count,
                db_mib(data_dir),
                import_s,
                int(median([r[0] for r in runs])),
                median([r[1].rss_mib for r in runs]),
                median([r[1].footprint_mib for r in runs]),
                cpu_label(median([r[1].cpu_pct for r in runs])),
                max(r[1].procs for r in runs),
            )
        )
    csv_path = out / "macos-scale-runs.csv"
    with csv_path.open("w", newline="", encoding="utf-8") as handle:
        writer = csv.DictWriter(handle, fieldnames=list(flat[0].keys()))
        writer.writeheader()
        writer.writerows(flat)
    md_path = out / "macos-scale-table.md"
    md_path.write_text("\n".join(table) + "\n", encoding="utf-8")
    print("\n".join(table))
    return 0


def cmd_inbox(args: argparse.Namespace) -> int:
    exe = Path(args.exe).resolve()
    out = Path(args.outdir)
    out.mkdir(parents=True, exist_ok=True)
    data_dir = out / "_inbox"
    if data_dir.exists():
        shutil.rmtree(data_dir)
    data_dir.mkdir(parents=True)
    goals, per = sizes_for(args.tasks)
    template = data_dir / "inbox.json"
    wrote = write_template(template, goals, per, due_today=True)
    if wrote != args.tasks:
        raise RuntimeError(f"seed wrote {wrote} tasks, expected {args.tasks}")
    print(f"Seeding {args.tasks} tasks (all due today)...", flush=True)
    import_template(exe, data_dir, template)
    today = datetime.now().date().isoformat()
    conn = sqlite3.connect(data_dir / "vector.db")
    conn.execute("UPDATE tasks SET due_date=?", (today,))
    conn.commit()
    print("updated", conn.total_changes)
    conn.close()
    helper_bin()
    starts, cpus, rss, foot = [], [], [], []
    for run in range(1, args.runs + 1):
        print(f"Run {run}/{args.runs} Inbox@{args.tasks}...", flush=True)
        proc, start_ms = start_and_wait(exe, data_dir, "inbox")
        time.sleep(args.settle)
        if proc.poll() is not None:
            raise RuntimeError(f"Vector exited during settle (code {proc.returncode})")
        stats = measure_window(proc.pid, args.minutes * 60, 5)
        kill_tree(children_pids(proc.pid))
        time.sleep(2)
        starts.append(start_ms)
        cpus.append(stats.cpu_pct)
        rss.append(stats.rss_mib)
        foot.append(stats.footprint_mib)
    line = (
        f"Inbox@{args.tasks} open (due today) | start_med_ms={median(starts):.0f} | "
        f"idle_RSS_MiB={median(rss):.1f} | footprint_MiB={median(foot):.1f} | "
        f"CPU%={cpu_label(median(cpus))} | runs={args.runs} minutes={args.minutes}"
    )
    print(line)
    stamp = datetime.now().strftime("%Y%m%d-%HHmmss")
    (out / f"macos-inbox-at-{args.tasks}-{stamp}.txt").write_text(line + "\n", encoding="utf-8")
    return 0


def slope_per_hour(rows: list[tuple[float, float]]) -> float | None:
    if len(rows) < 2:
        return None
    mx = mean([r[0] for r in rows])
    my = mean([r[1] for r in rows])
    num = 0.0
    den = 0.0
    for t_min, y in rows:
        dx = t_min - mx
        num += dx * (y - my)
        den += dx * dx
    if den == 0:
        return 0.0
    return (num / den) * 60.0


def cmd_soak(args: argparse.Namespace) -> int:
    exe = Path(args.exe).resolve()
    out = Path(args.outdir)
    out.mkdir(parents=True, exist_ok=True)
    stamp = datetime.now().strftime("%Y%m%d-%HHmmss")
    data_dir = Path(args.data_dir) if args.data_dir else out / f"_soak_{stamp}"
    data_dir.mkdir(parents=True, exist_ok=True)
    run_exe = Path(tempfile.gettempdir()) / f"vector-soak-{stamp}"
    shutil.copy2(exe, run_exe)
    run_exe.chmod(0o755)
    helper_bin()
    series = out / f"soak-{args.label}-{stamp}.csv"
    summary = out / f"soak-{args.label}-{stamp}-summary.txt"
    proc, _start_ms = start_and_wait(run_exe, data_dir)
    if args.minimize and not minimize_pid(proc.pid):
        kill_tree(children_pids(proc.pid))
        summary.write_text("FAIL minimize failed\n", encoding="utf-8")
        print(summary.read_text(encoding="utf-8"))
        return 1
    time.sleep(args.settle)
    rows: list[dict] = []
    end = time.time() + args.hours * 3600
    t0 = time.time()
    with series.open("w", newline="", encoding="utf-8") as handle:
        writer = csv.DictWriter(
            handle, fieldnames=["t_min", "rss_mib", "footprint_mib", "procs", "flag"]
        )
        writer.writeheader()
        while True:
            if proc.poll() is not None:
                crash = data_dir / "crash.log"
                tail = crash.read_text(encoding="utf-8")[-2000:] if crash.exists() else "no crash.log"
                summary.write_text(
                    f"FAIL Vector exited during soak (code {proc.returncode})\n{tail}\n",
                    encoding="utf-8",
                )
                print(summary.read_text(encoding="utf-8"))
                return 1
            try:
                _cpu, rss, foot, procs = sample_tree(proc.pid)
            except RuntimeError as err:
                summary.write_text(f"FAIL {err}\n", encoding="utf-8")
                print(summary.read_text(encoding="utf-8"))
                kill_tree(children_pids(proc.pid))
                return 1
            if procs == 0:
                summary.write_text("FAIL Vector exited during soak\n", encoding="utf-8")
                print(summary.read_text(encoding="utf-8"))
                return 1
            row = {
                "t_min": round((time.time() - t0) / 60.0, 2),
                "rss_mib": round(rss / (1024 * 1024), 1),
                "footprint_mib": round(foot / (1024 * 1024), 1),
                "procs": procs,
                "flag": "",
            }
            rows.append(row)
            writer.writerow(row)
            handle.flush()
            print(
                f"soak t={row['t_min']} rss={row['rss_mib']} footprint={row['footprint_mib']}",
                flush=True,
            )
            if time.time() >= end:
                break
            time.sleep(args.interval_min * 60)
    kill_tree(children_pids(proc.pid))
    warm = rows[max(1, len(rows) // 10) :]
    first = warm[0]
    last = warm[-1]
    peak_rss = max(r["rss_mib"] for r in rows)
    peak_foot = max(r["footprint_mib"] for r in rows)
    foot_slope = slope_per_hour([(r["t_min"], r["footprint_mib"]) for r in warm])
    delta = last["footprint_mib"] - first["footprint_mib"]
    grew = delta > args.growth_mib or (
        args.hours >= 1 and foot_slope is not None and foot_slope > args.slope_mib_per_hour
    )
    text = (
        f"hours={args.hours} samples={len(rows)}\n"
        f"first_rss_footprint={first['rss_mib']} / {first['footprint_mib']}\n"
        f"last_rss_footprint={last['rss_mib']} / {last['footprint_mib']}\n"
        f"peak_rss_footprint={peak_rss} / {peak_foot}\n"
        f"footprint_delta_mib={delta:.1f}\n"
        f"footprint_slope_mib_per_hour={foot_slope}\n"
        f"grew={grew}\n"
        f"series={series}\n"
    )
    summary.write_text(text, encoding="utf-8")
    print(text)
    return 1 if grew else 0


def build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = parser.add_subparsers(dest="cmd", required=True)

    measure = sub.add_parser("measure")
    measure.add_argument("--exe", required=True)
    measure.add_argument("--label", default="run")
    measure.add_argument("--minutes", type=float, default=10)
    measure.add_argument("--interval", type=float, default=5)
    measure.add_argument("--settle", type=float, default=30)
    measure.add_argument("--runs", type=int, default=1)
    measure.add_argument("--minimize", action="store_true")
    measure.add_argument("--keep-running", action="store_true")
    measure.add_argument("--screen")
    measure.add_argument("--data-dir")
    measure.add_argument("--fresh", action="store_true")
    measure.add_argument("--outdir", default=str(DEFAULT_OUT))
    measure.set_defaults(func=cmd_measure)

    timer = sub.add_parser("timer")
    timer.add_argument("--exe", required=True)
    timer.add_argument("--minutes", type=float, default=10)
    timer.add_argument("--interval", type=float, default=5)
    timer.add_argument("--settle", type=float, default=30)
    timer.add_argument("--runs", type=int, default=3)
    timer.add_argument("--outdir", default=str(DEFAULT_OUT))
    timer.set_defaults(func=cmd_timer)

    scale = sub.add_parser("scale")
    scale.add_argument("--exe", required=True)
    scale.add_argument("--sizes", default="0,1000,10000,50000")
    scale.add_argument("--runs", type=int, default=3)
    scale.add_argument("--minutes", type=float, default=3)
    scale.add_argument("--interval", type=float, default=5)
    scale.add_argument("--settle", type=float, default=30)
    scale.add_argument("--outdir", default=str(DEFAULT_OUT))
    scale.set_defaults(func=cmd_scale)

    inbox = sub.add_parser("inbox")
    inbox.add_argument("--exe", required=True)
    inbox.add_argument("--tasks", type=int, default=10000)
    inbox.add_argument("--minutes", type=float, default=3)
    inbox.add_argument("--runs", type=int, default=1)
    inbox.add_argument("--settle", type=float, default=30)
    inbox.add_argument("--outdir", default=str(DEFAULT_OUT))
    inbox.set_defaults(func=cmd_inbox)

    soak = sub.add_parser("soak")
    soak.add_argument("--exe", required=True)
    soak.add_argument("--hours", type=float, default=8)
    soak.add_argument("--interval-min", type=float, default=1)
    soak.add_argument("--settle", type=float, default=30)
    soak.add_argument("--growth-mib", type=float, default=20)
    soak.add_argument("--slope-mib-per-hour", type=float, default=2)
    soak.add_argument("--minimize", action="store_true")
    soak.add_argument("--data-dir")
    soak.add_argument("--label", default="s5")
    soak.add_argument("--outdir", default=str(DEFAULT_OUT))
    soak.set_defaults(func=cmd_soak)
    return parser


def main() -> int:
    if sys.platform != "darwin":
        print("bench/macos.py is for macOS", file=sys.stderr)
        return 2
    parser = build_parser()
    args = parser.parse_args()
    if getattr(args, "sizes", None) and isinstance(args.sizes, str):
        args.sizes = [int(x) for x in args.sizes.split(",") if x.strip()]
    return args.func(args)


if __name__ == "__main__":
    raise SystemExit(main())
