"""M6 without the game: comparison of two timelines/sessions/campaigns, anomaly flags, the offline HTML report."""

import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import unittest

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, ROOT)

from hoi4_live.analytics import anomalies, gamehour, import_run, open_store, report  # noqa: E402
from hoi4_live.analytics.compare import CompareError, compare  # noqa: E402

FIXTURE = os.path.join(ROOT, "tests", "fixtures", "analytics", "synthetic_mini")
D1, D2, D3 = 60788753, 60793814, 60802089   # the fixture's snapshot hours


def _edit(run, name, fn):
    path = os.path.join(run, name)
    with open(path, "r", encoding="utf-8") as f:
        doc = json.load(f)
    fn(doc)
    with open(path, "w", encoding="utf-8") as f:
        json.dump(doc, f)


class Store(unittest.TestCase):
    """Two sessions of one campaign: the fixture, and a copy where PP differs on 1939.12.07."""

    @classmethod
    def setUpClass(cls):
        cls.dir = tempfile.mkdtemp()
        cls.conn = open_store(os.path.join(cls.dir, "library.sqlite"), role="analyst")
        import_run(cls.conn, FIXTURE)
        other = os.path.join(cls.dir, "variant")
        shutil.copytree(FIXTURE, other)
        _edit(other, "session.json", lambda d: d["game"].update(pid=1))
        _edit(other, "state/1939.12.07.15.json", lambda d: d["politics"].update(political_power=158.31))
        import_run(cls.conn, other)

    @classmethod
    def tearDownClass(cls):
        cls.conn.close()
        shutil.rmtree(cls.dir, ignore_errors=True)


class Compare(Store):
    def test_difference_series_and_first_divergence(self):
        out = compare(self.conn, "pol.pp", {"session": 1}, {"session": 2}, step="day")
        self.assertEqual((out["a"]["entity"], out["b"]["entity"]), ("country:GER", "country:GER"))
        self.assertEqual([r["diff"] for r in out["diff"]], [0.0, 100.0, 0.0])
        self.assertEqual(out["summary"]["first_divergence"]["date"], "1939.12.07.01")
        self.assertEqual(out["summary"]["largest_diff"]["diff"], 100.0)
        self.assertEqual(out["summary"]["final_diff"], 0.0)
        self.assertEqual(out["summary"]["a"]["n"], 3)
        same = compare(self.conn, "ind.factories.mil", {"session": 1}, {"session": 2}, step="day")
        self.assertIsNone(same["summary"]["first_divergence"])

    def test_tolerances(self):
        out = compare(self.conn, "pol.pp", {"session": 1}, {"session": 2}, step="day", rel_tol=2.0)
        self.assertIsNone(out["summary"]["first_divergence"])
        out = compare(self.conn, "pol.pp", {"session": 1}, {"session": 2}, step="day", abs_tol=150)
        self.assertIsNone(out["summary"]["first_divergence"])

    def test_alignment_by_days_since_start(self):
        out = compare(self.conn, "pol.pp", {"timeline": 1}, {"timeline": 2}, step="day", align="days_since_start")
        self.assertEqual([r["days"] for r in out["diff"]], [0.0, round((D2 - D1 - (D2 - D1) % 24) / 24.0, 3),
                                                             round((D3 - D1 - (D3 - D1) % 24) / 24.0, 3)])
        self.assertEqual(out["summary"]["first_divergence"]["days"], out["diff"][1]["days"])

    def test_missing_buckets_stay_missing(self):
        # weekly snapshots against daily IC bodies: only buckets both sides sampled are compared
        out = compare(self.conn, "ind.ic.mil", {"session": 1}, {"session": 2}, step="day")
        self.assertEqual(out["summary"]["common_buckets"], 5)
        out = compare(self.conn, "pol.pp", {"session": 1}, {"session": 2}, step="day", max_rows=1)
        self.assertTrue(out["downsampled"] or out["truncated"])
        self.assertLessEqual(len(out["diff"]), 1)

    def test_sides(self):
        out = compare(self.conn, "pol.pp", {"campaign": 1}, {"session": 1}, step="week")
        self.assertEqual(out["a"]["session"], 2)  # a campaign resolves to its latest session
        with self.assertRaises(CompareError):
            compare(self.conn, "pol.pp", {"session": 99}, {"session": 1})
        with self.assertRaises(CompareError):
            compare(self.conn, "line.ic", {"session": 1}, {"session": 2})  # many entities: name one
        with self.assertRaises(CompareError):
            compare(self.conn, "pol.pp", {"session": 1}, {"session": 2}, step="raw")


