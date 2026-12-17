"""A model answer that goes stale while the planning tools run frees the lane at once (CAMP39 c5cd11ea 1618/1823:
answers needing lint took 170-500 s = 50-138 game days, 7 of 8 were stale when they landed and dropped, and the
lane stayed busy the whole time), and the packet carries a fronts block built from the runtime's own decision rows
with UNKNOWN named for what no row carries."""
import json
import os
import tempfile
import unittest

from hoi4_live.planner import budget, gates, ledger, store, update
from hoi4_live.planner import horizon as hz
from hoi4_live.planner import packet as pk

from tests.test_planner_per_op import PLAN, Model, write_plan
from tests.test_planner_update import snap

TRIG = [{"id": "war_changed:x", "kind": "war_changed", "class": "strategy", "why": "x", "evidence": {}}]


class Tools:
    """A lint that takes the wall time of a run: each counts() of a new plan moves the game clock on."""
    def __init__(self, clock, step):
        self.clock, self.step, self.runs, self.armed, self.seen = clock, step, 0, False, {}

    def counts(self, plan, key=None):
        if not self.armed:
            return {"validate": 0, "lint": {"x": 0}}            # the plan in force and the computed default: no wait
        ck = json.dumps(plan, sort_keys=True)
        if ck in self.seen:
            return self.seen[ck]
        self.runs += 1
        self.clock[0] += self.step
        bad = "F_c" in (plan.get("focus_path") or []) or any(p.get("equipment") == "gun_1" for p in plan.get("production") or [])
        self.seen[ck] = {"validate": 0, "lint": {"x": 1 if bad else 0}}
        return self.seen[ck]


class ArmingModel(Model):
    def __init__(self, answers, tools):
        super().__init__(answers)
        self.tools = tools

    def propose(self, folder, escalated):
        self.tools.armed = True                                 # from here the lint costs wall time
        return super().propose(folder, escalated)


class StaleWhileLinting(unittest.TestCase):
    def setUp(self):
        self.d = tempfile.mkdtemp()
        write_plan(self.d, dict(PLAN, planner_rules={"stale_answer_days": 30}))
        self.clock = [700000]

    def run_update(self, answers, step):
        tools = Tools(self.clock, step)
        u = update.Updater(self.d, store.PlanStore(self.d), ledger.Ledger(os.path.join(self.d, "planner", "ledger.jsonl")),
                           budget.Budget(), proposer=ArmingModel(answers, tools))
        u.tools = tools
        s = snap(day=700000, date="1940.1.1", wars=["AAA"], wars_known=True, capitulated=[])
        u.now = lambda: snap(day=self.clock[0], date="1940.2.1", wars=["AAA"], wars_known=True, capitulated=[])
        patch = {"summary": "two", "reason": "r", "ops": [
            {"op": "extend", "key": "focus_path", "items": ["F_b", "F_c"]},
            {"op": "add", "key": "production", "item": {"equipment": "gun_1", "factories": 2}}]}
        entry = u.run(TRIG, s, hz.estimate(PLAN, s))
        return entry, tools, u

    def test_a_doomed_answer_stops_after_the_first_lint_run_and_is_asked_again(self):
        # one lint run = 35 game days: the answer is past the plan's 30 days after the first run
        entry, tools, u = self.run_update([{"summary": "two", "reason": "r", "ops": [
            {"op": "extend", "key": "focus_path", "items": ["F_b", "F_c"]},
            {"op": "add", "key": "production", "item": {"equipment": "gun_1", "factories": 2}}]}], 35)
        rec = [p for p in entry["proposals"] if p.get("proposer") == "model"][-1]
        self.assertTrue(rec["result"].startswith("stale"), rec)
        self.assertEqual(rec["stale"]["at"], "gate")
        self.assertTrue(entry["latency"]["stopped_stale"])
        self.assertNotIn("repair", rec)                       # no second model call on an answer that cannot land
        self.assertEqual([t["id"] for t in u.reask], ["war_changed:x"])
        self.assertEqual(tools.runs, 2)                       # the plan in force and the first judge, not the per-group runs

    def test_a_fast_lint_lands_as_before(self):
        entry, tools, u = self.run_update([{"summary": "ok", "reason": "r", "ops": [
            {"op": "extend", "key": "focus_path", "items": ["F_b"]}]}], 1)
        self.assertIn("model", entry["applied_by"], entry["proposals"])

    def test_run_each_stop_refuses_unchecked_ops_by_name(self):
        tools = Tools([0], 0)
        tools.armed = True
        patch = {"summary": "s", "reason": "r", "ops": [
            {"op": "extend", "key": "focus_path", "items": ["F_b", "F_c"]},
            {"op": "add", "key": "production", "item": {"equipment": "gun_1", "factories": 2}}]}
        cand, rows, rep = gates.run_each(PLAN, patch, {"day": 700000, "date": "1940.1.1"}, TRIG, {}, hz.Costs(),
                                         tools=tools, stop=lambda: True)
        self.assertTrue(rep["expired"])
        self.assertFalse(any(r["ok"] for r in rows))
        self.assertIn("went stale", rows[0]["why"])


def write_rows(d, rows):
    with open(os.path.join(d, "decision_record.jsonl"), "w") as f:
        for r in rows:
            f.write(json.dumps(r) + "\n")


class FrontsBlock(unittest.TestCase):
    def setUp(self):
        self.d = tempfile.mkdtemp()

    def test_the_block_uses_the_runtimes_need_and_names_unknowns(self):
        write_rows(self.d, [
            {"by": "lane:units", "kind": "stretch_attack", "operation": "op_france", "states": [6], "attack_p": 0.63,
             "chosen": "hold", "hour": 1},
            {"by": "lane:units", "kind": "operation_phase", "operation": "op_france", "chosen": "Prepare", "hour": 1},
            {"by": "lane:air", "kind": "air_day", "superiority": {"hold_share": 0.6, "fought_regions": 1}, "hour": 2},
            {"by": "lane:units", "kind": "allocation", "hour": 3, "attack_ratio": 0.24, "stretches": [
                {"key": "6:FRA", "need": 16, "front": 3, "hold": 1, "attack": 0, "enemy": 60.5, "enemy_seen": 8.5,
                 "enemy_attack": 12.8},
                {"key": "9:BEL", "need": 4, "front": None, "hold": 0, "attack": 0, "enemy": None, "enemy_seen": 2,
                 "enemy_attack": 0}]}])
        fr = pk.fronts_view({"wars": ["FRA"]}, self.d)
        a, b = fr["stretches"]
        self.assertEqual((a["key"], a["need"], a["own_standing"], a["short"]), ("6:FRA", 16, 3, 13))
        self.assertEqual((a["odds"], a["operation"], a["phase"]), (0.63, "op_france", "Prepare"))
        self.assertTrue(a["supply"].startswith(pk.UNKNOWN) and a["air_share"].startswith(pk.UNKNOWN))
        self.assertTrue(b["own_standing"].startswith(pk.UNKNOWN) and b["odds"].startswith(pk.UNKNOWN))
        self.assertNotIn("short", b)
        self.assertEqual(fr["air"]["hold_share"], 0.6)

    def test_no_war_or_no_allocation_row_gives_no_block(self):
        self.assertIsNone(pk.fronts_view({"wars": []}, self.d))
        write_rows(self.d, [{"by": "lane:units", "kind": "hold"}])
        self.assertIsNone(pk.fronts_view({"wars": ["FRA"]}, self.d))


if __name__ == "__main__":
    unittest.main()
