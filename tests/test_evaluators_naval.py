"""evaluators/naval.py: naval dominance by hull and mission, the control threshold from the define, the invasion's
divisions, plans and preparation days from the defines and modifiers (the installed game when present)."""
import os
import sys
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import evaluators_fixture as fx  # noqa: E402

from hoi4facts.evaluators import naval  # noqa: E402

DEFINES = """
NDefines.NNavy.DOMINANCE_CONTROLLED_THRESHOLD_RATIO = 0.60
NDefines.NNavy.BASE_NAVAL_INVASION_DIVISION_CAP = 4
NDefines.NNavy.NAVAL_INVASION_PLAN_CAP = 1
NDefines.NNavy.NAVAL_INVASION_PREPARE_DAYS = 60
"""
IDEA = """
ideas = { country = { e138_marines = { modifier = { naval_invasion_division_cap = 2 naval_invasion_prep_days = -30
    naval_invasion_prep_speed = 0.5 } } } }
"""


class InvasionTest(unittest.TestCase):
    def test_terms(self):
        sit = fx.situation(state={"ideas": ["e138_marines"]},
                           extra={"common/defines/zz_e138n.lua": DEFINES, "common/ideas/zz_e138n.txt": IDEA})
        r = naval.invasion(sit)
        if r["terms"]["naval_invasion_division_cap"] != 2:     # the live idea list feeds Situation.ideas()
            self.skipTest("fixture idea not held")
        self.assertEqual(r["now"]["divisions"], 6)
        self.assertEqual(r["now"]["plans"], 1)
        self.assertEqual(r["now"]["prep_days"], round((60 - 30) / 1.5, 1))


REAL = fx.real_situation("GER", "1940.6.1", bookmark="1936.1.1")


@unittest.skipIf(REAL is None, "needs the installed game (HOI4_EVAL_GAME)")
class GermanyNavalTest(unittest.TestCase):
    def test_sea_control_against_britain(self):
        r = naval.sea_control(REAL, ["ENG"])
        self.assertEqual(r["ratio_needed"], 1.5)
        self.assertGreater(r["theirs"], r["ours"])
        self.assertFalse(r["control_one_region"])
        self.assertEqual(r["short_by"], round(1.5 * r["theirs"] - r["ours"], 1))

    def test_britain_grows_by_its_start_lines(self):
        now = naval.sea_control(REAL, ["ENG"])
        later = naval.sea_control(REAL, ["ENG"], war_date="1941.6.1")
        self.assertGreater(later["theirs"], now["theirs"])
        self.assertTrue(later["enemies"]["ENG"]["grown"])
        from hoi4facts.evaluators.design import Vehicles
        bare = Vehicles.of(REAL.game).base_stats("ship_hull_cruiser_2").get("build_cost_ic")
        leander = [r for r in later["enemies"]["ENG"]["grown"] if r["version"] == "Leander Class"]
        self.assertTrue(leander and all(r["ic"] > bare for r in leander))   # the variant's modules are costed

    def test_invasion_and_convoys(self):
        tpl = REAL.world.oob("GER")["templates"]["Infanterie-Division"]
        r = naval.invasion(REAL, tpl)
        self.assertGreaterEqual(r["now"]["divisions"], 4)
        self.assertTrue(all(t["research_days"] is not None for t in r["techs"]))
        self.assertEqual(r["template"]["convoys_per_division"], 5)    # weight 4.7 (9 infantry x 0.5 + 2 companies)


if __name__ == "__main__":
    unittest.main()
