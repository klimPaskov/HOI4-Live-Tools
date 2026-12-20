"""Strategic direction that takes effect (campaign c10b-9de596bb, 43 directives): one standing directive per kind and
target, a refusal never takes a neighbour down, a repair answer's directives count, a transient refusal is never a
loss, retired directives leave the plan, and the packet names the approved rows and each standing directive's fate.
Invented tags and states."""

import json
import os
import tempfile
import unittest

from hoi4_live.planner import budget, ledger, store, strategic as sg, update
from hoi4_live.planner import horizon as hz

SNAP = {"day": 700000, "date": "1940.1.1", "capitulated": []}
PLAN = {"_meta": {"version": 1}, "focus_path": [], "focus_fallback": [], "war": {"enemies": ["AAA"]},
        "goal": {"summary": "win"}, "checkpoints": [], "production": [], "politics": [],
        "operations": [{"id": "op_a", "war": "AAA"}]}


def hold(tag, why="x"):
    return {"kind": "posture", "posture": "hold", "enemy": tag, "why": why}


def attack(tag, why="x"):
    return {"kind": "posture", "posture": "attack", "enemy": tag, "why": why}


def apply(plan, ops):
    plan = json.loads(json.dumps(plan))
    for o in ops:
        sg._put(plan, o["key"], o["value"])
    return plan


class Identity(unittest.TestCase):
    def test_a_new_directive_on_the_same_kind_and_target_replaces_the_standing_one(self):
        ops, acks = sg.translate(PLAN, [hold("AAA")], SNAP, update=4)
        plan = apply(PLAN, ops)
        ops, acks = sg.translate(plan, [attack("AAA")], SNAP, update=22)
        plan = apply(plan, ops)
        st = sg.standing(plan)
        self.assertEqual([(d["id"], d["posture"], d["update"]) for d in st], [("posture:AAA", "attack", 22)])
        self.assertEqual(acks[0]["replaces"]["posture"], "hold")

    def test_two_directives_of_one_answer_on_one_target_keep_the_later(self):
        ops, acks = sg.translate(PLAN, [hold("AAA"), attack("AAA"), hold("BBB")], SNAP)
        self.assertEqual([a["status"] for a in acks][:1], ["superseded"])
        st = sg.standing(apply(PLAN, ops))
        self.assertEqual(sorted((d["id"], d["posture"]) for d in st), [("posture:AAA", "attack"), ("posture:BBB", "hold")])

    def test_an_unchanged_repeat_is_no_effect_and_keeps_its_stamp(self):
        plan = apply(PLAN, sg.translate(PLAN, [hold("AAA")], SNAP, update=4)[0])
        ops, acks = sg.translate(plan, [hold("AAA", why="other words")], SNAP, update=9)
        self.assertEqual(acks[0]["status"], "no_effect")
        self.assertIn("already standing as posture:AAA since update 4", acks[0]["why"])
        self.assertEqual(sg.standing(apply(plan, ops))[0]["update"], 4)

    def test_a_plan_written_with_positional_ids_reads_one_per_target_and_retires_the_rest(self):
        plan = dict(PLAN, strategy={"directives": [dict(hold("AAA"), id="posture_0"),
                                                   dict(attack("AAA"), id="posture_1")]})
        st = sg.standing(plan)
        self.assertEqual([(d["id"], d["label"], d["posture"]) for d in st], [("posture:AAA", "posture_1", "attack")])
        ops, acks = sg.retire(plan, SNAP)
        self.assertEqual([(a["label"], a["status"]) for a in acks], [("posture_0", "retired")])
        self.assertEqual(len(ops[0]["value"]), 1)
        # a withdraw by the old id still finds it
        _, acks = sg.translate(plan, [{"kind": "withdraw", "target": "posture_1", "why": "x"}], SNAP)
        self.assertEqual(acks[0]["status"], "withdrawn")

    def test_a_directive_on_a_capitulated_enemy_retires(self):
        plan = apply(PLAN, sg.translate(PLAN, [attack("AAA"), attack("BBB")], SNAP)[0])
        ops, acks = sg.retire(plan, dict(SNAP, capitulated=["AAA"]))
        self.assertEqual([(a["id"], a["why"]) for a in acks], [("posture:AAA", "ended: AAA capitulated")])
        self.assertEqual([d["id"] for d in ops[0]["value"]], ["posture:BBB"])


class Refusals(unittest.TestCase):
    def test_a_refused_directive_neither_rides_in_nor_takes_its_neighbour_down(self):
        plan = apply(PLAN, sg.translate(PLAN, [hold("AAA")], SNAP)[0])
        dirs = [attack("AAA"), {"kind": "concentration", "target": "BBB", "why": "x"}]
        ops, acks = sg.translate(plan, dirs, SNAP)
        i = next(i for i, o in enumerate(ops) if o["directive"] == "posture:AAA")
        results = [{"i": k, "ok": k != i, "why": "approved plan row changed" if k == i else ""} for k in range(len(ops))]
        sg.finish(acks, results, ops, plan)
        self.assertEqual([a["status"] for a in acks], ["refused", "applied"])
        last = [o for k, o in enumerate(ops) if results[k]["ok"] and o["key"] == "strategy.directives"][-1]
        got = {d["id"]: d.get("posture") for d in last["value"]}
        self.assertEqual(got, {"posture:AAA": "hold", "concentration:BBB": None})

    def test_a_missing_why_asks_for_it_and_refuses_nothing(self):
        ops, acks = sg.translate(PLAN, [{"kind": "concentration", "target": "AAA"}], SNAP)
        self.assertEqual(acks[0]["status"], "applied")
        self.assertIn("say why", acks[0]["ask"])

    def test_a_bad_condition_drops_the_field_and_the_rest_applies(self):
        d = {"kind": "operation", "enemy": "AAA", "shape": "broad", "stop": "enemy_capitulated:AAA", "why": "x"}
        ops, acks = sg.translate(PLAN, [d], SNAP)
        self.assertEqual(acks[0]["status"], "applied")
        self.assertTrue(acks[0]["dropped"][0].startswith("stop dropped"), acks[0])
        self.assertNotIn("stop", sg.standing(apply(PLAN, ops))[0])

    def test_an_unknown_atom_names_the_one_to_write(self):
        e = sg._nearest_atom("stop: 'enemy_capitulated:AAA': unknown atom enemy_capitulated (atoms: at_war, capitulated, date)")
        self.assertTrue(e.startswith("unknown atom enemy_capitulated: write capitulated instead"), e)


