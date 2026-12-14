"""Plays scripted plans against each other in headless match workers and renders the plan table.

Every pair of plans plays on each layout, seat order and seed. Results append
to `<directory>/matches.jsonl` as they finish, so a stopped run started again
plays only the matches it lacks. The rendered table goes to
`<directory>/table.md` and standard output.
"""

import argparse
from collections import defaultdict
from dataclasses import dataclass
from itertools import combinations, permutations
import json
from pathlib import Path
import statistics
import time

from plans import PLANS

LAYOUTS = ("standard", "flanks")
TICKS_PER_MINUTE = 60 * 60
BEATS_SHARE = 0.6
TARGET_MINUTES = (20, 40)
IDLE = "idle"


@dataclass(frozen=True)
class Planned:
    """One match of a run: the plan in each seat, by swarm id."""

    layout: str
    seed: int
    names: tuple
    max_ticks: int

    def key(self):
        return (self.layout, self.seed, self.names, self.max_ticks)


def planned_matches(plans, layouts, seats, seeds, first_seed, max_ticks):
    """Every pair of distinct plans on every layout, seat order and seed. Seat 0 puts the earlier-listed plan first."""
    out = []
    for a, b in combinations(plans, 2):
        for layout in layouts:
            for seat in seats:
                names = (a, b) if seat == 0 else (b, a)
                out += [Planned(layout, first_seed + index, names, max_ticks) for index in range(seeds)]
    return out


def row_key(row):
    return (row["layout"], row["seed"], tuple(row["names"]), row["max_ticks"])


def load_rows(path):
    """Recorded results, dropping a last line that a stopped run left unfinished."""
    if not path.exists():
        return []
    lines = path.read_text().splitlines()
    rows = []
    for number, line in enumerate(lines):
        try:
            rows.append(json.loads(line))
        except json.JSONDecodeError:
            if number != len(lines) - 1:
                raise
            path.write_text("".join(line + "\n" for line in lines[:-1]))
    return rows


def remaining(planned, rows):
    played = {row_key(row) for row in rows}
    return [match for match in planned if match.key() not in played]


def run(directory, planned, play):
    """Play the planned matches not yet recorded and return the recorded rows of `planned`.

    `play(matches, on_result)` plays `Planned` matches and calls `on_result(match, row)` as each finishes.
    """
    directory.mkdir(parents=True, exist_ok=True)
    path = directory / "matches.jsonl"
    rows = load_rows(path)
    todo = remaining(planned, rows)
    with path.open("a") as out:

        def on_result(match, row):
            row.update(names=list(match.names), max_ticks=match.max_ticks)
            rows.append(row)
            out.write(json.dumps(row) + "\n")
            out.flush()
            winner = row["names"][row["winner"]] if row["winner"] is not None else "none"
            print(f"{len(rows)}/{len(planned)} {row['layout']} {'-'.join(match.names)} seed {row['seed']} "
                  f"{row['ticks']} ticks winner {winner} {row['wall_seconds']:.0f}s", flush=True)

        if todo:
            play(todo, on_result)
    wanted = {match.key() for match in planned}
    out = [row for row in rows if row_key(row) in wanted]
    counts = defaultdict(int)
    for row in out:
        counts[row_key(row)] += 1
    assert set(counts) == wanted and all(count == 1 for count in counts.values()), "every match is recorded once"
    return out


def play_in_workers(workers, tuning, directory):
    """A `play` for `run` that plays in headless match workers."""

    def play(matches, on_result):
        from worker import Match, Pool, play_matches

        with Pool(workers, tuning=tuning) as pool:
            (directory / "hello.json").write_text(json.dumps(pool.hello, indent=1) + "\n")
            plans = {name: PLANS[name](pool.hello["planes"]) for match in matches for name in match.names}
            frames = {id(planned): Match(LAYOUTS.index(planned.layout), planned.seed, planned.max_ticks)
                      for planned in matches}
            by_frame = {id(frames[id(planned)]): planned for planned in matches}
            play_matches(pool, plans, [(frames[id(planned)], planned.names) for planned in matches],
                         lambda match, _, row: on_result(by_frame[id(match)], row))

    return play


def winner(row):
    """The winning plan, or None for a tick limit or a Draw."""
    return None if row["winner"] is None else row["names"][row["winner"]]


def minutes(ticks):
    return ticks / TICKS_PER_MINUTE


