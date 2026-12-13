"""Coordinator 23:43 gap 3: reconcile cuts a plan to a later start: the entries dated before the snapshot's date are
resolved against the snapshot (done, obsolete or carried), from a stored snapshot or from live reads. Invented data."""

import json
import os
import shutil
import sys
import tempfile
import unittest

sys.path.insert(0, os.path.dirname(os.path.dirname(os.path.abspath(__file__))))

from hoi4_live.play import reconcile  # noqa: E402

PLAN = {
    "start_date": "1936.1.1",
    "focus_path": ["F_one", "F_two", "F_three"],
    "research_path": [{"techs": ["t_a", "t_b"], "not_before": "1936.1.1"}, {"techs": ["t_c"], "not_before": "1936.6.1"},
                      {"techs": ["t_d"], "not_before": "1941.1.1"}],
    "checkpoints": [{"id": "cp_old_done", "by": "1937.1.1", "must": ["focus_completed:F_one"]},
                    {"id": "cp_old_missed", "by": "1937.6.1", "must": ["factories:GER >= 999"]},
                    {"id": "cp_later", "by": "1941.1.1", "must": ["focus_completed:F_three"]}],
    "horizons": [{"id": "h1", "from": "1936.1.1", "until": "1938.1.1"}, {"id": "h2", "from": "1938.1.1", "until": "1942.1.1"}],
    "politics": [{"id": "pol_law", "idea": "war_economy"}, {"id": "pol_later", "idea": "total_mobilisation"}],
    "production": [{"equipment": "e1", "factories": 4, "from": "1936.1.1"}],
}
SNAP = {"format": "hoi4-lint-start-snapshot", "tag": "GER", "date": "1940.5.1",
        "focus": {"completed": ["F_one", "F_two"]}, "research": {"completed": ["t_a", "t_b", "t_c"]},
        "laws": {"economy": "war_economy"}}


def no_live(_tool, _args):
    raise AssertionError("no live read when a stored snapshot is given")


class CutTest(unittest.TestCase):
    def setUp(self):
        self.dir = tempfile.mkdtemp()
        with open(os.path.join(self.dir, "plan.json"), "w") as f:
            json.dump(PLAN, f)

    def tearDown(self):
        shutil.rmtree(self.dir, ignore_errors=True)

    def check(self, cut):
        st = {(r["path"], r["status"]) for r in cut["resolved"]}
        self.assertIn(("focus_path[F_one]", "done"), st)
        self.assertIn(("checkpoints[cp_old_done]", "done"), st)
        self.assertIn(("checkpoints[cp_old_missed]", "obsolete"), st)
        self.assertIn(("research_path[1]", "done"), st)
        self.assertIn(("horizons[h1]", "obsolete"), st)
        self.assertIn(("horizons[h2]", "carried"), st)
        self.assertIn(("politics[pol_law]", "done"), st)
        with open(os.path.join(self.dir, "plan.json")) as f:
            plan = json.load(f)
        self.assertEqual(plan["focus_path"], ["F_three"])
        self.assertEqual([c["id"] for c in plan["checkpoints"]], ["cp_later"])
        self.assertEqual([r["techs"] for r in plan["research_path"]], [["t_d"]])
        self.assertEqual([h["id"] for h in plan["horizons"]], ["h2"])
        self.assertEqual([p["id"] for p in plan["politics"]], ["pol_later"])
        self.assertEqual(plan["production"], PLAN["production"])        # a standing line is carried
        self.assertEqual(plan["_cut"]["from"], "1940.5.1")

    def test_cut_from_a_stored_snapshot(self):
        with open(os.path.join(self.dir, "snap.json"), "w") as f:
            json.dump(SNAP, f)
        names = {"template": [], "general": [], "wing": [], "wing_by_selector": [], "equipment": [], "tech_available": []}
        rep = reconcile.run(self.dir, no_live, snapshot=os.path.join(self.dir, "snap.json"), names=names)
        self.check(rep["cut"])

    def test_cut_from_live_reads(self):
        def live(tool, args):
            return {"hoi4_overview": {"date": {"year": 1940, "month": 5, "day": 1}, "player": "GER"},
                    "hoi4_focus_completed": {"completed": ["F_one", "F_two"]},
                    "hoi4_research": {"researched": [{"id": "t_a"}, {"id": "t_b"}, {"id": "t_c"}]},
                    "hoi4_economy_detail": {"laws": {"economy": {"id": "war_economy"}}}}.get(tool, {})
        rep = reconcile.run(self.dir, live, cut=True)
        self.check(rep["cut"])

    def test_no_cut_once_the_executor_ran_on_the_plan(self):
        open(os.path.join(self.dir, "plan_state.json"), "w").close()
        with open(os.path.join(self.dir, "snapshot.json"), "w") as f:
            json.dump(SNAP, f)
        rep = reconcile.run(self.dir, lambda t, a: {})
        self.assertIsNone(rep.get("cut"))


