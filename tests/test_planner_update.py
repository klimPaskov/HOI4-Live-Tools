"""One rolling-plan update: menus and default picks, the gates, the proposers and the atomic apply."""

import json
import os
import sys
import tempfile
import unittest

from hoi4_live.planner import budget, gates, ledger, menus, store, update
from hoi4_live.planner import horizon as hz
from hoi4_live.planner.state import day_of

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
DAY = day_of("1936.11.01")

PLAN = {
    "_meta": {"version": 1},
    "research_path": [{"year": 1936, "techs": ["basic_machine_tools", "radio"]}],
    "focus_path": ["F_a"], "focus_fallback": [],
    "politics_auto": {"threshold": 0, "order": [{"category": "government", "slot": 3, "ideas": ["X"], "cost": 150}]},
    "production": [{"equipment": "infantry_equipment_1", "factories": 10}],
    "production_priority": ["infantry_equipment"],
    "construction": [{"building": "arms_factory", "states": [161, 157], "count": 2}],
    "war": {"enemies": ["ETH"], "axes": [[842]]},
    "goal": {"summary": "ETH capitulates"},
    "vp_targets": [{"state": 842, "province": 1}],
    "checkpoints": [],
}


def snap(**kw):
    s = {"day": DAY, "date": "1936.11.01", "player": "ITA", "slots": 4,
         "researching": ["radio", None, None, None], "research_done": ["basic_machine_tools"],
         "available_techs": {"concentrated_industry": 1937, "construction2": 1937, "improved_machine_tools": 1937,
                             "early_destroyer": 1922, "cas1": 1936, "tech_engineers": 1936, "gwtank": 1918,
                             "infantry_weapons1": 1936, "far_future": 1940},
         "focuses_done": ["F_a"], "focus": None, "focus_states": {"F_b": "available", "F_c": "unavailable"},
         "pp": 145.0, "pp_gain": 1.5, "civ_idle": 11, "wars": ["ETH"], "controllers": {"842": "ITA"},
         "signals": {"political_power_idle": DAY - 2, "civilian_factories_idle": DAY},
         "shortages": {"artillery_equipment": {"day": DAY - 1, "days_of_cover": 0.0}}, "fill_low": {},
         "lines": {"infantry_equipment_1": 10},
         "vp": {"842": {"owner": "ETH", "provinces": [{"province": 1, "vp": 4, "controller": "ITA"}]},
                "271": {"owner": "ETH", "name": "Shewa", "provinces": [{"province": 2, "vp": 5, "controller": "ETH"}]},
                "835": {"owner": "ETH", "name": "Hararghe", "provinces": [{"province": 3, "vp": 6, "controller": "ETH"}]}}}
    s.update(kw)
    return s


def low_triggers(*domains):
    return [{"id": "horizon_low:%s" % d, "kind": "horizon_low", "domain": d, "class": "detail", "why": "x",
             "evidence": {}} for d in domains]


