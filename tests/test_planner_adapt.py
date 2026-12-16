"""The plan adapts (owner, 11 Dec: "the whole point is to make everything adaptable"): keys the game refuses are
re-planned from what it offers now, dates move with the state and keep their researched expectation, and a defeated
country's goal becomes recovery. Invented country, keys and dates (tests/fixtures/planner_adapt); the real-data
scenario of stream 2 is kept outside the repository."""

import json
import os
import shutil
import tempfile
import unittest

from hoi4_live.planner import adapt, budget, gates, keys, ledger, store, update
from hoi4_live.planner import horizon as hz
from hoi4_live.planner import triggers as tg
from hoi4_live.planner.state import StateBuilder, day_of

FIX = os.path.join(os.path.dirname(os.path.abspath(__file__)), "fixtures", "planner_adapt")


def load(name):
    with open(os.path.join(FIX, name)) as f:
        return json.load(f)


class RegimeChange(unittest.TestCase):
    """A capitulation and a new government at peace: the scenario of stream 2, 1941.09.21, in invented names."""

    def setUp(self):
        self.work = tempfile.mkdtemp()
        for n in ("plan.json", "plan_state.json"):
            shutil.copy(os.path.join(FIX, n), os.path.join(self.work, n))
        self.plan, self.pstate, snaps = load("plan.json"), load("plan_state.json"), load("snapshots.json")
        s = StateBuilder()
        s.focuses_done = {"AAA_start", "AAA_army_reform"}
        s.feed("hoi4_state_snapshot", snaps["before"])
        s.take_events()
        s.feed("hoi4_state_snapshot", snaps["after"])
        self.events = s.take_events()
        self.snap = s.snapshot()

    def run_update(self, offers):
        refused = keys.refused(self.plan, self.pstate, done=update.done_set(self.snap, self.pstate))
        events = self.events + [{"kind": "plan_key_refused", "day": self.snap["day"], "detail": k} for k in refused]
        fired = tg.Triggers().evaluate(self.plan, self.snap, hz.estimate(self.plan, self.snap), events)
        u = update.Updater(self.work, store.PlanStore(self.work),
                           ledger.Ledger(os.path.join(self.work, "planner", "ledger.jsonl")), budget.Budget())
        if offers:
            u.offers = dict(offers, read_at=self.snap["date"])
        entry = u.run(fired, self.snap, hz.estimate(self.plan, self.snap), self.pstate, model=False)
        new, _ = store.PlanStore(self.work).read()
        return fired, entry, new

    def test_the_plan_comes_out_on_what_the_game_offers(self):
        offers = load("offers.json")
        fired, entry, new = self.run_update(offers)
        self.assertIn("regime_changed", tg.urgent_kinds(fired))
        self.assertIn("key_refused", tg.urgent_kinds(fired))
        self.assertTrue(entry["adapt"]["defeated"])
        done = update.done_set(self.snap, self.pstate)
        self.assertEqual(keys.refused(new, self.pstate, done=done), [])        # no refused key drives a slot
        open_keys = [k for k in new["focus_path"] if k not in done]
        self.assertEqual(open_keys[:3], offers["focus"])                       # the offered focuses first
        self.assertNotIn("AAA_iron_path", new["focus_path"])
        self.assertNotIn("AAA_iron_path", new["focus_deadlines"])
        eqs = [r["equipment"] for r in new["production"]]
        self.assertNotIn("heavy_tank_chassis_1", eqs)                          # no producible design: out
        self.assertIn("rifle_equipment_1", eqs)                                # its family is offered: kept
        self.assertEqual(new["research_path"][0]["techs"], ["tech_gun2", "tech_jet_x"])
        self.assertNotIn("ideas", new["politics_auto"]["order"][0])            # the refused adviser is out
        self.assertIn("AAA_reconstruction", [r["decision"] for r in new.get("decision_rules") or []])
        goals = [g for g in new["goals"] if g["id"].startswith("g_recover")]
        self.assertEqual(len(goals), 3)
        self.assertIn("factories:AAA >= 58", [g["done"] for g in goals])      # 46 factories now, +25%
        self.assertTrue(all(g["by"] == "1942.05.10" for g in goals))
        rec = [p for p in entry["proposals"] if p["proposer"] == "adapt"][0]
        self.assertTrue(rec["result"].startswith("applied"), rec)
        self.assertIn("adapt_s", entry["latency"])

    def test_without_offers_the_refusals_alone_clear_the_plan(self):
        fired, entry, new = self.run_update(None)
        done = update.done_set(self.snap, self.pstate)
        self.assertEqual(keys.refused(new, self.pstate, done=done), [])
        self.assertNotIn("heavy_tank_chassis_1", [r["equipment"] for r in new["production"]])

    def test_a_model_op_naming_a_key_the_game_does_not_offer_is_refused_per_op(self):
        offers = dict(load("offers.json"), read_at=self.snap["date"])
        patch = {"summary": "x", "ops": [{"op": "extend", "key": "focus_path", "items": ["AAA_iron_glory"]},
                                         {"op": "extend", "key": "focus_path", "items": ["AAA_peace_army"]},
                                         {"op": "add", "key": "production",
                                          "item": {"equipment": "heavy_tank_chassis_1", "factories": 3}}]}
        cand, rows, rep = gates.run_each(self.plan, patch, self.snap, [], {}, hz.Costs(), offers=offers)
        self.assertEqual([r["ok"] for r in rows], [False, True, False])
        self.assertIn("not offered by the game now", rows[0]["why"])
        self.assertIn("AAA_free_trade", rows[0]["why"])                       # the model sees what it may pick
        self.assertIn("no producible design", rows[2]["why"])