if __name__ == "__main__":
    unittest.main()


LEG_PLAN = {
    "start_date": "1936.1.1",
    "focus_path": ["F_war_goal", "F_next"],
    "focus_when": {"F_war_goal": "date >= 1939.1.1", "F_next": "date >= 1940.6.1"},
    "checkpoints": [{"id": "cp_leg", "by": "1940.9.1", "must": ["capitulated:XXD"]},
                    {"id": "cp_next_year", "by": "1941.3.1", "must": ["capitulated:XXE"]}],
    "operations": [{"id": "op_old", "enemies": ["XXB"]}, {"id": "op_leg", "enemies": ["XXD"]}],
    "diplomacy": [{"id": "dip_old", "action": "declare", "target": "XXB"},
                  {"id": "dip_on", "action": "declare", "target": "XXC"},
                  {"id": "dip_leg", "action": "declare", "target": "XXD"},
                  {"id": "dip_invite", "action": "invite_to_faction", "target": "XXB"}],
    "vp_targets": [{"id": "vp_b", "state": 7, "by": "1939.9.8"}, {"id": "vp_b_late", "state": 8, "by": "1941.6.1"},
                   {"id": "vp_d", "state": 9, "by": "1940.5.1"}],
    "invasions": [{"id": "inv_old", "execute_when": "at_war_with:XXB"},
                  {"id": "inv_leg", "execute_when": "at_war_with:XXD"}],
    "force_design": {"wars": [{"id": "war_b", "enemies": ["XXB"]}, {"id": "war_d", "enemies": ["XXD"]}]},
    "decision_rules": [{"id": "dr_closed", "decision": "d1", "when": {"all": ["date >= 1937.1.1", {"not": "date >= 1938.1.1"}]}},
                       {"id": "dr_open", "decision": "d2", "when": "date >= 1937.1.1"}],
    "politics": [{"id": "pol_held", "idea": "held_advisor"}, {"id": "pol_new", "idea": "new_advisor"}],
    "army_layout": [{"name_hint": "Standing", "state": 5}, {"name_hint": "Standing Guard", "task_of": "Standing", "state": 6},
                    {"name_hint": "Formed Later", "state": 5}],
    "templates": [{"id": "t1", "name": "Tank (M)", "base": "Old Base", "regiments": [["armor"]], "support": []}],
}
LEG_PLAN["goal"] = {"capitulation": {"enemy": "XXB", "vp_needed": 10}, "summary": "s"}
LEG_PLAN["force_design"]["wars"].append({"id": "war_f", "enemies": ["XXF"]})
LEG_SNAP = {"date": "1940.4.1", "tag": "XXA", "capitulated": ["XXB", "XXF"], "enemies": {"XXC": {}, "XXF": {}},
            "wars": [{"enemy": "XXC"}, {"enemy": "XXF"}], "focus": {"completed": ["F_war_goal"]}, "research": {"completed": []},
            "laws": {"economy": "war_economy"}, "ideas": ["held_advisor", "war_economy"],
            "armies": [{"name": "Standing", "commander": "C"}],
            "templates": {"Tank (M)": {"regiments": [["armor"]], "support": []}},
            "states": {"7": {"owner": "XXB", "controller": "XXA"}, "8": {"owner": "XXB", "controller": "XXA"},
                       "9": {"owner": "XXD", "controller": "XXD"}}}


