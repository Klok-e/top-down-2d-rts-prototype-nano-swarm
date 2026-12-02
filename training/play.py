"""Batched policy play over worker processes, and match evaluation."""

import argparse
from collections import defaultdict
import json
from pathlib import Path
import time

import numpy as np
import torch

import checkpoint
from model import STOP, legal_edits, masked, sample, sequence_log_probs, split_input
from worker import DRIVEN, LAYOUTS, PACED, SCRIPTED, WORK, Match, Pool

MAX_TICKS = 108_000


class Brain:
    """One policy that chooses edits for batches of observations."""

    def __init__(self, model):
        self.model = model.cuda().eval()
        self.planes = model.config["planes"]

    @torch.no_grad()
    def act(self, raw, with_values=False):
        """Actions for `[batch, INPUT_BYTES]` observations, plus log-probabilities and values on request."""
        size = len(raw)
        # Padding to a few batch sizes keeps the GPU kernels cached.
        target = next(n for n in (1, 2, 4, 8, 16, 32, 64, 128) if n >= size)
        batch = torch.from_numpy(np.concatenate([raw, np.repeat(raw[:1], target - size, 0)])).cuda()
        board, scalars = split_input(batch, self.planes)
        with torch.autocast("cuda", torch.bfloat16):
            edits, stops, values = self.model.evaluate(board, scalars)
        edits = masked(edits, legal_edits(batch))
        actions = sample(edits, stops.float())
        if not with_values:
            return actions[:size].cpu().numpy(), None, None
        log_probs, _, _ = sequence_log_probs(edits, stops, actions)
        return (
            actions[:size].cpu().numpy(),
            log_probs.sum(1)[:size].cpu().numpy(),
            values.float()[:size].cpu().numpy(),
        )


def choices(row):
    return [int(a) for a in row if 0 <= a < STOP]


def play_matches(pool, brains, matches, on_result, with_values=()):
    """Play `(match, names)` pairs; `names` gives each driven seat's brain."""
    queue = list(reversed(matches))
    remaining = len(queue)

    def start(worker):
        if queue:
            worker.start(*queue.pop())

    for worker in pool.workers:
        start(worker)
    waiting = []
    while remaining:
        for worker, (kind, *rest) in pool.poll():
            if kind == "end":
                remaining -= 1
                on_result(worker.match, worker.context, rest[0])
                start(worker)
            else:
                waiting.append((worker, rest[1]))
        groups = defaultdict(list)
        for entry, (worker, seats) in enumerate(waiting):
            for slot, seat in enumerate(seats):
                groups[worker.context[seat.swarm]].append((entry, slot, seat))
        replies = [[None] * len(seats) for _, seats in waiting]
        for name, group in groups.items():
            actions, _, _ = brains[name].act(np.stack([seat.input for *_, seat in group]))
            for (entry, slot, _), row in zip(group, actions):
                replies[entry][slot] = choices(row)
        for (worker, _), reply in zip(waiting, replies):
            worker.reply(reply)
        waiting = []


