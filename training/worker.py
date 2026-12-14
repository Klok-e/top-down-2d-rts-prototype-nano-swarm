"""Plays matches in headless Rust worker processes over binary frames."""

from collections import defaultdict
import fcntl
import hashlib
import json
import os
from pathlib import Path
import selectors
import shutil
import struct
import subprocess
from dataclasses import dataclass

import numpy as np

ROOT = Path(__file__).resolve().parents[1]
WORK = ROOT / "training/.work"
LAYOUTS = ("standard", "flanks")
F_SETPIPE_SZ = 1031


def install_worker():
    """Build the worker and pin the executable so later builds cannot disturb a run.

    `POLICY_WORKER` names an already pinned executable to use instead.
    """
    if pinned := os.environ.get("POLICY_WORKER"):
        return Path(pinned)
    target = ROOT / "target/policy-worker"
    subprocess.run(
        ["cargo", "build", "--profile", "worker", "--no-default-features", "--bin", "policy-worker", "--target-dir", str(target)],
        cwd=ROOT,
        env=dict(os.environ, RUSTFLAGS="-C target-cpu=native"),
        check=True,
    )
    built = target / "worker/policy-worker"
    digest = hashlib.sha256(built.read_bytes()).hexdigest()[:16]
    pinned = WORK / "bin" / f"policy-worker-{digest}"
    if not pinned.exists():
        pinned.parent.mkdir(parents=True, exist_ok=True)
        partial = pinned.with_suffix(".partial")
        shutil.copy2(built, partial)
        partial.rename(pinned)
    return pinned


@dataclass
class Match:
    layout: int
    seed: int
    max_ticks: int

    def frame(self):
        return struct.pack("<BQI", self.layout, self.seed, self.max_ticks)


@dataclass
class Seat:
    swarm: int
    input: np.ndarray


class Worker:
    def __init__(self, binary, tuning=None, niceness=10):
        command = ["nice", "-n", str(niceness), str(binary)]
        if tuning:
            command += ["--tuning-file", str(tuning)]
        self.process = subprocess.Popen(command, cwd=ROOT, stdin=subprocess.PIPE, stdout=subprocess.PIPE)
        for pipe in (self.process.stdin, self.process.stdout):
            try:
                fcntl.fcntl(pipe, F_SETPIPE_SZ, 1 << 20)
            except OSError:
                pass
        os.set_blocking(self.process.stdout.fileno(), False)
        self.buffer = bytearray()
        self.match = None
        self.hello = None

    def send(self, payload):
        data = struct.pack("<I", len(payload)) + payload
        self.process.stdin.write(data)
        self.process.stdin.flush()

    def start(self, match, context=None):
        self.match, self.context = match, context
        self.send(match.frame())

    def reply(self, choices):
        """Send edits for each seat of the last decision, in order."""
        self.send(b"".join(struct.pack(f"<H{len(c)}H", len(c), *c) for c in choices))

    def frames(self):
        """Read what is available and yield complete frames."""
        while True:
            try:
                chunk = os.read(self.process.stdout.fileno(), 1 << 20)
            except BlockingIOError:
                break
            if not chunk:
                raise RuntimeError(f"worker exited with status {self.process.wait()}")
            self.buffer += chunk
            if len(chunk) < 1 << 16:
                break
        while len(self.buffer) >= 4:
            (length,) = struct.unpack_from("<I", self.buffer)
            if len(self.buffer) < 4 + length:
                return
            frame = bytes(self.buffer[4 : 4 + length])
            del self.buffer[: 4 + length]
            yield frame

    def parse(self, frame, input_bytes):
        """A frame as ("end", result) or ("decision", tick, seats)."""
        if frame[0] == 2:
            return "end", json.loads(frame[1:])
        tick, count = struct.unpack_from("<IB", frame, 1)
        offset, seats = 6, []
        for _ in range(count):
            input_ = np.frombuffer(frame, np.uint8, input_bytes, offset + 1)
            seats.append(Seat(frame[offset], input_))
            offset += 1 + input_bytes
        return "decision", tick, seats

    def stop(self):
        self.process.kill()
        self.process.wait()


class Pool:
    """Runs a queue of matches across workers, calling back on every frame."""

    def __init__(self, count, tuning=None, binary=None, niceness=10):
        binary = binary or install_worker()
        self.selector = selectors.DefaultSelector()
        self.workers = [Worker(binary, tuning, niceness) for _ in range(count)]
        for worker in self.workers:
            self.selector.register(worker.process.stdout, selectors.EVENT_READ, worker)
            while worker.hello is None:
                self.selector.select()
                for frame in worker.frames():
                    worker.hello = json.loads(frame)
        self.hello = self.workers[0].hello

    def poll(self, timeout=None):
        """Wait for frames and return them as (worker, parsed frame)."""
        out = []
        for key, _ in self.selector.select(timeout):
            worker = key.data
            for frame in worker.frames():
                out.append((worker, worker.parse(frame, self.hello["input_bytes"])))
        return out

    def stop(self):
        for worker in self.workers:
            worker.stop()

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.stop()


def play_matches(pool, brains, matches, on_result):
    """Play `(match, names)` pairs; `names` gives each seat's brain.

    A brain's `choose` maps a batch of observations to one list of edits each.
    Each result's swarms gain `sent`, the edits their brain chose, which the
    worker's `edits` count only once the write rules accept them.
    """
    queue = list(reversed(matches))
    remaining = len(queue)

    def start(worker):
        worker.sent = defaultdict(int)
        if queue:
            worker.start(*queue.pop())

    for worker in pool.workers:
        start(worker)
    waiting = []
    while remaining:
        for worker, (kind, *rest) in pool.poll():
            if kind == "end":
                remaining -= 1
                result = rest[0]
                for swarm, entry in enumerate(result["swarms"]):
                    entry["sent"] = worker.sent[swarm]
                on_result(worker.match, worker.context, result)
                start(worker)
            else:
                waiting.append((worker, rest[1]))
        groups = defaultdict(list)
        for entry, (worker, seats) in enumerate(waiting):
            for slot, seat in enumerate(seats):
                groups[worker.context[seat.swarm]].append((entry, slot, seat))
        replies = [[None] * len(seats) for _, seats in waiting]
        for name, group in groups.items():
            chosen = brains[name].choose(np.stack([seat.input for *_, seat in group]))
            for (entry, slot, seat), edits in zip(group, chosen):
                replies[entry][slot] = edits
                waiting[entry][0].sent[seat.swarm] += len(edits)
        for (worker, _), reply in zip(waiting, replies):
            worker.reply(reply)
        waiting = []
