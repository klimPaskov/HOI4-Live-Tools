"""Mod metric lines from game.log (importer game_log_v1) on a synthetic mod, and save copies as evidence.

The synthetic mod "PWR" has three contenders (n, s, w), two line prefixes, a calendar that starts in 1801, a
missing month, a missing field, an unknown field and kind, a repeated engine prefix, a midnight wrap, a reload,
a truncated last line; a second log ends in a crash."""

import json
import os
import shutil
import subprocess
import sys
import tempfile
import unittest

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, ROOT)

from hoi4_live.analytics import gamehour, open_store, report  # noqa: E402
from hoi4_live.analytics.importers import game_log, saves  # noqa: E402
from hoi4_live.analytics.store import VisibilityError, open_omni  # noqa: E402

MAP = {
    "format": 1, "name": "pwr_race", "player_tag": "OBSERVER",
    "rules": [
        {"name": "race", "match": {"prefix": "PWR race:"}, "fields": {"syntax": "kv"}, "kind_field": "kind",
         "series": [
             {"kinds": ["month"], "pattern": "^share_(?P<entity>[a-z]+)$", "id": "mod.pwr.share",
              "entity_kind": "contender", "unit": "%"},
             {"kinds": ["month"], "pattern": "^peak_(?P<entity>[a-z]+)$", "id": "mod.pwr.peak",
              "entity_kind": "contender", "unit": "%"},
             {"kinds": ["month"], "field": "collapse", "id": "mod.pwr.collapse", "unit": "score"}],
         "ignore": ["month"],
         "event_kinds": ["start", "crossed", "victory", "stalemate"]},
        {"name": "road", "match": {"prefix": "PWR road:"}, "fields": {"syntax": "kv"}, "kind_field": "kind",
         "event_kinds": ["checkpoint", "front", "start_check_passed"]}],
    "milestones": [
        {"name": "cp01", "class": "required", "when": {"event": {"rule": "road", "kind": "checkpoint",
                                                               "where": {"cp": "01"}}}},
        {"name": "cp05", "class": "required", "window": {"from": "1801.10.1", "to": "1802.6.30"},
         "when": {"event": {"rule": "road", "kind": "checkpoint", "where": {"cp": "05"}}}},
        {"name": "cp09", "class": "required", "when": {"event": {"rule": "road", "kind": "checkpoint",
                                                               "where": {"cp": "09"}}}},
        {"name": "crossed", "class": "required", "when": {"event": {"rule": "race", "kind": "crossed"}}},
        {"name": "held", "class": "required", "not_before": "1802.6.1",
         "when": {"event": {"rule": "race", "kind": "victory"}}},
        {"name": "n_share_60", "class": "required",
         "when": {"threshold": {"metric": "mod.pwr.share", "entity": "contender:n", "op": ">=", "value": 60},
                  "before": "1802.1.1"}},
        {"name": "all_in_reach", "class": "required",
         "when": {"all": {"metric": "mod.pwr.peak", "op": ">=", "value": 50}}},
        {"name": "branch_cp20", "class": "conditional",
         "condition": {"event": {"rule": "road", "kind": "front", "where": {"key": "north"}}},
         "when": {"event": {"rule": "road", "kind": "checkpoint", "where": {"cp": "20"}}}},
        {"name": "other_cp21", "class": "conditional",
         "condition": {"event": {"rule": "road", "kind": "front", "where": {"key": "south"}}},
         "when": {"event": {"rule": "road", "kind": "checkpoint", "where": {"cp": "21"}}}},
        {"name": "cp22", "class": "optional", "when": {"event": {"rule": "road", "kind": "checkpoint",
                                                               "where": {"cp": "22"}}}}],
    "end": {"any": [{"event": {"rule": "race", "kind": "victory"}}, {"event": {"rule": "race", "kind": "stalemate"}}]},
    "classification": [{"label": "victory", "when": {"event": {"rule": "race", "kind": "victory"}}},
                       {"label": "stalemate", "when": {"event": {"rule": "race", "kind": "stalemate"}}}],
    "default_label": "unfinished",
    "tests": [{"name": "close_run", "when": {"every": [
        {"all": {"metric": "mod.pwr.peak", "op": ">=", "value": 50}},
        {"event": {"rule": "race", "kind": "crossed"}},
        {"not": {"event": {"rule": "race", "kind": "victory"}, "before": "1802.6.1"}}]}}],
    "report": {"compare": ["mod.pwr.share", "mod.pwr.peak"], "score": ["mod.pwr.collapse"]},
}


def month_date(m):
    """Month m (1 = 1801.04) -> engine date text."""
    y, mo = 1801 + (m + 2) // 12, (m + 2) % 12 + 1
    return "%d.%02d.01.12" % (y, mo)


