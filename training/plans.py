"""Scripted plans: plain claim rules that play in place of a trained brain.

A plan reads the observation a trained model reads and answers with the same
claim edits a player has. `src/brush_policy/plan.rs` plays Expand the same way.
`decode` turns an observation into a `View`; the plan rules read only the
`View`, so a change to what the observation shows changes `decode` alone.
"""

from dataclasses import dataclass, replace
import heapq
import math

import numpy as np

SIDE = 29
CELLS = SIDE * SIDE
# A player claims at a finite pace: a plan makes at most four edits per decision.
EDITS_PER_DECISION = 4
EDGES = ((-1, 0), (0, -1), (0, 1), (1, 0))
# A plan sets its swarm's Defender Target to this many Defenders for each cell it claims and holds, at each decision.
# `src/brush_policy/plan.rs` plays the same rule, and the game gives it to a swarm no plan or driver sets a target for.
DEFENDERS_PER_HELD_CLAIM = 4
# The game charges each Defender this many minerals a minute (`config/balance.ron`, `defender_upkeep_per_minute`), and a
# plan keeps no more Defenders than 60 percent of its income capacity pays for, never fewer than 16. With 0 the game
# charges nothing and the plan keeps four for each cell. `src/brush_policy/plan.rs` plays the same rule.
DEFENDER_UPKEEP_PER_MINUTE = 3.0
UPKEEP_SHARE_OF_INCOME_PERCENT = 60.0
DEFENDER_TARGET_FLOOR = 16
# The observation encodes a swarm's income and income capacity on a log scale that saturates at this many minerals a second.
INCOME_FULL_SCALE = 50.0
# Where `OwnIncome` stands among the scalars that follow the planes (`src/brush_policy/encoding.rs`, `Scalar`).
OWN_INCOME_SCALAR = 7
# `OwnCapacity` is the last scalar (`Scalar::OwnCapacity`), added with schema version 3.
OWN_CAPACITY_SCALAR = 36
# A plan orders its Attack once the Defenders standing in the Stronghold reach this fraction of its share, or this
# many times the hostile Defenders within NEAR_TARGET_CELLS of the target, whichever is more.
ATTACK_READY_FRACTION = 0.75
# The Held Ground buff's multiple of a Defender (1.5 attack times 2.5 / 2 defence at the shipped values) times a margin of
# 1.25; `src/brush_policy/plan.rs` reads it from the game's tuning. The rest of the attack rules there (the target, the
# finishing Wave, the reach) are Rust-only for now.
ATTACK_HOSTILE_ODDS = 1.875 * 1.25
NEAR_TARGET_CELLS = 2
# A plan cancels an Attack when fewer than this fraction of the Defenders that set out are alive.
CANCEL_BELOW_FRACTION = 0.5
# Percent of its Defenders a plan gives a Stronghold for each enemy cell it wants, to the largest share.
SHARE_PER_WANTED_CELL = 10
STRONGHOLD_SHARES = (5, 10, 20, 50)


@dataclass
class View:
    """What a plan knows of the board, in the acting swarm's board coordinates `(row, column)`."""

    reachable: np.ndarray  # bool [SIDE, SIDE]: cells the write rules let the swarm claim
    open_ground: np.ndarray  # float [SIDE, SIDE]: share of each cell free of rock
    claimed: np.ndarray  # bool [SIDE, SIDE]: the swarm's own claims
    own_ground: np.ndarray  # bool [SIDE, SIDE]: the swarm's Held Cells
    live_ground: np.ndarray  # bool [SIDE, SIDE]: the swarm's Held Cells that are not cut off
    enemy_ground: np.ndarray  # bool [SIDE, SIDE]: the enemy's Held Cells
    home: tuple
    home_cells: tuple  # the cells the swarm holds at the start of a match
    enemy_home: tuple | None
    deposits: tuple  # cells of Resource Deposits with minerals left
    neutral_deposits: tuple  # the deposits no swarm has exclusive rights to
    stronghold: np.ndarray  # int [SIDE, SIDE]: the share of a Stronghold of the swarm, in percent, or 0
    share_size: np.ndarray  # int [SIDE, SIDE]: the Defenders each Stronghold's share asks for
    standing: np.ndarray  # int [SIDE, SIDE]: the called Defenders standing in each Stronghold
    attack_from: np.ndarray  # bool [SIDE, SIDE]: Strongholds with an Attack out
    attack_alive: np.ndarray  # int [SIDE, SIDE]: at each cell the swarm attacks, living members of its Waves
    set_out: np.ndarray  # int [SIDE, SIDE]: and the members that set out; Attacks at one cell count together
    attacked: np.ndarray  # bool [SIDE, SIDE]: the cells the swarm attacks
    hostile_count: np.ndarray  # int [SIDE, SIDE]: hostile Defenders in each cell
    capacity: float = 0.0  # what the swarm's ground can yield in minerals a second, as the observation encodes it


