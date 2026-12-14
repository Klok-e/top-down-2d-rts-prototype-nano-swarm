"""Checks the plan table's arithmetic, its resume logic and the plans' rules without match workers."""

from pathlib import Path
import shutil
import tempfile

import numpy as np

from plan_table import Planned, Table, load_rows, planned_matches, run
from plans import BUILD, CELLS, DEFEND, GATHER, PLANS, SIDE, decode, edge_neighbours

# The decoder finds planes by name, so any order works; this one differs from the game's.
PLANES = ["Reachable", "OpenGround", "OwnHome", "HostileHome", "Deposit", "OwnDeposit", "HostileDeposit",
          "OwnGather", "OwnBuild", "OwnDefend", "OwnCorridor", "OwnFacility", "OwnSource", "OwnSink", "OwnCharger",
          "OwnStation", "OwnLine", "HostileFacility", "HostileSource", "HostileSink", "HostileCharger",
          "HostileStation", "HostileLine", "OwnPlan"]


def row(names, winner, ticks, layout="standard", seed=0, draw=False, sent=(0, 0), applied=(0, 0)):
    return dict(names=list(names), winner=winner, ticks=ticks, layout=layout, seed=seed, max_ticks=216_000,
                termination="tick_limit" if winner is None and not draw else "swarm_elimination", draw=draw,
                wall_seconds=1.0, swarms=[dict(sent=s, edits=a) for s, a in zip(sent, applied)])


def check_arithmetic():
    minute = 3600
    rows = [
        # a beats b with exactly 60% of decided matches; undecided matches do not count.
        *[row(("a", "b"), 0, 30 * minute) for _ in range(3)],
        *[row(("b", "a"), 0, 30 * minute) for _ in range(2)],
        row(("a", "b"), None, 216_000), row(("b", "a"), None, 50 * minute, draw=True),
        # b beats c in either seat.
        row(("b", "c"), 0, 20 * minute), row(("c", "b"), 1, 22 * minute),
        # c beats a; a wins one of four, 25%.
        *[row(("c", "a"), 0, 40 * minute) for _ in range(3)], row(("a", "c"), 0, 41 * minute),
        # Idle loses every decided match, and its short matches do not move the median.
        *[row((plan, "idle"), 0, minute, sent=(10, 0), applied=(8, 0)) for plan in "abc"],
    ]
    table = Table(["a", "b", "c", "idle"], rows)
    assert table.decided("a", "b") == 5 and table.wins[("a", "b")] == 3 and table.wins[("b", "a")] == 2
    assert table.beats("a", "b") and not table.beats("b", "a"), "60% of decided matches beats"
    assert table.beats("b", "c") and table.beats("c", "a") and not table.beats("a", "c")
    assert not table.beats("idle", "a")
    targets = {statement: (met, evidence) for statement, met, evidence in table.targets()}
    met = [met for met, _ in targets.values()]
    assert met == [True, True, True, True], targets
    lengths = [30] * 5 + [20, 22] + [40] * 3 + [41]
    assert table.median_decided_minutes([r for r in rows if "idle" not in r["names"]]) == np.median(lengths)
    assert "a > b > c > a" in targets["Three plans beat each other in a cycle"][1]
    assert table.edits("a") == (10, 8)
    rendered = table.render()
    assert "| a |  | **3/5** | 1/4 | **1/1** |" in rendered, rendered
    assert "| a – b | 7 | 5 | 2 | 30.0 |" in rendered, rendered
    assert rendered.count("| met |") == 4
    assert "| a | 10 | 8 | 2 |" in rendered

    # A plan that beats every other misses the second target; no cycle misses the third.
    dominant = Table(["a", "b", "c"], [row(("a", "b"), 0, 25 * minute), row(("a", "c"), 0, 25 * minute),
                                       row(("b", "c"), 0, 25 * minute)])
    results = {statement: met for statement, met, _ in dominant.targets()}
    assert results == {"Idle loses to every plan": False, "No plan beats every other plan": False,
                       "Three plans beat each other in a cycle": False,
                       "The median decided match without Idle lasts 20 to 40 simulated minutes": True}
    # Without decided matches there is no median and no plan beats another.
    empty = Table(["a", "b"], [row(("a", "b"), None, 216_000)])
    assert [met for _, met, _ in empty.targets()] == [False, True, False, False]


