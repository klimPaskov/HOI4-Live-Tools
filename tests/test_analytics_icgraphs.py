"""The IC Graphs formats: its collector output files in, the store out in that format and its CSV, and its views
in the offline report. Invented data only."""

import os
import shutil
import subprocess
import sys
import tempfile
import unittest
import json

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, ROOT)

from hoi4_live.analytics import gamehour, open_store, report, report_icg  # noqa: E402
from hoi4_live.analytics.importers import icgraphs  # noqa: E402
from hoi4_live.analytics.store import VisibilityError, open_omni  # noqa: E402

TAGS = {"GER": 300.0, "ITA": 120.0, "SOV": 280.0, "USA": 150.0, "SWE": 40.0, "D01": 5.0}


def output_text(days=40, reload_at=None, start=(1938, 3, 1)):
    """Invented collector output: one MIL, NAV and CIV line per tag and day (GER's MIL split over two lines)."""
    lines = []
    h0 = gamehour.hour("%d.%d.%d.1" % start)
    day = 0
    while day < days:
        h = h0 + 24 * day
        y, mo, d = (int(x) for x in gamehour.text(h).split(".")[:3])
        for tag, base in sorted(TAGS.items()):
            v = base + day
            if tag == "GER":
                lines.append(" 1:00, %d %s, %04d GER MIL 1 %.6f     " % (d, icgraphs.ABBR[mo - 1], y, v / 2))
                lines.append("DLL:  1:00, %d %s, %04d GER MIL 1 %.6f" % (d, icgraphs.MONTHS[mo - 1].capitalize(), y,
                                                                         v / 2))
            else:
                lines.append(" 1:00, %d %s, %04d %s MIL 1 %.6f" % (d, icgraphs.ABBR[mo - 1], y, tag, v))
            lines.append(" 1:00, %d %s, %04d %s NAV 1 %.6f" % (d, icgraphs.ABBR[mo - 1], y, tag, v / 10))
            lines.append(" 1:00, %d %s, %04d %s CIV 1 %.6f" % (d, icgraphs.ABBR[mo - 1], y, tag, 2 * v))
        day += 1
        if reload_at is not None and day == reload_at:
            reload_at, day = None, day - 10
    junk = ["garbage line", " 1:00, 1 Mar, 1938 GER MIL 1 34", " 1:00, 1 Mar, 1938 GER OIL 1 3.000000", ""]
    return "\n".join(junk + lines) + "\n"


