"""The idle facts as issue rows with days idle (idle_rows.py): every fact of the list, its spell kept across
snapshots, an unread part never ending a spell, the detector's issue per fact and idle_rows.json. Invented
snapshots only."""
import json
import os
import shutil
import tempfile
import unittest

from hoi4_live.observe import idle_rows as IR
from hoi4_live.observe.idle_days import sink_of
from hoi4_live.observe.issues import Detector


def snap(date, **over):
    s = {"date": date, "utc": 0, "country": "Land",
         "alerts": [{"alert": "no_national_focus"}, {"alert": "modify_officer_corps"}],
         "research": {"slots": [{"slot": 0, "researching": "t1"}, {"slot": 1, "researching": None}]},
         "economy": {"factories": {"military": 10, "naval": 4, "civilian": 20}, "civilian_idle": 0},
         "production": {"lines": [{"equipment": "gun"}], "military_assigned": 7, "naval_assigned": 4},
         "politics": {"political_power": 700.0},
         "doctrines": {"experience": {"army": 120.0, "navy": 10.0},
                       "folders": [{"folder": "land", "xp_type": "army", "grand_xp_cost": 100, "tracks": [{"xp_cost": 50}]}]},
         "intelligence": {"operatives": {"idle": 1}},
         "air": {"wings": [{"wing": "W1", "missions": []}, {"wing": "W2", "missions": ["training"]}]},
         "navy": {"fleets": [{"fleet": "F", "task_forces": [{"name": "TF1", "mission": "hold"},
                                                            {"name": "TF2", "mission": "patrol"}]}]},
         "land": {"armies": [{"army": "A1", "divisions": 5, "orders": []},
                             {"army": "A2", "divisions": 5, "orders": [{"kind": "front"}]}], "division_count": 10},
         "wars": {"at_war": False, "enemies": [], "states_controlled": [1]}}
    s.update(over)
    return s


class Facts(unittest.TestCase):
    def test_every_fact_of_the_list(self):
        rows = {IR.key_of(r): r for r in IR.facts(snap("1936.01.01.00"))}
        idle = {k for k, r in rows.items() if r["idle"]}
        self.assertEqual(idle, {"idle:focus", "idle:officer_corps", "idle:research_slot:1", "idle:military_factories",
                                "idle:political_power", "idle:experience:army", "idle:operatives", "idle:air_wings",
                                "idle:fleets", "idle:armies"})
        for k in ("idle:research_slot:0", "idle:dockyards", "idle:civilian_factories", "idle:doctrine",
                  "idle:deployment", "idle:experience:navy"):
            self.assertIs(rows[k]["idle"], False, k)
        self.assertEqual(rows["idle:military_factories"]["amount"], 3)
        self.assertEqual(rows["idle:experience:army"]["level"], 50)     # the folder's cheapest buy

    def test_the_judged_level_of_political_power(self):
        s = snap("1936.01.01.00", politics={"political_power": 300.0, "saving_for": {"cost": 200}})
        r = [x for x in IR.facts(s) if x["fact"] == "political_power"][0]
        self.assertEqual((r["level"], r["idle"]), (350.0, False))          # saving for 200: 300 is no idle power
        plan = {"horizons": [{"targets": {"pp_reserve": 100}}]}
        s = snap("1936.01.01.00", politics={"political_power": 260.0})
        r = [x for x in IR.facts(s, plan) if x["fact"] == "political_power"][0]
        self.assertEqual((r["level"], r["idle"]), (250.0, True))
        s = snap("1936.01.01.00", politics={"political_power": 2000.0})
        r = [x for x in IR.facts(s) if x["fact"] == "political_power"][0]
        self.assertTrue(r["at_cap"])

    def test_an_unread_part_is_unread_never_idle(self):
        s = snap("1936.01.01.00")
        for k in ("alerts", "research", "politics", "doctrines", "air", "navy", "intelligence", "economy", "production"):
            s.pop(k)
        s["land"] = {}
        rows = IR.facts(s)
        self.assertTrue(rows)
        self.assertTrue(all(r["idle"] in (None, False) for r in rows))


class Spells(unittest.TestCase):
    def test_days_idle_kept_across_snapshots_and_through_an_unread_one(self):
        t = IR.IdleRows()
        t.step(snap("1936.01.01.00"), 0.0)
        t.step(snap("1936.01.11.00", research=None), 10.0)       # research unread: the spell goes on
        rows = {r["key"]: r for r in t.step(snap("1936.01.21.00"), 20.0)}
        self.assertEqual(rows["idle:research_slot:1"]["days_idle"], 20.0)
        self.assertEqual(rows["idle:research_slot:1"]["since"], "0.01.01")
        busy = snap("1936.01.31.00", research={"slots": [{"slot": 0, "researching": "a"}, {"slot": 1, "researching": "b"}]})
        rows = {r["key"]: r for r in t.step(busy, 30.0)}
        self.assertIsNone(rows["idle:research_slot:1"]["days_idle"])
        self.assertEqual(rows["idle:focus"]["days_idle"], 30.0)


class InTheDetector(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.mkdtemp()

    def tearDown(self):
        shutil.rmtree(self.tmp, ignore_errors=True)

    def test_issue_rows_with_days_and_the_file_the_watchdog_reads(self):
        det = Detector(self.tmp)
        det.snapshot(snap("1936.01.01.00"), [])
        det.snapshot(snap("1936.01.06.00"), [])
        det.flush()
        it = det.issues["idle:focus"]
        self.assertEqual((it["class"], it["lane"], it["severity"]), ("idling", "focus", "high"))
        self.assertEqual(it["numbers"]["days_idle"], 5.0)
        self.assertEqual(sink_of(it), "focus")
        self.assertEqual(sink_of(det.issues["idle:experience:army"]), "army experience")
        with open(os.path.join(self.tmp, "idle_rows.json"), encoding="utf-8") as f:
            rows = {r["key"]: r for r in json.load(f)["rows"]}
        self.assertEqual(rows["idle:focus"]["days_idle"], 5.0)
        with open(os.path.join(self.tmp, "issues_open.json"), encoding="utf-8") as f:
            op = json.load(f)
        self.assertIn("idle:focus", {r["key"] for r in op["idle"]})
        # a focus taken: the read closes the row as used; an unread alerts list would have kept it
        nofocus = snap("1936.01.07.00", alerts=None)
        det.snapshot(nofocus, [])
        self.assertNotIn(det.issues["idle:focus"]["state"], ("resolved", "failed", "ended_unknown"))
        det.snapshot(snap("1936.01.08.00", alerts=[]), [])
        self.assertEqual((det.issues["idle:focus"]["state"], det.issues["idle:focus"]["cause"]), ("resolved", "used"))


if __name__ == "__main__":
    unittest.main()
