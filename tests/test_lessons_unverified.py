"""Lessons the quarantine sidecar marks unverified (learned/unverified-*.json) are not served as
"worked" knowledge until a replayable run confirms them: matched, they come back labelled as a
hypothesis; the executor's advice never uses them; a confirmation from a run with recorded
snapshots lifts the mark (kept on the lesson as replay_confirmed)."""
import json
import os
import shutil
import tempfile
import unittest

from hoi4_live.observe.issues import Detector
from hoi4_live.observe.lessons import LessonStore


class Unverified(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.mkdtemp()
        self.store = os.path.join(self.tmp, "learned")
        st = LessonStore(self.store)
        st.learn({"code": "army_without_order", "when": "any"}, "cleared after the war lane acted", "worked",
                 "runa 1939: x", "run:runa", tried="ok {}")
        st.learn({"code": "research_slot_idle", "when": "any"}, "cleared", "worked", "runb 1939: y", "run:runb")
        st.learn({"tool": "hoi4_army_front", "cause": "busy", "when": "any"}, "transient", "failed", "runa 1939: z",
                 "run:runa", executor={"treat_as": "transient", "advice": "retry"}, confidence=0.9)
        with open(os.path.join(self.store, "unverified-x.json"), "w", encoding="utf-8") as f:
            json.dump({"status": "unverified", "lessons": {
                "army_without_order_worked": {"runs": ["runa"]},
                "hoi4_army_front_busy_failed": {"runs": ["runa"]}}}, f)

    def tearDown(self):
        shutil.rmtree(self.tmp, ignore_errors=True)

    def test_a_marked_lesson_is_served_as_a_labelled_hypothesis(self):
        st = LessonStore(self.store)
        le = st.match(code="army_without_order")[0]
        self.assertTrue(le["hypothesis"])
        self.assertTrue(le["statement"].startswith("HYPOTHESIS"))
        self.assertFalse(st.match(code="research_slot_idle")[0].get("hypothesis"))
        with open(st.path("army_without_order_worked"), encoding="utf-8") as f:
            self.assertNotIn("HYPOTHESIS", f.read())   # served labelled, the file is not edited

    def test_the_executor_never_takes_an_unverified_lesson(self):
        self.assertIsNone(LessonStore(self.store).executor_advice("hoi4_army_front", "busy"))

    def test_the_issue_row_carries_the_label(self):
        det = Detector(self.tmp, write=False)
        det.lessons = LessonStore(self.store)
        det.snapshot({"date": "1940.01.01.00", "utc": 0, "findings": [
            {"code": "army_without_order", "subject": "A1", "text": "x"}]})
        row = det.issues["army_without_order:A1"]["lesson"]
        self.assertTrue(row["hypothesis"])
        self.assertTrue(row["advice"].startswith("HYPOTHESIS"))

    def test_a_replayable_runs_confirmation_lifts_the_mark_and_another_does_not(self):
        st = LessonStore(self.store)
        st.learn({"code": "army_without_order", "when": "any"}, "cleared after the war lane acted", "worked",
                 "runc 1940: x", "run:runc", replayable=False)
        self.assertTrue(LessonStore(self.store).match(code="army_without_order")[0].get("hypothesis"))
        st.learn({"code": "army_without_order", "when": "any"}, "cleared after the war lane acted", "worked",
                 "rund 1940: x", "run:rund", replayable=True)
        le = LessonStore(self.store).match(code="army_without_order")[0]
        self.assertFalse(le.get("hypothesis"))
        self.assertEqual(le["replay_confirmed"], ["rund"])


if __name__ == "__main__":
    unittest.main()
