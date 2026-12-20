"""An urgent question overtakes a routine answer's gate; a stale, overtaken or refused answer's directives each leave a
row with the reason that the next packet's feedback carries (CAMP39 7a4fc8a7: 12 directives, 7 refused 'plan changed',
3 without a why, 2 not expressible, none with a row naming why the answer was dropped). Invented fixtures."""
import json
import os
import tempfile
import unittest

from hoi4_live.planner import budget, feed, ledger, store, update
from hoi4_live.planner import horizon as hz
from hoi4_live.planner import triggers as tg

from tests.test_planner_per_op import PLAN, Model, write_plan
from tests.test_planner_update import snap
from tests.test_planner_packet_age import ArmingModel, Tools, TRIG

DIRS = [{"id": "intent_0", "kind": "intent", "why": "idle 32 beside FRA", "families": ["production"]},
        {"id": "posture_1", "kind": "posture", "why": "front thin 0.4 vs 0.9"}]
PATCH = {"summary": "s", "reason": "r", "directives": DIRS, "ops": [
    {"op": "extend", "key": "focus_path", "items": ["F_b", "F_c"]}]}


class Overtake(unittest.TestCase):
    def setUp(self):
        self.d = tempfile.mkdtemp()
        write_plan(self.d, dict(PLAN, planner_rules={"stale_answer_days": 30}))
        self.clock = [700000]

    def updater(self, tools):
        u = update.Updater(self.d, store.PlanStore(self.d), ledger.Ledger(os.path.join(self.d, "planner", "ledger.jsonl")),
                           budget.Budget(), proposer=ArmingModel([PATCH], tools))
        u.tools = tools
        u.now = lambda: snap(day=self.clock[0], date="1940.1.2", wars=["AAA"], wars_known=True, capitulated=[])
        return u

    def acks(self):
        path = os.path.join(self.d, "planner", "strategy", "acks.jsonl")
        if not os.path.exists(path):
            return []
        with open(path) as f:
            return [json.loads(x) for x in f]

    def test_urgent_arrival_stops_the_routine_gate_and_names_why(self):
        tools = Tools(self.clock, 1)
        u = self.updater(tools)
        orig = tools.counts

        def counts(plan, key=None):
            out = orig(plan, key)
            if tools.armed:
                u.overtake = ["army_idle"]          # the worker saw an idle army while this answer was checked
            return out
        tools.counts = counts
        s = snap(day=700000, date="1940.1.1", wars=["AAA"], wars_known=True, capitulated=[])
        routine = [dict(TRIG[0], kind="schedule", id="schedule:x", **{"class": "routine"})]
        entry = u.run(routine, s, hz.estimate(PLAN, s))
        rec = [p for p in entry["proposals"] if p.get("proposer") == "model"][-1]
        self.assertTrue(rec["result"].startswith("stale"), rec)
        self.assertEqual(rec["stale"]["premises"][0]["premise"], "overtaken")
        self.assertEqual([t["id"] for t in u.reask], ["schedule:x"])
        self.assertNotIn("repair", rec)
        # every directive of the dropped answer has a refused row with the reason, and the next packet's feedback has it
        rows = {a["id"]: a for a in self.acks()}
        self.assertEqual(set(rows), {"intent:production", "posture:all"})
        fb = feed.feedback(self.d)       # each directive keeps the reason of its own ack; none is without one
        self.assertTrue(all(r.get("why") for g in fb.values() for r in g), fb)

    def test_an_urgent_update_is_never_overtaken(self):
        u = self.updater(Tools(self.clock, 1))
        u.overtake, u.inflight_urgent = ["army_idle"], True
        self.assertFalse(u.overtaken())
        u.inflight_urgent = False
        self.assertTrue(u.overtaken())

    def test_queue_puts_urgent_first(self):
        q = [{"id": "a", "kind": "schedule"}, {"id": "b", "kind": "enemy_capitulated"}, {"id": "c", "kind": "horizon_low"}]
        self.assertEqual(tg.ranked(q)[0]["id"], "b")

    def test_stale_at_answer_leaves_rows(self):
        tools = Tools(self.clock, 0)
        u = self.updater(tools)
        u.now = lambda: snap(day=700100, date="1940.4.1", wars=["AAA"], wars_known=True, capitulated=[])
        s = snap(day=700000, date="1940.1.1", wars=["AAA"], wars_known=True, capitulated=[])
        u.run(TRIG, s, hz.estimate(PLAN, s))
        self.assertEqual({a["id"] for a in self.acks()}, {"intent:production", "posture:all"})
        self.assertTrue(all(a["status"] == "refused" and "stale" in a["why"] for a in self.acks()))
        self.assertTrue(all("stale" in r["why"] for r in feed.feedback(self.d)["refused"]))

    def test_a_plan_change_elsewhere_does_not_refuse_the_answer(self):
        tools = Tools(self.clock, 0)
        u = self.updater(tools)
        orig, fired = tools.counts, []

        def counts(plan, key=None):
            out = orig(plan, key)
            if tools.armed and not fired:           # the executor edits another row while the answer is checked
                fired.append(1)
                cur, sha = u.store.read()
                u.store.apply(dict(cur, planner_rules={"stale_answer_days": 30, "idle_days": 9}), sha, "elsewhere",
                              proposer="executor", trigger="t", gates="partial")
            return out
        tools.counts = counts
        s = snap(day=700000, date="1940.1.1", wars=["AAA"], wars_known=True, capitulated=[])
        patch = {"summary": "s", "reason": "r", "ops": [{"op": "extend", "key": "focus_path", "items": ["F_b"]}]}
        u.proposer = ArmingModel([patch], tools)
        entry = u.run(TRIG, s, hz.estimate(PLAN, s))
        rec = [p for p in entry["proposals"] if p.get("proposer") == "model"][-1]
        self.assertTrue(fired)
        self.assertTrue(rec["result"].startswith("applied"), rec)
        self.assertIn("re-applied after a conflict", rec["result"])
        plan, _ = u.store.read()
        self.assertEqual(plan["planner_rules"]["idle_days"], 9)       # the other change stays
        self.assertIn("F_b", plan["focus_path"])                      # and the answer is in


if __name__ == "__main__":
    unittest.main()
