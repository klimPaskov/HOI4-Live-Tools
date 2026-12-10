"""A plan that starts from a save days before its war (any country, any date): the validator and the lint judge it
by what the save allows, not by the 1936/1939 bookmark or a peace-time lead.

The shapes follow a strategist's plan for a mid-war save (a country at war since the year before, its next
offensive 9 days after the save, 77,000 rifles in store, its armour in two states); every name, number and
snapshot here is invented. The tests that read the installed game are skipped without it."""

import copy
import json
import os
import sys
import tempfile
import types
import unittest

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, os.path.join(ROOT, "scripts"))

from hoi4facts import lint_firepower, lint_operations, start_snapshot, validate  # noqa: E402
from hoi4facts.validate import Report  # noqa: E402


def snapshot(**kw):
    """An invented save of XXA on 1940.5.1: two armour states, one line template, at war with XXB."""
    snap = {"format": start_snapshot.FORMAT, "version": 1, "tag": "XXA", "date": "1940.5.1",
            "templates": {"Panzer (M)": {"regiments": {"medium_armor": 4}}, "Line Division": {"regiments": {"infantry": 9}},
                          "Mountain Division": {"regiments": {"mountaineers": 6}}},
            "divisions": [{"id": "1", "template": "Panzer (M)", "state": 56}] * 13
            + [{"id": "2", "template": "Panzer (M)", "state": 51}] * 6
            + [{"id": "3", "template": "Line Division", "state": 42},
               {"id": "4", "template": "Mountain Division", "state": 42}],
            "research": {"completed": ["tech_a"], "slots": ["tech_in_slot"], "slot_count": 5},
            "wars": [{"enemy": "XXB"}], "stockpile": {"infantry_equipment_1": 76977}}
    snap.update(kw)
    return snap


class FakeGame:
    """The parts of hoi4facts.Game the army_layout check reads."""

    def states(self):
        return {42: {}, 51: {}, 56: {}}

    def province_state(self):
        return {}

    def start_techs(self, history_file, start):
        return {"tech_a", "tech_from_the_1939_history", "tech_in_slot"}

    def history_effects(self, history_file, ctx, start):
        return {"techs": self.start_techs(history_file, start), "oobs": ["XXA_1939"]}


LAYOUT = [{"name_hint": "Armour North", "state": 56, "role": "strike", "templates": ["Panzer (M)"], "count": 13},
          {"name_hint": "Armour East", "state": 51, "role": "strike", "templates": ["Panzer (M)"], "count": 6},
          {"name_hint": "West Hold", "state": 42, "role": "guard", "templates": ["Line Division", "Mountain Division"],
           "count": 2, "guard_states_in_order": [42]}]


class ValidatorReadsTheSave(unittest.TestCase):
    """validate_plan checked army_layout against the history bookmark's order of battle and ignored
    _validator.start_snapshot: 9 errors for templates and divisions the save holds."""

    def meta(self, snap=None):
        meta = {"tag": "XXA", "start_date": "1940.5.1", "history_file": "history/countries/XXA.txt"}
        return start_snapshot.merge_meta(meta, snap or snapshot()) if snap is not False else meta

    def test_army_layout_takes_the_save_templates_and_positions(self):
        plan = {"army_layout": copy.deepcopy(LAYOUT)}
        rep = Report()
        good = {"army_layout": [0, 1, 2]}
        validate.check_army_layout(FakeGame(), plan, self.meta(), rep, good)
        self.assertEqual(rep.errors, [], rep.errors)
        self.assertEqual(rep.warnings, [], rep.warnings)
        # a template the save does not hold is still an error, and an empty state still is
        plan["army_layout"][1]["templates"] = ["Panzer (L)"]
        plan["army_layout"][1]["role"] = "guard"
        plan["army_layout"][1]["guard_states_in_order"] = [51]
        rep = Report()
        validate.check_army_layout(FakeGame(), plan, self.meta(), rep, good)
        self.assertTrue(any("'Panzer (L)' is not in the start OOB start_snapshot" in e for e in rep.errors), rep.errors)

    def test_researched_at_start_is_the_save_list(self):
        have = validate.start_tech_set(FakeGame(), self.meta())
        self.assertEqual(have, {"tech_a"})   # not the history's techs, and a tech in a slot is not done
        self.assertIn("tech_from_the_1939_history", validate.start_tech_set(FakeGame(), self.meta(False)))

    def test_the_named_snapshot_is_read_beside_the_plan(self):
        with tempfile.TemporaryDirectory() as tmp:
            with open(os.path.join(tmp, "snap.json"), "w", encoding="utf-8") as fh:
                json.dump(snapshot(), fh)
            plan = {"_validator": {"tag": "XXA", "start_snapshot": "snap.json"}}
            snap, err = validate.load_snapshot(plan, os.path.join(tmp, "plan.json"))
            self.assertIsNone(err)
            self.assertEqual(snap["tag"], "XXA")
            snap, err = validate.load_snapshot({"_validator": {"start_snapshot": "missing.json"}},
                                               os.path.join(tmp, "plan.json"))
            self.assertIsNone(snap)
            self.assertIn("cannot read", err)


