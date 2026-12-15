import unittest

from hoi4_live.planner import gates as gt


class RefusalDetail(unittest.TestCase):
    def test_validate_refusal_names_the_new_error_lines(self):
        before = {"validate": 1, "lint": {}, "lines": ["decision_rules[0]: unknown decision x"]}
        after = {"validate": 3, "lint": {}, "lines": ["decision_rules[0]: unknown decision x",
                                                      "decision_rules[4]: when: not:at_war is not a predicate",
                                                      "decision_rules[5]: max must be a number"]}
        out = gt._worse(before, after)
        self.assertTrue(out[0].startswith("validate_plan --strict: 3 errors"))
        self.assertIn("error: decision_rules[4]: when: not:at_war is not a predicate", out)
        self.assertIn("error: decision_rules[5]: max must be a number", out)
        self.assertEqual(len(out), 3)

    def test_explain_caps_the_lines(self):
        after = {"lines": ["e%d x" % i for i in range(20)]}
        self.assertEqual(len(gt.explain({"lines": []}, after)), 6)


if __name__ == "__main__":
    unittest.main()
