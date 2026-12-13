"""Goals and operations carry their assumptions; a broken one asks the campaign layer for a new goal and operation
set (a new_goals request with a deadline and a default), never a patch of dates. Invented country and keys."""

import json
import os
import tempfile
import unittest

from hoi4_live.planner import assumptions as asm
from hoi4_live.planner import budget, ledger, store, update
from hoi4_live.planner import horizon as hz
from hoi4_live.planner import triggers as tg
from hoi4_live.planner.state import day_of

PLAN = {"_meta": {"version": 1},
        "goals": [{"id": "g_take_bbb", "aim": "BBB capitulates", "done": "controls_state:7", "by": "1940.6.1",
                   "assumes": ["not_at_war:CCC", "controls_state:9"], "why": "the eastern war first"}],
        "operations": [{"id": "op_bbb", "enemies": ["BBB"], "assumes": ["at_war_with:BBB"], "why": "the push"}],
        "focus_path": ["AAA_a"], "war": {"enemies": ["BBB"]}}


def snap(date, wars=(), divisions=50, controllers=None):
    return {"day": day_of(date), "date": date, "player": "AAA", "wars": list(wars), "wars_known": True,
            "armies": {"North": {"divisions": divisions}}, "controllers": controllers or {"7": "BBB", "9": "AAA"},
            "factories_total": 60}


class Holds(unittest.TestCase):
    def test_conditions_the_snapshot_decides_and_the_rest_unknown(self):
        s = snap("1939.9.10", wars=["BBB"])
        self.assertTrue(asm.holds("at_war_with:BBB", s))
        self.assertTrue(asm.holds("not_at_war:CCC", s))
        self.assertTrue(asm.holds({"not": "at_war_with:CCC"}, s))
        self.assertEqual(asm.syntax_errors("not_at_war:CCC"), [])
        self.assertTrue(asm.syntax_errors("divisions >= 3"))           # the grammar wants a template
        self.assertFalse(asm.holds("controls_state:7", s))
        self.assertTrue(asm.holds("factories:AAA >= 50", s))
        self.assertTrue(asm.holds({"all": ["date >= 1939.9.1", "at_war"]}, s))
        self.assertIsNone(asm.holds("is_in_faction_with:DDD", s))        # left to the executor
        self.assertIsNone(asm.holds({"any": ["is_in_faction_with:DDD", "controls_state:7"]}, s))


class Watch(unittest.TestCase):
    def test_a_war_that_should_not_exist_breaks_the_goal_once(self):
        mem = asm.fresh_memory()
        self.assertEqual(asm.watch(PLAN, snap("1939.9.10", wars=["BBB"]), mem), [])
        ev = asm.watch(PLAN, snap("1939.9.20", wars=["BBB", "CCC"]), mem)
        self.assertEqual([(e["kind"], e["detail"]["id"], e["detail"]["assumption"]) for e in ev],
                         [("assumption_broken", "g_take_bbb", "not_at_war:CCC")])
        self.assertEqual(asm.watch(PLAN, snap("1939.9.21", wars=["BBB", "CCC"]), mem), [])   # told once

    def test_a_front_collapse_breaks_the_operation_and_the_goal(self):
        mem = asm.fresh_memory()
        asm.watch(PLAN, snap("1939.9.10", wars=["BBB"]), mem)
        ev = asm.watch(PLAN, snap("1939.10.1", wars=[], controllers={"7": "BBB", "9": "BBB"}), mem)
        self.assertEqual(sorted(e["detail"]["id"] for e in ev), ["g_take_bbb", "op_bbb"])

    def test_a_goal_met_early_and_all_goals_met(self):
        mem = asm.fresh_memory()
        ev = asm.watch(PLAN, snap("1939.10.1", wars=["BBB"], controllers={"7": "AAA", "9": "AAA"}), mem)
        kinds = {e["kind"]: e["detail"] for e in ev}
        self.assertGreater(kinds["goal_met"]["early_days"], 200)
        self.assertIn("goals_met", kinds)


