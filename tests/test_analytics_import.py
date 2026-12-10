"""Importing a recorded run (INCREMENT-1 sections 5, 8.2 and 8.3).

The fixture is synthetic: tests/fixtures/analytics/make_synthetic.py writes it (invented values in the shapes of a
recorded run directory) and test_fixture_is_the_generator_output keeps the two equal."""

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
from hoi4_live.analytics.importers import import_run  # noqa: E402

sys.path.insert(0, os.path.join(ROOT, "tests", "fixtures", "analytics"))
import make_synthetic  # noqa: E402

FIXTURE = os.path.join(ROOT, "tests", "fixtures", "analytics", "synthetic_mini")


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
                         ("0a1b2c3d-4e5f-4a6b-8c7d-9e0f1a2b3c4d", "GER", "fair", "normal"))
        self.assertEqual(c.execute("SELECT status, clean, run_name, game_pid FROM session").fetchall(),
                         [("complete", 1, "synthetic_mini", 4242)])
        self.assertEqual(c.execute("SELECT count(*), min(reason) FROM timeline").fetchone(), (1, "start"))
        self.assertEqual(c.execute("SELECT platform, build_id FROM build").fetchone(),
                         ("macos", "0F1E2D3C-4B5A-4697-8877-665544332211"))

    def test_snapshot_points(self):
        self.assertEqual([(h, v) for h, v, _q in points(self.conn, "ind.factories.mil")][::2],
                         [(60788753, 61.0), (60802089, 88.0)])
        pp = points(self.conn, "pol.pp")
        self.assertEqual((pp[0][0], pp[0][1]), (60788753, 212.47))
        self.assertEqual((pp[-1][0], pp[-1][1]), (60802089, 140.06))
        self.assertEqual(points(self.conn, "pol.world_tension", "world")[0][:2], (60788753, 0.31))
        # estimates carry quality bit 1
        self.assertTrue(all(q == store.Q_ESTIMATE for _h, _v, q in points(self.conn, "res.exported")))
        self.assertTrue(all(q == 0 for _h, _v, q in points(self.conn, "pol.pp")))
        self.assertEqual(self.conn.execute("SELECT count(*) FROM raw_doc").fetchone()[0], 3)

    def test_daily_ic_from_tool_bodies(self):
        mil = points(self.conn, "ind.ic.mil", "country:GER")
        self.assertEqual(len(mil), 5)
        self.assertEqual((mil[0][0], round(mil[0][1], 3)), (60788984, 333.654))
        self.assertEqual(round(mil[3][1], 3), 133.853)  # the body under a rubber shortage
        self.assertEqual((mil[-1][0], round(mil[-1][1], 3)), (60801469, 505.697))
        self.assertTrue(all(q == store.Q_TIME_JOINED for _h, _v, q in mil))
        nav = points(self.conn, "ind.ic.nav")
        self.assertEqual((nav[0][0], round(nav[0][1], 3)), (60788984, 28.045))
        self.assertEqual((nav[-1][0], nav[-1][1]), (60801469, 0.0))
        eff = points(self.conn, "ind.ic.per_effective_factory")
        self.assertEqual(len(eff), 5)
        self.assertTrue(all(q == store.Q_ESTIMATE | store.Q_TIME_JOINED for _h, _v, q in eff))
        self.assertAlmostEqual(eff[0][1], 7.004, delta=0.001)
        self.assertAlmostEqual(eff[3][1], 4.899, delta=0.001)  # 1939.11.23.23 under a rubber shortage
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
        self.assertEqual(len(rows), 70)  # 69 + war.value
        got = {k: (u, kd, v) for k, u, kd, v in rows}
        self.assertEqual(got["ind.ic.mil"], ("IC/day", "flow", "OWN"))
        self.assertEqual(got["war.casualties_enemy"][2], "SEEN")
        self.assertEqual(got["ops.read_ms"][2], "OPS")

    def test_fixture_is_the_generator_output(self):
        want = make_synthetic.files()
        got = {}
        for base, _dirs, names in os.walk(FIXTURE):
            for name in names:
                path = os.path.join(base, name)
                with open(path, "r", encoding="utf-8", newline="") as f:
                    got[os.path.relpath(path, FIXTURE).replace(os.sep, "/")] = f.read()
        self.assertEqual(sorted(got), sorted(want))
        for rel in want:
            self.assertEqual(got[rel], want[rel], rel)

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

    def test_a_run_without_watcher_takes_its_tag_from_input_json(self):
        # a run driven by a script has no snapshots and no run_spec: the broker's input.json names the player
        shutil.rmtree(os.path.join(self.run, "state"))
        if os.path.exists(os.path.join(self.run, "run_spec.json")):
            os.remove(os.path.join(self.run, "run_spec.json"))
        with self.assertRaises(Exception):
            import_run(self.conn, self.run)
        with open(os.path.join(self.run, "input.json"), "w") as f:
            json.dump({"controller": "invented", "player": "QRV"}, f)
        rep = import_run(self.conn, self.run)
        self.assertEqual((rep["player"], rep["snapshots"], rep["clean"]), ("QRV", 0, False))

    def test_origin_save_runtime_and_call_errors(self):
        saves = os.path.join(self.run, "userdata", "save games")
        os.makedirs(saves)
        with open(os.path.join(saves, "QRV_bed.hoi4"), "wb") as f:
            f.write(b"HOI4txt\ninvented=1\n")
        with open(os.path.join(self.run, "userdata", "continue_game.json"), "w") as f:
            f.write('{\n\t"title":\t"bed",\n\t"filename":\t"QRV_bed.hoi4"\n}')
        with open(os.path.join(self.run, "hoi4-live-native"), "wb") as f:
            f.write(b"invented runtime")
        with open(os.path.join(self.run, "calls.jsonl"), "a") as f:
            f.write(json.dumps({"utc": 1.0, "tool": "hoi4_army_move", "isError": True, "source": "player",
                                "body": {"error": {"code": "province_unreachable", "message": "x"}}}) + "\n")
            f.write(json.dumps({"utc": 2.0, "tool": "hoi4_army_move", "isError": True, "body": "not json"}) + "\n")
            f.write(json.dumps({"utc": 3.0, "tool": "hoi4_overview", "isError": False, "body": {}}) + "\n")
        rep = import_run(self.conn, self.run)
        sha = __import__("hashlib").sha256(b"HOI4txt\ninvented=1\n").hexdigest()
        self.assertEqual(rep["origin_save"]["sha256"], sha)
        self.assertFalse(rep["origin_save"]["edited"])
        self.assertEqual(self.conn.execute("SELECT origin_save_sha256 FROM session").fetchone()[0], sha)
        kinds = dict(self.conn.execute("SELECT kind, path FROM source WHERE kind IN ('origin_save','runtime')"))
        self.assertEqual(kinds, {"origin_save": "origin:QRV_bed.hoi4", "runtime": "hoi4-live-native"})
        self.assertEqual(rep["call_errors"], {"province_unreachable": 1, "unknown": 1})
        self.assertEqual(sorted(r[0] for r in self.conn.execute("SELECT summary FROM event WHERE kind='call.error'")),
                         ["hoi4_army_move province_unreachable", "hoi4_army_move unknown"])

    def test_an_edited_origin_save_makes_the_run_unclean(self):
        saves = os.path.join(self.run, "userdata", "save games")
        os.makedirs(saves)
        with open(os.path.join(saves, "EDITED_QRV_bed_1.hoi4"), "wb") as f:
            f.write(b"HOI4txt\ninvented=1\n# hoi4_live save_edit v1 {}\n")
        with open(os.path.join(self.run, "userdata", "continue_game.json"), "w") as f:
            json.dump({"filename": "EDITED_QRV_bed_1.hoi4"}, f)
        rep = import_run(self.conn, self.run)
        self.assertTrue(rep["origin_save"]["edited"])
        self.assertEqual((rep["clean"], rep["edited_saves"]), (False, ["EDITED_QRV_bed_1.hoi4"]))
        # an unreadable continue_game.json is no origin and no failure
        with open(os.path.join(self.run, "userdata", "continue_game.json"), "w") as f:
            f.write("{broken")
        self.assertNotIn("origin_save", import_run(self.conn, self.run))

    def test_the_origin_is_the_launch_record_not_the_last_save(self):
        # review 1210 finding 5: the run started from an edited copy and then saved; continue_game.json names the
        # later, unmarked save; the launch record (runtime.json origin_save) names what the run started from
        saves = os.path.join(self.run, "userdata", "save games")
        os.makedirs(saves)
        with open(os.path.join(saves, "QRV_later.hoi4"), "wb") as f:
            f.write(b"HOI4txt\ninvented=2\n")
        with open(os.path.join(self.run, "userdata", "continue_game.json"), "w") as f:
            json.dump({"filename": "QRV_later.hoi4"}, f)
        with open(os.path.join(self.run, "runtime.json"), "w") as f:
            json.dump({"name": "invented-bin", "sha256": "ab" * 32, "bytes": 3,
                       "origin_save": {"file": "EDITED_QRV_bed_1.hoi4", "sha256": "cd" * 32, "bytes": 9,
                                       "edited": True}}, f)
        rep = import_run(self.conn, self.run)
        self.assertEqual(rep["origin_save"]["file"], "EDITED_QRV_bed_1.hoi4")
        self.assertEqual(rep["origin_save"]["from"], "runtime.json")
        self.assertEqual((rep["clean"], rep["edited_saves"]), (False, ["EDITED_QRV_bed_1.hoi4"]))
        self.assertEqual(self.conn.execute("SELECT origin_save_sha256 FROM session").fetchone()[0], "cd" * 32)
        # without a launch record the origin read after the run is labelled as such
        os.remove(os.path.join(self.run, "runtime.json"))
        rep = import_run(self.conn, self.run)
        self.assertEqual(rep["origin_save"]["from"], "continue_game.json after the run")

    def test_any_run_mark_makes_the_run_unclean(self):
        # review 1210 findings 1, 2: time in testing leaves a testing_session mark; such a run is never clean
        with open(os.path.join(self.run, "test_marks.jsonl"), "w") as f:
            f.write(json.dumps({"tool": "testing_session", "request": {"source": "plan mode test"}}) + "\n")
        rep = import_run(self.conn, self.run)
        self.assertFalse(rep["clean"])
        self.assertEqual(rep["run_marks"], {"testing_session": 1})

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