class Formats(unittest.TestCase):
    def setUp(self):
        self.dir = tempfile.mkdtemp()
        self.db = os.path.join(self.dir, "library.sqlite")
        self.conn = open_omni(self.db, role="analyst")

    def tearDown(self):
        self.conn.close()
        shutil.rmtree(self.dir, ignore_errors=True)

    def _file(self, name="output_1.txt", **kw):
        path = os.path.join(self.dir, name)
        with open(path, "w", encoding="utf-8") as f:
            f.write(output_text(**kw))
        return path

    def _points(self, metric, ent):
        return self.conn.execute(
            "SELECT p.hour, p.value, s.timeline_id FROM point p JOIN series s ON p.series_id=s.id JOIN metric m ON "
            "s.metric_id=m.id JOIN entity e ON s.entity_id=e.id WHERE m.key=? AND e.key=? ORDER BY s.timeline_id, "
            "p.hour", (metric, ent)).fetchall()

    def test_parse_line_grammar(self):
        r = icgraphs.parse_line(" 1:00, 17 Sep, 1937 SOV CIV 1 623.700000     ")
        self.assertEqual((gamehour.text(r["day"]), r["tag"], r["type"], r["value"], r["strict"]),
                         ("1937.09.17.01", "SOV", "CIV", 623.7, True))
        self.assertIsNone(icgraphs.parse_line(" 1:00, 17 Sep, 1937 SOV CIV 1 623"))      # no fraction
        self.assertIsNone(icgraphs.parse_line(" 1:00, 17 Sep, 937 SOV CIV 1 6.0"))      # not 4 digits
        self.assertIsNone(icgraphs.parse_line(" 1:00, 31 Feb, 1937 SOV CIV 1 6.0"))     # no such day
        self.assertFalse(icgraphs.parse_line(" 1:00, 1 Jan, 1937 D01 MIL 1 1.0")["strict"])

    def test_import_sums_lines_keeps_digit_tags_and_counts_errors(self):
        rep = icgraphs.import_output(self.conn, self._file())
        self.assertEqual((rep["errors"], rep["other_types"], rep["digit_tags"], rep["timelines"]),
                         (2, {"OIL": 1}, ["D01"], 1))
        ger = self._points("icg.ic.mil", "country:GER")
        self.assertEqual(len(ger), 40)
        self.assertEqual(ger[0][1], 300.0)                         # two half lines add up
        self.assertEqual(self._points("icg.ic.civ", "country:SOV")[3][1], 2 * 283.0)
        self.assertEqual(len(self._points("icg.ic.mil", "country:D01")), 40)
        again = icgraphs.import_output(self.conn, self._file())
        self.assertTrue(again["replaced_session"])
        self.assertEqual(self.conn.execute("SELECT count(*) FROM session").fetchone()[0], 1)

    def test_a_reload_is_a_new_timeline_not_a_sum(self):
        rep = icgraphs.import_output(self.conn, self._file(days=30, reload_at=20))
        self.assertEqual(rep["timelines"], 2)
        pts = self._points("icg.ic.mil", "country:ITA")
        first = [p for p in pts if p[2] == pts[0][2]]
        self.assertEqual(len(first), 20)
        self.assertEqual(len(pts), 20 + 20)                         # days 10..29 again on the second timeline
        self.assertTrue(all(v == 120.0 + (h - pts[0][0]) / 24 for h, v, _t in pts))   # never summed

    def test_omni_only(self):
        lib = open_store(os.path.join(self.dir, "lib2.sqlite"), role="analyst")
        try:
            with self.assertRaises(VisibilityError):
                icgraphs.import_output(lib, self._file())
        finally:
            lib.close()

    def test_round_trip_output_file_and_csv(self):
        rep = icgraphs.import_output(self.conn, self._file(days=12))
        out = os.path.join(self.dir, "output_export.txt")
        ex = icgraphs.export_output(self.conn, out, rep["session_id"])
        self.assertEqual(ex["skipped_tags"], ["D01"])
        self.assertEqual(ex["lines"], 12 * 5 * 3)
        conn2 = open_omni(os.path.join(self.dir, "again.sqlite"), role="analyst")
        try:
            rep2 = icgraphs.import_output(conn2, out)
            self.assertEqual((rep2["errors"], rep2["points"]), (0, rep["points"] - 12 * 3))
        finally:
            conn2.close()
        with open(out, "r", encoding="utf-8") as f:
            self.assertEqual(f.readline(), " 1:00, 1 Mar, 1938 GER CIV 1 600.000000\n")
        csv_path = os.path.join(self.dir, "x.csv")
        res = icgraphs.export_csv(self.conn, csv_path, rep["session_id"], types=("MIL",), tags=["ITA"])
        with open(csv_path, "r", encoding="utf-8") as f:
            rows = f.read().splitlines()
        self.assertEqual(rows[:3], ["date,series,metric,daily,cumulative", "1938-03-01,ITA,MIL,120,120",
                                    "1938-03-02,ITA,MIL,121,241"])
        self.assertEqual(res["rows"], 12)
        self.assertEqual(icgraphs.number(687.6355239999999), "687.635524")

    def test_views(self):
        self.assertEqual(report_icg.smooth([(0, 1.0), (24, 3.0), (24 * 10, 5.0)], days=7),
                         [(0, 1.0), (24, 2.0), (240, 5.0)])               # a gap shortens the window, never zero
        per = {"GER": {0: 10.0, 24: 10.0}, "SOV": {0: 30.0, 24: 30.0}, "SWE": {24: 0.0}}
        self.assertEqual(report_icg.groups(per), {"Axis": ["GER"], "Allies": ["SOV"], "Other": ["SWE"]})
        self.assertEqual(report_icg.shares([("a", [(0, 1.0), (24, 1.0)]), ("b", [(0, 3.0)])]),
                         [("a", [(0, 25.0)]), ("b", [(0, 75.0)])])
        self.assertEqual(report_icg.rankings(per), [["SOV", 30.0, 75.0, 60.0], ["GER", 10.0, 25.0, 20.0]])

    def test_report_and_cli(self):
        path = self._file(days=40)
        p = subprocess.run([sys.executable, "-m", "hoi4_live.analytics", "icg-import", "--file", path, "--store",
                            self.db, "--run-name", "r1"], cwd=ROOT, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                           universal_newlines=True, timeout=60)
        doc = json.loads(p.stdout)
        self.assertEqual((p.returncode, doc["timelines"], doc["errors"]), (0, 1, 2))
        out_dir = os.path.join(self.dir, "rep")
        self.conn.close()
        self.conn = open_omni(self.db, role="analyst")
        res = report.build(self.conn, out_dir, session=doc["session_id"])
        with open(res["html"], "r", encoding="utf-8") as f:
            text = f.read()
        self.assertIn("IC by country (IC Graphs views)", text)
        self.assertIn("factions: share of the world", text)
        self.assertGreaterEqual(text.count("<svg"), 12)
        self.assertNotIn("<script", text.lower())
        out = os.path.join(self.dir, "e.csv")
        p = subprocess.run([sys.executable, "-m", "hoi4_live.analytics", "icg-export", "--store", self.db, "--omni",
                            "--session", str(doc["session_id"]), "--out", out, "--format", "csv"], cwd=ROOT,
                           stdout=subprocess.PIPE, stderr=subprocess.PIPE, universal_newlines=True, timeout=60)
        self.assertEqual((p.returncode, json.loads(p.stdout)["rows"]), (0, 40 * 6 * 3))

    def cli(self, *args, role="analyst"):
        p = subprocess.run([sys.executable, "-m", "hoi4_live.analytics", *args], cwd=ROOT, stdout=subprocess.PIPE,
                           stderr=subprocess.PIPE, universal_newlines=True, timeout=60,
                           env=dict(os.environ, HOI4_ANALYTICS_ROLE=role))
        return p.returncode, json.loads(p.stdout)

    def test_every_reader_opens_what_icg_import_wrote(self):
        db, out = os.path.join(self.dir, "own", "library.sqlite"), os.path.join(self.dir, "rep")
        os.makedirs(os.path.dirname(db))
        code, doc = self.cli("icg-import", "--file", self._file(days=40), "--store", db)
        self.assertEqual(code, 0, doc)
        for args in (("report", "--out", out), ("metrics",)):           # without the option: named, no empty store made
            for store in (db, doc["store"]):
                code, err = self.cli(*args, "--store", store)
                self.assertEqual((code, "add --omni" in err["message"]), (1, True), err)
        self.assertFalse(os.path.exists(db))
        code, res = self.cli("report", "--store", db, "--omni", "--out", out)
        self.assertEqual(code, 0, res)
        with open(res["html"], encoding="utf-8") as f:
            self.assertIn("IC by country (IC Graphs views)", f.read())
        code, res = self.cli("metrics", "--store", db, "--omni")
        metric = next(m["id"] for m in res["metrics"] if m["points"])
        session = "session:%d" % doc["session_id"]
        for args in (("series", "--metric", metric, "--entity", "country:ITA"), ("events",), ("anomalies",),
                     ("compare", "--metric", metric, "--entity", "country:ITA", "--a", session, "--b", session),
                     ("export-csv", "--metric", metric, "--out", os.path.join(self.dir, "all.csv"))):
            code, res = self.cli(*args, "--store", db, "--omni")
            self.assertEqual(code, 0, (args, res))
        # a library with sessions of its own: only what is not in it points to the other partition
        open_store(db, role="analyst").close()
        self.assertEqual(self.cli("metrics", "--store", db)[0], 0)
        self.assertIn("add --omni", self.cli("report", "--store", db, "--out", out)[1]["message"])

    def test_a_player_never_opens_it_and_is_not_pointed_to_it(self):
        self._file()
        for args in (("report", "--out", self.dir, "--omni"), ("metrics", "--omni"), ("report", "--out", self.dir)):
            code, err = self.cli(*args, "--store", self.db, role="player")
            self.assertEqual((code, "--omni" in err["message"]), (1, False), err)


if __name__ == "__main__":
    unittest.main()
