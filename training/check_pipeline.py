"""Small end-to-end run: clone, self-play with a kill and resume, export, game load, retraining.

Also checks that a Draw ends an episode while a tick-limit cutoff continues its value.
"""

import argparse
import json
from pathlib import Path
import shutil
import signal
import subprocess
import sys
import time

import numpy as np

import checkpoint
from export import load_release, release
from selfplay import Settings, Track, finish
from worker import ROOT, WORK, Match, PACED, Pool

TRAINING = Path(__file__).parent
SMALL = ["--workers", "4", "--rollout", "512", "--minibatch", "128", "--epochs", "1", "--max-ticks", "1500",
         "--hold-updates", "1", "--snapshot-every", "1"]


def run(*command, **options):
    print("+", *command, flush=True)
    return subprocess.run([sys.executable, *map(str, command)], cwd=TRAINING, check=True, **options)


def check_targets():
    track = Track()
    for _ in range(3):
        track.add(None, np.array([-1]), 0.0, 0.5)
    settings = Settings()
    drawn = finish(track, settings, 0.0, 0.0)
    cut = finish(track, settings, 0.0, None)
    assert len(drawn[0]) == 3 and len(cut[0]) == 2, "a cutoff keeps its last step only as a bootstrap"
    assert drawn[2][-1] == 0.0, "a Draw's last return is zero"
    assert abs(cut[2][-1] - settings.gamma * 0.5) < 1e-6, "a cutoff's last return is the next value"


def check_termination():
    """The worker reports a cutoff as a tick limit without a winner or a Draw."""
    with Pool(1) as pool:
        pool.workers[0].start(Match(0, (PACED, PACED), 1, 300))
        while True:
            ended = [frame for _, frame in pool.poll() if frame[0] == "end"]
            if ended:
                result = ended[0][1]
                break
    assert result["termination"] == "tick_limit" and result["winner"] is None and not result["draw"]


def selfplay(directory, start, updates):
    return [TRAINING / "selfplay.py", directory, "--start", start, "--max-updates", updates, *SMALL]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--directory", type=Path, default=WORK / "check")
    args = parser.parse_args()
    directory = args.directory.resolve()
    shutil.rmtree(directory, ignore_errors=True)
    directory.mkdir(parents=True)
    check_targets()
    check_termination()

    run(TRAINING / "record.py", "--matches", 2, "--workers", 2, "--max-ticks", 1500, "--output", directory / "recordings")
    clone = directory / "clone.pt"
    run(TRAINING / "clone.py", "--recordings", directory / "recordings", "--output", clone, "--epochs", 1,
        "--holdout", 1, "--batch", 32, "--widths", "16,24,32", "--blocks", "1,1,1")

    # Kill without warning after the second update, then resume.
    log = directory / "selfplay/log.jsonl"
    process = subprocess.Popen([sys.executable, *map(str, selfplay(directory / "selfplay", clone, 50))], cwd=TRAINING)
    while not log.exists() or len(log.read_text().splitlines()) < 2:
        assert process.poll() is None, "self-play ended early"
        time.sleep(0.5)
    process.send_signal(signal.SIGKILL)
    process.wait()
    done = json.loads(log.read_text().splitlines()[-1])
    run(*selfplay(directory / "selfplay", clone, done["update"] + 2))
    rows = [json.loads(line) for line in log.read_text().splitlines()]
    assert rows[-1]["update"] == done["update"] + 2 and rows[-1]["decisions"] > done["decisions"]
    assert [row["update"] for row in rows] == sorted(row["update"] for row in rows)
    matches = [json.loads(line) for line in (directory / "selfplay/matches.jsonl").read_text().splitlines()]
    assert len({match["seed"] for match in matches}) == len(matches), "a resumed run repeats no match"

    released = directory / "released.onnx"
    release(directory / "selfplay/latest.pt", released)
    model, _ = load_release(released)
    trained, _ = checkpoint.load(directory / "selfplay/latest.pt")
    for name, value in trained.state_dict().items():
        assert (model.state_dict()[name] == value).all(), f"{name} survives the release"
    run(ROOT / "scripts/verify_policy.py", "--policy", released, "--max-ticks", 600)

    retrain = [TRAINING / "retrain.py", directory / "retrain", "--released", released, "--max-updates", 1,
               "--matches", 2, *SMALL]
    run(*retrain)
    assert (directory / "retrain/candidate.onnx").exists()
    retrained = [json.loads(line) for line in (directory / "retrain/selfplay/matches.jsonl").read_text().splitlines()] \
        if (directory / "retrain/selfplay/matches.jsonl").exists() else []
    assert all("paced" not in match["names"] for match in retrained), "retraining never plays the scripted controller"
    run(ROOT / "scripts/verify_policy.py", "--policy", directory / "retrain/candidate.onnx", "--max-ticks", 600)
    print("pipeline check passed")


if __name__ == "__main__":
    main()
