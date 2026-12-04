"""The player on exceptions only (hoi4_live/play/exceptions.py): which rows are cases, rule candidates, no player."""

import json
import os
import tempfile
import unittest

from hoi4_live.play import exceptions as ex


def wake(reason, urgent=True, ignored=False, seq=1):
    ev = {"alert": "x"}
    if ignored:
        ev["plan_ignores"] = True
    return {"seq": seq, "kind": "wake_player", "urgent": urgent, "date": "1938.09.02.17", "game_hour": 1,
            "detail": {"code": "wake_player", "reason": reason, "rule": "needs_rule", "message": "m", "evidence": ev}}


class Cases(unittest.TestCase):
    def test_only_cases_no_code_owns(self):
        self.assertIsNotNone(ex.case_of(wake("refusal_without_rule:fact:x")))
        self.assertIsNone(ex.case_of(wake("alert:mio_traits", ignored=True)), "the plan owns an ignored alert")
        for kind in ("alert_standing", "alert_raised", "autopilot_action", "revision_requested", "event_opened"):
            self.assertIsNone(ex.case_of({"kind": kind, "detail": {}}), kind)

    def test_no_player_lists_the_case_once_and_the_leg_runs_on(self):
        with tempfile.TemporaryDirectory() as d:
            c = ex.Candidates(d)
            e = ex.handle(d, wake("order_given_up:a"), c)
            self.assertEqual(e["status"], "waiting")
            self.assertIsNone(ex.handle(d, wake("order_given_up:a", seq=2), c), "one entry per case")
            with open(os.path.join(d, "rule_candidates.jsonl")) as f:
                self.assertEqual(len(f.readlines()), 1)

    def test_a_player_turn_per_case_names_only_the_case_and_writes_the_rule(self):
        seen = {}

        def runner(argv):
            seen["argv"] = argv
            return "RULE: when a seller offers blocks, order a block\\nDID: hoi4_trade_set 16\\nOUTCOME: Verified"

        with tempfile.TemporaryDirectory() as d:
            e = ex.handle(d, wake("order_given_up:trade"), ex.Candidates(d), ["claude", "-p", "{prompt}"],
                          runner=lambda a: runner(a).replace("\\\\n", "\\n"))
        self.assertIn("order_given_up:trade", seen["argv"][2])
        self.assertNotIn("{prompt}", seen["argv"][2])
        self.assertEqual(e["status"], "answered")
        self.assertTrue(e["rule"].startswith("when a seller"))

    def test_feed_rows_from_the_leg_monitor_log(self):
        with tempfile.TemporaryDirectory() as d:
            p = os.path.join(d, "decisions.jsonl")
            with open(p, "w") as f:
                f.write(json.dumps(wake("a")) + "\n" + "not json\n")
            rows, off = ex.feed_rows(p, 0)
            self.assertEqual(len(rows), 1)
            self.assertEqual(ex.feed_rows(p, off)[0], [])


if __name__ == "__main__":
    unittest.main()
