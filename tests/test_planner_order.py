"""The re-plan keeps the plan's focus order and times (hoi4_live/planner/dated.py, adapt.replan, gates.invariants).

Replay of the stream run c10b-b9f3fcdf (19 Dec 2026, planner on): its plan before the first update, the planner's
inputs at updates 1 and 2 (an empty focus offer read on 1936.02.08 and 1936.05.10) and the model's focus answers at
updates 1, 12 and 22 (fixtures/planner_order/stream_b9f3fcdf.json, `_source` names the record files). In the run the
first adapt cut focus_path from 59 to 10 keys and focus_when from 71 to 22 rows; GER_anschluss lost its
"date >= 1938.5.26" floor and was the 5th focus taken (1936). The planner-off control of the same plan took it 26th
in 1938, after the economy. Fixed: the plan the runtime's focus lane reads after every update is the control's.
"""

import copy
import json
import os
import unittest

from hoi4_live.planner import adapt as ad
from hoi4_live.planner import dated as dt
from hoi4_live.planner import gates as gt
from hoi4_live.planner import offers as of
from hoi4_live.planner import patch as pt
from hoi4_live.planner.state import day_of

FIX = os.path.join(os.path.dirname(os.path.abspath(__file__)), "fixtures", "planner_order", "stream_b9f3fcdf.json")


def load():
    with open(FIX, encoding="utf-8") as f:
        return json.load(f)


def snap_of(u):
    return {"date": u["date"], "day": day_of(u["date"]), "focus": u["focus"], "focuses_done": u["focuses_done"]}


class StreamReplay(unittest.TestCase):
    def setUp(self):
        self.fx = load()
        plan = copy.deepcopy(self.fx["plan"])
        plan = ad.with_approved(plan)
        plan["_meta"][dt.DATED] = dt.classify(plan, self.fx["tree"])
        self.plan = plan

    def test_dated_focuses_come_from_the_game_effects(self):
        dated = self.plan["_meta"][dt.DATED]
        for k in ("GER_anschluss", "GER_danzig_or_war", "GER_demand_sudetenland", "GER_reassert_eastern_claims"):
            self.assertIn(k, dated)
        for k in ("GER_the_four_year_plan", "GER_fuhrerprinzip", "GER_ascension_of_todt"):
            self.assertNotIn(k, dated)
        self.assertIn("focus_when:GER_anschluss", self.plan["_meta"][ad.APPROVED])

    def test_the_recorded_updates_leave_the_order_and_windows_as_planned(self):
        plan = self.plan
        for name in ("update-1", "update-2"):
            u = self.fx["updates"][name]
            offers = {"read_at": u["date"], "focus": u["offers_focus"], "focus_unknown": []}
            patch, notes = ad.adapt(plan, snap_of(u), offers, [], None, set(u["triggers"]), self.fx["tree"])
            focus_ops = [o for o in (patch or {}).get("ops") or [] if str(o.get("key")).startswith("focus")]
            self.assertEqual(focus_ops, [], (name, notes))
        # what the runtime's focus lane reads is the plan the planner-off control played: same path, same windows
        self.assertEqual(plan["focus_path"], self.fx["plan"]["focus_path"])
        self.assertEqual(plan["focus_when"], self.fx["plan"]["focus_when"])
        control = self.fx["control_order"]
        self.assertGreater(control.index("GER_anschluss"), 20)
        self.assertLess(self.fx["run_order"].index("GER_anschluss"), 5)   # the fault this replay guards

    def test_the_model_answers_that_scramble_the_path_are_refused_by_name(self):
        u = self.fx["updates"]["update-1"]
        snap = snap_of(u)
        for name in ("update-1", "update-12", "update-22"):
            m = self.fx["model"][name]
            patch = {"summary": m["summary"], "reason": m["summary"], "escalated": True, "ops": m["ops"]}
            cand, results = pt.apply_each(self.plan, patch, done=set(u["focuses_done"]),
                                          check=lambda a, b, sub: gt.invariants(a, b, sub, snap))
            refused = [r for r in results if not r["ok"] and str(r["key"]) == "focus_path"]
            self.assertTrue(refused, name)
            self.assertRegex(refused[0]["why"], "focus_path (drops|reorders)")
            self.assertEqual(cand["focus_path"], self.plan["focus_path"])     # the previous valid plan stays

    def test_a_patch_that_advances_a_dated_focus_is_refused(self):
        snap = snap_of(self.fx["updates"]["update-1"])
        when = dict(self.plan["focus_when"], GER_anschluss="date >= 1936.3.1")
        for ops in ([{"op": "set", "key": "focus_when", "value": when}],
                    [{"op": "set", "key": "focus_when",
                      "value": {k: v for k, v in self.plan["focus_when"].items() if k != "GER_anschluss"}}]):
            patch = {"summary": "s", "reason": "r", "escalated": True, "ops": ops}
            cand, results = pt.apply_each(self.plan, patch, check=lambda a, b, sub: gt.invariants(a, b, sub, snap))
            self.assertFalse(results[0]["ok"])
            self.assertIn("GER_anschluss", results[0]["why"])
            self.assertEqual(cand["focus_when"]["GER_anschluss"], self.plan["focus_when"]["GER_anschluss"])
        # a dated focus put on the path with no window, before its schedule time
        bare = dict(self.plan, focus_path=self.plan["focus_path"] + ["GER_war_with_france"])
        self.assertTrue(dt.early(bare, snap, {"GER_war_with_france": ["create_wargoal"]}) or
                        dt.plan_time(bare, "GER_war_with_france") is None)

    def test_an_idle_slot_with_the_path_spent_takes_the_next_schedule_entry_at_once(self):
        u = self.fx["updates"]["update-1"]
        spent = dict(self.plan, focus_path=["GER_remilitarize_the_rhineland", "GER_fuhrerprinzip"])
        patch = ad.replan(spent, snap_of(u), {}, [], "slot idle", self.fx["tree"])
        items = patch["ops"][0]["items"]
        self.assertTrue(items)
        sched = [k for k, _ in dt.schedule(spent)]
        self.assertEqual(items, [k for k in sched if k in items])            # in the schedule's order
        dated = spent["_meta"][dt.DATED]
        today = day_of(u["date"])
        for k in items:                                                       # no dated focus before its time
            self.assertFalse(k in dated and (dt.plan_time(spent, k) or 0) > today, k)
        self.assertNotIn("GER_anschluss", items)