class Dates(unittest.TestCase):
    """A war that came late: the dated rules still ahead move with the drift and keep their expectation."""

    def test_late_war_moves_the_dates_ahead_and_keeps_the_researched_date(self):
        plan, pstate = load("plan.json"), load("plan_state.json")
        snap = {"day": day_of("1940.09.01"), "date": "1940.09.01", "focuses_done": ["AAA_start", "AAA_army_reform",
                                                                                    "AAA_iron_path"],
                "wars": [], "armies": {"North": {"divisions": 24}}}
        days, evidence = adapt.drift(plan, snap, pstate)
        self.assertEqual(days, 184)          # the median lateness: AAA_iron_march and cp_war (1940.3.1)
        patch, notes = adapt.adapt(plan, snap, None, [], pstate)
        self.assertTrue(patch["escalated"])
        out = gates.run_each(plan, patch, snap, [], {}, hz.Costs())[0]
        dip = {r["id"]: r for r in out["diplomacy"]}
        # a declaration moves at most to its researched latest (no latest: the researched date + the window)
        self.assertEqual(dip["dip_declare_bbb"]["when"]["all"][0], "date >= 1940.05.31")
        self.assertEqual(dip["dip_declare_bbb"]["expect"], "1940.05.31")               # F1: the prior in its field
        self.assertTrue(dip["dip_declare_bbb"]["prior_source"].startswith("researched 1940.4.1, moved 60 days"))
        self.assertIn("held at its researched latest", dip["dip_declare_bbb"]["prior_source"])
        self.assertEqual((patch["war_shifts"], patch["war_held"]), ({"dip_declare_bbb": 60}, ["dip_declare_bbb"]))
        again = adapt.shift(out, dict(snap, day=snap["day"] + 30), 10, "again")
        dip2 = {r["id"]: r for op in again["ops"] if op["key"] == "diplomacy" for r in op["value"]}
        self.assertNotIn("dip_declare_bbb", again["war_shifts"])                     # at its latest: no further
        self.assertEqual(dip2.get("dip_declare_bbb", dip["dip_declare_bbb"])["expect"], "1940.05.31")
        self.assertEqual(dip["dip_attache"]["when"], "date >= 1938.1.1")   # long past the plan's progress: stays
        cps = {c["id"]: c["by"] for c in out["checkpoints"]}
        self.assertEqual(cps["cp_army"], "1939.9.1")                       # met: stays
        self.assertEqual(cps["cp_war"], "1940.09.01")                      # missed: moved
        self.assertEqual(cps["cp_win"], "1941.07.04")                      # ahead: moved
        self.assertEqual(out["focus_deadlines"]["AAA_iron_war"], "1941.03.04")
        self.assertEqual(out["goals"][0]["by"], "1941.12.02")

    def test_a_condition_row_with_its_date_as_a_prior_moves_only_the_prior(self):
        plan = {"diplomacy": [{"id": "dip_x", "action": "declare_war", "target": "BBB",
                               "when": "focus_completed:AAA_iron_march", "expect": "1940.4.1", "latest": "1940.6.1"}]}
        snap = {"day": day_of("1940.06.01"), "date": "1940.06.01"}
        p = adapt.shift(plan, snap, 100, "late", basis=[{"focus": "AAA_iron_march", "measured": False}])
        row = p["ops"][0]["value"][0]
        self.assertEqual(row["when"], "focus_completed:AAA_iron_march")     # the gate is the condition alone
        # a declaration moves at most to its researched latest: 100 days asked, 61 taken (1940.4.1 -> 1940.6.1)
        self.assertEqual((row["expect"], row["latest"]), ("1940.06.01", "1940.08.01"))
        self.assertTrue(row["prior_source"].startswith("researched 1940.4.1, moved 61 days"))

    def test_on_time_nothing_moves(self):
        plan = load("plan.json")
        snap = {"day": day_of("1939.07.01"), "date": "1939.07.01", "focuses_done": ["AAA_start", "AAA_army_reform",
                                                                                    "AAA_iron_path"]}
        self.assertEqual(adapt.drift(plan, snap, {})[0], 0)
        self.assertIsNone(adapt.adapt(plan, snap, None, [], {})[0])