class MenuTests(unittest.TestCase):
    def test_research_menu_in_time_industry_first_no_naval_no_far_future(self):
        m = menus.research(PLAN, snap(), None, None, 120)
        keys = [o["key"] for o in m["options"]]
        self.assertTrue(keys)
        self.assertNotIn("early_destroyer", keys)            # no naval work in the plan
        self.assertNotIn("cas1", keys)                       # no air work in the plan
        self.assertNotIn("far_future", keys)                 # four years ahead
        in_time = [o["key"] for o in m["options"] if o["in_time"]]
        self.assertEqual(in_time[0], "infantry_weapons1")    # 1936 before 1937; land support before the rest
        self.assertEqual(m["default"]["ops"][0]["key"], "research_path")

    def test_focus_menu_from_live_availability(self):
        m = menus.focus(PLAN, snap(), None, None, 90)
        self.assertEqual([o["key"] for o in m["options"]], ["F_b"])
        self.assertEqual(m["default"]["ops"][0]["items"], ["F_b"])

    def test_politics_production_construction_army(self):
        h = hz.estimate(PLAN, snap())
        p = menus.politics(PLAN, snap(), None, None)
        order = p["default"]["ops"][0]["value"]
        self.assertEqual(order[0]["ideas"], ["X"])           # the plan's own entries stay first
        self.assertNotIn(("government", 3), [(e["category"], e["slot"]) for e in order[1:]])
        pr = menus.production(PLAN, snap(), None, None, h["production"])
        ops = pr["default"]["ops"]
        # a new line, added from today (the executor fills it from idle factories once)
        self.assertEqual(ops[0]["item"]["equipment"], "artillery_equipment_1")
        self.assertEqual(ops[0]["item"]["from"], "1936.11.01")
        self.assertEqual(ops[1]["value"][0], "artillery_equipment")
        c = menus.construction(PLAN, snap(), None, None)
        self.assertEqual(c["default"]["ops"], [{"op": "set", "key": "construction_fallback_any_own_state",
                                                "value": True}])        # the same item is already planned
        peace = menus.construction(PLAN, snap(wars=[]), None, None)
        self.assertEqual(peace["default"]["ops"][0]["items"][0]["building"], "industrial_complex")
        a = menus.army(PLAN, snap(), None, None)
        self.assertIn("held 4 of the 12 needed", a["progress"])
        self.assertEqual([i["state"] for i in a["default"]["ops"][0]["items"]], [835, 271])

    def test_the_target_set_is_re_evaluated_from_the_live_table(self):
        def prov(vp, ctl):
            return [{"province": 1, "vp": vp, "controller": ctl}]
        table = {"1": {"owner": "ETH", "name": "Near", "provinces": prov(5, "ETH"), "center": [10, 0]},
                 "2": {"owner": "ETH", "name": "Far", "provinces": prov(6, "ETH"), "center": [400, 0]},
                 "3": {"owner": "ETH", "name": "Listed", "provinces": prov(8, "ETH"), "center": [200, 0]},
                 "4": {"owner": "ETH", "name": "Taken", "provinces": prov(4, "ITA"), "center": [5, 0]}}
        live = snap(vp=table, centers={"1": [10, 0], "2": [400, 0], "3": [200, 0], "4": [5, 0], "9": [0, 0]},
                    controllers={"9": "ITA", "4": "ITA"})
        plan = dict(PLAN, vp_targets=[{"state": 3}, {"state": 4}],
                    goal={"capitulation": {"enemy": "ETH", "vp_needed": 17}})
        a = menus.army(plan, live, None, None)
        self.assertIn("held 4 of the 17 needed (the plan's capitulation aim)", a["progress"])
        # 4 held + 8 listed = 12; the near state (5) closes the gap before the more valuable far one
        self.assertEqual([i["state"] for i in a["default"]["ops"][0]["items"]], [1])
        # the aim drops (enemy war support fell): the listed target alone is enough, nothing is added
        plan["goal"] = {"capitulation": {"enemy": "ETH", "vp_needed": 9}}
        a = menus.army(plan, live, None, None)
        self.assertIsNone(a["default"])
        self.assertNotIn("not_needed_now", a)
        plan["goal"] = {"capitulation": {"enemy": "ETH", "vp_needed": 4}}
        self.assertEqual(menus.army(plan, live, None, None)["not_needed_now"], [3])