def check_planned():
    planned = planned_matches(["a", "b", "c"], ["standard", "flanks"], [0, 1], 2, 10, 600)
    assert len(planned) == 3 * 2 * 2 * 2 and len(set(planned)) == len(planned)
    assert Planned("flanks", 11, ("b", "a"), 600) in planned and Planned("flanks", 11, ("a", "b"), 600) in planned
    assert planned_matches(["a", "b"], ["standard"], [1], 1, 5, 600) == [Planned("standard", 5, ("b", "a"), 600)]


class Stopped(Exception):
    pass


def check_resume():
    directory = Path(tempfile.mkdtemp(prefix="plan-table-check-"))
    try:
        planned = planned_matches(["a", "b", "c"], ["standard"], [0, 1], 2, 0, 600)
        played = []

        def play(stop_after):
            def play(matches, on_result):
                for match in matches:
                    if len(played) == stop_after:
                        raise Stopped
                    played.append(match.key())
                    on_result(match, row(match.names, 0, 100, layout=match.layout, seed=match.seed))
            return play

        try:
            run(directory, planned, play(5))
        except Stopped:
            pass
        # A run killed while writing leaves part of a line behind.
        with (directory / "matches.jsonl").open("a") as out:
            out.write('{"layout": "standard", "se')
        assert len(load_rows(directory / "matches.jsonl")) == 5, "an unfinished last line is dropped"
        rows = run(directory, planned, play(None))
        assert len(played) == len(planned) and len(set(played)) == len(planned), "no match is played twice"
        assert sorted(Planned(r["layout"], r["seed"], tuple(r["names"]), r["max_ticks"]).key() for r in rows) \
            == sorted(match.key() for match in planned)
        # A finished run plays nothing more; a larger run reuses the matches it shares.
        run(directory, planned, play(len(played)))
        larger = planned_matches(["a", "b", "c"], ["standard"], [0, 1], 3, 0, 600)
        rows = run(directory, larger, play(None))
        assert len(played) == len(larger) and len(rows) == len(larger)
    finally:
        shutil.rmtree(directory)


class Board:
    """An observation built plane by plane, in board coordinates."""

    def __init__(self):
        self.raw = np.zeros(len(PLANES) * CELLS + 3, np.uint8)
        self.set("Reachable", np.ones((SIDE, SIDE), bool))
        self.set("OpenGround", np.ones((SIDE, SIDE), bool))
        self.mark("OwnHome", (2, 2))
        self.mark("HostileHome", (26, 26))
        self.mark("Deposit", (3, 3))
        self.mark("OwnDeposit", (3, 3))
        self.mark("Deposit", (25, 25))
        self.mark("HostileDeposit", (25, 25))
        for cell in ((2, 12), (12, 2), (26, 16)):
            self.mark("Deposit", cell)
        for cell in ((2, 2), (3, 2)):
            self.mark("OwnBuild", cell)
        self.mark("OwnFacility", (2, 2))
        self.mark("HostileFacility", (26, 26))

    def plane(self, name):
        start = PLANES.index(name) * CELLS
        return self.raw[start : start + CELLS].reshape(SIDE, SIDE)

    def set(self, name, mask):
        self.plane(name)[:] = np.where(mask, 255, 0)

    def mark(self, name, cell, value=255):
        self.plane(name)[cell] = value

    def view(self):
        return decode(self.raw, PLANES)

    def apply(self, edits):
        for edit in edits:
            kind, index = divmod(edit, CELLS)
            plane = self.plane(("OwnGather", "OwnBuild", "OwnDefend", "OwnCorridor")[kind])
            plane[divmod(index, SIDE)] ^= 255

    def settle(self, plan):
        """Let `plan` edit until it stops, returning every edit it made."""
        made = []
        for _ in range(500):
            edits = plan.choose(self.raw[None])[0]
            if not edits:
                return made
            assert len(edits) <= 4, "a plan paints at a player's pace"
            made += edits
            self.apply(edits)
        raise AssertionError("the plan never stops editing")


