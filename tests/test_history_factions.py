"""Historical faction membership from the game's own data (hoi4facts/history_factions.py): no tag list."""
import os
import sys
import unittest

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, os.path.join(ROOT, "scripts"))

from hoi4facts import history_factions as hf  # noqa: E402
from hoi4facts.game import Game  # noqa: E402

from hoi4facts import lint_plan  # noqa: E402

GAME_DIR = os.environ.get("HOI4_DIR", lint_plan.DEFAULT_GAME_DIR)
HAVE_GAME = os.path.isdir(os.path.join(GAME_DIR, "common", "national_focus"))


@unittest.skipUnless(HAVE_GAME, f"game files not found at {GAME_DIR}")
class HistoricalMembers(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.game = Game(GAME_DIR, [])

    def test_a_pact_partner_and_a_member_are_found(self):
        mem = hf.members(self.game, "GER")
        self.assertEqual(mem["JAP"]["how"], "pact")
        self.assertEqual(mem["ROM"]["how"], "faction")

    def test_no_member_is_a_country_the_inviter_makes_war_on(self):
        # general, from the game files (no tag): for every country with a historical plan, the members the scan
        # returns contain none its own historical plan declares war on or takes a war goal against; and the scan
        # finds members both ways (an inviter-side and a target-side link exist somewhere in the game)
        _, _, plans = hf._data(self.game)
        sides = set()
        for tag in plans:
            mem = hf.members(self.game, tag)
            self.assertFalse(set(mem) & hf.war_targets(self.game, tag), tag)
            sides |= {m["side"] for m in mem.values()}
        self.assertEqual(sides, {"inviter", "target"})

    def test_a_named_war_goal_is_no_membership(self):
        # a reward that only names a country (here: a war goal against it) never makes it a member
        reward = "{ create_wargoal = { type = take_state_focus target = XAA } XAA = { country_event = { id = t.1 } } }"
        events = {"t.1": "{ option = { name = a } }"}
        self.assertFalse(hf._adds_target(events, reward, "XBB", "XAA"))
        events = {"t.1": "{ option = { name = a FROM = { add_to_faction = ROOT } } }"}
        self.assertTrue(hf._adds_target(events, reward, "XBB", "XAA"))

    def test_a_country_that_heads_another_side(self):
        self.assertTrue(hf.leads_own(self.game, "CHI"))
        self.assertFalse(hf.leads_own(self.game, "ROM"))
        self.assertNotIn("CHI", hf.members(self.game, "GER"))


if __name__ == "__main__":
    unittest.main()
