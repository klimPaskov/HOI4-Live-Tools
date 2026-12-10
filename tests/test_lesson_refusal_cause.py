"""Every close of a state issue that teaches no lesson says why (lessons.refusal_cause): the
post-mortem lists lessons admitted and refused with their causes."""
import unittest

from hoi4_live.observe.lessons import refusal_cause


def _it(**kw):
    base = {"id": "I1", "code": "own_state_enemy_held", "class": "gameplay", "acts": 1, "overdue": True,
            "cause": "retaken", "fix_kinds": ["army_offensive"], "tried": ["ok x"], "origin": "snapshot"}
    base.update(kw)
    return base


class RefusalCause(unittest.TestCase):
    def test_each_gate_has_its_cause(self):
        self.assertIsNone(refusal_cause(_it(), "resolved"))
        self.assertIn("hand", refusal_cause(_it(hand=True), "resolved"))
        self.assertIn("ended_unknown", refusal_cause(_it(cause="undeclared"), "ended_unknown"))
        self.assertIn("nobody's fix", refusal_cause(_it(cause="threat_gone"), "resolved"))
        self.assertIn("no order", refusal_cause(_it(acts=0), "resolved"))
        self.assertIn("not a fix", refusal_cause(_it(fix_kinds=["air_mission"]), "resolved"))
        self.assertIn("within its deadline", refusal_cause(_it(overdue=False), "resolved"))
        self.assertIn("class", refusal_cause(_it(**{"class": "tool_use"}), "resolved"))
        self.assertIsNone(refusal_cause(_it(cause="lost"), "failed"))


class MonitorWritesThem(unittest.TestCase):
    def test_a_close_that_teaches_nothing_is_written_with_its_cause(self):
        import json, os, shutil, tempfile
        from hoi4_live.observe.monitor import Monitor
        tmp = tempfile.mkdtemp()
        try:
            run = os.path.join(tmp, "run")
            os.makedirs(os.path.join(run, "state"))
            mon = Monitor(run, os.path.join(tmp, "out"), replay=True, store=os.path.join(tmp, "s"))
            mon._on_event("ended_unknown", _it(key="own_state_enemy_held:5", cause="undeclared"))
            with open(os.path.join(tmp, "out", "lessons_refused.jsonl")) as f:
                row = json.loads(f.readline())
            self.assertIn("ended_unknown", row["why"])
        finally:
            shutil.rmtree(tmp, ignore_errors=True)


if __name__ == "__main__":
    unittest.main()
