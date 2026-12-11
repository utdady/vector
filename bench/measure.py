#!/usr/bin/env python3
"""Measure start time, idle CPU and RSS of a desktop app on Linux/macOS (process tree), MiB.

Examples:
  python3 measure.py --exe ../target/release/vector --label s2 --minutes 10 --runs 3
  python3 measure.py --name vector --label already-running --minutes 5

Run 1 start_ms is "first start" (process up + optional window wait is best-effort; reboot for a
true cold start). CPU is total CPU seconds / wall / cores. Columns are MiB.
"""
from __future__ import annotations

import argparse
import csv
import os
import signal
import statistics
import subprocess
import sys
import time
from dataclasses import dataclass
from datetime import datetime, timezone
from pathlib import Path


def cores() -> int:
    return os.cpu_count() or 1


def median(xs: list[float]) -> float:
    if not xs:
        return 0.0
    return float(statistics.median(xs))


def p95(xs: list[float]) -> float:
    if not xs:
        return 0.0
    s = sorted(xs)
    i = min(len(s) - 1, max(0, int(__import__("math").ceil(0.95 * len(s)) - 1)))
    return s[i]


def read_stat(pid: int) -> tuple[float, int] | None:
    """Return (cpu_seconds, rss_bytes) for pid, or None if gone."""
    if sys.platform.startswith("linux"):
        try:
            with open(f"/proc/{pid}/stat", encoding="utf-8") as f:
                parts = f.read().split()
            # utime + stime in clock ticks
            ticks = os.sysconf(os.sysconf_names["SC_CLK_TCK"])
            cpu = (int(parts[13]) + int(parts[14])) / ticks
            with open(f"/proc/{pid}/status", encoding="utf-8") as f:
                rss = 0
                for line in f:
                    if line.startswith("VmRSS:"):
                        rss = int(line.split()[1]) * 1024  # kB -> bytes
                        break
            return cpu, rss
        except (FileNotFoundError, ProcessLookupError, ValueError, IndexError):
            return None
    # macOS / other: ps
    try:
        out = subprocess.check_output(
            ["ps", "-o", "pid=,ptime=,rss=", "-p", str(pid)],
            text=True,
        ).strip()
        if not out:
            return None
        # ptime is [[dd-]hh:]mm:ss — approximate via etime alternative: use %cpu poorly.
        # Prefer rss from ps (kB) and cpu from getrusage-like via ps -o time=.
        parts = out.split()
        if len(parts) < 3:
            return None
        rss_kb = int(parts[-1])
        # Without portable CPU seconds on macOS in few lines, sample %cpu via ps.
        out2 = subprocess.check_output(
            ["ps", "-o", "pid=,%cpu=", "-p", str(pid)],
            text=True,
        ).strip()
        pct = float(out2.split()[-1]) if out2 else 0.0
        # Encode instantaneous %cpu as fake cumulative by wall later — handled in sampler.
        return pct, rss_kb * 1024
    except (subprocess.CalledProcessError, ValueError, IndexError):
        return None


def children_pids(root: int) -> set[int]:
    """Best-effort process tree under root."""
    ids = {root}
    if sys.platform.startswith("linux"):
        # Walk /proc for children repeatedly.
        changed = True
        while changed:
            changed = False
            for ent in Path("/proc").iterdir():
                if not ent.name.isdigit():
                    continue
                pid = int(ent.name)
                if pid in ids:
                    continue
                try:
                    with open(ent / "stat", encoding="utf-8") as f:
                        # comm can contain spaces/parens — ppid is field after last ')'
                        raw = f.read()
                    ppid = int(raw[raw.rfind(")") + 2 :].split()[1])
                    if ppid in ids:
                        ids.add(pid)
                        changed = True
                except (FileNotFoundError, ValueError, IndexError, OSError):
                    continue
        return ids
    # macOS: pgrep -P recursively
    frontier = [root]
    while frontier:
        p = frontier.pop()
        try:
            out = subprocess.check_output(["pgrep", "-P", str(p)], text=True).strip()
        except subprocess.CalledProcessError:
            out = ""
        for line in out.splitlines():
            c = int(line.strip())
            if c not in ids:
                ids.add(c)
                frontier.append(c)
    return ids


