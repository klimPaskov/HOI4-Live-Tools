"""Evidence beside a run (importers/evidence.py) and the launcher's runtime record, on invented data only."""

import json
import os
import shutil
import sys
import tempfile
import unittest

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, ROOT)

from hoi4_live.analytics import gamehour, open_store  # noqa: E402
from hoi4_live.analytics.importers import evidence, import_run  # noqa: E402

FIXTURE = os.path.join(ROOT, "tests", "fixtures", "analytics", "synthetic_mini")


def date(text):
    y, m, d, h = (int(x) for x in text.split("."))
    return {"day": d, "display_hour": h, "month": m, "raw": gamehour.hour(text), "text": text, "year": y}


def wars(text, held):
    return {"date": date(text), "wars": {"occupied_own_states": [
        {"state_id": s, "controller": "QRV", "name": "Invented %d" % s} for s in held]}}


class Evidence(unittest.TestCase):
    def setUp(self):
        self.dir = tempfile.mkdtemp()
        self.run = os.path.join(self.dir, "run")
        shutil.copytree(FIXTURE, self.run)
        self.conn = open_store(os.path.join(self.dir, "s.sqlite"), role="analyst")
        self.sid = import_run(self.conn, self.run)["session_id"]
        self.ev = os.path.join(self.dir, "ev")
        os.makedirs(os.path.join(self.ev, "control"))
        # control reads: 7 held at start; 9 lost on day 2; 7 back on day 4; 9 back on day 6
        for text, held in [("1801.1.1.1", [7]), ("1801.1.2.1", [7, 9]), ("1801.1.4.1", [9])]:
            with open(os.path.join(self.ev, "control", text + ".json"), "w") as f:
                json.dump(wars(text, held), f)
        # driver lines fill the hours between (and one at an hour a control read has: the control read wins)
        with open(os.path.join(self.ev, "driver.out"), "w") as f:
            f.write("session testing\n")
            f.write("PRE %r occupied 1 [(7, 'QRV')] threatened 2 [3, 4]\n" % date("1801.1.1.1"))
            f.write("DAY 2.0 %r wall 9s occupied [] threatened 1\n" % date("1801.1.2.1"))
            f.write("DAY 3.0 %r wall 9s occupied [7, 9] threatened 1\n" % date("1801.1.3.1"))
            f.write("DAY 5.0 %r wall 9s occupied [9] threatened 1\n" % date("1801.1.5.1"))
            f.write("garbage DAY line occupied [x]\n")
            f.write("END %r wall 9s occupied [] threatened [3]\n" % date("1801.1.6.1"))
        with open(os.path.join(self.ev, "rlaunch.out"), "w") as f:
            f.write("01:00:00 module 0123456789abcdef reader bins/v0-invented (fedcba9876543210) save QRV_bed.hoi4\n")

    def tearDown(self):
        self.conn.close()
        shutil.rmtree(self.dir, ignore_errors=True)

    def events(self, kind):
        return [(h, json.loads(d)) for h, d in self.conn.execute(
            "SELECT e.hour, e.detail FROM event e JOIN source s ON s.id=e.source_id WHERE s.session_id=? AND "
            "e.kind=? ORDER BY e.hour, e.id", (self.sid, kind))]

    def test_each_state_has_its_own_lost_and_retaken_hours(self):
        rep = evidence.import_evidence(self.conn, self.sid, self.ev)
        self.assertEqual(rep["readings"], 6)
        self.assertEqual(rep["states"][7], {"held_at_start": True, "lost": [], "retaken": ["1801.01.04.01"]})
        self.assertEqual(rep["states"][9], {"held_at_start": False, "lost": ["1801.01.02.01"],
                                            "retaken": ["1801.01.06.01"]})
        lost = self.events("control.lost")
        self.assertEqual([(h, d["state"], d["after"]) for h, d in lost],
                         [(gamehour.hour("1801.1.2.1"), 9, gamehour.hour("1801.1.1.1"))])
        self.assertEqual([d["state"] for _h, d in self.events("control.retaken")], [7, 9])
        self.assertEqual([d["state"] for _h, d in self.events("control.held_at_start")], [7])
        self.assertEqual(rep["binary"], {"name": "v0-invented", "sha256_prefix": "fedcba9876543210"})
        self.assertEqual(rep["bed"], "QRV_bed.hoi4")

    def test_a_state_lost_twice_and_reimport_replaces(self):
        with open(os.path.join(self.ev, "control", "1801.1.7.1.json"), "w") as f:
            json.dump(wars("1801.1.7.1", [9]), f)
        rep = evidence.import_evidence(self.conn, self.sid, self.ev)
        self.assertEqual(rep["states"][9]["lost"], ["1801.01.02.01", "1801.01.07.01"])
        n = self.conn.execute("SELECT count(*) FROM event").fetchone()[0]
        evidence.import_evidence(self.conn, self.sid, self.ev)
        self.assertEqual(self.conn.execute("SELECT count(*) FROM event").fetchone()[0], n)

    def test_postmortem_and_check_table(self):
        pm = os.path.join(self.dir, "pm")
        os.makedirs(pm)
        with open(os.path.join(pm, "FINDINGS.json"), "w") as f:
            json.dump({"end": {"cause": "STOP", "class": "normal_end", "text": "closed"},
                       "findings": [{"severity": "high", "kind": "own_state_lost", "text": "x", "evidence": "k:9"}]}, f)
        with open(os.path.join(pm, "FAULTS.json"), "w") as f:
            json.dump({"counts": {"C1": 2, "C2": 0}, "by_source": {},
                       "rows": [{"source": "issue", "class": "C1", "what": "w", "date": "1801.1.2.1"}]}, f)
        with open(os.path.join(pm, "LESSONS.json"), "w") as f:
            json.dump({"admitted": [{"lesson": "l1", "date": "1801.1.3.1"}], "refused": []}, f)
        table = os.path.join(self.dir, "CHECKS.md")
        with open(table, "w") as f:
            f.write("# invented checks\n\n| check | r1 (bed a) | r2 (bed b) | ever yes |\n|---|---|---|---|\n"
                    "| K1 orders verified | yes | no | yes |\n| K2 air | n-a |  | never measured |\n"
                    "| K3 never | no | no | NEVER |\n| broken row | yes |\n\nprose\n| other | table |\n|---|---|\n")
        rep = evidence.import_evidence(self.conn, self.sid, None, postmortem=pm, checks=table, column="r1")
        self.assertEqual(rep["postmortem"], {"end": "STOP", "class": "normal_end", "findings": 1,
                                             "fault_classes": {"C1": 2}})
        self.assertEqual(rep["checks"], 3)
        self.assertEqual([d["value"] for _h, d in self.events("check.result")], ["yes", "n-a", "no"])
        self.assertEqual(len(self.events("postmortem.fault")), 1)
        self.assertEqual(self.events("postmortem.fault")[0][0], gamehour.hour("1801.1.2.1"))
        self.assertEqual(len(self.events("postmortem.lesson")), 1)
        self.assertEqual(evidence.read_check_table(table, "r2"), [("K1 orders verified", "no"), ("K3 never", "no")])

    def test_unknown_session_and_empty_folder(self):
        with self.assertRaises(KeyError):
            evidence.import_evidence(self.conn, 999, self.ev)
        empty = os.path.join(self.dir, "empty")
        os.makedirs(empty)
        rep = evidence.import_evidence(self.conn, self.sid, empty)
        self.assertEqual((rep["readings"], rep["states"], rep["binary"]), (0, {}, None))


