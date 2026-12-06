import argparse
import csv
import os
from pathlib import Path
import sys
import tempfile
import unittest
from unittest import mock


sys.path.insert(0, str(Path(__file__).parents[1] / "scripts"))
import ai_battle_sweep as sweep


class SweepTests(unittest.TestCase):
    def test_seeds_accept_lists_and_inclusive_ranges_without_repeats(self):
        self.assertEqual(sweep.parse_seeds("11,42"), [11, 42])
        self.assertEqual(sweep.parse_seeds("2-4,3,9"), [2, 3, 4, 9])
        for invalid in ("", "4-2", "x"):
            with self.assertRaises(argparse.ArgumentTypeError):
                sweep.parse_seeds(invalid)

    def test_stats_accumulate_across_polls_until_the_battle_ends(self):
        def page(status, samples, last_sample):
            return {
                "summary": {"status": status},
                "samples": samples, "last_sample": last_sample,
                "hitches": [], "last_hitch": None,
                "mineral_starvation_onsets": [], "last_mineral_starvation_onset": None,
            }

        pages = iter([page("in_progress", ["a", "b"], 1), page("completed", ["c"], 2)])
        cursors = []

        def call(_control, method, params):
            if method == "battle.stats":
                cursors.append(dict(params))
                return next(pages)

        with mock.patch.object(sweep, "call", call):
            stats = sweep.collect_stats(None)
        self.assertEqual(stats["samples"], ["a", "b", "c"])
        self.assertEqual(stats["summary"]["status"], "completed")
        self.assertEqual(cursors, [{}, {"after_sample": 1}])

    def test_early_exit_becomes_a_failed_row_in_the_summaries(self):
        with tempfile.TemporaryDirectory() as directory:
            output = Path(directory)
            row = sweep.run_battle("/bin/false", dict(os.environ), "standard", 11, 60, b"", None, output)
            self.assertEqual(row["status"], "failed")
            self.assertIn("status 1", row["error"])
            self.assertTrue((output / row["log"]).is_file())
            sweep.write_summaries([row], output)
            with (output / "summary.csv").open() as file:
                self.assertEqual(next(csv.DictReader(file))["log"], row["log"])
            self.assertIn("| failed |", (output / "summary.md").read_text())

    def test_a_selected_policy_reaches_the_game(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            game = root / "game"
            game.write_text('#!/bin/sh\nprintf "%s\\n" "$@" > "$(dirname "$0")/arguments"\nexit 1\n')
            game.chmod(0o755)
            policy = root / "policy.onnx"
            for selected in (policy, None):
                output = root / f"output-{selected is not None}"
                output.mkdir()
                sweep.run_battle(str(game), dict(os.environ), "standard", 11, 60, b"", selected, output)
                arguments = (root / "arguments").read_text().splitlines()
                if selected:
                    self.assertEqual(arguments[arguments.index("--policy") + 1], str(policy))
                else:
                    self.assertNotIn("--policy", arguments)

    def test_summaries_take_power_construction_totals_from_the_last_sample(self):
        stats = {
            "summary": {"status": "completed", "termination_reason": "swarm_elimination",
                        "outcome": "swarm_0_wins"},
            "samples": [
                {"swarms": [{"swarm": 0, "power_stations_built": 0, "power_lines_built": 0}]},
                {"swarms": [
                    {"swarm": 0, "elimination_seconds": None, "chargers_built": 2,
                     "power_stations_built": 3, "power_lines_built": 14, "charger_pulses": 42,
                     "construction_minerals_spent": 31},
                    {"swarm": 1, "elimination_seconds": 60, "chargers_built": 1,
                     "power_stations_built": 1, "power_lines_built": 5, "charger_pulses": 7,
                     "construction_minerals_spent": 12},
                ]},
            ],
        }
        with tempfile.TemporaryDirectory() as directory:
            output = Path(directory)
            sweep.write_summaries([sweep.outcome_columns(stats)], output)
            with (output / "summary.csv").open() as file:
                row = next(csv.DictReader(file))
            for swarm, stations, lines in ((0, "3", "14"), (1, "1", "5")):
                self.assertEqual(row[f"swarm_{swarm}_power_stations_built"], stations)
                self.assertEqual(row[f"swarm_{swarm}_power_lines_built"], lines)
            self.assertIn("| 2 | 3 | 14 | 42 | 31 | 60 | 1 | 1 | 5 | 7 | 12 |",
                          (output / "summary.md").read_text())


if __name__ == "__main__":
    unittest.main()
