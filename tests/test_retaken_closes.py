"""F63: an own state the enemy held closes its issue when the game reads it as ours again.

The issue `own_state_enemy_held:<state>` and the executor's duty row for it (`duty:own_state_enemy_held:<state>`)
close as resolved / retaken on the first read that shows the state no longer occupied: a full snapshot's wars
read, or a hoi4_wars answer between snapshots. No overdue or escalation follows. The post-mortem says "held
again" from the same reads, never "not taken back" when the last read lists no such state."""
import json
import os
import shutil
import tempfile
import unittest

from hoi4_live.observe import postmortem
from hoi4_live.observe.issues import Detector

KEY = "own_state_enemy_held:61"
DUTY = "duty:" + KEY


def held(state=61):
    return {"code": "own_state_enemy_held", "subject": str(state), "severity": "high",
            "text": f"own state Mecklenburg is held by POL"}


def duty(state=61):
    return {"code": f"duty:own_state_enemy_held:{state}", "subject": None, "owner": "server omissions",
            "severity": "medium", "text": "own state Mecklenburg is held by POL (open 4 days)"}


def snap(date, findings, ctrl, lost):
    return {"date": date, "utc": 0, "findings": findings,
            "wars": {"at_war": True, "states_controlled": ctrl, "own_states_lost": [{"state": s} for s in lost]}}


def wars_call(occupied, truncated=False, utc=0.0):
    return {"tool": "hoi4_wars", "source": "player", "args": {}, "utc": utc,
            "body": {"occupied_own_states": [{"state_id": s, "controller": "POL"} for s in occupied],
                     "occupied_own_states_truncated": truncated}}


class MonitorCloses(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.mkdtemp()

    def tearDown(self):
        shutil.rmtree(self.tmp, ignore_errors=True)

    def events(self, det, key):
        return [e["event"] for e in det.pending if e["key"] == key]

    def test_a_full_snapshot_that_reads_the_state_ours_closes_it_although_the_duty_row_is_still_listed(self):
        det = Detector(self.tmp, write=False)
        det.snapshot(snap("1939.05.09.03", [held(), duty()], [1, 2], [61]))
        det.snapshot(snap("1939.05.13.16", [duty()], [1, 2, 61], []))
        for k in (KEY, DUTY):
            self.assertEqual((det.issues[k]["state"], det.issues[k]["cause"]), ("resolved", "retaken"), k)
        # the executor keeps listing its stale duty: it is not opened again, and nothing goes overdue
        det.snapshot(snap("1939.05.30.00", [duty()], [1, 2, 61], []))
        for k in (KEY, DUTY):
            self.assertEqual(det.issues[k]["state"], "resolved", k)
            self.assertNotIn("overdue", self.events(det, k), k)
            self.assertNotIn("recurred", self.events(det, k), k)
            self.assertNotIn("escalated", self.events(det, k), k)

    def test_a_wars_answer_between_snapshots_closes_it_at_its_date(self):
        det = Detector(self.tmp, write=False)
        det.snapshot(snap("1939.05.09.03", [held(), duty()], [1, 2], [61]))
        det.clock("1939.05.11.00", False, 10.0)
        det.call(wars_call([61], utc=10.0))
        self.assertNotIn(det.issues[KEY]["state"], ("resolved", "failed"))
        det.clock("1939.05.13.16", False, 20.0)
        det.call(wars_call([], truncated=True, utc=20.0))
        self.assertNotIn(det.issues[KEY]["state"], ("resolved", "failed"))   # a cut list proves nothing
        det.call(wars_call([], utc=21.0))
        for k in (KEY, DUTY):
            self.assertEqual((det.issues[k]["state"], det.issues[k]["cause"], det.issues[k]["resolved_at"]),
                             ("resolved", "retaken", "1939.05.13.16"), k)
        det.clock("1939.05.25.00", False, 30.0)
        for k in (KEY, DUTY):
            self.assertNotIn("overdue", self.events(det, k), k)

    def test_a_state_lost_again_after_the_answer_opens_again(self):
        det = Detector(self.tmp, write=False)
        det.snapshot(snap("1939.05.09.03", [held(), duty()], [1, 2], [61]))
        det.clock("1939.05.13.16", False, 20.0)
        det.call(wars_call([], utc=20.0))
        det.snapshot(snap("1939.05.20.00", [held(), duty()], [1, 2], [61]))
        self.assertNotIn(det.issues[KEY]["state"], ("resolved", "failed"))


class PostMortemVerdict(unittest.TestCase):
    def setUp(self):
        self.run = tempfile.mkdtemp()
        os.makedirs(os.path.join(self.run, "state"))

    def tearDown(self):
        shutil.rmtree(self.run, ignore_errors=True)

    def write(self, name, obj):
        with open(os.path.join(self.run, name), "w", encoding="utf-8") as f:
            f.write(obj if isinstance(obj, str) else json.dumps(obj))

    def opened(self):
        return [{"event": "open", "date": "1939.05.09.03", "key": "threatened_state_undefended:5"},
                {"event": "open", "date": "1939.05.12.18", "key": "own_state_enemy_held:62",
                 "text": "own state Vorpommern is held by POL"},
                {"event": "overdue", "date": "1939.05.19.15", "key": "own_state_enemy_held:62"}]

    def lost(self, events):
        return [f["text"] for f in postmortem.findings(self.run, events, {"class": "normal_end"})
                if f["kind"] == "own_state_lost"]

    def test_a_resolved_close_is_held_again(self):
        ev = self.opened() + [{"event": "resolved", "date": "1939.05.15.08", "key": "own_state_enemy_held:62",
                               "cause": "retaken"}]
        self.assertEqual(len(self.lost(ev)), 1)
        self.assertIn("held again by 1939.05.15.08", self.lost(ev)[0])

    def test_the_games_last_read_decides_when_no_close_was_written(self):
        # the end read lists no occupied state: the state is ours again although the issues never closed
        self.write("state/1939.05.12.18.json", snap("1939.05.12.18", [], [1, 2], [62]) | {"utc": 100.0})
        calls = [{"tool": "hoi4_time", "utc": 200.0, "body": {"date": {"text": "1939.05.16.00"}}},
                 wars_call([], utc=201.0)]
        self.write("calls.jsonl", "".join(json.dumps(c) + "\n" for c in calls))
        text = self.lost(self.opened())[0]
        self.assertIn("held again by 1939.05.16.00", text)
        self.assertNotIn("not taken back", text)

    def test_a_state_the_last_read_still_lists_is_not_taken_back_by_that_read(self):
        self.write("state/1939.05.20.05.json", snap("1939.05.20.05", [], [1, 2], [62]) | {"utc": 300.0})
        text = self.lost(self.opened())[0]
        self.assertIn("not taken back by the last reading (1939.05.20.05)", text)


if __name__ == "__main__":
    unittest.main()
