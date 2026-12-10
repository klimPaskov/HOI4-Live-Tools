"""The planner finds the game files of the game the run plays (hoi4_live/planner/facts.py).

J2c (10 Dec 2026): the game ran from its own folder outside Steam, no HOI4_DIR was set, and the planner planned on
flat estimates (`partial`) for the whole leg without saying so."""

import json
import os
import tempfile
import unittest
from unittest import mock

from hoi4_live.planner import facts as pf


class RunningGameDir(unittest.TestCase):
    def test_the_running_games_folder_is_found_from_the_session_and_partial_is_said(self):
        with tempfile.TemporaryDirectory() as tmp:
            game = os.path.join(tmp, "versions", "1.20.1", "game")
            os.makedirs(os.path.join(game, "common", "technologies"))
            exe = os.path.join(game, "hoi4.app", "Contents", "MacOS", "hoi4")
            os.makedirs(os.path.dirname(exe))
            run = os.path.join(tmp, "run")
            os.makedirs(run)
            with mock.patch.dict(os.environ, {"HOI4_DIR": ""}), mock.patch.object(pf, "DEFAULT_GAME_DIRS", ()):
                self.assertIsNone(pf.game_dir(run=run))
                self.assertEqual(pf.status(run)["facts"], "partial")
                with open(os.path.join(run, "session.json"), "w") as f:
                    json.dump({"game": {"exe": exe, "pid": 1}}, f)
                self.assertEqual(pf.game_dir(run=run), game)
                if pf.tools_dir():
                    self.assertEqual(pf.status(run), {"facts": "full", "game_dir": game})


if __name__ == "__main__":
    unittest.main()
