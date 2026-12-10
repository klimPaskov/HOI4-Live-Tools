"""Coordinator 00:12 item 3: a plan cut to a save start is linted against the save. A declaration gated on a focus the
save shows completed is not "never completes", and an operation's army standing in the save is created by the save.
Invented names only; no game files."""

import os
import sys
import types
import unittest

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, os.path.join(ROOT, "scripts"))

from hoi4facts import lint_operations, lint_war_shape  # noqa: E402


class FakeLint:
    def __init__(self, plan, meta=None, snapshot=None):
        self.plan, self.meta, self.snapshot = plan, meta or {}, snapshot
        self.facts = {"focus": {"schedule": [{"focus": "F_later", "end": 10 ** 6}]}}
        self.start = "1940.4.1"
        self.found = []
        self.game = None

    def list_of(self, key):
        return [x for x in self.plan.get(key) or [] if isinstance(x, dict)]

    def add(self, sev, rule, where, msg):
        self.found.append((sev, rule, where, msg))


DECL = {"diplomacy": [{"id": "dip_x", "action": "declare", "target": "XXB",
                       "when": {"all": ["date >= 1940.4.9", "focus_completed:F_done"]}}]}


class DeclarationGate(unittest.TestCase):
    def gate(self, meta):
        lint = FakeLint(DECL, meta)
        shape = lint_war_shape.Shape.__new__(lint_war_shape.Shape)
        shape.lint = lint
        shape.goal_life = lambda f, t: None
        shape.declaration_gates()
        return [f for f in lint.found if f[1] == "war.declaration_gate"]

    def test_a_focus_the_save_completed_gates_nothing(self):
        self.assertTrue(self.gate({}))                                       # without the save: never completes
        self.assertEqual(self.gate({"completed_focuses": ["F_done"]}), [])  # the save has it done


class OperationArmies(unittest.TestCase):
    def refs(self, snapshot):
        plan = {"force_design": {"wars": [{"id": "w1"}]}, "army_group": [{"id": "g1", "marshal": "M"}],
                "army_layout": [{"name_hint": "Formed Later", "general": "G"}],
                "operations": [{"id": "op1", "war": "w1", "group": "g1",
                                "formations": [{"army": "Standing Army", "role": "line"},
                                               {"army": "Formed Later", "role": "line"}]}]}
        lint = FakeLint(plan, snapshot=snapshot)
        ops = lint_operations.Ops.__new__(lint_operations.Ops)
        ops.lint = lint
        ops.tl = types.SimpleNamespace(forecast=lambda: {"by_template": []})
        ops.s = None
        ops.ops = plan["operations"]
        real = lint_operations.derive.define
        lint_operations.derive.define = lambda _g, _k, d: d
        try:
            ops.refs(plan["operations"][0], "operations[0] op1")
        finally:
            lint_operations.derive.define = real
        return [f[3] for f in lint.found if f[1] == "war.operation_refs" and "nothing creates it" in f[3]]

    def test_an_army_standing_in_the_save_exists(self):
        self.assertEqual(len(self.refs(None)), 1)
        self.assertEqual(self.refs({"armies": [{"name": "Standing Army", "commander": "C"}]}), [])


if __name__ == "__main__":
    unittest.main()
