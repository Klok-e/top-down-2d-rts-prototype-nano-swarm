#!/usr/bin/env python3
"""Play one simulation-only AI Battle with a policy in the real game and report its decisions."""

import argparse
import json
from pathlib import Path
import subprocess
import sys
import tempfile

from ai_battle_sweep import call, collect_stats, stop, wait_for_startup
from offscreen_launcher import ROOT, cargo_launch


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--policy", type=Path, required=True)
    parser.add_argument("--layout", default="standard")
    parser.add_argument("--seed", type=int, default=1)
    parser.add_argument("--max-ticks", type=int, default=3_600)
    args = parser.parse_args()
    with cargo_launch(profile="release") as (binary, env), tempfile.TemporaryDirectory(prefix="nsw-") as runtime:
        command = [
            str(binary), "--simulation-only", "--scenario", "ai-battle", "--layout", args.layout,
            "--seed", str(args.seed), "--max-ticks", str(args.max_ticks), "--policy", str(args.policy.resolve()),
        ]
        env = dict(env, XDG_RUNTIME_DIR=runtime, XDG_CONFIG_HOME=f"{runtime}/config")
        process = subprocess.Popen(command, cwd=ROOT, env=env)
        try:
            control = Path(runtime) / "nano-swarm/control.fifo"
            wait_for_startup(process, control)
            stats = collect_stats(control)
            call(control, "process.shutdown")
            process.wait(timeout=30)
        finally:
            stop(process)
    final = stats["samples"][-1]["swarms"]
    report = {
        "termination_reason": stats["summary"]["termination_reason"],
        "outcome": stats["summary"]["outcome"],
        "swarms": [
            {
                key: swarm[key]
                for key in ("controller_reviews", "controller_intent_edits", "controller_planning_micros", "tick_max_ms")
            }
            for swarm in final
        ],
    }
    print(json.dumps(report, indent=1))
    return int(any(swarm["controller_reviews"] == 0 for swarm in final))


if __name__ == "__main__":
    sys.exit(main())
