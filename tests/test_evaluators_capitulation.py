"""evaluators/capitulation.py: province worth on the enemy's core land, the needed worth at its surrender limit, the
path by worth per route cost from our line and the bounds that end at supply hubs (the installed game when present)."""
import os
import sys
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import evaluators_fixture as fx  # noqa: E402

from hoi4facts.evaluators import capitulation  # noqa: E402

DEFINES = "NDefines.NCountry.VICTORY_POINT_WORTH_FACTOR = 10\nNDefines.NCountry.BASE_SURRENDER_LIMIT = 0.8\n"


class WorthTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.sit = fx.situation(extra={"common/defines/zz_e138c.lua": DEFINES})

    def test_core_provinces_count_one_plus_ten_per_victory_point(self):
        w, factor = capitulation.worth(self.sit, "BBB")
        self.assertEqual(factor, 10)
        self.assertEqual(w[2]["worth"], (1 + 10 * 10) + (1 + 10 * 3))
        self.assertEqual(w[3]["worth"], 1 + 10 * 2)
        self.assertNotIn(4, w)                      # BBB's core owned by AAA is not BBB's land

    def test_needed_at_a_given_limit_and_no_map(self):
        r = capitulation.path(self.sit, "BBB", limit=0.5)
        self.assertEqual(r["total_worth"], 153)
        self.assertEqual(r["needed"], 76.5)
        self.assertIn("error", r)                   # the fixture has no map: the path is not ordered, said so


REAL = fx.real_situation("GER", "1939.9.1", bookmark="1936.1.1")


@unittest.skipIf(REAL is None, "needs the installed game (HOI4_EVAL_GAME)")
class PolandPathTest(unittest.TestCase):
    def test_poland(self):
        """Poland's worth 1489 (engineer 109's p101c table: 1491 with Trans-Olza), limit 0.8 -> 1191.2; the path
        takes Warsaw and stops before the eastern states."""
        r = capitulation.path(REAL, "POL")
        self.assertAlmostEqual(r["total_worth"], 1489, delta=5)
        self.assertAlmostEqual(r["needed"], 0.8 * r["total_worth"], delta=0.1)
        names = [s["name"] for s in r["states"]]
        stop = r["stop_bound"]
        needed = [n for b in r["bounds"][:stop + 1] for n in b["names"]]
        self.assertIn("Warsaw", needed)
        self.assertGreaterEqual(r["bounds"][stop]["running"], r["needed"])
        self.assertLess(r["bounds"][stop - 1]["running"], r["needed"])
        self.assertTrue(all(b["ends_at_hub"] for b in r["bounds"][:-1]))
        self.assertEqual(len(names), len(set(names)))


if __name__ == "__main__":
    unittest.main()
