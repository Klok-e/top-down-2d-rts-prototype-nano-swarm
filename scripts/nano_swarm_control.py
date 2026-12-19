#!/usr/bin/env python3

import argparse
import errno
import json
import math
import os
from pathlib import Path
import select
import sys
import tempfile
import time


MAX_RESPONSE_BYTES = 16 * 1024 * 1024
MAX_STATE_CELL_LIMIT = 10_000


def default_control_path() -> Path:
    runtime_dir = os.environ.get("XDG_RUNTIME_DIR")
    if not runtime_dir:
        raise RuntimeError("XDG_RUNTIME_DIR is not set")
    return Path(runtime_dir) / "nano-swarm" / "control.fifo"


def wait_until(fd: int, event: int, deadline: float) -> None:
    poller = select.poll()
    poller.register(fd, event)
    remaining = deadline - time.monotonic()
    if remaining <= 0 or not poller.poll(remaining * 1000):
        raise TimeoutError("control response did not complete")


def open_request_fifo(path: Path, deadline: float) -> int:
    # The game opens the reading end once it reaches this client's connection request.
    while True:
        try:
            return os.open(path, os.O_WRONLY | os.O_NONBLOCK | os.O_CLOEXEC)
        except OSError as error:
            if error.errno != errno.ENXIO or time.monotonic() >= deadline:
                raise TimeoutError("the game did not accept the connection") from error
            time.sleep(0.01)


def request(control_path: Path, timeout: float, method: str, params: dict | None) -> dict:
    deadline = time.monotonic() + timeout
    request_id = f"{os.getpid()}-{time.time_ns()}"
    payload = {"id": request_id, "method": method}
    if params:
        payload["params"] = params
    line = json.dumps(payload, separators=(",", ":"), allow_nan=False).encode() + b"\n"

    with tempfile.TemporaryDirectory(prefix="nano-swarm-client-") as directory:
        requests = Path(directory) / "requests"
        responses = Path(directory) / "responses"
        os.mkfifo(requests, 0o600)
        os.mkfifo(responses, 0o600)
        connect = json.dumps({"connect": {"requests": str(requests), "responses": str(responses)}}).encode() + b"\n"
        if len(connect) > select.PIPE_BUF:
            raise RuntimeError("client FIFO paths are too long; set TMPDIR to a shorter directory")
        try:
            control = os.open(control_path, os.O_WRONLY | os.O_NONBLOCK | os.O_CLOEXEC)
        except OSError as error:
            if error.errno == errno.ENXIO:
                raise RuntimeError(f"no nano-swarm game is reading {control_path}") from error
            raise
        try:
            # The game drains the control FIFO only between clients, so a burst can fill it.
            while True:
                try:
                    os.write(control, connect)
                    break
                except BlockingIOError:
                    wait_until(control, select.POLLOUT, deadline)
        finally:
            os.close(control)

        # Open the request FIFO before the response FIFO: the game relies on this order.
        request_fd = open_request_fifo(requests, deadline)
        response_fd = os.open(responses, os.O_RDONLY | os.O_NONBLOCK | os.O_CLOEXEC)
        try:
            view = memoryview(line)
            while view:
                wait_until(request_fd, select.POLLOUT, deadline)
                view = view[os.write(request_fd, view):]
            os.close(request_fd)
            request_fd = -1

            response = bytearray()
            while b"\n" not in response:
                wait_until(response_fd, select.POLLIN, deadline)
                chunk = os.read(response_fd, 65536)
                if not chunk:
                    raise RuntimeError("the game closed the connection before returning a response")
                response.extend(chunk)
                if len(response) > MAX_RESPONSE_BYTES:
                    raise RuntimeError("control response exceeds 16 MiB limit")
        finally:
            if request_fd >= 0:
                os.close(request_fd)
            os.close(response_fd)

    line, _, _remainder = response.partition(b"\n")
    decoded = json.loads(line)
    if decoded.get("id") != request_id:
        raise RuntimeError("control response request ID does not match")
    return decoded