class Log(object):
    def __init__(self, start=23 * 3600 + 50 * 60):
        self.lines, self.wall = [], start

    def add(self, date, text, step=40, double=False):
        w = self.wall % 86400
        stamp = "[%02d:%02d:%02d][%s]: " % (w // 3600, w % 3600 // 60, w % 60, date)
        self.lines.append(("[23:00:00][1801.01.01.01]: " if double else "") + stamp + text)
        self.wall += step

    def text(self, truncated=None):
        return "\n".join(self.lines) + "\n" + (truncated or "")


def month_line(m, bump=0, drop=()):
    f = {"share_n": 42 + 2 * m + bump, "share_s": 30 + m, "share_w": 20 + m, "peak_n": 42 + 2 * m,
         "peak_s": 30 + 2 * m, "peak_w": 20 + 3 * m, "collapse": 5 * m}
    return "PWR race: kind=month month=%d " % m + " ".join("%s=%d" % kv for kv in sorted(f.items())
                                                           if kv[0] not in drop)


def synthetic_log(path, crash=False):
    log = Log()
    log.add("1801.03.01.12", "PWR road: kind=start_check_passed")
    log.add("1801.03.01.12", "PWR race: kind=start base=10 men=3")
    log.add("1801.03.01.13", "[effect.cpp:12] some engine text without a metric")
    for m in range(1, 16):
        if m == 8:
            continue                                         # a missing month
        extra = " mood=7" if m == 3 else ""
        log.add(month_date(m), month_line(m, drop=("share_w",) if m == 6 else ()) + extra, double=(m == 4))
        if m == 2:
            log.add(month_date(m), "PWR road: kind=checkpoint cp=01 resolved=1 way=ai")
        if m == 7:
            log.add(month_date(m), "PWR road: kind=checkpoint cp=05 resolved=1 way=ai")
            log.add(month_date(m), "PWR race: kind=weird x=1")
        if m == 11:
            log.add(month_date(m), "PWR road: kind=front key=north opened_by=ai timing=0")
        if m == 14:
            log.add(month_date(m), "PWR race: kind=crossed score=80 month=14")
    if crash:
        log.add(month_date(15), "Unhandled exception in the map thread", step=5)
        return _write(path, log.text())
    for m in range(12, 22):                                  # reload to month 12
        log.add(month_date(m), month_line(m, bump=1))
        if m == 17:
            log.add(month_date(m), "PWR race: kind=crossed score=81 month=17")
    log.add(month_date(21), "PWR race: kind=victory winner=n tag=NNN month=21")
    return _write(path, log.text(truncated="[00:20:00][1803.01.01.12]: PWR race: kind=month month=22 share_n=5"))


def _write(path, text):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "w", encoding="utf-8") as f:
        f.write(text)
    return path


class EnginePrefix(unittest.TestCase):
    def test_last_prefix_wins_and_dates_as_written(self):
        wall, h, msg = game_log.engine_prefix("[15:26:44][1748.03.02.12]: [15:32:30][1748.03.31.12]: MOD x: a=1")
        self.assertEqual((wall, gamehour.text(h), msg), (15 * 3600 + 32 * 60 + 30, "1748.03.31.12", "MOD x: a=1"))
        wall, h, msg = game_log.engine_prefix("[13:01:02][effect.cpp:12]: text")
        self.assertEqual((wall, h, msg), (13 * 3600 + 62, None, "text"))
        self.assertEqual(game_log.engine_prefix("no prefix")[2], "no prefix")

    def test_map_validation(self):
        with self.assertRaises(game_log.MapError) as cm:
            game_log.compile_map({"name": "x", "rules": [{"name": "r", "match": {}, "series": [
                {"field": "a", "id": "bad"}]}], "milestones": [{"name": "m", "class": "maybe"}]})
        text = str(cm.exception)
        for part in ("match needs prefix or regex", "id must look like", "class"):
            self.assertIn(part, text)
        with self.assertRaises(game_log.MapError):
            game_log.compile_map(dict(MAP, milestones=[{"name": "a", "when": {"milestone": "nope"}}]))


