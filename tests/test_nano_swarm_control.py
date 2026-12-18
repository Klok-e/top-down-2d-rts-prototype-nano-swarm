import errno
import json
import os
from pathlib import Path
import select
import subprocess
import sys
import tempfile
import time
import unittest
from concurrent.futures import ThreadPoolExecutor


SCRIPT = Path(__file__).parents[1] / "scripts" / "nano_swarm_control.py"
sys.path.insert(0, str(SCRIPT.parent))
import nano_swarm_control  # noqa: E402


class ClaimCommandTests(unittest.TestCase):
    def request(self, *argv):
        args = nano_swarm_control.build_parser().parse_args(argv)
        return nano_swarm_control.command_request(args)

    def test_army_orders_name_their_swarm_and_cells(self):
        self.assertEqual(
            self.request("stronghold-set", "3", "4", "20", "--swarm", "1"),
            ("stronghold.set", {"swarm": 1, "cell": [3, 4], "share": 20}),
        )
        self.assertEqual(
            self.request("stronghold-clear", "3", "4", "--swarm", "1"),
            ("stronghold.clear", {"swarm": 1, "cell": [3, 4]}),
        )
        self.assertEqual(
            self.request("attack-order", "3", "4", "5", "4", "--swarm", "0"),
            ("attack.order", {"swarm": 0, "from": [3, 4], "target": [5, 4]}),
        )
        self.assertEqual(
            self.request("attack-odds", "3", "4", "5", "4", "--swarm", "0"),
            ("attack.odds", {"swarm": 0, "from": [3, 4], "target": [5, 4]}),
        )
        self.assertEqual(
            self.request("attack-cancel", "5", "4", "--swarm", "0"),
            ("attack.cancel", {"swarm": 0, "target": [5, 4]}),
        )

    def test_claim_and_release_name_their_swarm(self):
        self.assertEqual(self.request("claim", "2", "-3", "--swarm", "1"), ("claim", {"x": 2, "y": -3, "swarm": 1}))
        self.assertEqual(self.request("release", "2", "-3", "--swarm", "0"), ("release", {"x": 2, "y": -3, "swarm": 0}))

    def test_an_edit_without_a_swarm_is_refused(self):
        with self.assertRaises(SystemExit):
            self.request("claim", "2", "-3")

    def test_the_layer_commands_are_gone(self):
        for argv in (("select", "defend"), ("paint", "defend", "0", "0"), ("erase", "defend", "0", "0")):
            with self.assertRaises(SystemExit):
                self.request(*argv)


class ControlClientTests(unittest.TestCase):
    def exchange(self, *command):
        with tempfile.TemporaryDirectory(prefix="ns-client-") as directory:
            path = Path(directory) / "control.fifo"
            os.mkfifo(path, 0o600)
            control = os.open(path, os.O_RDONLY | os.O_NONBLOCK)

            def exchange():
                # Serve one connection the way the game does: read a connection request, open
                # the client's request FIFO for reading, then its response FIFO for writing.
                with os.fdopen(control, "rb") as incoming:
                    select.select([incoming], [], [], 3)
                    connect = json.loads(incoming.readline())["connect"]
                with open(connect["requests"], "rb") as requests:
                    while True:
                        try:
                            responses = os.open(connect["responses"], os.O_WRONLY | os.O_NONBLOCK)
                            break
                        except OSError as error:
                            if error.errno != errno.ENXIO:
                                raise
                            time.sleep(0.01)
                    request = json.loads(requests.readline())
                response = {"id": request["id"], "ok": True, "result": {}}
                os.write(responses, json.dumps(response).encode() + b"\n")
                os.close(responses)
                return request

            with ThreadPoolExecutor(max_workers=1) as executor:
                received = executor.submit(exchange)
                process = subprocess.run(
                    [sys.executable, str(SCRIPT), "--control", str(path),
                     "--timeout", "3", *command],
                    capture_output=True, text=True, timeout=5,
                )
                self.assertEqual(process.returncode, 0, process.stderr)
                self.assertTrue(json.loads(process.stdout)["ok"])
                return received.result(timeout=3)

    def test_missing_game_is_reported(self):
        with tempfile.TemporaryDirectory(prefix="ns-client-") as directory:
            path = Path(directory) / "control.fifo"
            os.mkfifo(path, 0o600)
            process = subprocess.run(
                [sys.executable, str(SCRIPT), "--control", str(path), "--timeout", "3", "hello"],
                capture_output=True, text=True, timeout=5,
            )
        self.assertEqual(process.returncode, 2)
        self.assertIn("no nano-swarm game is reading", process.stderr)

    def test_client_waits_while_the_control_fifo_is_full(self):
        with tempfile.TemporaryDirectory(prefix="ns-client-") as directory:
            path = Path(directory) / "control.fifo"
            os.mkfifo(path, 0o600)
            control = os.open(path, os.O_RDONLY | os.O_NONBLOCK)
            filler = os.open(path, os.O_WRONLY | os.O_NONBLOCK)
            try:
                while True:
                    os.write(filler, b"x" * 4096)
            except BlockingIOError:
                pass
            process = subprocess.Popen(
                [sys.executable, str(SCRIPT), "--control", str(path), "--timeout", "3", "hello"],
                stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True,
            )
            time.sleep(0.5)
            self.assertIsNone(process.poll(), "the client must wait for room in the control FIFO")
            while True:
                try:
                    chunk = os.read(control, 65536)
                except BlockingIOError:
                    break
                if b"{" in chunk:
                    break
            os.close(filler)
            os.close(control)
            process.wait(timeout=5)

    def test_details_flag_reaches_the_state_request(self):
        request = self.exchange("state", "--cell-limit", "1", "--details")
        self.assertEqual(request["method"], "state.get")
        self.assertEqual(request["params"], {
            "cell_offset": 0, "cell_limit": 1, "details": True,
        })

    def test_default_state_does_not_request_execution_details(self):
        request = self.exchange("state", "--cell-limit", "1")
        self.assertEqual(request["method"], "state.get")
        self.assertNotIn("details", request["params"])

    def test_checksum_asks_for_the_simulation_checksum_without_parameters(self):
        request = self.exchange("checksum")
        self.assertEqual(request["method"], "state.checksum")
        self.assertNotIn("params", request)

    def test_perf_hitches_sends_an_optional_episode_cursor(self):
        request = self.exchange("perf-hitches")
        self.assertEqual(request["method"], "perf.hitches")
        self.assertNotIn("params", request)

        request = self.exchange("perf-hitches", "--after-id", "27")
        self.assertEqual(request["method"], "perf.hitches")
        self.assertEqual(request["params"], {"after_id": 27})

    def test_battle_stats_sends_independent_optional_cursors(self):
        request = self.exchange("battle-stats")
        self.assertEqual(request["method"], "battle.stats")
        self.assertNotIn("params", request)

        request = self.exchange(
            "battle-stats", "--after-sample", "12", "--after-hitch", "0"
        )
        self.assertEqual(request["method"], "battle.stats")
        self.assertEqual(request["params"], {"after_sample": 12, "after_hitch": 0})

        request = self.exchange("battle-stats", "--after-hitch", "3")
        self.assertEqual(request["params"], {"after_hitch": 3})

        request = self.exchange("battle-stats", "--after-mineral-starvation-onset", "6")
        self.assertEqual(request["params"], {"after_mineral_starvation_onset": 6})


if __name__ == "__main__":
    unittest.main()
