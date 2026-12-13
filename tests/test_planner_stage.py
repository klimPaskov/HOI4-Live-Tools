"""Continuous planning: the stage writer's packet, gates, hand-in and follow-up (hoi4_live/planner/stage.py).

The Germany rows below are only a test case (a finished Soviet stage, the Sea Lion rows waiting); nothing in the
writer names a country."""

import hashlib
import json
import os
import tempfile
import unittest

from hoi4_live.planner import patch as pt
from hoi4_live.planner import stage

PLAN = {
    "active": True,
    "continuous": {"enabled": True, "end_goal": "world_conquest"},
    "_meta": {"version": 3},
    "goals": [
        {"id": "g_win", "source": "owner", "aim": "the USSR capitulated and the Allies defeated"},
        {"id": "g_ussr", "source": "owner", "aim": "USSR out", "done": "capitulated:SOV", "by": "1942.12.31"},
    ],
    "war": {"enemies": ["SOV"], "theatre": "east"},
    "invasions": [{"id": "inv_sl_b_w1", "fleet": "Kriegsmarine", "target_state": 127,
                   "when": {"all": ["at_war_with:SOV", "at_war_with:USA"]}}],
    "operations": [{"id": "op_sov", "enemies": ["SOV"], "execute_on": "1941.6.22"}],
    "research_path": [{"year": 1942, "techs": ["a"]}],
}
REQUEST = {
    "seq": 1, "kind": "stage_due", "reason": "all_goals_done", "game_hour": 1000, "end_goal": "world_conquest",
    "goals": [{"id": "g_ussr", "holds": "true"}],
    "state": {"hoi4_overview": {"player": "GER", "date": {"text": "1942.08.01.14", "year": 1942, "month": 8, "day": 1}},
              "hoi4_wars": {"wars": {"enemies": ["ENG", "USA"], "capitulated": ["SOV"]}},
              "hoi4_diplomacy_countries": {"countries": [{"tag": "ENG"}, {"tag": "USA"}, {"tag": "GER"},
                                                         {"tag": "TUR"}]}},
}
GOOD = {
    "summary": "Sea Lion, then the USA", "reason": "the USSR is out; Britain is next on the way to the end goal",
    "ops": [
        {"op": "extend", "key": "goals", "items": [
            {"id": "g_s1_britain", "source": "stage", "aim": "Britain capitulates", "done": "capitulated:ENG",
             "by": "1943.6.1"}]},
        {"op": "set", "key": "war.enemies", "value": ["ENG", "USA"]},
        {"op": "add", "key": "operations", "item": {"id": "op_s1_eng", "enemies": ["ENG"], "execute_on": "1942.9.1"}},
    ],
}


class FakeProposer:
    """Writes the given patches in turn (and a brief) where the model would."""

    def __init__(self, *patches):
        self.patches = list(patches)
        self.calls = 0

    def propose(self, folder, escalated):
        self.calls += 1
        assert escalated
        patch = self.patches.pop(0)
        if patch is not None:
            with open(os.path.join(folder, "patch.json"), "w") as f:
                json.dump(patch, f)
        with open(os.path.join(folder, "brief.md"), "w") as f:
            f.write("Stage: Britain, then the USA.\n")
        return {"patch": patch, "seconds": 1.0, "model": "fake"}


def facts():
    return stage.facts_of(REQUEST)


