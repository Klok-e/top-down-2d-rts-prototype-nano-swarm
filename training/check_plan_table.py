"""Checks the plan table's arithmetic, its resume logic and the plans' rules without match workers, and how the
opponent driver and its command behave without a game."""

import json
import os
from pathlib import Path
import shutil
import tempfile
import threading
import time

import math

import numpy as np

from plan_table import Planned, RunMismatch, Table, claim, load_rows, planned_matches, run, selection
from plans import CELLS, INCOME_FULL_SCALE, OWN_CAPACITY_SCALAR, OWN_INCOME_SCALAR, PLANS, SIDE, decode, edge_neighbours, with_exact_counts

# The decoder finds planes by name, so any order works; this one differs from the game's.
PLANES = ["Reachable", "OpenGround", "OwnHome", "HostileHome", "Deposit", "OwnDeposit", "HostileDeposit",
          "OwnClaim", "OwnHeld", "HostileHeld", "OwnCutOff", "HostileCount", "OwnStronghold", "OwnShareSize",
          "OwnStanding", "OwnAttackFrom", "OwnAttack", "OwnSetOut"]
HOME, LINK, HOME_DEPOSIT, FLANK = (2, 2), (1, 2), (1, 1), (3, 2)
STARTING_CELLS = {HOME, LINK, HOME_DEPOSIT}
ENEMY_HOME, ENEMY_LINK, ENEMY_DEPOSIT = (26, 26), (27, 26), (27, 27)
# The cells the opponent holds from the start, which no plan claims.
ENEMY_CELLS = {ENEMY_HOME, ENEMY_LINK, ENEMY_DEPOSIT}


def row(names, winner, ticks, layout="standard", seed=0, draw=False, sent=(0, 0), applied=(0, 0), ground=None):
    """A match result; `ground` gives each swarm's `(held, cut off, starting cells lost, recent gathering, demand met)`
    at the end."""
    swarms = [dict(sent=s, edits=a) for s, a in zip(sent, applied)]
    for swarm, (held, cut_off, lost, gathered, met) in zip(swarms, ground or ()):
        swarm.update(held_cells=held, cut_off_cells=cut_off, starting_cells_lost=lost, recent_minerals_gathered=gathered,
                     demand_met=met)
    return dict(names=list(names), winner=winner, ticks=ticks, layout=layout, seed=seed, max_ticks=216_000,
                termination="tick_limit" if winner is None and not draw else "swarm_elimination", draw=draw,
                wall_seconds=1.0, swarms=swarms)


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

    # Ground at the end shows only for matches whose results report it.
    # A swarm that gathered nothing needed nothing if its demand was met, and stalled otherwise.
    ground = Table(["a", "b"], [row(("a", "b"), None, 100, ground=((10, 1, 0, 30, False), (3, 0, 1, 0, True))),
                                row(("b", "a"), None, 100, ground=((5, 2, 0, 0, False), (14, 0, 0, 12, True))),
                                row(("b", "a"), None, 200, ground=((6, 0, 0, 0, True), (12, 0, 0, 0, False))),
                                row(("a", "b"), None, 100)])
    assert ground.ground("a") == (3, 12, 0, 0, 0, 1) and ground.ground("b") == (3, 5, 0, 1, 2, 1)
    rendered = ground.render()
    assert "| a | 3 | 12 | 0 | 0 | 0 | 1 |" in rendered and "| b | 3 | 5 | 0 | 1 | 2 | 1 |" in rendered, rendered
    assert Table(["a", "b"], rows[:1]).ground("a") == (0, None, None, 0, 0, 0)

    # A plan that beats every other misses the second target; no cycle misses the third.
    dominant = Table(["a", "b", "c"], [row(("a", "b"), 0, 25 * minute), row(("a", "c"), 0, 25 * minute),
                                       row(("b", "c"), 0, 25 * minute)])
    results = {statement: met for statement, met, _ in dominant.targets()}
    assert results == {"Idle loses to every plan": False, "No plan beats every other plan": False,
                       "Three plans beat each other in a cycle": False,
                       "The median decided match without Idle lasts 20 to 40 simulated minutes": True}
    # Without decided matches no target can be shown, so each is missed and says why.
    empty = Table(["a", "b", "idle"], [row(("a", "b"), None, 216_000), row(("a", "idle"), None, 216_000),
                                       row(("b", "idle"), None, 216_000)])
    targets = empty.targets()
    assert [met for _, met, _ in targets] == [False, False, False, False], targets
    assert "no pair has a decided match" in targets[1][2]
    assert [met for _, met, _ in Table(["a"], []).targets()][1] is False