class Import(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.dir = tempfile.mkdtemp()
        cls.lib = os.path.join(cls.dir, "store", "library.sqlite")
        os.makedirs(os.path.dirname(cls.lib))
        cls.log = synthetic_log(os.path.join(cls.dir, "run1", "game.log"))
        cls.m = game_log.compile_map(MAP)
        cls.conn = game_log.open_target(cls.lib, cls.m, role="analyst")
        cls.rep = game_log.import_game_log(cls.conn, cls.log, cls.m)

    @classmethod
    def tearDownClass(cls):
        cls.conn.close()
        shutil.rmtree(cls.dir, ignore_errors=True)

    def test_omni_partition_by_default(self):
        self.assertEqual(self.conn.partition, "omni")
        with self.assertRaises(VisibilityError):
            open_omni(self.lib, role="player")
        lib = open_store(self.lib, role="analyst")
        with self.assertRaises(VisibilityError):
            game_log.import_game_log(lib, self.log, self.m)
        lib.close()

    def test_series_timelines_and_missing_samples(self):
        s = self.rep["summary"]
        self.assertEqual((s["first_date"], s["timelines"], s["reloads"]), ("1801.03.01.12", 2, ["1802.03.01.12"]))
        self.assertEqual(s["midnight_wraps"], 1)
        self.assertGreater(s["game_days_per_real_hour"], 0)
        # 14 months before the reload, 10 after: share n/s, peak n/s/w, collapse every month, share w once less
        self.assertEqual(self.rep["points"], 14 * 7 - 1 + 10 * 7)
        self.assertEqual(self.rep["series"], 7 * 2)
        rows = self.conn.execute(
            "SELECT p.hour FROM point p JOIN series s ON p.series_id=s.id JOIN metric m ON s.metric_id=m.id "
            "JOIN entity e ON s.entity_id=e.id JOIN timeline t ON s.timeline_id=t.id WHERE m.key='mod.pwr.share' "
            "AND e.key='contender:w' AND t.reason='start' ORDER BY p.hour").fetchall()
        self.assertNotIn(gamehour.hour(month_date(6)), [r[0] for r in rows])   # missing field: no point
        self.assertNotIn(gamehour.hour(month_date(8)), [r[0] for r in rows])   # missing month: no point
        self.assertEqual(self.conn.execute("SELECT count(*) FROM metric WHERE visibility='OMNI'").fetchone()[0], 3)

    def test_nothing_dropped_silently(self):
        self.assertEqual(self.rep["unknown_fields"], {"mood": 1})
        self.assertEqual(self.rep["unknown_kinds"], {"weird": 1})
        ev = self.rep["events"]
        self.assertEqual(ev["modlog.truncated_line"], 1)
        self.assertEqual(ev["modlog.race.start"], 1)
        self.assertEqual(ev["modlog.road.checkpoint"], 2)
        detail = json.loads(self.conn.execute("SELECT detail FROM event WHERE kind='modlog.race.unknown_fields'")
                            .fetchone()[0])
        self.assertEqual(detail["fields"], {"mood": "7"})

    def test_milestones_on_the_surviving_history(self):
        st = {r["name"]: (r["status"], r["date"]) for r in self.rep["milestones"]}
        self.assertEqual(st["cp01"], ("met", month_date(2)))
        self.assertEqual(st["cp05"][0], "met")
        self.assertEqual(st["cp09"], ("missing", None))
        self.assertEqual(st["crossed"], ("met", month_date(17)))   # the crossing before the reload was undone
        self.assertEqual(st["held"], ("met", month_date(21)))
        self.assertEqual(st["n_share_60"], ("met", month_date(9)))
        self.assertEqual(st["all_in_reach"][0], "met")
        self.assertEqual(st["branch_cp20"][0], "missing")
        self.assertEqual(st["other_cp21"][0], "not_applicable")
        self.assertEqual(st["cp22"][0], "not_recorded")
        s = self.rep["summary"]
        self.assertEqual((s["end"], s["classification"], s["terminal"]), ("clean_end", "victory", True))
        self.assertEqual(self.rep["tests"], [{"name": "close_run", "passed": True}])
        self.assertEqual(self.conn.execute("SELECT status, clean FROM session").fetchone(), ("complete", 0))

    def test_reimport_is_idempotent(self):
        again = game_log.import_game_log(self.conn, self.log, self.m)
        self.assertTrue(again["replaced_session"])
        self.assertEqual(again["points"], self.rep["points"])
        self.assertEqual(self.conn.execute("SELECT count(*) FROM session WHERE run_name='run1'").fetchone()[0], 1)
        type(self).rep = again

    def test_crash_is_non_terminal(self):
        path = synthetic_log(os.path.join(self.dir, "run2", "game.log"), crash=True)
        rep = game_log.import_game_log(self.conn, path, self.m)
        s = rep["summary"]
        self.assertEqual((s["end"], s["terminal"], s["classification"]), ("crash", False, "unfinished"))
        self.assertEqual(s["truncated_line"], None)
        self.assertEqual(self.conn.execute("SELECT status FROM session WHERE id=?",
                                           (rep["session_id"],)).fetchone()[0], "incomplete")


class Saves(unittest.TestCase):
    def test_header_size_and_hash_only(self):
        d = tempfile.mkdtemp()
        try:
            folder = os.path.join(d, "saves")
            os.makedirs(folder)
            with open(os.path.join(folder, "m01.hoi4"), "w") as f:
                f.write('HOI4txt\ndate="1801.4.1.12"\nplayer="NNN"\n' + "x=1\n" * 5000)
            with open(os.path.join(folder, "m02.hoi4"), "wb") as f:
                f.write(b"HOI4bin" + b"\x00" * 100)
            with open(os.path.join(folder, "notes.txt"), "w") as f:
                f.write("not a save")
            conn = open_store(os.path.join(d, "s.sqlite"), role="analyst")
            m = game_log.compile_map(dict(MAP, visibility="SEEN"))   # a map may put its data in the library
            rep = game_log.import_game_log(conn, synthetic_log(os.path.join(d, "run", "game.log")), m)
            out = saves.record_saves(conn, rep["session_id"], folder)
            self.assertEqual((out["files"], out["new"], out["undated"]), (2, 2, ["m02.hoi4"]))
            self.assertEqual(out["dates"], {"m01.hoi4": "1801.04.01.12"})
            row = conn.execute("SELECT kind, bytes, length(sha256) FROM source WHERE path='saves/m01.hoi4'").fetchone()
            self.assertEqual((row[0], row[2]), ("save", 64))
            self.assertEqual(row[1], os.path.getsize(os.path.join(folder, "m01.hoi4")))
            ev = conn.execute("SELECT hour, detail FROM event WHERE kind='save.copy' AND summary='saves/m01.hoi4'"
                              ).fetchone()
            self.assertEqual(ev[0], gamehour.hour("1801.4.1.12"))
            self.assertEqual(json.loads(ev[1])["format"], "text")
            again = saves.record_saves(conn, rep["session_id"], folder)
            self.assertEqual((again["unchanged"], again["new"]), (2, 0))
            with open(os.path.join(folder, "m02.hoi4"), "ab") as f:
                f.write(b"\x01")
            self.assertEqual(saves.record_saves(conn, rep["session_id"], folder)["replaced"], 1)
            conn.close()
        finally:
            shutil.rmtree(d, ignore_errors=True)


class Outputs(unittest.TestCase):
    def test_cli_writes_report_csv_and_milestones(self):
        d = tempfile.mkdtemp()
        try:
            log = synthetic_log(os.path.join(d, "run", "game.log"))
            mp = os.path.join(d, "map.json")
            with open(mp, "w") as f:
                json.dump(MAP, f)
            sv = os.path.join(d, "saves")
            os.makedirs(sv)
            with open(os.path.join(sv, "a.hoi4"), "w") as f:
                f.write('HOI4txt\ndate="1801.5.1.12"\n')
            out = os.path.join(d, "out")
            p = subprocess.run([sys.executable, "-m", "hoi4_live.analytics", "modlog", "--log", log, "--map", mp,
                                "--out", out, "--saves", sv], cwd=ROOT, stdout=subprocess.PIPE,
                               stderr=subprocess.PIPE, universal_newlines=True, timeout=120)
            self.assertEqual(p.returncode, 0, p.stdout + p.stderr)
            doc = json.loads(p.stdout)
            self.assertEqual(doc["milestones"]["cp09"], "missing")
            self.assertEqual(doc["saves"]["files"], 1)
            files = set(os.listdir(out))
            for name in ("report.html", "mod_series.csv", "milestones.csv", "entity_contender_n.csv",
                         "entity_world.csv", "summary.json", "omni.sqlite"):
                self.assertIn(name, files)
            with open(os.path.join(out, "report.html"), encoding="utf-8") as f:
                text = f.read()
            self.assertIn("mod metrics: pwr_race", text)
            self.assertIn("mod.pwr.share by entity", text)
            self.assertNotRegex(text, r"(?i)(src|href)=['\"]?https?:")
            self.assertNotIn("<script", text.lower())
            with open(os.path.join(out, "entity_contender_n.csv"), encoding="utf-8") as f:
                rows = f.read().splitlines()
            self.assertEqual(rows[0], "date,hour,timeline,surviving,mod.pwr.peak,mod.pwr.share")
            self.assertEqual(len(rows) - 1, 14 + 10)
            self.assertEqual(sum(1 for r in rows[1:] if r.split(",")[3] == "0"), 4)   # months 12-15 undone
        finally:
            shutil.rmtree(d, ignore_errors=True)


if __name__ == "__main__":
    unittest.main()