def pids_by_name(name: str) -> list[int]:
    try:
        out = subprocess.check_output(["pgrep", "-x", name], text=True).strip()
    except subprocess.CalledProcessError:
        return []
    return [int(x) for x in out.splitlines() if x.strip()]


def kill_tree(pids: set[int]) -> None:
    for pid in sorted(pids, reverse=True):
        try:
            os.kill(pid, signal.SIGTERM)
        except ProcessLookupError:
            pass
    time.sleep(1)
    for pid in sorted(pids, reverse=True):
        try:
            os.kill(pid, signal.SIGKILL)
        except ProcessLookupError:
            pass


@dataclass
class Sample:
    t_sec: int
    procs: int
    cpu_pct: float
    rss_mib: float


def sample_window(roots: list[int], minutes: float, interval: float) -> tuple[list[Sample], float]:
    """Returns samples and window CPU % (cpu_seconds / wall / cores * 100)."""
    n = int(minutes * 60 / interval)
    prev_cpu: dict[int, float] = {}
    cpu_total = 0.0
    wall_total = 0.0
    samples: list[Sample] = []
    linux = sys.platform.startswith("linux")
    t0 = time.time()
    last = t0
    for k in range(n):
        tree: set[int] = set()
        for r in roots:
            tree |= children_pids(r)
        now = time.time()
        dt = now - last
        last = now
        cur: dict[int, float] = {}
        rss = 0
        delta = 0.0
        mac_pct_sum = 0.0
        for pid in tree:
            st = read_stat(pid)
            if st is None:
                continue
            cpu_or_pct, rss_b = st
            rss += rss_b
            if linux:
                cur[pid] = cpu_or_pct
                if pid in prev_cpu:
                    delta += max(0.0, cpu_or_pct - prev_cpu[pid])
            else:
                mac_pct_sum += cpu_or_pct  # already %cpu
        if linux:
            if prev_cpu and dt > 0:
                cpu_total += delta
                wall_total += dt
                pct = delta / dt / cores() * 100.0
            else:
                pct = 0.0
            prev_cpu = cur
        else:
            pct = mac_pct_sum / cores() if cores() else mac_pct_sum
            if dt > 0:
                # Approximate window from sample %cpu
                cpu_total += pct / 100.0 * dt * cores()
                wall_total += dt
        samples.append(
            Sample(
                t_sec=int(k * interval),
                procs=len(tree),
                cpu_pct=round(pct, 4),
                rss_mib=round(rss / (1024 * 1024), 1),
            )
        )
        time.sleep(interval)
    window = round(cpu_total / wall_total / cores() * 100.0, 4) if wall_total > 0 else 0.0
    return samples, window