class Fixture(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.run = self.tmp.name
        self.plan_path = os.path.join(self.run, "plan.json")
        with open(self.plan_path, "w") as f:
            json.dump(PLAN, f)
        os.makedirs(os.path.join(self.run, "stage"))
        with open(os.path.join(self.run, "stage", "request-1.json"), "w") as f:
            json.dump(REQUEST, f)
        with open(os.path.join(self.run, "plan.brief.md"), "w") as f:
            f.write("# Brief\n")

    def tearDown(self):
        self.tmp.cleanup()

    def path(self, *parts):
        return os.path.join(self.run, *parts)

    def read(self, *parts):
        with open(self.path(*parts)) as f:
            return json.load(f)


class PacketAndGates(unittest.TestCase):
    def test_facts_come_from_the_reads(self):
        f = facts()
        self.assertEqual(f["date"], "1942.08.01.14")
        self.assertEqual(stage.date_key(f["date"]), (1942, 8, 1))
        self.assertEqual(f["player"], "GER")
        self.assertEqual(f["known"], {"ENG", "USA", "GER", "TUR", "SOV"})

    def test_packet_names_the_end_goal_the_rule_the_reason_and_the_row_formats(self):
        text = stage.packet("RUN", REQUEST, PLAN, {"mode": "fair", "tag": "GER"})
        self.assertIn("world conquest", text)
        self.assertIn("FAIR: history frames diplomacy", text)
        self.assertIn("all_goals_done", text)
        self.assertIn("inv_sl_b_w1", text)
        self.assertIn("Historical objectives still open: g_win", text)
        self.assertLess(len(text), 200000)
        again = stage.packet("RUN", REQUEST, PLAN, {}, errors=["goal x: by 1940.1.1 is not after today"])
        self.assertIn("previous patch was refused", again)

    def test_the_packet_and_the_model_call_fit_the_answers_bound(self):
        # J2c (10 Dec 2026): request-1 carried a 33 KB wars read and a 21 KB countries read, the prompt was 41 KB,
        # the strategist ran the full revision at xhigh for 12.3 wall minutes against a 5-minute bound
        request = dict(REQUEST, state={
            "hoi4_wars": {"wars": [{"id": i, "rows": ["x" * 200] * 8} for i in range(20)]},
            "hoi4_diplomacy_countries": {"countries": [{"tag": "T%02d" % i, "notes": "y" * 300} for i in range(70)]}})
        plan = dict(PLAN, operations=[{"id": "op_%d" % i, "why": "z" * 600} for i in range(60)])
        text = stage.packet("RUN", request, plan, {"mode": "fair", "tag": "GER"}, budget_minutes=5)
        self.assertLessEqual(len(text), stage.PACKET_CHARS)
        self.assertIn("Answer within 5 wall minutes", text)
        again = stage.packet("RUN", request, plan, {}, errors=["goal x: by 1940.1.1 is not after today"])
        self.assertLessEqual(len(again), stage.PACKET_CHARS)
        self.assertIn("goal x: by 1940.1.1", again)
        quick = stage.StageProposer("/tools", timeout=300).argv("/w")
        self.assertIn("quick", quick)
        self.assertEqual(quick[quick.index("--effort") + 1], stage.QUICK_EFFORT)
        full = stage.StageProposer("/tools", timeout=stage.FULL_MINUTES * 60).argv("/w")
        self.assertIn("full", full)
        self.assertNotIn("--effort", full)

    def test_the_owners_principles_lead_the_packets_lookback(self):
        with tempfile.TemporaryDirectory() as tmp:
            learned = os.path.join(tmp, "learned")
            run = os.path.join(tmp, "run")
            os.makedirs(learned)
            os.makedirs(run)
            with open(os.path.join(learned, "principles.jsonl"), "w") as f:
                f.write(json.dumps({"id": "P07", "principle": "an invented rule", "why": "an invented cause",
                                    "domain": "land", "source": "note", "since": "2026-12-01"}) + "\n")
            text = stage.packet(run, REQUEST, PLAN, {"mode": "fair", "tag": "GER"})
        self.assertIn("## The owner's principles", text)
        self.assertIn("(P07)", text)

    def test_a_good_stage_passes_and_keeps_every_row(self):
        candidate, errors = stage.evaluate(PLAN, GOOD, facts())
        self.assertEqual(errors, [])
        self.assertEqual([g["id"] for g in candidate["goals"]], ["g_win", "g_ussr", "g_s1_britain"])
        self.assertEqual(candidate["war"]["enemies"], ["ENG", "USA"])
        self.assertEqual(candidate["war"]["theatre"], "east")
        self.assertEqual(candidate["invasions"], PLAN["invasions"])

    def test_bad_stages_are_refused_with_the_reason(self):
        def errors_of(ops):
            return stage.evaluate(PLAN, {"summary": "s", "reason": "r", "ops": ops}, facts())[1]

        goal = {"id": "g_x", "source": "stage", "aim": "a", "done": "capitulated:ENG", "by": "1943.1.1"}
        self.assertTrue(any("no goal row" in e for e in errors_of(
            [{"op": "set", "key": "war.enemies", "value": ["ENG"]}])))
        self.assertTrue(any("not after today" in e for e in errors_of(
            [{"op": "extend", "key": "goals", "items": [dict(goal, by="1942.1.1")]}])))
        self.assertTrue(any("own country" in e for e in errors_of(
            [{"op": "extend", "key": "goals", "items": [dict(goal, done="capitulated:GER")]}])))
        self.assertTrue(any("do not know" in e for e in errors_of(
            [{"op": "extend", "key": "goals", "items": [dict(goal, done="capitulated:ZZZ")]}])))
        self.assertTrue(any("not a key" in e for e in errors_of(
            [{"op": "extend", "key": "goals", "items": [goal]}, {"op": "set", "key": "active", "value": False}])))
        self.assertTrue(any("keeps every row" in e for e in errors_of(
            [{"op": "extend", "key": "goals", "items": [goal]}, {"op": "remove", "key": "invasions",
                                                                 "id": "inv_sl_b_w1"}])))
        self.assertEqual(stage.evaluate(PLAN, None, facts())[1], ["no patch.json (or not an object)"])

    def test_the_tool_gates_ratchet_refuses_a_worse_lint(self):
        class Tools:
            def counts(self, plan, key=None):
                n = len(plan.get("goals") or [])
                return {"validate": 0, "lint": {"goals.by": n - 2}}

        errors = stage.evaluate(PLAN, GOOD, facts(), Tools())[1]
        self.assertEqual(errors, ["lint goals.by: 1 errors, the plan in force has 0"])

    def test_the_rolling_planner_shape_is_unchanged_without_allowed(self):
        self.assertTrue(pt.shape_errors({"ops": [{"op": "set", "key": "goals", "value": []}]}))
        self.assertEqual(pt.shape_errors({"escalated": True, "reason": "r",
                                          "ops": [{"op": "set", "key": "goals", "value": []}]},
                                         allowed=stage.STAGE_KEYS), [])


class WriterFlow(Fixture):
    def test_a_good_stage_is_handed_in_on_the_plan_in_force(self):
        writer = stage.Writer(self.run, FakeProposer(GOOD))
        self.assertEqual(writer.once(), 1)
        cand = self.read("plan.stage.json")
        with open(self.plan_path, "rb") as f:
            self.assertEqual(cand["base_sha256"], hashlib.sha256(f.read()).hexdigest())
        self.assertEqual(cand["seq"], 1)
        self.assertEqual(sorted(cand["keys"]), ["goals", "operations", "war"])
        self.assertIn("prompt.md", os.listdir(self.path("stage", "work-1")))
        # nothing more while it is pending
        self.assertIsNone(writer.once())

    def test_a_refused_proposal_is_sent_back_once_then_the_request_is_refused(self):
        bad = {"summary": "s", "reason": "r", "ops": [{"op": "set", "key": "war.enemies", "value": ["ENG"]}]}
        writer = stage.Writer(self.run, FakeProposer(bad, GOOD))
        writer.once()
        self.assertTrue(os.path.exists(self.path("plan.stage.json")))
        with open(self.path("stage", "work-1", "prompt.md")) as f:
            self.assertIn("no goal row", f.read())
        os.remove(self.path("plan.stage.json"))
        os.remove(self.path("stage", "request-1.json"))
        with open(self.path("stage", "request-2.json"), "w") as f:
            json.dump(dict(REQUEST, seq=2), f)
        proposer = FakeProposer(bad, None)
        writer = stage.Writer(self.run, proposer)
        writer.once()
        self.assertEqual(proposer.calls, 2)
        self.assertFalse(os.path.exists(self.path("plan.stage.json")))
        self.assertEqual(self.read("stage", "refused-2.json")["by"], "writer")

    def test_applied_appends_the_brief_and_stale_hands_in_again_without_a_model(self):
        proposer = FakeProposer(GOOD)
        writer = stage.Writer(self.run, proposer)
        writer.once()
        # the executor found the plan changed (the player's set): stale; the writer rebuilds on the new plan
        os.remove(self.path("plan.stage.json"))
        changed = dict(PLAN, research_path=[{"year": 1942, "techs": ["a", "b"]}])
        with open(self.plan_path, "w") as f:
            json.dump(changed, f)
        with open(self.path("stage", "stale-1.json"), "w") as f:
            json.dump({"seq": 1}, f)
        writer.once()
        self.assertEqual(proposer.calls, 1)
        cand = self.read("plan.stage.json")
        with open(self.plan_path, "rb") as f:
            self.assertEqual(cand["base_sha256"], hashlib.sha256(f.read()).hexdigest())
        # applied: the brief section goes into plan.brief.md once
        with open(self.path("stage", "applied-1.json"), "w") as f:
            json.dump({"seq": 1}, f)
        writer.once()
        writer.once()
        with open(self.path("plan.brief.md")) as f:
            text = f.read()
        self.assertEqual(text.count("## Stage 1 (continuous planning)"), 1)
        self.assertIn("Britain, then the USA", text)
        self.assertIsNone(writer.open_request())

    def test_a_written_patch_answers_without_a_model(self):
        path = self.path("canned.json")
        with open(path, "w") as f:
            json.dump(GOOD, f)
        writer = stage.Writer(self.run, stage.FileProposer(path, "Stage from canned.\n"))
        self.assertEqual(writer.once(), 1)
        self.assertEqual(self.read("plan.stage.json")["keys"]["goals"][-1]["id"], "g_s1_britain")


if __name__ == "__main__":
    unittest.main()
