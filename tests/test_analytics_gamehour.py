"""Game hour <-> date text (INCREMENT-1 section 4)."""

import os
import sys
import unittest

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, ROOT)

from hoi4_live.analytics import gamehour  # noqa: E402


class GameHour(unittest.TestCase):
    def test_spec_examples(self):
        self.assertEqual(gamehour.hour("1939.05.09.03"), 60788714)
        self.assertEqual(gamehour.hour("1940.11.17.10"), 60802089)
        self.assertEqual(gamehour.hour("1939.05.10.18"), 60788753)
        # hour 24 belongs to its own day and is one hour before the next day's hour 1
        self.assertEqual(gamehour.hour("1940.10.08.24") + 1, gamehour.hour("1940.10.09.01"))
        self.assertEqual(gamehour.text(gamehour.hour("1940.10.08.24")), "1940.10.08.24")

    def test_round_trip_every_hour_of_1936(self):
        start = gamehour.hour("1936.01.01.01")
        end = gamehour.hour("1936.12.31.24")
        self.assertEqual(end - start + 1, 365 * 24)
        for h in range(start, end + 1):
            self.assertEqual(gamehour.hour(gamehour.text(h)), h)

    def test_rejects_29_february_and_bad_hours(self):
        for bad in ("1936.02.29.01", "1939.05.09.00", "1939.05.09.25", "1939.13.01.01", "1939.05.32.01", "x", None):
            with self.assertRaises(ValueError):
                gamehour.hour(bad)

    def test_short_dates_and_day_text(self):
        self.assertEqual(gamehour.hour("1936.1.1"), gamehour.hour("1936.01.01.01"))
        self.assertEqual(gamehour.day_text(gamehour.hour("1940.10.08.24")), "1940-10-08")
        self.assertEqual(gamehour.month_start(1939, 12), gamehour.hour("1939.12.01.01"))


if __name__ == "__main__":
    unittest.main()