class BattlesAndCheckEvidence(Evidence):
    def test_battles_and_the_checks_own_evidence(self):
        os.makedirs(os.path.join(self.ev, "day"))
        side = {"engaged_ids": ["a:1", "a:2"], "divisions": 2}
        with open(os.path.join(self.ev, "day", "d2_battles.json"), "w") as f:
            json.dump({"date": date("1801.1.2.1"), "body": {"list": [
                {"id": 5, "province": 40, "state": 9, "our_side": "attacker", "winning": "defender", "hours": 3,
                 "attacker": side, "defender": {"engaged_ids": ["b:1"], "divisions": 1}},
                {"id": 6, "province": 41, "state": 9, "our_side": "defender", "winning": "defender", "hours": 1,
                 "attacker": {"divisions": 1}, "defender": {"engaged_ids": ["a:3"], "divisions": 1}},
                "junk"]}}, f)
        with open(os.path.join(self.ev, "day", "d3_battles.json"), "w") as f:
            f.write("{broken")
        with open(os.path.join(self.ev, "checks.json"), "w") as f:
            json.dump({"K1 orders verified": {"result": "yes", "why": "3 of 3", "source": "game-actions.jsonl"},
                       "bad": "not a dict"}, f)
        rep = evidence.import_evidence(self.conn, self.sid, self.ev)
        self.assertEqual(rep["battles"], 2)
        b = self.events("battle.reading")
        self.assertEqual([(h, d["province"], d["our_ids"], d["their_divisions"]) for h, d in b],
                         [(gamehour.hour("1801.1.2.1"), 40, ["a:1", "a:2"], 1),
                          (gamehour.hour("1801.1.2.1"), 41, ["a:3"], 1)])
        self.assertEqual(self.conn.execute("SELECT summary FROM event WHERE kind='battle.reading' ORDER BY id"
                                           ).fetchall(), [("40 attacker losing",), ("41 defender winning",)])
        ce = self.events("check.evidence")
        self.assertEqual([(d["check"], d["result"], d["why"], d["source"]) for _h, d in ce],
                         [("K1 orders verified", "yes", "3 of 3", "game-actions.jsonl")])


