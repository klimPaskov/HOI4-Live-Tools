"""The reading side of the analytics store: own series against the plan's checkpoints and an AI baseline, the
stage packet's series, the post-mortem's "behind" and IC Graphs file, and the lookback's "behind" section.
Invented fixture only (tests/fixtures/analytics/synthetic_mini, GER, three snapshots 1939.05.10-1940.11.17)."""

import json
import os
import shutil
import sys
import tempfile
import unittest

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, ROOT)

from hoi4_live.analytics import checkpoints as C, import_run, open_store  # noqa: E402
from hoi4_live.observe import postmortem  # noqa: E402
from hoi4_live.planner import lookback, stage  # noqa: E402

FIXTURE = os.path.join(ROOT, "tests", "fixtures", "analytics", "synthetic_mini")
PLAN = {"checkpoints": [
    {"id": "cp_a", "by": "1939.12.31", "must": ["factories:GER >= 150", "stability >= 0.5", "factories:ITA >= 999",
                                                "tech_researched:radio"]},
    {"id": "cp_b", "by": "1940.10.1", "must": ["divisions >= 100"]},
    {"id": "cp_c", "by": "1941.6.1", "must": ["military_factories >= 200"]}]}
BASE = {"tag": "GER", "start_date": "1936.1.1", "rows": [
    {"date": "1939.06.01", "civilian_factories": 55, "military_factories": 60, "naval_factories": 9},
    {"date": "1940.01.01", "civilian_factories": 60, "military_factories": 70, "naval_factories": 10}]}


class Behind(unittest.TestCase):
    def setUp(self):
        self.dir = tempfile.mkdtemp()
        self.conn = open_store(os.path.join(self.dir, "s.sqlite"), role="analyst")
        import_run(self.conn, FIXTURE)

    def tearDown(self):
        self.conn.close()
        shutil.rmtree(self.dir, ignore_errors=True)

    def test_targets_are_read_from_the_plan_and_the_baseline(self):
        t = C.plan_targets(PLAN, "GER")
        self.assertEqual([(x["metric"], x["want"]) for x in t],
                         [("factories.total", 150.0), ("pol.stability", 0.5), ("land.divisions", 100.0),
                          ("ind.factories.mil", 200.0)])     # ITA and the tech condition are not ours to measure
        b = C.baseline_targets(BASE)
        self.assertIn(("factories.total", 140.0), [(x["metric"], x["want"]) for x in b if x["date"] == "1940.01.01"])

    def test_where_and_by_how_much_and_from_when(self):
        rep = C.behind(self.conn, PLAN, BASE)
        by = {(r["metric"], r["source"], r["date"]): r for r in rep["rows"]}
        total = by[("factories.total", "plan", "1939.12.31")]
        self.assertEqual((total["status"], total["have"], total["gap"], total["at"]), ("behind", 141.0, -9.0, "1939.12.07"))
        self.assertEqual(by[("pol.stability", "plan", "1939.12.31")]["status"], "met")
        self.assertEqual(by[("land.divisions", "plan", "1940.10.1")]["status"], "no_reading")   # last reading too old
        self.assertEqual(by[("ind.factories.mil", "plan", "1941.6.1")]["status"], "after_run")
        civ = by[("ind.factories.civ", "ai_baseline:GER-1936", "1940.01.01")]
        self.assertEqual((civ["status"], civ["gap"]), ("behind", -3.0))
        self.assertEqual(by[("ind.factories.mil", "ai_baseline:GER-1936", "1940.01.01")]["status"], "met")
        self.assertEqual(rep["from"]["ind.factories.civ|ai_baseline:GER-1936"], "1939.12.07")
        text = "\n".join(C.lines(rep))
        self.assertIn("factories (all three kinds) by 1939.12.31 (plan): 141, wanted 150, behind by 9 (6%)", text)
        self.assertIn("targets due in the run met", text)

    def test_the_packet_carries_own_series_by_month(self):
        pk = C.packet(self.conn)
        self.assertEqual(pk["ind.factories.civ"], [("1939.05", 50.0), ("1939.12", 57.0), ("1940.11", 64.0)])
        self.assertTrue(all(k in C.PACKET for k in pk))


class Wired(unittest.TestCase):
    def setUp(self):
        self.dir = tempfile.mkdtemp()
        self.run = os.path.join(self.dir, "synthetic_mini")
        shutil.copytree(FIXTURE, self.run)
        with open(os.path.join(self.run, "plan.json"), "w", encoding="utf-8") as fh:
            json.dump(PLAN, fh)

    def tearDown(self):
        shutil.rmtree(self.dir, ignore_errors=True)

    def reads(self):
        with open(os.path.join(self.run, C.READS), encoding="utf-8") as fh:
            return [json.loads(x) for x in fh]

    def test_the_post_mortem_writes_behind_and_an_ic_graphs_file(self):
        out = self.run + ".postmortem"
        os.makedirs(out)
        a = postmortem.step_analytics(self.run, out)
        self.assertTrue(a["ok"])
        self.assertGreater(a["icg"]["lines"], 0)
        with open(os.path.join(out, "icgraphs.txt"), encoding="utf-8") as fh:
            self.assertRegex(fh.readline(), r"^ 1:00, \d+ [A-Z][a-z]{2}, 1939 GER (MIL|NAV) 1 \d+\.\d{6}$")
        b = postmortem.step_behind(self.run, out, a)
        self.assertIn("factories.total", [r["metric"] for r in b["behind"]])
        self.assertEqual(self.reads()[-1]["by"], "postmortem")

    def test_the_stage_packet_carries_the_series(self):
        lines = stage.series_lines(self.run)
        self.assertIn("## Own series (analytics store; the last reading of each month)", lines)
        self.assertTrue(any(x.startswith("- civilian factories: 1939.05 50") for x in lines))
        self.assertTrue(any("behind by" in x and "wanted" in x for x in lines))
        self.assertEqual(self.reads()[-1]["by"], "stage")

    def test_the_lookback_names_measures_behind_in_earlier_runs(self):
        f = {"behind": {"series_read": 7, "lines": ["x"], "from": {"ind.factories.civ|ai_baseline:GER-1936": "1936.07.03"},
                        "behind": [{"metric": "ind.factories.civ", "source": "ai_baseline:GER-1936", "date": "1938.10.01",
                                    "want": 88, "have": 72, "gap": -16}]}}
        out, n = lookback.behind_lines([("run_a", f, {}), ("run_b", {"behind": {"lines": [], "series_read": 7}}, {}),
                                        ("run_c", {}, {})])
        self.assertEqual(n, 14)
        self.assertEqual(out, ["- ind.factories.civ below the AI baseline in 1 of 2 measured runs (worst -18% in run_a "
                               "by 1938.10.01; below the line from 1936.07.03 in run_a)"])


if __name__ == "__main__":
    unittest.main()
