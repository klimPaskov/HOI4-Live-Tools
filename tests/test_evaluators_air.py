"""evaluators/air.py: fighters and close air support a front needs; the installed game when present (Germany against
Poland in 1939)."""
import os
import sys
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import evaluators_fixture as fx  # noqa: E402

from hoi4facts.evaluators import air  # noqa: E402


class AirFixtureTest(unittest.TestCase):
    def test_no_planes_no_need_and_the_answer_says_why(self):
        r = air.need(fx.situation(), ["BBB"], axes=2)
        self.assertEqual(r["fighters"], 0)
        self.assertEqual(r["cas"], 0)
        self.assertIn("parity", r["terms"]["fighter_ratio_from"])
        self.assertIn("no close-air-support airframe", r["why"]["cas"])

    def test_live_fighters_override_the_start_wings(self):
        sit = fx.situation(state={"enemy_fighters": {"BBB": 120}})
        got, src = air.enemy_fighters(sit, ["BBB"])
        self.assertEqual(got, {"BBB": 120})
        self.assertIn("live", src)
        r = air.need(sit, ["BBB"], fighter_ratio=1.5)
        self.assertEqual(r["fighters"], 180)                            # 120 x 1.5 (no designs to compare: quality 1)


class QualityTest(unittest.TestCase):
    def test_square_law_quality_and_the_multiplane_floor(self):
        self.assertEqual(air.quality(1.0, 4.0, 3.0), (0.5, False))     # 4 kills per loss: half their number wins
        self.assertEqual(air.quality(1.0, 1.0, 3.0), (1.0, False))     # equal designs: parity
        q, floored = air.quality(1.0, 100.0, 3.0)                       # 1/sqrt(100) = 0.1 < 1/3
        self.assertTrue(floored)
        self.assertAlmostEqual(q, 1 / 3)
        self.assertEqual(air.quality(1.0, float("inf"), 3.0), (1 / 3, True))
        self.assertAlmostEqual(air.quality(1.0, 0.25, 3.0)[0], 2.0)    # a worse design of ours needs twice theirs
        self.assertEqual(air.quality(2.0, 4.0, 0.0), (1.0, False))     # no cap read: no floor

    def test_duel_defines_come_from_the_files(self):
        dd = air.duel_defines(fx.situation())
        for k, v in dd.items():
            self.assertIn(k, air.DUEL_DEFINES)
            self.assertIsInstance(v, float)


BBB_OOB = """
division_template = { name = "Levy" regiments = { infantry = { x = 0 y = 0 } } }
units = { division = { location = 20 division_template = "Levy" } }
air_wings = { 2 = { fighter_equipment_1 = { owner = "BBB" amount = 10 } } }
instant_effect = {
    add_equipment_production = { equipment = { type = fighter_equipment_1 creator = "BBB" } requested_factories = 2 }
}
"""


class AirGrowthTest(unittest.TestCase):
    def test_enemy_fighters_grow_by_their_start_lines(self):
        sit = fx.situation(extra={"history/units/BBB_1936.txt": BBB_OOB})
        start, src0 = air.enemy_fighters(sit, ["BBB"])
        self.assertEqual(start, {"BBB": 10})
        grown, src = air.enemy_fighters(sit, ["BBB"], war_date="1937.1.1")
        from hoi4facts.evaluators import production
        made = int(2 * production.Efficiency(sit.other("BBB")).ic_per_factory(365) / 20)
        self.assertEqual(grown["BBB"], 10 + made)
        self.assertGreater(made, 0)
        self.assertIn("start fighter lines", src)


@unittest.skipUnless(fx.real_situation("GER") is not None, "installed game not found (HOI4_EVAL_GAME / HOI4_DIR)")
class AirRealGameTest(unittest.TestCase):
    def test_germany_against_poland(self):
        sit = fx.real_situation("GER", "1939.9.1", bookmark="1936.1.1")
        r = air.need(sit, ["POL"], axes=3)
        t = r["terms"]
        self.assertGreater(t["enemy_fighters"]["POL"], 0)
        self.assertGreater(t["exchange"], 1)                             # 1939 German fighter against the start PZL
        self.assertLess(t["quality_ratio"], 1.0)                         # quality no longer reads 1.00
        self.assertGreaterEqual(t["quality_ratio"], 1 / t["multiplane_cap"] - 1e-9)
        total = sum(t["enemy_fighters"].values())
        self.assertAlmostEqual(r["fighters"], total * t["quality_ratio"], delta=1.5)
        self.assertEqual(t["fighters_day_one"], total)                   # superiority counts planes
        self.assertEqual(set(t["duel_defines"]), set(air.DUEL_DEFINES))  # read from common/defines
        self.assertEqual(t["planes_per_enemy_width"], 3)                 # LAND_AIR_COMBAT_MAX_PLANES_PER_ENEMY_WIDTH
        self.assertLessEqual(t["width_per_battle"], t["battle_width"])
        self.assertEqual(r["cas_cap"], int(3 * t["width_per_battle"] * 3))
        self.assertEqual(r["cas_per_axis"], int(3 * t["width_per_battle"]))
        self.assertGreater(r["cas"], 0)
        b = r["build"]["fighters"]
        self.assertEqual(b["to_build"], max(0, b["need"] - b["have"]))
        self.assertGreater(b["days"], 1000)
        if b["to_build"]:
            self.assertGreater(b["factories"], 0)

    def test_the_answer_differs_by_match_up(self):
        q = {}
        for us, them, date in (("GER", "POL", "1939.9.1"), ("HUN", "CZE", "1938.9.1"), ("SOV", "GER", "1941.6.22")):
            sit = fx.real_situation(us, date, bookmark="1936.1.1")
            q[us] = air.need(sit, [them], axes=2)["terms"]["quality_ratio"]
        self.assertGreater(len(set(q.values())), 1, q)

    def test_a_small_army_caps_close_air_support(self):
        sit = fx.real_situation("ITA", "1936.1.1")
        r = air.need(sit, ["ETH"], axes=2)
        t = r["terms"]
        self.assertLess(t["width_per_battle"], t["battle_width"])        # Ethiopia cannot fill a battle's width
        self.assertEqual(r["cas_cap"], int(3 * t["width_per_battle"] * 2))


if __name__ == "__main__":
    unittest.main()
