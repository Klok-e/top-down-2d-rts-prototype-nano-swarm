"""Resolve an offscreen verifier executable and its runtime library paths through Cargo."""

from contextlib import contextmanager
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile


ROOT = Path(__file__).resolve().parents[1]
GAME = "top-down-2d-rts-prototype-nano-swarm"
LIBRARY_PATHS = ("LD_LIBRARY_PATH", "DYLD_FALLBACK_LIBRARY_PATH")
PIN_DIRECTORY = "NANO_SWARM_OFFSCREEN_PIN_DIRECTORY"


def cargo_output(*args, env=None):
    return subprocess.check_output(["cargo", *args], cwd=ROOT, env=env, text=True)


def native_target_args(host, kind, name, profile):
    metadata = json.loads(cargo_output("metadata", "--format-version", "1", "--no-deps"))
    target_dir = Path(metadata["target_directory"])
    # Cargo reports the effective target in the artifact layout, including settings loaded
    # from the environment or Cargo config. Check it with a build that cannot run the game.
    messages = cargo_output("build", "--profile", profile, f"--{kind}", name, "--message-format=json-render-diagnostics")
    artifacts = [
        Path(message["executable"])
        for line in messages.splitlines()
        if (message := json.loads(line))["reason"] == "compiler-artifact"
        and message["executable"]
        and message["target"]["name"] == name
        and kind in message["target"]["kind"]
    ]
    profile_dir = "debug" if profile == "dev" else profile
    relative = Path("examples", name) if kind == "example" else Path(name)
    if artifacts == [target_dir / profile_dir / relative]:
        return []
    if artifacts == [target_dir / host / profile_dir / relative]:
        return ["--target", host]
    raise RuntimeError(f"Offscreen verification needs a single native Cargo target ({host}); built {artifacts}")


@contextmanager
def cargo_launch(*, example=None, profile="dev"):
    kind, name = ("example", example) if example else ("bin", GAME)
    host = next(
        (line.removeprefix("host: ") for line in cargo_output("-vV").splitlines() if line.startswith("host: ")),
        None,
    )
    if not host:
        raise RuntimeError("Cargo did not report its native host target")
    target_args = native_target_args(host, kind, name, profile)
    runner_key = f"CARGO_TARGET_{host.upper().replace('-', '_')}_RUNNER"
    scratch = ROOT / ".tmp"
    scratch.mkdir(exist_ok=True)
    env = dict(os.environ, BEVY_ASSET_ROOT=str(ROOT))
    env.pop("DISPLAY", None)
    env.pop("WAYLAND_DISPLAY", None)
    with tempfile.TemporaryDirectory(prefix="offscreen-launch.", dir=scratch) as pin_dir:
        cargo_env = dict(env)
        cargo_env.pop("XDG_RUNTIME_DIR", None)
        cargo_env[PIN_DIRECTORY] = pin_dir
        # Cargo splits runner environment values on whitespace.
        python = "python3" if any(character.isspace() for character in sys.executable) else sys.executable
        cargo_env[runner_key] = f"{python} scripts/offscreen_launcher.py"
        result = cargo_output("run", "--profile", profile, f"--{kind}", name, *target_args, "--", "--headless", env=cargo_env)
        try:
            executable, library_paths = json.loads(result)
        except ValueError as error:
            raise RuntimeError("Cargo did not report an executable from the offscreen capture runner") from error
        executable = Path(executable)
        if executable.parent != Path(pin_dir) or not executable.is_file():
            raise RuntimeError("Cargo did not pin the offscreen verifier executable")
        for key, value in library_paths.items():
            if value is None:
                env.pop(key, None)
            else:
                env[key] = value
        yield executable, env


def capture_launch(executable):
    executable = Path(executable).resolve()
    pinned = Path(os.environ[PIN_DIRECTORY]) / executable.name
    # Cargo can replace an executable at its public target path on the next build.
    try:
        os.link(executable, pinned)
    except OSError:
        shutil.copy2(executable, pinned)
    print(json.dumps([str(pinned), {name: os.environ.get(name) for name in LIBRARY_PATHS}]))


if __name__ == "__main__":
    capture_launch(sys.argv[1])