def build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(description="Control a running nano-swarm process")
    parser.add_argument("--control", type=Path, help="override the control FIFO path")
    parser.add_argument("--timeout", type=float, default=320.0, help="response timeout in seconds")
    commands = parser.add_subparsers(dest="command", required=True)

    commands.add_parser("hello")
    state = commands.add_parser("state")
    state.add_argument("--cell-offset", type=int, default=0)
    state.add_argument("--cell-limit", type=int, default=MAX_STATE_CELL_LIMIT)
    state.add_argument("--map-revision", type=int)
    state.add_argument(
        "--details", action="store_true",
        help="include bounded read-only execution facts on the first state page",
    )

    commands.add_parser("checksum")
    replay_save = commands.add_parser("replay-save")
    replay_save.add_argument("path", type=Path, nargs="?", help="default: a new file in the game's replay directory")
    commands.add_parser("replay-status")

    perf_hitches = commands.add_parser("perf-hitches")
    perf_hitches.add_argument("--after-id", type=int)

    battle_stats = commands.add_parser("battle-stats")
    battle_stats.add_argument("--after-sample", type=int)
    battle_stats.add_argument("--after-hitch", type=int)
    battle_stats.add_argument("--after-mineral-starvation-onset", type=int)

    button = commands.add_parser("button")
    button.add_argument(
        "button",
        choices=(
            "menu.start",
            "menu.standard",
            "menu.sandbox",
            "menu.ai_battle",
            "menu.save_replay",
            "menu.watch_again",
            "menu.watch_replay",
            *(f"menu.replay.{row}" for row in range(1, 11)),
            "menu.newer_replays",
            "menu.older_replays",
            "menu.back",
            "menu.quit",
            "match.dismiss",
        ),
        metavar="button",
        help="menu.start, menu.watch_replay, menu.replay.1 to menu.replay.10, match.dismiss and others",
    )

    commands.add_parser("menu")
    speed = commands.add_parser("speed")
    speed.add_argument("speed", type=int, nargs="?", help="1, 2, 4, 8 or 16; 0 pauses; left out, only reports")
    commands.add_parser("tuning-get")
    tuning_set = commands.add_parser("tuning-set")
    tuning_set.add_argument("key")
    tuning_set.add_argument("value", type=float)
    tuning_toggle = commands.add_parser("tuning-toggle")
    tuning_toggle.add_argument("--group", help="toggle a group and open the editor")

    for command in ("claim", "release"):
        edit = commands.add_parser(command)
        edit.add_argument("x", type=int)
        edit.add_argument("y", type=int)
        edit.add_argument("--swarm", type=int, required=True, help="the swarm whose claim changes")

    for command in ("stronghold-clear", "attack-cancel"):
        order = commands.add_parser(command)
        order.add_argument("x", type=int, help="the Stronghold's cell, or the attacked cell")
        order.add_argument("y", type=int)
        order.add_argument("--swarm", type=int, required=True)
    stronghold = commands.add_parser("stronghold-set")
    stronghold.add_argument("x", type=int)
    stronghold.add_argument("y", type=int)
    stronghold.add_argument("share", type=int, help="percent of the swarm's Defenders: 5, 10, 20 or 50")
    stronghold.add_argument("--swarm", type=int, required=True)
    for command in ("attack-order", "attack-odds"):
        attack = commands.add_parser(command)
        for name in ("x", "y", "target_x", "target_y"):
            attack.add_argument(name, type=int)
        attack.add_argument("--swarm", type=int, required=True)

    camera = commands.add_parser("camera")
    camera.add_argument("x", type=float)
    camera.add_argument("y", type=float)
    camera.add_argument("zoom", type=float, nargs="?")

    pan = commands.add_parser("pan")
    pan.add_argument("dx", type=float)
    pan.add_argument("dy", type=float)

    wait = commands.add_parser("wait")
    wait.add_argument("--frames", type=int, default=0)
    wait.add_argument("--fixed-ticks", type=int, default=0)

    screenshot = commands.add_parser("screenshot")
    screenshot.add_argument("--name")

    commands.add_parser("shutdown")
    return parser


