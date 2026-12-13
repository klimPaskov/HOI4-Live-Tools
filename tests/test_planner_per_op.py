"""A model's patch is judged per operation (stream 2, 11-12 Dec: 29 whole patches died at the gates for a few bad
fields): valid ops go in, refused ops carry a reason the model sees in one repair round; the budget spends the hour
by value and urgency and says why it skipped; the computed default never waits for a model (F4). Invented names."""

import json
import os
import tempfile
import threading
import unittest

from hoi4_live.planner import budget, gates, ledger, store, update
from hoi4_live.planner import horizon as hz
from hoi4_live.planner import patch as pt
from hoi4_live.planner import triggers as tg

PLAN = {"_meta": {"version": 1}, "focus_path": ["F_a"], "focus_fallback": [],
        "production": [{"equipment": "rifle_1", "factories": 4}], "war": {"enemies": ["AAA"]},
        "goal": {"summary": "win"}, "politics": [{"id": "pol_1", "idea": "I_x"}], "checkpoints": []}
SNAP = {"day": 700000, "date": "1940.1.1", "focuses_done": ["F_a"], "research_done": [], "slots": 0}

MIXED = {"summary": "mixed", "reason": "r", "ops": [
    {"op": "extend", "key": "focus_path", "items": ["F_b"]},                 # fine
    {"op": "set", "key": "war.enemies", "value": ["BBB"]},                   # strategy key, not escalated
    {"op": "remove", "key": "politics", "id": "pol_9"},                      # no such id
    {"op": "add", "key": "production", "item": {"equipment": "gun_1", "factories": 2}},   # fine
    {"op": "frobnicate", "key": "production"}]}                              # no such op


class Model:
    name = "model"

    def __init__(self, answers):
        self.answers, self.prompts = list(answers), []

    def propose(self, folder, escalated):
        with open(os.path.join(folder, "prompt.md")) as f:
            self.prompts.append(f.read())
        return {"patch": self.answers.pop(0) if self.answers else None, "seconds": 2.0, "tokens": 100,
                "role": "planner", "model": "m"}


def updater(d, proposer, tools=None, b=None):
    u = update.Updater(d, store.PlanStore(d), ledger.Ledger(os.path.join(d, "planner", "ledger.jsonl")),
                       b or budget.Budget(), proposer=proposer)
    u.tools = tools
    return u


def write_plan(d, plan=PLAN):
    with open(os.path.join(d, "plan.json"), "w") as f:
        json.dump(plan, f)


TRIG = [{"id": "schedule", "kind": "schedule", "class": "detail", "why": "x", "evidence": {}}]


class PerOp(unittest.TestCase):
    def setUp(self):
        self.d = tempfile.mkdtemp()
        write_plan(self.d)

    def test_apply_each_keeps_the_valid_ops(self):
        cand, rows, rep = gates.run_each(PLAN, MIXED, SNAP, TRIG, {}, hz.Costs())
        self.assertEqual([r["ok"] for r in rows], [True, False, False, True, False])
        self.assertIn("war.enemies is a strategy key", rows[1]["why"])
        # an escalated patch with a reason may change it; the invariants still judge each op
        esc, rows2 = pt.apply_each(PLAN, dict(MIXED, escalated=True))
        self.assertEqual(esc["war"]["enemies"], ["BBB"])
        self.assertIn("ids there: pol_1", rows[2]["why"])    # the model sees what it could have named
        self.assertEqual(cand["focus_path"], ["F_a", "F_b"])
        self.assertEqual(cand["war"]["enemies"], ["AAA"])
        self.assertTrue(any(e["equipment"] == "gun_1" for e in cand["production"]))

    def test_the_update_applies_the_valid_ops_and_repairs_the_rest_once(self):
        fix = {"summary": "fix", "ops": [{"op": "remove", "key": "politics", "id": "pol_1"}]}
        m = Model([MIXED, fix])
        entry = updater(self.d, m).run(TRIG, SNAP, hz.estimate(PLAN, SNAP))
        rec = entry["proposals"][-1]
        self.assertEqual(len(m.prompts), 2)
        self.assertIn("REFUSED", m.prompts[1])
        self.assertIn("APPLIED", m.prompts[1])
        self.assertEqual((rec["ops_applied"], rec["ops_refused"]), (3, 3))
        self.assertTrue(rec["result"].startswith("applied v2 (3 of 6 ops, 1 after repair)"), rec["result"])
        plan, _ = store.PlanStore(self.d).read()
        self.assertEqual(plan["politics"], [])
        self.assertEqual(plan["focus_path"], ["F_a", "F_b"])

    def test_tool_gates_refuse_only_the_ops_behind_the_new_errors(self):
        runs = []

        def runner(argv):
            with open(argv[3]) as f:
                plan = json.load(f)
            runs.append(argv[2])
            bad = any(e.get("equipment") == "gun_1" for e in plan.get("production") or [])
            if "validate_plan.py" in argv[2]:
                lines = ["error: production[1] gun_1: no such equipment in the game files"] if bad else []
                return 0, "\n".join(lines + ["checked: x; %d error(s), 0 warning(s)" % len(lines)])
            return 0, json.dumps({"findings": []})
        tools = gates.ToolGates("/nowhere", runner=runner)
        patch = {"summary": "s", "ops": [MIXED["ops"][0], MIXED["ops"][3]]}
        cand, rows, rep = gates.run_each(PLAN, patch, SNAP, TRIG, {}, hz.Costs(), tools=tools)
        self.assertEqual([r["ok"] for r in rows], [True, False])
        self.assertIn("gun_1: no such equipment", rows[1]["why"])
        self.assertEqual(cand["focus_path"], ["F_a", "F_b"])
        self.assertLessEqual(len(runs), 6)                   # incumbent, candidate, the plan without the suspects

    def test_a_patch_with_every_op_refused_is_recorded_per_op(self):
        bad = {"ops": [MIXED["ops"][1], MIXED["ops"][4]]}
        entry = updater(self.d, Model([bad, {"ops": []}])).run(TRIG, SNAP, hz.estimate(PLAN, SNAP))
        rec = entry["proposals"][-1]
        self.assertTrue(rec["result"].startswith("refused: every op"), rec)
        self.assertEqual(len(rec["op_results"]), 2)


