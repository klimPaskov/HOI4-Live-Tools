"""Importing the whole recorded live1206b run (INCREMENT-1 section 8.3), read-only. Needs HOI4_ANALYTICS_RUN to
name a copy of the run directory and is skipped otherwise. Kept on the development line when the public tests
moved to the synthetic fixture (test_analytics_import.py); recorded run data never goes into the public tests."""

import bisect
import glob
import json
import os
import shutil
import sys
import tempfile
import unittest

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, ROOT)

from hoi4_live.analytics import gamehour, open_store, store  # noqa: E402,F401
from hoi4_live.analytics.importers import import_run, live_run  # noqa: E402

RUN_ENV = "HOI4_ANALYTICS_RUN"


def points(conn, metric, entity=None):
    sql = ("SELECT p.hour, p.value, p.quality FROM point p JOIN series s ON p.series_id=s.id "
           "JOIN metric m ON s.metric_id=m.id JOIN entity e ON s.entity_id=e.id WHERE m.key=?")
    args = [metric]
    if entity:
        sql += " AND e.key=?"
        args.append(entity)
    return conn.execute(sql + " ORDER BY p.hour", args).fetchall()


def counts(conn):
    return {t: conn.execute("SELECT count(*) FROM %s" % t).fetchone()[0]
            for t in ("campaign", "session", "timeline", "source", "series", "point", "event", "raw_doc",
                      "metric", "entity", "build")}



def interleaved_decreases(clock, snaps):
    """Hour decreases when clock rows and snapshot records are merged by real time (the rejected rule)."""
    walk = sorted([(u, h) for u, h in clock] + [(u, h) for u, h in snaps])
    return sum(1 for a, b in zip(walk, walk[1:]) if b[1] < a[1])


def _full_run_dir():
    path = os.environ.get(RUN_ENV)
    if not path:
        return None, "%s is not set (it names a copy of the live1206b run directory)" % RUN_ENV
    if not os.path.isdir(os.path.join(path, "state")):
        return None, "%s does not name a run directory with state/" % RUN_ENV
    return path, None


_RUN, _WHY = _full_run_dir()


