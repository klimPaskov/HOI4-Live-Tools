"""The strategist can re-aim the war (CAMP39 389ab5cb, audit AU9 faults 1, 4 and 7) inside the run's working plan.

The standing plan and what the plan producers emit do not change (owner, 16 Dec 2026 14:08: the historical dates stay,
nothing is re-timed); the planner adapts only RUN/plan.json, the copy the campaign bed cuts from the standing file.

Rows from the record c10/battery/out/v1203-c9int-389ab5cb-loop-campaign39-1216/CAMP39-v1203:
  plan.cut.json dip_declare_hol/bel/lux/fra (date >= 1940.5.10, capitulated:POL, focus_completed:GER_around_maginot),
  op_france execute_on at_war_with:HOL; planner/journal.jsonl rows 16, 19, 23, 24 (updates 10, 17, 20, 24): every
  model proposal refused on lint lines about war_eng and on "lost item ids"; rows 20, 21 (updates 21, 22):
  operation_failing:op_france with no model call.
"""
import json
import os
import shutil
import sys
import tempfile
import types
import unittest

sys.path.insert(0, os.path.dirname(os.path.dirname(os.path.abspath(__file__))))

from hoi4_live.planner import gates as gt  # noqa: E402
from hoi4_live.planner import patch as pt  # noqa: E402
from hoi4_live.planner import store as st  # noqa: E402
from hoi4_live.planner import strategic as sg  # noqa: E402
from hoi4_live.planner import triggers as tg  # noqa: E402
from hoi4_live.planner import update as up  # noqa: E402
from hoi4_live.planner import warfacts as wf  # noqa: E402