class GateTests(unittest.TestCase):
    def test_invariants(self):
        cand = json.loads(json.dumps(PLAN))
        cand["war"]["axes"] = [[841]]
        self.assertTrue(gates.invariants(PLAN, cand, {"ops": []}, snap()))
        cand = json.loads(json.dumps(PLAN))
        cand["research_path"].append({"techs": ["gwtank"]})
        self.assertIn("researched techs listed again",
                      " ".join(gates.invariants(PLAN, cand, {"ops": []}, snap(research_done=["gwtank"]))))
        plan = dict(PLAN, construction_plan=[{"id": "c1"}])
        cand = dict(PLAN, construction_plan=[])
        self.assertIn("lost item ids", " ".join(gates.invariants(plan, cand, {"ops": []}, snap())))

    def test_tool_gates_ratchet(self):
        outputs = {}

        def runner(argv):
            path = argv[3]
            with open(path) as f:
                plan = json.load(f)
            bad = len(plan.get("production") or []) < 2
            if "validate_plan.py" in argv[2]:
                return 0, "checked; 1 error(s), 0 warning(s)"
            outputs.setdefault("n", 0)
            outputs["n"] += 1
            findings = [{"severity": "error", "rule": "production.balance"}] if bad else []
            return 0, json.dumps({"findings": findings})
        tools = gates.ToolGates("/nowhere", runner=runner)
        cand = dict(PLAN, production=PLAN["production"] + [{"equipment": "artillery_equipment_1", "factories": 3}])
        ok = gates.run(PLAN, cand, {"ops": [{"op": "add", "key": "production", "item": {}}]}, snap(), [], {},
                       hz.Costs(), tools=tools, incumbent_key="k")
        self.assertTrue(ok["ok"], ok)
        worse = gates.run(cand, PLAN, {"ops": []}, snap(), [], {}, hz.Costs(), tools=tools)
        self.assertFalse(worse["ok"])
        self.assertEqual(worse["steps"][-1]["gate"], "lint")

    def test_start_pool_rules_do_not_hold_a_line_added_from_today(self):
        def runner(argv):
            with open(argv[3]) as f:
                plan = json.load(f)
            if "validate_plan.py" in argv[2]:
                return 0, "0 error(s)"
            over = len(plan["production"]) > 1
            return 0, json.dumps({"findings": [{"severity": "error", "rule": "production.factories"}] if over else []})
        tools = gates.ToolGates("/nowhere", runner=runner)
        item = {"equipment": "artillery_equipment_1", "factories": 3, "from": "1936.11.01"}
        cand = dict(PLAN, production=PLAN["production"] + [item])
        patch = {"ops": [{"op": "add", "key": "production", "item": item}]}
        self.assertTrue(gates.run(PLAN, cand, patch, snap(), [], {}, hz.Costs(), tools=tools)["ok"])
        early = dict(item, **{"from": "1936.01.01"})
        cand = dict(PLAN, production=PLAN["production"] + [early])
        patch = {"ops": [{"op": "add", "key": "production", "item": early}]}
        self.assertFalse(gates.run(PLAN, cand, patch, snap(), [], {}, hz.Costs(), tools=tools)["ok"])

    def test_the_tools_check_a_plan_without_the_store_bookkeeping(self):
        seen = []

        def runner(argv):
            with open(argv[3]) as f:
                seen.append(json.load(f)["_meta"])
            return 0, "0 error(s)" if "validate_plan.py" in argv[2] else json.dumps({"findings": []})
        tools = gates.ToolGates("/nowhere", runner=runner)
        stored = dict(PLAN, _meta={"version": 4, "parent": 3, "updated": 1.0, "proposer": "default",
                                   "update_summary": "x", "trigger": "t", "gates": "full", "source": "strategist"})
        tools.counts(stored)
        self.assertEqual(seen[0], {"version": 1, "source": "strategist"})
        n = len(seen)
        tools.counts(dict(stored, _meta={"version": 5, "source": "strategist"}))   # the same plan: cached
        self.assertEqual(len(seen), n)


class FakeModel:
    name = "model"

    def __init__(self, patch_obj):
        self.patch = patch_obj
        self.calls = 0

    def propose(self, folder, escalated):
        self.calls += 1
        self.assertions = os.path.exists(os.path.join(folder, "packet.json"))
        return {"patch": self.patch, "seconds": 12.0, "tokens": 5000, "role": "planner", "model": "m"}


class UpdaterTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.run_dir = self.tmp.name
        with open(os.path.join(self.run_dir, "plan.json"), "w") as f:
            json.dump(PLAN, f)

    def tearDown(self):
        self.tmp.cleanup()

    def updater(self, proposer=None):
        return update.Updater(self.run_dir, store.PlanStore(self.run_dir),
                              ledger.Ledger(os.path.join(self.run_dir, "planner", "ledger.jsonl")),
                              budget.Budget(), proposer=proposer)

    def test_default_pick_fills_every_low_queue_and_is_versioned(self):
        s = snap()
        h = hz.estimate(PLAN, s)
        trig = low_triggers("research", "focus", "politics", "production", "construction")
        entry = self.updater().run(trig, s, h)
        self.assertEqual(entry["applied"], "default", entry)
        self.assertEqual(entry["version"], 2)
        plan, _ = store.PlanStore(self.run_dir).read()
        after = hz.estimate(plan, s)
        self.assertFalse(after["research"]["low"], after["research"])
        self.assertIn("F_b", plan["focus_path"])
        self.assertTrue(any(e.get("equipment") == "artillery_equipment_1" for e in plan["production"]))
        self.assertTrue(os.path.exists(os.path.join(self.run_dir, "plans", "plan.v1.json")))
        with open(os.path.join(self.run_dir, "planner", "journal.jsonl")) as f:
            self.assertEqual(json.loads(f.readline())["version"], 2)

    def test_the_owners_principles_reach_the_packet_and_the_journal(self):
        # J2c (10 Dec 2026): 20 admitted principles in the lookback digest, 0 in 26 packets and 0 planner rows
        learned = os.path.join(self.run_dir, "learned")
        os.makedirs(learned)
        rows = [{"id": "P%02d" % i, "principle": "an invented rule %d" % i, "why": "an invented cause",
                 "domain": d, "source": "note_%d" % i, "since": "2026-12-01"}
                for i, d in enumerate(["air", "research", "economy", "land"])]
        with open(os.path.join(learned, "principles.jsonl"), "w") as f:
            f.write("\n".join(json.dumps(r) for r in rows) + "\n")
        old = os.environ.get("HOI4_LIVE_LEARNED")
        os.environ["HOI4_LIVE_LEARNED"] = learned
        try:
            s = snap()
            entry = self.updater().run(low_triggers("research"), s, hz.estimate(PLAN, s))
        finally:
            if old is None:
                os.environ.pop("HOI4_LIVE_LEARNED", None)
            else:
                os.environ["HOI4_LIVE_LEARNED"] = old
        with open(os.path.join(self.run_dir, "planner", "update-1", "packet.json")) as f:
            packet = json.load(f)
        self.assertEqual([p["id"] for p in packet["principles"]][0], "P01")  # the packet's domain first
        self.assertEqual(len(packet["principles"]), 4)
        self.assertEqual(sorted(entry["principles"]), ["P00", "P01", "P02", "P03"])

    def test_one_failing_domain_does_not_hold_back_the_others(self):
        def runner(argv):
            with open(argv[3]) as f:
                plan = json.load(f)
            if "validate_plan.py" in argv[2]:
                return 0, "0 error(s)"
            bad = any(p.get("ideas") is None for p in plan["politics_auto"]["order"])
            return 0, json.dumps({"findings": [{"severity": "error", "rule": "politics.budget"}] if bad else []})
        s = snap()
        h = hz.estimate(PLAN, s)
        u = self.updater()
        u.tools = gates.ToolGates("/nowhere", runner=runner)
        entry = u.run(low_triggers("research", "politics", "production"), s, h)
        self.assertEqual(entry["applied"], "default", entry)
        self.assertEqual(entry["proposals"][-1]["dropped"], ["politics"])
        plan, _ = store.PlanStore(self.run_dir).read()
        self.assertTrue(any(e.get("equipment") == "artillery_equipment_1" for e in plan["production"]))
        self.assertEqual(len(plan["politics_auto"]["order"]), 1)
        # the failing pick is withheld for a while; the menu still lists it for a model or the player's agent
        m = menus.build(plan, s, hz.estimate(plan, s), low_triggers("politics"), None, u.ledger)
        self.assertIsNone(m["politics"]["default"])
        self.assertIn("failed the gates", m["politics"]["default_withheld"])

    def test_model_patch_wins_when_it_passes_and_default_when_it_does_not(self):
        s = snap()
        h = hz.estimate(PLAN, s)
        # the computed default goes in first (F4: nothing waits for the model), the model's answer on top
        good = {"summary": "focus F_d", "ops": [{"op": "extend", "key": "focus_path", "items": ["F_d"]}]}
        model = FakeModel(good)
        entry = self.updater(model).run(low_triggers("focus"), s, h)
        self.assertEqual((entry["applied"], model.calls), ("model", 1))
        self.assertEqual(entry["applied_by"], ["default", "model"])
        self.assertIn("default_s", entry["latency"])
        self.assertIn("model_s", entry["latency"])
        bad = {"summary": "axes", "ops": [{"op": "set", "key": "war.axes", "value": [[1]]}]}
        with open(os.path.join(self.run_dir, "plan.json"), "w") as f:
            json.dump(PLAN, f)
        entry = self.updater(FakeModel(bad)).run(low_triggers("focus"), s, h)
        self.assertEqual(entry["applied"], "default")
        self.assertTrue(entry["proposals"][-1]["result"].startswith("refused"), entry["proposals"])

    def test_budget_ceiling_skips_the_model(self):
        s = snap()
        u = self.updater(FakeModel({"ops": []}))
        u.budget = budget.Budget(max_calls=0)
        entry = u.run(low_triggers("focus"), s, hz.estimate(PLAN, s))
        self.assertTrue(entry["proposals"][-1]["result"].startswith("skipped"))
        self.assertIn("value 4", entry["proposals"][-1]["result"])
        self.assertEqual(entry["applied"], "default")
        # the skipped triggers go with the next update, and an urgent one is never skipped
        self.assertEqual([t["id"] for t in u.deferred], ["horizon_low:focus"])
        urgent = [{"id": "regime_changed:x", "kind": "regime_changed", "class": "strategy", "why": "x",
                   "evidence": {}}]
        entry = u.run(urgent, s, hz.estimate(PLAN, s))
        self.assertEqual(entry["carried"], ["horizon_low:focus"])
        self.assertTrue(entry["budget"]["decision"].startswith("urgent"))

    def test_agent_answer(self):
        s = snap()
        answer = {"summary": "agent", "ops": [{"op": "extend", "key": "focus_path", "items": ["F_b"]}]}

        def notify(folder):
            with open(os.path.join(folder, "patch.json"), "w") as f:
                json.dump(answer, f)
        entry = self.updater(update.AgentProposer(notify, timeout=5, sleep=lambda s: None)).run(
            low_triggers("focus"), s, hz.estimate(PLAN, s))
        self.assertEqual(entry["applied"], "agent")


    def test_a_timed_out_call_is_retried_on_a_trimmed_packet(self):
        s = snap()

        class Slow:
            name = "model"
            answers = [{"patch": None, "exit": 124, "note": "timed out", "seconds": 150.0},
                       {"patch": None, "exit": 124, "note": "timed out", "seconds": 150.0},
                       {"patch": {"summary": "x", "ops": []}, "seconds": 20.0, "tokens": 1, "role": "planner"}]

            def propose(self, folder, escalated):
                return self.answers.pop(0)
        u = self.updater(Slow())
        e1 = u.run(low_triggers("focus"), s, hz.estimate(PLAN, s))
        self.assertEqual(e1["packet"]["trim"], 0)
        e2 = u.run(low_triggers("focus"), s, hz.estimate(PLAN, s))
        self.assertEqual(e2["packet"]["trim"], 1)
        with open(os.path.join(self.run_dir, "planner", e2["folder"], "packet.json")) as f:
            self.assertEqual(json.load(f)["trimmed"]["level"], 1)
        e3 = u.run(low_triggers("focus"), s, hz.estimate(PLAN, s))
        self.assertEqual(e3["packet"]["trim"], 2)
        self.assertEqual(u.trim_level, 0)                                  # the answer ends the trim