@unittest.skipIf(_RUN is None, _WHY or "")
class FullRun(unittest.TestCase):
    """INCREMENT-1 section 8.3 on the whole recorded run (read-only)."""

    @classmethod
    def setUpClass(cls):
        cls.dir = tempfile.mkdtemp()
        cls.db = os.path.join(cls.dir, "library.sqlite")
        cls.conn = open_store(cls.db, role="analyst")
        cls.report = import_run(cls.conn, _RUN)

    @classmethod
    def tearDownClass(cls):
        cls.conn.close()
        shutil.rmtree(cls.dir, ignore_errors=True)

    def _stat(self, metric):
        return self.conn.execute(
            "SELECT count(*), count(DISTINCT s.entity_id), sum(p.value), max(p.value), min(p.value) FROM point p "
            "JOIN series s ON p.series_id=s.id JOIN metric m ON s.metric_id=m.id WHERE m.key=?",
            (metric,)).fetchone()

    def test_totals(self):
        c = self.conn
        self.assertEqual(c.execute("SELECT count(DISTINCT s.metric_id) FROM series s "
                                   "WHERE EXISTS(SELECT 1 FROM point p WHERE p.series_id=s.id)").fetchone()[0], 69)
        # The spec's prototype gives 1,178 series and 98,320 points. The 3 series and 182 points it has more are
        # line.efficiency samples of naval lines (ship_hull_heavy_2 95, ship_hull_submarine_2 85, convoy_1 2) whose
        # snapshots hold efficiency null while factories > 0: a missing value, which writes no point
        # (INCREMENT-1 section 3, "never 0"). test_line_efficiency_gap pins that difference.
        self.assertEqual(c.execute("SELECT count(*) FROM series").fetchone()[0], 1178 - 3)
        self.assertEqual(c.execute("SELECT count(*) FROM point").fetchone()[0], 98320 - 182)
        self.assertEqual(self._stat("ind.ic.per_effective_factory")[0], 68)
        self.assertEqual((self.report["first_hour"], self.report["last_hour"]), (60788753, 60802089))
        self.assertEqual(c.execute("SELECT count(*) FROM raw_doc").fetchone()[0], 103)
        self.assertEqual(c.execute("SELECT count(*) FROM timeline").fetchone()[0], 1)
        self.assertEqual(self.report["event_logs"], {"decisions.jsonl": 4165, "game-actions.jsonl": 3804,
                                                     "issues.jsonl": 9790, "escalations.jsonl": 772,
                                                     "issue_outcomes.jsonl": 830})
        self.assertEqual(c.execute("SELECT count(*) FROM event").fetchone()[0], 19361)
        self.conn.execute("PRAGMA wal_checkpoint(TRUNCATE)")
        self.assertLess(os.path.getsize(self.db), 20 * 1024 * 1024)

    def test_reload_rule_on_the_whole_run(self):
        clock, snaps = [], []
        with open(os.path.join(_RUN, "clock.jsonl"), "r", encoding="utf-8") as f:
            for line in f:
                if line.strip():
                    r = json.loads(line)
                    clock.append((r["unix"], gamehour.hour(r["date"])))
        for path in glob.glob(os.path.join(_RUN, "state", "*.json")):
            with open(path, "r", encoding="utf-8") as f:
                doc = json.load(f)
            snaps.append((doc["utc"], gamehour.hour(doc["date"])))
        self.assertEqual(sum(1 for a, b in zip(clock, clock[1:]) if b[1] < a[1]), 0)
        self.assertEqual(interleaved_decreases(clock, snaps), 8)
        self.assertEqual(self.report["timelines"], 1)

    def test_line_efficiency_gap(self):
        groups = {}
        for path in glob.glob(os.path.join(_RUN, "state", "*.json")):
            with open(path, "r", encoding="utf-8") as f:
                doc = json.load(f)
            by_eq = {}
            for line in doc["production"]["lines"]:
                by_eq.setdefault(line["equipment"], []).append(line)
            for eq, lines in by_eq.items():
                if sum(x.get("factories") or 0 for x in lines) > 0 and all(x.get("efficiency") is None
                                                                            for x in lines):
                    groups[eq] = groups.get(eq, 0) + 1
        self.assertEqual(sum(groups.values()), 182)
        self.assertEqual(len(groups), 3)

    def test_metric_values(self):
        n, _e, total, top, low = self._stat("ind.ic.mil")
        self.assertEqual(n, 68)
        self.assertAlmostEqual(total, 26659.956, delta=0.001)
        self.assertAlmostEqual(top, 487.202, places=3)
        self.assertAlmostEqual(low, 38.722, places=3)
        self.assertEqual(points(self.conn, "ind.ic.mil")[0][0], 60788984)
        hi = [h for h, v, _q in points(self.conn, "ind.ic.mil") if abs(v - top) < 1e-9]
        lo = [h for h, v, _q in points(self.conn, "ind.ic.mil") if abs(v - low) < 1e-9]
        # the same maximum is delivered again 20 hours later (calls.jsonl row 741 and a later body)
        self.assertEqual((hi[0], lo), (60792323, [60801469]))
        self.assertAlmostEqual(self._stat("ind.ic.nav")[2], 1926.215, delta=0.001)
        self.assertEqual(self._stat("line.ic")[:2], (829, 15))
        self.assertEqual(self._stat("div.strength")[:2], (15838, 171))
        self.assertEqual(self._stat("wing.aircraft")[:2], (2602, 26))
        self.assertEqual(self._stat("war.casualties_own")[:2], (1584, 21))
        self.assertEqual(self._stat("occ.resistance")[:2], (1796, 56))
        self.assertEqual(self._stat("land.divisions")[3], 169)
        self.assertEqual(self._stat("ind.civ.consumer_goods")[0], 102)
        self.assertEqual(self._stat("ind.civ.traded_est")[0], 102)
        self.assertEqual(self.report["metrics"]["ind.civ.consumer_goods"]["nulls"], 1)
        self.assertEqual(self.report["metrics"]["ind.civ.traded_est"]["nulls"], 1)
        self.assertEqual(self._stat("sup.mean")[0], 97)
        self.assertEqual(self.report["hour_replacements"], 2)

    def test_ic_ratio_per_body(self):
        """IC-SEMANTICS.md 6.3: r = military IC / sum(active x efficiency/100), per complete body."""
        clock = []
        with open(os.path.join(_RUN, "clock.jsonl"), "r", encoding="utf-8") as f:
            for line in f:
                if line.strip():
                    r = json.loads(line)
                    clock.append((r["unix"], gamehour.hour(r["date"])))
        clock.sort()
        unix = [u for u, _h in clock]
        snaps = []
        for path in glob.glob(os.path.join(_RUN, "state", "*.json")):
            with open(path, "r", encoding="utf-8") as f:
                doc = json.load(f)
            snaps.append((gamehour.hour(doc["date"]), bool(doc["production"]["resource_shortages"])))
        snaps.sort()
        snap_hours = [h for h, _s in snaps]
        bodies = []
        with open(os.path.join(_RUN, "calls.jsonl"), "r", encoding="utf-8") as f:
            for line in f:
                if live_run.PL_TOOL not in line:
                    continue
                row = json.loads(line)
                if row.get("tool") != live_run.PL_TOOL or live_run.body_complete(row) is not None:
                    continue
                vals = live_run.body_values(row["body"])
                if not vals["_denominator"] or vals["_denominator"] <= 0:
                    continue
                j = bisect.bisect_left(unix, row["utc"])
                k = min((i for i in (j - 1, j) if 0 <= i < len(unix)), key=lambda i: abs(unix[i] - row["utc"]))
                bodies.append((abs(unix[k] - row["utc"]), clock[k][1], vals["ic_mil"] / vals["_denominator"]))
        self.assertEqual(len(bodies), 70)
        self.assertEqual(sum(1 for d, _h, _r in bodies if d <= 1.0), 69)
        low = [(h, r) for _d, h, r in bodies if r < 6.0]
        self.assertEqual(len(low), 7)
        quiet = []
        for h, r in [(h, r) for _d, h, r in bodies]:
            i = bisect.bisect_right(snap_hours, h)
            before = snaps[i - 1][1] if i > 0 else None
            after = snaps[i][1] if i < len(snaps) else None
            if r < 6.0:
                self.assertTrue(before or after, gamehour.text(h))
            if before is False and after is False:
                quiet.append(r)
        self.assertEqual(len(quiet), 59)
        self.assertTrue(all(6.7 <= r <= 7.7 for r in quiet), (min(quiet), max(quiet)))


if __name__ == "__main__":
    unittest.main()
