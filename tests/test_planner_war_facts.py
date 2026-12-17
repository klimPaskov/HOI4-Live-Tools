"""The war facts reach the planner's packet (warfacts.py), read from the live reads of the lost CAMP39 run
(v1203, 77f03a32): hoi4_wars and hoi4_armies bodies as the supervisor read them on 1939.09.10 (Poland at war),
1939.12.20 and 1940.02.08 (Poland capitulated; France held its border with 28 divisions against none of ours while
~115 German divisions stood in the east). The planner wrote "finish Poland" on 1940.02.08."""
import json
import os
import unittest

from hoi4_live.planner import warfacts as wf
from hoi4_live.planner.state import StateBuilder

RUN = os.path.join(os.path.dirname(__file__), "fixtures", "camp39_live_run")


def reads(date):
    with open(os.path.join(RUN, "reads", date + ".json"), encoding="utf-8") as f:
        return json.load(f)


def plan():
    with open(os.path.join(RUN, "plan_operations.json"), encoding="utf-8") as f:
        return json.load(f)


def builder(*dates):
    sb = StateBuilder()
    for d in dates:
        r = reads(d)
        sb._set_date(r["date"])
        sb.feed("hoi4_armies", r["hoi4_armies"], {"threat": False})
        sb.feed("hoi4_wars", r["hoi4_wars"], {})
    return sb


class WarFacts(unittest.TestCase):
    def test_poland_at_war_is_not_capitulated_and_its_front_is_manned(self):
        snap = builder("1939.09.10").snapshot()
        self.assertEqual(snap["capitulated"], [])
        fronts = {f["enemy"]: f for f in snap["war_facts"]["fronts"]}
        self.assertEqual(fronts["POL"]["own_divisions"], 107)
        self.assertEqual(fronts["FRA"]["enemy_divisions"], 25)
        self.assertAlmostEqual(snap["war_facts"]["own_surrender"], 0.0363, places=4)   # the read's own value
        self.assertLess(snap["idle"]["share"], 0.5, snap["idle"])

    def test_capitulation_with_its_first_seen_date_and_the_idle_army(self):
        sb = builder("1939.09.10", "1939.12.20", "1940.02.08")
        snap = sb.snapshot()
        self.assertEqual(snap["capitulated"], ["POL"])
        # the date is the first read that showed it, kept across later reads
        self.assertEqual(snap["war_facts"]["enemies"]["POL"]["capitulated_on"], "1939.12.20")
        self.assertNotIn("POL", snap["war_facts"]["active_enemies"])
        fronts = {f["enemy"]: f for f in snap["war_facts"]["fronts"]}
        self.assertNotIn("POL", fronts)
        self.assertEqual(fronts["FRA"]["own_divisions"], 0)
        idle = snap["idle"]
        self.assertTrue(idle["at_war"])
        self.assertGreater(idle["share"], 0.5, idle)
        self.assertGreaterEqual(idle["divisions"], 90, idle)

    def test_the_packet_war_part_names_what_the_model_missed(self):
        snap = builder("1939.12.20").snapshot()
        rows = wf.PhaseReader().read(os.path.join(RUN, "decision_record.jsonl"))
        war = wf.view(plan(), snap, rows)
        self.assertEqual([c["tag"] for c in war["capitulated"]], ["POL"])
        self.assertIn("own_surrender", war)
        self.assertIn("idle", war)
        ops = {o["id"]: o for o in war["operations"]}
        self.assertEqual(ops["op_poland"]["due"], "done")
        self.assertEqual(ops["op_poland"]["phase"], "Done")     # the runtime's last operation_phase row
        # at war with FRA (since 1939.09), but its execute condition names HOL, not at war: it cannot execute
        # (AU9 F4: "due" told the model it was coming)
        self.assertEqual(ops["op_france"]["due"], "blocked")
        self.assertIs(ops["op_france"]["execute_holds"], False)
        self.assertIn("not at war with the country it names", ops["op_france"]["why_not_executing"])
        self.assertEqual(ops["op_sov"]["due"], "not_due")

    def test_the_phase_reader_reads_on_from_its_offset(self):
        r = wf.PhaseReader()
        path = os.path.join(RUN, "decision_record.jsonl")
        first = r.read(path)
        self.assertTrue(first)
        self.assertEqual(r.read(path), first)
        self.assertEqual(r.offset, os.path.getsize(path))


if __name__ == "__main__":
    unittest.main()
