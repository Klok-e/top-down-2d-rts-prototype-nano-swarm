"""Play a Standard match against a scripted plan of the plan table.

Starts the game in Standard with its Opponent Swarm left to an outside driver, and plays the named
plan for that swarm beside it until the game closes. Matches started again from the menu are
played too. Arguments after `--` go to the game, for example `-- --headless`.
"""

import argparse
import os
from pathlib import Path
import subprocess
import sys

from opponent_driver import Driver
from plans import PLANS

ROOT = Path(__file__).resolve().parents[1]
# It wins most often in the plan table, keeps its ground and keeps gathering.
DEFAULT_PLAN = "front"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("plan", nargs="?", default=DEFAULT_PLAN, choices=sorted(PLANS),
                        help=f"the plan the Opponent Swarm plays (default: {DEFAULT_PLAN})")
    parser.add_argument("game", nargs=argparse.REMAINDER, help="arguments for the game, after --")
    args = parser.parse_args()
    game_args = args.game[1:] if args.game[:1] == ["--"] else args.game
    runtime = os.environ.get("XDG_RUNTIME_DIR")
    if not runtime:
        raise SystemExit("XDG_RUNTIME_DIR is not set")
    control = Path(runtime) / "nano-swarm" / "control.fifo"
    game = subprocess.Popen(["cargo", "run", "--", "--scenario", "standard", "--outside-opponent", *game_args],
                            cwd=ROOT)
    driver = Driver(control, args.plan, swarm=1, log=lambda line: print(f"[{args.plan}] {line}", flush=True))
    try:
        driver.run(alive=lambda: game.poll() is None)
    except KeyboardInterrupt:
        game.terminate()
    sys.exit(game.wait())


if __name__ == "__main__":
    main()