def check_selection():
    assert selection("idle,lance", "standard", "1,0") == (["idle", "lance"], ["standard"], [1, 0])
    for plans, layouts, seats in (("idle,idle", "standard", "0"), ("idle,lance", "flanks,flanks", "0"),
                                  ("idle,lance", "standard", "0,1,0"), ("idle,nobody", "standard", "0"),
                                  ("idle,lance", "moon", "0"), ("idle,lance", "standard", "2")):
        try:
            selection(plans, layouts, seats)
        except ValueError:
            continue
        raise AssertionError(f"{plans} {layouts} {seats} is accepted")
    try:
        run(Path("/nonexistent"), [Planned("standard", 0, ("a", "b"), 1)] * 2, None)
    except AssertionError:
        pass
    else:
        raise AssertionError("a match planned twice is played")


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


def check_claim():
    directory = Path(tempfile.mkdtemp(prefix="plan-table-check-"))
    try:
        hello = dict(code_revision="abc", dirty_worktree=False, balance=dict(cost=5, ticks=120), planes=["x"])
        claim(directory, hello)
        assert json.loads((directory / "hello.json").read_text()) == hello
        (directory / "matches.jsonl").write_text(json.dumps(row(("a", "b"), 0, 100)) + "\n")
        claim(directory, dict(hello, planes=["y"]))  # The same game resumes.
        assert len(load_rows(directory / "matches.jsonl")) == 1
        for changed, named in ((dict(hello, balance=dict(cost=6, ticks=120)), "balance (cost)"),
                               (dict(hello, code_revision="def"), "code_revision (abc recorded, def now)"),
                               (dict(hello, dirty_worktree=True), "dirty_worktree")):
            try:
                claim(directory, changed)
            except RunMismatch as error:
                assert named in str(error) and "--discard-results" in str(error), error
            else:
                raise AssertionError(f"a run resumes with {named} changed")
            assert json.loads((directory / "hello.json").read_text()) == hello, "the first hello is kept"
            assert len(load_rows(directory / "matches.jsonl")) == 1
        changed = dict(hello, code_revision="def")
        claim(directory, changed, discard=True)
        assert not (directory / "matches.jsonl").exists()
        assert json.loads((directory / "hello.json").read_text()) == changed
        # Results without a recorded hello belong to an unknown game.
        (directory / "hello.json").unlink()
        (directory / "matches.jsonl").write_text(json.dumps(row(("a", "b"), 0, 100)) + "\n")
        try:
            claim(directory, hello)
        except RunMismatch as error:
            assert "hello.json is missing" in str(error)
        else:
            raise AssertionError("results of an unknown game are resumed")
    finally:
        shutil.rmtree(directory)


class Board:
    """An observation built plane by plane, in board coordinates, as a match starts: each swarm holds its home cell,
    its link cell and its home deposit's cell, and claims as the game's start does."""

    def __init__(self):
        self.raw = np.zeros(len(PLANES) * CELLS + 64, np.uint8)
        self.set("Reachable", np.ones((SIDE, SIDE), bool))
        self.set("OpenGround", np.ones((SIDE, SIDE), bool))
        self.mark("OwnHome", HOME)
        self.mark("HostileHome", ENEMY_HOME)
        self.mark("Deposit", HOME_DEPOSIT)
        self.mark("OwnDeposit", HOME_DEPOSIT)
        self.mark("Deposit", ENEMY_DEPOSIT)
        self.mark("HostileDeposit", ENEMY_DEPOSIT)
        for cell in ((2, 12), (12, 2), (26, 16)):
            self.mark("Deposit", cell)
        for cell in (HOME, LINK, HOME_DEPOSIT, FLANK):
            self.mark("OwnClaim", cell)
        for cell in STARTING_CELLS:
            self.mark("OwnHeld", cell)
        for cell in (ENEMY_HOME, ENEMY_LINK, ENEMY_DEPOSIT):
            self.mark("HostileHeld", cell)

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
            self.plane("OwnClaim")[divmod(edit, SIDE)] ^= 255

    def settle(self, plan):
        """Let `plan` edit until it stops, returning every edit it made."""
        made = []
        for _ in range(500):
            edits = plan.choose(self.raw[None])[0]
            if not edits:
                return made
            assert len(edits) <= 4, "a plan claims at a player's pace"
            made += edits
            self.apply(edits)
        raise AssertionError("the plan never stops editing")