class StrategistReaims(unittest.TestCase):
    def test_a_set_of_goals_keeps_the_ids_it_leaves_out(self):
        # journal row 16 ops[1]: "goals lost item ids ['g_britain', 'g_denmark', 'g_france', ...]"
        inc = {"goals": [{"id": "g_britain"}, {"id": "g_france", "done": "capitulated:FRA"}, {"id": "g_denmark"}],
               "research_path": ["a", "b"]}
        patch = {"escalated": True, "reason": "POL done", "ops": [
            {"op": "set", "key": "goals", "value": [{"id": "g_fra", "done": "capitulated:FRA"},
                                                    {"id": "g_france", "done": "capitulated:FRA", "by": "1940.9.1"}]},
            {"op": "set", "key": "research_path", "value": ["c"]}]}
        out, res = pt.apply_each(inc, patch, check=lambda b, a, s: gt.invariants(b, a, s, {}))
        self.assertTrue(all(r["ok"] for r in res), res)
        self.assertEqual([g["id"] for g in out["goals"]], ["g_britain", "g_denmark", "g_fra", "g_france"])
        self.assertEqual(out["goals"][3]["by"], "1940.9.1")        # the model's version of a kept id wins
        self.assertEqual(res[0]["carried_ids"], ["g_britain", "g_denmark"])
        self.assertEqual(out["research_path"], ["c"])              # a plain order is replaced whole
        # an explicit remove still removes
        out2, res2 = pt.apply_each(inc, {"escalated": True, "reason": "Denmark is not a goal",
                                         "ops": [{"op": "remove", "key": "goals", "id": "g_denmark"}]})
        self.assertTrue(res2[0]["ok"])
        self.assertNotIn("g_denmark", [g["id"] for g in out2["goals"]])

    def lint(self, lines):
        rules = {}
        for ln in lines:
            r = ln[len("lint "):].split(":", 1)[0]
            rules[r] = rules.get(r, 0) + 1
        return {"validate": 0, "lint": rules, "lines": list(lines)}

    def test_lint_on_a_war_already_fought_does_not_refuse_the_war_aim(self):
        # journal rows 16-24: war.enemies with ENG refused for force.air_losses / force.decisive on war_eng
        eng = ["lint force.air_losses: war_eng (1939.09.01) flies tactical_bomber wings and no tactical_bomber "
               "line runs then", "lint force.decisive: war_eng (1939.09.01) is not planned to be won fast"]
        other = "lint force.decisive: war_sov (1941.06.22) is not planned to be won fast"
        before = self.lint([])
        tools = types.SimpleNamespace()
        tools.counts = lambda plan, key=None: self.lint(eng if "ENG" in plan["war"]["enemies"] else []) if \
            "SOV" not in plan["war"]["enemies"] else self.lint(eng + [other])
        inc = {"war": {"enemies": ["POL"]}}
        snap = {"day": 1, "wars": ["FRA", "ENG"], "capitulated": ["POL"]}
        patch = {"escalated": True, "reason": "POL fell 1939.11.05: the war is FRA and ENG",
                 "ops": [{"op": "set", "key": "war.enemies", "value": ["FRA", "ENG"]}]}
        cand, res, rep = gt.run_each(inc, patch, snap, [], {}, {}, tools=tools)
        self.assertTrue(res[0]["ok"], res)
        step = [s for s in rep["steps"] if s["gate"] == "validate+lint"][0]
        self.assertEqual(len(step["wars_fought_now"]), 2)
        self.assertEqual(cand["war"]["enemies"], ["FRA", "ENG"])
        # a war not fought now still refuses with the exact line
        patch2 = dict(patch, ops=[{"op": "set", "key": "war.enemies", "value": ["FRA", "ENG", "SOV"]}])
        _c, res2, _r = gt.run_each(inc, patch2, snap, [], {}, {}, tools=tools)
        self.assertFalse(res2[0]["ok"])
        self.assertIn("war_sov (1941.06.22) is not planned to be won fast", res2[0]["why"])
        self.assertEqual(before["lint"], {})

    def test_an_operation_directive_re_arms_the_free_operation(self):
        plan = {"operations": [{"id": "op_france", "enemies": ["FRA", "LUX", "BEL", "HOL"],
                                "execute_on": "at_war_with:HOL"}]}
        d = {"kind": "operation", "enemy": "FRA", "shape": "broad", "why": "HOL capitulated 05.30; 47 divisions idle"}
        ops, acks = sg.translate(plan, [d], {"date": "1940.08.12", "day": 1})
        keyed = {o["key"]: o for o in ops}
        self.assertEqual(keyed["operations"]["value"][0]["execute_on"], "at_war_with:FRA")
        self.assertEqual(acks[0]["status"], "adapted")
        # the same directive on a plan that already executes on FRA with that shape allowed changes nothing the
        # runtime reads: no_effect, never "adapted" (journal: FRA directives acked adapted with no effect)
        plan2 = {"operations": [dict(plan["operations"][0], execute_on="at_war_with:FRA")],
                 "units": {"shapes": {"allowed": ["broad"]}}}
        _ops, acks2 = sg.translate(plan2, [d], {"date": "1940.08.12", "day": 1}, ("units.shapes",))
        self.assertEqual(acks2[0]["status"], "no_effect", acks2)
        self.assertIn("units.shapes.allowed already holds this", acks2[0]["why"])
        _ops, acks3 = sg.translate(dict(plan2, units={}), [d], {"date": "1940.08.12", "day": 1}, ("units.shapes",))
        self.assertEqual(acks3[0]["status"], "adapted", acks3)

    def test_the_re_arm_writes_only_the_run_s_working_plan(self):
        # the campaign bed cuts RUN/plan.json from the standing file; the strategist's re-arm reaches the run's
        # copy through the plan store and never the standing file (owner 16 Dec: the plan does not change)
        top = tempfile.mkdtemp()
        try:
            standing = os.path.join(top, "plan-saturday.json")
            plan = {"operations": [{"id": "op_france", "enemies": ["FRA", "LUX", "BEL", "HOL"],
                                    "execute_on": "at_war_with:HOL"}]}
            with open(standing, "w") as f:
                json.dump(plan, f)
            run = os.path.join(top, "run")
            os.makedirs(run)
            shutil.copy(standing, os.path.join(run, "plan.json"))
            before = open(standing, "rb").read()
            store = st.PlanStore(run)
            cur, sha = store.read()
            d = {"kind": "operation", "enemy": "FRA", "shape": "broad", "why": "HOL capitulated"}
            ops, _acks = sg.translate(cur, [d], {"date": "1940.08.12", "day": 1})
            self.assertEqual(cur, plan)      # translate stages a copy
            new = pt.apply(cur, {"escalated": True, "reason": "the strategist re-aims op_france",
                                 "ops": [o for o in ops if not o["key"].startswith("strategy.")]})
            store.apply(new, sha, "re-aim")
            self.assertEqual(open(standing, "rb").read(), before)
            got, _ = store.read()
            self.assertEqual(got["operations"][0]["execute_on"], "at_war_with:FRA")
            self.assertEqual(os.path.realpath(store.path), os.path.realpath(os.path.join(run, "plan.json")))
        finally:
            shutil.rmtree(top, ignore_errors=True)

    def test_an_operation_on_any_of_its_enemies_war_holds_while_one_fights_on(self):
        # warfacts reads an any-of execute condition (a re-armed op or a model edit): HOL out, FRA fights on
        self.assertTrue(wf._war_atoms_hold({"any": ["at_war_with:FRA", "at_war_with:HOL"]}, {"FRA", "ENG"}))
        self.assertFalse(wf._war_atoms_hold("at_war_with:HOL", {"FRA", "ENG"}))

    def test_operation_failing_waits_for_the_model_lane(self):
        # journal rows 20, 21: operation_failing:op_france in two updates with "model": false
        self.assertIn("operation_failing", tg.MODEL_LANE)

    def test_the_packet_says_the_operation_is_free_and_why(self):
        rows = [{"kind": "operation_phase", "operation": "op_france", "chosen": "Prepare", "date": "1940.05.09"},
                {"kind": "operation_waiting", "operation": "op_france", "chosen": "free", "hour": 60797977,
                 "reason": "its execute condition \"at_war_with:HOL\" does not hold: it owns and stops nothing",
                 "value": ["Army 5", "Army 6"]}]
        plan = {"operations": [{"id": "op_france", "enemies": ["FRA", "LUX", "BEL", "HOL"],
                                "execute_on": "at_war_with:HOL"}]}
        snap = {"day": 1, "wars": ["FRA", "ENG"], "capitulated": ["HOL", "BEL", "LUX", "POL"]}
        op = wf.operations(plan, snap, rows)[0]
        self.assertEqual(op["due"], "free")
        self.assertEqual(op["owner"], "free")
        self.assertFalse(op["execute_holds"])
        self.assertIn("at_war_with:HOL", op["why_not_executing"])
        self.assertEqual(op["phase"], "Prepare")

    def test_a_refused_proposal_is_a_fault_row(self):
        d = tempfile.mkdtemp()
        try:
            me = types.SimpleNamespace(dir=d)
            entry, record = {"update": 10}, {"proposer": "model", "summary": "point the war at FRA",
                                             "repair": {"result": "no change"}}
            results = [{"i": 0, "op": "set", "key": "war.enemies", "ok": False,
                        "why": "ops[0]: the planning tools find new errors with it: lint force.decisive: war_eng"}]
            up.Updater._fault(me, entry, record, results, {"date": "1940.04.11", "day": 708305})
            with open(os.path.join(d, "faults.jsonl")) as f:
                row = json.loads(f.readline())
            self.assertEqual(row["kind"], "proposal_refused")
            self.assertEqual(row["refused"][0]["why"], results[0]["why"])
            self.assertEqual(row["repair"], "no change")
            self.assertEqual(entry["faults"], [{"kind": "proposal_refused", "refused": 1}])
        finally:
            shutil.rmtree(d, ignore_errors=True)


if __name__ == "__main__":
    unittest.main()