def command_request(args: argparse.Namespace) -> tuple[str, dict | None]:
    if args.command == "hello":
        return "session.hello", None
    if args.command == "state":
        if args.cell_offset < 0:
            raise ValueError("state cell offset cannot be negative")
        if args.map_revision is not None and args.map_revision < 0:
            raise ValueError("state map revision cannot be negative")
        if args.cell_offset > 0 and args.map_revision is None:
            raise ValueError("state pages after offset zero require --map-revision")
        if not 1 <= args.cell_limit <= MAX_STATE_CELL_LIMIT:
            raise ValueError(
                f"state cell limit must be between 1 and {MAX_STATE_CELL_LIMIT}"
            )
        params = {
            "cell_offset": args.cell_offset,
            "cell_limit": args.cell_limit,
        }
        if args.map_revision is not None:
            params["map_revision"] = args.map_revision
        if args.details:
            params["details"] = True
        return "state.get", params
    if args.command == "checksum":
        return "state.checksum", None
    if args.command == "replay-save":
        return "replay.save", {"path": str(args.path.resolve())} if args.path else None
    if args.command == "replay-status":
        return "replay.status", None
    if args.command == "perf-hitches":
        if args.after_id is None:
            return "perf.hitches", None
        if not 0 <= args.after_id < 2**64:
            raise ValueError("episode ID must be an unsigned 64-bit integer")
        return "perf.hitches", {"after_id": args.after_id}
    if args.command == "battle-stats":
        params = {}
        for name in ("after_sample", "after_hitch", "after_mineral_starvation_onset"):
            value = getattr(args, name)
            if value is None:
                continue
            if not 0 <= value < 2**64:
                raise ValueError(f"{name} must be an unsigned 64-bit integer")
            params[name] = value
        return "battle.stats", params or None
    if args.command == "button":
        return "button.press", {"button": args.button}
    if args.command == "speed":
        return "watch.speed", None if args.speed is None else {"speed": args.speed}
    if args.command == "menu":
        return "menu.toggle", None
    if args.command == "tuning-get":
        return "tuning.get", None
    if args.command == "tuning-set":
        if not math.isfinite(args.value):
            raise ValueError("tuning value must be finite")
        return "tuning.set", {"key": args.key, "value": args.value}
    if args.command == "tuning-toggle":
        return "tuning.toggle", {"group": args.group} if args.group else None
    if args.command in ("claim", "release"):
        return args.command, {"x": args.x, "y": args.y, "swarm": args.swarm}
    if args.command == "stronghold-set":
        return "stronghold.set", {"swarm": args.swarm, "cell": [args.x, args.y], "share": args.share}
    if args.command == "stronghold-clear":
        return "stronghold.clear", {"swarm": args.swarm, "cell": [args.x, args.y]}
    if args.command in ("attack-order", "attack-odds"):
        return args.command.replace("-", "."), {
            "swarm": args.swarm,
            "from": [args.x, args.y],
            "target": [args.target_x, args.target_y],
        }
    if args.command == "attack-cancel":
        return "attack.cancel", {"swarm": args.swarm, "target": [args.x, args.y]}
    if args.command == "camera":
        params = {"x": args.x, "y": args.y}
        if args.zoom is not None:
            params["zoom"] = args.zoom
        return "camera.set", params
    if args.command == "pan":
        return "camera.pan", {"dx": args.dx, "dy": args.dy}
    if args.command == "wait":
        if args.frames < 0 or args.fixed_ticks < 0:
            raise ValueError("wait values cannot be negative")
        if args.frames == 0 and args.fixed_ticks == 0:
            raise ValueError("wait requires --frames or --fixed-ticks greater than zero")
        return "frame.wait", {
            "frames": args.frames,
            "fixed_ticks": args.fixed_ticks,
        }
    if args.command == "screenshot":
        return "screenshot.capture", {"name": args.name} if args.name else None
    if args.command == "shutdown":
        return "process.shutdown", None
    raise ValueError(f"unsupported command: {args.command}")


def main() -> int:
    parser = build_parser()
    args = parser.parse_args()
    try:
        method, params = command_request(args)
        control_path = args.control or default_control_path()
        response = request(control_path, args.timeout, method, params)
    except (OSError, RuntimeError, ValueError, json.JSONDecodeError) as error:
        print(f"error: {error}", file=sys.stderr)
        return 2

    print(json.dumps(response, indent=2, sort_keys=True))
    return 0 if response.get("ok") else 1


if __name__ == "__main__":
    raise SystemExit(main())
