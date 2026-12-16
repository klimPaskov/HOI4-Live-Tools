"""Declaration timing from CAMP39 18b95510 (tests/fixtures/planner_camp39_18b95510.json, copied from the run's
planner/date_moves.jsonl and plan.json): the Low Countries declaration was pushed 1940.5.10 -> 1940.07.09 by two
checkpoints whose atoms measured None (an army and a template absent from the save) while 78-110 of 125-133
divisions stood idle at war, and nothing could move it earlier."""

import copy
import json
import os
import unittest

from hoi4_live.planner import adapt, update
from hoi4_live.planner.state import day_of

FIX = os.path.join(os.path.dirname(__file__), "fixtures", "planner_camp39_18b95510.json")


def fixture():
    with open(FIX, encoding="utf-8") as f:
        doc = json.load(f)
    row = copy.deepcopy(doc["declaration"])
    row["when"] = adapt._set_dates(row["when"], {"1940.07.09"}, "1940.5.10")     # its researched date
    return {"diplomacy": [row], "checkpoints": copy.deepcopy(doc["checkpoints"])}, doc


def snap_at(date, **kw):
    s = {"day": day_of(date), "date": date, "player": "GER", "research_done": ["basic_medium_tank_chassis"],
         "focuses_done": ["GER_around_maginot"], "capitulated": ["POL"], "wars": ["FRA", "ENG"],
         "armies": {"Army 4": {"divisions": 24, "fill": 0.95}}}
    s.update(kw)
    return s


class Unmeasurable(unittest.TestCase):
    def test_the_run_moves_are_recorded_with_none_in_measured(self):
        _, doc = fixture()
        nones = [a for m in doc["date_moves_hol"] for b in m["basis"] for a, v in b["measured"].items() if v is None]
        self.assertIn("equipment_fill:Panzergruppe Ost >= 0.9", nones)    # the fault as recorded

    def test_a_checkpoint_measuring_none_is_not_late_and_is_reported(self):
        plan, _ = fixture()
        pstate = {"strategy": {"checkpoint_unmet": {c["id"]: True for c in plan["checkpoints"]}}}
        snap = snap_at("1939.09.17", research_done=["basic_medium_tank_chassis", "artillery1"], wars=["POL"])
        report = []
        days, _, rows = adapt.drift(plan, snap, pstate, detail=True, report=report)
        self.assertEqual((days, rows), (0, []))
        self.assertEqual({r["checkpoint"] for r in report}, {"cp_e111_force_1939", "cp_e124_divisions_1939"})
        self.assertTrue(all(r["kind"] == "checkpoint_unmeasurable" and r["unmeasurable"] for r in report))
        patch, _ = adapt.adapt(plan, snap, None, [], pstate, report=[])
        self.assertNotIn("dip_declare_hol", (patch or {}).get("war_shifts") or {})

    def test_a_partly_unmeasurable_checkpoint_never_moves_a_declaration(self):
        # as in the run: artillery1 measured false, the army and the templates None
        plan, _ = fixture()
        pstate = {"strategy": {"checkpoint_unmet": {c["id"]: True for c in plan["checkpoints"]}}}
        snap = snap_at("1939.09.17", wars=["POL"])
        days, _, rows = adapt.drift(plan, snap, pstate, detail=True)
        self.assertGreaterEqual(days, adapt.MIN_DRIFT)                      # artillery1 is measured late
        self.assertEqual([r["checkpoint"] for r in rows], ["cp_e111_force_1939"])
        patch, _ = adapt.adapt(plan, snap, None, [], pstate)
        self.assertNotIn("dip_declare_hol", (patch or {}).get("war_shifts") or {})
        for r in (patch or {}).get("reasons") or []:
            for b in r.get("basis") or []:
                self.assertNotIn(None, list((b.get("measured") or {}).values()))


