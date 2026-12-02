"""Measure scripted matches: outcomes, economy, damage and simulation throughput."""

import argparse
import json
from pathlib import Path
import time

from worker import LAYOUTS, PACED, SCRIPTED, Match, Pool


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--matches", type=int, default=20, help="per layout and pairing")
    parser.add_argument("--max-ticks", type=int, default=108_000)
    parser.add_argument("--workers", type=int, default=12)
    parser.add_argument("--seed", type=int, default=900_000)
    parser.add_argument("--pairings", default="paced-paced,paced-scripted")
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    kinds = {"paced": PACED, "scripted": SCRIPTED}
    queue = []
    for pairing in args.pairings.split(","):
        a, b = (kinds[name] for name in pairing.split("-"))
        for layout in range(len(LAYOUTS)):
            for index in range(args.matches):
                seats = (a, b) if index % 2 == 0 else (b, a)
                queue.append((pairing, Match(layout, seats, args.seed + index // 2, args.max_ticks)))
    total = len(queue)
    queue.reverse()
    started = time.monotonic()
    done = 0
    with Pool(args.workers) as pool, args.output.open("w") as out:
        out.write(json.dumps({"hello": pool.hello}) + "\n")
        for worker in pool.workers:
            if queue:
                pairing, match = queue.pop()
                worker.start(match, pairing)
        while done < total:
            for worker, (kind, *rest) in pool.poll():
                assert kind == "end"
                done += 1
                out.write(json.dumps({"pairing": worker.context, "seats": worker.match.seats, **rest[0]}) + "\n")
                out.flush()
                print(done, total, worker.context, worker.match.seats, {k: rest[0][k] for k in ("layout", "ticks", "winner", "draw", "wall_seconds")}, flush=True)
                if queue:
                    pairing, match = queue.pop()
                    worker.start(match, pairing)
    print("wall", time.monotonic() - started)


if __name__ == "__main__":
    main()