def claimed(board):
    return {tuple(map(int, cell)) for cell in zip(*np.nonzero(board.plane("OwnClaim")))}


def is_line(cells, start, end):
    steps = list(zip(cells, cells[1:]))
    return cells[0] == start and cells[-1] == end and all(b in edge_neighbours(a) for a, b in steps)


def check_decoding():
    board = Board()
    view = board.view()
    assert view.home == HOME and view.enemy_home == ENEMY_HOME
    assert set(view.home_cells) == STARTING_CELLS, view.home_cells
    assert view.neutral_deposits == ((2, 12), (12, 2), (26, 16))
    assert {tuple(map(int, c)) for c in zip(*np.nonzero(view.own_ground))} == STARTING_CELLS
    assert view.live_ground.sum() == 3 and view.enemy_ground.sum() == 3 and view.enemy_ground[ENEMY_LINK]
    # Held ground that is cut off is still held, but not live.
    board.mark("OwnHeld", (1, 3))
    board.mark("OwnCutOff", (1, 3))
    view = board.view()
    assert view.own_ground[1, 3] and not view.live_ground[1, 3] and view.live_ground[LINK]
    assert not view.enemy_ground[1, 3]
    # A claim on ground the swarm does not hold is no ground; the cells it starts holding stay its home cells.
    assert view.claimed[FLANK] and not view.own_ground[FLANK] and FLANK not in view.home_cells
    # With both cells beside home and deposit held, or neither, both are home cells.
    board.mark("OwnHeld", (2, 1))
    assert set(board.view().home_cells) == STARTING_CELLS | {(2, 1)}
    board.mark("OwnHeld", (2, 1), 0)
    board.mark("OwnHeld", LINK, 0)
    assert set(board.view().home_cells) == STARTING_CELLS | {(2, 1)}


def check_plans():
    board = Board()
    assert board.settle(PLANS["idle"](PLANES)) == []

    # Every other plan keeps its starting cells claimed, and claims them again when the claims are gone.
    for name in ("turtle", "expand", "lance", "front", "cutter"):
        board = Board()
        board.set("OwnClaim", np.zeros((SIDE, SIDE), bool))
        board.settle(PLANS[name](PLANES))
        assert STARTING_CELLS <= claimed(board), name

    board = Board()
    edits = board.settle(PLANS["turtle"](PLANES))
    block = {(r, c) for r in (1, 2, 3) for c in (1, 2, 3)}
    assert claimed(board) == block
    assert len(edits) == len(set(edits)) == 5

    board = Board()
    lance = PLANS["lance"](PLANES)
    board.settle(lance)
    line = lance.claims(board.view())
    assert is_line(line, HOME, ENEMY_HOME) and len(line) == 49
    # A cell another swarm holds is not claimed: its wanted cells there go to the attack rule.
    assert ENEMY_CELLS & set(line)
    assert claimed(board) == (set(line) - ENEMY_CELLS) | STARTING_CELLS | {FLANK}

    # A rock-filled cell is avoided when open ground costs no more steps.
    board = Board()
    board.plane("OpenGround")[3:26, 2] = 0
    line = lance.claims(board.view())
    assert is_line(line, HOME, ENEMY_HOME) and len(line) == 49 and (3, 2) not in line

    # Unclaimable cells are never claimed.
    board = Board()
    board.plane("Reachable")[10, :28] = 0
    line = lance.claims(board.view())
    assert is_line(line, HOME, ENEMY_HOME) and (10, 28) in line

    board = Board()
    front = PLANS["front"](PLANES)
    board.settle(front)
    spine = lance.claims(board.view())
    wide = {(r + dr, c + dc) for r, c in spine for dr in (-1, 0, 1) for dc in (-1, 0, 1)
            if 0 <= r + dr < SIDE and 0 <= c + dc < SIDE}
    assert claimed(board) == (wide - ENEMY_CELLS) | STARTING_CELLS | {FLANK}, "the Lance line, three cells wide"

    check_army_orders()

    # Expand: a one-cell-wide line to the nearest neutral deposit, then from there to the next once it holds the
    # first, then from the nearest of home and both deposits to the enemy home.
    distance = lambda a, b: abs(a[0] - b[0]) + abs(a[1] - b[1])
    board = Board()
    expand = PLANS["expand"](PLANES)
    board.settle(expand)
    first = expand.claims(board.view())
    target = first[-1]
    other = ({(2, 12), (12, 2)} - {target}).pop()
    assert target in ((2, 12), (12, 2)) and is_line(first, HOME, target) and len(first) == distance(HOME, target) + 1
    assert claimed(board) == (set(first) - ENEMY_CELLS) | STARTING_CELLS | {FLANK}
    board.mark("OwnHeld", target)
    board.settle(expand)
    claims = expand.claims(board.view())
    second = claims[len(first):]
    assert claims[:len(first)] == first and is_line(second, target, other), second
    assert len(second) == distance(target, other) + 1
    assert claimed(board) == (set(claims) - ENEMY_CELLS) | STARTING_CELLS | {FLANK}
    # Held ground that is cut off still counts as held.
    board.mark("OwnHeld", other)
    board.mark("OwnCutOff", other)
    board.settle(expand)
    third = expand.claims(board.view())[len(claims):]
    assert is_line(third, (2, 12), ENEMY_HOME) and len(third) == distance((2, 12), ENEMY_HOME) + 1, \
        "the line to the enemy home starts at the deposit nearest it, ties by lower row"
    assert ENEMY_HOME not in claimed(board), "a cell the enemy holds is not claimed"

    # Cutter claims exactly the enemy Held Cells beside its live ground that at most two enemy Held Cells border.
    board = Board()
    for cell in ((5, 5), (6, 5), (5, 6), (5, 4), (4, 5), (9, 9), (9, 10), (14, 14), (13, 14), (15, 14), (14, 13),
                 (20, 20), (20, 21), (10, 20), (10, 21), (10, 22)):
        board.mark("HostileHeld", cell)
    for cell in ((5, 7), (4, 4), (9, 8), (14, 15), (20, 19), (9, 21)):
        board.mark("OwnHeld", cell)
    board.mark("OwnCutOff", (20, 19))
    cutter = PLANS["cutter"](PLANES)
    view = board.view()
    cuts = set(cutter.claims(view)) & {tuple(map(int, c)) for c in zip(*np.nonzero(view.enemy_ground))}
    assert cuts == {(5, 6), (5, 4), (4, 5), (9, 9), (10, 21)}, cuts
    # (10, 21) has two enemy cells beside it and (14, 14) three; (6, 5), (9, 10), (10, 20) and (10, 22) lie beside no
    # own ground, and (20, 20) lies only beside ground that is cut off.
    assert set(cutter.claims(view)) - cuts == set(expand.claims(view)), "the rest is what Expand claims"


