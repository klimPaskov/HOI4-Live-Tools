"""The planner's military view reads a live run's own layout. Fixture: a trimmed copy of a 1939 campaign run's
records: RUN/decision_record.jsonl at the run's root (not RUN/full/, which only a kept bed copy has) and the
picture.json the runtime left, which held only the picture's size (an int), not the picture."""
import os
import unittest

from hoi4_live.planner import packet as pk

RUN = os.path.join(os.path.dirname(__file__), "fixtures", "camp39_live_run")


class LiveLayout(unittest.TestCase):
    def test_record_at_the_run_root_reaches_the_packet(self):
        self.assertEqual(pk.record_path(RUN), os.path.join(RUN, "decision_record.jsonl"))
        mil = pk.military_view({}, RUN)
        ops = [r for r in mil.get("decisions") or [] if r.get("kind") == "operation_phase"]
        self.assertTrue(ops, "the operation phase rows of the live record must reach the packet")
        # which operation moved to which phase, and when: the record's own fields, kept
        self.assertEqual(ops[0].get("operation"), "op_poland")
        self.assertEqual(ops[0].get("chosen"), "Breakthrough")
        self.assertIsNotNone(ops[0].get("hour"))

    def test_a_size_only_picture_is_not_read_as_a_picture(self):
        mil = pk.military_view({}, RUN)
        for k in pk.MILITARY_SNAP:
            self.assertNotIn(k, mil, k)


if __name__ == "__main__":
    unittest.main()
