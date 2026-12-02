"""Retrain the released policy by self-play under the current balance.

One command pins the balance, trains from the released weights, compares the
result with them under that balance, and writes a candidate model. Rerunning it
with the same run directory continues after an interruption.
"""

import argparse
import json
from pathlib import Path
import shutil
import subprocess
import sys

import checkpoint
from export import load_release, release
from play import summarize
from selfplay import add_settings_arguments, settings_from
from worker import LAYOUTS, ROOT, WORK, Pool

TRAINING = Path(__file__).parent
RELEASED = ROOT / "assets/policy/brush_policy.onnx"


def run(*command):
    subprocess.run([sys.executable, *map(str, command)], cwd=TRAINING, check=True)


def evaluate(a, b, output, args, tuning):
    run(TRAINING / "play.py", a, b, "--matches", args.matches, "--workers", args.workers, "--tuning", tuning,
        "--max-ticks", args.max_ticks, "--output", output)
    rows = [row for row in map(json.loads, output.read_text().splitlines()) if "names" in row]
    return summarize(rows, Path(a).stem, Path(b).stem)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("run", type=Path, help="run directory, continued when it exists")
    parser.add_argument("--hours", type=float, default=12)
    parser.add_argument("--max-updates", type=int, default=1_000_000)
    parser.add_argument("--released", type=Path, default=RELEASED)
    parser.add_argument("--balance", type=Path, default=ROOT / "config/balance.ron")
    parser.add_argument("--matches", type=int, default=100, help="evaluation matches per layout and opponent")
    add_settings_arguments(parser, eval_share=0.0)
    args = parser.parse_args()
    directory = args.run.resolve()
    directory.mkdir(parents=True, exist_ok=True)
    tuning, start = directory / "balance.ron", directory / "released.pt"
    if not tuning.exists():
        shutil.copy2(args.balance, tuning)
    if not start.exists():
        model, manifest = load_release(args.released)
        with Pool(1, tuning=tuning) as pool:
            hello = pool.hello
        checkpoint.save(start, model, hello=hello, stage="released", trained_from=manifest["code_revision"])
    settings = [f"--{name.replace('_', '-')}={value}" for name, value in settings_from(args)]
    run(TRAINING / "selfplay.py", directory / "selfplay", "--start", start, "--tuning", tuning,
        "--max-hours", args.hours, "--max-updates", args.max_updates, *settings)
    candidate = directory / "candidate.pt"
    shutil.copy2(directory / "selfplay/latest.pt", candidate)
    outcomes = {
        "against_released": evaluate(candidate, start, directory / "against_released.jsonl", args, tuning),
        "self_play": evaluate(candidate, candidate, directory / "self_play.jsonl", args, tuning),
    }
    release(candidate, directory / "candidate.onnx", outcomes)
    print(json.dumps(outcomes, indent=1))
    print(f"Candidate: {directory / 'candidate.onnx'}. Copy it and its manifest to {RELEASED.parent} to release it.")


if __name__ == "__main__":
    main()
