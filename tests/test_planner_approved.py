"""The approved plan keeps its dates and rows for the whole run (owner, 16 Dec 14:08: the plan's dates and rows stay;
fixes go into the runtime). The recorded case, CAMP39 c5cd11ea 1618: the drift moved the hold phase's exit and the
next phase's entry, both "date >= 1940.5.10", to 1941.04.23 over seven shifts (a missed checkpoint moved to today was
missed again), and the next phase was never entered while its war ran. Invented country and row names; the dates and
the shape are the recorded ones."""

import json
import os
import shutil
import tempfile
import unittest

from hoi4_live.planner import adapt, budget, gates, ledger, store, update
from hoi4_live.planner import horizon as hz
from hoi4_live.planner import patch as pt
from hoi4_live.planner.state import day_of

WEST = "date >= 1940.5.10"


def campaign_plan():
    declare = []
    for tag, date in (("BBB", "1939.9.1"), ("CCC", "1940.4.9"), ("DDD", "1940.5.10"), ("EEE", "1940.5.10"),
                      ("FFF", "1940.5.10")):
        declare.append({"id": "dip_declare_%s" % tag.lower(), "action": "declare", "target": tag,
                        "when": {"all": ["date >= %s" % date, "wargoal_against:%s" % tag]},
                        "expect": date, "latest": date})
    return {
        "_meta": {"tag": "AAA", "source": "strategist"},
        "diplomacy": declare,
        "phases": [{"id": "P2_first_war", "enter": "date >= 1939.9.1", "exit": "date >= 1939.11.1"},
                   {"id": "P3_west_hold", "enter": "date >= 1939.11.1", "exit": WEST},
                   {"id": "P4_west_attack", "enter": WEST, "exit": "date >= 1940.8.1"}],
        "checkpoints": [{"id": "cp_force_1939", "by": "1939.9.20", "must": ["factories:AAA >= 200"]},
                        {"id": "cp_force_1940", "by": "1940.2.23", "must": ["factories:AAA >= 260"]}],
        "goals": [{"id": "g_west", "aim": "take the west", "done": "controls_state:9", "by": "1940.7.1"}],
        "focus_deadlines": {"AAA_west": "1940.3.1"},
    }


def dated(plan):
    return {(k, r["id"]): {f: r.get(f) for f in ("when", "enter", "exit", "by", "expect", "latest")}
            for k in ("diplomacy", "phases", "checkpoints", "goals") for r in plan.get(k) or []}


class ApprovedRunTests(unittest.TestCase):
    """The 1618 sequence through the updater: every update finds the state late, nothing approved moves."""

    def setUp(self):
        self.run_dir = tempfile.mkdtemp()
        self.addCleanup(shutil.rmtree, self.run_dir, True)
        self.plan = campaign_plan()
        with open(os.path.join(self.run_dir, "plan.json"), "w") as f:
            json.dump(self.plan, f)

    def test_the_1618_sequence_leaves_the_west_phases_and_every_declaration_on_its_date(self):
        st = store.PlanStore(self.run_dir)
        u = update.Updater(self.run_dir, st, ledger.Ledger(os.path.join(self.run_dir, "planner", "ledger.jsonl")),
                           budget.Budget())
        pstate = {"strategy": {"checkpoint_unmet": {"cp_force_1939": True, "cp_force_1940": True}}}
        # the dates of the recorded shifts (planner/journal.jsonl of the 1618 run), the state measured late each time
        for date in ("1939.10.25", "1939.12.13", "1940.1.15", "1940.3.30", "1940.6.3", "1940.8.7", "1940.9.13"):
            snap = {"day": day_of(date), "date": date, "player": "AAA", "factories_total": 150, "wars": ["BBB"]}
            entry = u.run([], snap, hz.estimate(st.read()[0], snap), pstate, model=False)
            self.assertNotIn("adapt", [p.get("proposer") for p in entry["proposals"]
                                       if str(p.get("result", "")).startswith("applied")])
        end, _ = st.read()
        self.assertEqual(dated(end), dated(self.plan))
        self.assertEqual(end["phases"][1]["exit"], WEST)
        self.assertEqual(end["phases"][2]["enter"], WEST)
        self.assertEqual(adapt.approved_changes(adapt.approved(end), end), [])
        # the record is a note on the plan, not a plan version
        self.assertNotIn("version", end["_meta"])
        # the lateness is a reading: in the date record and in the planner's packet
        with open(os.path.join(self.run_dir, "planner", "date_moves.jsonl")) as f:
            kinds = [json.loads(line)["kind"] for line in f]
        self.assertIn("lateness", kinds)
        self.assertNotIn("declaration_moved", kinds)
        with open(os.path.join(self.run_dir, "planner", "update-4", "packet.full.json")) as f:
            packet = json.load(f)
        self.assertGreaterEqual(packet["lateness"]["days"], adapt.MIN_DRIFT)

    def test_the_record_survives_a_restart(self):
        st = store.PlanStore(self.run_dir)
        u = update.Updater(self.run_dir, st, ledger.Ledger(os.path.join(self.run_dir, "planner", "l.jsonl")),
                           budget.Budget())
        plan, _ = u._approved()
        first = adapt.approved(plan)
        self.assertIn("phases:P4_west_attack", first)
        again = update.Updater(self.run_dir, st, ledger.Ledger(os.path.join(self.run_dir, "planner", "l.jsonl")),
                               budget.Budget())
        self.assertEqual(adapt.approved(again._approved()[0]), first)


