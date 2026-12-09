"""Importing a recorded run (INCREMENT-1 sections 5, 8.2 and 8.3).

The fixture is a trimmed copy of live1206b (tests/fixtures/analytics/extract_mini.py). The full-run class needs
HOI4_ANALYTICS_RUN to name a copy of the whole live1206b run directory and is skipped otherwise."""

import bisect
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

from hoi4_live.analytics import gamehour, open_store, store  # noqa: E402
from hoi4_live.analytics.importers import import_run, live_run  # noqa: E402

FIXTURE = os.path.join(ROOT, "tests", "fixtures", "analytics", "live1206b_mini")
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


class Fixture(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.dir = tempfile.mkdtemp()
        cls.conn = open_store(os.path.join(cls.dir, "library.sqlite"), role="analyst")
        cls.report = import_run(cls.conn, FIXTURE)

    @classmethod
    def tearDownClass(cls):
        cls.conn.close()
        shutil.rmtree(cls.dir, ignore_errors=True)

    def test_identity(self):
        c = self.conn
        self.assertEqual(c.execute("SELECT count(*) FROM campaign").fetchone()[0], 1)
        self.assertEqual(c.execute("SELECT playthrough_id, player_tag, mode, difficulty FROM campaign").fetchone(),
                         ("12801da8-900f-4bcd-ac70-282263bcea5a", "GER", "fair", "normal"))
        self.assertEqual(c.execute("SELECT status, clean, run_name, game_pid FROM session").fetchall(),
                         [("complete", 1, "live1206b_mini", 57102)])
        self.assertEqual(c.execute("SELECT count(*), min(reason) FROM timeline").fetchone(), (1, "start"))
        self.assertEqual(c.execute("SELECT platform, build_id FROM build").fetchone(),
                         ("macos", "B8BF4554-DC8D-3381-B277-9F4E6230CBA5"))

    def test_snapshot_points(self):
        self.assertEqual([(h, v) for h, v, _q in points(self.conn, "ind.factories.mil")][::2],
                         [(60788753, 83.0), (60802089, 3.0)])
        pp = points(self.conn, "pol.pp")
        self.assertEqual((pp[0][0], pp[0][1]), (60788753, 310.83))
        self.assertEqual((pp[-1][0], pp[-1][1]), (60802089, 375.92))
        self.assertEqual(points(self.conn, "pol.world_tension", "world")[0][:2], (60788753, 0.28))
        # estimates carry quality bit 1
        self.assertTrue(all(q == store.Q_ESTIMATE for _h, _v, q in points(self.conn, "res.exported")))
        self.assertTrue(all(q == 0 for _h, _v, q in points(self.conn, "pol.pp")))
        self.assertEqual(self.conn.execute("SELECT count(*) FROM raw_doc").fetchone()[0], 3)

    def test_daily_ic_from_tool_bodies(self):
        mil = points(self.conn, "ind.ic.mil", "country:GER")
        self.assertEqual(len(mil), 5)
        self.assertEqual((mil[0][0], round(mil[0][1], 3)), (60788984, 437.455))
        self.assertEqual(round(mil[3][1], 3), 382.132)  # calls.jsonl row 1117
        self.assertEqual((mil[-1][0], round(mil[-1][1], 3)), (60801469, 38.722))
        self.assertTrue(all(q == store.Q_TIME_JOINED for _h, _v, q in mil))
        nav = points(self.conn, "ind.ic.nav")
        self.assertEqual((nav[0][0], round(nav[0][1], 3)), (60788984, 43.475))
        self.assertEqual((nav[-1][0], nav[-1][1]), (60801469, 0.0))
        eff = points(self.conn, "ind.ic.per_effective_factory")
        self.assertEqual(len(eff), 5)
        self.assertTrue(all(q == store.Q_ESTIMATE | store.Q_TIME_JOINED for _h, _v, q in eff))
        self.assertAlmostEqual(eff[0][1], 7.05, delta=0.01)
        self.assertAlmostEqual(eff[3][1], 5.736, delta=0.001)  # 1939.12.15.01 under a rubber shortage
        line_ic = self.conn.execute(
            "SELECT count(DISTINCT e.key) FROM series s JOIN metric m ON s.metric_id=m.id "
            "JOIN entity e ON s.entity_id=e.id WHERE m.key='line.ic'").fetchone()[0]
        self.assertGreater(line_ic, 5)

    def test_report(self):
        r = self.report
        self.assertEqual(r["hour_replacements"], 2)
        self.assertEqual(len(r["join_over_1s"]), 1)
        self.assertAlmostEqual(r["join_over_1s"][0]["seconds"], 4.33, places=2)
        self.assertEqual(r["bodies"], {"used": 7, "skipped": {}})
        self.assertEqual(r["timelines"], 1)
        self.assertEqual((r["first_hour"], r["last_hour"]), (60788753, 60802089))
        self.assertEqual(r["events_total"], 1000)
        self.assertEqual(r["metrics"]["ind.ic.mil"]["points"], 5)
        stored = json.loads(self.conn.execute("SELECT report FROM import_log").fetchone()[0])
        self.assertEqual(stored["points"], r["points"])

    def test_events(self):
        c = self.conn
        kinds = dict(c.execute("SELECT substr(kind, 1, instr(kind || '.', '.') - 1), count(*) FROM event "
                               "GROUP BY 1").fetchall())
        self.assertEqual(kinds, {"decision": 200, "action": 200, "issue": 200, "escalation": 200,
                                 "issue_outcome": 200})
        self.assertEqual(c.execute("SELECT count(*) FROM event WHERE kind LIKE 'action.%' AND hour IS NULL "
                                   "AND utc IS NOT NULL AND timeline_id IS NULL").fetchone()[0], 200)
        self.assertEqual(c.execute("SELECT hour, kind FROM event WHERE kind LIKE 'decision.%' ORDER BY id "
                                   "LIMIT 1").fetchone(), (60788714, "decision.autopilot_action"))
        self.assertEqual(c.execute("SELECT count(*) FROM event WHERE length(summary) > 200").fetchone()[0], 0)

    def test_no_exe_and_no_absolute_path_is_stored(self):
        c = self.conn
        self.assertEqual(c.execute("SELECT count(*) FROM event WHERE detail LIKE '%\"exe\"%'").fetchone()[0], 0)
        self.assertEqual(c.execute("SELECT count(*) FROM source WHERE path LIKE '/%' OR path LIKE '%:\\%'")
                         .fetchone()[0], 0)
        home = os.path.expanduser("~")
        for table, col in (("event", "detail"), ("source", "path"), ("import_log", "report")):
            self.assertEqual(c.execute("SELECT count(*) FROM %s WHERE %s LIKE ?" % (table, col),
                                       ("%" + home + "%",)).fetchone()[0], 0, table)

    def test_series_rows_carry_registry_fields(self):
        rows = self.conn.execute("SELECT key, unit, kind, visibility FROM metric").fetchall()
        self.assertEqual(len(rows), 69)
        got = {k: (u, kd, v) for k, u, kd, v in rows}
        self.assertEqual(got["ind.ic.mil"], ("IC/day", "flow", "OWN"))
        self.assertEqual(got["war.casualties_enemy"][2], "SEEN")
        self.assertEqual(got["ops.read_ms"][2], "OPS")

    def test_importing_twice_gives_identical_counts(self):
        before = counts(self.conn)
        again = import_run(self.conn, FIXTURE)
        self.assertTrue(again.get("replaced_session"))
        self.assertEqual(counts(self.conn), before)
        self.assertEqual(again["points"], self.report["points"])


class Behaviour(unittest.TestCase):
    """Missing values, rollback and reload detection, on edited copies of the fixture."""

    def setUp(self):
        self.dir = tempfile.mkdtemp()
        self.run = os.path.join(self.dir, "run")
        shutil.copytree(FIXTURE, self.run)
        self.conn = open_store(os.path.join(self.dir, "library.sqlite"), role="analyst")

    def tearDown(self):
        self.conn.close()
        shutil.rmtree(self.dir, ignore_errors=True)

    def _edit_snapshot(self, name, fn):
        path = os.path.join(self.run, "state", name + ".json")
        with open(path, "r", encoding="utf-8") as f:
            doc = json.load(f)
        fn(doc)
        with open(path, "w", encoding="utf-8") as f:
            json.dump(doc, f)

    def test_missing_null_and_boolean_values_write_no_point(self):
        self._edit_snapshot("1939.12.07.15", lambda d: d["politics"].update(political_power=None, stability=True))
        self._edit_snapshot("1940.11.17.10", lambda d: d["politics"].pop("political_power"))
        rep = import_run(self.conn, self.run)
        self.assertEqual([h for h, _v, _q in points(self.conn, "pol.pp")], [60788753])
        self.assertEqual(len(points(self.conn, "pol.stability")), 2)
        self.assertEqual(rep["metrics"]["pol.pp"]["nulls"], 2)
        self.assertEqual(rep["metrics"]["pol.stability"]["nulls"], 1)

    def test_failed_import_writes_nothing(self):
        with mock.patch.object(store, "put_points", side_effect=RuntimeError("disk full")):
            with self.assertRaises(RuntimeError):
                import_run(self.conn, self.run)
        self.assertEqual(sum(counts(self.conn).values()), 0)

    def test_incomplete_and_unclean_runs(self):
        os.remove(os.path.join(self.run, "closed.json"))
        self._edit_snapshot("1939.12.07.15", lambda d: d.update(test_marks=1))
        import_run(self.conn, self.run)
        self.assertEqual(self.conn.execute("SELECT status, clean FROM session").fetchone(), ("incomplete", 0))

    def test_a_clock_going_back_opens_a_reload_timeline(self):
        path = os.path.join(self.run, "clock.jsonl")
        with open(path, "r", encoding="utf-8") as f:
            rows = [json.loads(line) for line in f if line.strip()]
        last = rows[-1]
        rows.append({"unix": last["unix"] + 3600, "date": "1940.01.01.01", "paused": False, "speed": None})
        rows.append({"unix": last["unix"] + 3610, "date": "1940.01.03.01", "paused": False, "speed": None})
        with open(path, "w", encoding="utf-8") as f:
            f.write("\n".join(json.dumps(r) for r in rows) + "\n")
        rep = import_run(self.conn, self.run)
        self.assertEqual(rep["timelines"], 2)
        tl = self.conn.execute("SELECT id, parent_id, reason, branch_hour FROM timeline ORDER BY id").fetchall()
        self.assertEqual(tl[1][1:], (tl[0][0], "reload", gamehour.hour("1940.01.01.01")))
        # the snapshots were written before the reload, so all stay on the first timeline
        self.assertEqual(self.conn.execute("SELECT count(DISTINCT timeline_id) FROM series").fetchone()[0], 1)

    def test_bodies_too_far_from_the_clock_are_skipped(self):
        path = os.path.join(self.run, "calls.jsonl")
        with open(path, "r", encoding="utf-8") as f:
            rows = [json.loads(line) for line in f if line.strip()]
        rows[0]["utc"] += 3600.0 * 24 * 365
        rows[1]["isError"] = True
        with open(path, "w", encoding="utf-8") as f:
            f.write("\n".join(json.dumps(r) for r in rows) + "\n")
        rep = import_run(self.conn, self.run)
        self.assertEqual(rep["bodies"]["skipped"], {"join_over_5s": 1, "is_error": 1})
        self.assertEqual(rep["bodies"]["used"], 5)


# The 8 (clock row, snapshot) pairs of live1206b where a snapshot written up to 1.2 s after a clock row carries an
# older game hour (its date was read before its write time): (clock unix, clock hour, snapshot utc, snapshot hour).
FALSE_RELOADS = (
    (1796560334.791, 60792395, 1796560335.3, 60792393),
    (1796560427.577, 60792567, 1796560428.2, 60792566),
    (1796563200.092, 60797794, 1796563200.2, 60797793),
    (1796563345.58, 60798057, 1796563345.9, 60798050),
    (1796563622.967, 60798577, 1796563624.2, 60798568),
    (1796565012.693, 60801144, 1796565013.3, 60801143),
    (1796565105.442, 60801317, 1796565105.5, 60801316),
    (1796565156.891, 60801415, 1796565157.3, 60801414),
)


def interleaved_decreases(clock, snaps):
    """Hour decreases when clock rows and snapshot records are merged by real time (the rejected rule)."""
    walk = sorted([(u, h) for u, h in clock] + [(u, h) for u, h in snaps])
    return sum(1 for a, b in zip(walk, walk[1:]) if b[1] < a[1])


class Reloads(unittest.TestCase):
    """Timeline cuts come from one monotone source: clock.jsonl in file order with each row's own date."""

    def setUp(self):
        self.dir = tempfile.mkdtemp()
        self.run = os.path.join(self.dir, "run")
        shutil.copytree(FIXTURE, self.run)
        self.conn = open_store(os.path.join(self.dir, "library.sqlite"), role="analyst")
        with open(os.path.join(self.run, "state", "1939.12.07.15.json"), "r", encoding="utf-8") as f:
            self.template = json.load(f)

    def tearDown(self):
        self.conn.close()
        shutil.rmtree(self.dir, ignore_errors=True)

    def _snapshot(self, utc, hour):
        doc = dict(self.template, utc=utc, date=gamehour.text(hour))
        with open(os.path.join(self.run, "state", doc["date"] + ".json"), "w", encoding="utf-8") as f:
            json.dump(doc, f)

    def _clock(self):
        with open(os.path.join(self.run, "clock.jsonl"), "r", encoding="utf-8") as f:
            return [json.loads(line) for line in f if line.strip()]

    def test_the_eight_false_reloads_of_live1206b_stay_one_timeline(self):
        clock = [(r["unix"], gamehour.hour(r["date"])) for r in self._clock()]
        for cu, ch, _su, _sh in FALSE_RELOADS:
            self.assertIn((cu, ch), clock)  # the fixture holds the real clock rows of every pair
        for _cu, _ch, su, sh in FALSE_RELOADS:
            self._snapshot(su, sh)
        self.assertEqual(interleaved_decreases(clock, [(su, sh) for _c, _h, su, sh in FALSE_RELOADS]), 8)
        rep = import_run(self.conn, self.run)
        self.assertEqual(rep["timelines"], 1)
        self.assertEqual(rep["snapshots"], 3 + 8)
        self.assertEqual(self.conn.execute("SELECT count(*), min(reason) FROM timeline").fetchone(), (1, "start"))

    def test_a_snapshot_read_before_a_reload_stays_on_the_old_timeline(self):
        rows = self._clock()
        last = rows[-1]
        rows.append({"unix": last["unix"] + 100, "date": "1940.01.01.01", "paused": False, "speed": None})
        rows.append({"unix": last["unix"] + 110, "date": "1940.01.02.01", "paused": False, "speed": None})
        with open(os.path.join(self.run, "clock.jsonl"), "w", encoding="utf-8") as f:
            f.write("\n".join(json.dumps(r) for r in rows) + "\n")
        # read at 1940.11.20.01 on the old timeline, written 2 s after the reload's first clock row
        self._snapshot(last["unix"] + 102, gamehour.hour("1940.11.20.01"))
        # read and written on the new timeline
        self._snapshot(last["unix"] + 112, gamehour.hour("1940.01.02.05"))
        rep = import_run(self.conn, self.run)
        self.assertEqual(rep["timelines"], 2)
        tl = dict(self.conn.execute(
            "SELECT p.hour, s.timeline_id FROM point p JOIN series s ON p.series_id=s.id JOIN metric m "
            "ON s.metric_id=m.id WHERE m.key='pol.pp'").fetchall())
        first, second = [r[0] for r in self.conn.execute("SELECT id FROM timeline ORDER BY id")]
        self.assertEqual(tl[gamehour.hour("1940.11.20.01")], first)
        self.assertEqual(tl[gamehour.hour("1940.01.02.05")], second)

    def test_without_a_clock_the_snapshot_records_are_the_source(self):
        os.remove(os.path.join(self.run, "clock.jsonl"))
        os.remove(os.path.join(self.run, "calls.jsonl"))
        self._snapshot(self.template["utc"] + 3600, gamehour.hour("1939.06.01.01"))  # written later, older date
        rep = import_run(self.conn, self.run)
        self.assertEqual(rep["timelines"], 2)
        self.assertEqual(self.conn.execute("SELECT reason, branch_hour FROM timeline ORDER BY id").fetchall(),
                         [("start", None), ("reload", gamehour.hour("1939.06.01.01"))])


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