def machine() -> dict[str, str]:
    cpu = "?"
    ram = "?"
    if sys.platform.startswith("linux"):
        try:
            for line in Path("/proc/cpuinfo").read_text(encoding="utf-8").splitlines():
                if line.startswith("model name"):
                    cpu = line.split(":", 1)[1].strip()
                    break
        except OSError:
            pass
        try:
            mem_kb = 0
            for line in Path("/proc/meminfo").read_text(encoding="utf-8").splitlines():
                if line.startswith("MemTotal:"):
                    mem_kb = int(line.split()[1])
                    break
            ram = f"{mem_kb / 1024 / 1024:.1f}"
        except OSError:
            pass
    else:
        try:
            cpu = subprocess.check_output(["sysctl", "-n", "machdep.cpu.brand_string"], text=True).strip()
        except (subprocess.CalledProcessError, FileNotFoundError):
            pass
        try:
            mem = int(subprocess.check_output(["sysctl", "-n", "hw.memsize"], text=True).strip())
            ram = f"{mem / 1024 / 1024 / 1024:.1f}"
        except (subprocess.CalledProcessError, FileNotFoundError, ValueError):
            pass
    return {"cpu": cpu, "ram_gb": ram, "os": f"{sys.platform}"}


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--exe", help="Path to executable to launch")
    ap.add_argument("--name", help="Process name if already running (pgrep -x)")
    ap.add_argument("--label", default="run")
    ap.add_argument("--minutes", type=float, default=10)
    ap.add_argument("--interval", type=float, default=5)
    ap.add_argument("--settle", type=float, default=30)
    ap.add_argument("--runs", type=int, default=1)
    ap.add_argument("--outdir", default="./results")
    ap.add_argument("--keep-running", action="store_true")
    args = ap.parse_args()
    if not args.exe and not args.name:
        ap.error("give --exe or --name")
    if args.runs < 1:
        ap.error("--runs must be >= 1")

    out = Path(args.outdir)
    out.mkdir(parents=True, exist_ok=True)
    summary_path = out / "summary.csv"
    write_header = not summary_path.exists()
    info = machine()
    aggregates: list[dict] = []

    for run in range(1, args.runs + 1):
        label = args.label if args.runs == 1 else f"{args.label}-r{run}"
        print(f"== {args.label} run {run}/{args.runs}")
        proc = None
        start_ms = None
        exe_mib = None
        roots: list[int] = []

        if args.exe:
            exe = Path(args.exe).resolve()
            if not exe.exists():
                print(f"missing exe: {exe}", file=sys.stderr)
                return 1
            exe_mib = round(exe.stat().st_size / (1024 * 1024), 2)
            if run > 1:
                for p in pids_by_name(exe.name):
                    kill_tree(children_pids(p))
                time.sleep(2)
            t0 = time.time()
            proc = subprocess.Popen([str(exe)], start_new_session=True)
            # Best-effort: wait until process is alive; no portable "window handle".
            while time.time() - t0 < 30:
                if proc.poll() is not None:
                    break
                if read_stat(proc.pid) is not None:
                    # Give the UI a moment to map a window.
                    time.sleep(0.05)
                    if time.time() - t0 >= 0.2:
                        break
                time.sleep(0.01)
            start_ms = int((time.time() - t0) * 1000)
            roots = [proc.pid]
        else:
            roots = pids_by_name(args.name)
            if not roots:
                print(f"no process named {args.name!r}", file=sys.stderr)
                return 1

        print(f"Settling for {args.settle}s ({label})...")
        time.sleep(args.settle)
        samples, cpu_window = sample_window(roots, args.minutes, args.interval)
        with (out / f"{label}-samples.csv").open("w", newline="", encoding="utf-8") as f:
            w = csv.DictWriter(f, fieldnames=["t_sec", "procs", "cpu_pct", "rss_mib"])
            w.writeheader()
            for s in samples:
                w.writerow(s.__dict__)

        rss_vals = [s.rss_mib for s in samples]
        row = {
            "label": label,
            "run": run,
            "start_kind": "first_start" if run == 1 else "warm",
            "when": datetime.now(timezone.utc).astimezone().isoformat(timespec="seconds"),
            "minutes": args.minutes,
            "exe_mib": exe_mib,
            "start_ms": start_ms,
            "processes": samples[-1].procs if samples else 0,
            "cpu_window_pct": cpu_window,
            "cpu_sample_mean_pct": round(sum(s.cpu_pct for s in samples) / len(samples), 4) if samples else 0,
            "cpu_sample_p95_pct": round(p95([s.cpu_pct for s in samples]), 3),
            "rss_mean_mib": round(sum(rss_vals) / len(rss_vals), 1) if rss_vals else 0,
            "rss_max_mib": max(rss_vals) if rss_vals else 0,
            **info,
        }
        aggregates.append(row)
        with summary_path.open("a", newline="", encoding="utf-8") as f:
            w = csv.DictWriter(f, fieldnames=list(row.keys()))
            if write_header:
                w.writeheader()
                write_header = False
            w.writerow(row)
        for k, v in row.items():
            print(f"{k:24}= {v}")

        if proc is not None and not args.keep_running:
            kill_tree(children_pids(proc.pid))
            time.sleep(2)

    if args.runs > 1:
        print(f"\nAggregate {args.label} ({args.runs} runs):")
        print(f"  first_start_ms = {aggregates[0].get('start_ms')}")
        warm = [r["start_ms"] for r in aggregates[1:] if r.get("start_ms") is not None]
        if warm:
            print(f"  warm_start_ms median={median(warm):.0f} min={min(warm)} max={max(warm)}")
        cpus = [float(r["cpu_window_pct"]) for r in aggregates]
        rss = [float(r["rss_mean_mib"]) for r in aggregates]
        print(f"  idle_cpu_window_pct median={median(cpus)}")
        print(f"  rss_mean_mib median={median(rss)} min={min(rss)} max={max(rss)}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
