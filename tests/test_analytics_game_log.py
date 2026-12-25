"""Mod metric lines from game.log (importer game_log_v1) on a synthetic mod, and save copies as evidence.

The synthetic mod "PWR" has three contenders (n, s, w), two line prefixes, a calendar that starts in 1801, a
missing month, a missing field, an unknown field and kind, a repeated engine prefix, a midnight wrap, a reload,
a truncated last line; a second log ends in a crash."""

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
        wall, h, msg = game_log.engine_prefix("[15:26:44][1612.03.02.12]: [15:32:30][1612.03.31.12]: MOD x: a=1")
        self.assertEqual((wall, gamehour.text(h), msg), (15 * 3600 + 32 * 60 + 30, "1612.03.31.12", "MOD x: a=1"))
        wall, h, msg = game_log.engine_prefix("[13:01:02][effect.cpp:12]: text")
        self.assertEqual((wall, h, msg), (13 * 3600 + 62, None, "text"))
        self.assertEqual(game_log.engine_prefix("no prefix")[2], "no prefix")

    def test_a_script_log_line_names_its_source_file_after_the_date(self):
        line = "[10:00:01][1936.01.01.01][effectbase.cpp:1783]: PWR a: b=1"
        wall, h, msg = game_log.engine_prefix(line)
        self.assertEqual((wall, gamehour.text(h), msg), (36001, "1936.01.01.01", "PWR a: b=1"))
        wall, h, msg = game_log.engine_prefix("[09:00:00][1936.01.01.01]: " + line)
        self.assertEqual((wall, gamehour.text(h), msg), (36001, "1936.01.01.01", "PWR a: b=1"))
        self.assertEqual(game_log.engine_prefix("[10:00:01][no_game_date][a.cpp:1]: x"), (36001, None, "x"))
        # brackets of the message itself stay in the message, and its date stays
        for body in ("[a][b]: x", "[a][b][c]: x"):
            wall, h, msg = game_log.engine_prefix("[10:00:01][1936.01.01.01]: " + body)
            self.assertEqual((wall, gamehour.text(h), msg), (36001, "1936.01.01.01", body))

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
        self.assertEqual(self.rep["tests"], [{"name": "close_run", "passed": True, "settled": True}])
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

    def test_an_edited_copy_is_recorded_as_edited_and_the_session_is_never_clean(self):
        # the three marks hoi4_save_edit writes (native/src/save_edit.rs), on an invented miniature save
        d = tempfile.mkdtemp()
        try:
            folder = os.path.join(d, "saves")
            os.makedirs(folder)
            body = 'HOI4txt\ndate="1801.4.1.12"\nplayer="NNN"\n'
            with open(os.path.join(folder, "m01.hoi4"), "w") as f:
                f.write(body)
            with open(os.path.join(folder, "EDITED_m01_1.hoi4"), "w") as f:
                f.write(body + '# hoi4_live save_edit v1 {"original":"m01.hoi4","original_sha256":"ab"}\n')
            with open(os.path.join(folder, "plain_but_tail.hoi4"), "w") as f:
                f.write(body + '# hoi4_live save_edit v1 {"original":"m01.hoi4"}\n')
            with open(os.path.join(folder, "sidecar_only.hoi4"), "w") as f:
                f.write(body)
            with open(os.path.join(folder, "sidecar_only.hoi4.edit.json"), "w") as f:
                f.write("{}")
            self.assertIsNone(saves.edit_mark(os.path.join(folder, "m01.hoi4")))
            m = saves.edit_mark(os.path.join(folder, "EDITED_m01_1.hoi4"))
            self.assertEqual((m["found_by"], m["mark"]["original_sha256"]), (["name", "tail"], "ab"))
            self.assertEqual(saves.edit_mark(os.path.join(folder, "plain_but_tail.hoi4"))["found_by"], ["tail"])
            self.assertEqual(saves.edit_mark(os.path.join(folder, "sidecar_only.hoi4"))["found_by"], ["sidecar"])
            conn = open_store(os.path.join(d, "s.sqlite"), role="analyst")
            m = game_log.compile_map(dict(MAP, visibility="SEEN"))
            rep = game_log.import_game_log(conn, synthetic_log(os.path.join(d, "run", "game.log")), m)
            conn.execute("UPDATE session SET clean=1 WHERE id=?", (rep["session_id"],))
            out = saves.record_saves(conn, rep["session_id"], folder)
            self.assertEqual(out["edited"], ["EDITED_m01_1.hoi4", "plain_but_tail.hoi4", "sidecar_only.hoi4"])
            self.assertEqual(conn.execute("SELECT clean FROM session WHERE id=?",
                                          (rep["session_id"],)).fetchone()[0], 0)
            ev = conn.execute("SELECT detail FROM event WHERE kind='save.copy' AND summary='saves/EDITED_m01_1.hoi4'"
                              ).fetchone()
            self.assertEqual(json.loads(ev[0])["edited"]["found_by"], ["name", "tail"])
            ev = conn.execute("SELECT detail FROM event WHERE kind='save.copy' AND summary='saves/m01.hoi4'").fetchone()
            self.assertNotIn("edited", json.loads(ev[0]))
            conn.close()
            # a run that loaded an edited save carries the runtime's run mark
            run = os.path.join(d, "run")
            with open(os.path.join(run, "test_marks.jsonl"), "w") as f:
                f.write(json.dumps({"tool": "hoi4_console", "request": {}}) + "\n")
                f.write(json.dumps({"tool": "hoi4_save_edit",
                                    "request": {"loaded_edited_save": "EDITED_m01_1.hoi4"}}) + "\n")
            self.assertEqual(saves.edited_marks(run), ["EDITED_m01_1.hoi4"])
            self.assertEqual(saves.edited_marks(os.path.join(d, "none")), [])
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


