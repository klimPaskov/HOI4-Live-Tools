"""A model answer is judged against the game as read when it is applied, not as it was when its packet was built
(CAMP39, 77f03a32: an answer built on 1939.09.03 went in about 150 game days later and still said "finish Poland").
A capitulation and an idle army at war are triggers that reach the model, also while its lane is busy."""
import json
import os
import tempfile
import unittest

from hoi4_live.planner import budget, ledger, store, update
from hoi4_live.planner import horizon as hz
from hoi4_live.planner import triggers as tg
from hoi4_live.planner import warfacts as wf
from hoi4_live.planner.state import day_of

from tests.test_planner_update import PLAN, FakeModel, low_triggers, snap
from tests.test_planner_war_facts import builder, reads


def war_snap(day, capitulated=(), wars=("ETH",)):
    return snap(day=day, date="x", wars=list(wars), wars_known=True, capitulated=list(capitulated))


class StaleAnswer(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.run_dir = self.tmp.name
        with open(os.path.join(self.run_dir, "plan.json"), "w") as f:
            json.dump(PLAN, f)

    def tearDown(self):
        self.tmp.cleanup()

    def updater(self, proposer, now):
        u = update.Updater(self.run_dir, store.PlanStore(self.run_dir),
                           ledger.Ledger(os.path.join(self.run_dir, "planner", "ledger.jsonl")),
                           budget.Budget(), proposer=proposer)
        u.now = lambda: now
        return u

    def urgent(self):
        return [{"id": "war_changed:x", "kind": "war_changed", "class": "strategy", "why": "x", "evidence": {}}]

    def test_an_answer_about_an_enemy_that_capitulated_meanwhile_is_not_applied_and_asked_again(self):
        s = war_snap(day_of("1936.11.01"))
        answer = {"summary": "finish ETH", "reason": "ETH still fights",
                  "ops": [{"op": "extend", "key": "focus_path", "items": ["F_d"]}]}
        now = war_snap(s["day"] + 12, capitulated=["ETH"])
        u = self.updater(FakeModel(answer), now)
        entry = u.run(self.urgent(), s, hz.estimate(PLAN, s))
        rec = [p for p in entry["proposals"] if p.get("proposer") == "model"][-1]
        self.assertTrue(rec["result"].startswith("stale"), rec)
        self.assertEqual(rec["stale"]["premises"][0]["premise"], "enemy_capitulated")
        self.assertNotIn("model", entry.get("applied_by") or [])
        plan, _ = store.PlanStore(self.run_dir).read()
        self.assertNotIn("F_d", plan["focus_path"])
        self.assertEqual([t["id"] for t in u.reask], ["war_changed:x"])          # asked again
        self.assertEqual(entry["latency"]["game_days"], 12)                       # packet -> apply, game days
        with open(os.path.join(self.run_dir, "planner", "journal.jsonl")) as f:
            row = json.loads(f.readlines()[-1])
        self.assertEqual(row["latency"]["game_days"], 12)
        self.assertIn("stale", row)

    def test_an_answer_older_than_the_plan_allows_is_refused_and_a_fresh_one_goes_in(self):
        s = war_snap(day_of("1936.11.01"))
        answer = {"summary": "focus F_d", "ops": [{"op": "extend", "key": "focus_path", "items": ["F_d"]}]}
        plan = dict(PLAN, planner_rules={"stale_answer_days": 5})
        with open(os.path.join(self.run_dir, "plan.json"), "w") as f:
            json.dump(plan, f)
        entry = self.updater(FakeModel(answer), war_snap(s["day"] + 6)).run(self.urgent(), s, hz.estimate(plan, s))
        rec = [p for p in entry["proposals"] if p.get("proposer") == "model"][-1]
        self.assertEqual(rec["stale"]["premises"][0]["premise"], "too_old")
        self.assertEqual(rec["stale"]["max_days"], 5)
        with open(os.path.join(self.run_dir, "plan.json"), "w") as f:
            json.dump(plan, f)
        entry = self.updater(FakeModel(answer), war_snap(s["day"] + 3)).run(self.urgent(), s, hz.estimate(plan, s))
        self.assertIn("model", entry["applied_by"], entry["proposals"])
        self.assertEqual(entry["latency"]["game_days"], 3)

    def test_premises_ignore_a_far_war_the_answer_does_not_name(self):
        a = war_snap(1, wars=["FRA"])
        b = war_snap(2, wars=["FRA", "BRM"])
        self.assertEqual(wf.premises(a, b, {"ops": [{"key": "x", "value": "FRA"}]}), [])
        self.assertEqual(wf.premises(a, b, {"ops": [{"key": "x", "value": "BRM"}]})[0]["premise"], "war_changed")


class WarTriggers(unittest.TestCase):
    def test_a_capitulation_fires_once_and_is_urgent_for_the_model(self):
        t = tg.Triggers()
        snapshot = builder("1939.12.20").snapshot()
        fired = t.evaluate({}, snapshot, {}, [])
        cap = [x for x in fired if x["kind"] == "enemy_capitulated"]
        self.assertEqual([x["id"] for x in cap], ["enemy_capitulated:POL"])
        self.assertIn("enemy_capitulated", tg.URGENT)
        self.assertIn("enemy_capitulated", tg.MODEL_LANE)
        self.assertFalse([x for x in t.evaluate({}, snapshot, {}, []) if x["kind"] == "enemy_capitulated"])

    def test_the_idle_army_fires_after_the_plans_days(self):
        t = tg.Triggers()
        snapshot = builder("1939.12.20").snapshot()
        plan = {"planner_rules": {"idle_days": 10, "idle_share": 0.5}}
        self.assertFalse([x for x in t.evaluate(plan, snapshot, {}, []) if x["kind"] == "army_idle"])
        later = dict(snapshot, day=snapshot["day"] + 10)
        got = [x for x in t.evaluate(plan, later, {}, []) if x["kind"] == "army_idle"]
        self.assertEqual(len(got), 1)
        self.assertGreater(got[0]["evidence"]["divisions"], 90)
        self.assertIn("army_idle", tg.MODEL_LANE)


class ModelLane(unittest.TestCase):
    def test_a_capitulation_seen_while_the_model_lane_is_busy_is_asked_when_it_is_free(self):
        from hoi4_live.planner.worker import PlannerWorker
        with tempfile.TemporaryDirectory() as d:
            with open(os.path.join(d, "plan.json"), "w") as f:
                json.dump({"_meta": {"version": 1}, "checkpoints": []}, f)
            w = PlannerWorker(d, call=lambda n, a: ("no", None), background=False)
            ran = []
            w._update = lambda fired, snap, h, pstate, model=True: ran.append(
                (model, [t["id"] for t in fired])) or {}
            w.busy = lambda: True
            w.fast_busy = lambda: True          # the fast lane busy too: nothing but the queue may carry it
            for dt in ("1939.09.10", "1939.12.20"):
                r = reads(dt)
                w.state._set_date(r["date"])
                w.state.feed("hoi4_armies", r["hoi4_armies"])
                w.state.feed("hoi4_wars", r["hoi4_wars"])
                w.step(wait=True)
            self.assertEqual([t["id"] for t in w.model_queue], ["enemy_capitulated:POL"])
            w.busy = lambda: False
            w.step(wait=True)
            self.assertTrue(any(m and "enemy_capitulated:POL" in ids for m, ids in ran), ran)
            self.assertEqual(w.model_queue, [])


if __name__ == "__main__":
    unittest.main()
