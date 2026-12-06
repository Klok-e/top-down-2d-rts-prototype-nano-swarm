#!/usr/bin/env python3
"""Run AI Battles across layouts and seeds and summarise their outcomes."""

import argparse
from concurrent.futures import ThreadPoolExecutor, as_completed
import contextlib
import csv
import itertools
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time

from nano_swarm_control import request
from offscreen_launcher import ROOT, cargo_launch


LAYOUTS = ("standard", "flanks")
SWARMS = (0, 1)
SWARM_FIELDS = (
    "elimination_seconds", "chargers_built", "power_stations_built", "power_lines_built",
    "charger_pulses", "construction_minerals_spent",
)
COLUMNS = (
    "layout", "seed", "status", "termination_reason", "outcome",
    *(f"swarm_{swarm}_{field}" for swarm in SWARMS for field in SWARM_FIELDS),
    "stats", "log", "error",
)
# Entries accumulate across polls: a whole battle's samples can exceed the client's response limit.
CURSORS = {
    "samples": ("after_sample", "last_sample"),
    "hitches": ("after_hitch", "last_hitch"),
    "mineral_starvation_onsets": ("after_mineral_starvation_onset", "last_mineral_starvation_onset"),
}
POLL_TICKS = 1_800
STARTUP_SECONDS = 120
REQUEST_SECONDS = 120
SHUTDOWN_SECONDS = 30


def parse_layouts(text):
    layouts = list(dict.fromkeys(text.split(",")))
    unknown = [layout for layout in layouts if layout not in LAYOUTS]
    if unknown:
        raise argparse.ArgumentTypeError(f"unknown layouts {unknown}; choose from {', '.join(LAYOUTS)}")
    return layouts


def parse_seeds(text):
    """Parse seeds and inclusive ranges, such as `11,42` or `1-6`."""
    seeds = []
    for part in text.split(","):
        first, dash, last = part.partition("-")
        try:
            start = int(first)
            end = int(last) if dash else start
        except ValueError:
            raise argparse.ArgumentTypeError(f"invalid seed or range: {part!r}") from None
        if end < start:
            raise argparse.ArgumentTypeError(f"empty seed range: {part}")
        seeds.extend(range(start, end + 1))
    return list(dict.fromkeys(seeds))


def positive_int(text):
    value = int(text)
    if value < 1:
        raise argparse.ArgumentTypeError("must be at least 1")
    return value


def call(control, method, params=None):
    response = request(control, REQUEST_SECONDS, method, params)
    if not response["ok"]:
        raise RuntimeError(f"{method} failed: {response['error']}")
    return response["result"]


def wait_for_startup(process, control):
    deadline = time.monotonic() + STARTUP_SECONDS
    while not control.exists():
        if process.poll() is not None:
            raise RuntimeError(f"process exited during startup with status {process.returncode}")
        if time.monotonic() >= deadline:
            raise TimeoutError("startup timed out")
        time.sleep(0.05)


def collect_stats(control):
    entries = {name: [] for name in CURSORS}
    cursors = {}
    while True:
        stats = call(control, "battle.stats", cursors)
        for name, (after, last) in CURSORS.items():
            entries[name].extend(stats[name])
            if stats[last] is not None:
                cursors[after] = stats[last]
        if stats["summary"]["status"] != "in_progress":
            return {**stats, **entries}
        call(control, "frame.wait", {"fixed_ticks": POLL_TICKS})


def stop(process):
    if process.poll() is None:
        process.terminate()
        try:
            process.wait(timeout=SHUTDOWN_SECONDS)
        except subprocess.TimeoutExpired:
            process.kill()
            process.wait()


def outcome_columns(stats):
    summary = stats["summary"]
    row = {key: summary[key] for key in ("status", "termination_reason", "outcome")}
    for swarm in stats["samples"][-1]["swarms"]:
        for field in SWARM_FIELDS:
            row[f"swarm_{swarm['swarm']}_{field}"] = swarm[field]
    return row


