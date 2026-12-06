"""Small end-to-end run: self-play from a small untrained policy with a kill and resume, export, game load, retraining.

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
import torch

import checkpoint
from export import adapt, load_release, release
from model import SIDE, BrushPolicy
from selfplay import Settings, Track, finish
from worker import ROOT, WORK, Match, Pool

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


def check_adapt(hello):
    """A release adapted to another layout plays as before while its retired inputs are empty."""
    planes, scalars = hello["planes"], hello["scalars"]
    old_planes, old_scalars = ["Retired", *reversed(planes)], [*scalars[1:], "Retired", scalars[0]]
    manifest = {"schema": hello["schema"] - 1, "observation": {"planes": old_planes, "scalars": old_scalars}}
    old = BrushPolicy(len(old_planes), len(old_scalars), [16, 24, 32], [1, 1, 1])
    for parameter in old.parameters():
        torch.nn.init.normal_(parameter, std=0.05)  # nonzero everywhere, so a wrong mapping shows
    stored = dict(old.state_dict(), **{"stop.weight": torch.randn(4, 32), "stop.bias": torch.randn(4)})
    new = BrushPolicy(len(planes), len(scalars), [16, 24, 32], [1, 1, 1])
    new.load_state_dict(adapt(stored, manifest, hello))
    board, values = torch.rand(1, len(planes), SIDE, SIDE), torch.rand(1, len(scalars))
    old_board = torch.stack([board[0, planes.index(n)] if n in planes else torch.zeros(SIDE, SIDE) for n in old_planes])
    old_values = torch.tensor([[values[0, scalars.index(n)] if n in scalars else 0.0 for n in old_scalars]])
    with torch.no_grad():
        ours, theirs = new(board, values), old(old_board[None], old_values)
    assert torch.allclose(ours[0], theirs[0], atol=1e-5) and torch.allclose(ours[2], theirs[2], atol=1e-5)
    assert torch.allclose(torch.sigmoid(ours[1]), torch.tensor([1 / 4.9])), "the stop keeps a capped release's edit rate"


def check_termination():
    """The worker reports a cutoff as a tick limit without a winner or a Draw."""
    with Pool(1) as pool:
        pool.workers[0].start(Match(0, 1, 300))
        result = None
        while result is None:
            for worker, (kind, *rest) in pool.poll():
                if kind == "end":
                    result = rest[0]
                else:
                    worker.reply([[] for _ in rest[1]])
        hello = pool.hello
    assert result["termination"] == "tick_limit" and result["winner"] is None and not result["draw"]
    return hello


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
    hello = check_termination()
    check_adapt(hello)

    start = directory / "start.pt"
    model = BrushPolicy(len(hello["planes"]), len(hello["scalars"]), [16, 24, 32], [1, 1, 1])
    checkpoint.save(start, model, hello=hello, stage="start")

    # Kill without warning after the second update, then resume.
    log = directory / "selfplay/log.jsonl"
    process = subprocess.Popen([sys.executable, *map(str, selfplay(directory / "selfplay", start, 50))], cwd=TRAINING)
    while not log.exists() or len(log.read_text().splitlines()) < 2:
        assert process.poll() is None, "self-play ended early"
        time.sleep(0.5)
    process.send_signal(signal.SIGKILL)
    process.wait()
    done = json.loads(log.read_text().splitlines()[-1])
    run(*selfplay(directory / "selfplay", start, done["update"] + 2))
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
    run(ROOT / "scripts/verify_policy.py", "--policy", directory / "retrain/candidate.onnx", "--max-ticks", 600)
    print("pipeline check passed")


if __name__ == "__main__":
    main()