class ModelProposerTests(unittest.TestCase):
    def test_runs_the_launcher_with_the_planner_role_and_reads_tokens(self):
        seen = {}
        with tempfile.TemporaryDirectory() as d:
            def runner(argv, timeout):
                seen["argv"] = argv
                with open(os.path.join(d, "agents-manifest.json"), "w") as f:
                    json.dump({"roles": {"planner": {"resolved_model": "m", "usage": {"inputTokens": 10,
                                                                                    "outputTokens": 5}}}}, f)
                with open(os.path.join(d, "patch.json"), "w") as f:
                    json.dump({"ops": []}, f)
                return 0
            got = update.ModelProposer(os.path.join(ROOT, "scripts"), runner=runner).propose(d, False)
        self.assertIn("planner", seen["argv"])
        self.assertEqual((got["tokens"], got["model"]), (15, "m"))

    def test_claude_adapter_reports_usage(self):
        sys.path.insert(0, os.path.join(ROOT, "scripts"))
        from strategist.adapters.claude_code import ClaudeCode
        out = ClaudeCode({}).parse_output(json.dumps({"modelUsage": {"m": {"inputTokens": 3, "outputTokens": 4}},
                                                      "duration_ms": 900}), None)
        self.assertEqual(out["usage"]["outputTokens"], 4)
        self.assertEqual(out["duration_ms"], 900)


if __name__ == "__main__":
    unittest.main()