def _cp(cp):
    return {"event": {"rule": "road", "kind": "checkpoint", "where": {"cp": cp}}}


OUT = {"field": "resolved", "values": {"1": "met", "2": "diverged", "3": "skipped"}}
BANDS = [{"op": ">=", "value": 60, "status": "met"}, {"op": ">=", "value": 50, "status": "diverged"}]


def FRONT(key):
    return {"event": {"rule": "road", "kind": "front", "where": {"key": key}}, "label": "front",
            "pending": "opened, verdict pending",
            "fields": {"opened_by": [{"value": "fallback", "finding": "opened by the fallback", "on": ["met"]}],
                       "timing": [{"value": ["1", "3"], "note": "off window"}]}}

CONTRACT_MAP = {
    "format": 1, "name": "qrv_contract", "player_tag": "OBSERVER",
    "rules": [
        {"name": "race", "match": {"prefix": "QRV race:"}, "kind_field": "kind",
         "series": [{"kinds": ["month"], "pattern": "^glow_(?P<entity>[a-z]+)$", "id": "mod.qrv.glow",
                     "entity_kind": "contender", "unit": "%"}],
         "ignore": ["month"], "event_kinds": ["victory", "gone", "resist"]},
        {"name": "road", "match": {"prefix": "QRV road:"}, "kind_field": "kind",
         "event_kinds": ["checkpoint", "checkpoint_stalled"]}],
    "milestones": [
        {"name": "cp05", "class": "required", "when": _cp("05"), "outcome": OUT},
        {"name": "cp07", "class": "required", "when": _cp("07"), "outcome": OUT},
        {"name": "cp08", "class": "required", "when": _cp("08"), "outcome": OUT},
        {"name": "cp09", "class": "required", "when": _cp("09"), "outcome": OUT,
         "stalled": {"event": {"rule": "road", "kind": "checkpoint_stalled", "where": {"cp": "09"}}}},
        {"name": "cp06", "class": "conditional", "when": _cp("06"), "outcome": OUT,
         "condition": {"milestone": "cp05", "status": "met"}},
        {"name": "cp17", "class": "conditional", "when": _cp("17"), "outcome": OUT,
         "condition": {"milestone": "cp07", "status": "met"}},
        {"name": "cp10", "class": "conditional", "when": _cp("10"), "outcome": OUT,
         "window": {"from": "1801.6.1", "to": "1802.3.1"},
         "condition": {"every": [
             {"not": {"event": {"rule": "road", "kind": "checkpoint", "where": {"cp": "05"}}, "before": "1802.3.1"}},
             {"not": {"event": {"rule": "race", "kind": "gone", "where": {"who": "p"}}, "before": "1802.3.1"}}]}},
        {"name": "cp19", "class": "conditional", "when": _cp("19"), "outcome": OUT,
         "condition": {"not": {"event": {"rule": "race", "kind": "gone", "where": {"who": "q"}},
                               "before": "1805.6.1"}}},
        {"name": "glow_at", "class": "required", "untested": ["six subjects: not logged"],
         "when": {"threshold": {"metric": "mod.qrv.glow", "entity": "contender:p", "op": ">=", "value": 50},
                  "at": "1802.1"}},
        {"name": "glow_later", "class": "required",
         "when": {"threshold": {"metric": "mod.qrv.glow", "entity": "contender:p", "op": ">=", "value": 50},
                  "at": "1806.1"}},
        {"name": "front_a", "class": "required", "window": {"from": "1801.3.1", "to": "1802.3.1"},
         "when": {"event": {"rule": "road", "kind": "front", "where": {"key": "a"}}}},
        {"name": "front_b", "class": "required", "window": {"from": "1802.6.1", "to": "1803.12.1"},
         "when": {"event": {"rule": "road", "kind": "front", "where": {"key": "b"}}}},
        {"name": "resist", "class": "required", "untested": ["becomes a subject: not logged"],
         "when": {"event": {"rule": "race", "kind": "resist"}, "before": "1806.1.1"}},
        {"name": "late", "class": "required", "when": _cp("30")},
        {"name": "cp11", "class": "required", "outcome": OUT,
         "when": {"any": [_cp("11"), {"event": {"rule": "road", "kind": "front", "where": {"key": "c"}}}]}},
        {"name": "cp12", "class": "required", "outcome": OUT, "when": _cp("12"), "evidence": [FRONT("d")]},
        {"name": "cp13", "class": "required", "outcome": OUT, "when": _cp("13"), "evidence": [FRONT("e")]},
        {"name": "front_f", "class": "required",
         "outcome": {"field": "timing", "values": {"2": "met", "1": "diverged", "3": "diverged"}},
         "when": {"event": {"rule": "road", "kind": "front", "where": {"key": "f"}}},
         "stalled": {"event": {"rule": "road", "kind": "front_missed", "where": {"key": "f"}}},
         "stalled_reason": "front_missed"},
        {"name": "front_g", "class": "required",
         "outcome": {"field": "timing", "values": {"2": "met", "1": "diverged", "3": "diverged"}},
         "when": {"event": {"rule": "road", "kind": "front", "where": {"key": "g"}}},
         "stalled": {"event": {"rule": "road", "kind": "front_missed", "where": {"key": "g"}}},
         "stalled_reason": "front_missed"},
        {"name": "glow_bands_low", "class": "required", "bands": BANDS,
         "when": {"threshold": {"metric": "mod.qrv.glow", "entity": "contender:p", "op": ">=", "value": 60},
                  "at": "1802.1"}},
        {"name": "glow_bands_mid", "class": "required", "bands": BANDS,
         "when": {"threshold": {"metric": "mod.qrv.glow", "entity": "contender:p", "op": ">=", "value": 60},
                  "at": "1802.9"}}],
    "harness": {"classes": {"normal_end": ["STOP-DATE-REACHED", "END-DATE-REACHED"],
                            "harness_stop": ["DEADLINE"], "game_fault": ["GAME-DIED", "HUNG"],
                            "start_fault": ["BOOT-FAILED"]},
                "findings": [{"cause": ["STOP-DATE-REACHED"], "terminal": False,
                              "text": "time cap reached without an end line"}]},
    "end": {"event": {"rule": "race", "kind": "victory"}},
    "tests": [{"name": "no_early_victory", "untested": ["a part"],
               "when": {"not": {"event": {"rule": "race", "kind": "victory"}, "before": "1807.1.1"}}}],
}