def pairing_matches(a, b, count, layouts, seed, max_ticks):
    """Side-swapped matches between two brains or scripted seats."""
    kinds = {"paced": PACED, "scripted": SCRIPTED}
    out = []
    for layout in layouts:
        for index in range(count):
            names = (a, b) if index % 2 == 0 else (b, a)
            seats = tuple(kinds.get(name, DRIVEN) for name in names)
            out.append((Match(layout, seats, seed + index // 2, max_ticks), names))
    return out


def score(rows, name):
    """Points, outcomes and play facts of `name` over match rows that include it once."""
    points, wins, losses, draws, cutoffs = 0.0, 0, 0, 0, 0
    for row in rows:
        side = row["names"].index(name)
        if row["termination"] == "tick_limit":
            cutoffs += 1
            points += 0.5
        elif row["draw"]:
            draws += 1
            points += 0.5
        elif row["winner"] == side:
            wins += 1
            points += 1
        else:
            losses += 1
    return dict(matches=len(rows), score=points / max(len(rows), 1), wins=wins, losses=losses, draws=draws, cutoffs=cutoffs)


def summarize(rows, a, b):
    out = {}
    for layout in LAYOUTS:
        subset = [row for row in rows if row["layout"] == layout]
        if not subset:
            continue
        if a == b:
            entry = dict(matches=len(subset), finished=sum(r["termination"] != "tick_limit" for r in subset))
        else:
            entry = score(subset, a)
        both = lambda row, key: all(s[key] > 0 for s in row["swarms"])
        entry["both_deliver_and_damage"] = sum(
            both(r, "minerals_consumed")
            and all(s["effective_damage_nanobots"] + s["effective_damage_structures"] > 0 for s in r["swarms"])
            for r in subset
        )
        entry["median_ticks"] = int(np.median([r["ticks"] for r in subset]))
        for side, name in enumerate((a,) if a == b else (a, b)):
            mine = [s for r in subset for i, s in enumerate(r["swarms"]) if r["names"][i] == name]
            entry[name] = {
                key: float(np.median([s[key] for s in mine]))
                for key in ("minerals_consumed", "effective_damage_nanobots", "effective_damage_structures", "structures_built", "births")
            }
            entry[name]["edits_per_1000_decisions"] = float(
                1000 * sum(s["edits"] for s in mine) / max(1, sum(s["decisions"] for s in mine))
            )
        out[layout] = entry
    return out


def main():
    parser = argparse.ArgumentParser(description="Evaluate side-swapped matches between checkpoints and scripted play.")
    parser.add_argument("a", help="checkpoint, or paced or scripted")
    parser.add_argument("b", help="checkpoint, or paced or scripted")
    parser.add_argument("--matches", type=int, default=100, help="per layout")
    parser.add_argument("--layouts", default="standard,flanks")
    parser.add_argument("--workers", type=int, default=14)
    parser.add_argument("--seed", type=int, default=700_000)
    parser.add_argument("--max-ticks", type=int, default=MAX_TICKS)
    parser.add_argument("--tuning", type=Path)
    parser.add_argument("--output", type=Path, required=True, help="JSON lines of matches; resumes when present")
    args = parser.parse_args()
    names, brains = [], {}
    for value in (args.a, args.b):
        name = value if value in ("paced", "scripted") else Path(value).stem
        names.append(name)
        if name == value or name in brains:
            continue
        brains[name] = Brain(checkpoint.load(value)[0])
    layouts = [LAYOUTS.index(layout) for layout in args.layouts.split(",")]
    matches = pairing_matches(*names, args.matches, layouts, args.seed, args.max_ticks)
    rows = []
    if args.output.exists():
        rows = [row for row in map(json.loads, args.output.read_text().splitlines()) if "names" in row]
        played = {(r["layout"], r["seed"], tuple(r["names"])) for r in rows}
        matches = [m for m in matches if (LAYOUTS[m[0].layout], m[0].seed, m[1]) not in played]
        if names[0] == names[1]:
            matches = pairing_matches(*names, args.matches, layouts, args.seed, args.max_ticks)
            rows = []
    started = time.monotonic()
    with Pool(args.workers, tuning=args.tuning) as pool, args.output.open("a" if rows else "w") as out:
        if not rows:
            out.write(json.dumps({"args": {k: str(v) for k, v in vars(args).items()}, "hello": pool.hello}) + "\n")

        def result(match, context, row):
            row["names"] = list(context)
            rows.append(row)
            out.write(json.dumps(row) + "\n")
            out.flush()
            print(len(rows), row["layout"], row["names"], row["ticks"], row["winner"], f"{row['wall_seconds']:.0f}s", flush=True)

        play_matches(pool, brains, matches, result)
    print(json.dumps(summarize(rows, *names), indent=1))
    print(f"{time.monotonic() - started:.0f}s")


if __name__ == "__main__":
    main()
