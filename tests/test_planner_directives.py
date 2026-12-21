"""Directives (owner, 13 Dec): a typed sentence becomes a typed goal or constraint the layer re-plans around within
the game day; one rated a mistake gets an objection with numbers, is carried out only when repeated, and lapses
otherwise; play never waits. Invented country, tags and states."""

import json
import os
import tempfile
import unittest

from hoi4_live.planner import budget, directives as dv, ledger, store, update
from hoi4_live.planner import horizon as hz
from hoi4_live.planner import triggers as tg
from hoi4_live.planner.state import day_of

PLAN = {"_meta": {"version": 1}, "goals": [{"id": "g_a", "aim": "BBB capitulates", "done": "capitulated:BBB",
                                            "why": "x"}],
        "diplomacy": [{"id": "dip_ccc", "action": "declare_war", "target": "CCC", "when": "date >= 1940.1.1"}],
        "operations": [{"id": "op_bbb", "enemies": ["BBB"], "why": "x"}],
        "focus_path": ["AAA_a"], "war": {"enemies": ["BBB", "CCC"]}}


def snap(date, wars=("BBB",), divisions=40):
    return {"day": day_of(date), "date": date, "player": "AAA", "wars": list(wars), "wars_known": True,
            "armies": {"North": {"divisions": divisions}}, "controllers": {"7": "BBB"}, "factories_total": 60}


class Desk(unittest.TestCase):
    def setUp(self):
        self.run = tempfile.mkdtemp()
        with open(os.path.join(self.run, "plan.json"), "w") as f:
            json.dump(PLAN, f)
        self.notes = []
        self.desk = dv.Directives(self.run, note=self.notes.append, background=False)
        self.u = update.Updater(self.run, store.PlanStore(self.run),
                                ledger.Ledger(os.path.join(self.run, "planner", "l.jsonl")), budget.Budget())
        self.u.on_directive = self.desk.applied

    def step(self, s, events=()):
        plan, _ = store.PlanStore(self.run).read()
        evs = self.desk.step(plan, s, list(events))
        fired = tg.Triggers().evaluate(plan, s, {}, evs)
        entry = self.u.run(fired, s, hz.estimate(plan, s), {}, model=False) if fired else None
        return evs, fired, entry

    def test_a_directive_mid_war_changes_the_goal_within_the_game_day_and_says_what_changed(self):
        dv.submit(self.run, "take state 7 by 1940.3.1")
        evs, fired, entry = self.step(snap("1939.10.2"))
        self.assertEqual([t["kind"] for t in fired if t["kind"] == "directive"], ["directive"])
        self.assertIn("directive", tg.urgent_kinds(fired))
        self.assertEqual(entry["request"]["type"], "new_goals")              # the layer re-plans around it
        plan, _ = store.PlanStore(self.run).read()
        row = [g for g in plan["goals"] if g["id"].startswith("g_directive_")][0]
        self.assertEqual((row["done"], row["by"], row["source"]), ("controls_state:7", "1940.3.1", "owner"))
        rec = list(self.desk.state.values())[0]
        self.assertEqual(rec["status"], "applied")
        self.assertTrue(rec["result"].startswith("applied v"))
        self.assertTrue(any("applied" in n for n in self.notes))

    def test_a_directive_rated_a_mistake_gets_an_objection_and_lapses_unconfirmed(self):
        dv.submit(self.run, "declare war on DDD")
        evs, fired, entry = self.step(snap("1939.10.2"))
        rec = list(self.desk.state.values())[0]
        self.assertEqual(rec["status"], "objected")
        self.assertIn("40 divisions for 2 wars", rec["objections"][0]["why"])
        self.assertEqual([t for t in fired if t["kind"] == "directive"], [])  # nothing applied, play goes on
        self.assertIn("Repeat the instruction by 1939.10.04", self.notes[-1])
        self.step(snap("1939.10.3"))
        self.assertEqual(rec["status"], "objected")
        self.step(snap("1939.10.4"))
        self.assertEqual(rec["status"], "lapsed")
        self.assertIn("lapsed", self.notes[-1])
        plan, _ = store.PlanStore(self.run).read()
        self.assertNotIn("DDD", plan["war"]["enemies"])

    def test_the_repeated_instruction_is_carried_out_over_the_objection(self):
        dv.submit(self.run, "declare war on DDD")
        self.step(snap("1939.10.2"))
        dv.submit(self.run, "Declare war on DDD!")
        evs, fired, entry = self.step(snap("1939.10.3"))
        rec = list(self.desk.state.values())[0]
        self.assertEqual(rec["status"], "applied")
        plan, _ = store.PlanStore(self.run).read()
        self.assertIn("DDD", plan["war"]["enemies"])
        self.assertIn("DDD", [r["target"] for r in plan["diplomacy"] if r["action"] == "declare_war"])
        self.assertTrue(any("over the objection" in n for n in self.notes))

    def test_a_constraint_takes_out_the_rows_it_forbids(self):
        evs, fired, entry = self.step(snap("1939.10.2"), [{"kind": "revision_requested", "detail": {
            "reason": "direct: do not declare war on CCC"}}])
        plan, _ = store.PlanStore(self.run).read()
        # the run's plan is the approved plan: its declaration row stays on its date (a directive may come from the
        # player's model through hoi4_plan request_revision); the refusal names the row, the constraint goes in
        self.assertEqual([r["id"] for r in plan["diplomacy"]], ["dip_ccc"])
        why = json.dumps([p.get("op_results") for p in entry["proposals"] if p.get("proposer") == "directive"])
        self.assertIn("approved plan row changed: diplomacy:dip_ccc removed", why)
        self.assertNotIn("CCC", plan["war"]["enemies"])
        c = [v for k, v in plan["constraints"].items() if k.startswith("directive.")][0]
        self.assertEqual(c["value"]["forbid"], ["declare_war:CCC"])

    def test_a_model_reads_what_the_grammar_cannot_and_every_field_is_checked(self):
        answers = [{"type": "goal", "summary": "s", "goal": {"aim": "a", "done": "controls_state:7", "by": "soon"}},
                   {"type": "goal", "summary": "hold the north", "goal": {"aim": "hold", "done": "controls_state:7",
                                                                         "by": None, "assumes": ["factories:AAA >= 30"]}}]
        self.desk.model = lambda folder: answers.pop(0)
        dv.submit(self.run, "make sure the northern province stays ours")
        self.step(snap("1939.10.2"))
        rec = list(self.desk.state.values())[0]
        self.assertEqual(rec["status"], "refused")
        self.assertIn("goal.by: 'soon' is not a date", rec["errors"][0])
        dv.submit(self.run, "keep the north, please")
        self.step(snap("1939.10.2"))
        self.assertEqual(sorted(r["status"] for r in self.desk.state.values()), ["applied", "refused"])

    def test_no_model_and_no_form_is_told_not_guessed(self):
        dv.submit(self.run, "be clever")
        self.step(snap("1939.10.2"))
        self.assertEqual(list(self.desk.state.values())[0]["status"], "refused")


if __name__ == "__main__":
    unittest.main()