class LegCutTest(unittest.TestCase):
    """Coordinator 00:12 item 1: what the leg's hand steps did (leg_start, leg_fit, leg_weser --obsolete) is the cut's."""

    def setUp(self):
        self.dir = tempfile.mkdtemp()
        with open(os.path.join(self.dir, "plan.json"), "w") as f:
            json.dump(LEG_PLAN, f)
        with open(os.path.join(self.dir, "snap.json"), "w") as f:
            json.dump(LEG_SNAP, f)

    def tearDown(self):
        shutil.rmtree(self.dir, ignore_errors=True)

    def test_every_section_is_resolved_against_the_save(self):
        names = {"template": [], "general": [], "wing": [], "wing_by_selector": [], "equipment": [], "tech_available": []}
        rep = reconcile.run(self.dir, no_live, snapshot=os.path.join(self.dir, "snap.json"), names=names)
        st = {r["path"]: r["status"] for r in rep["cut"]["resolved"]}
        with open(os.path.join(self.dir, "plan.json")) as f:
            p = json.load(f)
        self.assertEqual(st["focus_when[F_war_goal]"], "done")
        self.assertEqual(list(p["focus_when"]), ["F_next"])
        self.assertEqual([o["id"] for o in p["operations"]], ["op_leg"])
        self.assertEqual(st["operations[op_old]"], "obsolete")
        self.assertEqual([d["id"] for d in p["diplomacy"]], ["dip_leg", "dip_invite"])
        self.assertEqual((st["diplomacy[dip_old]"], st["diplomacy[dip_on]"]), ("obsolete", "done"))
        self.assertEqual([v["id"] for v in p["vp_targets"]], ["vp_d"])          # XXB's capitulated: both rows go
        self.assertEqual([i["id"] for i in p["invasions"]], ["inv_leg"])
        # a capitulated country still at war keeps its war entry (the lint's force.required reads the snapshot's wars)
        self.assertEqual([w["id"] for w in p["force_design"]["wars"]], ["war_d", "war_f"])
        self.assertNotIn("capitulation", p["goal"])                           # its aim (XXB) is reached
        self.assertEqual(st["goal.capitulation"], "done")
        self.assertEqual([d["id"] for d in p["decision_rules"]], ["dr_open"])
        self.assertEqual([x["id"] for x in p["politics"]], ["pol_new"])
        self.assertEqual([e["name_hint"] for e in p["army_layout"]], ["Formed Later"])
        self.assertEqual(p["templates"][0]["base"], "Tank (M)")
        v = p["_validator"]
        self.assertEqual((v["start_date"], v["stop_date"]), ("1940.4.1", "1940.9.1"))
        self.assertEqual(v["start_snapshot"], "snap.json")

    def test_reads_answered_from_a_stored_snapshot_folder(self):
        reads = os.path.join(self.dir, "reads")
        os.makedirs(reads)
        with open(os.path.join(reads, "hoi4_commanders.json"), "w") as f:
            json.dump({"commanders": [{"name": "C"}]}, f)
        with open(os.path.join(reads, "hoi4_technology_list_available.json"), "w") as f:
            json.dump({"isError": False, "body": {"technologies": ["t_x"]}}, f)
        call = reconcile.stored_reads(reads)
        self.assertEqual(call("hoi4_commanders", {}), {"commanders": [{"name": "C"}]})
        self.assertEqual(call("hoi4_technology_list", {"available": True}), {"technologies": ["t_x"]})
        with self.assertRaises(RuntimeError):
            call("hoi4_air", {})
