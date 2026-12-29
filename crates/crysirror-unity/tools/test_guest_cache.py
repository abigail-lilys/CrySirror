#!/usr/bin/env python3
# SPDX-License-Identifier: MPL-2.0
"""Compare the same Windows IL2CPP startup with caching off, cold and warm."""
import argparse
import csv
import hashlib
import json
import math
import os
from pathlib import Path
import re
import statistics
import subprocess
import sys
import tempfile
import time


def digest(path):
    with path.open("rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def loop_report(line):
    match = re.fullmatch(
        rb"guest loop joins: (\d+) submitted entries, (\d+) dispatch hits, (\d+) workers, "
        rb"(\d+) pending, (\d+) published groups, (\d+) stale", line.strip())
    if not match:
        raise ValueError("unexpected guest JIT report")
    return dict(zip(("entries", "dispatch_hits", "workers", "pending", "published", "stale"),
                    map(int, match.groups())))


def run(args, root, ordinal, mode, player, role):
    path = root / f"{ordinal}-{mode}"
    path.mkdir()
    capture = path / "last.png"
    timeline = path / "frames.csv"
    cmd = [str(player.resolve()), "play", str(args.game.resolve()), "--headless",
           "--no-audio", "--data-dir", str(path / "state"), "--frames", str(args.frames),
           "--capture", str(capture)]
    env = dict(os.environ, CRYSIRROR_GUEST_CACHE_REPORT="1",
               CRYSIRROR_GUEST_CACHE="0" if mode == "off" else str(root / f"cache-{role}"),
               CRYSIRROR_UNITY_DRAW_REPORT=str(path / "draw.txt"),
               CRYSIRROR_HEADLESS_FRAME_CSV=str(timeline))
    if args.input_track:
        cmd.extend(["--input-track", str(args.input_track.resolve())])
    joins = cpus = None
    if args.compare_cpus or args.compare_workers:
        env["CRYSIRROR_GUEST_MEMORY_REPORT"] = "1"
    if args.compare_cpus:
        env.pop("CRYSIRROR_GUEST_CPUS", None)
        if role == "baseline":
            env["CRYSIRROR_GUEST_CPUS"] = "1"
    if args.compare_workers:
        env["CRYSIRROR_GUEST_JIT_WORKERS"] = "0" if role == "baseline" else str(args.compare_workers)
    start = time.monotonic()
    with (path / "run.log").open("wb") as log, subprocess.Popen(
            cmd, env=env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT) as child:
        connected = None
        cache = None
        for line in child.stdout:
            log.write(line)
            if line.startswith(b"unity il2cpp-guest: connected"):
                connected = time.monotonic() - start
            if args.compare_cpus and line.startswith(b"guest vCPU:"):
                text = line.decode()
                counts = re.match(r"guest vCPU: (\d+) configured, (\d+) threads,", text)
                if not counts:
                    raise ValueError("unexpected guest CPU report")
                cpus = dict(configured=int(counts[1]), threads=int(counts[2]))
                cpus.update({k: int(v) for k, v in re.findall(r"(\w+): (\d+)", text)})
            if (args.compare_cpus or args.compare_workers) and line.startswith(b"guest loop joins:"):
                joins = loop_report(line)
            if line.startswith(b"guest stencils:"):
                cache = dict(re.findall(r"(\w+)=(\w+)", line.decode()))
        # Per-process peak. RUSAGE_CHILDREN would carry the previous peak forward.
        _, status, usage = os.wait4(child.pid, 0)
        child.returncode = os.waitstatus_to_exitcode(status)
    elapsed = time.monotonic() - start
    if child.returncode or connected is None:
        raise RuntimeError(f"guest startup failed, see {path / 'run.log'}")
    if args.compare_cpus:
        if not cpus or "committed" not in cpus or "peak_concurrent" not in cpus:
            raise RuntimeError(f"no scheduling evidence in {path}")
        if role == "baseline" and (cpus["configured"] != 1 or cpus["committed"]):
            raise RuntimeError(f"baseline must use a single guest CPU in {path}")
    if args.compare_workers:
        expected = int(env["CRYSIRROR_GUEST_JIT_WORKERS"])
        if not joins or not joins["entries"] or joins["workers"] != expected:
            raise RuntimeError(f"requested JIT path did not run in {path}")
        if expected and not joins["published"]:
            raise RuntimeError(f"no background compilation published in {path}")
    if (cache is not None) != (mode != "off"):
        raise RuntimeError(f"unexpected cache state in {path}")
    if cache:
        if cache["flushed"] != "true" or int(cache["rejected"]):
            raise RuntimeError(f"failed writes or rejected stencils in {path}")
        if mode == "hot" and not int(cache["hits"]):
            raise RuntimeError(f"no cross-process reuse in {path}")
    with timeline.open() as stream:
        ordered = [int(row["work_us"]) / 1000 for row in csv.DictReader(stream)]
    frames = sorted(ordered)
    if len(frames) != args.frames:
        raise RuntimeError(f"got {len(frames)} frames in {path}")
    peak = usage.ru_maxrss * (1 if sys.platform == "darwin" else 1024)
    return dict(mode=mode, role=role, command=cmd, seconds=elapsed, connected_seconds=connected,
                first_frame_ms=ordered[0], worst_frame=ordered.index(frames[-1]), max_ms=frames[-1],
                stalls_250ms=[(i, ms) for i, ms in enumerate(ordered) if ms >= 250],
                cpu_user_seconds=usage.ru_utime, cpu_system_seconds=usage.ru_stime,
                median_ms=statistics.median(frames), p95_ms=frames[math.ceil(.95 * len(frames)) - 1],
                p99_ms=frames[math.ceil(.99 * len(frames)) - 1], peak_rss_bytes=peak,
                png=digest(capture), cache=cache, joins=joins, cpus=cpus)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("player", type=Path)
    parser.add_argument("game", type=Path)
    comparison = parser.add_mutually_exclusive_group()
    comparison.add_argument("--compare-cpus", action="store_true",
                            help="compare one guest CPU with automatic capacity, keeping JIT settings fixed")
    comparison.add_argument("--compare-workers", type=int,
                            help="compare synchronous joins with background codegen using one binary")
    parser.add_argument("--input-track", type=Path, help="replay the same input for each launch")
    comparison.add_argument("--baseline", type=Path,
                        help="prime each binary separately, then measure warm baseline, new, new, baseline")
    parser.add_argument("--output", default=Path("target"), type=Path)
    parser.add_argument("--frames", type=int, default=8)
    args = parser.parse_args()
    if args.frames < 1 or sys.platform not in ("darwin", "linux"):
        parser.error("requires macOS or Linux and a positive frame count")
    for key in ("CRYSIRROR_NO_JIT", "CRYSIRROR_IL2CPP_TRACE_CALLS", "CRYSIRROR_GUEST_JIT_MAP"):
        if key in os.environ:
            parser.error(f"unset {key} before measuring")
    args.output.mkdir(parents=True, exist_ok=True)
    root = Path(tempfile.mkdtemp(prefix="guest-cache-", dir=args.output.resolve()))
    print(root, flush=True)
    players = {"new": args.player}
    schedule = [("new", mode) for mode in ("off", "cold", "hot", "hot", "off")]
    if args.compare_workers is not None and args.compare_workers < 1:
        parser.error("--compare-workers requires a positive worker count")
    if args.baseline or args.compare_workers or args.compare_cpus:
        # Avoid sharing compiled output across binaries. Balance drift in machine
        # temperature by placing the baseline on both sides of the candidate.
        players["baseline"] = args.baseline or args.player
        schedule = [("baseline", "cold"), ("new", "cold"),
                    ("baseline", "hot"), ("new", "hot"), ("new", "hot"), ("baseline", "hot")]
    hashes = {role: digest(player) for role, player in players.items()}
    rows = []
    for i, (role, mode) in enumerate(schedule):
        player = players[role]
        if hashes[role] != digest(player):
            raise RuntimeError("binary changed between runs")
        row = run(args, root, i, mode, player, role)
        print(json.dumps(row), flush=True)
        rows.append(row)
        (root / "metrics.json").write_text(json.dumps(dict(
            binary=hashes["new"], binaries=hashes, runs=rows), indent=2))
    if args.compare_cpus and not any(row["cpus"]["overlaps"] for row in rows):
        print("No overlapping guest work recorded in this scene.", file=sys.stderr)
    if len({row["png"] for row in rows}) != 1:
        raise RuntimeError("last frames differ, review the images before comparing performance")


if __name__ == "__main__":
    main()
