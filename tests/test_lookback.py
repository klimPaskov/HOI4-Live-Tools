"""The lookback ledger (hoi4_live/planner/lookback.py), the owner's principles (principles.py), the war value
(hoi4_live/analytics/war_value.py) and their way into a plan request (strategize) and a stage request (stage).
Every run, lesson, principle and snapshot here is invented."""

import json
import os
import sys
import tempfile
import unittest
from unittest import mock

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, os.path.join(ROOT, "scripts"))

from hoi4_live.analytics import war_value  # noqa: E402
from hoi4_live.planner import lookback, principles, stage  # noqa: E402


def _write(path, rows):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "w", encoding="utf-8") as fh:
        if isinstance(rows, list):
            fh.write("".join(json.dumps(r) + "\n" for r in rows))
        else:
            json.dump(rows, fh)


def effect(cls, responder, eff, hour=1000, subject="7"):
    return {"class": cls, "responder": responder, "step": 1, "before": 2, "after": 1 if eff == "improved" else 2,
            "effect": eff, "hour": hour, "subject": subject}


def lesson(lid, code, outcome, source="detector", scope="any"):
    return {"id": lid, "statement": f"{code}: invented lesson {lid}", "situation": {"code": code},
            "outcome": outcome, "source": source, "scope": scope, "status": "active", "confidence": 0.5}


def world(root, runs=3):
    """runs/ with `runs` earlier XXA runs and one XXB run; learned/ with lessons and principles."""
    for i in range(runs):
        run = os.path.join(root, "runs", f"r{i}")
        _write(os.path.join(run, "run_spec.json"), {"tag": "XXA"})
        _write(os.path.join(run, "issue_outcomes.jsonl"),
               [effect("own_state_enemy_held", "lane:war", "improved", 1000 + i), effect("own_state_enemy_held", "lane:war", "not_improved"),
                effect("checkpoint_missed", "lane:gate", "not_improved"), effect("checkpoint_missed", "lane:gate", "not_improved"),
                {"class": "own_state_enemy_held", "closed": "retaken", "hour": 900}])
    _write(os.path.join(root, "runs", "other", "run_spec.json"), {"tag": "XXB"})
    _write(os.path.join(root, "runs", "other", "issue_outcomes.jsonl"), [effect("sea_lost", "lane:navy", "improved")])
    store = os.path.join(root, "learned")
    _write(os.path.join(store, "lessons", "proven.json"), lesson("proven", "own_state_enemy_held:7", "worked"))
    _write(os.path.join(store, "lessons", "text_only.json"), lesson("text_only", "never_measured", "worked"))
    _write(os.path.join(store, "lessons", "restated.json"),
           lesson("restated", "own_state_enemy_held:8", "worked", source="detector-repeat"))
    _write(os.path.join(store, "lessons", "claims_a_fix.json"), lesson("claims_a_fix", "checkpoint_missed", "worked"))
    _write(os.path.join(store, "principles.jsonl"),
           [{"id": "P1", "principle": "Fight through few fronts whose plans run by themselves.",
             "why": "Each order costs real time.", "domain": "land", "source": "note-a"},
            {"source": "note-b", "skip": "process"}])
    return os.path.join(root, "runs"), store


