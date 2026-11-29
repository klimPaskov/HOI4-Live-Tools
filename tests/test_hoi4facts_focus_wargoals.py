"""focus_wargoals (T160-7): the war goals a declare row's focus makes, with their expiry and the
delay of the events that make them, read from the game files.

bu161g (29 Nov 2026): GER_danzig_or_war completed 1939.6.24; its take_state goal on Poland comes
through an event a day later and lapses 60 days after, a week before the planned declaration.
The fixture game is copied and given a focus whose reward fires an event that makes such a goal.
"""
import os
import shutil
import sys
import tempfile
import unittest

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, os.path.join(ROOT, "scripts"))

from hoi4facts import focus as focusmod  # noqa: E402
from hoi4facts.game import Game  # noqa: E402
from hoi4facts.world import World  # noqa: E402

FIXTURE = os.path.join(ROOT, "tests", "fixtures", "dossier", "game")


class FocusWargoals(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.mkdtemp()
        self.game = os.path.join(self.tmp, "game")
        shutil.copytree(FIXTURE, self.game)
        tree = os.path.join(self.game, "common", "national_focus", "alpha.txt")
        with open(tree, encoding="utf-8-sig") as fh:
            text = fh.read()
        text = text.replace(
            "\tfocus = { id = AAA_dlc_only",
            "\tfocus = { id = AAA_claim cost = 10 completion_reward = { BBB = { country_event = { id = aaa.90 days = 1 } } } }\n"
            "\tfocus = { id = AAA_dlc_only", 1)
        with open(tree, "w", encoding="utf-8") as fh:
            fh.write(text)
        with open(os.path.join(self.game, "events", "aaa_claim.txt"), "w", encoding="utf-8") as fh:
            fh.write("add_namespace = aaa\n"
                     "country_event = { id = aaa.90 is_triggered_only = yes\n"
                     "\toption = { name = aaa.90.a AAA = { country_event = { id = aaa.91 days = 2 } } }\n"
                     "}\n"
                     "country_event = { id = aaa.91 is_triggered_only = yes\n"
                     "\toption = { name = aaa.91.a create_wargoal = { type = take_state target = BBB } }\n"
                     "}\n")

    def tearDown(self):
        shutil.rmtree(self.tmp, ignore_errors=True)

    def test_the_goal_through_events_carries_its_expiry_and_delay(self):
        w = World(Game(self.game, cache_dir=self.tmp), "AAA", "1936.1.1", (), "fair")
        plan = {"diplomacy": [
            {"id": "d1", "action": "declare", "target": "BBB",
             "when": {"all": ["focus_completed:AAA_claim", "date >= 1937.6.1"]}},
            {"id": "d2", "action": "declare", "target": "BBB", "when": "focus_completed:AAA_right"},
            {"id": "d3", "action": "guarantee", "target": "BBB", "when": "focus_completed:AAA_root"}]}
        out = focusmod.focus_wargoals(w, plan, "AAA")
        # AAA_claim: take_state (60 days in common/wargoals) after two events, 1 + 2 days
        self.assertEqual(out.get("AAA_claim"),
                         [{"target": "BBB", "type": "take_state", "expire_days": 60, "delay_days": 3}])
        # AAA_right's annex_everything never lapses: no guard; AAA_root makes no goal
        self.assertNotIn("AAA_right", out)
        self.assertNotIn("AAA_root", out)


if __name__ == "__main__":
    unittest.main()
