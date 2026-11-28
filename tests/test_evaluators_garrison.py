"""evaluators/garrison.py: resistance target per state and law, the floor a law cannot pass, suppression from the
target, laws gated by government and tag, and the pick that needs the least garrison."""
import os
import sys
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import evaluators_fixture as fx  # noqa: E402

from hoi4facts.evaluators import garrison  # noqa: E402

DEFINES = """
NDefines.NResistance.RESISTANCE_TARGET_BASE = 35.0
NDefines.NResistance.RESISTANCE_TARGET_MODIFIER_STATE_VP = { 0, 0.0, 5, 5.0, 20, 10.0, 50, 20.0 }
NDefines.NResistance.RESISTANCE_TARGET_MODIFIER_OCCUPIED_CAPITULATED = 10.0
NDefines.NResistance.RESISTANCE_TARGET_MIN_CAP_FOR_NON_COMPLIANCE = 10
NDefines.NResistance.SUPPRESSION_NEEDED_BY_RESISTANCE_POINT = 0.75
NDefines.NResistance.SUPPRESSION_NEEDED_LOWER_CAP = 10.0
NDefines.NResistance.SUPPRESSION_NEEDED_UPPER_CAP = 50.0
"""
LAWS = """
e138_none = { state_modifier = { resistance_target = 0.4 required_garrison_factor = -1 } }
e138_governor = { default_law = yes state_modifier = { resistance_target = -0.10 local_resources = 0.1 } }
e138_harsh = { state_modifier = { resistance_target = -0.40 required_garrison_factor = 0.25 local_factories = 0.25 } }
e138_light = { state_modifier = { resistance_target = -0.05 required_garrison_factor = -0.5 } }
e138_other_gov = { visible = { has_government = e138_nobody } state_modifier = { required_garrison_factor = -0.9 } }
e138_from_ccc = { visible = { FROM = { original_tag = CCC } } state_modifier = { required_garrison_factor = -0.8 } }
"""
EXTRA = {"common/defines/zz_e138g.lua": DEFINES, "common/occupation_laws/zz_e138.txt": LAWS}


class GarrisonTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.sit = fx.situation(extra=EXTRA)

    def law(self, name):
        return next(x for x in garrison.laws(self.sit) if x["id"] == name)

    def test_target_terms_and_the_floor(self):
        st = self.sit.world.states()[2]                         # BBB's state, VP 13: the 5-20 step
        t, terms = garrison.target(self.sit, st, self.law("e138_governor"))
        self.assertEqual(t, 35 + 5 - 10)
        t, _ = garrison.target(self.sit, st, self.law("e138_harsh"))
        self.assertEqual(t, 10)                                 # 35 + 5 - 40 = 0, floored at 10
        t, _ = garrison.target(self.sit, st, self.law("e138_governor"), capitulated=True)
        self.assertEqual(t, 40)

    def test_suppression_from_the_target(self):
        self.assertAlmostEqual(garrison.need(self.sit, 30, self.law("e138_governor")), 0.75 * 30)
        self.assertAlmostEqual(garrison.need(self.sit, 5, self.law("e138_governor")), 0.75 * 10)    # lower cap
        self.assertAlmostEqual(garrison.need(self.sit, 10, self.law("e138_harsh")), 0.75 * 10 * 1.25)

    def test_gate_and_the_pick(self):
        self.assertIs(self.law("e138_other_gov")["open"], False)
        r = garrison.evaluate(self.sit, enemy="BBB")
        self.assertNotIn("e138_other_gov", r["totals"])
        self.assertNotIn("e138_from_ccc", r["totals"])         # FROM is the occupied country: BBB, not CCC
        self.assertIs(next(x for x in garrison.laws(self.sit, "CCC") if x["id"] == "e138_from_ccc")["open"], True)
        self.assertIn("e138_none", r["unsuppressed_laws"])
        tot = r["totals"]
        self.assertLess(tot["e138_light"]["suppression"], tot["e138_governor"]["suppression"])  # -0.5 factor wins
        pick = [k for k, v in tot.items() if v["open"] is True and k not in r["unsuppressed_laws"]]
        self.assertEqual(tot[r["least_garrison_law"]]["suppression"], min(tot[k]["suppression"] for k in pick))


REAL = fx.real_situation("GER", "1939.9.1", bookmark="1936.1.1")


@unittest.skipIf(REAL is None, "needs the installed game (HOI4_EVAL_GAME)")
class PolandGarrisonTest(unittest.TestCase):
    def test_poland(self):
        r = garrison.evaluate(REAL, enemy="POL", stability=0.8)
        self.assertEqual(r["default_law"], "military_governor_occupation")
        self.assertIsNotNone(r["least_garrison_law"])
        self.assertNotIn("no_garrison", [r["least_garrison_law"]])
        warsaw = next(s for s in r["states"] if s["name"] == "Warsaw")
        self.assertGreaterEqual(warsaw["laws"][0]["target"], 10)


if __name__ == "__main__":
    unittest.main()