class DriftSince(unittest.TestCase):
    """A run cut from a mid-game save: checkpoints that fell due before it played are not lateness, and a lateness a
    shift answered is not moved again (a declaration row was pushed 1939.9.1 -> 1941.10.4 over four updates and its
    war was never declared)."""

    def _plan(self):
        return {"diplomacy": [{"id": "dip_declare_bbb", "action": "declare", "target": "BBB",
                               "when": {"all": [{"all": ["date >= 1939.9.1", "focus_completed:AAA_war_goal",
                                                         "wargoal_against:BBB"]}, {"all": ["controls_state:1"]}]},
                               "expect": "1939.09.01", "latest": "1939.10.31", "justify_days": 0}],
                "checkpoints": [{"id": "cp_q_1939_7_1", "by": "1939.7.1", "must": ["factories:AAA >= 200"]},
                                {"id": "cp_q_1938_10_1", "by": "1938.10.1", "must": ["factories:AAA >= 180"]},
                                {"id": "cp_q_1940_1_1", "by": "1940.1.1", "must": ["factories:AAA >= 220"]}]}

    def test_expectations_before_the_run_started_are_not_lateness(self):
        plan, start = self._plan(), day_of("1939.08.14")
        pstate = {"strategy": {"checkpoint_unmet": {"cp_q_1939_7_1": True, "cp_q_1938_10_1": True}}}
        snap = {"day": start, "date": "1939.08.14", "player": "AAA", "factories_total": 150}  # measured unmet
        self.assertGreaterEqual(adapt.drift(plan, snap, pstate)[0], 30)     # unbounded: the old fault
        self.assertEqual(adapt.drift(plan, snap, pstate, since=start), (0, []))
        self.assertIsNone(adapt.adapt(plan, snap, None, [], pstate, since=start)[0])
        later = dict(snap, day=start + 80)
        self.assertIsNone(adapt.adapt(plan, later, None, [], pstate, since=start)[0])   # still not counted

    def test_a_shift_answers_its_lateness_once(self):
        plan, start = self._plan(), day_of("1939.08.14")
        pstate = {"strategy": {"checkpoint_unmet": {"cp_q_1940_1_1": True}}}
        snap = {"day": day_of("1940.03.01"), "date": "1940.03.01", "player": "AAA", "factories_total": 150}
        patch = adapt.adapt(plan, snap, None, [], pstate, since=start)[0]
        self.assertIsNotNone(patch)                                          # due while the run played: counts
        again = dict(snap, day=snap["day"] + 10)
        self.assertEqual(adapt.drift(plan, again, pstate, since=snap["day"]), (0, []))

    def test_a_drift_never_moves_a_declaration_past_its_researched_latest(self):
        plan = self._plan()
        snap = {"day": day_of("1939.09.20"), "date": "1939.09.20"}
        basis = [{"checkpoint": "cp_q_1939_7_1", "required": ["factories:AAA >= 200"], "measured": {}}]
        first = adapt.shift(plan, snap, 135, "late", basis=basis)
        row = [op for op in first["ops"] if op["key"] == "diplomacy"][0]["value"][0]
        self.assertEqual(row["when"]["all"][0]["all"][0], "date >= 1939.10.31")    # 1939.9.1 + 60 = its latest
        self.assertEqual((row["expect"], row["latest"]), ("1939.10.31", "1939.12.30"))
        self.assertEqual(first["war_shifts"], {"dip_declare_bbb": 60})
        later = {"diplomacy": [row]}
        second = adapt.shift(later, dict(snap, day=snap["day"] + 40), 234, "late again", basis=basis)
        self.assertTrue(second is None or "dip_declare_bbb" not in second["war_shifts"])
        if second:
            self.assertIn("dip_declare_bbb", second["war_held"])

    def test_a_declaration_moves_only_with_its_reason_row(self):
        # CAMP39: the Low Countries declaration moved twice with no reason a reader could find
        plan = self._plan()
        snap = {"day": day_of("1939.09.20"), "date": "1939.09.20", "player": "AAA", "factories_total": 150}
        self.assertNotIn("dip_declare_bbb", (adapt.shift(plan, snap, 30, "late") or {}).get("war_shifts") or {})
        pstate = {"strategy": {"checkpoint_unmet": {"cp_q_1939_7_1": True}}}
        patch = adapt.adapt(plan, snap, None, [], pstate)[0]
        self.assertEqual(list(patch["war_shifts"]), ["dip_declare_bbb"])
        row = patch["reasons"][0]
        self.assertEqual((row["kind"], row["row"], row["target"]), ("declaration_moved", "dip_declare_bbb", "BBB"))
        self.assertEqual(row["from"], "1939.9.1")
        ck = row["basis"][0]
        self.assertEqual(ck["checkpoint"], "cp_q_1939_7_1")
        self.assertEqual(ck["required"], ["factories:AAA >= 200"])
        self.assertEqual(ck["measured"], {"factories:AAA >= 200": 150})    # measured vs required

    def test_the_updater_keeps_the_first_day_and_the_answered_shift(self):
        d = tempfile.mkdtemp()
        self.addCleanup(shutil.rmtree, d, True)
        u = update.Updater.__new__(update.Updater)
        u.dir = d
        seen = u._expectations(self._plan(), {"day": 100})
        self.assertEqual(seen["_first_day"], 100)
        seen = u._expectations(self._plan(), {"day": 140}, drift_answered=140)
        self.assertEqual((seen["_first_day"], seen["_drift_answered"]), (100, 140))
        self.assertEqual(seen["diplomacy:dip_declare_bbb"], "1939.09.01")
        seen = u._expectations(self._plan(), {"day": 150}, drift_answered=150, war_shifts={"dip_declare_bbb": 20})
        seen = u._expectations(self._plan(), {"day": 160}, drift_answered=160, war_shifts={"dip_declare_bbb": 40})
        self.assertEqual(seen["_war_date_shift_days"], {"dip_declare_bbb": 60})


class NextGoals(unittest.TestCase):
    def test_goals_met_give_a_build_up_goal_towards_the_standing_goal(self):
        plan = load("plan.json")
        snap = {"day": day_of("1941.06.01"), "date": "1941.06.01", "player": "AAA", "factories_total": 100,
                "wars": [], "armies": {"North": {"divisions": 30}}}
        patch, notes = adapt.adapt(plan, snap, None, [], {}, kinds={"goals_met"})
        item = [op for op in patch["ops"] if op["key"] == "goals" and op["op"] == "add"][0]["item"]
        self.assertEqual(item["done"], "factories:AAA >= 115")
        self.assertIn("world conquest", item["why"])


if __name__ == "__main__":
    unittest.main()