class Budget(unittest.TestCase):
    def test_value_and_urgency(self):
        now = [0.0]
        b = budget.Budget(clock=lambda: now[0], max_calls=4)
        for _ in range(3):
            b.record(10, 100)
        ok, why, info = b.decide(TRIG)                       # 75% used: a schedule update (value 2) waits
        self.assertFalse(ok)
        self.assertIn("value 2", why)
        self.assertIn("next answer", why)
        ok, _, _ = b.decide([{"id": "c", "kind": "checkpoint_due", "why": "checkpoint c missed: x"}])
        self.assertTrue(ok)                                  # a missed checkpoint (value 6) may go to 150%
        self.assertFalse(b.decide([{"id": "c", "kind": "checkpoint_due", "why": "checkpoint c is due"}])[0])
        for _ in range(10):
            b.record(10, 100)
        for kind in tg.URGENT:
            ok, why, info = b.decide([{"id": kind, "kind": kind}])
            self.assertTrue(ok, kind)
            self.assertTrue(why.startswith("urgent"))
        now[0] += 3601
        self.assertTrue(b.decide(TRIG)[0])


class Slow:
    """A model that answers only when released: the default must be in before it answers."""
    name = "model"

    def __init__(self):
        self.release = threading.Event()
        self.started = threading.Event()

    def propose(self, folder, escalated):
        self.started.set()
        self.release.wait(5)
        return {"patch": {"ops": []}, "seconds": 1.0, "tokens": 1, "role": "planner"}


class NothingWaits(unittest.TestCase):
    def test_the_default_is_in_before_the_model_answers(self):
        d = tempfile.mkdtemp()
        write_plan(d, dict(PLAN, focus_path=["F_a"]))
        snap = dict(SNAP, focus_states={"F_b": "available"}, focus=None)
        m = Slow()
        u = updater(d, m)
        trig = [{"id": "horizon_low:focus", "kind": "horizon_low", "domain": "focus", "class": "detail", "why": "x",
                 "evidence": {}}]
        t = threading.Thread(target=u.run, args=(trig, snap, hz.estimate(PLAN, snap)))
        t.start()
        self.assertTrue(m.started.wait(5))
        plan, _ = store.PlanStore(d).read()
        self.assertIn("F_b", plan["focus_path"])            # applied while the model still thinks
        m.release.set()
        t.join(5)
        with open(os.path.join(d, "planner", "journal.jsonl")) as f:
            entry = json.loads(f.readline())
        self.assertIn("default_s", entry["latency"])
        self.assertIn("model_s", entry["latency"])


class Health(unittest.TestCase):
    """A call that fails is counted, visible and retried within a budget (health.json, entry["retried"])."""

    def test_failed_answers_are_counted_and_their_triggers_retried_twice(self):
        d = tempfile.mkdtemp()
        write_plan(d)

        class Bad(Model):
            def propose(self, folder, escalated):
                return {"patch": None, "seconds": 3.0, "role": "planner", "note": "DeepSeek: the answer is not JSON"}
        u = updater(d, Bad([]))
        got = [u.run(TRIG, dict(SNAP, day=SNAP["day"] + i), hz.estimate(PLAN, SNAP)) for i in range(4)]
        self.assertEqual([len(e.get("retried") or []) for e in got], [len(TRIG), len(TRIG), 0, 0])
        self.assertEqual(got[0]["proposals"][-1]["failure"], "format")
        with open(os.path.join(d, "planner", "health.json")) as f:
            h = json.load(f)
        self.assertEqual(h["no_patch:format"], 4)
        self.assertEqual(h["calls"], 4)
        self.assertEqual(h["retried"], 2 * len(TRIG))


class IdKeys(unittest.TestCase):
    def test_every_list_whose_items_the_schema_requires_an_id_for_gets_one_on_add(self):
        """stream 2 replay with the planning tools: 72 refused ops were decision_rules adds with no id."""
        from hoi4_live.planner import patch as pt
        root = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
        with open(os.path.join(root, "skills", "hoi4-campaign-playbook", "plan.schema.json")) as f:
            d = json.load(f)
        defs = d.get("definitions") or d.get("$defs") or {}

        def res(v):
            return defs.get(v["$ref"].split("/")[-1], {}) if isinstance(v, dict) and "$ref" in v else v
        need = {k for k, v in d["properties"].items() if isinstance(res(v), dict) and
                isinstance(res(res(v).get("items")), dict) and "id" in (res(res(v)["items"]).get("required") or [])}
        self.assertEqual(need - set(pt.ID_KEYS), set())


if __name__ == "__main__":
    unittest.main()
