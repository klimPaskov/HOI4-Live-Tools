import os
import tempfile
import unittest

from hoi4_live.planner import packet as pk
from hoi4_live.planner import strategic as sg
from hoi4_live.planner import wake as wk


def t(kind, tid, why="", **ev):
    return {"id": tid, "kind": kind, "why": why, "evidence": ev}


class Wake(unittest.TestCase):
    def test_calendar_alone_does_not_wake(self):
        m = wk.fresh_memory()
        wk.called(m, 100, [])
        call, why, _ = wk.decide([t("schedule", "schedule", "61 game days")], 161, m)
        self.assertFalse(call)
        call, _, _ = wk.decide([t("checkpoint_due", "checkpoint:c1", "checkpoint c1 (1.1.1) is due", checkpoint="c1")],
                               162, m)
        self.assertFalse(call)

    def test_idle_fallback_and_war_checkpoint(self):
        m = wk.fresh_memory()
        wk.called(m, 0, [])
        self.assertTrue(wk.decide([t("schedule", "schedule")], wk.IDLE_DAYS, m)[0])
        miss = t("checkpoint_due", "checkpoint:c2", "checkpoint c2 missed: capitulated:XXX", checkpoint="c2")
        self.assertTrue(wk.decide([miss], 1, m)[0])

    def test_event_reasked_only_after_the_window(self):
        m = wk.fresh_memory()
        ev = [t("horizon_low", "horizon_low:production", "lines short")]
        call, _, sigs = wk.decide(ev, 10, m)
        self.assertTrue(call)
        wk.called(m, 10, sigs)
        self.assertFalse(wk.decide(ev, 20, m)[0])
        self.assertTrue(wk.decide(ev, 10 + wk.REASK_DAYS, m)[0])

    def test_urgent_always(self):
        m = wk.fresh_memory()
        wk.called(m, 5, ["war_changed:war_changed:x"])
        self.assertTrue(wk.decide([t("war_changed", "war_changed:x")], 6, m)[0])


class Strategic(unittest.TestCase):
    PLAN = {"production_priority": ["a", "b"], "invasions": [{"id": "i1", "target_state": 7, "from_state": 1,
                                                               "armies": ["x"]}], "operations": []}
    SNAP = {"date": "1940.1.1", "day": 1}

    def test_every_directive_gets_one_ack(self):
        dirs = [{"kind": "production_shift", "families": ["b"], "why": "short"},
                {"kind": "invasion", "target_state": 7, "go": True, "why": "fleet ready"},
                {"kind": "invasion", "target_state": 9, "go": True, "why": "x"},
                {"kind": "concentration", "target": "g1", "why": "main effort"},
                {"kind": "intent", "goal": "knock the eastern neighbour out before winter", "why": "odds"},
                {"kind": "operation", "enemy": "bad", "shape": "pincer", "why": "x"}]
        ops, acks = sg.translate(self.PLAN, dirs, self.SNAP)
        self.assertEqual(len(acks), len(dirs))
        st = [a["status"] for a in acks]
        self.assertEqual(st, ["applied", "applied", "cannot_express", "applied", "refused", "refused"])
        self.assertIn({"op": "set", "key": "production_priority", "value": ["b", "a"], "directive": "production_shift:production"},
                      ops)
        self.assertEqual(acks[2]["alternative"], {"invasion_rows": [7]})
        self.assertIn("directives.rs", acks[3]["reader"])
        self.assertIn("no runtime reader", acks[4]["why"])

    def test_gate_refusal_reaches_the_ack(self):
        ops, acks = sg.translate(self.PLAN, [{"kind": "production_shift", "families": ["b"], "why": "x"}], self.SNAP)
        sg.finish(acks, [{"i": 0, "ok": False, "why": "error: production_priority: unknown equipment b"}], ops)
        self.assertEqual(acks[0]["status"], "refused")
        self.assertIn("unknown equipment", acks[0]["why"])

    def test_memory_and_gaps_persist(self):
        with tempfile.TemporaryDirectory() as d:
            sg.write_memory(d, {"intents": ["one"], "lessons": ["l1"]}, 1)
            m = sg.write_memory(d, {"lessons": ["l2"]}, 2)
            self.assertEqual(m["intents"], ["one"])
            self.assertEqual(m["lessons"], ["l1", "l2"])
            sg.record_acks(d, [{"id": "x", "status": "cannot_express", "lacks": "reader"}], 3, 2)
            self.assertTrue(os.path.exists(os.path.join(d, "planner", "strategy", "vocabulary_gaps.jsonl")))
            self.assertEqual(sg.view(d, {})["acks"][0]["id"], "x")


class Delta(unittest.TestCase):
    def test_unchanged_parts_are_summarized_and_stable_parts_first(self):
        big = {"production": [{"id": "p%d" % i, "equipment": "e%d" % i, "factories": i} for i in range(40)],
               "focus_path": ["f1"]}
        prev = {"date": "d0", "plan_now": big, "principles": [{"id": "P1", "text": "x" * 500}], "ledger": [1, 2]}
        now = {"date": "d1", "state": {"pp": 1}, "plan_now": dict(big, focus_path=["f2"]),
               "principles": prev["principles"], "ledger": [1, 2, 3]}
        out = pk.compact(now, prev)
        self.assertEqual(list(out)[0], "principles")
        self.assertEqual(out["plan_now"]["focus_path"], ["f2"])
        self.assertIn("p0:e0:0", out["plan_now"]["production"])
        self.assertEqual(out["ledger"], [3])
        self.assertLess(len(str(out)), len(str(now)))


if __name__ == "__main__":
    unittest.main()
