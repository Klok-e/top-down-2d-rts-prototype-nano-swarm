"""Plays one scripted plan for a swarm of a running game, over agent control.

The game must leave that swarm to an outside driver, as `--outside-opponent` does for a Standard
match's Opponent Swarm. Each time the swarm decides, the driver reads the observation a trained
model would read, lets the plan choose its edits from it as in the plan table, and paints them for
the swarm: one decision every 30 simulated ticks, at most four edits each. It plays every match
the game starts, and ends when the game closes.
"""

import argparse
from dataclasses import dataclass
import errno
from pathlib import Path
import sys
import time

import numpy as np

from plans import CELLS, PLANS, SIDE, decode

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "scripts"))
import nano_swarm_control  # noqa: E402

INTENTS = ("gather", "build", "defend", "corridor")
# Ticks to wait for the next decision when none is new, and after acting on one.
POLL_TICKS, AFTER_DECISION_TICKS = 5, 20
REQUEST_TIMEOUT = 60.0


class GameClosed(Exception):
    """No game reads the control FIFO: it is missing, or nobody holds it open."""


class GameBusy(Exception):
    """The game did not answer in time, as while it serves another client in its single slot."""


@dataclass(frozen=True)
class Board:
    """Maps the observation's board indices to Intent Grid cells, as `observation.get` describes them."""

    first_cell: tuple
    step: int
    side: int = SIDE

    def cell(self, index):
        row, column = divmod(index, self.side)
        return (self.first_cell[0] + self.step * column, self.first_cell[1] + self.step * row)


@dataclass(frozen=True)
class Edit:
    action: str
    intent: str
    cell: tuple


def edits_for(plan, raw, planes, board):
    """The paint and erase edits `plan` makes for one observation, as Intent Grid cells."""
    view = decode(raw, planes)
    out = []
    for action in plan.edits(view):
        kind, index = divmod(action, CELLS)
        painted = view.paint[kind][divmod(index, SIDE)]
        out.append(Edit("erase" if painted else "paint", INTENTS[kind], board.cell(index)))
    return out


def served(result):
    """The raw observation, its plane names and its board from an `observation.get` result."""
    raw = np.frombuffer(bytes.fromhex(result["input"]), np.uint8)
    board = Board(tuple(result["board"]["first_cell"]), result["board"]["step"], result["board"]["side"])
    return raw, list(result["planes"]), board


class Driver:
    def __init__(self, control, plan_name, swarm, log=print, timeout=REQUEST_TIMEOUT):
        self.control, self.plan_name, self.swarm, self.log = control, plan_name, swarm, log
        self.timeout = timeout
        self.plan = None
        self.session = self.tick = None

    def request(self, method, params=None):
        try:
            return nano_swarm_control.request(self.control, self.timeout, method, params)
        except TimeoutError as error:
            raise GameBusy(str(error)) from error
        except OSError as error:
            raise GameClosed(str(error)) from error
        except RuntimeError as error:
            if isinstance(error.__cause__, OSError) and error.__cause__.errno == errno.ENXIO:
                raise GameClosed(str(error)) from error
            # The game closed this connection, perhaps as it exited; the next request tells.
            raise GameBusy(str(error)) from error

    def wait(self, ticks):
        self.request("frame.wait", {"frames": 1, "fixed_ticks": ticks})

    def step(self):
        """Act on the swarm's latest decision if it is new, then wait for the next one."""
        response = self.request("observation.get", {"swarm": self.swarm})
        if not response["ok"]:
            # Before the swarm's first decision, or while another scenario or the menu is up.
            self.wait(POLL_TICKS)
            return
        result = response["result"]
        if result["session"] != self.session:
            self.session, self.tick = result["session"], None
            self.plan = PLANS[self.plan_name](result["planes"])
            self.log(f"session {self.session}: playing {self.plan_name} for swarm {self.swarm}")
        if result["tick"] == self.tick:
            self.wait(POLL_TICKS)
            return
        self.tick = result["tick"]
        raw, planes, board = served(result)
        for edit in edits_for(self.plan, raw, planes, board):
            params = {"action": edit.action, "intent": edit.intent, "x": edit.cell[0], "y": edit.cell[1],
                      "swarm": self.swarm}
            response = self.request("map.apply", params)
            if not response["ok"]:
                self.log(f"tick {self.tick}: {edit} refused: {response['error']['code']}")
        self.wait(AFTER_DECISION_TICKS)

    def run(self):
        """Play until no game reads the control FIFO, waiting while the game serves another client."""
        while True:
            try:
                self.step()
            except GameClosed:
                return
            except GameBusy:
                time.sleep(0.2)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("plan", choices=sorted(PLANS))
    parser.add_argument("--control", type=Path, help="control FIFO; the game's standard path by default")
    parser.add_argument("--swarm", type=int, default=1, help="the swarm to play; Standard's Opponent Swarm is 1")
    args = parser.parse_args()
    control = args.control or nano_swarm_control.default_control_path()
    Driver(control, args.plan, args.swarm, log=lambda line: print(line, flush=True)).run()


if __name__ == "__main__":
    main()