def count_value(count):
    """A count as the observation shows it, on a square-root scale that saturates at 64."""
    return int(math.floor(min(math.sqrt(count / 64), 1.0) * 255 + 0.5))


def check_army_orders():
    # Every plan that wants enemy cells gives the same Stronghold and Attack orders.
    for name in ("lance", "front"):
        plan = PLANS[name](PLANES)
        view = Board().view()
        assert plan.orders(view)[0][0] == "stronghold.set", name
    # A plan that wants no enemy cell gives none.
    for name in ("idle", "turtle"):
        assert PLANS[name](PLANES).orders(Board().view()) == [], name
    lance = PLANS["lance"](PLANES)
    # The held cell nearest the first wanted enemy cell becomes a Stronghold with a tenth for the one cell it wants.
    board = Board()
    view = board.view()
    wanted = [cell for cell in lance.wanted(view) if view.enemy_ground[cell]]
    assert wanted == [ENEMY_HOME], wanted
    assert lance.orders(view) == [("stronghold.set", HOME, 10)], lance.orders(view)

    # With the Stronghold made, the Attack waits for three quarters of its share of 20 Defenders: 15.
    def ready(standing, hostile_near=0, far=0):
        board = Board()
        board.mark("OwnStronghold", HOME, 26)
        board.mark("OwnShareSize", HOME, count_value(20))
        board.mark("OwnStanding", HOME, count_value(standing))
        board.mark("HostileCount", (ENEMY_HOME[0], ENEMY_HOME[1] - 1), count_value(hostile_near))
        board.mark("HostileCount", (ENEMY_HOME[0] - 3, ENEMY_HOME[1]), count_value(far))
        return lance.orders(board.view())

    attack = [("attack.order", HOME, ENEMY_HOME)]
    assert ready(14) == [] and ready(15) == attack
    # 2.34 times the hostile Defenders within two cells of the target (the Held Ground buff's multiple, 1.875, with a
    # margin of 1.25), when that is more; those farther do not count.
    assert ready(18, hostile_near=8) == [] and ready(19, hostile_near=8) == attack
    assert ready(15, far=30) == attack

    # An Attack out is not ordered again; one that has lost half its Wave is cancelled.
    board = Board()
    board.mark("OwnStronghold", HOME, 26)
    board.mark("OwnShareSize", HOME, count_value(20))
    board.mark("OwnStanding", HOME, count_value(20))
    board.mark("OwnAttackFrom", HOME)
    board.mark("OwnSetOut", ENEMY_HOME, count_value(10))
    board.mark("OwnAttack", ENEMY_HOME, count_value(5))
    assert lance.orders(board.view()) == []
    board.mark("OwnAttack", ENEMY_HOME, count_value(4))
    assert lance.orders(board.view()) == [("attack.cancel", ENEMY_HOME)]

    # The share grows with the wanted enemy cells, to half; a Stronghold no longer needed is cleared.
    line = lance.claims(Board().view())
    assert line[-1] == ENEMY_HOME
    for wanted, share in ((1, 10), (2, 20), (3, 50), (4, 50), (9, 50)):
        board = Board()
        for cell in line[len(line) - wanted : -1]:
            board.mark("HostileHeld", cell)
        orders = lance.orders(board.view())
        assert orders == [("stronghold.set", orders[0][1], share)], (wanted, orders)
    board = Board()
    board.mark("OwnStronghold", (1, 1), 13)
    board.mark("OwnStronghold", HOME, 26)
    board.mark("OwnShareSize", HOME, count_value(20))
    assert lance.orders(board.view()) == [("stronghold.clear", (1, 1))]

    # The plan reads counts above the planes' limit of 64 from the game's state: 750 Defenders at a share of 10
    # percent ask for 75, and the Attack waits for three quarters of that, 57.
    def exact(standing, attacks=()):
        board = Board()
        board.mark("OwnStronghold", HOME, 26)
        if attacks:
            board.mark("OwnAttackFrom", HOME)
        ground = {
            "defenders": {"garrison": 750, "stronghold": 0, "wave": 0},
            "strongholds": [{"cell": HOME, "share": 10, "standing": standing}],
            "attacks": [{"target": ENEMY_HOME, "alive": alive, "set_out": set_out} for alive, set_out in attacks],
        }
        return lance.orders(with_exact_counts(board.view(), ground, lambda cell: tuple(cell)))

    assert exact(56) == [] and exact(57) == attack
    # A Wave of 75 is cancelled below 37.5 alive.
    assert exact(0, [(38, 75)]) == [] and exact(0, [(37, 75)]) == [("attack.cancel", ENEMY_HOME)]
    # Attacks at one target count together: two Waves of 75 and 25 with 50 and 20 alive are cancelled as one of 100
    # with 70 alive is not, and one with 49 alive is, once.
    assert exact(0, [(50, 75), (20, 25)]) == []
    assert exact(0, [(30, 75), (19, 25)]) == [("attack.cancel", ENEMY_HOME)]
    # A Stronghold whose Attack is out stays where it is, and an Attack at the target is not ordered again.
    board = Board()
    board.mark("OwnStronghold", HOME, 26)
    board.mark("OwnStronghold", (HOME[0], HOME[1] + 1), 26)
    board.mark("OwnAttackFrom", (HOME[0], HOME[1] + 1))
    board.mark("OwnAttack", ENEMY_HOME, count_value(20))
    board.mark("OwnSetOut", ENEMY_HOME, count_value(20))
    assert lance.orders(board.view()) == [("stronghold.clear", HOME)], lance.orders(board.view())


