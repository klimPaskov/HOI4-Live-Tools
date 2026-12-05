"""The campaign reviewer (hoi4_live/reviewer): triggers, budget, packet, gates, versions, rollback. A fake reviewer
only: nothing here calls a model."""

import json
import os
import tempfile
import unittest

from hoi4_live import config
from hoi4_live.reviewer import core, gates, model, packet, rows, triggers

H0 = triggers._date_hour("1940.5.10.12")
DAY = 24


def plan():
    return {"_meta": {"version": 2},
            "goal": {"when": "capitulated:FRA"},
            "operations": [{"id": "op_west", "enemies": ["FRA", "LUX"], "stall_days": 28,
                            "offensive": {"axis": [42, 28, 16]},
                            "formations": [{"army": "Army A", "role": "line"}]},
                           {"id": "op_east", "enemies": ["POL"]}],
            "checkpoints": [{"id": "cp_a", "by": "1940.6.1", "must": ["capitulated:FRA"], "else": "contingency:C_x"},
                            {"id": "cp_b", "by": "1940.9.1", "must": ["x"], "else": "revise"},
                            {"id": "cp_c", "by": "1940.12.1", "must": ["y"], "else": "revise"}],
            "contingencies": [{"id": "C_x", "when": "z"}]}


def snap(at_war=True, armies=("Army A",), phase="executing"):
    return {"date": "1940.05.20.09",
            "land": {"armies": [{"army": a, "group": None, "divisions": 24, "executing": False} for a in armies],
                     "groups": []},
            "wars": {"at_war": at_war, "per_enemy": {"FRA": {"at_war": at_war, "capitulated": False,
                                                             "casualties_own": 9000, "casualties_enemy": 3000}}},
            "battles": {"list": [{"province": 1, "enemy": ["FRA"], "their_engaged": 6, "their_reserve": 2}]},
            "executor": {"operations": {"op_west": {"phase": phase}}}}


def failing(state="raised", severity="high", progress=0.0, hour=H0):
    return {"kind": "operation_failing", "game_hour": hour, "detail": {
        "kind": "operation_failing", "state": state, "operation": "op_west", "verdict": "failing",
        "severity": severity, "day": 10, "summary": "op_west day 10: behind",
        "evidence": {"progress": progress, "need": 0.14, "lag_days": 9.7, "reasons": ["milestone overdue"],
                     "tried": {"lines_drawn": 1}}}}


def good(**over):
    p = {"operation": "op_west", "reasoning": ["behind by ten days", "move the axis off the forts"],
         "expect": {"by_days": 6, "operation": "op_west", "progress_at_least": 0.1},
         "rows": [{"list": "operations", "op": "change", "id": "op_west",
                   "set": {"offensive.axis": [42, 18, 29], "stall_days": 10}}]}
    p.update(over)
    return p


class Rows(unittest.TestCase):
    def test_change_add_remove_and_inverse(self):
        p = plan()
        patch = good(rows=good()["rows"] + [{"list": "contingencies", "op": "add", "row": {"id": "C_new"}},
                                            {"list": "checkpoints", "op": "remove", "id": "cp_c"}])
        out = rows.apply(p, patch)
        self.assertEqual(out["operations"][0]["offensive"]["axis"], [42, 18, 29])
        self.assertEqual(out["operations"][0]["stall_days"], 10)
        self.assertEqual([c["id"] for c in out["contingencies"]], ["C_x", "C_new"])
        self.assertNotIn("cp_c", [c["id"] for c in out["checkpoints"]])
        out["speed"] = 3  # an unrelated change made later survives the rollback
        back = rows.apply_inverse(out, rows.inverse(p, patch))
        self.assertEqual(back["operations"], p["operations"])
        self.assertEqual(back["checkpoints"], p["checkpoints"])
        self.assertEqual(back["contingencies"], p["contingencies"])
        self.assertEqual(back["speed"], 3)

    def test_ids_stay_stable(self):
        bad = good(rows=[{"list": "operations", "op": "change", "id": "op_west", "set": {"id": "op_w2"}}])
        self.assertIn("ids stay stable", " ".join(rows.shape_errors(bad)))
        dup = good(rows=[{"list": "operations", "op": "add", "row": {"id": "op_east"}}])
        with self.assertRaises(rows.RowError):
            rows.apply(plan(), dup)
        with self.assertRaises(rows.RowError):
            rows.apply(plan(), good(rows=[{"list": "operations", "op": "remove", "id": "nope"}]))

    def test_only_row_lists_two_lines_and_an_observable(self):
        errs = rows.shape_errors({"reasoning": ["one"], "expect": {"by_days": 3},
                                  "rows": [{"list": "production", "op": "change", "id": "x", "set": {"a": 1}}]})
        self.assertTrue(any("two" in e for e in errs))
        self.assertTrue(any("observable" in e for e in errs))
        self.assertTrue(any("production" in e for e in errs))


