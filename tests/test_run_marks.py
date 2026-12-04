"""The run mark (MODE-1): a test tool used in a campaign is recorded and the report says the run is not clean."""
import json
import os
import tempfile
import unittest

from hoi4_live.play import report


class RunMarkReport(unittest.TestCase):
    def test_clean_and_marked_runs(self):
        with tempfile.TemporaryDirectory() as run:
            self.assertTrue(report.clean_run_line(run).startswith("yes"))
            with open(os.path.join(run, "test_marks.jsonl"), "w", encoding="utf-8") as f:
                f.write(json.dumps({"tool": "hoi4_console", "game_date": "1936.2.3.15"}) + "\n")
            line = report.clean_run_line(run)
            self.assertTrue(line.startswith("NO: 1 test tool use"))
            self.assertIn("hoi4_console at 1936.2.3.15", line)


if __name__ == "__main__":
    unittest.main()