class NewGoalsRequest(unittest.TestCase):
    def test_broken_assumption_is_urgent_marks_the_row_and_asks_for_new_goals(self):
        work = tempfile.mkdtemp()
        with open(os.path.join(work, "plan.json"), "w") as f:
            json.dump(PLAN, f)
        mem = asm.fresh_memory()
        asm.watch(PLAN, snap("1939.9.10", wars=["BBB"]), mem)
        s = snap("1939.9.20", wars=["BBB", "CCC"])
        events = asm.watch(PLAN, s, mem)
        fired = tg.Triggers().evaluate(PLAN, s, {}, events)
        self.assertIn("assumption_broken", tg.urgent_kinds(fired))
        allowed, why, _ = budget.Budget().decide([t for t in fired if t["kind"] == "assumption_broken"], True)
        self.assertTrue(allowed and why.startswith("urgent"))
        u = update.Updater(work, store.PlanStore(work), ledger.Ledger(os.path.join(work, "planner", "l.jsonl")),
                           budget.Budget())
        entry = u.run(fired, s, hz.estimate(PLAN, s), {}, model=False)
        req = entry["request"]
        self.assertEqual(req["type"], "new_goals")
        self.assertEqual(req["deadline_game_hours"], 48)
        self.assertFalse(req["answered"])
        folder = os.path.join(work, "planner", entry["folder"])
        with open(os.path.join(folder, "packet.json")) as f:
            self.assertEqual(json.load(f)["request"]["type"], "new_goals")
        with open(os.path.join(folder, "prompt.md")) as f:
            self.assertIn("NEW-GOALS request", f.read())
        new, _ = store.PlanStore(work).read()
        self.assertIn("[assumption broken 1939.9.20: not_at_war:CCC]", new["goals"][0]["why"])

    def test_an_idle_slot_gets_the_re_plan_but_no_model_call_of_its_own(self):
        t = {"id": "slot_idle:focus", "kind": "slot_idle", "class": "detail", "why": "x", "evidence": {}}
        self.assertNotIn("slot_idle", tg.URGENT)
        self.assertEqual(tg.value([t]), 3)

    def test_a_failing_knowledge_source_is_left_out_with_its_reason(self):
        work = tempfile.mkdtemp()
        with open(os.path.join(work, "plan.json"), "w") as f:
            json.dump(PLAN, f)
        u = update.Updater(work, store.PlanStore(work), ledger.Ledger(os.path.join(work, "planner", "l.jsonl")),
                           budget.Budget())

        def boom(packet, s):
            raise IOError("no store")
        u.knowledge_sources = [("claims", lambda p, s: {"c1": "infantry width 10"}, 400), ("runs", boom, 400),
                               ("model", lambda p, s: "x" * 1000, 50)]
        s = snap("1939.9.20")
        entry = u.run([{"id": "schedule", "kind": "schedule", "class": "detail", "why": "x", "evidence": {}}],
                      s, {}, {}, model=False)
        with open(os.path.join(work, "planner", entry["folder"], "packet.json")) as f:
            k = json.load(f)["knowledge"]
        self.assertEqual(k["claims"], {"c1": "infantry width 10"})
        self.assertIn("no store", k["runs"]["unavailable"])
        self.assertIn("truncated", k["model"])


class KnowledgeDir(unittest.TestCase):
    """The knowledge parts load from HOI4_KNOWLEDGE_DIR; without it the packet still builds and says they are
    absent."""

    def run_once(self):
        work = tempfile.mkdtemp()
        with open(os.path.join(work, "plan.json"), "w") as f:
            json.dump(PLAN, f)
        u = update.Updater(work, store.PlanStore(work), ledger.Ledger(os.path.join(work, "planner", "l.jsonl")),
                           budget.Budget())
        entry = u.run([{"id": "schedule", "kind": "schedule", "class": "detail", "why": "x", "evidence": {}}],
                      snap("1939.9.20"), {}, {}, model=False)
        with open(os.path.join(work, "planner", entry["folder"], "packet.json")) as f:
            return json.load(f)["knowledge"]

    def test_without_the_directory_the_packet_says_the_knowledge_is_absent(self):
        old = os.environ.pop("HOI4_KNOWLEDGE_DIR", None)
        try:
            k = self.run_once()
        finally:
            if old is not None:
                os.environ["HOI4_KNOWLEDGE_DIR"] = old
        self.assertIn("HOI4_KNOWLEDGE_DIR is not set", k["absent"])

    def test_the_directory_s_sources_fill_the_packet(self):
        d = tempfile.mkdtemp()
        with open(os.path.join(d, "packet_sources.py"), "w") as f:
            f.write("def claims(packet, snap):\n    return [{'id': 'C-1', 'text': 'x', 'date': packet.get('date')}]\n"
                    "def boom(packet, snap):\n    raise ValueError('no store')\n"
                    "SOURCES = [('claims', claims, 400), ('past_runs', boom, 400)]\n")
        old = os.environ.get("HOI4_KNOWLEDGE_DIR")
        os.environ["HOI4_KNOWLEDGE_DIR"] = d
        try:
            k = self.run_once()
        finally:
            if old is None:
                os.environ.pop("HOI4_KNOWLEDGE_DIR")
            else:
                os.environ["HOI4_KNOWLEDGE_DIR"] = old
        self.assertEqual(k["claims"][0]["id"], "C-1")
        self.assertIn("no store", k["past_runs"]["unavailable"])


