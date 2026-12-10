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