class Anomalies(unittest.TestCase):
    def test_gap(self):
        pts = [(h * 24 * 7, 1.0) for h in range(10)] + [(24 * 7 * 30, 1.0)]
        flags = anomalies.series_flags(pts, "stock")
        self.assertEqual([f[0] for f in flags], ["gap"])
        self.assertEqual(flags[0][2], [24 * 7 * 9, 24 * 7 * 30])

    def test_jump_beyond_a_robust_threshold(self):
        vals = [10, 11, 10, 12, 11, 10, 11, 60, 61, 60]
        flags = anomalies.series_flags([(i * 168, float(v)) for i, v in enumerate(vals)], "stock")
        self.assertEqual([(f[0], f[2]) for f in flags], [("jump", [6 * 168, 7 * 168])])
        self.assertGreater(flags[0][3]["robust_z"], 6)

    def test_a_step_series_is_scaled_by_its_steps(self):
        vals = [0, 0, 0, 1, 1, 1, 2, 2, 3, 3, 3, 4]
        self.assertEqual(anomalies.series_flags([(i * 168, float(v)) for i, v in enumerate(vals)], "stock"), [])

    def test_flat_flow_only(self):
        pts = [(i * 168, 5.0) for i in range(8)]
        self.assertEqual([f[0] for f in anomalies.series_flags(pts, "flow")], ["flat"])
        self.assertEqual(anomalies.series_flags(pts, "stock"), [])
        short = [(i * 24, 5.0) for i in range(8)]
        self.assertEqual(anomalies.series_flags(short, "flow"), [])  # 7 days is not a flat line


class Scan(Store):
    def test_scan_bounded_with_evidence(self):
        out = anomalies.scan(self.conn, session=1, top=3)
        self.assertEqual(len(out["items"]), 3)
        self.assertTrue(out["truncated"])
        for it in out["items"]:
            ev = it["evidence"]
            self.assertIn(ev["source"]["kind"], ("tool_log", "snapshot_set"))
            self.assertEqual(len(ev["hours"]), 2)
        self.assertLessEqual(len(anomalies.scan(self.conn, top=10 ** 6)["items"]), anomalies.MAX_TOP)

    def test_snapshot_evidence_names_the_raw_documents(self):
        # the fixture has 3 snapshots, too few to score: check the evidence of a snapshot series directly
        sid, src = self.conn.execute(
            "SELECT s.id, s.source_id FROM series s JOIN metric m ON s.metric_id=m.id JOIN timeline t ON "
            "s.timeline_id=t.id WHERE m.key='pol.pp' AND t.session_id=2").fetchone()
        ev = anomalies._evidence(self.conn, sid, src, [D1, D2])
        self.assertEqual(ev["source"]["kind"], "snapshot_set")
        docs = ev["raw_docs"]
        self.assertEqual(len(docs), 2)
        self.assertTrue(docs and all(re.match(r"^state/\d{4}\.\d\d\.\d\d\.\d\d\.json$", d["path"]) for d in docs))


class Report(Store):
    def test_self_contained_html_and_csv(self):
        out_dir = os.path.join(self.dir, "report")
        res = report.build(self.conn, out_dir, session=1)
        with open(res["html"], "r", encoding="utf-8") as f:
            text = f.read()
        self.assertTrue(text.startswith("<!DOCTYPE html>"))
        self.assertNotRegex(text, r"(?i)(src|href)=['\"]?https?:")
        self.assertNotIn("<script", text.lower())
        self.assertNotIn("<link", text.lower())
        self.assertGreaterEqual(text.count("<svg"), 40)
        self.assertIn("1939.12.07.15: 58.31", text)   # exact values on the points
        self.assertNotIn(os.path.expanduser("~"), text)
        with open(res["csv"], "r", encoding="utf-8") as f:
            head = f.readline().strip()
        self.assertEqual(head, "date,series,metric,daily,cumulative,hour,unit,quality,session")
        self.assertGreater(res["csv_rows"], 100)

    def test_a_gap_breaks_the_line(self):
        svg = report.svg_chart([("x", [(0, 1.0), (168, 2.0), (336, 3.0), (5000, 4.0), (5168, 5.0)])], 0, 5168,
                               "u", "t")
        self.assertEqual(svg.count("<polyline"), 2)

    def test_cli(self):
        db = os.path.join(self.dir, "library.sqlite")
        out_dir = os.path.join(self.dir, "cli-report")

        def run(*args):
            p = subprocess.run([sys.executable, "-m", "hoi4_live.analytics"] + list(args), cwd=ROOT,
                               stdout=subprocess.PIPE, stderr=subprocess.PIPE, universal_newlines=True, timeout=120)
            return p.returncode, json.loads(p.stdout)

        code, doc = run("compare", "--store", db, "--metric", "pol.pp", "--a", "session:1", "--b", "session:2",
                        "--step", "day")
        self.assertEqual((code, doc["summary"]["first_divergence"]["hour"]), (0, gamehour.hour("1939.12.07.01")))
        code, doc = run("anomalies", "--store", db, "--entity", "country:GER", "--top", "2")
        self.assertEqual((code, len(doc["items"]) <= 2), (0, True))
        code, doc = run("report", "--store", db, "--out", out_dir, "--session", "1")
        self.assertEqual(code, 0)
        self.assertTrue(os.path.isfile(os.path.join(out_dir, "report.html")))


