"""Plays scripted plans against each other in headless match workers and renders the plan table.

Every pair of plans plays on each layout, seat order and seed. Results append
to `<directory>/matches.jsonl` as they finish, so a stopped run started again
plays only the matches it lacks. The first start records the workers' hello,
with the balance and code revision they play, in `<directory>/hello.json`; a
later start whose workers play another game stops rather than mix results.
The rendered table goes to `<directory>/table.md` and standard output.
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
# The hello fields that decide which game a run's matches were played in.
GAME_FIELDS = ("code_revision", "dirty_worktree", "balance")


class RunMismatch(Exception):
    """A run directory holds results of another game than its workers play now."""


@dataclass(frozen=True)
class Planned:
    """One match of a run: the plan in each seat, by swarm id."""

    layout: str
    seed: int
    names: tuple
    max_ticks: int

    def key(self):
        return (self.layout, self.seed, self.names, self.max_ticks)


def selection(plans, layouts, seats):
    """The plans, layouts and seat orders of a run from their comma-separated lists.

    Raises `ValueError` for an unknown or repeated value, which would plan a match twice.
    """
    plans, layouts = plans.split(","), layouts.split(",")
    seats = [int(seat) if seat.isdigit() else seat for seat in seats.split(",")]
    for name, values, allowed in (("plans", plans, PLANS), ("layouts", layouts, LAYOUTS), ("seats", seats, (0, 1))):
        if unknown := [value for value in values if value not in allowed]:
            raise ValueError(f"unknown {name} {unknown}; choose from {', '.join(map(str, allowed))}")
        if len(set(values)) != len(values):
            raise ValueError(f"{name} repeat a value: {','.join(map(str, values))}")
    return plans, layouts, seats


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


def claim(directory, hello, discard=False):
    """Make `directory` a run of the game `hello` describes, before any of its matches is played.

    The first start records `hello`. A later start whose game differs raises `RunMismatch`,
    unless `discard` drops the recorded results and starts the run afresh.
    """
    directory.mkdir(parents=True, exist_ok=True)
    recorded_path, results = directory / "hello.json", directory / "matches.jsonl"
    if recorded_path.exists():
        recorded = json.loads(recorded_path.read_text())
        differences = [field for field in GAME_FIELDS if recorded.get(field) != hello.get(field)]
    else:
        recorded, differences = None, ["hello.json is missing"] if load_rows(results) else []
    if differences and not discard:
        details = []
        for field in differences:
            if field == "balance":
                old, new = recorded.get(field) or {}, hello.get(field) or {}
                keys = sorted(key for key in old.keys() | new.keys() if old.get(key) != new.get(key))
                details.append(f"balance ({', '.join(keys)})")
            elif recorded is not None:
                details.append(f"{field} ({recorded.get(field)} recorded, {hello.get(field)} now)")
            else:
                details.append(field)
        raise RunMismatch(
            f"{directory} holds matches of another game than the workers play now: {'; '.join(details)}. "
            "Use a new run directory, or start again with --discard-results to drop the recorded matches.")
    if differences or recorded is None:
        results.unlink(missing_ok=True)
        (directory / "table.md").unlink(missing_ok=True)
        recorded_path.write_text(json.dumps(hello, indent=1) + "\n")


def run(directory, planned, play):
    """Play the planned matches not yet recorded and return the recorded rows of `planned`.

    `play(matches, on_result)` plays `Planned` matches and calls `on_result(match, row)` as each finishes.
    """
    assert len(set(planned)) == len(planned), "every match is planned once"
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


def play_in_workers(pool):
    """A `play` for `run` that plays in the headless match workers of `pool`."""

    def play(matches, on_result):
        from worker import Match, play_matches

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
        dominant = [a for a in self.plans if all(self.beats(a, b) for b in self.plans if b != a)]
        if len(self.plans) < 2:
            out.append(("No plan beats every other plan", False, "not measured: the run has one plan"))
        elif not any(self.decided(a, b) for a, b in combinations(self.plans, 2)):
            out.append(("No plan beats every other plan", False, "not measured: no pair has a decided match"))
        else:
            out.append(("No plan beats every other plan", not dominant,
                        f"beats every other plan: {', '.join(dominant) or 'none'}"))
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

    def ground(self, plan):
        """At the end of the plan's matches: how many, the median Held Cells and cut-off cells, the matches in which it
        had lost a cell it started holding, and those in which it gathered nothing over the last simulated minute,
        split by whether its Population Demand was met then, so that it needed nothing, or not, so that it stalled."""
        ends = [swarm for row in self.rows for name, swarm in zip(row["names"], row["swarms"])
                if name == plan and "held_cells" in swarm]
        if not ends:
            return 0, None, None, 0, 0, 0
        idle = [end for end in ends if end["recent_minerals_gathered"] == 0]
        return (len(ends), statistics.median(end["held_cells"] for end in ends),
                statistics.median(end["cut_off_cells"] for end in ends),
                sum(end["starting_cells_lost"] > 0 for end in ends),
                sum(end.get("demand_met", False) for end in idle),
                sum(not end.get("demand_met", False) for end in idle))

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
        lines += ["", "## Ground at the end", "",
                  "Medians over the plan's matches; the last three columns count matches. A swarm that gathered "
                  "nothing over the last simulated minute needed nothing when its Population Demand was met, and "
                  "stalled when it was not.", "",
                  "| Plan | Matches | Held Cells | Cut off | Lost a starting cell | Needed nothing | Stalled |",
                  "| --- | ---: | ---: | ---: | ---: | ---: | ---: |"]
        for plan in plans:
            matches, held, cut_off, lost, needed_nothing, stalled = self.ground(plan)
            if matches:
                lines.append(f"| {plan} | {matches} | {held:g} | {cut_off:g} | {lost} | {needed_nothing} | {stalled} |")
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
    parser.add_argument("--discard-results", action="store_true",
                        help="drop the directory's recorded matches when its workers play another balance or revision")
    args = parser.parse_args()
    try:
        plans, layouts, seats = selection(args.plans, args.layouts, args.seats)
    except ValueError as error:
        parser.error(str(error))
    planned = planned_matches(plans, layouts, seats, args.seeds, args.first_seed, args.max_ticks)
    started = time.monotonic()
    # Workers start from the repository root, so a relative balance path is resolved here.
    tuning = args.tuning and args.tuning.resolve()
    from worker import Pool

    with Pool(args.workers, tuning=tuning) as pool:
        try:
            claim(args.directory, pool.hello, args.discard_results)
        except RunMismatch as error:
            raise SystemExit(f"plan_table.py: {error}") from None
        rows = run(args.directory, planned, play_in_workers(pool))
    table = Table(plans, rows).render()
    (args.directory / "table.md").write_text(table)
    print(table)
    print(f"{time.monotonic() - started:.0f}s")


if __name__ == "__main__":
    main()
