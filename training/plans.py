"""Scripted plans: plain paint rules that play in place of a trained brain.

A plan reads the observation a trained model reads and answers with the same
paint and erase edits a player has. `decode` turns an observation into a
`View`; the plan rules read only the `View`, so a change to what the
observation shows changes `decode` alone.
"""

from dataclasses import dataclass
import heapq

import numpy as np

SIDE = 29
CELLS = SIDE * SIDE
GATHER, BUILD, DEFEND = 0, 1, 2
EDIT_PLANES = ("OwnGather", "OwnBuild", "OwnDefend", "OwnCorridor")
OWN_STRUCTURES = ("OwnFacility", "OwnSource", "OwnSink", "OwnCharger", "OwnStation", "OwnLine")
HOSTILE_STRUCTURES = ("HostileFacility", "HostileSource", "HostileSink", "HostileCharger", "HostileStation", "HostileLine")
# A player paints at a finite pace; the paced scripted controller made four edits per decision.
EDITS_PER_DECISION = 4
EDGES = ((-1, 0), (0, -1), (0, 1), (1, 0))


@dataclass
class View:
    """What a plan knows of the board, in the acting swarm's board coordinates `(row, column)`."""

    reachable: np.ndarray  # bool [SIDE, SIDE]: cells the write rules let the swarm paint
    open_ground: np.ndarray  # float [SIDE, SIDE]: share of each cell free of rock
    paint: np.ndarray  # bool [kind, SIDE, SIDE]: the swarm's own paint, kinds in `EDIT_PLANES` order
    own_ground: np.ndarray  # bool [SIDE, SIDE]
    enemy_ground: np.ndarray  # bool [SIDE, SIDE]
    home: tuple
    home_cells: tuple  # cells that start with the swarm's Build paint
    enemy_home: tuple | None
    deposits: tuple  # cells of Resource Deposits with minerals left
    neutral_deposits: tuple  # the deposits no swarm has exclusive rights to


def decode(raw, planes):
    """The `View` of one observation, with today's rules: ground is where a swarm's built structures show."""
    plane = lambda name: raw[planes.index(name) * CELLS : (planes.index(name) + 1) * CELLS].reshape(SIDE, SIDE)
    shows = lambda names: np.any([plane(name) > 0 for name in names], axis=0)
    cell = lambda name: next(iter(zip(*np.nonzero(plane(name)))), None)
    home = tuple(map(int, cell("OwnHome")))
    exclusive = (plane("OwnDeposit") > 0) | (plane("HostileDeposit") > 0)
    deposit = plane("Deposit") > 0
    enemy_home = cell("HostileHome")
    return View(
        reachable=plane("Reachable") > 0,
        open_ground=plane("OpenGround") / 255,
        paint=np.stack([plane(name) > 0 for name in EDIT_PLANES]),
        own_ground=shows(OWN_STRUCTURES),
        enemy_ground=shows(HOSTILE_STRUCTURES),
        home=home,
        # Every layout starts the swarm's Build paint on its home cell and the next cell toward the enemy's row.
        home_cells=(home, (home[0] + 1, home[1])),
        enemy_home=None if enemy_home is None else tuple(map(int, enemy_home)),
        deposits=tuple(sorted(map(lambda c: tuple(map(int, c)), zip(*np.nonzero(deposit))))),
        neutral_deposits=tuple(sorted(map(lambda c: tuple(map(int, c)), zip(*np.nonzero(deposit & ~exclusive))))),
    )


def inside(cell):
    return 0 <= cell[0] < SIDE and 0 <= cell[1] < SIDE


def edge_neighbours(cell):
    return [(cell[0] + dr, cell[1] + dc) for dr, dc in EDGES if inside((cell[0] + dr, cell[1] + dc))]


class Paths:
    """Cheapest four-connected paths over paintable cells, remembered per board."""

    def __init__(self):
        self.memo = {}

    def costs(self, view, sources):
        """Path cost from the nearest of `sources` to every paintable cell, and each cell's predecessor."""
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


class Plan:
    """A plan's rules: the cells it claims. Every plan but Idle also gathers on the deposits it claims and builds at home."""

    name = None

    def __init__(self, planes):
        self.planes = list(planes)
        self.paths = Paths()

    def claims(self, view):
        raise NotImplementedError

    def wanted(self, view):
        """The `(kind, cell)` paint the plan wants, most urgent first."""
        claims = unique(self.claims(view))
        deposits = set(view.deposits)
        out = [(BUILD, cell) for cell in view.home_cells]
        for cell in claims:
            out.append((DEFEND, cell))
            if cell in deposits:
                out.append((GATHER, cell))
        return out

    def edits(self, view):
        """Brush actions that paint the first wanted cells not yet painted."""
        out = []
        for kind, cell in unique(self.wanted(view)):
            if inside(cell) and view.reachable[cell] and not view.paint[kind][cell]:
                out.append(kind * CELLS + cell[0] * SIDE + cell[1])
                if len(out) == EDITS_PER_DECISION:
                    break
        return out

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
    """Claims a line to the nearest neutral deposit, then to the next, and toward the enemy home only once it holds both."""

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
    """Plays Expand, and claims each enemy cell beside its ground that at most two enemy cells border."""

    name = "cutter"

    def claims(self, view):
        cuts = []
        for row, column in zip(*np.nonzero(view.enemy_ground)):
            cell = (int(row), int(column))
            beside = edge_neighbours(cell)
            if any(view.own_ground[step] for step in beside) and sum(view.enemy_ground[step] for step in beside) <= 2:
                cuts.append(cell)
        return cuts + super().claims(view)


PLANS = {plan.name: plan for plan in (Idle, Turtle, Expand, Lance, Front, Cutter)}
