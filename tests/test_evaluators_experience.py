"""evaluators/experience.py: experience income by source (advisors, exercises, ships and wings on training), the
navy formula from the define file, and the date a price is reached; real Germany against the 1936 studies."""
import os
import sys
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import evaluators_fixture as fx  # noqa: E402

from hoi4facts.evaluators import experience  # noqa: E402

DEFINES = """
NDefines.NMilitary.TRAINING_MAX_DAILY_COUNTRY_EXP = 0.08
NDefines.NNavy.TRAINING_DAILY_COUNTRY_EXP_FACTOR = 0.001
NDefines.NNavy.TRAINING_DAILY_COUNTRY_EXP_SHIP_RATIO_FACTOR = 300.0
NDefines.NNavy.TRAINING_DAILY_COUNTRY_EXP_MANPOWER_FACTOR = 0.006
NDefines.NNavy.TRAINING_DAILY_COUNTRY_EXP_MANPOWER_RATIO_FACTOR = 0.01
NDefines.NNavy.TRAINING_MAX_DAILY_COUNTRY_EXP = 1
NDefines.NAir.AIR_WING_COUNTRY_XP_FROM_TRAINING_FACTOR = 0.003
NDefines.NAir.AIR_WING_XP_TRAINING_MAX = 300.0
NDefines.NAir.AIR_WING_XP_TRAINING_MISSION_GAIN_DAILY = 7.0
"""
CHARS = """
characters = {
    AAA_drillmaster = { name = AAA_drillmaster advisor = { slot = army_chief idea_token = AAA_drill cost = 100
        allowed = { original_tag = AAA } traits = { e138_drill } } }
}
"""
TRAITS = "leader_traits = { e138_drill = { experience_gain_army = 0.3 training_time_army_factor = -0.1 } }\n"
EXTRA = {"common/defines/zz_e138x.lua": DEFINES, "common/characters/zz_e138x.txt": CHARS,
         "common/country_leader/zz_e138x.txt": TRAITS}


class ExperienceTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.sit = fx.situation(extra=EXTRA)

    def test_navy_formula(self):
        """38 ships, 19,800 manpower all training: 0.001 x (300 + 118.8 + 5.21) = 0.424 (g129a read 0.41)."""
        r = experience.navy_training(self.sit, ships=38, manpower=19800)
        self.assertAlmostEqual(r["xp_day"], 0.424, places=3)
        half = experience.navy_training(self.sit, training_ships=19, ships=38, manpower=19800)
        self.assertAlmostEqual(half["xp_day"], 0.001 * (150 + 0.006 * 9900 + 0.01 * 9900 / 38), places=4)

    def test_air_per_wing_and_pay_days(self):
        r = experience.air_training(self.sit, wings=14)
        self.assertAlmostEqual(r["xp_day"], 0.042)
        self.assertEqual(r["pays_days"], 42.9)

    def test_army_chief_is_a_buy_and_the_target_date(self):
        r = experience.evaluate(self.sit, target=75, branch="army")
        army = r["army"]
        self.assertEqual(army["training"]["xp_day"], 0.08)
        self.assertEqual([b["source"] for b in army["buy"]], ["AAA_drill"])
        self.assertAlmostEqual(army["best_income"], 0.38)
        t = r["target"]
        self.assertEqual(t["with_best_buys"]["days"], round(75 / 0.38, 1))
        self.assertLess(t["with_best_buys"]["days"], t["held_and_training"]["days"])


REAL = fx.real_situation("GER")


@unittest.skipIf(REAL is None, "needs the installed game (HOI4_EVAL_GAME)")
class GermanyExperienceTest(unittest.TestCase):
    def test_against_the_studies(self):
        r = experience.evaluate(REAL)
        self.assertAlmostEqual(r["navy"]["training"]["xp_day"], 0.424, places=2)      # read 0.41
        self.assertAlmostEqual(r["army"]["best_income"], 0.38, places=2)              # read 0.37-0.38
        self.assertIn("wilhelm_keitel", [b["source"] for b in r["army"]["buy"]])



@unittest.skipIf(REAL is None, "needs the installed game (HOI4_EVAL_GAME)")
class ExperienceFactorPriceTest(unittest.TestCase):
    def test_factor_is_priced_as_the_gain_it_adds(self):
        from hoi4facts.evaluators import focus
        base = focus.evaluate(REAL, count=1)["base"]
        ctx = focus.SinkContext(REAL, base)
        inc = experience.evaluate(REAL, branch="army")["army"]["income"]
        self.assertAlmostEqual(ctx.value({"experience_gain_army_factor": 0.1})[0],
                               ctx.value({"experience_gain_army": 0.1 * inc})[0], places=6)

if __name__ == "__main__":
    unittest.main()
