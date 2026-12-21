#!/usr/bin/env python3
"""Linux counterpart to the Windows bench scripts (measure / scale / inbox / soak).

Uses a throwaway VECTOR_DATA_DIR, times start until an X11 window titled Vector
appears, and samples the process tree. Memory is RSS (VmRSS) plus private memory
(Private_Clean + Private_Dirty from smaps_rollup). CPU is cumulative CPU seconds
/ wall / cores. Needs an X11 display plus xprop, xwininfo, and xdotool.

Examples (from bench/):
  python3 linux.py measure --exe ../target/release/vector --label s2 --minutes 10 --runs 3 --fresh
  python3 linux.py measure --exe ../target/release/vector --label s3 --minutes 10 --runs 3 --minimize --fresh
  python3 linux.py timer --exe ../target/release/vector --minutes 10 --runs 3
  python3 linux.py scale --exe ../target/release/vector
  python3 linux.py inbox --exe ../target/release/vector --tasks 10000 --minutes 3
  python3 linux.py soak --exe ../target/release/vector --hours 0.05 --minimize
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
CLK_TCK = os.sysconf(os.sysconf_names["SC_CLK_TCK"]) if sys.platform.startswith("linux") else 100


def cores() -> int:
    return os.cpu_count() or 1


def median(xs: list[float]) -> float:
    return float(statistics.median(xs)) if xs else 0.0


def mean(xs: list[float]) -> float:
    return float(sum(xs) / len(xs)) if xs else 0.0


def require_tools() -> None:
    if not os.environ.get("DISPLAY"):
        raise RuntimeError("DISPLAY is not set; linux.py needs an X11 session")
    missing = [name for name in ("xprop", "xwininfo", "xdotool") if shutil.which(name) is None]
    if missing:
        raise RuntimeError(
            "missing " + ", ".join(missing) + "; install x11-utils and xdotool"
        )


def read_proc(pid: int) -> tuple[float, int] | None:
    """Return (cpu_seconds, rss_bytes) or None if the pid is gone."""
    try:
        with open(f"/proc/{pid}/stat", encoding="utf-8") as handle:
            parts = handle.read().split()
        cpu = (int(parts[13]) + int(parts[14])) / CLK_TCK
        rss = 0
        with open(f"/proc/{pid}/status", encoding="utf-8") as handle:
            for line in handle:
                if line.startswith("VmRSS:"):
                    rss = int(line.split()[1]) * 1024
                    break
        return cpu, rss
    except (FileNotFoundError, ProcessLookupError, ValueError, IndexError, OSError):
        return None


def private_bytes(pid: int) -> int | None:
    try:
        text = Path(f"/proc/{pid}/smaps_rollup").read_text(encoding="utf-8")
    except (FileNotFoundError, ProcessLookupError, PermissionError, OSError):
        return None
    clean = dirty = None
    for line in text.splitlines():
        if line.startswith("Private_Clean:"):
            clean = int(line.split()[1]) * 1024
        elif line.startswith("Private_Dirty:"):
            dirty = int(line.split()[1]) * 1024
    if clean is None or dirty is None:
        return None
    return clean + dirty


def children_pids(root: int) -> set[int]:
    ids = {root}
    changed = True
    while changed:
        changed = False
        try:
            entries = list(Path("/proc").iterdir())
        except OSError:
            return ids
        for ent in entries:
            if not ent.name.isdigit():
                continue
            pid = int(ent.name)
            if pid in ids:
                continue
            try:
                raw = (ent / "stat").read_text(encoding="utf-8")
                ppid = int(raw[raw.rfind(")") + 2 :].split()[1])
            except (FileNotFoundError, ValueError, IndexError, OSError):
                continue
            if ppid in ids:
                ids.add(pid)
                changed = True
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


def xprop(window_id: str, *props: str) -> str:
    try:
        return subprocess.check_output(
            ["xprop", "-id", window_id, *props],
            text=True,
            stderr=subprocess.DEVNULL,
        )
    except subprocess.CalledProcessError:
        return ""


def client_windows() -> list[str]:
    try:
        out = subprocess.check_output(
            ["xprop", "-root", "_NET_CLIENT_LIST"],
            text=True,
            stderr=subprocess.DEVNULL,
        )
    except subprocess.CalledProcessError:
        return []
    if "#" not in out:
        return []
    return [part.strip() for part in out.split("#", 1)[1].split(",") if part.strip()]


def window_title(window_id: str) -> str:
    text = xprop(window_id, "_NET_WM_NAME", "WM_NAME")
    for line in text.splitlines():
        if " = " not in line:
            continue
        value = line.split(" = ", 1)[1].strip()
        if value.startswith('"') and value.endswith('"'):
            return value[1:-1]
    return ""


def window_pid(window_id: str) -> int | None:
    text = xprop(window_id, "_NET_WM_PID")
    for line in text.splitlines():
        if line.startswith("_NET_WM_PID") and " = " in line:
            try:
                return int(line.split(" = ", 1)[1].strip())
            except ValueError:
                return None
    return None


def find_vector_window(pid: int) -> str | None:
    for window_id in client_windows():
        if window_pid(window_id) != pid:
            continue
        title = window_title(window_id)
        if title == "Vector" or title.startswith("Vector"):
            return window_id
    # Fallback: mapped windows whose title contains Vector, matched by pid.
    try:
        tree = subprocess.check_output(
            ["xwininfo", "-root", "-tree"],
            text=True,
            stderr=subprocess.DEVNULL,
        )
    except subprocess.CalledProcessError:
        return None
    for line in tree.splitlines():
        line = line.strip()
        if not line.startswith("0x") or "Vector" not in line:
            continue
        window_id = line.split()[0]
        if window_pid(window_id) == pid:
            return window_id
    return None


def wait_for_window(pid: int, timeout: float = 30.0) -> str | None:
    deadline = time.time() + timeout
    while time.time() < deadline:
        if read_proc(pid) is None:
            return None
        window_id = find_vector_window(pid)
        if window_id:
            return window_id
        time.sleep(0.01)
    return None


def window_minimized(window_id: str) -> bool:
    state = xprop(window_id, "WM_STATE", "_NET_WM_STATE")
    iconic = "Iconic" in state
    hidden = "_NET_WM_STATE_HIDDEN" in state
    return iconic and hidden


def minimize_pid(pid: int) -> bool:
    window_id = find_vector_window(pid)
    if not window_id:
        return False
    subprocess.run(
        ["xdotool", "windowactivate", "--sync", window_id],
        check=False,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    )
    time.sleep(0.2)
    subprocess.run(
        ["xdotool", "windowminimize", window_id],
        check=False,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    )
    time.sleep(0.6)
    return window_minimized(window_id)


def focus_and_type_timer(pid: int) -> None:
    window_id = find_vector_window(pid)
    if not window_id:
        raise RuntimeError("Vector window missing before timer start")
    subprocess.run(
        ["xdotool", "windowactivate", "--sync", window_id],
        check=False,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    )
    time.sleep(0.8)
    # Today does not preselect a row; Down selects the first task, T starts its timer.
    subprocess.run(["xdotool", "key", "--window", window_id, "Down"], check=False)
    time.sleep(0.2)
    subprocess.run(["xdotool", "key", "--window", window_id, "t"], check=False)
    time.sleep(0.8)


def machine() -> dict[str, str]:
    cpu = "?"
    ram = "?"
    os_name = "linux"
    try:
        for line in Path("/proc/cpuinfo").read_text(encoding="utf-8").splitlines():
            if line.startswith("model name"):
                cpu = line.split(":", 1)[1].strip()
                break
    except OSError:
        pass
    try:
        for line in Path("/proc/meminfo").read_text(encoding="utf-8").splitlines():
            if line.startswith("MemTotal:"):
                ram = f"{int(line.split()[1]) / 1024 / 1024:.1f}"
                break
    except OSError:
        pass
    try:
        pretty = Path("/etc/os-release").read_text(encoding="utf-8")
        for line in pretty.splitlines():
            if line.startswith("PRETTY_NAME="):
                os_name = line.split("=", 1)[1].strip().strip('"')
                break
    except OSError:
        pass
    return {"cpu": cpu, "ram_gb": ram, "os": os_name, "cores": str(cores())}


@dataclass
class WindowStats:
    cpu_pct: float
    cpu_sample_median_pct: float
    rss_mib: float
    private_mib: float
    procs: int


def sample_tree(root: int) -> tuple[float, int, int, int]:
    """Return (cpu_seconds, rss_bytes, private_bytes, procs) for the tree."""
    tree = children_pids(root)
    cpu = 0.0
    rss = 0
    private = 0
    live = 0
    for pid in tree:
        st = read_proc(pid)
        if st is None:
            continue
        priv = private_bytes(pid)
        if priv is None:
            if read_proc(pid) is None:
                continue
            raise RuntimeError(f"private-memory sample failed for pid {pid}")
        live += 1
        cpu += st[0]
        rss += st[1]
        private += priv
    return cpu, rss, private, live


def measure_window(root: int, seconds: float, interval: float) -> WindowStats:
    n = max(1, int(seconds / interval))
    prev_cpu = None
    prev_t = time.time()
    cpu_total = 0.0
    wall_total = 0.0
    rss_vals: list[float] = []
    priv_vals: list[float] = []
    sample_cpus: list[float] = []
    max_procs = 0
    for _ in range(n):
        time.sleep(interval)
        if read_proc(root) is None:
            raise RuntimeError("Vector exited during sampling")
        cpu, rss, private, procs = sample_tree(root)
        if procs == 0:
            raise RuntimeError("Vector exited during sampling")
        now = time.time()
        dt = now - prev_t
        sample_pct = 0.0
        if prev_cpu is not None and dt > 0:
            delta = max(0.0, cpu - prev_cpu)
            cpu_total += delta
            wall_total += dt
            sample_pct = delta / dt / cores() * 100.0
            sample_cpus.append(sample_pct)
        prev_cpu = cpu
        prev_t = now
        rss_vals.append(rss / (1024 * 1024))
        priv_vals.append(private / (1024 * 1024))
        max_procs = max(max_procs, procs)
    cpu_pct = (cpu_total / wall_total / cores() * 100.0) if wall_total > 0 else 0.0
    # Drop nothing further: the first interval is the baseline (prev_cpu starts empty).
    sample_median = median(sample_cpus) if sample_cpus else 0.0
    return WindowStats(
        cpu_pct=cpu_pct,
        cpu_sample_median_pct=sample_median,
        rss_mib=mean(rss_vals),
        private_mib=mean(priv_vals),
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
    window_id = wait_for_window(proc.pid, 30.0)
    start_ms = int((time.time() - t0) * 1000)
    if proc.poll() is not None:
        raise RuntimeError(f"Vector exited during start (code {proc.returncode})")
    if not window_id:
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
    require_tools()
    exe = Path(args.exe).resolve()
    out = Path(args.outdir)
    out.mkdir(parents=True, exist_ok=True)
    data_dir = Path(args.data_dir) if args.data_dir else out / f"_{args.label}"
    if args.fresh and data_dir.exists():
        shutil.rmtree(data_dir)
    data_dir.mkdir(parents=True, exist_ok=True)
    info = machine()
    rows = []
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
            "cpu_sample_median_pct": round(stats.cpu_sample_median_pct, 4),
            "rss_mean_mib": round(stats.rss_mib, 1),
            "private_mean_mib": round(stats.private_mib, 1),
            **info,
        }
        rows.append(row)
        for key, value in row.items():
            print(f"{key:24}= {value}")
        if not args.keep_running:
            kill_tree(children_pids(proc.pid))
            time.sleep(2)
    summary = out / "linux-summary.csv"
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
        print(f"  idle_cpu_sample_median_pct median={median([r['cpu_sample_median_pct'] for r in rows])}")
        print(f"  rss_mean_mib median={median([r['rss_mean_mib'] for r in rows])}")
        print(f"  private_mean_mib median={median([r['private_mean_mib'] for r in rows])}")
    return 0


def cmd_timer(args: argparse.Namespace) -> int:
    """S4: seed one due-today task, start the timer with T, then sample."""
    require_tools()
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
    info = machine()
    rows = []
    proc, start_ms = start_and_wait(exe, data_dir, "today")
    try:
        focus_and_type_timer(proc.pid)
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
                "cpu_sample_median_pct": round(stats.cpu_sample_median_pct, 4),
                "rss_mean_mib": round(stats.rss_mib, 1),
                "private_mean_mib": round(stats.private_mib, 1),
                "processes": stats.procs,
                **info,
            }
            rows.append(row)
            for key, value in row.items():
                print(f"{key:24}= {value}")
    finally:
        kill_tree(children_pids(proc.pid))
    summary = out / "linux-s4.csv"
    with summary.open("w", newline="", encoding="utf-8") as handle:
        writer = csv.DictWriter(handle, fieldnames=list(rows[0].keys()))
        writer.writeheader()
        writer.writerows(rows)
    print(
        f"S4 median CPU {median([r['cpu_sample_median_pct'] for r in rows])} "
        f"RSS {median([r['rss_mean_mib'] for r in rows])} "
        f"private {median([r['private_mean_mib'] for r in rows])}"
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
    require_tools()
    exe = Path(args.exe).resolve()
    out = Path(args.outdir)
    out.mkdir(parents=True, exist_ok=True)
    sandbox = out / "_scale"
    flat = []
    table = [
        "| Tasks | DB MiB | Import s | Start ms | GUI idle RSS MiB | Idle private MiB | Idle CPU % | Procs |",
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
                    "private_mib": round(stats.private_mib, 1),
                    "cpu_pct": round(stats.cpu_sample_median_pct, 4),
                }
            )
        table.append(
            "| {:,} | {:.1f} | {:.1f} | {} | {:.1f} | {:.1f} | {} | {} |".format(
                task_count,
                db_mib(data_dir),
                import_s,
                int(median([r[0] for r in runs])),
                median([r[1].rss_mib for r in runs]),
                median([r[1].private_mib for r in runs]),
                cpu_label(median([r[1].cpu_sample_median_pct for r in runs])),
                max(r[1].procs for r in runs),
            )
        )
    csv_path = out / "linux-scale-runs.csv"
    with csv_path.open("w", newline="", encoding="utf-8") as handle:
        writer = csv.DictWriter(handle, fieldnames=list(flat[0].keys()))
        writer.writeheader()
        writer.writerows(flat)
    md_path = out / "linux-scale-table.md"
    md_path.write_text("\n".join(table) + "\n", encoding="utf-8")
    print("\n".join(table))
    return 0


def cmd_inbox(args: argparse.Namespace) -> int:
    require_tools()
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
    starts, cpus, rss, priv = [], [], [], []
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
        cpus.append(stats.cpu_sample_median_pct)
        rss.append(stats.rss_mib)
        priv.append(stats.private_mib)
    line = (
        f"Inbox@{args.tasks} open (due today) | start_med_ms={median(starts):.0f} | "
        f"idle_RSS_MiB={median(rss):.1f} | private_MiB={median(priv):.1f} | "
        f"CPU%={cpu_label(median(cpus))} | runs={args.runs} minutes={args.minutes}"
    )
    print(line)
    stamp = datetime.now().strftime("%Y%m%d-%HHmmss")
    (out / f"linux-inbox-at-{args.tasks}-{stamp}.txt").write_text(line + "\n", encoding="utf-8")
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
    require_tools()
    exe = Path(args.exe).resolve()
    out = Path(args.outdir)
    out.mkdir(parents=True, exist_ok=True)
    stamp = datetime.now().strftime("%Y%m%d-%HHmmss")
    data_dir = Path(args.data_dir) if args.data_dir else out / f"_soak_{stamp}"
    data_dir.mkdir(parents=True, exist_ok=True)
    run_exe = Path(tempfile.gettempdir()) / f"vector-soak-{stamp}"
    shutil.copy2(exe, run_exe)
    run_exe.chmod(0o755)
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
            handle, fieldnames=["t_min", "rss_mib", "private_mib", "procs", "flag"]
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
                _cpu, rss, private, procs = sample_tree(proc.pid)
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
                "private_mib": round(private / (1024 * 1024), 1),
                "procs": procs,
                "flag": "",
            }
            rows.append(row)
            writer.writerow(row)
            handle.flush()
            print(
                f"soak t={row['t_min']} rss={row['rss_mib']} private={row['private_mib']}",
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
    peak_priv = max(r["private_mib"] for r in rows)
    priv_slope = slope_per_hour([(r["t_min"], r["private_mib"]) for r in warm])
    delta = last["private_mib"] - first["private_mib"]
    grew = delta > args.growth_mib or (
        args.hours >= 1 and priv_slope is not None and priv_slope > args.slope_mib_per_hour
    )
    text = (
        f"hours={args.hours} samples={len(rows)}\n"
        f"first_rss_private={first['rss_mib']} / {first['private_mib']}\n"
        f"last_rss_private={last['rss_mib']} / {last['private_mib']}\n"
        f"peak_rss_private={peak_rss} / {peak_priv}\n"
        f"private_delta_mib={delta:.1f}\n"
        f"private_slope_mib_per_hour={priv_slope}\n"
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
    if not sys.platform.startswith("linux"):
        print("bench/linux.py is for Linux", file=sys.stderr)
        return 2
    parser = build_parser()
    args = parser.parse_args()
    if getattr(args, "sizes", None) and isinstance(args.sizes, str):
        args.sizes = [int(x) for x in args.sizes.split(",") if x.strip()]
    try:
        return args.func(args)
    except RuntimeError as err:
        print(str(err), file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
