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


def effect(cls, responder, eff, hour=1000):
    return {"class": cls, "responder": responder, "step": 1, "before": 2, "after": 1 if eff == "improved" else 2,
            "effect": eff, "hour": hour}


def lesson(lid, code, outcome, source="detector", scope="any"):
    return {"id": lid, "statement": f"{code}: invented lesson {lid}", "situation": {"code": code},
            "outcome": outcome, "source": source, "scope": scope, "status": "active", "confidence": 0.5}


def world(root, runs=3):
    """runs/ with `runs` earlier XXA runs and one XXB run; learned/ with lessons and principles."""
    for i in range(runs):
        run = os.path.join(root, "runs", f"r{i}")
        _write(os.path.join(run, "run_spec.json"), {"tag": "XXA"})
        _write(os.path.join(run, "issue_outcomes.jsonl"),
               [effect("held_state", "lane:war", "improved", 1000 + i), effect("held_state", "lane:war", "not_improved"),
                effect("missed_date", "lane:gate", "not_improved"), effect("missed_date", "lane:gate", "not_improved"),
                {"class": "held_state", "closed": "retaken", "hour": 900}])
    _write(os.path.join(root, "runs", "other", "run_spec.json"), {"tag": "XXB"})
    _write(os.path.join(root, "runs", "other", "issue_outcomes.jsonl"), [effect("sea_lost", "lane:navy", "improved")])
    store = os.path.join(root, "learned")
    _write(os.path.join(store, "lessons", "proven.json"), lesson("proven", "held_state:7", "worked"))
    _write(os.path.join(store, "lessons", "text_only.json"), lesson("text_only", "never_measured", "worked"))
    _write(os.path.join(store, "lessons", "restated.json"),
           lesson("restated", "held_state:8", "worked", source="detector-repeat"))
    _write(os.path.join(store, "lessons", "claims_a_fix.json"), lesson("claims_a_fix", "missed_date", "worked"))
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
        self.assertIn("held_state by lane:war: improved 3 of 6", a["text"])
        self.assertIn("missed_date by lane:gate: no effect in 6", a["text"])
        self.assertIn("held_state: retaken 3", a["text"])
        # many runs: the page stays within its limit and says what it cut
        big = tempfile.TemporaryDirectory()
        try:
            runs, store = world(big.name, runs=60)
            for i in range(60):
                _write(os.path.join(runs, f"r{i}", "issue_outcomes.jsonl"),
                       [effect(f"class_{i}_{k}", "lane:war", "improved" if k % 2 else "not_improved")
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
        path = strategize.write_lookback(self.run, {"tag": "XXA"})
        with open(path, encoding="utf-8") as fh:
            text = fh.read()
        self.assertIn("# Lookback: XXA (3 earlier runs", text)       # the run being planned is not one of them
        with open(os.path.join(ROOT, "skills", "hoi4-strategist", "prompts", "strategist.md"), encoding="utf-8") as fh:
            self.assertIn("RUN/lookback.md", fh.read())                # the strategist's listed inputs
        # strategize() writes it right after RUN/blocked-levers.md, before any model runs
        with open(strategize.__file__, encoding="utf-8") as fh:
            src = fh.read()
        self.assertLess(src.index("write_blocked_levers(run_dir)\n"), src.index("write_lookback(run_dir, spec)"))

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
        self.assertIn("held_state by lane:war", text)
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
