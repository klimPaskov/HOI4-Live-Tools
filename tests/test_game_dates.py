"""Game-hour agreement across the screen, a save and the campaign reports."""

import unittest

from hoi4_live.analytics import gamehour
from hoi4_live.game import saves
from hoi4_live.perception import topbar
from hoi4_live.planner import state
from hoi4_live.play import gate
from hoi4_live.state import assemble
from hoi4_live.tools import campaign_loop_tools as campaign


class GameDates(unittest.TestCase):
    def test_unreadable_years_do_not_become_deadlines(self):
        for value in ("0.1.1", {"year": 10000, "month": 12, "day": 7}):
            self.assertIsNone(state.day_of(value))

    def test_midnight_and_a_step_across_february(self):
        for year in (1936, 1939, 1940, 2000):
            feb = topbar.parse_date("24:00, 28 Feb, %s" % year)
            mar = topbar.parse_date("1:00, 1 Mar, %s" % year)
            with self.subTest(year=year, source="screen"):
                self.assertIsNone(topbar.parse_date("12:00, 29 Feb, %s" % year))
                self.assertEqual(topbar.date_key(feb), (year, 3, 1, 0))
                self.assertEqual(topbar.hours(mar) - topbar.hours(feb), 1)
            a, b = "%s.2.2.4" % year, "%s.3.2.4" % year
            with self.subTest(year=year, source="step"):
                self.assertEqual(gamehour.hour(b) - gamehour.hour(a), 672)
                self.assertEqual(campaign._hours(b) - campaign._hours(a), 672)
                self.assertEqual(campaign.days_until(a, (year, 3, 2)), 28)
                self.assertEqual(campaign._budget({"until": b}, a), 28)
                self.assertEqual(gate._days((year, 2, 2), (year, 3, 2)), 28)
            with self.subTest(year=year, source="save"):
                self.assertTrue(saves._same_date(feb["hoi4"], mar))
                self.assertEqual(assemble.days_between(a, b), 28.0)
                self.assertFalse(saves._same_date("%s.2.28.0" % year, mar))
            with self.subTest(year=year, source="plan"):
                self.assertEqual(state.day_of(b) - state.day_of(a), 28)
                self.assertEqual(state.date_text(state.day_of(a) + 28), "%s.03.02" % year)
                self.assertEqual(state.year_of(state.day_of(a) + 365), year + 1)
                self.assertIsNone(state.day_of("%s.2.29" % year))