class Causes(unittest.TestCase):
    """Flags classed by a likely ordinary cause the store shows; the rest stay unexplained."""

    def setUp(self):
        from hoi4_live.analytics import store as st
        self.dir = tempfile.mkdtemp()
        c = self.conn = open_store(os.path.join(self.dir, "c.sqlite"), role="analyst")
        c.execute("BEGIN")
        camp = st.get_or_create_campaign(c, None, "AAA")
        sess = c.execute("INSERT INTO session(campaign_id, run_name, status, clean, imported_utc, importer) "
                         "VALUES(?,?,?,?,?,?)", (camp, "r", "complete", 1, 0, "t")).lastrowid
        tl = c.execute("INSERT INTO timeline(session_id, reason) VALUES(?, 'start')", (sess,)).lastrowid
        self.src = c.execute("INSERT INTO source(session_id, kind, path, sha256, bytes) VALUES(?,?,?,?,?)",
                             (sess, "snapshot_set", "state/", "0" * 64, 0)).lastrowid
        self.ev_src = c.execute("INSERT INTO source(session_id, kind, path, sha256, bytes) VALUES(?,?,?,?,?)",
                                (sess, "event_log", "decisions.jsonl", "0" * 64, 0)).lastrowid
        self.tl, self.st, self.week = tl, st, 168
        c.execute("COMMIT")

    def tearDown(self):
        self.conn.close()
        shutil.rmtree(self.dir, ignore_errors=True)

    def series(self, metric, entity, values, kind="stock", hours=None):
        st, c = self.st, self.conn
        c.execute("BEGIN")
        mid = st.get_or_create_metric(c, {"id": metric, "version": 1, "unit": "u", "kind": kind,
                                          "visibility": "OWN"}, "x" * 64)
        sid = st.get_or_create_series(c, mid, st.get_or_create_entity(c, entity), self.tl, self.src)
        hours = hours or [i * self.week for i in range(len(values))]
        st.put_points(c, sid, [(h, v, 0) for h, v in zip(hours, values)])
        c.execute("COMMIT")

    def event(self, hour, kind, summary=""):
        self.conn.execute("INSERT INTO event(timeline_id, source_id, hour, kind, summary, detail) VALUES(?,?,?,?,?,?)",
                          (self.tl, self.ev_src, hour, kind, summary, "{}"))

    def causes(self, **kw):
        out = anomalies.scan(self.conn, session=1, top=100, **kw)
        return [(it["metric"], it["cause"]["class"]) for it in out["items"]], out

    def test_classes(self):
        base = [10, 11, 10, 12, 11, 10, 11]
        self.series("xp.army", "country:AAA", [v * 10 for v in base] + [1, 2, 3])  # fell: spent
        self.series("pol.pp", "country:AAA", base + [80, 81, 80])                 # a war started in the window
        self.event(7 * self.week - 5, "decision.war_started", "war with BBB")
        self.series("mp.available", "country:AAA", base + [10, 90, 91])           # nothing in the store explains it
        self.series("line.ic", "equipment:gun", base + [70, 71, 70])
        self.series("line.ic", "equipment:tank", [50, 50, 50, 50, 50, 50, 50, 5, 5, 5])   # moved at the same time
        self.series("eq.produced", "archetype:boat", [0.0] * 10, kind="flow")
        got = dict(self.causes(entity_prefix="country:")[0])
        self.assertEqual(got, {"xp.army": "experience_spent", "pol.pp": "known_event",
                               "mp.available": "unexplained"})
        got, out = self.causes(metrics=["line.ic", "eq.produced"])
        self.assertIn(("line.ic", "lines_reassigned"), got)
        self.assertIn(("eq.produced", "zero_throughout"), got)
        lines = [it for it in out["items"] if it["cause"]["class"] == "lines_reassigned"][0]
        self.assertTrue(lines["cause"]["evidence"]["other_lines_changed"])
        only, out = self.causes(entity_prefix="country:", only=("unexplained",))
        self.assertEqual(only, [("mp.available", "unexplained")])
        self.assertEqual(out["causes"]["unexplained"], 1)

    def test_gaps(self):
        hours = [i * self.week for i in range(8)] + [30 * self.week, 31 * self.week]
        self.series("ind.factories.mil", "country:AAA", [10, 11, 10, 12, 11, 10, 11, 10, 60, 61], hours=hours)
        got, out = self.causes()
        self.assertIn(("ind.factories.mil", "recording_gap"), got)    # no series of the source sampled inside
        self.assertIn(("ind.factories.mil", "sample_gap"), got)       # the jump spans that gap


if __name__ == "__main__":
    unittest.main()
