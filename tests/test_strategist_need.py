"""strategist/need.py restates native/src/exec_units/odds.rs: the Rust module's own test cases, same answers."""
import os
import sys
import unittest

sys.path.insert(0, os.path.join(os.path.dirname(os.path.dirname(os.path.abspath(__file__))), "scripts"))
from strategist import need as N  # noqa: E402


def g(frontage, **kw):
    return N.ground(frontage=frontage, **kw)


class NeedParity(unittest.TestCase):
    r = dict(N.VANILLA)
    inf = N.fighter()

    def test_even_sides_are_even(self):
        s = [self.inf] * 4
        self.assertAlmostEqual(N.closed_form(s, s, g(2.0), self.r)["p"], 0.5, places=9)

    def test_two_to_one_gives_four_fifths(self):
        self.assertAlmostEqual(N.closed_form([self.inf] * 4, [self.inf] * 2, g(3.0), self.r)["p"], 0.8, places=9)

    def test_rivers_forts_mud_cut(self):
        a, d = [self.inf] * 4, [self.inf] * 2
        open_ = N.closed_form(a, d, g(3.0), self.r)["p"]
        for kw in ({"river": self.r["river_large"]}, {"forts": 3.0}, {"weather": -0.4}):
            self.assertLess(N.closed_form(a, d, g(3.0, **kw), self.r)["p"], open_)

    def test_width_caps_attackers(self):
        d = [self.inf]
        self.assertEqual(N.closed_form([self.inf] * 6, d, g(1.0), self.r)["ratio"],
                         N.closed_form([self.inf] * 50, d, g(1.0), self.r)["ratio"])

    def test_defenders_needed_grows(self):
        few = N.defenders_needed([self.inf] * 2, self.inf, g(3.0), self.r, 0.6, 30)
        many = N.defenders_needed([self.inf] * 8, self.inf, g(3.0), self.r, 0.6, 30)
        self.assertLess(few, many)
        self.assertEqual(N.defenders_needed([], self.inf, g(3.0), self.r, 0.6, 30), 0)

    def test_unholdable_segment(self):
        n = N.defenders_needed([self.inf] * 200, self.inf, g(1.0, entrenched=True), self.r, 0.6, 96)
        self.assertLess(n, 20)


if __name__ == "__main__":
    unittest.main()