class _Lint:
    def __init__(self, snap=None):
        self.snapshot, self.findings = snap, []

    def add(self, severity, rule, where, message):
        self.findings.append((severity, rule, message))


DAY = 1000                       # the save's day
WAR = DAY + 9                    # the offensive, 9 days later


class ExerciseLeadFromASave(unittest.TestCase):
    """force.exercise and force.regular asked for an exercise 80 days before a war 9 days after the save."""

    def test_short_window_only_from_a_save(self):
        tl = types.SimpleNamespace(start=DAY)
        self.assertEqual(lint_firepower.short_window(_Lint(snapshot()), tl, WAR), 9)
        self.assertIsNone(lint_firepower.short_window(_Lint(None), tl, WAR))        # a scenario start: full lead
        self.assertIsNone(lint_firepower.short_window(_Lint(snapshot()), tl, DAY + 120))

    def test_finding_by_the_days_the_save_leaves(self):
        tl = types.SimpleNamespace(start=DAY)
        lint = _Lint(None)
        lint_firepower.exercise_finding(lint, tl, "force.exercise", "x", [], WAR, "no exercise")
        self.assertEqual(lint.findings[0][0], "error")                               # unchanged without a save
        lint = _Lint(snapshot())
        lint_firepower.exercise_finding(lint, tl, "force.exercise", "x", [], WAR, "no exercise")
        self.assertEqual(lint.findings[0][0], "warning")
        self.assertIn("9 days before", lint.findings[0][2])
        self.assertIn("divisions[].experience", lint.findings[0][2])
        lint = _Lint(snapshot())
        lint_firepower.exercise_finding(lint, tl, "force.exercise", "x", [DAY], WAR, "no exercise")
        self.assertEqual(lint.findings, [])                                          # exercises from day 0
        lint = _Lint(snapshot())
        lint_firepower.exercise_finding(lint, tl, "force.regular", "x", [], DAY, "no exercise")
        self.assertEqual(lint.findings, [])                                          # no day left


class OperationPreparesFromTheSave(unittest.TestCase):
    """war.operation_timing: prepare_from cannot be earlier than the plan's first day."""

    def run_timing(self, start, prepare):
        lint = _Lint(snapshot())
        lint.list_of = lambda key: []
        days = {"prepare": prepare, "execute": WAR}
        shape = types.SimpleNamespace(lint=lint, tl=types.SimpleNamespace(start=start), wars=())
        ops = lint_operations.Ops.__new__(lint_operations.Ops)
        ops.s, ops.lint, ops.tl = shape, lint, shape.tl
        real = lint_operations.fm.predicate_day
        lint_operations.fm.predicate_day = lambda _l, _t, pred, _w=(): days.get(pred)
        try:
            ops.timing({"prepare_from": "prepare", "execute_on": "execute"}, {"start": WAR, "id": "w"}, "op")
        finally:
            lint_operations.fm.predicate_day = real
        return [(s, r) for s, r, _m in lint.findings]

    def test_clamped_to_the_first_day(self):
        self.assertEqual(self.run_timing(DAY, DAY), [("info", "war.operation_timing")])
        self.assertEqual(self.run_timing(DAY, DAY + 3), [("error", "war.operation_timing")])
        # a plan with the full lead still has to use it
        self.assertEqual(self.run_timing(WAR - 60, WAR - 9), [("error", "war.operation_timing")])
        self.assertEqual(self.run_timing(WAR - 60, WAR - 40), [])


class SnapshotFieldsAndSchema(unittest.TestCase):
    def test_experience_is_a_named_read(self):
        # the collector reads the pools from hoi4_doctrines (coordinator 13:29 order (1)); it was a bridge field before
        self.assertEqual(start_snapshot.FIELDS["experience"][:1] + start_snapshot.FIELDS["experience"][2:], ("hoi4_doctrines", "read"))
        self.assertEqual(start_snapshot.problems(snapshot(experience={"army": 120.0})), [])
        self.assertTrue(start_snapshot.problems(snapshot(experience=5)))

    def test_war_why_and_closes_pocket_are_plan_keys(self):
        from hoi4facts import schema_check
        with open(validate.SCHEMA_PATH, encoding="utf-8") as fh:
            schema = json.load(fh)
        plan = {"war": {"why": "battle plans carry the war"},
                "vp_targets": [{"province": 1, "state": 2, "closes_pocket": "the armies that entered XXC"}]}
        errs = [e for e in schema_check.validate(plan, schema) if e[0].startswith(("war", "vp_targets"))]
        self.assertEqual(errs, [])


if __name__ == "__main__":
    unittest.main()
