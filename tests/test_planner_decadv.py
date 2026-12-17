"""Declarations moved earlier (CAMP39 fbcd34ad, tests/fixtures/planner_camp39_fbcd34ad.json, copied from the run's
planner/date_moves.jsonl rows 12-14 and update-12's packet): the Low Countries went 05.10 -> 02.27 on an idle share of
0.526 with every controls_state atom unmeasured, two force atoms unmet and no army at the border."""

import copy
import json
import os
import unittest

from hoi4_live.planner import adapt, warfacts
from hoi4_live.planner.state import day_of

FIX = os.path.join(os.path.dirname(__file__), "fixtures", "planner_camp39_fbcd34ad.json")
DEFINES = {"PLANNING_MAX": 0.3, "PLANNING_GAIN": 0.02}


def load():
    with open(FIX, encoding="utf-8") as f:
        doc = json.load(f)
    plan = {"diplomacy": [copy.deepcopy(doc["row"])], "checkpoints": copy.deepcopy(doc["checkpoints"]),
            "operations": [copy.deepcopy(doc["operation"])]}
    snap = copy.deepcopy(doc["snap"])
    snap.update(day=day_of(snap["date"]), defines=DEFINES)
    return plan, snap, doc


def good(plan, snap):
    """The same game with every condition measured true and the operation's armies at its border."""
    plan["checkpoints"] = [{"id": "cp_ok", "by": "1940.02.01", "must": ["tech_researched:artillery1"]}]
    snap["research_done"] = ["artillery1"]
    plan["diplomacy"][0]["when"] = {"all": ["date >= 1940.5.10", "capitulated:POL", "focus_completed:GER_around_maginot"]}
    snap["armies"] = {"A": {"divisions": 30, "states": {"56": 20, "57": 10}}, "B": {"divisions": 30, "states": {"56": 10, "57": 10}}}
    plan["operations"][0]["formations"] = [{"army": "A", "divisions": {"X": 30}}, {"army": "B", "divisions": {"X": 20}}]
    return plan, snap


class TheRunsMove(unittest.TestCase):
    def test_the_recorded_move_does_not_happen(self):
        plan, snap, doc = load()
        self.assertEqual(doc["moves"][0]["to"], "1940.02.27")                   # the fault as recorded
        self.assertIsNone(adapt.advance(plan, snap))

    def test_each_reason_alone_holds_it(self):
        plan, snap = good(*load()[:2])
        self.assertIsNotNone(adapt.advance(plan, snap))                          # control: all measured, manned
        p, s = copy.deepcopy(plan), copy.deepcopy(snap)
        p["checkpoints"][0]["must"].append("equipment_fill:Absent Army >= 0.9")       # unmeasured force atom
        self.assertIsNone(adapt.advance(p, s))
        s = dict(copy.deepcopy(snap), research_done=[])                              # unmet force, flat growth
        self.assertIsNone(adapt.advance(plan, s))
        p = copy.deepcopy(plan)
        p["diplomacy"][0]["when"]["all"].append("controls_state:64")                 # unmeasured prepare atom
        self.assertIsNone(adapt.advance(p, snap))
        s = copy.deepcopy(snap)
        s["armies"]["B"]["divisions"] = 5                                            # the operation's force is not there
        self.assertIsNone(adapt.advance(plan, s))
        s = dict(copy.deepcopy(snap), idle=dict(snap["idle"], share=0.4))
        self.assertIsNone(adapt.advance(plan, s))                                    # idle share under the rule


class TheEarliestDate(unittest.TestCase):
    def test_never_today_preparation_plus_march(self):
        plan, snap = good(*load()[:2])
        out = adapt.advance(plan, snap)
        r = out["reasons"][0]
        prep = 15                                                                   # 0.3 over 0.02 a day
        self.assertEqual(day_of(r["to"]), snap["day"] + prep)                       # manned: no march
        self.assertEqual(r["measured"]["lead_days"]["preparation"], prep)
        self.assertEqual(r["measured"]["manning"]["need"], 50)
        self.assertTrue(r["measured"]["manning"]["manned"])
        self.assertGreater(day_of(r["to"]), snap["day"])

    def test_not_at_the_border_needs_the_march_lead_the_plan_gives(self):
        plan, snap = good(*load()[:2])
        snap["armies"]["A"]["states"] = {"1": 30}
        snap["armies"]["B"]["states"] = {"1": 30}
        self.assertIsNone(adapt.advance(plan, snap))                                # march not measurable, no key
        plan["planner_rules"] = {"declare_lead_days": 10}
        out = adapt.advance(plan, snap)
        self.assertEqual(day_of(out["reasons"][0]["to"]), snap["day"] + 15 + 10)

    def test_no_preparation_number_no_move(self):
        plan, snap = good(*load()[:2])
        snap["defines"] = {}
        warfacts._DEFINES.update({"PLANNING_MAX": None, "PLANNING_GAIN": None})
        try:
            self.assertIsNone(adapt.advance(plan, snap))
        finally:
            warfacts._DEFINES.clear()


class TrimmedRetry(unittest.TestCase):
    def test_a_trim_keeps_the_war_and_summarizes_the_rest(self):
        from hoi4_live.planner import packet as pk
        big = {"date": "1940.02.27", "triggers": [{"id": "t"}], "war": {"idle": 1}, "state": {"armies": {}},
               "menus": [{"id": "m%d" % i, "x": "y" * 400} for i in range(40)], "plan_now": {"a": list(range(100))}}
        t = pk.trim(big, 1)
        self.assertEqual((t["war"], t["triggers"]), (big["war"], big["triggers"]))
        self.assertLess(pk.tokens(t), pk.tokens(big) // 3)
        self.assertEqual(t["trimmed"]["level"], 1)


if __name__ == "__main__":
    unittest.main()
