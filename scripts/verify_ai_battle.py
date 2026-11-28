#!/usr/bin/env python3
"""Verify an actual offscreen AI Battle process through battle.stats and retain its artifacts."""

import argparse
import fcntl
import json
from pathlib import Path
import shutil
import signal
import subprocess
import sys
import tempfile
import time

from offscreen_launcher import ROOT, cargo_launch


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--artifacts", type=Path, required=True)
    args = parser.parse_args()
    artifacts = args.artifacts.resolve()
    artifacts.mkdir(parents=True, exist_ok=False)
    client = ROOT / "scripts/nano_swarm_control.py"
    with cargo_launch() as (binary, env), tempfile.TemporaryDirectory(prefix="nsb-", dir="/tmp") as runtime:
        env.update(XDG_RUNTIME_DIR=runtime, XDG_CONFIG_HOME=str(artifacts / "config"))
        socket = Path(runtime) / "nano-swarm/control.sock"
        with (artifacts / "process.log").open("w") as log:
            process = subprocess.Popen([
                str(binary), "--headless", "--scenario", "ai-battle",
                "--seed", "42",
                "--width", "1280", "--height", "720",
            ], cwd=ROOT, env=env, stdout=log, stderr=subprocess.STDOUT)
            try:
                deadline = time.monotonic() + 120
                while not socket.exists():
                    if process.poll() is not None:
                        raise RuntimeError(f"process exited during startup: {process.returncode}; see process.log")
                    if time.monotonic() >= deadline:
                        raise TimeoutError("verification startup watchdog expired")
                    time.sleep(0.05)

                def command(name, *arguments, success=True):
                    result = subprocess.run([
                        sys.executable, str(client), "--socket", str(socket), "--timeout", "320", name, *arguments,
                    ], env=env, capture_output=True, text=True, timeout=330)
                    # The client reports protocol errors on stderr with a nonzero status.
                    response = json.loads(result.stdout or result.stderr)
                    if response["ok"] != success:
                        raise AssertionError(response)
                    (artifacts / f"{name}.json").write_text(json.dumps(response, indent=2) + "\n")
                    return response

                command("hello")
                command("wait", "--fixed-ticks", "120")
                state = command("state")
                assert state["result"]["scenario"]["current"] == "ai_battle", state
                command("paint", "defend", "2", "0", success=False)
                command("camera", "6400", "6400", "20")
                capture = command("screenshot", "--name", "ai-battle")
                shutil.copy2(capture["result"]["path"], artifacts / "ai-battle.png")
                stats = command("battle-stats")["result"]
                summary = stats["summary"]
                assert summary["status"] == "in_progress", summary
                assert summary["seed"] == 42, summary
                assert summary["outcome"] is None, summary
                samples = stats["samples"]
                assert len(samples) >= 2, samples
                assert samples[-1]["swarms"][0]["simulation_seconds"] >= 2.0, samples[-1]
                process.send_signal(signal.SIGINT)
                assert process.wait(timeout=120) == 130, "Ctrl+C must use its conventional exit status"
                assert not (artifacts / "runs").exists(), "AI Battle writes no result files"
                assert not socket.exists(), "graceful exit must remove the control socket"
                with socket.with_name("control.sock.lock").open("rb") as lock:
                    fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
                print(json.dumps({"sample_rows": len(samples), "screenshot": str(artifacts / "ai-battle.png")}, indent=2))
            finally:
                if process.poll() is None:
                    process.send_signal(signal.SIGINT)
                    try:
                        process.wait(timeout=30)
                    except subprocess.TimeoutExpired:
                        process.kill()
                        process.wait()


if __name__ == "__main__":
    main()