class FakeMap:
    """An invented map: AAA holds 1-2; BBB holds 3 (5 VP) next to 2; CCC holds 4 (20 VP) next to 1; DDD holds 5
    (50 VP), not on our border."""

    def state_neighbours(self):
        return {1: {4}, 2: {3}, 3: {2, 5}, 4: {1, 5}, 5: {3, 4}}

    def state_values(self):
        return {1: 10.0, 2: 5.0, 3: 5.0, 4: 20.0, 5: 50.0}

    def start_controllers(self):
        return {1: "AAA", 2: "AAA", 3: "BBB", 4: "CCC", 5: "DDD"}

    def costs(self):
        return None

    def focus_tree(self, keys):
        return {}


class GoalsMetOnDayOne(unittest.TestCase):
    """Goals met is an event: the next goals come from the live state, the run never stops or pauses for it."""

    def test_every_goal_met_on_day_one_gives_the_next_reachable_objective_at_once(self):
        plan = {"_meta": {"version": 1}, "goals": [{"id": "g_easy", "aim": "x", "done": "factories:AAA >= 10",
                                                    "why": "x"}],
                "war": {"enemies": []}, "focus_path": ["AAA_a"]}
        work = tempfile.mkdtemp()
        with open(os.path.join(work, "plan.json"), "w") as f:
            json.dump(plan, f)
        s = dict(snap("1936.1.1", wars=[]), controllers={})
        events = asm.watch(plan, s, asm.fresh_memory())
        self.assertIn("goals_met", [e["kind"] for e in events])
        fired = tg.Triggers().evaluate(plan, s, {}, events)
        self.assertIn("goals_met", [t["kind"] for t in fired])
        u = update.Updater(work, store.PlanStore(work), ledger.Ledger(os.path.join(work, "planner", "l.jsonl")),
                           budget.Budget(), facts=FakeMap())
        entry = u.run(fired, s, {}, {}, model=False)
        self.assertEqual(entry["request"]["type"], "new_goals")
        new, _ = store.PlanStore(work).read()
        nxt = [g for g in new["goals"] if g["id"].startswith("g_next_")]
        self.assertEqual([g["done"] for g in nxt], ["capitulated:CCC"])      # most VP on our border, not DDD
        self.assertIn("CCC", new["war"]["enemies"])
        dip = [r for r in new["diplomacy"] if r["target"] == "CCC"][0]
        self.assertEqual(dip["when"], "date >= 1936.1.1")
        self.assertTrue(any(g["id"].startswith("g_buildup_") for g in new["goals"]))   # the country kept sound

    def test_a_forbidden_or_current_enemy_is_not_the_next_objective(self):
        from hoi4_live.planner import adapt
        s = dict(snap("1936.1.1", wars=["CCC"]), controllers={})
        self.assertEqual(adapt.next_objective(s, FakeMap(), exclude={"CCC"})["tag"], "BBB")
        plan = {"constraints": {"directive.d1": {"value": {"forbid": ["declare_war:CCC"]}, "source": "roleplay",
                                                 "why": "x"}}}
        self.assertEqual(adapt._forbidden(plan), {"CCC"})


if __name__ == "__main__":
    unittest.main()
