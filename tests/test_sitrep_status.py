"""The sitrep prints the supervisor's game-file facts state and silence guards (RUN/status.json): J2c (10 Dec 2026)
planned on flat estimates (`partial`) for a whole leg and nothing a reader saw said so."""

import json
import os
import tempfile
import unittest

from hoi4_live.observe import sitrep


class SitrepStatus(unittest.TestCase):
    def test_the_facts_state_and_the_guards_are_printed(self):
        snap = {"date": "1940.05.13.20", "country": "X", "speed": 2, "trigger": "week"}
        with tempfile.TemporaryDirectory() as run:
            self.assertNotIn("game-file facts", sitrep.render(snap, run="r", run_dir=run))
            with open(os.path.join(run, "status.json"), "w") as f:
                json.dump({"facts": {"facts": "partial", "why": "no game folder found"},
                           "guards": "a silent player pauses this run after 15 minutes"}, f)
            text = sitrep.render(snap, run="r", run_dir=run)
        self.assertIn("RUN game-file facts partial: no game folder found; a silent player pauses", text)


if __name__ == "__main__":
    unittest.main()
