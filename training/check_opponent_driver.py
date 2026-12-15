"""Checks that a plan driving the Opponent Swarm over agent control sees and does what it does in the plan table.

Starts a headless Standard match with `--outside-opponent`, reads the Opponent Swarm's observation through
agent control, and plays the same match, Standard layout and seed, in a match worker without edits up to the
same decision. Both observations must give every plan the same `View` and the same edits, and the board the
game serves must place the swarm's ground on the cells agent control reports it holds.
"""

import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import time

import numpy as np

from opponent_driver import edits_for, nano_swarm_control, served
from plans import PLANS, decode
from worker import ROOT, Match, Pool

SEED = 0
OPPONENT = 1
TIMEOUT = 30.0
# Ticks to let the match run without edits before comparing; about the time the first Filaments grow.
LATER_TICKS = 1800


def request(control, method, params=None, timeout=TIMEOUT):
    response = nano_swarm_control.request(control, timeout, method, params)
    assert response["ok"], response
    return response["result"]


def from_the_game(directory):
    """The Opponent Swarm's first served observation, and its Held Cells as agent control reports them."""
    env = dict(os.environ, XDG_RUNTIME_DIR=str(directory), XDG_CONFIG_HOME=str(directory / "config"))
    log = (directory / "game.log").open("w")
    game = subprocess.Popen(["cargo", "run", "--", "--headless", "--unbounded", "--scenario", "standard", "--seed", str(SEED),
                             "--outside-opponent"], cwd=ROOT, env=env, stdout=log, stderr=subprocess.STDOUT)
    control = directory / "nano-swarm" / "control.fifo"
    try:
        deadline = time.monotonic() + 1800
        while True:
            assert game.poll() is None and time.monotonic() < deadline, f"the game did not start; see {log.name}"
            if control.exists():
                try:
                    response = nano_swarm_control.request(control, TIMEOUT, "observation.get", {"swarm": OPPONENT})
                    if response["ok"]:
                        break
                except (OSError, RuntimeError, TimeoutError):
                    pass
            time.sleep(0.2)
        # Later decisions show ground the swarm has grown, which both matches must still agree on.
        request(control, "frame.wait", {"fixed_ticks": LATER_TICKS}, timeout=320)
        response = nano_swarm_control.request(control, TIMEOUT, "observation.get", {"swarm": OPPONENT})
        assert response["ok"], response
        state = request(control, "state.get")
        swarm = next(swarm for swarm in state["swarms"] if swarm["id"] == OPPONENT)
        # Held ground changes only as Filaments grow; the observation must still show it as served.
        held = {tuple(cell) for cell in swarm["ground"]["held_cells"]}
        request(control, "process.shutdown")
        game.wait(60)
        return response["result"], held
    finally:
        if game.poll() is None:
            game.kill()
            game.wait()


def from_the_worker(tick):
    """The Opponent Swarm's observation at decision `tick` of the same match in a match worker, and the worker's planes."""
    with Pool(1) as pool:
        worker = pool.workers[0]
        worker.start(Match(0, SEED, tick + 1))
        found = None
        while True:
            for _, (kind, *rest) in pool.poll():
                if kind == "end":
                    assert found is not None, f"the worker made no decision at tick {tick}"
                    return found, pool.hello["planes"]
                decision_tick, seats = rest
                for seat in seats:
                    if seat.swarm == OPPONENT and decision_tick == tick:
                        found = seat.input.copy()
                worker.reply([[] for _ in seats])


def same_view(a, b):
    for field in a.__dataclass_fields__:
        left, right = getattr(a, field), getattr(b, field)
        same = np.array_equal(left, right) if isinstance(left, np.ndarray) else left == right
        assert same, f"the views differ in {field}"


def main():
    (ROOT / ".tmp").mkdir(exist_ok=True)
    directory = Path(tempfile.mkdtemp(prefix="opponent-driver-check.", dir=ROOT / ".tmp"))
    try:
        result, held = from_the_game(directory)
    except BaseException:
        print(f"game log: {directory / 'game.log'}")
        raise
    shutil.rmtree(directory)
    raw, planes, board = served(result)
    worker_raw, worker_planes = from_the_worker(result["tick"])
    view = decode(raw, planes)
    same_view(view, decode(worker_raw, worker_planes))
    ground = {board.cell(int(row) * view.own_ground.shape[1] + int(column))
              for row, column in zip(*np.nonzero(view.own_ground))}
    assert ground == held, (ground, held)
    for name, plan in PLANS.items():
        game_edits = edits_for(plan(planes), raw, planes, board)
        assert game_edits == edits_for(plan(worker_planes), worker_raw, worker_planes, board), name
    print(f"opponent driver check passed at tick {result['tick']} with {len(held)} Held Cells: {sorted(held)}")


if __name__ == "__main__":
    main()
