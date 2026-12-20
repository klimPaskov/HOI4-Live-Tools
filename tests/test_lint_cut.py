"""A cut plan keeps what the full researched plan does inside its dates; a campaign plan names its origin
(scripts/hoi4facts/lint_cut.py). J2c (10 Dec 2026): plan-1211 dropped the spring operations of the full plan and the
hand cut of the 1940 leg lost its window's vp_targets. The plans below are invented."""

import json
import os
import sys
import tempfile
import unittest

sys.path.insert(0, os.path.join(os.path.dirname(os.path.dirname(os.path.abspath(__file__))), "scripts"))
from hoi4facts import lint_cut  # noqa: E402

FULL = {
    "diplomacy": [
        {"id": "d_a", "action": "declare_war", "target": "AAA", "when": {"all": ["date >= 1940.4.9"]}},
        {"id": "d_b", "action": "declare_war", "target": "BBB", "when": {"all": ["date >= 1940.5.10"]}},
        {"id": "d_c", "action": "declare_war", "target": "CCC", "when": {"all": ["date >= 1939.9.1"]}},
        {"id": "d_d", "action": "declare_war", "target": "DDD", "when": {"all": ["date >= 1941.6.22"]}}],
    "operations": [
        {"id": "op_a", "execute_on": "at_war_with:AAA", "enemies": ["AAA"]},
        {"id": "op_b", "execute_on": "at_war_with:BBB", "enemies": ["BBB"]},
        {"id": "op_c", "execute_on": "at_war_with:CCC", "enemies": ["CCC"]},
        {"id": "op_d", "execute_on": "at_war_with:DDD", "enemies": ["DDD"]}],
    "vp_targets": [{"id": "vp_1", "state": 1, "by": "1939.9.8"}, {"id": "vp_2", "state": 2, "by": "1940.5.20"},
                   {"id": "vp_3", "state": 3, "by": "1940.6.1"}, {"id": "vp_4", "state": 4, "by": "1941.7.1"}],
}
SNAP = {"tag": "XXX", "wars": [{"enemy": "CCC"}], "capitulated": ["CCC"],
        "states": {"1": {"controller": "XXX"}, "2": {"controller": "BBB"}, "3": {"controller": "BBB"}}}


def cut(ops, vps, start="1940.4.1", stop="1940.10.1"):
    return {"_validator": {"start_date": start, "stop_date": stop}, "_meta": {"tag": "XXX"},
            "operations": [{"id": i} for i in ops], "vp_targets": [{"id": i} for i in vps]}


def rules(found):
    return sorted((f["severity"], f["rule"], f["where"]) for f in found)


class Coverage(unittest.TestCase):
    def test_a_faithful_cut_passes(self):
        self.assertEqual(lint_cut.coverage_findings(cut(["op_a", "op_b"], ["vp_2", "vp_3"]), FULL, SNAP), [])

    def test_a_cut_without_the_spring_operation_fails(self):
        # the operation dated before the cut's start whose war has not begun at the start is still due
        found = lint_cut.coverage_findings(cut(["op_b"], ["vp_2", "vp_3"], start="1940.5.1"), FULL, SNAP)
        self.assertEqual(rules(found), [("error", "plan.coverage", "operations")])
        self.assertIn("op_a", found[0]["message"])

    def test_a_cut_that_lost_its_vp_targets_fails_and_an_omission_with_a_reason_passes(self):
        found = lint_cut.coverage_findings(cut(["op_a", "op_b"], []), FULL, SNAP)
        self.assertEqual(rules(found), [("error", "plan.coverage", "vp_targets")])
        self.assertIn("2 vp_targets", found[0]["message"])
        omitted = dict(cut(["op_a", "op_b"], []), _cut={"omitted": {"vp_2": "why", "vp_3": "why"}})
        self.assertEqual(lint_cut.coverage_findings(omitted, FULL, SNAP), [])

    def test_a_test_plan_is_not_judged(self):
        plan = dict(cut([], []), _validator={"mode": "test", "start_date": "1940.4.1"})
        self.assertEqual(lint_cut.coverage_findings(plan, FULL, SNAP), [])


class Origin(unittest.TestCase):
    def test_a_campaign_plan_without_a_manifest_beside_it_is_warned(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = os.path.join(tmp, "plan.json")
            self.assertEqual(rules(lint_cut.origin_findings({}, path)), [("warning", "plan.origin", "_meta")])
            with open(os.path.join(tmp, "agents-manifest.json"), "w") as f:
                json.dump({"version": 1}, f)
            self.assertEqual(lint_cut.origin_findings({}, path), [])


if __name__ == "__main__":
    unittest.main()
