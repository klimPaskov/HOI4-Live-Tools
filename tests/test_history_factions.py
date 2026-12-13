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

    def test_a_country_that_heads_another_side(self):
        self.assertTrue(hf.leads_own(self.game, "CHI"))
        self.assertFalse(hf.leads_own(self.game, "ROM"))
        self.assertNotIn("CHI", hf.members(self.game, "GER"))


if __name__ == "__main__":
    unittest.main()
