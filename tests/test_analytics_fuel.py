"""fuel.days_to_empty: the top bar's duration is parsed with its unit, never stored as a stock."""
import unittest

from hoi4_live.analytics import series


def pts(*fields):
    out = []
    for i, f in enumerate(fields):
        eco = {"fuel": f}
        if isinstance(f, dict):   # the sidecar's shape: the bare number beside the whole field
            eco = {"fuel": f.get("value"), "fuel_field": f}
        p = series.point({"date": "1939.09.%02d.12" % (i + 1), "eco": eco}, "t")
        out.append(p)
    return out


def sig(points):
    return {s["id"]: s for s in series.signals(points)}.get("fuel.days_to_empty")


class FuelDays(unittest.TestCase):
    def test_years(self):
        p = pts({"value": 1.5, "unit": "years", "display": "1.5 y"})
        self.assertNotIn("fuel", p[0])
        self.assertEqual(p[0]["fuel.days"], 547.5)
        self.assertEqual(sig(p)["value"], 547.5)

    def test_months_days_hours(self):
        self.assertEqual(pts({"value": 2, "unit": "months"})[0]["fuel.days"], 60)
        self.assertEqual(pts({"value": 12, "unit": "days"})[0]["fuel.days"], 12)
        self.assertEqual(pts({"value": 36, "unit": "hours"})[0]["fuel.days"], 1.5)

    def test_unknown_unit_gives_no_value(self):
        p = pts({"value": 3, "unit": "fortnights"}, {"value": 2, "unit": None})
        self.assertTrue(all("fuel" not in x and "fuel.days" not in x for x in p))
        self.assertIsNone(sig(p))

    def test_missing_read(self):
        p = pts(None, {})
        self.assertIsNone(sig(p))

    def test_stock_over_slope_when_no_duration(self):
        p = pts(100.0, 90.0, 80.0)
        s = sig(p)
        self.assertEqual(s["basis"]["source"], "stock_over_slope")
        self.assertAlmostEqual(s["value"], 8.0)

    def test_game_duration_wins_over_stock(self):
        p = pts({"value": 1.5, "unit": "y", "stock": 100.0}, {"value": 1.5, "unit": "y", "stock": 90.0})
        self.assertEqual(p[0]["fuel"], 100.0)
        self.assertEqual(sig(p)["basis"]["source"], "game_duration")


if __name__ == "__main__":
    unittest.main()