def contract_log(path, end=False):
    """Months 1801.01 .. 1803.03 (no end line unless end)."""
    log = Log()
    for m in range(27):
        y, mo = 1801 + m // 12, m % 12 + 1
        d = "%d.%02d.01.12" % (y, mo)
        log.add(d, "QRV race: kind=month month=%d glow_p=%d" % (m, 30 + m))
        if m == 3:
            log.add(d, "QRV road: kind=front key=a")
        if m == 2:
            log.add(d, "QRV road: kind=checkpoint cp=07 resolved=2")
            log.add(d, "QRV road: kind=checkpoint cp=08 resolved=3")
        if m == 4:
            log.add(d, "QRV race: kind=gone who=p month=4")
        if m == 6:
            log.add(d, "QRV road: kind=checkpoint_stalled cp=09")
            log.add(d, "QRV road: kind=checkpoint cp=11 resolved=2")
        if m == 7:
            log.add(d, "QRV road: kind=front key=c")
        if m == 8:
            log.add(d, "QRV road: kind=front key=d opened_by=fallback timing=3")
            log.add(d, "QRV road: kind=front key=e opened_by=ai timing=2")
            log.add(d, "QRV road: kind=front key=f opened_by=ai timing=1")
            log.add(d, "QRV road: kind=front_missed key=g")
        if m == 10:
            log.add(d, "QRV road: kind=checkpoint cp=12 resolved=1")
        if m == 14:
            log.add(d, "QRV road: kind=checkpoint cp=05 resolved=1")
        if m == 16:
            log.add(d, "QRV road: kind=checkpoint cp=06 resolved=1")
            log.add(d, "QRV race: kind=resist step=refuse")
    if end:
        log.add("1803.03.02.12", "QRV race: kind=victory winner=p")
    return _write(path, log.text())


