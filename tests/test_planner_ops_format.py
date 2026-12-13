"""The live stream of 11 Dec (c9q-S1936, updates 82-83): the planner model's patches were refused for their format
("needs op ... and key": `path` in place of `key`; "add needs item": `value` in place of `item`), so nothing it
decided reached the plan. The two refused answers are the fixtures (shortened); the prompt now states each op's
exact shape, the validator takes the obvious near-misses, and a refused model patch gets one retry carrying the
refusal."""

import json
import os
import tempfile
import unittest

from hoi4_live.planner import budget, ledger, packet, store, update
from hoi4_live.planner import horizon as hz
from hoi4_live.planner import patch as pt

UPDATE_82 = {"summary": "Add light_tank_chassis_2 line", "reason": "horizon_low:production", "escalated": False,
             "ops": [{"op": "add", "path": "production",
                      "value": {"id": None, "equipment": "light_tank_chassis_2", "factories": 1, "remove": None}}]}
UPDATE_83 = {"summary": "Add light_tank_chassis_2 line", "reason": "horizon_low:production", "escalated": False,
             "ops": [{"op": "add", "key": "production",
                      "value": {"id": None, "equipment": "light_tank_chassis_2", "factories": 1, "remove": None}}]}
PLAN = {"production": [{"id": "p1", "equipment": "infantry_equipment_1", "factories": 10}]}


class NearMisses(unittest.TestCase):
    def test_the_two_refused_answers_apply(self):
        for p in (UPDATE_82, UPDATE_83):
            self.assertEqual(pt.shape_errors(p), [])
            out = pt.apply(PLAN, p)
            self.assertEqual(out["production"][-1], {"equipment": "light_tank_chassis_2", "factories": 1})
        self.assertEqual(UPDATE_82["ops"][0].get("key"), None)   # the model's answer itself is not changed

    def test_other_near_misses(self):
        p = {"ops": [{"action": "extend", "key": "focus_path", "value": ["F_b"]},
                     {"op": "remove", "path": "/production", "value": "p1"},
                     {"op": "set", "key": "politics_auto.order", "item": [1]}]}
        self.assertEqual(pt.shape_errors(p), [])
        out = pt.apply(dict(PLAN, focus_path=["F_a"], politics_auto={}), p)
        self.assertEqual((out["focus_path"], out["production"], out["politics_auto"]["order"]), (["F_a", "F_b"], [], [1]))

    def test_what_is_not_a_near_miss_stays_refused(self):
        self.assertTrue(pt.shape_errors({"ops": [{"op": "add", "key": "production", "value": "light_tank"}]}))
        self.assertTrue(pt.shape_errors({"ops": [{"op": "launch", "key": "production"}]}))

    def test_the_prompt_shows_every_op_with_an_example(self):
        text = packet.prompt("p.json", "a.json", False)
        for op in pt.OPS:
            self.assertIn('{"op": "%s", "key": ' % op, text)
        for field in ('"items": [', '"item": {', '"value": ', '"id": '):
            self.assertIn(field, text)


class Model:
    name = "model"

    def __init__(self, answers):
        self.answers, self.prompts = list(answers), []

    def propose(self, folder, escalated):
        with open(os.path.join(folder, "prompt.md")) as f:
            self.prompts.append(f.read())
        return {"patch": self.answers.pop(0), "seconds": 3.0, "tokens": 100, "role": "planner", "model": "m"}


class RetryOnce(unittest.TestCase):
    def run_with(self, answers):
        d = tempfile.mkdtemp()
        with open(os.path.join(d, "plan.json"), "w") as f:
            json.dump({"focus_path": ["F_a"]}, f)
        b = budget.Budget()
        m = Model(answers)
        u = update.Updater(d, store.PlanStore(d), ledger.Ledger(os.path.join(d, "planner", "ledger.jsonl")), b,
                           proposer=m)
        s = {"day": 10, "date": "1936.1.11", "focuses_done": []}
        entry = u.run([{"id": "horizon_low:focus", "kind": "horizon_low", "class": "detail", "domain": "focus"}], s,
                      hz.estimate({"focus_path": ["F_a"]}, s))
        return entry, m, b

    def test_a_refused_patch_is_retried_once_with_the_refusal(self):
        bad = {"summary": "x", "ops": [{"op": "grow", "key": "focus_path"}]}
        good = {"summary": "focus F_b", "ops": [{"op": "extend", "key": "focus_path", "items": ["F_b"]}]}
        entry, m, b = self.run_with([bad, good])
        self.assertEqual(len(m.prompts), 2)
        self.assertIn("REFUSED", m.prompts[1])
        self.assertIn("needs op", m.prompts[1])
        rec = entry["proposals"][-1]
        self.assertEqual(rec["ops_applied"], 1)              # the repaired op went in
        self.assertTrue(rec["result"].startswith("applied"), rec)
        self.assertIn("after repair", rec["result"])
        self.assertEqual(len(b.calls), 2)                     # the retry is counted in the budget

    def test_only_one_retry(self):
        bad = {"summary": "x", "ops": [{"op": "grow", "key": "focus_path"}]}
        entry, m, _b = self.run_with([bad, bad, bad])
        self.assertEqual(len(m.prompts), 2)


if __name__ == "__main__":
    unittest.main()
