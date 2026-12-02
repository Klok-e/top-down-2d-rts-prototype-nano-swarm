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
            row = sweep.run_battle("/bin/false", dict(os.environ), "standard", 11, 60, b"", output)
            self.assertEqual(row["status"], "failed")
            self.assertIn("status 1", row["error"])
            self.assertTrue((output / row["log"]).is_file())
            sweep.write_summaries([row], output)
            with (output / "summary.csv").open() as file:
                self.assertEqual(next(csv.DictReader(file))["log"], row["log"])
            self.assertIn("| failed |", (output / "summary.md").read_text())


if __name__ == "__main__":
    unittest.main()
