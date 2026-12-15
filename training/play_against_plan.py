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
import time

from opponent_driver import Driver
from plans import PLANS

ROOT = Path(__file__).resolve().parents[1]
# It wins most often in the plan table, keeps its ground and keeps gathering.
DEFAULT_PLAN = "front"


def arguments(argv):
    """The plan and the game's arguments from the command line: the game's follow `--`."""
    own, game = (argv[:argv.index("--")], argv[argv.index("--") + 1:]) if "--" in argv else (argv, [])
    parser = argparse.ArgumentParser(description=__doc__, usage="%(prog)s [plan] [-- game options]")
    parser.add_argument("plan", nargs="?", default=DEFAULT_PLAN, choices=sorted(PLANS),
                        help=f"the plan the Opponent Swarm plays (default: {DEFAULT_PLAN})")
    return parser.parse_args(own).plan, game


def main():
    plan, game_args = arguments(sys.argv[1:])
    runtime = os.environ.get("XDG_RUNTIME_DIR")
    if not runtime:
        raise SystemExit("XDG_RUNTIME_DIR is not set")
    control = Path(runtime) / "nano-swarm" / "control.fifo"
    game = subprocess.Popen(["cargo", "run", "--", "--scenario", "standard", "--outside-opponent", *game_args],
                            cwd=ROOT)
    driver = Driver(control, plan, swarm=1, log=lambda line: print(f"[{plan}] {line}", flush=True))
    try:
        # The driver ends whenever no game reads the control FIFO, as before this game has started.
        while game.poll() is None:
            driver.run()
            time.sleep(0.5)
    except KeyboardInterrupt:
        game.terminate()
    sys.exit(game.wait())


if __name__ == "__main__":
    main()