class Earlier(unittest.TestCase):
    def _pushed(self):
        plan, doc = fixture()
        plan["diplomacy"][0] = copy.deepcopy(doc["declaration"])                # as the run left it: 1940.07.09
        return plan

    def _ready(self):
        """The pushed plan with its checkpoints measurable and the Low Countries operation's armies at its border."""
        plan = self._pushed()
        plan["checkpoints"] = [{"id": "cp_e111_force_1939", "by": "1940.02.22", "must": ["tech_researched:artillery1"]}]
        plan["operations"] = [{"id": "op_lowlands", "enemies": ["HOL"], "execute_on": "at_war_with:HOL",
                               "front": {"own_states": [56, 57]},
                               "formations": [{"army": "Army 4", "divisions": {"X": 24}}]}]
        idle = {"divisions": 78, "total": 125, "share": 0.624, "at_war": True}
        snap = snap_at("1940.02.28", idle=idle, defines={"PLANNING_MAX": 0.3, "PLANNING_GAIN": 0.02},
                       research_done=["artillery1"])
        snap["armies"]["Army 4"]["states"] = {"56": 14, "57": 10}
        snap["controllers"] = {str(x): "GER" for x in (64, 5, 61, 62, 63, 66, 67, 68, 188, 763)}
        return plan, snap

    def test_an_idle_army_moves_the_declaration_earlier_by_its_preparation(self):
        plan, snap = self._ready()
        patch, notes = adapt.adapt(plan, snap, None, [], {}, kinds={"army_idle"})
        to = snap["day"] + 15                                                # PLANNING_MAX over PLANNING_GAIN
        self.assertEqual(patch["war_shifts"]["dip_declare_hol"], to - day_of("1940.07.09"))
        r = [x for x in patch["reasons"] if x["row"] == "dip_declare_hol"][0]
        self.assertEqual((r["kind"], r["direction"], r["to"]), ("declaration_moved", "earlier", adapt.date_text(to)))
        self.assertEqual((r["measured"]["idle_divisions"], r["measured"]["divisions"]), (78, 125))
        self.assertTrue(r["measured"]["manning"]["manned"])
        row = [op for op in patch["ops"] if op["key"] == "diplomacy"][-1]["value"][0]
        self.assertEqual(row["when"]["all"][0]["all"][0], "date >= %s" % adapt.date_text(to))
        self.assertIn(adapt.ADVANCED, row["why"])
        # the drift never pushes an advanced row back out
        later = dict(snap, day=snap["day"] + 40, date="1940.04.08")
        again = adapt.shift(dict(plan, diplomacy=[row]), later, 60, "late",
                            basis=[{"checkpoint": "x", "measured": {"a": 1}}])
        self.assertNotIn("dip_declare_hol", (again or {}).get("war_shifts") or {})

    def test_no_move_while_a_force_or_prepare_atom_is_unmet_or_the_army_busy(self):
        plan, snap = self._ready()
        self.assertIsNotNone(adapt.advance(plan, snap))
        flat = dict(snap, research_done=[], series_signals=[{"id": "force.flat_growth", "value": 0.0}])
        self.assertIsNone(adapt.advance(plan, flat))                         # artillery1 unmet; flat growth is no excuse
        self.assertIsNone(adapt.advance(plan, dict(snap, controllers=dict(snap["controllers"], **{"64": "FRA"}))))
        self.assertIsNone(adapt.advance(plan, dict(snap, controllers={})))       # not read: not a pass
        self.assertIsNone(adapt.advance(plan, dict(snap, focuses_done=[])))  # the war goal focus not done
        self.assertIsNone(adapt.advance(plan, dict(snap, idle=dict(snap["idle"], share=0.2))))   # the army is busy


class EscalatedCallSize(unittest.TestCase):
    def test_an_escalated_call_under_the_full_bound_runs_the_quick_revision(self):
        seen = []
        p = update.ModelProposer("/tools", timeout=update.MODEL_TIMEOUT, runner=lambda a, t: seen.append(a) or 0)
        p._claude("/nonexistent/update-1", True)
        self.assertIn("quick", seen[0])
        self.assertNotIn("full", seen[0])


if __name__ == "__main__":
    unittest.main()