class ApprovedGateTests(unittest.TestCase):
    """The second line: the gates refuse any candidate that moves, shifts or removes an approved row."""

    def setUp(self):
        self.plan = adapt.with_approved(campaign_plan())
        self.snap = {"day": day_of("1940.3.30"), "date": "1940.3.30"}

    def test_a_model_patch_moving_a_date_is_refused_naming_the_row(self):
        phases = json.loads(json.dumps(self.plan["phases"]))
        phases[2]["enter"] = "date >= 1941.4.27"
        patch = {"summary": "s", "reason": "late", "escalated": True,
                 "ops": [{"op": "set", "key": "phases", "value": phases}]}
        cand = pt.apply(self.plan, patch)
        errs = gates.invariants(self.plan, cand, patch, self.snap)
        self.assertTrue(any("phases:P4_west_attack enter" in e for e in errs), errs)
        _, results = pt.apply_each(self.plan, patch, check=lambda a, b, p: gates.invariants(a, b, p, self.snap))
        self.assertFalse(results[0]["ok"])

    def test_a_shift_marker_and_a_removed_declaration_are_refused(self):
        dip = json.loads(json.dumps(self.plan["diplomacy"]))
        dip[2]["prior_source"] = "researched 1940.5.10, moved 30 days: late"
        patch = {"summary": "s", "reason": "late", "escalated": True,
                 "ops": [{"op": "set", "key": "diplomacy", "value": dip},
                         {"op": "remove", "key": "diplomacy", "id": "dip_declare_fff"}]}
        _, results = pt.apply_each(self.plan, patch, check=lambda a, b, p: gates.invariants(a, b, p, self.snap))
        self.assertEqual([r["ok"] for r in results], [False, False])
        self.assertIn("diplomacy:dip_declare_ddd prior_source", results[0]["why"])
        self.assertIn("diplomacy:dip_declare_fff removed", results[1]["why"])

    def test_other_adaptations_still_pass(self):
        # a new goal row, a why note on an approved row, and a re-plan rule are not date moves
        goals = json.loads(json.dumps(self.plan["goals"]))
        goals[0]["why"] = "[assumption broken 1940.3.30: x]"
        patch = {"summary": "s", "reason": "new ground", "escalated": True,
                 "ops": [{"op": "set", "key": "goals", "value": goals},
                         {"op": "add", "key": "goals", "item": {"id": "g_new", "aim": "a", "done": "x", "by": "1940.9.1"}},
                         {"op": "add", "key": "decision_rules", "item": {"id": "dr_new", "decision": "d",
                                                                         "when": "date >= 1940.3.30"}}]}
        _, results = pt.apply_each(self.plan, patch, check=lambda a, b, p: gates.invariants(a, b, p, self.snap))
        self.assertTrue(all(r["ok"] for r in results), results)


class GeneratedPlanTests(unittest.TestCase):
    """A plan the planner generated (no approved record) and the rows it adds during a run still adapt, and one
    lateness is counted once."""

    def test_a_generated_plan_adapts_without_the_feedback_loop(self):
        plan = campaign_plan()
        plan.pop("_meta")
        pstate = {"strategy": {"checkpoint_unmet": {"cp_force_1940": True}}}
        start = day_of("1939.8.14")
        snap = {"day": day_of("1940.3.30"), "date": "1940.3.30", "player": "AAA", "factories_total": 150}
        patch, _ = adapt.adapt(plan, snap, None, [], pstate, since=start)
        self.assertIsNotNone(patch)
        moved = pt.apply(plan, patch)
        self.assertNotEqual(dated(moved)[("phases", "P4_west_attack")], dated(plan)[("phases", "P4_west_attack")])
        # the moved checkpoint comes due again unmet: its lateness was answered once, nothing moves again
        for later in (60, 120):
            s2 = dict(snap, day=snap["day"] + later)
            self.assertEqual(adapt.drift(moved, s2, pstate, since=snap["day"]), (0, []))
            self.assertIsNone(adapt.adapt(moved, s2, None, [], pstate, since=snap["day"])[0])

    def test_rows_added_during_the_run_adapt_beside_the_kept_ones(self):
        plan = adapt.with_approved(campaign_plan())
        plan["goals"] = plan["goals"] + [{"id": "g_stage", "aim": "a", "done": "x", "by": "1940.6.1",
                                          "source": "stage"}]
        pstate = {"strategy": {"checkpoint_unmet": {"cp_force_1940": True}}}
        snap = {"day": day_of("1940.3.30"), "date": "1940.3.30", "player": "AAA", "factories_total": 150}
        patch, _ = adapt.adapt(plan, snap, None, [], pstate)
        moved = pt.apply(plan, patch)
        self.assertEqual(adapt.approved_changes(adapt.approved(plan), moved), [])
        self.assertNotEqual(moved["goals"][1]["by"], "1940.6.1")
        self.assertEqual(gates.invariants(plan, moved, patch, snap), [])


if __name__ == "__main__":
    unittest.main()