def starting_cells(home, home_deposit, own_ground):
    """The cells a swarm holds at the start: its home cell, its home deposit's cell and the link cell between them.

    The two cells touch at a corner. Of the two cells that share an edge with both, the link cell is the one the
    swarm held at the start; a plan sees only the present, so it takes those of the two it holds, or both if it
    holds neither.
    """
    if home_deposit is None:
        return (home,)
    corners = [(home[0], home_deposit[1]), (home_deposit[0], home[1])]
    links = [cell for cell in corners if own_ground[cell]] or corners
    return (home, *sorted(links), home_deposit)


def own_capacity(raw, planes):
    """What the swarm's ground can yield in minerals a second, from the `OwnCapacity` scalar, which the observation
    writes on a log scale. Capacity, not the income of the moment: income follows spending, so a swarm that has lost its
    army gathers little and would set a smaller target at each decision."""
    index = len(planes) * CELLS + OWN_CAPACITY_SCALAR
    if len(raw) <= index:
        return 0.0
    return float(np.expm1(raw[index] / 255 * np.log1p(INCOME_FULL_SCALE)))


def decode(raw, planes):
    """The `View` of one observation."""
    # A model's planes may lack the Stronghold and Attack planes: they show as empty.
    plane = lambda name: (
        raw[planes.index(name) * CELLS : (planes.index(name) + 1) * CELLS].reshape(SIDE, SIDE)
        if name in planes
        else np.zeros((SIDE, SIDE), np.uint8)
    )
    # Counts are shown on a square-root scale that saturates at 64.
    count = lambda name: np.floor((plane(name).astype(float) / 255) ** 2 * 64 + 0.5).astype(int)
    cell = lambda name: next((tuple(map(int, c)) for c in zip(*np.nonzero(plane(name)))), None)
    cells = lambda mask: tuple(sorted(tuple(map(int, c)) for c in zip(*np.nonzero(mask))))
    home = cell("OwnHome")
    own_ground = plane("OwnHeld") > 0
    exclusive = (plane("OwnDeposit") > 0) | (plane("HostileDeposit") > 0)
    deposit = plane("Deposit") > 0
    return View(
        reachable=plane("Reachable") > 0,
        open_ground=plane("OpenGround") / 255,
        claimed=plane("OwnClaim") > 0,
        own_ground=own_ground,
        live_ground=own_ground & (plane("OwnCutOff") == 0),
        enemy_ground=plane("HostileHeld") > 0,
        home=home,
        home_cells=starting_cells(home, cell("OwnDeposit"), own_ground),
        enemy_home=cell("HostileHome"),
        deposits=cells(deposit),
        neutral_deposits=cells(deposit & ~exclusive),
        capacity=own_capacity(raw, planes),
        stronghold=np.floor(plane("OwnStronghold").astype(float) * 100 / 255 + 0.5).astype(int),
        share_size=count("OwnShareSize"),
        standing=count("OwnStanding"),
        attack_from=plane("OwnAttackFrom") > 0,
        attack_alive=count("OwnAttack"),
        set_out=count("OwnSetOut"),
        attacked=(count("OwnAttack") > 0) | (count("OwnSetOut") > 0),
        hostile_count=count("HostileCount"),
    )