class Contract(unittest.TestCase):
    """Outcomes, stalls, conditions on other milestones and on absent lines, values at a date, pending parts of a
    non-terminal log, untested parts, and the harness record as the cause of a non-terminal log."""

    def setUp(self):
        self.dir = tempfile.mkdtemp()
        self.conn = open_omni(os.path.join(self.dir, "library.sqlite"), role="analyst")

    def tearDown(self):
        self.conn.close()
        shutil.rmtree(self.dir, ignore_errors=True)

    def _run(self, end=False, harness=None, name="run"):
        path = contract_log(os.path.join(self.dir, name, "game.log"), end=end)
        rep = game_log.import_game_log(self.conn, path, CONTRACT_MAP, harness=harness)
        return rep, {r["name"]: r for r in rep["milestones"]}

    def test_outcomes_are_reported_apart_from_met(self):
        _rep, st = self._run()
        self.assertEqual([st[n]["status"] for n in ("cp05", "cp07", "cp08")], ["met", "diverged", "skipped"])
        self.assertEqual((st["cp07"]["resolved"], st["cp08"]["resolved"]), ("2", "3"))
        self.assertEqual(st["cp11"]["status"], "diverged")       # the earliest line of an any decides
        self.assertEqual((st["cp09"]["status"], st["cp09"]["reason"], st["cp09"]["date"]),
                         ("skipped", "stalled", "1801.07.01.12"))

    def test_conditions_on_other_milestones_and_on_absent_lines(self):
        _rep, st = self._run()
        self.assertEqual((st["cp06"]["applicable"], st["cp06"]["status"]), (True, "met"))   # cp05 met
        self.assertEqual((st["cp17"]["applicable"], st["cp17"]["status"]), (False, "not_applicable"))  # diverged
        self.assertEqual((st["cp10"]["applicable"], st["cp10"]["status"]), (False, "not_applicable"))  # p gone
        # no q gone line yet, and the log has not reached 1805.6.1: the condition is not settled
        self.assertEqual((st["cp19"]["applicable"], st["cp19"]["status"]), ("pending", "pending"))

    def test_value_at_a_dated_line(self):
        _rep, st = self._run()
        self.assertEqual((st["glow_at"]["status"], st["glow_at"]["date"]), ("missing", "1802.01.01.12"))  # 42 < 50
        self.assertEqual(st["glow_at"]["untested"], ["six subjects: not logged"])
        self.assertEqual(st["glow_later"]["status"], "pending")      # 1806.01 not reached yet

    def test_windows_and_pending_parts_of_a_non_terminal_log(self):
        rep, st = self._run(harness={"cause": "hang", "minutes": 30})
        self.assertEqual(st["front_a"]["status"], "met")
        self.assertEqual(st["front_b"]["status"], "pending")          # window to 1803.12.1 not reached
        self.assertEqual(st["late"]["status"], "pending")
        self.assertEqual(st["resist"]["status"], "met")
        s = rep["summary"]
        self.assertEqual((s["end"], s["terminal"], s["cause"]), ("non_terminal", False, "hang"))
        self.assertEqual(s["harness"], {"cause": "hang", "minutes": 30})
        self.assertEqual(rep["tests"], [{"name": "no_early_victory", "passed": True, "settled": False,
                                         "untested": ["a part"]}])
        rep2, _st = self._run(name="run2")
        self.assertEqual(rep2["summary"]["cause"], "no_harness_record")

    def test_a_terminal_log_settles_everything(self):
        rep, st = self._run(end=True)
        self.assertEqual((rep["summary"]["end"], rep["summary"]["cause"]), ("clean_end", None))
        self.assertEqual([st[n]["status"] for n in ("front_b", "late", "glow_later")], ["missing"] * 3)
        self.assertEqual((st["cp19"]["applicable"], st["cp19"]["status"]), (True, "missing"))
        self.assertEqual(self.conn.execute("SELECT status FROM session").fetchone()[0], "complete")

    def test_deciding_line_evidence_and_bands(self):
        _rep, st = self._run()
        cp12 = st["cp12"]
        self.assertEqual((cp12["status"], cp12["date"]), ("met", "1801.11.01.12"))   # the checkpoint line decides
        self.assertEqual([e["date"] for e in cp12["evidence"]], ["1801.09.01.12"])
        self.assertEqual(cp12["findings"], ["opened by the fallback (front: opened_by=fallback)"])
        self.assertEqual(cp12["notes"], ["off window (front: timing=3)"])
        self.assertEqual((st["cp13"]["status"], st["cp13"]["reason"]), ("pending", "opened, verdict pending"))
        self.assertNotIn("findings", st["cp13"])                    # a finding on opened_by only on a met front
        self.assertEqual(st["front_f"]["status"], "diverged")       # timing=1
        self.assertEqual((st["front_g"]["status"], st["front_g"]["reason"]), ("skipped", "front_missed"))
        self.assertEqual((st["glow_bands_low"]["status"], st["glow_bands_low"]["value"]), ("missing", 42.0))
        self.assertEqual((st["glow_bands_mid"]["status"], st["glow_bands_mid"]["value"]), ("diverged", 50.0))

    def test_harness_cause_classes_and_findings(self):
        rep, _st = self._run(harness={"cause": "STOP-DATE-REACHED", "end": "STOP-DATE-REACHED 1803.3.1",
                                      "label": "r1", "chunks": 3, "exception": None, "gdb": False})
        s = rep["summary"]
        self.assertEqual((s["cause"], s["cause_class"], s["harness_findings"]),
                         ("STOP-DATE-REACHED", "normal_end", ["time cap reached without an end line"]))
        rep, _st = self._run(harness={"end": "GAME-DIED log 1803.3.1 save 1803.2.1"}, name="r2")
        s = rep["summary"]
        self.assertEqual((s["cause"], s["cause_class"], s["harness_findings"]), ("GAME-DIED", "game_fault", []))
        rep, _st = self._run(end=True, harness={"cause": "STOP-DATE-REACHED"}, name="r3")
        self.assertEqual((rep["summary"]["cause"], rep["summary"]["harness_findings"]), (None, []))
        rep, _st = self._run(harness={"cause": "NEW-TOKEN"}, name="r4")
        self.assertEqual(rep["summary"]["cause_class"], "unknown")

    def test_map_checks(self):
        bad = json.loads(json.dumps(CONTRACT_MAP))
        bad["milestones"][0]["outcome"] = {"field": "resolved", "values": {"1": "won"}}
        bad["milestones"][8]["when"]["before"] = "1802.1.1"
        bad["milestones"][9]["when"]["at"] = "1806"
        bad["milestones"][10]["outcome"] = OUT
        bad["milestones"][11]["when"] = {"not": _cp("40")}
        bad["milestones"][11]["outcome"] = OUT
        bad["milestones"][1]["bands"] = BANDS                       # bands without a threshold at
        bad["milestones"][2]["evidence"] = [{"event": {"rule": "road"}, "fields": {"timing": [{"value": "1"}]}}]
        bad["harness"] = {"classes": {"x": "GAME-DIED"}}
        with self.assertRaises(game_log.MapError) as cm:
            game_log.compile_map(bad)
        msg = str(cm.exception)
        for part in ("milestones[0].outcome", "milestones[8].when.at", "milestones[9].when.at",
                     "milestones[11].outcome: needs an event", "milestones[1].bands",
                     "milestones[2].evidence[0].fields.timing", "harness.classes"):
            self.assertIn(part, msg)