class Triggers(unittest.TestCase):
    def test_kinds(self):
        p = plan()
        self.assertEqual(triggers.classify(failing(), p)[0]["key"], "op:op_west")
        self.assertIsNone(triggers.classify(failing("cleared"), p)[0])
        cp = {"kind": "checkpoint_missed", "detail": {"checkpoint": "cp_a", "else": "contingency:C_x"}}
        self.assertIsNone(triggers.classify(cp, p)[0], "a contingency answers it")
        cp["detail"] = {"checkpoint": "cp_b"}
        self.assertEqual(triggers.classify(cp, p)[0]["kind"], "checkpoint_missed")
        for kind in ("goal_at_risk", "war_started", "war_ended", "revision_requested"):
            self.assertIsNotNone(triggers.classify({"kind": kind, "detail": {"with": "FRA", "reason": "r"}}, p)[0])
        self.assertIsNone(triggers.classify({"kind": "phase_changed", "detail": {}}, p)[0])

    def test_periodic_span_from_the_plan(self):
        self.assertEqual(triggers.periodic_days(plan()), 91.0)  # cp_b -> cp_c, the plan's own revise cadence
        p = plan()
        p["reviewer"] = {"periodic_days": 180}
        self.assertEqual(triggers.periodic_days(p), 180)
        self.assertIsNone(triggers.periodic_days({"checkpoints": []}))

    def test_budget_per_game_year_from_the_plan(self):
        p = plan()
        p["reviewer"] = {"calls_per_year": 2}
        b = triggers.YearBudget()
        self.assertTrue(b.spend(H0, p))
        self.assertTrue(b.spend(H0, p))
        self.assertFalse(b.spend(H0, p))
        self.assertTrue(b.spend(H0 + 365 * DAY, p), "a new game year")


class Packet(unittest.TestCase):
    def test_compact_and_capped(self):
        trig = triggers.classify(failing(), plan())[0]
        pkt = packet.build(trig, plan(), snap(), version=2)
        self.assertEqual(pkt["operation"]["id"], "op_west")
        self.assertEqual(pkt["related"]["checkpoints"][0]["id"], "cp_a")
        self.assertEqual(pkt["related"]["contingencies"][0]["id"], "C_x")
        self.assertEqual(pkt["state"]["enemy_divisions_seen_in_battle"], 8)
        self.assertEqual(pkt["evidence"]["need"], 0.14)
        self.assertFalse(pkt["size"]["over_cap"])
        big = plan()
        big["operations"][0]["why"] = "x" * 50000
        s = snap()
        s["battles"]["list"] *= 200
        pkt = packet.build(trig, big, s, max_chars=6000, version=2)
        self.assertLessEqual(pkt["size"]["chars"], 6000 + 200)
        self.assertIn("battles", pkt["size"]["cut"])


class Gates(unittest.TestCase):
    def test_landing(self):
        p = plan()
        self.assertEqual(gates.landing(p, p, good(), snap()), [])
        moved = plan()
        moved["operations"][0]["stall_days"] = 5
        self.assertIn("plan changed under rows", gates.landing(p, moved, good(), snap())[0])
        self.assertIn("ended", " ".join(gates.landing(p, p, good(), snap(phase="ended"))))
        self.assertIn("no war", " ".join(gates.landing(p, p, good(), snap(at_war=False))))
        self.assertIn("cleared", " ".join(gates.landing(p, p, good(), snap(), still_open=False)))
        ghost = good(rows=[{"list": "operations", "op": "change", "id": "op_west",
                            "set": {"formations": [{"army": "Army Z"}]}}])
        self.assertIn("Army Z", " ".join(gates.landing(p, p, ghost, snap())))

    def test_tool_ratchet_names_fair_rules(self):
        counts = {"a": {"validate": 1, "lint": {"fair.invasion": 0}}, "b": {"validate": 1, "lint": {"fair.invasion": 1}}}
        out = gates.tool_ratchet(lambda p: counts[p], "a", "b")
        self.assertEqual(len(out), 1)
        self.assertIn("FAIR rule fair.invasion", out[0])