class ClockFromCalls(unittest.TestCase):
    def test_samples_pauses_and_action_hours(self):
        d = tempfile.mkdtemp()
        try:
            run = os.path.join(d, "run")
            shutil.copytree(FIXTURE, run)
            calls = os.path.join(run, "calls.jsonl")
            with open(calls, "w") as f:
                for utc, text, paused in [(100.0, "1801.1.1.1", True), (110.0, "1801.1.1.5", False),
                                          (400.0, "1801.1.2.1", False)]:
                    f.write(json.dumps({"utc": utc, "tool": "hoi4_overview", "args": {}, "isError": False,
                                        "body": {"date": date(text), "paused": paused, "speed": 2}}) + "\n")
                f.write(json.dumps({"utc": 105.0, "tool": "hoi4_time", "args": {"paused": False},
                                    "isError": False, "source": "player", "body": {}}) + "\n")
                f.write(json.dumps({"utc": 106.0, "tool": "hoi4_time", "args": {"paused": True},
                                    "isError": True, "body": {}}) + "\n")
            with open(os.path.join(run, "game-actions.jsonl"), "w") as f:
                for ms, st in [(111000, "Dispatching"), (112000, "Verified"), (90000, "Dispatching"),
                               (900000, "Verified")]:
                    f.write(json.dumps({"version": 1, "id": "x", "action": {"kind": "army_move"}, "status": st,
                                        "unix_ms": ms}) + "\n")
            conn = open_store(os.path.join(d, "s.sqlite"), role="analyst")
            rep = import_run(conn, run)
            self.assertEqual(rep["clock_samples"], 3)
            self.assertEqual(rep["action_hours_from_clock"], 2)
            got = conn.execute("SELECT utc, hour FROM event WHERE kind LIKE 'action.%' ORDER BY utc").fetchall()
            h5 = gamehour.hour("1801.1.1.5")
            self.assertEqual(got, [(90.0, None), (111.0, h5), (112.0, h5), (900.0, None)])
            ps = conn.execute("SELECT summary, utc FROM event WHERE kind='clock.pause_set'").fetchall()
            self.assertEqual(ps, [("running", 105.0)])
            conn.close()
        finally:
            shutil.rmtree(d, ignore_errors=True)


class RuntimeRecord(unittest.TestCase):
    def test_the_launchers_unsigned_hash_names_the_binary(self):
        d = tempfile.mkdtemp()
        try:
            run = os.path.join(d, "run")
            shutil.copytree(FIXTURE, run)
            with open(os.path.join(run, "runtime.json"), "w") as f:
                json.dump({"name": "bins/v0-invented", "sha256": "ab" * 32, "bytes": 12}, f)
            conn = open_store(os.path.join(d, "s.sqlite"), role="analyst")
            rep = import_run(conn, run)
            self.assertEqual(rep["runtime_name"], "v0-invented")
            self.assertEqual(conn.execute("SELECT path, sha256 FROM source WHERE kind='runtime_unsigned'").fetchone(),
                             ("bins/v0-invented", "ab" * 32))
            with open(os.path.join(run, "runtime.json"), "w") as f:
                json.dump({"name": "x", "sha256": "short"}, f)
            self.assertNotIn("runtime_name", import_run(conn, run))
            conn.close()
        finally:
            shutil.rmtree(d, ignore_errors=True)


if __name__ == "__main__":
    unittest.main()