def check_targets():
    # A plan's Defender Target is four for each cell the swarm claims and holds: a claim on ground it does not
    # hold, and held ground it does not claim, add none.
    # (with the game charging no upkeep; the rule with upkeep follows).
    board = Board()
    free = lambda plan: plan.target(board.view(), upkeep_per_minute=0)
    for name, plan in PLANS.items():
        assert free(plan(PLANES)) == 12, name
    plan = PLANS["expand"](PLANES)
    board.mark("OwnClaim", (5, 5))
    assert free(plan) == 12, "a claim of ground not held"
    board.mark("OwnHeld", (5, 5))
    assert free(plan) == 16
    board.mark("OwnHeld", (6, 6))
    assert free(plan) == 16, "held ground not claimed"
    board.mark("OwnCutOff", (5, 5))
    assert free(plan) == 16, "cut-off ground is still held"
    board.mark("OwnClaim", HOME, 0)
    assert free(plan) == 12, "a released claim"
    # With upkeep a plan keeps what 60 percent of its income capacity pays for, never fewer than 16: at 3 a minute, a
    # capacity of 4 minerals a second keeps 48 and 0 keeps 16, whatever the income of the moment. The observation
    # writes both on a log scale.
    board = Board()
    for cell in [(r, c) for r in range(12) for c in range(12)]:
        board.mark("OwnClaim", cell)
        board.mark("OwnHeld", cell)
    plan = PLANS["expand"](PLANES)
    assert plan.target(board.view(), upkeep_per_minute=3.0) == 16, "no capacity"
    board.raw[len(PLANES) * CELLS + OWN_INCOME_SCALAR] = 0  # a swarm that has lost its army gathers nothing
    for capacity, kept in ((4.0, 48), (2.0, 24), (0.5, 16), (30.0, 360), (7.5, 90)):
        encoded = round(np.log1p(capacity) / np.log1p(INCOME_FULL_SCALE) * 255)
        board.raw[len(PLANES) * CELLS + OWN_CAPACITY_SCALAR] = encoded
        got = plan.target(board.view(), upkeep_per_minute=3.0)
        assert abs(got - kept) <= max(1, kept // 20), (capacity, got, kept)


def check_driver_sets_the_target():
    from opponent_driver import Driver

    board, sent = Board(), []

    class Recorded(Driver):
        def request(self, method, params=None):
            sent.append((method, params))
            if method == "observation.get":
                result = {"session": 1, "tick": 30, "planes": list(PLANES), "input": board.raw.tobytes().hex(),
                          "board": {"first_cell": [0, 0], "step": 1, "side": SIDE}}
                return {"ok": True, "result": result}
            if method == "state.get":
                ground = {"defenders": {"garrison": 12, "stronghold": 0, "wave": 0}, "strongholds": [], "attacks": []}
                return {"ok": True, "result": {"swarms": [{"id": 1, "ground": ground}]}}
            return {"ok": True, "result": {}}

    Recorded(None, "expand", 1, log=lambda _: None).step()
    assert ("state.get", {"cell_limit": 1}) in sent, "the driver reads the swarm's exact counts"
    targets = [params for method, params in sent if method == "army.target"]
    # Three claimed and held cells with no capacity: the floor of 16, which upkeep leaves a plan.
    assert targets == [{"swarm": 1, "count": 16}], targets
    assert sent.index(("army.target", targets[0])) > max(
        (i for i, (method, _) in enumerate(sent) if method in ("claim", "release")), default=-1), "after its edits"


def finishes(call, seconds):
    """Whether `call` returns within `seconds`; an exception it raises fails the check."""
    errors = []

    def target():
        try:
            call()
        except BaseException as error:
            errors.append(error)

    thread = threading.Thread(target=target, daemon=True)
    thread.start()
    thread.join(seconds)
    if errors:
        raise errors[0]
    return not thread.is_alive()


def check_driver_without_a_game():
    from opponent_driver import Driver

    directory = Path(tempfile.mkdtemp(prefix="driver-check-"))
    try:
        control = directory / "control.fifo"
        play = lambda: Driver(control, "expand", 1, log=lambda _: None, timeout=0.5).run()
        assert finishes(play, 5), "a driver ends when there is no control FIFO"
        os.mkfifo(control)
        assert finishes(play, 5), "a driver ends when nobody reads the control FIFO, as a killed game leaves it"
        # A game serving another client keeps its control FIFO open but answers no new client yet.
        game = os.open(control, os.O_RDONLY | os.O_NONBLOCK)
        assert not finishes(play, 2), "a driver waits while the game serves another client"
        os.close(game)
        # The waiting driver of the line above ends here too; a new one must as well.
        assert finishes(play, 5), "a driver ends once the game is gone"
    finally:
        shutil.rmtree(directory)


def check_play_arguments():
    from play_against_plan import DEFAULT_PLAN, arguments

    assert arguments([]) == (DEFAULT_PLAN, [])
    assert arguments(["--", "--headless"]) == (DEFAULT_PLAN, ["--headless"])
    assert arguments(["expand", "--", "--headless", "--unbounded"]) == ("expand", ["--headless", "--unbounded"])
    assert arguments(["lance"]) == ("lance", [])


def main():
    check_arithmetic()
    check_selection()
    check_planned()
    check_resume()
    check_claim()
    check_decoding()
    check_targets()
    check_driver_sets_the_target()
    check_plans()
    check_driver_without_a_game()
    check_play_arguments()
    print("plan table check passed")


if __name__ == "__main__":
    main()
