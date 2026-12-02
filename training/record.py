"""Record paced scripted matches for behavior cloning."""

import argparse
from concurrent.futures import ThreadPoolExecutor
import json
from pathlib import Path

import numpy as np

from worker import LAYOUTS, PACED, Match, Pool


class Recording:
    def __init__(self):
        self.seats = ([], [])

    def add(self, tick, seats):
        for seat in seats:
            self.seats[seat.swarm].append((tick, seat.totals, seat.input, seat.edits))

    def save(self, path, result):
        arrays = {"result": np.frombuffer(json.dumps(result).encode(), np.uint8)}
        for swarm, rows in enumerate(self.seats):
            edits = np.full((len(rows), 4), -1, np.int16)
            for row, (*_, chosen) in enumerate(rows):
                edits[row, : len(chosen)] = chosen
            arrays[f"input_{swarm}"] = np.stack([row[2] for row in rows])
            arrays[f"edits_{swarm}"] = edits
            arrays[f"ticks_{swarm}"] = np.array([row[0] for row in rows], np.int32)
            arrays[f"totals_{swarm}"] = np.stack([row[1] for row in rows])
        partial = path.with_suffix(".partial.npz")
        np.savez_compressed(partial, **arrays)
        partial.rename(path)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--matches", type=int, required=True, help="per layout")
    parser.add_argument("--workers", type=int, default=12)
    parser.add_argument("--max-ticks", type=int, default=108_000)
    parser.add_argument("--seed", type=int, default=100_000)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    args.output.mkdir(parents=True, exist_ok=True)
    queue = []
    for index in reversed(range(args.matches)):
        for layout, name in enumerate(LAYOUTS):
            path = args.output / f"{name}-{args.seed + index}.npz"
            if not path.exists():
                queue.append((path, Match(layout, (PACED, PACED), args.seed + index, args.max_ticks, record=True)))
    remaining = len(queue)
    with Pool(args.workers) as pool, ThreadPoolExecutor(2) as saver:
        (args.output / "hello.json").write_text(json.dumps(pool.hello))
        saves = []

        def start(worker):
            if queue:
                path, match = queue.pop()
                worker.start(match, (path, Recording()))

        for worker in pool.workers:
            start(worker)
        while remaining:
            for worker, (kind, *rest) in pool.poll():
                path, recording = worker.context
                if kind == "decision":
                    recording.add(*rest)
                else:
                    remaining -= 1
                    saves.append(saver.submit(recording.save, path, rest[0]))
                    print(path.name, {k: rest[0][k] for k in ("ticks", "winner", "wall_seconds")}, remaining, "left", flush=True)
                    start(worker)
        for save in saves:
            save.result()


if __name__ == "__main__":
    main()
