"""Gate test (class C4, issue pipeline integrity).

Folds a recorded live-run slice (tests/fixtures/monitor/live1206b_threatened_t8.json, extracted
read-only: the wars block of every snapshot, the final army/air orders of the executor
and the recorded threatened-state issue rows) through the detector and the lesson writer.
"""
import json
import os
import shutil
import tempfile
import unittest

from hoi4_live.observe import findings as findings_mod
from hoi4_live.observe import lessons as lessons_mod
from hoi4_live.observe.issues import Detector
from hoi4_live.observe.lessons import LessonStore, lessons_from_issue

# the same test runs on the code before the fix (31e65fed), where only "resolved" closed an issue
# and the monitor wrote lessons on these events (monitor.py _on_event)
LESSON_EVENTS = getattr(lessons_mod, "LESSON_EVENTS", ("resolved", "recurred", "overdue", "repeated"))
try:
    from hoi4_live.observe.closure import CLOSED
except ImportError:
    CLOSED = ("resolved",)

FIX = os.path.join(os.path.dirname(__file__), "fixtures", "monitor")
CODE = "threatened_state_undefended"
STATE_CODES = (CODE, "own_state_enemy_held")


def _load(name):
    with open(os.path.join(FIX, name), encoding="utf-8") as f:
        return json.load(f)


def _snap(s):
    snap = dict(s)
    snap["findings"] = [f for f in findings_mod.wars({"wars": s["wars"]}, []) if f["code"] in STATE_CODES]
    return snap


def fold(tmp, data):
    """The detector and the monitor's lesson writer over the slice, in recorded time order.
    Returns (detector, closes, lessons): closes are (key, event, cause, date) of every close."""
    det = Detector(tmp, write=False)
    store = LessonStore(os.path.join(tmp, "learned"))
    closes, lessons = [], []

    def on_event(event, issue):
        if event in CLOSED:
            closes.append((issue["key"], event, issue.get("cause"), issue.get("resolved_at")))
        if event in LESSON_EVENTS:
            le = lessons_from_issue(store, issue, event, "recorded_run")
            if le:
                lessons.append((issue["key"], issue.get("resolved_at"), le["id"], le.get("outcome")))

    det.listeners.append(on_event)
    rows = [((s.get("utc") or 0), 1, "snap", s) for s in data["snapshots"]]
    rows += [((a.get("unix_ms") or 0) / 1000.0, 0, "act", a) for a in data["actions"]]
    rows.sort(key=lambda r: (r[0], r[1]))
    prev = []
    for _, _, kind, rec in rows:
        if kind == "snap":
            snap = _snap(rec)
            det.snapshot(snap, prev[-12:])
            prev.append(snap)
        else:
            det.action(rec)
    return det, closes, lessons


def lost_at(data, subject, date):
    """Independent oracle over the recorded wars block of that date: "owned" when the state is ours
    and enemy-controlled (own_states_lost), "held" when it lies on the enemy's side of a hostile
    border (an occupied state the enemy took back), else None."""
    w = next(x for x in data["snapshots"] if x["date"] == date)["wars"]
    if subject in {str(x["state"]) for x in w.get("own_states_lost") or []}:
        return "owned"
    for b in w.get("borders") or []:
        if b.get("hostile") and subject in {str(x) for x in b.get("their_states") or []}:
            return "held"
    return None


class GateT8(unittest.TestCase):
    """A recorded issue (a threatened own state, 1939.09.18.04) ends `failed`, not `resolved`, and writes no
    `*_worked` lesson; every threatened-state close that came with the state's loss is `failed`."""

    @classmethod
    def setUpClass(cls):
        cls.tmp = tempfile.mkdtemp()
        cls.data = _load("live1206b_threatened_t8.json")
        cls.det, cls.closes, cls.lessons = fold(cls.tmp, cls.data)

    @classmethod
    def tearDownClass(cls):
        shutil.rmtree(cls.tmp, ignore_errors=True)

    def test_recorded_run_resolved_i0215_as_worked(self):
        # the fault as recorded: the old pipeline closed it as resolved and learned "worked"
        rec = [r for r in self.data["recorded_issues"] if r["id"] == "I0215"]
        self.assertIn(("1939.09.18.04", "resolved"), [(r["date"], r["event"]) for r in rec])
        self.assertIn("threatened_state_undefended_worked", [r.get("lesson") for r in rec])

    def test_i0215_ends_failed_without_a_worked_lesson(self):
        key = CODE + ":763"
        first = [c for c in self.closes if c[0] == key][0]
        self.assertEqual(first[3], "1939.09.18.04")
        self.assertEqual(first[1], "failed", first)
        self.assertEqual(first[2], "lost")
        mine = [le for le in self.lessons if le[0] == key and le[1] == "1939.09.18.04"]
        self.assertFalse([le for le in mine if le[3] == "worked" or le[2].endswith("_worked")], mine)
        # the loss teaches the failure instead
        self.assertIn("failed", [le[3] for le in mine])
        # the air orders over other states were never credited to it
        it = self.det.issues[key]
        self.assertFalse([t for t in it["tried"] if '"state_id": 86' in t], it["tried"])

    def test_all_threatened_state_closes_with_the_state_lost_are_failed(self):
        firsts = {}
        for key, event, cause, date in self.closes:
            if key.startswith(CODE + ":") and key not in firsts:
                firsts[key] = (event, cause, date)
        recorded = {r["key"] for r in self.data["recorded_issues"] if r["event"] == "resolved"}
        # the recorded run closed 33 threatened-state issues; the fold closes the same 33 subjects
        self.assertEqual(len(recorded), 33)
        self.assertEqual(set(firsts), recorded)
        counts, losses = {}, {}
        for key, (event, cause, date) in firsts.items():
            counts[event] = counts.get(event, 0) + 1
            how = lost_at(self.data, key.split(":", 1)[1], date)
            losses[how] = losses.get(how, 0) + 1
            if how:
                self.assertEqual(event, "failed", (key, event, cause, date))
            else:
                self.assertNotEqual(event, "failed", (key, event, cause, date))
        # every close of any of them, first or later: a lost state never teaches "worked"
        for key, event, cause, date in self.closes:
            if not key.startswith(CODE + ":") or not lost_at(self.data, key.split(":", 1)[1], date):
                continue
            self.assertEqual(event, "failed", (key, event, cause, date))
            worked = [le for le in self.lessons if le[0] == key and le[1] == date and le[3] == "worked"]
            self.assertEqual(worked, [], (key, date))
        print("\nT8 first closes of the 33 threatened-state issues:", json.dumps(counts, sort_keys=True),
              "losses:", json.dumps({str(k): v for k, v in losses.items()}, sort_keys=True))
        # REPORT.md (c8 b-evidence): 15 of 33 were closed by losing an own state; 6 more were occupied
        # states the enemy took back (on its side of a hostile border at the close)
        self.assertEqual(losses.get("owned"), 15)
        self.assertEqual(counts.get("failed"), losses.get("owned", 0) + losses.get("held", 0))
