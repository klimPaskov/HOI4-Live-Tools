"""Monitor faults found in the 9 Dec live beds (W/c9r-b0b, c9r-l0b, c9r-l1, c9r-e)."""
import json
import os
import shutil
import tempfile
import unittest

from hoi4_live.observe.issues import Detector


def _snap(date, findings, alerts=()):
    return {"date": date, "utc": 0, "findings": findings, "alerts": [{"alert": a} for a in alerts]}


class StillSeenUnderAnotherName(unittest.TestCase):
    """c9r-l0b/b0b/l1: at the last snapshot the same game alerts were filed as game_alert:<name>
    (and conditions as duty:<key>); the bare-code issues closed `used` with no order while the game
    still showed the alert (decisions_available, mio_traits, doctrines_available, ...)."""

    def setUp(self):
        self.tmp = tempfile.mkdtemp()

    def tearDown(self):
        shutil.rmtree(self.tmp, ignore_errors=True)

    def test_an_alert_filed_under_its_game_alert_name_does_not_close_the_issue(self):
        det = Detector(self.tmp, write=False)
        det.snapshot(_snap("1940.09.03.09", [{"code": "decisions_available", "text": "x"}], ["decisions_available"]))
        det.snapshot(_snap("1940.09.10.15", [{"code": "game_alert:decisions_available", "subject":
                                              "decisions_available", "text": "x"}], ["decisions_available"]))
        self.assertEqual(det.issues["decisions_available"]["state"], "open")

    def test_an_alert_still_lit_keeps_its_issue_and_one_gone_closes_it(self):
        det = Detector(self.tmp, write=False)
        det.snapshot(_snap("1940.09.03.09", [{"code": "mio_traits", "text": "x"}], ["mio_traits"]))
        det.snapshot(_snap("1940.09.05.09", [], ["mio_traits"]))
        self.assertEqual(det.issues["mio_traits"]["state"], "open")
        det.snapshot(_snap("1940.09.07.09", [], []))
        self.assertNotEqual(det.issues["mio_traits"]["state"], "open")

    def test_a_condition_filed_as_a_duty_stays_open(self):
        det = Detector(self.tmp, write=False)
        det.snapshot(_snap("1940.09.03.09", [{"code": "province_overstacked", "subject": "478", "text": "x"}]))
        det.snapshot(_snap("1940.09.10.15", [{"code": "duty:province_overstacked:478", "text": "x"}]))
        self.assertEqual(det.issues["province_overstacked:478"]["state"], "open")


class RefusedOrdersAreNotARemedyThatFailed(unittest.TestCase):
    """c9r-l0b I0020: the only order on own state 5 was refused (army_front NotApplied: "No front
    line was placed"), yet the packet said the lane's verified orders did not make it go."""

    def test_trigger_and_packet_name_the_refusal(self):
        from hoi4_live.observe.escalation import ACTED, Escalator, build_packet
        it = {"id": "I0020", "key": "own_state_enemy_held:5", "code": "own_state_enemy_held", "class": "gameplay",
              "severity": "high", "lane": "war", "text": "x", "acts": 1, "tried": ["refused {...}"],
              "lane_reason": "acted: front Armee Nord -> 5: false input_readback_failed: No front line was placed"}
        self.assertNotEqual(Escalator("/nonexistent", live=False).trigger("overdue", it), ACTED)
        why = Escalator("/nonexistent", live=False).trigger("overdue", dict(it, severity="medium"))
        self.assertIn("refused", why)
        text = build_packet(it, [], [], date="1940.09.10.15")
        self.assertNotIn("did not fix it", text)
        self.assertIn("No front line was placed", text)
        it["fix_kinds"] = ["army_front"]
        self.assertEqual(Escalator("/nonexistent", live=False).trigger("overdue", dict(it, severity="medium")), ACTED)


class ReplayReadsOutcomesInGameTime(unittest.TestCase):
    """The replay applied RUN/issue_outcomes.jsonl only after every snapshot: lane reasons and
    `worse` outcomes never reached the issues while they were open."""

    def setUp(self):
        self.tmp = tempfile.mkdtemp()

    def tearDown(self):
        shutil.rmtree(self.tmp, ignore_errors=True)

    def test_an_outcome_reaches_its_issue_before_the_issue_closes(self):
        from hoi4_live.observe.monitor import Monitor
        run = os.path.join(self.tmp, "run")
        os.makedirs(os.path.join(run, "state"))
        f = [{"code": "own_state_enemy_held", "subject": "5", "text": "x"}]
        for date, utc, fs in (("1940.09.03.09", 10, f), ("1940.09.05.09", 20, f), ("1940.09.08.09", 30, [])):
            with open(os.path.join(run, "state", date + ".json"), "w") as fh:
                json.dump({"date": date, "utc": utc, "findings": fs,
                           "wars": {"at_war": True, "own_states_lost": [{"state": 5}] if fs else []}}, fh)
        hour = lambda d: int((1940 * 365 + 243 + d - 1 + 1825000) * 24 + 9)   # the executor's game hour
        with open(os.path.join(run, "issue_outcomes.jsonl"), "w") as fh:
            fh.write(json.dumps({"id": "I0001", "hour": hour(4), "outcome": "worse", "reason": "lost a division"}) + "\n")
        ev = Monitor(run, os.path.join(self.tmp, "out"), replay=True, store=os.path.join(self.tmp, "s")).replay()
        kinds = [(e["event"], e["date"]) for e in ev if e.get("id") == "I0001"]
        self.assertIn(("worse", "1940.09.05.09"), kinds)


class OneArmyOfferedForManyStates(unittest.TestCase):
    """c9r-l0b F9: the war lane offered Armee Pommern as the default answer for 19 occupied states at
    once (plan_state oblige.last); an army holds one commitment (oblige.committed: one state per
    army), so 18 of those defaults could never be carried out. The monitor raised nothing."""

    def setUp(self):
        self.tmp = tempfile.mkdtemp()

    def tearDown(self):
        shutil.rmtree(self.tmp, ignore_errors=True)

    def _ps(self, states, army="Armee Pommern"):
        return {"oblige": {"last": {f"I{n:04d}": {"hour": 60800474, "responder": "lane:war",
                                                 "outcome": f"own soil {n}: 3 options offered, default {army} at hour 60800486"}
                                    for n in states}}}

    def test_one_default_for_several_states_is_an_issue_and_one_each_is_not(self):
        det = Detector(self.tmp, write=False)
        det.plan_state = self._ps([5, 51, 55, 56])
        det.snapshot(_snap("1940.09.10.15", []))
        it = det.issues["default_overcommitted:Armee Pommern"]
        self.assertEqual(it["numbers"]["states"], [5, 51, 55, 56])
        self.assertEqual(it["lane"], "war")
        det2 = Detector(os.path.join(self.tmp, "b"), write=False)
        det2.plan_state = self._ps([5])
        det2.snapshot(_snap("1940.09.10.15", []))
        self.assertFalse([k for k in det2.issues if k.startswith("default_overcommitted")])


class SubjectKinds(unittest.TestCase):
    def test_deployment_ready_is_a_pool(self):
        from hoi4_live.observe import issue_rules as R
        self.assertEqual(R.subject_kind("deployment_ready"), "pool")


if __name__ == "__main__":
    unittest.main()
