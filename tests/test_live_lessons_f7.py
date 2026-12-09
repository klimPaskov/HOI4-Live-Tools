"""F7 (bed c9r-b0b, the first live run of the cause-based monitor): no lesson without a matching fix.

Real rows of that bed (tests/fixtures/monitor/c9r_b0b_f7.json):
(a) checkpoint cp_e111_factories_1937_07 closed `used` and taught "worked" at 0.999 after a railway
    order: a checkpoint is no capacity; it ends met_late (the executor settled it) or dropped;
(b) own state 75 (Moravia) "retaken" taught "worked" after two air rebases naming the state: only a
    land order can retake or defend a state;
(c) the engineer's hand calls (calls.jsonl source "player", no RUN/player.json) taught "failed".
"""
import json
import os
import shutil
import tempfile
import unittest

from hoi4_live.observe.issues import Detector
from hoi4_live.observe.lessons import LessonStore
from hoi4_live.observe.monitor import Monitor

FIX = os.path.join(os.path.dirname(__file__), "fixtures", "monitor", "c9r_b0b_f7.json")


def _fx():
    with open(FIX, encoding="utf-8") as f:
        return json.load(f)


class LiveLessons(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.mkdtemp()
        self.fx = _fx()

    def tearDown(self):
        shutil.rmtree(self.tmp, ignore_errors=True)

    def _monitor(self, player_model=False):
        run = os.path.join(self.tmp, "run")
        os.makedirs(os.path.join(run, "state"))
        with open(os.path.join(run, "plan.json"), "w", encoding="utf-8") as f:
            json.dump({"checkpoints": [self.fx["checkpoint"]]}, f)
        if player_model:
            with open(os.path.join(run, "player.json"), "w", encoding="utf-8") as f:
                json.dump({"model": "haiku"}, f)
        return Monitor(run, store=os.path.join(self.tmp, "learned"), replay=True)

    def _worked(self):
        return [le["id"] for le in LessonStore(os.path.join(self.tmp, "learned")).all() if le.get("outcome") == "worked"]

    def test_air_orders_naming_a_lost_state_and_a_checkpoint_teach_no_worked_lesson(self):
        mon = self._monitor()
        det = mon.det
        held = {"at_war": True, "states_controlled": [64], "own_states_lost": [{"state": 75, "controller": "POL"}]}
        det.snapshot({"date": "1940.09.03.06", "utc": 0, "wars": held, "executor": {"game_hour": 100},
                      "findings": [{"code": "own_state_enemy_held", "subject": "75", "text": "Moravia"}]}, [])
        self.assertIn("checkpoint_missed:cp_e111_factories_1937_07", det.issues)
        for a in self.fx["actions"]:          # the bed's railway order and its two air rebases to 75
            det.action(a)
        self.assertEqual(det.issues["own_state_enemy_held:75"]["acts"], 2)
        det.snapshot({"date": "1940.09.20.00", "utc": 0, "executor": {"game_hour": 500},
                      "wars": {"at_war": True, "states_controlled": [64], "own_states_lost": [{"state": 75}]},
                      "findings": [{"code": "own_state_enemy_held", "subject": "75", "text": "Moravia"}]}, [])
        det.plan_state = {"strategy": {"checkpoints": {"cp_e111_factories_1937_07": [400, True]}}}
        det.snapshot({"date": "1940.09.21.00", "utc": 0, "executor": {"game_hour": 520},
                      "wars": {"at_war": True, "states_controlled": [64, 75]}, "findings": []}, [])
        own, cp = det.issues["own_state_enemy_held:75"], det.issues["checkpoint_missed:cp_e111_factories_1937_07"]
        self.assertEqual((own["state"], own["cause"]), ("resolved", "retaken"))
        self.assertEqual((cp["state"], cp["cause"]), ("resolved", "met_late"))
        det.flush()
        self.assertEqual(self._worked(), [])

    def test_hand_calls_without_a_player_model_teach_nothing(self):
        mon = self._monitor(player_model=False)
        mon.feed([(c["utc"], 1, "call", c) for c in self.fx["calls"]])
        hand = [it for it in mon.det.issues.values() if it.get("hand")]
        self.assertTrue(hand)
        self.assertEqual(LessonStore(os.path.join(self.tmp, "learned")).all(), [])

    def test_the_same_calls_from_a_player_model_still_count(self):
        mon = self._monitor(player_model=True)
        mon.feed([(c["utc"], 1, "call", c) for c in self.fx["calls"]])
        self.assertFalse([it for it in mon.det.issues.values() if it.get("hand")])


class OneDeadlineSource(unittest.TestCase):
    """The class deadline has one source, issue_rules.RULES (with its reason); every issues_open.json
    row carries it as deadline_days for the executor's obliged steps (proposal in STATE.md)."""

    def test_issues_open_rows_carry_the_class_deadline(self):
        from hoi4_live.observe import issue_rules as R
        tmp = tempfile.mkdtemp()
        try:
            det = Detector(tmp)
            det.snapshot({"date": "1940.09.03.06", "utc": 0, "wars": {"at_war": True, "states_controlled": [1]},
                          "findings": [{"code": "own_state_enemy_held", "subject": "75", "text": "x"}]}, [])
            det.flush()
            with open(os.path.join(tmp, "issues_open.json"), encoding="utf-8") as f:
                row = json.load(f)["issues"][0]
            self.assertEqual(row["deadline_days"], R.deadline_days("own_state_enemy_held", True)[0])
        finally:
            shutil.rmtree(tmp, ignore_errors=True)


if __name__ == "__main__":
    unittest.main()
