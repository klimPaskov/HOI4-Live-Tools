"""Coordinator 9, 11 Dec 16:28 (B): a leg that declared on time and then held its attacking armies without executing
lines all war must come out of the post-mortem as a finding, a lesson in the learned store and a measured row the
lookback (and so the stage packet) admits it on; the planner's and the stage writer's journals enter the store as
events. Invented run, names and numbers."""

import json
import os
import shutil
import tempfile
import unittest

from hoi4_live.observe import postmortem as P
from hoi4_live.planner import lookback


def army(name, kind, executing):
    plan = [{"id": 1, "kind": kind, "executing": executing, "states": [5]}] if kind else []
    return {"army": name, "division_count": 10, "plan": plan, "plan_executing": executing}


class OperationIdle(unittest.TestCase):
    def setUp(self):
        self.root = tempfile.mkdtemp()
        self.run = os.path.join(self.root, "legx")
        os.makedirs(os.path.join(self.run, "planner"))
        os.makedirs(os.path.join(self.run, "stage"))
        with open(os.path.join(self.run, "plan.json"), "w") as f:
            json.dump({"_meta": {"tag": "XXA"}, "operations": [
                {"id": "op_west", "enemies": ["XXB"], "formations": [{"army": "North"}, {"army": "South"}]},
                {"id": "op_quiet", "enemies": ["XXC"], "formations": [{"army": "East"}]}]}, f)
        with open(os.path.join(self.run, "calls.jsonl"), "w") as f:
            for i, d in enumerate(["1940.05.10.01", "1940.05.20.01", "1940.06.01.01"]):
                f.write(json.dumps({"tool": "hoi4_overview", "utc": 10 * i, "body": {"date": {"text": d}}}) + "\n")
                f.write(json.dumps({"tool": "hoi4_armies", "utc": 10 * i + 1, "body": {"armies": [
                    army("Army 1", "front", False), army("Army 2", "front", False),
                    army("Army 3", "area_defense", False), army("Army 4", None, False)]}}) + "\n")
        with open(os.path.join(self.run, "planner", "journal.jsonl"), "w") as f:
            f.write(json.dumps({"update": 1, "date": "1940.05.12", "day": 1, "triggers": ["operation_failing:op_west"],
                                "escalated": True, "proposals": [{"role": "strategist", "model": "m", "tokens": 9,
                                                                   "summary": "re-plan the west", "result": "no change"}]})
                    + "\n")
        with open(os.path.join(self.run, "stage", "journal.jsonl"), "w") as f:
            f.write(json.dumps({"seq": 1, "event": "handed_in", "summary": "western stage", "t": 5.0}) + "\n")
        self.store = os.path.join(self.root, "learned")

    def tearDown(self):
        shutil.rmtree(self.root, ignore_errors=True)

    def test_the_idle_operation_is_a_finding_a_lesson_and_a_measured_row(self):
        ops = P.operations_idle(self.run)
        by = {o["op"]: o for o in ops}
        self.assertTrue(by["op_west"]["idle"])
        self.assertEqual(by["op_west"]["attack_armies_max"], 2)
        self.assertEqual(by["op_west"]["executing_max"], 0)
        self.assertNotIn("op_quiet", by)          # never at war / never failing: not measured
        f = P.operation_findings(ops)
        self.assertEqual([(x["severity"], x["kind"]) for x in f], [("high", "operation_idle")])
        written = P.write_operation_lessons(self.run, ops, self.store, tag="XXA")
        le = json.load(open(written[0]))
        self.assertEqual(le["situation"]["code"], "operation_idle:op_west")
        self.assertEqual(le["outcome"], "failed")
        # the lookback measures it and admits the lesson
        pms = [("legx", {"operations": ops}, {})]
        rows = lookback.operations_measured(pms)
        self.assertEqual(rows[("operation_idle", "op_west")][:2], [0, 1])
        adm, _q, _s = lookback.lessons(self.store, {}, "XXA", ["legx"], subjects={"analytics": rows})
        self.assertEqual([a["id"] for a in adm], [le["id"]])

    def test_planner_and_stage_journals_are_store_events(self):
        from hoi4_live.analytics.importers import live_run
        self.assertIn(("planner/journal.jsonl", "planner"), live_run.EVENT_LOGS)
        self.assertIn(("stage/journal.jsonl", "stage"), live_run.EVENT_LOGS)
        k, h, _u = live_run.event_fields("planner", {"date": "1940.05.12", "escalated": True})
        self.assertEqual(k, "planner.escalated")
        self.assertIsNotNone(h)
        self.assertEqual(live_run.event_fields("stage", {"event": "handed_in", "t": 5.0})[0], "stage.handed_in")


if __name__ == "__main__":
    unittest.main()


class QueueLegsAreLookbackRuns(unittest.TestCase):
    """The queue runner's legs carry request.json, not run_spec.json: the lookback never read them."""

    def test_a_leg_with_request_json_is_a_run_of_its_tag(self):
        root = tempfile.mkdtemp()
        try:
            os.makedirs(os.path.join(root, "legy"))
            with open(os.path.join(root, "legy", "request.json"), "w") as f:
                json.dump({"tag": "XXA", "mode": "fair"}, f)
            self.assertEqual([n for n, _p in lookback.runs_for([root], "XXA")], ["legy"])
            self.assertEqual(P.run_tag(os.path.join(root, "legy")), "XXA")
        finally:
            shutil.rmtree(root, ignore_errors=True)
