"""M3 preparation: record_snapshot, the call the state recorder makes after writing a snapshot."""

import copy
import glob
import json
import os
import shutil
import sys
import tempfile
import unittest
from unittest import mock

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, ROOT)

from hoi4_live.analytics import import_run, open_store  # noqa: E402
from hoi4_live.analytics.live import STORE_ENV, ic_coverage, lines_missing_reason, record_snapshot  # noqa: E402

FIXTURE = os.path.join(ROOT, "tests", "fixtures", "analytics", "synthetic_mini")


def snapshots():
    out = []
    for p in sorted(glob.glob(os.path.join(FIXTURE, "state", "*.json"))):
        with open(p, "r", encoding="utf-8") as f:
            out.append((p, json.load(f)))
    return out


def snapshot_points(conn):
    return set(conn.execute(
        "SELECT m.key, e.key, p.hour, round(p.value, 6) FROM point p JOIN series s ON p.series_id=s.id JOIN metric m "
        "ON s.metric_id=m.id JOIN entity e ON s.entity_id=e.id JOIN source so ON s.source_id=so.id "
        "WHERE so.kind='snapshot_set'").fetchall())


class RecordSnapshot(unittest.TestCase):
    def setUp(self):
        self.dir = tempfile.mkdtemp()
        self.run = os.path.join(self.dir, "synthetic_mini")
        shutil.copytree(FIXTURE, self.run)
        self.conn = open_store(os.path.join(self.dir, "live.sqlite"), role="monitor")

    def tearDown(self):
        self.conn.close()
        shutil.rmtree(self.dir, ignore_errors=True)

    def test_same_series_as_the_run_importer(self):
        for p, doc in snapshots():
            out = record_snapshot(self.conn, doc, {"unix": doc["utc"], "date": doc["date"]}, run_dir=self.run, path=p)
            self.assertTrue(out["ok"], out)
            self.assertFalse(out["line_ic"])           # these snapshots carry no per-line IC yet
        ref = open_store(os.path.join(self.dir, "ref.sqlite"), role="analyst")
        import_run(ref, self.run)
        self.assertEqual(snapshot_points(self.conn), snapshot_points(ref))
        self.assertEqual(self.conn.execute("SELECT count(*), max(clean) FROM session").fetchone(), (1, 1))
        self.assertEqual(self.conn.execute("SELECT count(*) FROM raw_doc").fetchone()[0], 3)
        self.assertEqual(self.conn.execute("SELECT path FROM source WHERE kind='snapshot' ORDER BY path").fetchall(),
                         ref.execute("SELECT path FROM source WHERE kind='snapshot' ORDER BY path").fetchall())
        # a full import of the run later replaces the live session
        import_run(self.conn, self.run)
        self.assertEqual(self.conn.execute("SELECT count(*), max(importer) FROM session").fetchone(),
                         (1, "live_run_v1"))
        ref.close()

    def test_a_snapshot_on_another_drive_is_recorded_by_its_file_name(self):
        # Windows: relpath raises when the file and the run are on different drives
        (p, doc) = snapshots()[0]
        with mock.patch("hoi4_live.analytics.live.os.path.relpath", side_effect=ValueError("other mount")):
            out = record_snapshot(self.conn, doc, {"unix": doc["utc"], "date": doc["date"]}, run_dir=self.run, path=p)
        self.assertTrue(out["ok"], out)
        self.assertEqual(self.conn.execute("SELECT path FROM source WHERE kind='snapshot'").fetchall(),
                         [("state/%s" % os.path.basename(p),)])

    def test_per_line_ic_and_reload(self):
        (_p1, a), (_p2, b), (_p3, c) = snapshots()
        b = copy.deepcopy(b)
        b["production"]["lines_complete"] = True
        b["production"]["lines"] = [
            {"equipment": "infantry_equipment_1", "kind": "military", "factories": 10, "efficiency": 50.0,
             "ic_last_day": 35.0},
            {"equipment": "ship_hull_light_1", "kind": "naval", "factories": 5, "efficiency": 100.0,
             "ic_last_day": 12.5}]
        out = record_snapshot(self.conn, b, None, run_dir=self.run)
        self.assertTrue(out["line_ic"])
        got = dict(((m, e), v) for m, e, _h, v in snapshot_points(self.conn) if m.startswith(("ind.ic", "line.ic")))
        self.assertEqual(got[("ind.ic.mil", "country:GER")], 35.0)
        self.assertEqual(got[("ind.ic.nav", "country:GER")], 12.5)
        self.assertEqual(got[("line.ic", "equipment:ship_hull_light_1")], 12.5)
        self.assertEqual(got[("ind.ic.per_effective_factory", "country:GER")], 7.0)
        # a later date, then an earlier one: a reload starts a new timeline
        record_snapshot(self.conn, c, None, run_dir=self.run)
        out = record_snapshot(self.conn, a, None, run_dir=self.run)
        tls = self.conn.execute("SELECT reason, branch_hour FROM timeline ORDER BY id").fetchall()
        self.assertEqual([r[0] for r in tls], ["start", "reload"])
        self.assertEqual(tls[1][1], out["hour"])

    def test_missing_ic_is_named_never_silent(self):
        (_p1, a), (_p2, b), (_p3, c) = snapshots()
        full = copy.deepcopy(b)
        full["production"]["lines_complete"] = True
        full["production"]["lines"] = [{"equipment": "infantry_equipment_1", "kind": "military", "factories": 10,
                                        "efficiency": 50.0, "ic_last_day": 35.0}]
        partial = copy.deepcopy(c)
        partial["production"]["lines_complete"] = False
        partial["production"]["lines"] = full["production"]["lines"]
        for doc in (a, full, partial):
            self.assertTrue(record_snapshot(self.conn, doc, None, run_dir=self.run)["ok"])
        self.assertIsNone(lines_missing_reason(full))
        self.assertIn("partial", lines_missing_reason(partial))
        cov = ic_coverage(self.conn, 1)
        self.assertEqual(len(cov["days"]), 3)
        self.assertEqual([d["ic"] for _k, d in sorted(cov["days"].items())], [False, True, False])
        self.assertEqual(len(cov["problems"]), 2)               # the two days without IC, each with its reason
        self.assertTrue(all("no IC (" in p for p in cov["problems"]))

    def test_an_empty_session_fails_the_coverage_check(self):
        self.assertTrue(ic_coverage(self.conn, 99)["problems"])

    def test_never_raises(self):
        self.assertFalse(record_snapshot(self.conn, {"no": "date"}, None)["ok"])
        with mock.patch.dict(os.environ, {}, clear=True):
            self.assertIn("skipped", record_snapshot(None, snapshots()[0][1], None))
        with mock.patch.dict(os.environ, {STORE_ENV: os.path.join(self.dir, "env.sqlite")}, clear=True):
            self.assertTrue(record_snapshot(None, snapshots()[0][1], None, run_dir=self.run)["ok"])


if __name__ == "__main__":
    unittest.main()