class LedgerTest(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.runs, self.store = world(self.tmp.name)

    def tearDown(self):
        self.tmp.cleanup()

    def test_deterministic_and_bounded(self):
        a = lookback.build("XXA", [self.runs], self.store)
        b = lookback.build("XXA", [self.runs], self.store)
        self.assertEqual(a["digest"], b["digest"])
        self.assertEqual(a["text"], b["text"])
        self.assertEqual(a["meta"]["runs"], ["r2", "r1", "r0"])         # newest first, the other country left out
        self.assertIn("own_state_enemy_held by lane:war: improved 3 of 6", a["text"])
        self.assertIn("checkpoint_missed by lane:gate: no effect in 6", a["text"])
        self.assertIn("own_state_enemy_held: retaken 3", a["text"])
        # many runs: the page stays within its limit and says what it cut
        big = tempfile.TemporaryDirectory()
        try:
            runs, store = world(big.name, runs=60)
            for i in range(60):
                _write(os.path.join(runs, f"r{i}", "issue_outcomes.jsonl"),
                       [effect("army_without_order", f"lane:w{i}_{k}", "improved" if k % 2 else "not_improved")
                        for k in range(8)] * 3)
            led = lookback.build("XXA", [runs], store, limit=3000)
            self.assertLessEqual(len(led["text"]), 3000)
            self.assertIn("more in lookback.json", led["text"])
        finally:
            big.cleanup()

    def test_an_unproven_lesson_stays_out(self):
        led = lookback.build("XXA", [self.runs], self.store)
        ids = [x.split(" ", 2)[1] for x in led["sections"]["lessons"]]
        self.assertEqual(ids, ["proven"])
        # text only (no measured rows), a detector restatement, and a claimed fix whose condition never improved
        self.assertEqual(led["meta"]["lessons_quarantined"], 3)
        self.assertNotIn("text_only", led["text"])
        self.assertNotIn("claims_a_fix", led["text"])

    def test_the_owner_principles_are_carried_and_checked(self):
        led = lookback.build("XXA", [self.runs], self.store)
        self.assertIn("Fight through few fronts", led["text"])
        rows = principles.load(principles.path_of(self.store))
        self.assertEqual([r["id"] for r in principles.admitted(rows)], ["P1"])
        self.assertTrue(principles.problems({"id": "P2", "principle": 'He said "never do this"', "why": "x",
                                             "domain": "land", "source": "n"}))
        self.assertTrue(principles.problems({"id": "P3", "principle": "x", "domain": "land", "source": "n"}))
        memory = os.path.join(self.tmp.name, "memory")
        for name, kind in (("note-a", "feedback"), ("note-b", "feedback"), ("note-c", "feedback"), ("ref", "project")):
            os.makedirs(memory, exist_ok=True)
            with open(os.path.join(memory, name + ".md"), "w", encoding="utf-8") as fh:
                fh.write(f"---\nname: {name}\ntype: {kind}\n---\nbody\n")
        self.assertEqual(principles.pending(memory, rows), ["note-c"])


class MeasureTest(unittest.TestCase):
    """Coordinator 9, 10 Dec 17:22: admission rests on measurement (the monitor's own measure for the classes the
    executor does not gauge), the constant rows are no measure, lessons carry a real code, restatements stay in the
    run."""

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.run = os.path.join(self.tmp.name, "runs", "r0")
        _write(os.path.join(self.run, "run_spec.json"), {"tag": "XXA"})

    def tearDown(self):
        self.tmp.cleanup()

    def test_the_monitor_measures_acted_then_resolved_within_the_window(self):
        ev = lambda e, iid, date, key="starving_hubs_low:Army 1", **k: dict(
            {"event": e, "id": iid, "key": key, "date": date}, **k)
        _write(os.path.join(self.run, "issues.jsonl"), [
            ev("open", "I1", "1939.09.01.00", lane="logistics"),
            ev("acted", "I1", "1939.09.02.00"),
            ev("resolved", "I1", "1939.09.04.00", acted=True),          # 2 days after the order: improved
            ev("open", "I2", "1939.09.01.00", lane="logistics"),
            ev("acted", "I2", "1939.09.02.00"),
            ev("acted_no_effect", "I2", "1939.09.06.00"),                # still there: not improved
            ev("acted", "I2", "1939.09.07.00"),
            ev("resolved", "I2", "1939.09.20.00", acted=True),          # far later: judges nothing
            ev("open", "I3", "1939.09.01.00", lane="war", key="issue:army_without_order:Army 2"),
            ev("acted", "I3", "1939.09.01.00", key="issue:army_without_order:Army 2"),
            ev("failed", "I3", "1939.09.02.00", key="issue:army_without_order:Army 2"),
            ev("resolved", "I4", "1939.09.02.00", acted=False),         # nobody acted: no measure
        ])
        mon = lookback.monitor_measured([("r0", self.run)])
        self.assertEqual({k: (e["improved"], e["n"]) for k, e in mon.items()},
                         {("starving_hubs_low", "monitor:logistics"): (1, 2),
                          ("army_without_order", "monitor:war"): (0, 1)})

    def test_a_constant_executor_row_is_no_measure(self):
        _write(os.path.join(self.run, "issue_outcomes.jsonl"), [
            # before the 10 Dec gauges: checkpoint_missed read 0 then 0, a class with no gauge the same
            dict(effect("checkpoint_missed", "lane:gate", "not_improved"), before=0.0, after=0.0),
            dict(effect("plan_row_no_line", "lane:production", "not_improved"), before=0.0, after=0.0),
            # the gauge (unmet conditions, negated): 3 -> 2 is an improvement
            dict(effect("checkpoint_missed", "lane:gate", "improved"), before=-3.0, after=-2.0),
            # a class with no gauge, judged by the monitor's closing word: kept
            dict(effect("plan_row_no_line", "lane:production", "improved"), before=0.0, after=None, closed="resolved"),
        ])
        eff = lookback.measured([("r0", self.run)])[0]
        self.assertEqual({k: (e["improved"], e["n"]) for k, e in eff.items()},
                         {("checkpoint_missed", "lane:gate"): (1, 1), ("plan_row_no_line", "lane:production"): (1, 1)})

    def test_a_lesson_is_judged_on_its_own_subject_and_the_newer_claim_wins(self):
        ev = lambda e, iid, date, key: {"event": e, "id": iid, "key": key, "date": date, "lane": "logistics"}
        _write(os.path.join(self.run, "issues.jsonl"), [
            # Army 1: its remedy held; Army 2: it never did; the class as a whole: 1 of 2
            ev("acted", "I1", "1939.09.02.00", "starving_hubs_low:Army 1"),
            ev("resolved", "I1", "1939.09.03.00", "starving_hubs_low:Army 1"),
            ev("acted", "I2", "1939.09.02.00", "starving_hubs_low:Army 2"),
            ev("acted_no_effect", "I2", "1939.09.06.00", "starving_hubs_low:Army 2"),
            ev("acted", "I3", "1939.09.02.00", "refusal_retried_unchanged:executor:hoi4_design_create (x)"),
            ev("acted_no_effect", "I3", "1939.09.06.00", "refusal_retried_unchanged:executor:hoi4_design_create (x)"),
        ])
        store = os.path.join(self.tmp.name, "learned")

        def put(lid, code, outcome, when, **sit):
            le = dict(lesson(lid, code, outcome), updated_unix=when)
            if sit:
                le["situation"] = dict(sit, code=code)
            _write(os.path.join(store, "lessons", f"{lid}.json"), le)
        put("a1_worked", "starving_hubs_low:Army 1", "worked", 100)
        put("a2_worked", "starving_hubs_low:Army 2", "worked", 100)       # its own subject never improved: out
        put("a2_failed", "starving_hubs_low:Army 2", "failed", 100)
        put("a3_worked", "starving_hubs_low:Army 3", "worked", 100)       # no rows of its own subject: out
        put("class_worked", "starving_hubs_low", "worked", 100)          # no subject: judged on the class
        put("tool_failed", "refusal_retried_unchanged", "failed", 100, tool="hoi4_design_create", cause="busy")
        led = lookback.build("XXA", [os.path.join(self.tmp.name, "runs")], store)
        ids = sorted(x.split(" ", 2)[1] for x in led["sections"]["lessons"])
        self.assertEqual(ids, ["a1_worked", "a2_failed", "class_worked", "tool_failed"])
        self.assertIn("starving_hubs_low:Army 1 improved in 1 of 1", led["text"])
        # Army 1 also has an older "failed" lesson: both are measured, the newer stands and the older is marked
        put("a1_failed", "starving_hubs_low:Army 1", "failed", 50)
        _write(os.path.join(self.run, "issues.jsonl"), [
            ev("acted", "I1", "1939.09.02.00", "starving_hubs_low:Army 1"),
            ev("resolved", "I1", "1939.09.03.00", "starving_hubs_low:Army 1"),
            ev("acted", "I4", "1939.10.02.00", "starving_hubs_low:Army 1"),
            ev("acted_no_effect", "I4", "1939.10.06.00", "starving_hubs_low:Army 1"),
        ])
        led = lookback.build("XXA", [os.path.join(self.tmp.name, "runs")], store)
        ids = [x.split(" ", 2)[1] for x in led["sections"]["lessons"]]
        self.assertIn("a1_worked", ids)
        self.assertNotIn("a1_failed", ids)
        self.assertEqual(led["meta"]["lessons_superseded"], ["a1_failed"])
        lookback.mark_superseded(store, led["meta"]["lessons_superseded"])
        with open(os.path.join(store, "lessons", "a1_failed.json"), encoding="utf-8") as fh:
            self.assertEqual(json.load(fh)["status"], "superseded")
        self.assertNotIn("a1_failed", lookback.build("XXA", [os.path.join(self.tmp.name, "runs")], store)["text"])

    def test_the_gauged_classes_follow_the_executors_table(self):
        import re
        src = os.path.join(os.path.dirname(os.path.dirname(os.path.abspath(__file__))), "native", "src",
                           "plan_oblige.rs")
        with open(src, encoding="utf-8") as fh:
            text = fh.read()
        table = text[text.index("pub(super) const GAUGES"):]
        table = table[:table.index("];")]
        rust = set(re.findall(r'\(\s*"([a-z_]+)",\s*Source::', table))
        self.assertTrue(rust)
        self.assertEqual(rust - set(lookback.GAUGED), set())

    def test_lessons_carry_the_issue_class_as_their_code(self):
        from hoi4_live.observe.lessons import LessonStore, situation_code, stored_code
        self.assertEqual(stored_code({"code": "issue:issue:checkpoint_missed:cp_1"}), "checkpoint_missed:cp_1")
        self.assertEqual(situation_code({"code": "issue:army_without_order:Army 2"}), "army_without_order")
        self.assertEqual(situation_code({"tool": "hoi4_states", "cause": "invalid_arguments"}), "invalid_arguments")
        self.assertEqual(situation_code({"tool": "*", "cause": "events_open"}), "refusal_retried_unchanged")
        self.assertEqual(situation_code({"tool": "hoi4_research_start"}), "refusal_retried_unchanged")
        st = LessonStore(os.path.join(self.tmp.name, "learned"))
        le = st.learn({"tool": "hoi4_general_trait", "cause": "no_enabled_trait"}, "refused", "failed", "r0 x", "any")
        self.assertEqual(le["id"], "hoi4_general_trait_no_enabled_trait_failed")      # the id is the one asked
        self.assertEqual(le["situation"]["code"], "refusal_retried_unchanged")
        le = st.learn({"code": "issue:plan_row_no_line:p1"}, "back", "failed", "r0 x", "run:r0")
        self.assertEqual(le["situation"]["code"], "plan_row_no_line:p1")
        # every seed names its class, and a store holding a seed without one gets it filled in
        seed = os.path.join(os.path.dirname(os.path.dirname(os.path.abspath(__file__))), "hoi4_live", "observe",
                            "lessons_seed.json")
        with open(seed, encoding="utf-8") as fh:
            rows = json.load(fh)
        self.assertEqual([r["id"] for r in rows if not (r.get("situation") or {}).get("code")], [])
        old = dict(rows[0], situation={k: v for k, v in rows[0]["situation"].items() if k != "code"})
        st.save(old)
        st.seed(seed)
        self.assertEqual(st.get(rows[0]["id"])["situation"]["code"], rows[0]["situation"]["code"])

    def test_the_open_rows_carry_the_gauges_and_the_latest_closes(self):
        from hoi4_live.observe.issues import Detector
        out = os.path.join(self.tmp.name, "mon")
        os.makedirs(out)
        det = Detector(out, plan={"checkpoints": [{"id": "cp1", "by": "1939.01.01", "must": ["a", "b", "c"]}]},
                       plan_state={"strategy": {"checkpoint_unmet": {"cp1": [2, 3]}}})
        det._set_date("1939.06.01.00")
        det._plan_rules({})
        army = det.raise_issue("army_outside_group_front:A", "army_outside_group_front", "x", "high",
                               {"divisions": 6}, subject="A", lane="war")
        det.close(army, "resolved", "answered", "joined the group")
        det.flush()
        with open(os.path.join(out, "issues_open.json"), encoding="utf-8") as fh:
            got = json.load(fh)
        cp = [i for i in got["issues"] if i["key"] == "checkpoint_missed:cp1"][0]
        self.assertEqual(cp["numbers"], {"unmet": 2, "conditions": 3})
        self.assertEqual([(c["id"], c["outcome"]) for c in got["closed"]], [(army["id"], "resolved")])


class RequestsCarryTheLedger(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.runs, self.store = world(self.tmp.name)
        self.run = os.path.join(self.runs, "now")
        os.makedirs(self.run)
        _write(os.path.join(self.run, "run_spec.json"), {"tag": "XXA"})
        env = {"HOI4_LIVE_RUNS": self.runs, "HOI4_LIVE_LEARNED": self.store}
        self.env = mock.patch.dict(os.environ, env)
        self.env.start()

    def tearDown(self):
        self.env.stop()
        self.tmp.cleanup()

    def test_a_plan_request_carries_it(self):
        from strategist import strategize
        out = strategize.write_lookback(self.run, {"tag": "XXA"})
        self.assertEqual(out["runs"], 3)
        with open(out["path"], encoding="utf-8") as fh:
            text = fh.read()
        self.assertIn("# Lookback: XXA (3 earlier runs", text)       # the run being planned is not one of them
        with open(os.path.join(ROOT, "skills", "hoi4-strategist", "prompts", "strategist.md"), encoding="utf-8") as fh:
            self.assertIn("RUN/lookback.md", fh.read())                # the strategist's listed inputs
        # strategize() writes it right after RUN/blocked-levers.md, before any model runs
        with open(strategize.__file__, encoding="utf-8") as fh:
            src = fh.read()
        self.assertLess(src.index("write_blocked_levers(run_dir)\n"), src.index("write_lookback(run_dir, spec, "))

    def test_a_stage_request_carries_it_with_the_war_value(self):
        _write(os.path.join(self.run, war_value.FILE),
               [{"date": "1940.5.20.12", "day": "1940.5.20", "war": "XXB", "value": -0.21, "trend": -0.05,
                 "components": {"ground": -0.1, "losses": -0.32}, "missing": ["surrender"], "inputs": {},
                 "method": "m"}])
        request = {"seq": 3, "reason": "stage done", "state": {"hoi4_overview": {"date": "1940.5.21",
                                                                                  "player": "XXA"}}}
        text = stage.packet(self.run, request, {"goals": []}, {"tag": "XXA", "mode": "fair"})
        self.assertIn("## Are we winning", text)
        self.assertIn("- XXB on 1940.5.20.12: -0.21", text)
        self.assertIn("## Lookback: earlier runs of XXA", text)
        self.assertIn("own_state_enemy_held by lane:war", text)
        self.assertTrue(os.path.exists(os.path.join(self.run, "lookback.md")))
        # at war the game's record leads the page
        body = text[text.index("## Lookback"):]
        self.assertLess(body.index("What the game did"), body.index("What worked"))


class WarValueTest(unittest.TestCase):
    def snap(self, date, taken=0, lost=0, own=10, cas_own=1000, cas_enemy=1000):
        return {"date": date, "wars": {"per_enemy": {"XXB": {
            "at_war": True, "states_owned": 10, "states_we_control": taken, "casualties_own": cas_own,
            "casualties_enemy": cas_enemy}}, "own_states_lost": [{"state": i, "controller": "XXB"} for i in range(lost)],
            "states_controlled": list(range(own - lost))}}

    def test_value_trend_and_losing_step(self):
        with tempfile.TemporaryDirectory() as d:
            rec = war_value.Recorder(d)
            a = rec.snapshot(self.snap("1940.5.1.12", taken=2))[0]
            b = rec.snapshot(self.snap("1940.5.2.12", lost=4, cas_own=5000))[0]
            self.assertGreater(a["value"], 0)
            self.assertLess(b["value"], 0)
            self.assertEqual(b["trend"], round(b["value"] - a["value"], 3))
            self.assertEqual(set(b["inputs"]), {"ground", "losses"})
            self.assertIn("surrender", b["missing"])
            self.assertEqual(rec.rows["XXB"], b)
            self.assertEqual(war_value.latest(os.path.join(d, war_value.FILE))["XXB"]["value"], b["value"])
            step, text = war_value.losing(b)
            self.assertLess(step, 0)
            self.assertIsNone(war_value.losing(a))

    def test_no_contact_no_value(self):
        r = war_value.rows(self.snap("1940.5.1.12", cas_own=0, cas_enemy=0))[0]
        self.assertIsNone(r["value"])
        self.assertIn("no contact yet", r["missing"])

    def test_a_wake_carries_the_value(self):
        from hoi4_live.observe.escalation import build_packet
        issue = {"id": "I1", "class": "gameplay", "code": "war_losing", "severity": "high", "subject": "XXB",
                 "lane": "war", "text": "the war with XXB is being lost", "state": "open"}
        rows = {"XXB": {"date": "1940.5.2.12", "value": -0.2, "trend": -0.1, "components": {"ground": -0.4}},
                "XXC": {"date": "1940.5.2.12", "value": None, "missing": ["no contact yet"]}}
        text = build_packet(issue, wars=rows)
        self.assertIn("WAR VALUE XXB on 1940.5.2.12: -0.20", text)
        self.assertNotIn("XXC", text)


if __name__ == "__main__":
    unittest.main()


class AnalyticsMeasureTest(unittest.TestCase):
    """Coordinator 23:42: a planning lesson (the construction switch date, the factory checkpoints) is admitted on
    the analytics measure: the runs' own series against the AI baseline and the plan's checkpoints."""

    def test_a_planning_lesson_is_admitted_on_the_runs_behind_records(self):
        with tempfile.TemporaryDirectory() as tmp:
            runs, store = world(tmp)
            # r0 behind the AI on civilian factories, r1 met it (a held run's report in the learned store),
            # r2 behind in its own post-mortem
            def rec(behind):
                return {"lines": ["x"], "series_read": 8, "due": {"ind.factories.civ|ai_baseline": 3},
                        "behind": [{"metric": "ind.factories.civ", "source": "ai_baseline:XXA-1936",
                                    "date": "1938.10.01", "want": 88, "have": 72, "gap": -16}] if behind else [],
                        "from": {}}
            _write(os.path.join(store, lookback.BEHIND_DIR, "r0.json"), rec(True))
            _write(os.path.join(store, lookback.BEHIND_DIR, "r1.json"), rec(False))
            _write(os.path.join(runs, "r2.postmortem", "FINDINGS.json"), {"behind": rec(True)})
            _write(os.path.join(store, "lessons", "switch.json"),
                   dict(lesson("switch", "economy_behind:ind.factories.civ|ai_baseline", "failed"),
                        scope="country:XXA"))
            _write(os.path.join(store, "lessons", "unmeasured.json"),
                   dict(lesson("unmeasured", "economy_behind:ind.factories.mil|ai_baseline", "failed"),
                        scope="country:XXA"))
            led = lookback.build("XXA", [runs], store)
            text = "\n".join(led["sections"]["lessons"])
            self.assertIn("switch (failed; economy_behind:ind.factories.civ|ai_baseline improved in 1 of 3 measured "
                          "by the analytics)", text)
            self.assertNotIn("unmeasured", text)
            self.assertIn("below the AI baseline in 2 of 3 measured runs", "\n".join(led["sections"]["behind"]))