def painted(board, kind):
    return {tuple(map(int, cell)) for cell in zip(*np.nonzero(board.plane(("OwnGather", "OwnBuild", "OwnDefend")[kind])))}


def is_line(cells, start, end):
    steps = list(zip(cells, cells[1:]))
    return cells[0] == start and cells[-1] == end and all(b in edge_neighbours(a) for a, b in steps)


def check_decoding():
    view = Board().view()
    assert view.home == (2, 2) and view.enemy_home == (26, 26) and view.home_cells == ((2, 2), (3, 2))
    assert view.neutral_deposits == ((2, 12), (12, 2), (26, 16))
    assert view.own_ground[2, 2] and view.enemy_ground[26, 26] and view.own_ground.sum() == 1


def check_plans():
    board = Board()
    assert board.settle(PLANS["idle"](PLANES)) == []

    board = Board()
    edits = board.settle(PLANS["turtle"](PLANES))
    block = {(r, c) for r in (1, 2, 3) for c in (1, 2, 3)}
    assert painted(board, DEFEND) == block and painted(board, GATHER) == {(3, 3)}
    assert painted(board, BUILD) == {(2, 2), (3, 2)}, "starting Build paint stays and nothing is erased"
    assert len(edits) == len(set(edits)) == 10

    board = Board()
    lance = PLANS["lance"](PLANES)
    board.settle(lance)
    line = lance.claims(board.view())
    assert is_line(line, (2, 2), (26, 26)) and len(line) == 49 and painted(board, DEFEND) == set(line)

    # A rock-filled cell is avoided when open ground costs no more steps.
    board = Board()
    board.plane("OpenGround")[3:26, 2] = 0
    line = lance.claims(board.view())
    assert is_line(line, (2, 2), (26, 26)) and len(line) == 49 and (3, 2) not in line

    # Unpaintable cells are never claimed.
    board = Board()
    board.plane("Reachable")[10, :28] = 0
    line = lance.claims(board.view())
    assert is_line(line, (2, 2), (26, 26)) and (10, 28) in line

    board = Board()
    front = PLANS["front"](PLANES)
    board.settle(front)
    spine = lance.claims(board.view())
    claimed = painted(board, DEFEND)
    assert all((r + dr, c + dc) in claimed for r, c in spine for dr in (-1, 0, 1) for dc in (-1, 0, 1)
               if 0 <= r + dr < SIDE and 0 <= c + dc < SIDE)

    # Expand: the nearest neutral deposit, then the next once it holds the first, then the enemy home.
    board = Board()
    expand = PLANS["expand"](PLANES)
    board.settle(expand)
    first = painted(board, DEFEND)
    assert (2, 12) in first or (12, 2) in first
    target, other = ((2, 12), (12, 2)) if (2, 12) in first else ((12, 2), (2, 12))
    assert other not in first and (26, 26) not in first and painted(board, GATHER) == {target}
    board.mark("OwnSource", target)
    board.settle(expand)
    second = painted(board, DEFEND)
    assert other in second and (26, 26) not in second and painted(board, GATHER) == {target, other}
    board.mark("OwnSource", other)
    board.settle(expand)
    assert (26, 26) in painted(board, DEFEND) and painted(board, GATHER) >= {target, other}

    # Cutter claims enemy ground beside its own that at most two enemy cells border.
    board = Board()
    for cell in ((5, 5), (6, 5), (5, 6), (5, 4), (4, 5), (9, 9), (9, 10), (14, 14), (13, 14), (15, 14), (14, 13)):
        board.mark("HostileLine", cell)
    for cell in ((5, 7), (4, 4), (9, 8), (14, 15)):
        board.mark("OwnLine", cell)
    cutter = PLANS["cutter"](PLANES)
    claims = set(cutter.claims(board.view()))
    assert {(5, 6), (5, 4), (4, 5), (9, 9)} <= claims, claims
    assert (14, 14) not in claims, "a cell that three enemy cells border is no cut"
    assert (6, 5) not in claims and (9, 10) not in claims, "a cut lies beside the plan's own ground"


def main():
    check_arithmetic()
    check_planned()
    check_resume()
    check_decoding()
    check_plans()
    print("plan table check passed")


if __name__ == "__main__":
    main()
