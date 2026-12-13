"""A campaign plan re-plans while it runs: the lint's plan.continuous error (live zwo1-3, 10 Dec 2026: the plans
carried no `continuous` key and 116 revise duties only woke the player)."""
import os
import sys
import unittest

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, os.path.join(ROOT, "scripts"))

from hoi4facts import lint_plan  # noqa: E402


def found(plan, hand=False):
    lt = lint_plan.Lint.__new__(lint_plan.Lint)
    lt.plan, lt.findings, lt.hand = plan, [], hand
    lt.continuous_planning()
    return [(f["severity"], f["rule"]) for f in lt.findings]


class ContinuousPlanning(unittest.TestCase):
    def test_a_campaign_plan_without_continuous_planning_is_an_error(self):
        err = [("error", "plan.continuous")]
        self.assertEqual(found({}), err)
        self.assertEqual(found({"_validator": {"mode": "fair"}}), err)
        self.assertEqual(found({"_meta": {"mode": "meta"}, "continuous": {"enabled": False}}), err)
        # a hand plan is no exception
        self.assertEqual(found({"continuous": {}}, hand=True), err)
        # a stray top-level test mode does not lift a nested campaign mode
        self.assertEqual(found({"_validator": {"mode": "fair"}, "mode": "test"}), err)

    def test_on_or_a_test_plan_passes(self):
        self.assertEqual(found({"continuous": {"enabled": True}}), [])
        self.assertEqual(found({"_validator": {"mode": "test"}}), [])
        self.assertEqual(found({"mode": "testing"}), [])


if __name__ == "__main__":
    unittest.main()