class Table:
    """The arithmetic behind the rendered table."""

    def __init__(self, plans, rows):
        self.plans = list(plans)
        self.rows = rows
        self.wins = defaultdict(int)  # (winner, loser) -> matches
        self.between = defaultdict(list)  # frozenset pair -> rows
        for row in rows:
            pair = frozenset(row["names"])
            self.between[pair].append(row)
            if (won := winner(row)) is not None:
                self.wins[(won, next(name for name in row["names"] if name != won))] += 1

    def decided(self, a, b):
        return sum(winner(row) is not None for row in self.between[frozenset((a, b))])

    def beats(self, a, b):
        decided = self.decided(a, b)
        return decided > 0 and self.wins[(a, b)] >= BEATS_SHARE * decided

    def median_decided_minutes(self, rows):
        lengths = [minutes(row["ticks"]) for row in rows if winner(row) is not None]
        return statistics.median(lengths) if lengths else None

    def targets(self):
        """Each of the four targets as `(statement, met, evidence)`."""
        others = [plan for plan in self.plans if plan != IDLE]
        out = []
        if IDLE in self.plans and others:
            winners = [plan for plan in others if self.beats(plan, IDLE)]
            out.append(("Idle loses to every plan", len(winners) == len(others),
                        f"{len(winners)} of {len(others)} plans beat Idle"))
        else:
            out.append(("Idle loses to every plan", False, "not measured: the run lacks Idle or another plan"))
        dominant = [a for a in self.plans if len(self.plans) > 1 and all(self.beats(a, b) for b in self.plans if b != a)]
        out.append(("No plan beats every other plan", len(self.plans) > 1 and not dominant,
                    f"beats every other plan: {', '.join(dominant) or 'none'}" if len(self.plans) > 1
                    else "not measured: the run has one plan"))
        cycles = [c for c in permutations(self.plans, 3)
                  if c[0] == min(c) and all(self.beats(c[i], c[(i + 1) % 3]) for i in range(3))]
        out.append(("Three plans beat each other in a cycle", bool(cycles),
                    "; ".join(" > ".join((*c, c[0])) for c in cycles) or "no cycle"))
        median = self.median_decided_minutes(
            [row for row in self.rows if IDLE not in row["names"]])
        low, high = TARGET_MINUTES
        out.append((f"The median decided match without Idle lasts {low} to {high} simulated minutes",
                    median is not None and low <= median <= high,
                    "no decided match without Idle" if median is None else f"{median:.1f} minutes"))
        return out

    def edits(self, plan):
        """Edits the plan chose, and how many of them the game applied."""
        sent = applied = 0
        for row in self.rows:
            for name, swarm in zip(row["names"], row["swarms"]):
                if name == plan:
                    sent += swarm.get("sent", 0)
                    applied += swarm["edits"]
        return sent, applied

    def render(self):
        plans = self.plans
        lines = ["## Wins", "",
                 "Each cell gives the row plan's wins against the column plan out of their decided matches. "
                 f"Bold marks a plan that beats the other: at least {BEATS_SHARE:.0%} of the decided matches.", "",
                 "| Wins | " + " | ".join(plans) + " |", "| --- |" + " ---: |" * len(plans)]
        for a in plans:
            cells = []
            for b in plans:
                text = "" if a == b else f"{self.wins[(a, b)]}/{self.decided(a, b)}"
                cells.append(f"**{text}**" if a != b and self.beats(a, b) else text)
            lines.append(f"| {a} | " + " | ".join(cells) + " |")
        lines += ["", "## Pairs", "",
                  "| Pair | Matches | Decided | Undecided | Median decided minutes |",
                  "| --- | ---: | ---: | ---: | ---: |"]
        for a, b in combinations(plans, 2):
            rows = self.between[frozenset((a, b))]
            decided = self.decided(a, b)
            median = self.median_decided_minutes(rows)
            lines.append(f"| {a} – {b} | {len(rows)} | {decided} | {len(rows) - decided} | "
                         + ("" if median is None else f"{median:.1f}") + " |")
        decided = sum(winner(row) is not None for row in self.rows)
        lines += ["", f"All pairs: {len(self.rows)} matches, {decided} decided, {len(self.rows) - decided} undecided.",
                  "", "## Targets", "", "| Target | Result | Evidence |", "| --- | --- | --- |"]
        lines += [f"| {statement} | {'met' if met else 'missed'} | {evidence} |"
                  for statement, met, evidence in self.targets()]
        lines += ["", "## Edits", "", "| Plan | Chosen | Applied | Rejected |", "| --- | ---: | ---: | ---: |"]
        for plan in plans:
            sent, applied = self.edits(plan)
            lines.append(f"| {plan} | {sent} | {applied} | {sent - applied} |")
        return "\n".join(lines) + "\n"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path, help="run directory; a run started again there resumes")
    parser.add_argument("--plans", default=",".join(PLANS), help=f"from {', '.join(PLANS)}")
    parser.add_argument("--layouts", default=",".join(LAYOUTS))
    parser.add_argument("--seats", default="0,1", help="seat orders: 0 puts the earlier-listed plan in swarm 0, 1 swaps")
    parser.add_argument("--seeds", type=int, default=4, help="seeds per pair, layout and seat order")
    parser.add_argument("--first-seed", type=int, default=600_000)
    parser.add_argument("--max-ticks", type=int, default=216_000, help="tick limit; 3,600 ticks are a simulated minute")
    parser.add_argument("--workers", type=int, default=4)
    parser.add_argument("--tuning", type=Path, help="balance file for the workers")
    args = parser.parse_args()
    plans = args.plans.split(",")
    unknown = [plan for plan in plans if plan not in PLANS]
    layouts = args.layouts.split(",")
    seats = [int(seat) for seat in args.seats.split(",")]
    if unknown or len(set(plans)) != len(plans) or not set(layouts) <= set(LAYOUTS) or not set(seats) <= {0, 1}:
        parser.error("plans must be distinct names from the list, layouts standard or flanks, seats 0 or 1")
    planned = planned_matches(plans, layouts, seats, args.seeds, args.first_seed, args.max_ticks)
    started = time.monotonic()
    # Workers start from the repository root, so a relative balance path is resolved here.
    tuning = args.tuning and args.tuning.resolve()
    rows = run(args.directory, planned, play_in_workers(args.workers, tuning, args.directory))
    table = Table(plans, rows).render()
    (args.directory / "table.md").write_text(table)
    print(table)
    print(f"{time.monotonic() - started:.0f}s")


if __name__ == "__main__":
    main()
