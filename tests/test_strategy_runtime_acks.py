"""The runtime's directive acks, query answers and picture (written by native/src/exec_units/directives.rs's
mirror test into tests/fixtures/strategy_acks) are read by the planner as its own."""
import os
import unittest

from hoi4_live.planner import packet as pk
from hoi4_live.planner import strategic as sg

RUN = os.path.join(os.path.dirname(__file__), "fixtures", "strategy_acks")


class RuntimeAcks(unittest.TestCase):
    def test_acks_read_in_the_planner_format(self):
        acks = sg.recent_acks(RUN)
        self.assertEqual(len(acks), 2)
        for a in acks:
            for k in ("id", "kind", "status", "why", "alternative", "keys", "update", "day"):
                self.assertIn(k, a)
            self.assertEqual(a["by"], "runtime")
        over = [a for a in acks if a["status"] == "overruled"]
        self.assertEqual(len(over), 1)
        self.assertEqual(over[0]["kind"], "operation")
        self.assertIn("attack_odds", over[0]["values"])
        # the planner's day filter reads runtime days
        self.assertEqual(len(sg.recent_acks(RUN, since_day=over[0]["day"])), 2)
        self.assertEqual(sg.recent_acks(RUN, since_day=over[0]["day"] + 1), [])

    def test_answers_and_picture_reach_the_packet(self):
        ans = sg.read_answers(RUN)
        self.assertEqual(ans[0]["query"], "q1")
        self.assertEqual(ans[0]["answer"], "answered")
        view = sg.view(RUN, {"strategy": {}})
        self.assertTrue(view["acks"] and view["answers"])
        mil = pk.military_view({}, RUN)
        self.assertEqual(mil["fronts"][0]["enemy"], "ENE")
        self.assertIn("operations", mil)


if __name__ == "__main__":
    unittest.main()
