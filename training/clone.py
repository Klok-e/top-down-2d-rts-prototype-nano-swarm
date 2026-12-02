"""Clone recorded paced scripted matches: policy from edits, value from outcomes."""

import argparse
from concurrent.futures import ThreadPoolExecutor
import json
from pathlib import Path
import time

import numpy as np
import torch
import torch.nn.functional as F

import checkpoint
from model import BrushPolicy, STOP, full_batches, legal_edits, masked, sequence_log_probs, split_input
from worker import WORK

GAMMA = 0.9997


def load_match(path):
    data = np.load(path)
    result = json.loads(data["result"].tobytes())
    sides = []
    for swarm in (0, 1):
        edits = data[f"edits_{swarm}"].astype(np.int64)
        for row in edits:
            count = int((row >= 0).sum())
            if count < 4:
                row[count] = STOP
        inputs = data[f"input_{swarm}"]
        steps = len(edits)
        if result["termination"] == "swarm_elimination":
            outcome = 0.0 if result["draw"] else (1.0 if result["winner"] == swarm else -1.0)
            value = outcome * GAMMA ** np.arange(steps - 1, -1, -1)
        else:
            value = np.full(steps, np.nan)
        sides.append((inputs, edits, value.astype(np.float32)))
    return [np.concatenate(part) for part in zip(*sides)]


def chunks(paths, rng, matches, executor):
    """Shuffled groups of decoded matches, prefetching one group ahead."""
    order = [paths[i] for i in rng.permutation(len(paths))]
    groups = [order[i : i + matches] for i in range(0, len(order), matches)]

    def decode(group):
        parts = list(executor.map(load_match, group))
        return [np.concatenate(part) for part in zip(*parts)]

    with ThreadPoolExecutor(1) as ahead:
        pending = [ahead.submit(decode, group) for group in groups[:1]]
        for index in range(len(groups)):
            if index + 1 < len(groups):
                pending.append(ahead.submit(decode, groups[index + 1]))
            yield pending.pop(0).result()


def losses(model, planes, raw, actions, value):
    board, scalars = split_input(raw, planes)
    with torch.autocast("cuda", torch.float16):
        edits, stops, predicted = model(board, scalars)
    log_probs, entropy, _ = sequence_log_probs(masked(edits, legal_edits(raw)), stops, actions)
    known = ~value.isnan()
    error = (predicted.float() - value.nan_to_num()).square()
    return -log_probs.sum(1).mean(), (error * known).sum() / known.sum().clamp(min=1), entropy.sum(1).mean()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--recordings", type=Path, default=WORK / "recordings")
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--epochs", type=int, default=6)
    parser.add_argument("--batch", type=int, default=1024)
    parser.add_argument("--lr", type=float, default=1e-3)
    parser.add_argument("--holdout", type=int, default=8, help="matches per layout")
    parser.add_argument("--widths", default="32,64,96")
    parser.add_argument("--blocks", default="1,1,2")
    parser.add_argument("--seed", type=int, default=0)
    args = parser.parse_args()
    hello = json.loads((args.recordings / "hello.json").read_text())
    planes = len(hello["planes"])
    torch.manual_seed(args.seed)
    rng = np.random.default_rng(args.seed)
    model = BrushPolicy(
        planes,
        len(hello["scalars"]),
        [int(w) for w in args.widths.split(",")],
        [int(b) for b in args.blocks.split(",")],
    ).cuda()
    print("parameters", sum(p.numel() for p in model.parameters()), flush=True)
    paths = sorted(args.recordings.glob("*-*[0-9].npz"))
    held = [p for layout in ("standard", "flanks") for p in [q for q in paths if q.name.startswith(layout)][-args.holdout :]]
    train = [p for p in paths if p not in held]
    print(len(train), "training matches,", len(held), "held out", flush=True)
    scaler = torch.amp.GradScaler("cuda")
    optimizer = torch.optim.AdamW(model.parameters(), args.lr, weight_decay=1e-4)
    steps = args.epochs * len(train)
    done = 0
    with ThreadPoolExecutor(4) as executor:
        test = [np.concatenate(part) for part in zip(*executor.map(load_match, held))]
        keep = rng.permutation(len(test[0]))[:40_000]
        test = [torch.from_numpy(part[keep]) for part in test]
        for epoch in range(args.epochs):
            started, seen, total = time.monotonic(), 0, np.zeros(3)
            for group in chunks(train, rng, 12, executor):
                done += 12
                # Warm up for the first group, then follow a cosine.
                progress = min(done / steps, 1)
                rate = args.lr * max(0.02, 0.5 * (1 + np.cos(np.pi * progress)))
                for param_group in optimizer.param_groups:
                    param_group["lr"] = rate
                raw, actions, value = (torch.from_numpy(part).cuda() for part in group)
                for index in full_batches(torch.randperm(len(raw), device="cuda"), args.batch):
                    policy_loss, value_loss, entropy = losses(model, planes, raw[index], actions[index], value[index])
                    optimizer.zero_grad()
                    scaler.scale(policy_loss + value_loss).backward()
                    scaler.unscale_(optimizer)
                    torch.nn.utils.clip_grad_norm_(model.parameters(), 1.0)
                    scaler.step(optimizer)
                    scaler.update()
                    seen += len(index)
                    total += len(index) * np.array([policy_loss.item(), value_loss.item(), entropy.item()])
            model.eval()
            with torch.no_grad():
                scores = np.zeros(3)
                batches = full_batches(torch.arange(len(test[0])), args.batch)
                for index in batches:
                    part = losses(model, planes, *(t[index].cuda() for t in test))
                    scores += np.array([p.item() for p in part]) / len(batches)
            model.train()
            print(f"epoch {epoch} train nll {total[0]/seen:.4f} value {total[1]/seen:.4f} | held-out nll {scores[0]:.4f} value {scores[1]:.4f} entropy {scores[2]:.4f} | {seen} windows {time.monotonic()-started:.0f}s", flush=True)
            checkpoint.save(args.output, model, hello=hello, stage="clone", args=vars(args), held_out=scores.tolist())


if __name__ == "__main__":
    main()