class Model:
    name = "model"

    def __init__(self, answers):
        self.answers = list(answers)

    def propose(self, folder, escalated):
        return {"patch": self.answers.pop(0) if self.answers else None, "seconds": 1.0, "tokens": 10,
                "role": "planner", "model": "m"}


TRIG = [{"id": "schedule", "kind": "schedule", "class": "detail", "why": "x", "evidence": {}}]


class Updates(unittest.TestCase):
    def setUp(self):
        self.d = tempfile.mkdtemp()
        with open(os.path.join(self.d, "plan.json"), "w") as f:
            json.dump(PLAN, f)

    def run_update(self, answers):
        u = update.Updater(self.d, store.PlanStore(self.d), ledger.Ledger(os.path.join(self.d, "planner", "l.jsonl")),
                           budget.Budget(), proposer=Model(answers))
        return u, u.run(TRIG, SNAP, hz.estimate(PLAN, SNAP))

    def test_the_directives_of_a_repair_answer_are_applied_like_the_first(self):
        first = {"summary": "s", "reason": "r", "ops": [{"op": "frobnicate", "key": "production"}]}
        fix = {"summary": "fix", "ops": [], "directives": [attack("AAA")]}
        _, entry = self.run_update([first, fix])
        plan, _ = store.PlanStore(self.d).read()
        self.assertEqual([d["id"] for d in sg.standing(plan)], ["posture:AAA"])
        rec = [p for p in entry["proposals"] if p.get("proposer") == "model"][-1]
        self.assertIn("posture:AAA", [a["id"] for a in rec.get("directives") or []])

    def test_a_directive_that_lost_every_race_goes_to_the_next_update(self):
        sg.write_deferred(self.d, [attack("AAA")], 3, "the plan changed under the update 3 times in a row")
        self.run_update([])
        plan, _ = store.PlanStore(self.d).read()
        self.assertEqual([d["id"] for d in sg.standing(plan)], ["posture:AAA"])
        self.assertEqual(sg.take_deferred(self.d), [])

    def test_the_packet_names_the_fixed_rows_and_each_standing_directives_fate(self):
        from hoi4_live.planner import adapt as ad
        plan = ad.with_approved(apply(PLAN, sg.translate(PLAN, [attack("AAA")], SNAP, update=5)[0]))
        sg.record_acks(self.d, [{"id": "posture:AAA", "kind": "posture", "status": "overruled", "why": "odds 0.4",
                                 "alternative": {"chosen": "hold"}, "day": 1}], 5, 1)
        v = sg.view(self.d, plan)
        self.assertIn("operations:op_a", v["fixed"]["rows"])
        self.assertEqual(v["standing"][0]["fate"]["status"], "overruled")
        self.assertEqual(v["standing"][0]["fate"]["alternative"], {"chosen": "hold"})

    def test_the_war_signals_reach_the_packet(self):
        snap = dict(SNAP, series_signals=[
            {"id": "army.idle_at_war", "value": 110, "suggests": "assign_idle_divisions_to_fronts", "basis": {}},
            {"id": "war.own_surrender", "value": 0.0, "suggests": "hold"}, {"id": "convoys.margin", "value": 3}])
        self.assertEqual([r["id"] for r in sg.war_signals(snap)], ["army.idle_at_war", "war.own_surrender"])


class Tiers(unittest.TestCase):
    """Models by role (owner 15-16 Dec): the strategist on the stronger tier, the planner alternating in a test
    campaign and on the faster tier on stream (9de596bb: 20 of 20 calls on one tier)."""

    def test_the_strategist_role_resolves_to_the_strong_tier(self):
        from hoi4_live import config as cfg
        roles = cfg.load_agents(env={})["roles"]
        tiers = cfg.load_agents(env={})["provider_config"]["tiers"]
        self.assertEqual(roles["strategist"]["model"], tiers["strong"])
        self.assertEqual(cfg.load_agents(env={"HOI4_LIVE_AGENT_PLANNER_TIER": "strong"})["roles"]["planner"]["model"],
                         tiers["strong"])

    def test_the_planner_alternates_in_a_test_campaign_and_keeps_its_tier_on_stream(self):
        seen = []
        p = update.ModelProposer("/tools", runner=lambda a, t: seen.append(a) or 0)
        got = [p.tier_for(False, False) for _ in range(3)] + [p.tier_for(False, True), p.tier_for(True, False)]
        self.assertEqual(got, ["strong", "fast", "strong", None, None])
        p._claude("/nonexistent/update-1", False, tier="strong")
        self.assertEqual(seen[0][seen[0].index("--tier") + 1], "strong")


if __name__ == "__main__":
    unittest.main()