class CompanionModFactories(unittest.TestCase):
    """The shipped map ``hoi4live_factories`` on lines rendered from the companion mod's own templates."""

    @staticmethod
    def line(key, tag, civ, mil, nav, date, source="[effectbase.cpp:1783]"):
        from hoi4_live.telemetry import modgen
        spec = {"generation": "G1", "resources": modgen.DEFAULT_RESOURCES, "equipment": modgen.DEFAULT_EQUIPMENT,
                "techs": [], "watch": modgen.empty_watch(), "focuses": [], "campaign": False}

        def value(m):
            e = m.group(1)
            for word, v in (("ROOT.GetTag", "USA"), ("GetTag", tag), ("num_of_civilian_factories|", civ),
                            ("num_of_military_factories|", mil), ("num_of_naval_factories|", nav)):
                if word in e:
                    return str(v)
            return "x" if "Get" in e else "1.25"

        return "[10:00:01][%s]%s: %s" % (date, source, re.sub(r"\[([^\]]+)\]", value,
                                                             modgen.templates(spec)["hoi4live_tlm_" + key]))

    def imported(self, lines, mapping="hoi4live_factories"):
        d = tempfile.mkdtemp()
        self.addCleanup(shutil.rmtree, d, True)
        log = _write(os.path.join(d, "run", "game.log"), "\n".join(lines) + "\n")
        m = game_log.load_map(mapping)
        conn = game_log.open_target(os.path.join(d, "library.sqlite"), m)
        self.addCleanup(conn.close)
        rep = game_log.import_game_log(conn, log, m)
        rows = conn.execute("SELECT e.key, m.key, p.hour, p.value FROM point p JOIN series s ON p.series_id=s.id JOIN "
                            "metric m ON s.metric_id=m.id JOIN entity e ON s.entity_id=e.id").fetchall()
        return rep, {(e, k, gamehour.text(h)): v for e, k, h, v in rows}

    def test_factory_counts_of_the_player_and_the_listed_countries(self):
        self.assertIn("hoi4live_factories", game_log.shipped_maps())
        rep, got = self.imported([self.line("day", "USA", 120, 14, 10, "1936.01.01.01"),
                                  self.line("wc", "GER", 30, 28, 5, "1936.01.04.01"),
                                  self.line("wc_fac", "D01", 31, 29, 6, "1936.01.04.01")])
        self.assertEqual(got, {
            ("country:USA", "mod.live.fac_civ", "1936.01.01.01"): 120, ("country:USA", "mod.live.fac_mil",
                                                                         "1936.01.01.01"): 14,
            ("country:USA", "mod.live.fac_nav", "1936.01.01.01"): 10,
            ("country:GER", "mod.live.fac_civ", "1936.01.04.01"): 30, ("country:GER", "mod.live.fac_mil",
                                                                         "1936.01.04.01"): 28,
            ("country:GER", "mod.live.fac_nav", "1936.01.04.01"): 5,
            ("country:D01", "mod.live.fac_civ", "1936.01.04.01"): 31, ("country:D01", "mod.live.fac_mil",
                                                                         "1936.01.04.01"): 29,
            ("country:D01", "mod.live.fac_nav", "1936.01.04.01"): 6})
        self.assertNotIn("problem", rep["summary"])

    def test_zero_values_are_never_silent(self):
        undated = self.line("day", "USA", 120, 14, 10, "effect.cpp:12", source="")
        rep, got = self.imported([undated, undated])
        self.assertEqual((rep["points"], got, rep["summary"]["undated"]), (0, {}, 2))
        self.assertIn("2 line(s) match the rules of the map, but none has a game date", rep["summary"]["problem"])
        rep, _ = self.imported(["[10:00:01][1936.01.01.01]: another line"])
        self.assertIn("no line of the log matches", rep["summary"]["problem"])
        with self.assertRaisesRegex(game_log.MapError, "hoi4live_factories"):
            game_log.load_map("no_such_map")


if __name__ == "__main__":
    unittest.main()