# The pattern behind 8 false reloads seen in a recorded run: a snapshot written up to 1.2 s after a clock row carries
# an older game hour than that row (its date was read before its write time). The fixture's clock is synthetic, so the
# pairs are built on 8 of its rows: (clock unix, clock hour, snapshot utc, snapshot hour).
FALSE_RELOAD_ROWS = (60, 120, 180, 260, 330, 400, 470, 540)
FALSE_RELOAD_LAG = ((0.5, 2), (0.6, 1), (0.1, 1), (0.3, 7), (1.2, 9), (0.6, 1), (0.1, 1), (0.4, 1))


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

    def test_eight_snapshots_written_after_a_newer_clock_row_stay_one_timeline(self):
        rows = self._clock()
        clock = [(r["unix"], gamehour.hour(r["date"])) for r in rows]
        pairs = []
        for i, (lag_s, lag_h) in zip(FALSE_RELOAD_ROWS, FALSE_RELOAD_LAG):
            cu, ch = clock[i]
            self.assertLess(lag_s, clock[i + 1][0] - cu)  # written before the next clock row
            pairs.append((cu + lag_s, ch - lag_h))
        for su, sh in pairs:
            self._snapshot(su, sh)
        self.assertEqual(interleaved_decreases(clock, pairs), 8)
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


if __name__ == "__main__":
    unittest.main()