class Pieces(unittest.TestCase):
    def test_an_unanswered_focus_read_is_unknown_not_empty(self):
        calls = []

        def call(name, args):
            calls.append(name)
            return ("no answer", None) if name == "hoi4_focus_available" else (None, {"focuses": [{"key": "A"}]})

        self.assertEqual(of.read_focus(call, {}, {}), (None, None, None))
        got = of.read(call, {}, {"date": "1936.02.08"}, domains=("focus",))
        self.assertNotIn("focus", got)
        self.assertIn("focus", got["why"])

    def test_a_focus_not_offered_yet_is_no_misfit(self):
        plan = {"focus_path": ["a", "b", "c"], "focus_when": {"c": "date >= 1938.5.26"}}
        tree = {"a": {"prereq": [], "exclusive": []}, "b": {"prereq": [["a"]], "exclusive": []},
                "c": {"prereq": [["b"]], "exclusive": ["x"]}}
        snap = {"date": "1936.02.08", "focuses_done": []}
        self.assertIsNone(ad.replan(plan, snap, {"focus": []}, [], "w", tree))
        # exclusive with a done focus: the game can never start it, it leaves with its window
        p = ad.replan(plan, dict(snap, focuses_done=["x"]), {"focus": []}, [], "w", tree)
        self.assertEqual(p["ops"][0]["items"], ["a", "b"])
        self.assertEqual(p["misfits"], ["c"])
        self.assertEqual(p["ops"][1], {"op": "set", "key": "focus_when", "value": {}})

    def test_when_floor(self):
        self.assertEqual(dt.when_floor({"all": ["date >= 1938.5.26", {"any": ["date >= 1940.1.1"]}]}), "1938.5.26")
        self.assertIsNone(dt.when_floor({"any": ["date >= 1938.5.26", "focus_completed:x"]}))


if __name__ == "__main__":
    unittest.main()