def run_battle(binary, base_env, layout, seed, max_ticks, tuning, policy, output):
    name = f"{layout}-{seed}"
    directory = output / name
    log_path = directory / "process.log"
    tuning_copy = directory / "balance.ron"
    stats_path = directory / "stats.json"
    row = {"layout": layout, "seed": seed, "log": str(log_path.relative_to(output))}
    command = [
        str(binary), "--simulation-only", "--scenario", "ai-battle",
        "--layout", layout, "--seed", str(seed), "--max-ticks", str(max_ticks),
        "--tuning-file", str(tuning_copy),
        *(["--policy", str(policy)] if policy else []),
    ]
    try:
        directory.mkdir()
        tuning_copy.write_bytes(tuning)
        with tempfile.TemporaryDirectory(prefix="nsw-") as runtime, log_path.open("w") as log:
            env = dict(base_env, XDG_RUNTIME_DIR=runtime, XDG_CONFIG_HOME=str(directory / "config"))
            process = subprocess.Popen(command, cwd=ROOT, env=env, stdout=log, stderr=subprocess.STDOUT)
            try:
                control = Path(runtime) / "nano-swarm/control.fifo"
                wait_for_startup(process, control)
                stats = collect_stats(control)
                stats_path.write_text(json.dumps(stats) + "\n")
                row.update(outcome_columns(stats), stats=str(stats_path.relative_to(output)))
                # The game can exit before its reply is delivered; the exit status decides.
                with contextlib.suppress(OSError, RuntimeError):
                    call(control, "process.shutdown")
                process.wait(timeout=SHUTDOWN_SECONDS)
            finally:
                stop(process)
        if process.returncode != 0:
            raise RuntimeError(f"process exited with status {process.returncode}")
    # One run's failure must not abort the sweep, whatever its cause.
    except Exception as error:
        row.update(status="failed", error=f"{type(error).__name__}: {error}")
    return row


def write_summaries(rows, output):
    with (output / "summary.csv").open("w", newline="") as file:
        writer = csv.DictWriter(file, COLUMNS)
        writer.writeheader()
        writer.writerows(rows)

    def cell(value):
        return "" if value is None else str(value).replace("|", "\\|").replace("\n", " ")

    lines = [COLUMNS, ["---"] * len(COLUMNS)]
    lines += [[cell(row.get(column)) for column in COLUMNS] for row in rows]
    (output / "summary.md").write_text("".join(f"| {' | '.join(line)} |\n" for line in lines))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--layouts", type=parse_layouts, default=list(LAYOUTS), help="comma-separated layouts")
    parser.add_argument("--seeds", type=parse_seeds, required=True, help="seeds or ranges, such as 11,42 or 1-6")
    parser.add_argument("--max-ticks", type=positive_int, required=True, help="fixed ticks per battle, 60 per second")
    parser.add_argument("--tuning-file", type=Path, default=ROOT / "config/balance.ron", help="balance configuration copied for each run")
    parser.add_argument("--policy", type=Path, help="ONNX policy for both swarms instead of the released one")
    parser.add_argument("--jobs", type=positive_int, default=max(1, (os.cpu_count() or 1) // 4), help="parallel runs")
    parser.add_argument("--output", type=Path, required=True, help="new directory for results")
    args = parser.parse_args()
    output = args.output.resolve()
    if output.exists():
        parser.error(f"output directory already exists: {output}")
    try:
        tuning = args.tuning_file.read_bytes()
    except OSError as error:
        parser.error(f"cannot read tuning file: {error}")
    policy = args.policy.resolve() if args.policy else None

    battles = list(itertools.product(args.layouts, args.seeds))
    rows = {}
    with cargo_launch(profile="release") as (binary, env), ThreadPoolExecutor(args.jobs) as executor:
        output.mkdir(parents=True)
        futures = {
            executor.submit(run_battle, binary, env, *battle, args.max_ticks, tuning, policy, output): battle
            for battle in battles
        }
        try:
            for future in as_completed(futures):
                battle = futures[future]
                rows[battle] = row = future.result()
                print(f"{row['layout']} seed {row['seed']}: {row['status']} {row.get('error', '')}".rstrip(), flush=True)
                write_summaries([rows[battle] for battle in battles if battle in rows], output)
        except BaseException:
            executor.shutdown(wait=False, cancel_futures=True)
            raise
    print(output / "summary.md")
    return int(any(row["status"] == "failed" for row in rows.values()))


if __name__ == "__main__":
    sys.exit(main())