class Flow(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.run = self.tmp.name
        with open(os.path.join(self.run, "plan.json"), "w") as f:
            json.dump(plan(), f)

    def tearDown(self):
        self.tmp.cleanup()

    def current(self):
        with open(os.path.join(self.run, "plan.json")) as f:
            return json.load(f)

    def make(self, answers, latency=2, calls=None):
        it = iter(answers)
        fake = model.FakeReviewer(lambda pkt, ref: next(it))
        return core.Reviewer(self.run, fake, budget=triggers.YearBudget(calls), latency_days=latency), fake

    def test_apply_then_worse_rolls_back_with_a_lesson(self):
        rv, fake = self.make([good()])
        rv.feed(failing(), H0)
        rv.step(H0, snap())
        self.assertEqual(self.current()["_meta"]["version"], 2, "the game runs on while the review thinks")
        rv.step(H0 + 2 * DAY, snap())
        cur = self.current()
        self.assertEqual(cur["_meta"]["version"], 3)
        self.assertEqual(cur["_meta"]["source"], "reviewer")
        self.assertEqual(cur["operations"][0]["stall_days"], 10)
        rv.feed(failing("updated", "critical", hour=H0 + 4 * DAY), H0 + 4 * DAY)
        cur = self.current()
        self.assertEqual(cur["_meta"]["version"], 4)
        self.assertEqual(cur["operations"][0]["stall_days"], 28)
        with open(os.path.join(self.run, "reviewer", "lessons.jsonl")) as f:
            lesson = json.loads(f.readline())
        self.assertEqual(lesson["patch_version"], 3)
        self.assertIn("worse", lesson["outcome"])
        self.assertEqual(lesson["situation"]["need"], 0.14)
        self.assertEqual(fake.packets[0][0]["plan_version"], 2)

    def test_expectation_met_keeps_and_missed_rolls_back(self):
        rv, _ = self.make([good()])
        rv.feed(failing(), H0)
        rv.step(H0, snap())
        rv.step(H0 + 2 * DAY, snap())
        rv.reading("op_west", "slipping", {"progress": 0.2}, H0 + 6 * DAY)
        rv.step(H0 + 9 * DAY, snap())
        self.assertEqual([e["event"] for e in rv.journal()][-1], "kept")
        self.assertEqual(self.current()["_meta"]["version"], 3)

        with open(os.path.join(self.run, "plan.json"), "w") as f:
            json.dump(plan(), f)
        rv2, _ = self.make([good(), good()])
        rv2.feed(failing(), H0 + 400 * DAY)
        rv2.step(H0 + 400 * DAY, snap())
        rv2.step(H0 + 402 * DAY, snap())
        rv2.reading("op_west", "failing", {"progress": 0.02}, H0 + 406 * DAY)
        rv2.step(H0 + 409 * DAY, snap())
        self.assertEqual([e["event"] for e in rv2.journal()][-1], "rolled_back")
        self.assertEqual(self.current()["operations"][0]["stall_days"], 28)

    def test_refused_patch_goes_back_once(self):
        bad = good(rows=[{"list": "operations", "op": "change", "id": "op_west", "set": {"id": "x"}}])
        rv, fake = self.make([bad, bad], latency=0)
        rv.feed(failing(), H0)
        rv.step(H0, snap())
        rv.step(H0 + 1, snap())
        rv.step(H0 + 2, snap())
        events = [e["event"] for e in rv.journal()]
        self.assertEqual(events.count("refused"), 2)
        self.assertEqual(events.count("review_started"), 2)
        self.assertIsNotNone(fake.packets[1][1], "the retry carries the refusal")
        self.assertEqual(self.current()["_meta"]["version"], 2)

    def test_patch_that_no_longer_fits_is_dropped(self):
        rv, _ = self.make([good()])
        rv.feed(failing(), H0)
        rv.step(H0, snap())
        p = self.current()
        p["operations"][0]["stall_days"] = 5
        p["_meta"]["version"] = 3
        with open(os.path.join(self.run, "plan.json"), "w") as f:
            json.dump(p, f)
        rv.step(H0 + 2 * DAY, snap())
        last = rv.journal()[-1]
        self.assertEqual(last["event"], "dropped")
        self.assertEqual(self.current()["operations"][0]["stall_days"], 5)

    def test_budget_spent_is_logged_and_kept(self):
        p = plan()
        p["reviewer"] = {"calls_per_year": 1}
        with open(os.path.join(self.run, "plan.json"), "w") as f:
            json.dump(p, f)
        rv, _ = self.make([good(), good()], latency=0)
        rv.feed(failing(), H0, p)
        rv.step(H0, snap())
        rv.feed({"kind": "revision_requested", "detail": {"reason": "the east needs armour"}}, H0 + 1, p)
        rv.step(H0 + 1, snap())
        rv.step(H0 + 2, snap())
        events = [e["event"] for e in rv.journal()]
        self.assertEqual(events.count("budget_spent"), 1)
        self.assertEqual([t["kind"] for t in rv.waiting], ["revision_requested"])


class Model(unittest.TestCase):
    def test_subscription_env_and_command(self):
        env = model.subscription_env({"ANTHROPIC_API_KEY": "k", "ANTHROPIC_BASE_URL": "u", "PATH": "/bin"})
        self.assertEqual(env, {"PATH": "/bin"})
        argv = model.command("/tools", "/f", 120, model="opus")
        self.assertIn("reviewer", argv)
        self.assertEqual(argv[argv.index("--model") + 1], "opus")

    def test_reviewer_role_default_is_the_opus_alias(self):
        s = config.load_agents(os.path.join(tempfile.gettempdir(), "no-such-config.json"), env={})
        self.assertEqual(s["roles"]["reviewer"]["model"], "opus")

    def test_model_reviewer_runs_without_a_key(self):
        seen = {}

        def runner(argv):
            seen["argv"] = argv
            return 0
        with tempfile.TemporaryDirectory() as d:
            res = model.ModelReviewer("/tools", runner=runner).review(d, {"plan_version": 2})
            self.assertTrue(os.path.exists(os.path.join(d, "prompt.md")))
        self.assertIsNone(res["patch"])
        self.assertIn("--role", seen["argv"])


if __name__ == "__main__":
    unittest.main()