def with_exact_counts(view, ground, at):
    """`view` with the counts the observation's planes saturate at 64 replaced by the game's own.

    `ground` is the swarm's `ground` of a `state.get` result, which reports its Strongholds, Attacks and Defenders
    without limit; `at` maps a game cell `(x, y)` to its board `(row, column)`, or to None off the board. The size of a
    Stronghold is its share of the swarm's living Defenders, rounded up, as the game counts it.
    """
    living = sum(ground["defenders"].values())
    share_size, standing = np.zeros_like(view.share_size), np.zeros_like(view.standing)
    attack_alive, set_out = np.zeros_like(view.attack_alive), np.zeros_like(view.set_out)
    attacked = np.zeros_like(view.attacked)
    for stronghold in ground["strongholds"]:
        cell = at(tuple(stronghold["cell"]))
        if cell is not None:
            share_size[cell] = -(-living * stronghold["share"] // 100)
            standing[cell] = stronghold["standing"]
    for attack in ground["attacks"]:
        cell = at(tuple(attack["target"]))
        if cell is not None:
            attack_alive[cell] += attack["alive"]
            set_out[cell] += attack["set_out"]
            attacked[cell] = True
    return replace(
        view, share_size=share_size, standing=standing, attack_alive=attack_alive, set_out=set_out, attacked=attacked
    )


def inside(cell):
    return 0 <= cell[0] < SIDE and 0 <= cell[1] < SIDE


def edge_neighbours(cell):
    return [(cell[0] + dr, cell[1] + dc) for dr, dc in EDGES if inside((cell[0] + dr, cell[1] + dc))]


class Paths:
    """Cheapest four-connected paths over claimable cells, remembered per board."""

    def __init__(self):
        self.memo = {}

    def costs(self, view, sources):
        """Path cost from the nearest of `sources` to every claimable cell, and each cell's predecessor."""
        key = (view.reachable.tobytes(), view.open_ground.tobytes(), tuple(sources))
        if key not in self.memo:
            self.memo[key] = self._search(view, sources)
        return self.memo[key]

    @staticmethod
    def _search(view, sources):
        cost, previous = {}, {}
        heap = [(0.0, source, None) for source in sources if view.reachable[source]]
        heapq.heapify(heap)
        while heap:
            spent, cell, before = heapq.heappop(heap)
            if cell in cost:
                continue
            cost[cell], previous[cell] = spent, before
            for step in edge_neighbours(cell):
                if view.reachable[step] and step not in cost:
                    # Rocky cells cost more, so lines keep to open ground.
                    heapq.heappush(heap, (spent + 1.5 - 0.5 * view.open_ground[step], step, cell))
        return cost, previous

    def line(self, view, sources, target):
        """The one-cell-wide line from the nearest of `sources` to `target`, source first; empty when none exists."""
        _, previous = self.costs(view, sources)
        if target not in previous:
            return []
        out = [target]
        while previous[out[-1]] is not None:
            out.append(previous[out[-1]])
        return out[::-1]

    def nearest(self, view, sources, cells):
        """`cells` that a path reaches, nearest to `sources` first."""
        cost, _ = self.costs(view, sources)
        return sorted((cell for cell in cells if cell in cost), key=lambda cell: (cost[cell], cell))


def unique(cells):
    return list(dict.fromkeys(cells))


def army_orders(view, wanted):
    """The Stronghold and Attack orders that take the enemy cells among `wanted`, as `(method, cell, ...)` tuples of
    board cells: the cancels first, then the clears, then the Stronghold or its Attack.

    The plan makes the held cell nearest the first of them a Stronghold with the smallest share that is at least a
    tenth for each, orders the Attack once the Defenders standing there reach three quarters of the share or twice
    the hostile Defenders within two cells of the target, whichever is more, cancels an Attack that has lost half
    its Wave, and takes the share from a Stronghold it no longer needs. `src/brush_policy/plan.rs` plays the same.
    """
    orders = [
        ("attack.cancel", tuple(map(int, cell)))
        for cell in zip(*np.nonzero((view.set_out > 0) & (view.attack_alive < CANCEL_BELOW_FRACTION * view.set_out)))
    ]
    enemy = [cell for cell in wanted if inside(cell) and view.enemy_ground[cell]]
    # A Stronghold whose Attack is out stays where it is.
    attacking = next((tuple(map(int, cell)) for cell in zip(*np.nonzero(view.attack_from))), None)
    origin = attacking
    if origin is None and enemy:
        held = [tuple(map(int, cell)) for cell in zip(*np.nonzero(view.own_ground))]
        origin = min(held, key=lambda cell: (abs(cell[0] - enemy[0][0]) + abs(cell[1] - enemy[0][1]), cell[0] * SIDE + cell[1]), default=None)
    orders += [
        ("stronghold.clear", tuple(map(int, cell)))
        for cell in zip(*np.nonzero((view.stronghold > 0) & ~view.attack_from))
        if tuple(map(int, cell)) != origin
    ]
    if origin is None or not enemy:
        return orders
    needed = SHARE_PER_WANTED_CELL * len(enemy)
    share = next((share for share in STRONGHOLD_SHARES if share >= needed), STRONGHOLD_SHARES[-1])
    if view.stronghold[origin] != share:
        return orders + [("stronghold.set", origin, share)]
    first = enemy[0]
    near = int(view.hostile_count[max(first[0] - NEAR_TARGET_CELLS, 0) : first[0] + NEAR_TARGET_CELLS + 1,
                                  max(first[1] - NEAR_TARGET_CELLS, 0) : first[1] + NEAR_TARGET_CELLS + 1].sum())
    ready = max(ATTACK_READY_FRACTION * int(view.share_size[origin]), ATTACK_HOSTILE_ODDS * near)
    standing = int(view.standing[origin])
    if not view.attack_from[origin] and not view.attacked[first] and standing > 0 and standing >= ready:
        orders.append(("attack.order", origin, first))
    return orders


class Plan:
    """A plan's rules: the cells it claims beside the cells it starts holding, which it keeps claimed."""

    name = None

    def __init__(self, planes):
        self.planes = list(planes)
        self.paths = Paths()

    def claims(self, view):
        raise NotImplementedError

    def wanted(self, view):
        """The cells the plan wants claimed, most urgent first."""
        return unique([*view.home_cells, *self.claims(view)])

    def edits(self, view):
        """Brush actions that claim the first wanted cells not yet claimed."""
        out = []
        for cell in self.wanted(view):
            if inside(cell) and view.reachable[cell] and not view.claimed[cell] and not view.enemy_ground[cell]:
                out.append(cell[0] * SIDE + cell[1])
                if len(out) == EDITS_PER_DECISION:
                    break
        return out

    def orders(self, view):
        """The Stronghold and Attack orders for the enemy cells the plan wants, as `army_orders` gives them."""
        return army_orders(view, self.wanted(view))

    def target(self, view, upkeep_per_minute=DEFENDER_UPKEEP_PER_MINUTE):
        """The Defender Target the plan sets: four Defenders for each cell the swarm claims and holds, at most the
        Defenders whose upkeep is 60 percent of its income capacity, and never fewer than 16. With no upkeep, four for each
        cell stands."""
        wanted = DEFENDERS_PER_HELD_CLAIM * int((view.claimed & view.own_ground).sum())
        if upkeep_per_minute <= 0:
            return wanted
        affordable = math.floor(UPKEEP_SHARE_OF_INCOME_PERCENT * view.capacity * 60 / (100 * upkeep_per_minute))
        return max(min(wanted, affordable), DEFENDER_TARGET_FLOOR)

    def choose(self, raw):
        """The edit lists for `[batch, INPUT_BYTES]` observations, as `worker.play_matches` asks."""
        return [self.edits(decode(row, self.planes)) for row in raw]


class Idle(Plan):
    name = "idle"

    def wanted(self, view):
        return []


class Turtle(Plan):
    """Claims the block of cells around its home."""

    name = "turtle"

    def claims(self, view):
        row, column = view.home
        block = [(row + dr, column + dc) for dr in (-1, 0, 1) for dc in (-1, 0, 1)]
        return sorted(block, key=lambda cell: (abs(cell[0] - row) + abs(cell[1] - column), cell))


class Lance(Plan):
    """Claims a one-cell-wide line toward the enemy home."""

    name = "lance"

    def claims(self, view):
        return self.paths.line(view, [view.home], view.enemy_home) if view.enemy_home else []


class Front(Plan):
    """Claims toward the enemy home three cells wide."""

    name = "front"

    def claims(self, view):
        if not view.enemy_home:
            return []
        out = []
        for row, column in self.paths.line(view, [view.home], view.enemy_home):
            out += [(row + dr, column + dc) for dr in (-1, 0, 1) for dc in (-1, 0, 1)]
        return [cell for cell in unique(out) if inside(cell)]


class Expand(Plan):
    """Claims a line to the nearest neutral deposit, then to the next once it holds the first, and toward the enemy home only once it holds both."""

    name = "expand"

    def claims(self, view):
        deposits = self.paths.nearest(view, [view.home], view.neutral_deposits)[:2]
        out, sources = [], [view.home]
        for deposit in deposits:
            out += self.paths.line(view, [sources[-1]], deposit)
            if not view.own_ground[deposit]:
                return out
            sources.append(deposit)
        if view.enemy_home:
            start = self.paths.nearest(view, [view.enemy_home], sources)
            out += self.paths.line(view, start[:1], view.enemy_home)
        return out


class Cutter(Expand):
    """Plays Expand, and claims each enemy Held Cell beside its live ground that at most two enemy Held Cells share an edge with."""

    name = "cutter"

    def claims(self, view):
        cuts = []
        for row, column in zip(*np.nonzero(view.enemy_ground)):
            cell = (int(row), int(column))
            beside = edge_neighbours(cell)
            if any(view.live_ground[step] for step in beside) and sum(view.enemy_ground[step] for step in beside) <= 2:
                cuts.append(cell)
        return cuts + super().claims(view)


PLANS = {plan.name: plan for plan in (Idle, Turtle, Expand, Lance, Front, Cutter)}
