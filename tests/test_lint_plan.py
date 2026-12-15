"""scripts/hoi4facts/lint_plan.py (design 4.2), hoi4facts/derive.py helpers, the failure ledger
(references/lessons.jsonl) and scripts/strategist/eval_plan.py (design 4.1).

The hand-plan and seeded-plan tests read the installed game and are skipped without it."""

import copy
import io
import json
import os
import re
import sys
import unittest
from contextlib import redirect_stdout

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, os.path.join(ROOT, "scripts"))
sys.path.insert(0, os.path.join(ROOT, "scripts", "strategist"))

from hoi4facts import derive, lint_plan  # noqa: E402
import eval_plan  # noqa: E402

PLANS = os.path.join(ROOT, "skills", "hoi4-campaign-playbook", "plans")
LESSONS = os.path.join(ROOT, "skills", "hoi4-campaign-playbook", "references", "lessons.jsonl")
GAME_DIR = os.environ.get("HOI4_DIR", lint_plan.DEFAULT_GAME_DIR)
HAVE_GAME = os.path.isfile(os.path.join(GAME_DIR, "map", "provinces.bmp"))


_GAME = []


def shared_game():
    """One parsed game for the whole module (no test changes it): its derived tables are built once, not once per
    class."""
    if not _GAME:
        _GAME.append(lint_plan.load_game(GAME_DIR))
    return _GAME[0]


_LINTS = {}


def cached_lint(plan, game, **kw):
    """lint_plan.lint, once per distinct (plan content, arguments): the tests only read the result, so a repeat of
    the same plan gets a private copy of the first result instead of another full lint (about 3 s each)."""
    key = (id(game), json.dumps(plan, sort_keys=True, default=str), json.dumps(kw, sort_keys=True, default=str))
    if key not in _LINTS:
        _LINTS[key] = lint_plan.lint(copy.deepcopy(plan), game, **kw)
    return copy.deepcopy(_LINTS[key])


def load(name):
    with open(os.path.join(PLANS, name), encoding="utf-8") as fh:
        return json.load(fh)


ITA = "italy-ethiopia-1936.plan.json"
ETH = "ethiopia-italy-1936.plan.json"


class CalendarAndHelpers(unittest.TestCase):
    def test_calendar_has_365_days(self):
        self.assertEqual(derive.date_of(derive.day("1936.1.1")), (1936, 1, 1))
        self.assertEqual(derive.add_days("1936.1.1", 355), (1936, 12, 22))
        self.assertEqual(derive.add_days("1936.12.31", 1), (1937, 1, 1))
        self.assertEqual(derive.day("1937.1.1") - derive.day("1936.1.1"), 365)
        self.assertEqual(derive.fmt("1936-3-5"), "1936.03.05")

    def test_assignable_is_a_joint_assignment(self):
        supply = {"A": 2, "B": 1}
        # greedy in order would give the first row A+B and starve the second; a flow finds 3
        rows = [("r1", ["B", "A"], 2), ("r2", ["B"], 1)]
        self.assertEqual(lint_plan.assignable(rows, supply), 3)
        self.assertEqual(lint_plan.assignable([("r", ["A"], 5)], supply), 2)

    def test_control_states_reads_nested_conditions(self):
        block = [("has_full_control_of_state", "550"), ("OR", [("controls_state", "559")]),
                 ("NOT", [("controls_state", "1")])]
        self.assertEqual(derive.control_states(block), {550: "has_full_control_of_state", 559: "controls_state"})

    def test_match_commander(self):
        table = {"ITA_giovanni_messe": {"display": "Giovanni Messe"}, "ETH_ras_kassa": {"display": "Kassa Haile Darge"}}
        self.assertEqual(derive.match_commander("Giovanni Messe", table), "ITA_giovanni_messe")
        self.assertEqual(derive.match_commander("Kassa Haile Darge", table), "ETH_ras_kassa")
        self.assertIsNone(derive.match_commander("Nobody", table))


# Lint rules and executor standing rules that lessons L13-L23 name and that other build items add. A lesson may
# name a rule from these lists before lint_plan.py or the executor has it; drop a name here once it lands.
PENDING_LINT_RULES = set()  # every lesson's lint rule is in lint_plan.py now
THIS_PASS = {"focus.condition", "focus.condition_unchecked", "decision.condition", "decision.condition_unchecked",
             "politics.visible", "politics.held_at_start", "politics.exclusive", "politics.dual_role",
             "diplomacy.borders_unheld",
             "plan.stop_date", "manage.owner", "production.start_lines", "production.duplicate_line",
             "production.priority_all", "production.missing_line", "production.need_balance",
             "production.parked_request", "production.need_cap", "construction.capacity"}
# the keys the live engineer settled on 17 Nov (doctrine fill, gather, faction calls): newer than the hand plans
ENGINEER_KEY_RULES = {"doctrines.defaults", "armies.gather", "faction.call_allies"}
THIS_PASS |= ENGINEER_KEY_RULES
# the force against the plan's wars (lint_force.py, test_force_design): newer than the hand plans
FORCE_RULES = {"force.required", "force.breakthrough", "force.single_template", "force.air", "force.invasion",
              "force.unused_line", "force.template_late", "force.readiness", "force.anti_tank",
              "force.anti_air", "force.budget", "force.air_support", "force.air_none", "force.air_use",
              "force.air_lost", "force.air_deploy", "force.air_losses", "force.air_bases", "force.air_research",
              "force.air_design", "force.air_design_blind", "force.air_doctrine", "force.air_command", "force.air_defence", "force.air_fuel",
              "force.air_resources"}
# the navy as an arm and the dominance standard (lint_force_navy.py, test_force_navy, test_force_decisive)
FORCE_RULES |= {"force.bombers", "force.design_cost", "force.decisive", "force.sea_required", "force.sea_control",
                "force.sea_screens", "force.sea_lift", "force.sea_port", "force.sea_patrol", "force.sea_air_cover",
                "force.sea_raid", "force.carrier_air", "force.navy_unused", "force.navy_readiness",
                "force.navy_design", "force.navy_tools", "force.navy_doctrine", "force.navy_admirals"}
# the full stack against the main terrain's battle width (test_width_stack)
FORCE_RULES |= {"army.width_stack"}
THIS_PASS |= FORCE_RULES
RULE_LINE = re.compile(r"^  ([a-z]+\.[a-z0-9_]+)\s", re.M)  # a rule line of the lint_plan docstring
EXECUTOR_RULES = {"planning_wait", "sea_theatre", "supply_floor", "pocket_threshold", "advance_in_bounds",
                  "factory_rebalance_steps", "domain_turns", "politics_auto", "command_concentration",
                  "move_commitment", "action_receipts", "construction_give_up", "supply_relief",
                  "focus_availability",
                  # own soil (plan_run.rs retake, screen_empty_states, strike_air, judge_position; L30-L33)
                  "own_soil_default_first", "own_soil_one_operation", "own_soil_containment",
                  "own_soil_air", "own_soil_position",
                  # an operation's command (plan_structure.rs, plan_operation.rs prepare; L34)
                  "operation_command", "tick_read_once", "border_invariant", "still_game_hold",
                  "unmade_pause_resumed", "control_hold", "batch_budget", "guard_answered",
                  "owed_turn", "newest_mission", "invasion_assessment", "lane_turn_bound",
                  # an arrow's break before its make (exec_units/lines.rs arrow_clear; L45)
                  "arrow_clear", "arrow_cause", "offensive_no_divisions"}


class Lessons(unittest.TestCase):
    def test_ledger_lines_name_real_rules(self):
        rules = set(RULE_LINE.findall(lint_plan.__doc__))
        self.assertIn("construction.front", rules)
        with open(LESSONS, encoding="utf-8") as fh:
            rows = [json.loads(line) for line in fh if line.strip()]
        # design table 4.4, L12_early_hub_cost, L13-L23 tactics research, L24-L26 shakedowns (at least: other
        # branches append their own rows)
        self.assertGreaterEqual(len(rows), 25)
        ids = set()
        for r in rows:
            self.assertLessEqual({"id", "failure", "runs", "prevention", "lint_rule"}, set(r))
            self.assertLessEqual(set(r), {"id", "failure", "runs", "prevention", "lint_rule", "executor_rule"})
            self.assertNotIn(r["id"], ids)
            ids.add(r["id"])
            self.assertTrue(r["runs"] and isinstance(r["runs"], list))
            self.assertIsInstance(r["lint_rule"], list)
            self.assertTrue(r["lint_rule"] or r.get("executor_rule"), f"{r['id']}: no lint or executor rule")
            for rule in r["lint_rule"]:
                self.assertIn(rule, rules | PENDING_LINT_RULES, f"{r['id']}: {rule} is not a lint rule")
            for rule in r.get("executor_rule", []):
                self.assertIn(rule, EXECUTOR_RULES, f"{r['id']}: {rule} is not an executor rule")

    def test_pending_rules_are_used(self):
        with open(LESSONS, encoding="utf-8") as fh:
            rows = [json.loads(line) for line in fh if line.strip()]
        named = {rule for r in rows for rule in r["lint_rule"] + r.get("executor_rule", [])}
        self.assertEqual(PENDING_LINT_RULES - named, set())
        self.assertEqual(EXECUTOR_RULES - named, set())


class StrikePosts(unittest.TestCase):
    """war.strike_posts without a game: what a strike formation keeps on its covered states (the executor's
    plan_strike.rs covers and plan_formations.rs cover_counts) and what is left to strike."""

    def run_rule(self, plan):
        lint = lint_plan.Lint.__new__(lint_plan.Lint)
        lint.plan, lint.war, lint.hand, lint.findings, lint.facts = plan, plan.get("war") or {}, False, [], {}
        lint.strike_posts()
        return lint

    def plan(self, strike):
        return {"war": {"strike": False}, "army_layout": [
            {"name_hint": "South", "role": "strike", "count": 3, "state": 835, "covers": [835],
             "guard_states_in_order": [835]},
            {"name_hint": "Bale watch", "role": "guard", "task_of": "South", "count": 2, "state": 836,
             "guard_states_in_order": [836]},
            {"name_hint": "Sidamo watch", "role": "guard", "task_of": "South", "count": 1, "state": 837},
            {"name_hint": "Capital", "role": "guard", "count": 1, "state": 271}],
            "phases": [{"id": "P3", "overrides": {"war": {"strike": strike}}}]}

    def test_task_counts_and_the_cover_knob_are_kept_back(self):
        lint = self.run_rule(self.plan({"stack": 4, "cover": 1}))
        row = lint.facts["strike_posts"][0]
        self.assertEqual((row["formation"], row["divisions"], row["posts"], row["strike"]), ("South", 6, 4, 2))
        self.assertEqual(row["posts_by_state"], {"835": 1, "836": 2, "837": 1})
        self.assertEqual([f["rule"] for f in lint.findings], ["war.strike_posts"])
        self.assertIn("phases[P3]", lint.findings[0]["where"])
        self.assertIn("2 of its 6 divisions", lint.findings[0]["message"])

    def test_enough_left_or_no_strike(self):
        self.assertEqual(self.run_rule(self.plan({"stack": 2, "cover": 1})).findings, [])
        self.assertEqual(self.run_rule(self.plan({"stack": 5, "cover": 0}))
                         .facts["strike_posts"][0]["strike"], 3)  # cover 0: no own post, tasks still keep theirs
        lint = self.run_rule(self.plan(False))
        self.assertEqual((lint.findings, lint.facts), ([], {}))


class EvalWithoutGame(unittest.TestCase):
    def test_reference_against_itself_is_perfect(self):
        for name in (ITA, ETH):
            ref = load(name)
            rows = eval_plan.evaluate(copy.deepcopy(ref), ref, game=None)
            scored = [r for r in rows if r["score"] is not None]
            self.assertGreater(len(scored), 10)
            self.assertEqual([r for r in scored if r["score"] != 1.0], [], name)

    def test_perturbed_copy_scores_lower_where_changed(self):
        ref = load(ITA)
        gen = copy.deepcopy(ref)
        gen["focus_path"] = list(reversed(gen["focus_path"]))  # first 5 and order change
        gen["research_path"][0]["techs"] = gen["research_path"][0]["techs"][:8]
        gen["vp_targets"] = list(reversed(gen["vp_targets"]))[:10]
        for i, e in enumerate(gen["vp_targets"]):
            e["order"] = i + 1
        gen["production"][0]["factories"] = 2
        gen["event_rules"] = gen["event_rules"][:3]
        gen["war"]["guard_states"] = [550]
        gen["army_layout"] = [e for e in gen["army_layout"] if e["name_hint"] != "Jubaland guard"]
        gen["surrender_goal"].pop("must_control_state_at_end")
        rows = {(r["area"], r["metric"]): r["score"] for r in eval_plan.evaluate(gen, ref, game=None)}
        for key in [("goal", "predicates"), ("focus", "first5"), ("focus", "kendall_tau"), ("research", "jaccard"),
                    ("vp_targets", "cumulative_vp"), ("vp_targets", "spearman"), ("production", "factories"),
                    ("production", "mix"), ("events", "options"), ("army", "guard_states")]:
            self.assertLess(rows[key], 1.0, key)
        self.assertEqual(rows[("construction", "rail_first")], 1.0)  # untouched
        # event_rules is executor-owned since the strategy layer landed: cutting rules lowers the share
        self.assertLess(rows[("executor", "coverage")], 1.0)

    def test_statistics(self):
        self.assertEqual(eval_plan.kendall_tau(["a", "b", "c"], ["a", "b", "c"]), 1.0)
        self.assertEqual(eval_plan.kendall_tau(["c", "b", "a"], ["a", "b", "c"]), -1.0)
        self.assertEqual(eval_plan.spearman([3, 2, 1], [1, 2, 3]), -1.0)
        self.assertIsNone(eval_plan.spearman([1], [1]))


@unittest.skipUnless(HAVE_GAME, f"game files not found at {GAME_DIR}")
class HomeDivisions(unittest.TestCase):
    """force.home_divisions: every start division outside the theatre is disbanded or kept with a reason."""

    @classmethod
    def setUpClass(cls):
        cls.game = shared_game()

    def found(self, change):
        plan = load(ITA)
        plan["disband"] = {"templates": ["Divisione di Fanteria"], "keep_states": [550, 559, 844], "max": 3,
                           "why": "their rifles refill the African armies"}
        change(plan)
        out = cached_lint(plan, self.game, hand=False)
        return [f for f in out["findings"] if f["rule"] == "force.home_divisions"]

    def test_divisions_neither_disbanded_nor_kept_are_named(self):
        got = self.found(lambda p: None)
        self.assertEqual([(f["severity"], f["where"]) for f in got], [("error", "disband")])
        self.assertIn("neither disbanded nor kept", got[0]["message"])
        self.assertIn("state 448: 1 Divisione Ascari Libica", got[0]["message"])

    def test_a_keep_entry_for_the_rest_settles_it(self):
        def change(p):
            p["disband"]["keep"] = [{"role": "home_defence", "why": "the French border and the islands"}]
        self.assertEqual(self.found(change), [])

    def test_a_disband_or_a_keep_without_a_reason_is_refused(self):
        def change(p):
            del p["disband"]["why"]
            p["disband"]["keep"] = [{"role": "reserve", "why": " "}]
        got = sorted((f["where"], f["message"].split(":")[0]) for f in self.found(change))
        self.assertEqual(got, [("disband", "disband names templates without a why"),
                               ("disband.keep[0]", "a kept group needs a why")])

    def test_a_keep_entry_that_matches_nothing_and_a_shipment_without_ports(self):
        def change(p):
            p.pop("sea_transfer", None)
            p["disband"]["keep"] = [
                {"role": "garrison", "templates": ["No Such Template"], "why": "x"},
                {"role": "ship", "why": "the theatre feeds six more divisions"}]
        got = sorted((f["where"], f["message"][:24]) for f in self.found(change))
        self.assertEqual(got, [("disband.keep[0]", "matches no start divisio"),
                               ("disband.keep[1]", "role ship without sea_tr")])

    def test_a_count_limits_what_an_entry_keeps(self):
        def change(p):
            p["disband"]["keep"] = [{"role": "reserve", "count": 1, "why": "one division at the capital"}]
        got = self.found(change)
        self.assertEqual(len(got), 1)
        self.assertIn("neither disbanded nor kept", got[0]["message"])

    def test_a_plan_without_a_war_is_not_asked(self):
        def change(p):
            p["war"] = {}
        self.assertEqual(self.found(change), [])


@unittest.skipUnless(HAVE_GAME, f"game files not found at {GAME_DIR}")
class HandPlans(unittest.TestCase):
    """The two hand plans give only these findings (each is explained in the commit / reply)."""

    @classmethod
    def setUpClass(cls):
        cls.game = shared_game()

    def findings(self, plan, severity):
        out = cached_lint(plan, self.game)
        return out, sorted((f["rule"], f["where"]) for f in out["findings"] if f["severity"] == severity)

    def test_italy(self):
        out, errors = self.findings(load(ITA), "error")
        self.assertEqual(errors, [
            ("conquest.adjacency", "vp_targets[16] 13244"),  # Gambella is two steps past Yabello
            ("construction.railway", "construction_plan[5] cp08_rail_way_843"),  # 7944 not on Dessie's route
            ("construction.railway", "construction_plan[6] cp09_rail_way_835"),  # whole line queued at Wal Wal
            ("disband.locked", "disband.templates[2]"),  # Camicie Nere is is_locked: the game refuses
            ("schema.player_call", "retake_rules"),  # army_group is an executor key (plan_military.rs)
            ("win.goal", "goal"),  # only the deprecated surrender_goal
        ])
        _, warnings = self.findings(load(ITA), "warning")
        # the condition, inventory and production rules have their own tests (test_lint_conditions,
        # test_manage_inventory, test_lint_economy)
        warnings = [w for w in warnings if w[0] not in THIS_PASS]
        # the coverage-build rules report as warnings on a hand plan (_meta.source "hand")
        gaps = [("coverage.checklist", f"_coverage.c{n}") for n in (3, 5, 6, 7, 9, 14, 15, 17, 21, 22, 23, 24, 25, 27)]
        self.assertEqual(warnings, sorted(gaps + [
            # six game alerts with no plan key and no alerts_ignore reason (training, decisions, dockyards,
            # admiral, officer corps, garrison)
            *[("alerts.owner", "manage.alerts_ignore")] * 6,
            # one army per guard task: three tiny guard armies and four formations in one theatre
            ("army.formations", "army_layout"),
            ("army.formations", "army_layout[4] 'South guard'"),
            ("army.formations", "army_layout[5] 'Jubaland guard'"),
            ("army.formations", "army_layout[6] 'Afar guard'"),
            ("army.generals", "army_layout[3]"),  # Amedeo Guillet shows only after ITA_comandante_diavolo
            # 6-8 wide colonial and irregular divisions fill the highland battles at 0.86-0.92, width 14 at 0.99
            ("army.width_terrain", "army_layout"),
            # the Dessie and Addis Ababa legs take the Afar road, Aussa's land at the start
            ("conquest.neutral_land", "vp_targets[7] 5097"),
            ("conquest.neutral_land", "vp_targets[8] 5010"),
            # the deprecated surrender_goal states no goal.capitulation aim
            ("conquest.vp_selection", "goal.capitulation"),
            # the four railways start at plain provinces, not at a hub, port or the capital (sk2 shakedown)
            ("construction.railway_node", "construction_plan[2] cp04_rail_way_842"),
            ("construction.railway_node", "construction_plan[4] cp07_rail_way_271"),
            ("construction.railway_node", "construction_plan[5] cp08_rail_way_843"),
            ("construction.railway_node", "construction_plan[6] cp09_rail_way_835"),
            # the truck and ship lines need rubber and tungsten Italy has not, and the plan names no source
            ("economy.resource_source", "resource_sources.rubber"),
            ("economy.resource_source", "resource_sources.tungsten"),
            ("manage.thresholds", "manage"),
            ("navy.overseas", "navy"),  # East Africa is supplied by sea, no convoy or port plan
            ("navy.required", "navy"),
            ("occupation.required", "occupation"),  # Eritrea, Somaliland, Jubaland resist from day one
            ("peace.enemies", "peace"),
            ("playbook.refs", "production[0]"),  # the hand plan's decisions cite no playbook row
            ("politics.law_gates", "politics[0] war_economy"),  # war support > 0.5 gate, no `when`
            ("politics.pp_budget", "politics"),  # PP above 100 with no planned buy from late August
            # infantry and support lines too small for the start shortfall plus a year of losses at war
            ("production.balance", "production"),
            ("production.balance", "production"),
            # the L3/35 line: no army_layout template has light tanks and Divisione Celere is disbanded
            ("production.cull", "start line light_tank_chassis_1"),
            # 10 free factories, 9 go to start lines on day 0, the new artillery line draws from the same pool
            ("production.day0", "production"),
            ("research.throughput", "research_path[0]"),
            ("research.throughput", "research_path[1]"),
            ("supply.port_convoys", "production"),
            # the highland states lie past what the Eritrean hub and the Somali ports reach
            ("supply.axis_reach", "war_by_phase.P2_tigray.axes[0] state 271"),
            # Dessie by the highland road: supply does not cross Aussa either
            ("supply.axis_reach", "war_by_phase.P2_tigray.axes[0] state 843"),
            ("supply.axis_reach", "war_by_phase.P2_tigray.axes[1] state 835"),
            ("supply.axis_reach", "war_by_phase.P3_gondar_afar.axes[0] state 840"),
            ("supply.axis_reach", "war_by_phase.P3_gondar_afar.axes[2] state 836"),
            ("supply.axis_reach", "war_by_phase.P3_gondar_afar.axes[2] state 837"),
            ("war.encircle", "war.direct_moves"),  # direct moves switch encirclement off
            ("war.planning_wait", "war.direct_moves"),  # direct moves build no planning
            # no train line: the 1936 colonial war ran on the start trains (the rule came after the plan,
            # #352; a hand plan reports it as a warning)
            ("supply.trains", "logistics.trains"),
            ("war.supply_floor", "war.supply_floor"),  # 30 is under the 35% attrition line
            # the Ca.101 and Ca.133 wings at home: no selector names them and the war missions never reach them
            ("air.idle_wings", "air_plan"),
            # army rows in vp_targets, and the plan does not say battle plans or objective strikes
            ("war.strike_choice", "war"),
        ]))
        reach = {r["where"]: r for r in out["facts"]["supply_reach"]}
        self.assertEqual(reach["war_by_phase.P2_tigray.axes[0] state 842"]["from"], 13250)  # Asmara hub
        self.assertGreaterEqual(reach["war_by_phase.P2_tigray.axes[0] state 842"]["reach"], 1.0)
        self.assertEqual(out["facts"]["overseas_states"], [550, 559, 844])
        self.assertEqual(out["facts"]["occupation"]["resisting"], [163, 550, 559, 844])
        self.assertNotIn("hub_cost", out["facts"])  # the two hubs that failed construction.hub_cost are gone
        facts = out["facts"]
        self.assertEqual(facts["surrender"]["ETH"]["total_vp"], 32)
        self.assertEqual(facts["surrender"]["ETH"]["vp_needed"], 26)
        self.assertGreaterEqual(facts["surrender"]["ETH"]["planned_vp"], 26)
        self.assertEqual(facts["border_states"], [550, 559, 844])
        self.assertEqual(facts["military_factories"]["start"], 20)
        timers = {t["mission"]: (t["earliest"], t["latest"]) for t in facts["timers"]}
        self.assertEqual(timers["ITA_missiolini_conquer_ethiopia"], ("1936.12.22", "1936.12.27"))
        self.assertIn("271", facts["goal_states"])

    def test_supply_reach_falls_with_distance_and_rises_with_trucks(self):
        from hoi4facts import mapgraph
        graph = self.game.map_graph()
        path = mapgraph.route(graph, 13250, 5010)["path"]  # Asmara hub to Addis Ababa
        near = derive.supply_reach(self.game, path[:3], "hub")
        far = derive.supply_reach(self.game, path, "hub")
        self.assertGreater(near, far)
        self.assertGreater(derive.supply_reach(self.game, path, "hub", 2), far)
        self.assertEqual(derive.supply_reach(self.game, path, "port", 2), derive.supply_reach(self.game, path, "port"))
        self.assertEqual(derive.supply_reach(self.game, path[:1], "capital"), 5.0)
        nodes = derive.railway_nodes(self.game, "ITA", None)
        self.assertEqual(nodes[13250], "hub")
        self.assertEqual(nodes[12991], "port")  # Mogadishu: a naval base, no hub on 1.19.4
        self.assertNotIn(13238, nodes)

    def test_ethiopia(self):
        out, errors = self.findings(load(ETH), "error")
        self.assertEqual(errors, [
            ("schema.player_call", "retake_rules"),
            ("win.goal", "goal"),  # only the deprecated win_condition
        ])
        _, warnings = self.findings(load(ETH), "warning")
        # the force rules on the hand plans: test_force_design
        warnings = [w for w in warnings if w[0] not in ENGINEER_KEY_RULES | FORCE_RULES]
        gaps = [("coverage.checklist", f"_coverage.c{n}") for n in (3, 5, 6, 9, 12, 14, 15, 17, 22, 23, 25)]
        self.assertEqual(warnings, sorted(gaps + [
            # the start lines need 4 steel Ethiopia does not produce, and the plan names no source
            ("economy.resource_source", "resource_sources.steel"),
            *[("alerts.owner", "manage.alerts_ignore")] * 4,  # dockyards, admiral, officer corps, garrison
            ("army.generals", "army_group[0].marshal[0]"),  # Ethiopia's marshals are hidden at the start
            ("army.generals", "army_group[0].marshal[1]"),
            ("army.generals", "army_group[1].marshal"),
            ("construction.idle", "construction"),  # listed states only, no fallback
            ("army.width_terrain", "army_layout"),  # Mehal Sefari and Mountain Division are 8 wide (0.92)
            ("manage.thresholds", "manage"),
            ("occupation.required", "occupation"),  # Eritrea, Somaliland, Jubaland are conquered
            ("peace.enemies", "peace"),
            ("playbook.refs", "production[0]"),  # the hand plan's decisions cite no playbook row
            ("politics.law_gates", "politics[0] partial_economic_mobilisation"),
            ("politics.pp_budget", "politics"),  # PP idle after the one planned law
            ("production.balance", "production"),  # infantry: a few factories against 21 divisions at war
            ("research.throughput", "research_path[0]"),
            ("research.throughput", "research_path[1]"),
            # the Italian coast is far from Addis Ababa over the highlands
            ("supply.axis_reach", "war_by_phase.P3_eritrea.axes[0] state 550"),
            ("supply.axis_reach", "war_by_phase.P4_south.axes[0] state 559"),
            ("supply.axis_reach", "war_by_phase.P4_south.axes[0] state 844"),
            ("war.encircle", "war.direct_moves"),
            ("war.planning_wait", "war.direct_moves"),
            # no train line: the 1936 colonial war ran on the start trains (the rule came after the plan,
            # #352; a hand plan reports it as a warning)
            ("supply.trains", "logistics.trains"),
            ("war.supply_floor", "war.supply_floor"),  # 20 is under the 35% attrition line
            # with By Blood Alone the category of ETH_defeat_italy is never visible
            ("decision.condition", "decisions[0]"),
            # leader, war-escalation and Italian civil-war gates no offline timeline decides
            *[("focus.condition_unchecked", "focus_path")] * 5,
            ("focus.condition_unchecked", "focus_fallback"),
            # the management inventory: items and alerts with neither a plan key nor a reason
            ("manage.owner", "manage.alerts_ignore"),
            *[("manage.owner", f"manage.unowned_why.{i}") for i in (
                "call_allies", "designs", "faction", "faction_requests", "industrial_organisations", "occupation",
                "officer_corps", "operatives", "special_projects", "war_goals")],
        ]))
        self.assertEqual(out["facts"]["overseas_states"], [])  # landlocked: no navy rules
        # the decision ETH_defeat_italy gives the states the goal must hold
        self.assertEqual(out["facts"]["goal_states"], {"550": "full", "559": "full", "844": "full"})
        self.assertEqual(out["facts"]["border_states"], [835, 836, 837, 841, 842])

    def test_cli_runs_as_a_script(self):
        # the script path (not the package import) must load every helper module
        import subprocess
        r = subprocess.run([sys.executable, os.path.join(ROOT, "scripts", "hoi4facts", "lint_plan.py"),
                            os.path.join(PLANS, ETH), "--game", GAME_DIR, "--json"], capture_output=True, text=True)
        self.assertEqual(r.returncode, 1, r.stderr)
        self.assertEqual(json.loads(r.stdout)["errors"], 2)

    def test_cli_refuses_a_tree_without_the_schema_or_the_executor_sources(self):
        # H164-1 (29 Nov): a scripts-only tree linted b8 to 49 errors instead of 134 without a word
        import shutil
        import subprocess
        import tempfile
        tmp = tempfile.mkdtemp()
        try:
            shutil.copytree(os.path.join(ROOT, "scripts"), os.path.join(tmp, "scripts"),
                            ignore=shutil.ignore_patterns("__pycache__"))
            r = subprocess.run([sys.executable, os.path.join(tmp, "scripts", "hoi4facts", "lint_plan.py"),
                                os.path.join(PLANS, ETH), "--game", GAME_DIR, "--json"],
                               capture_output=True, text=True)
            self.assertEqual(r.returncode, 2, r.stdout[-400:])
            self.assertIn("plan.schema.json", r.stderr)
            self.assertIn("plan_run.rs", r.stderr)
        finally:
            shutil.rmtree(tmp, ignore_errors=True)

    def test_cli_exit_status_and_json(self):
        buf = io.StringIO()
        with redirect_stdout(buf):
            code = lint_plan.main([os.path.join(PLANS, ETH), "--game", GAME_DIR, "--json"])
        self.assertEqual(code, 1)
        self.assertEqual(json.loads(buf.getvalue())["errors"], 2)


@unittest.skipUnless(HAVE_GAME, f"game files not found at {GAME_DIR}")
class SeededBadPlans(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.game = shared_game()
        cls.base = load(ITA)
        cls.base_errors = {(f["rule"], f["where"]) for f in cached_lint(cls.base, cls.game)["findings"]
                           if f["severity"] == "error"}

    def new_errors(self, plan):
        out = cached_lint(plan, self.game)
        return [f for f in out["findings"] if f["severity"] == "error" and (f["rule"], f["where"]) not in self.base_errors]

    def assertRule(self, plan, rule, text=""):
        errs = self.new_errors(plan)
        hit = [f for f in errs if f["rule"] == rule and text in f["where"] + " " + f["message"]]
        self.assertTrue(hit, f"no {rule} error containing {text!r}; new errors: {errs}")
        return errs

    def test_phase_override_axes_are_checked_for_supply(self):
        # axes a phase carries in overrides.war are advances like any other and need the same supply check
        plan = copy.deepcopy(self.base)
        plan["phases"] = [{"id": "PX", "overrides": {"war": {"axes": [[271]]}}}] + list(plan.get("phases") or [])
        plan["war"] = dict(plan.get("war") or {}, axes=[])
        plan["war_by_phase"] = {}
        found = [f for f in cached_lint(plan, self.game)["findings"]
                 if f["rule"] == "supply.axis_reach" and f["where"].startswith("phases[0].overrides.war")]
        self.assertTrue(found, "the phase override axis to state 271 was not checked")

    def test_a_border_state_the_enemy_cannot_take_is_open(self):
        # Italy attacks an Ethiopia with a tenth of its factories: Eritrea borders the enemy but is no risk
        plan = copy.deepcopy(self.base)
        plan["construction_plan"].append({"id": "cp99_arms_factory_550", "order": 99, "building": "arms_factory",
                                          "state": 550, "when": "1936.01.01"})
        rules = {f["rule"] for f in self.new_errors(plan)}
        self.assertNotIn("construction.front", rules)
        self.assertRule(plan, "construction.infrastructure", "cp99")  # Eritrea has infrastructure 2
        risk = cached_lint(plan, self.game)["facts"]["construction_risk"]
        self.assertFalse(risk["enemies"]["ETH"]["risk"])
        self.assertFalse(risk["border_states"]["550"]["risk"])

    def test_factory_where_a_stronger_enemy_can_take_it(self):
        # Ethiopia against an Italy with ten times its factories: the states near Italian land are at risk
        plan = load(ETH)
        plan.setdefault("construction_plan", []).append(
            {"id": "cp99_arms_factory_835", "order": 99, "building": "arms_factory", "state": 835, "when": ""})
        out = cached_lint(plan, self.game)
        found = [f for f in out["findings"] if f["rule"] == "construction.front" and "cp99" in f["where"]]
        self.assertTrue(found)
        self.assertIn("ITA side", found[0]["message"])
        self.assertTrue(out["facts"]["construction_risk"]["enemies"]["ITA"]["risk"])
        self.assertNotIn("271", out["facts"]["front_states"])  # the capital is farther away

    def test_tech_from_1940_in_the_1936_block(self):
        techs = self.game.techs()
        late = sorted(k for k, t in techs.items() if t["year"] == 1940)[0]
        plan = copy.deepcopy(self.base)
        plan["research_path"][0]["techs"].append(late)
        self.assertRule(plan, "research.start_year", late)
        plan["research_path"][0]["ahead"] = True  # a planned ahead-of-time start is reported, not an error
        self.assertFalse([f for f in self.new_errors(plan) if f["rule"] == "research.start_year" and late in f["message"]])

    def test_vp_targets_below_the_threshold(self):
        plan = copy.deepcopy(self.base)
        plan["vp_targets"] = plan["vp_targets"][:6]
        self.assertRule(plan, "conquest.threshold", "needs 26")

    def test_mandatory_state_without_target(self):
        plan = copy.deepcopy(self.base)
        plan["vp_targets"] = [e for e in plan["vp_targets"] if e["state"] != 271]
        self.assertRule(plan, "conquest.mandatory", "state 271")

    def test_unguarded_border_state(self):
        plan = copy.deepcopy(self.base)
        plan["war"]["guard_states"] = [550, 559]
        plan["army_layout"] = [e for e in plan["army_layout"] if e["name_hint"] != "Jubaland guard"]
        self.assertRule(plan, "army.guards", "state 844")

    def test_exclusive_focus_pair(self):
        tree = self.game.focus_trees()[lint_plan.Lint(self.base, self.game).run().facts["focus"]["tree"]]
        a, b = next((k, sorted(v["exclusive"])[0]) for k, v in sorted(tree.items()) if v["exclusive"])
        plan = copy.deepcopy(self.base)
        plan["focus_fallback"] = plan["focus_fallback"] + [a, b]
        self.assertRule(plan, "focus.exclusive", min(a, b))

    def test_unrestricted_fallback_and_duplicate_general(self):
        plan = copy.deepcopy(self.base)
        plan["research_fallback"] = True
        plan["research_fallback_prefixes"] = []
        plan["army_layout"][1]["general"] = plan["army_layout"][0]["general"]
        self.assertRule(plan, "research.fallback")
        self.assertRule(plan, "army.generals", "more than one army")

    def test_doctrine_defaults_are_game_subdoctrines_of_their_folder(self):
        sub = self.game.doctrines(lint_plan.Lint(copy.deepcopy(self.base), self.game).ctx)["sub"]
        air = next(k for k, v in sub.items() if v.get("xp_type") == "air")
        plan = copy.deepcopy(self.base)
        plan["doctrine_defaults"] = {"land": ["no_such_subdoctrine", air], "space": []}
        out = [f for f in cached_lint(plan, self.game)["findings"] if f["rule"] == "doctrines.defaults"]
        errors = " ".join(f["message"] for f in out if f["severity"] == "error")
        self.assertIn("no_such_subdoctrine is not a subdoctrine", errors)
        self.assertIn(f"{air} sits on track", errors)
        self.assertIn("space is not a doctrine folder", errors)
        plan.pop("doctrine_defaults")
        warn = [f["message"] for f in cached_lint(plan, self.game)["findings"]
                if f["rule"] == "doctrines.defaults"]
        self.assertTrue(any("folder land" in m for m in warn), warn)  # land is always used

    def test_call_allies_and_gather_into(self):
        plan = copy.deepcopy(self.base)
        plan["faction"] = dict(plan.get("faction") or {}, call_allies=["ETH", "ZZZ"])
        plan.setdefault("armies", {})["gather_into"] = "No such army"
        out = cached_lint(plan, self.game)["findings"]
        calls = [f["message"] for f in out if f["rule"] == "faction.call_allies" and f["severity"] == "error"]
        self.assertTrue(any("ETH is a planned enemy" in m for m in calls), calls)
        self.assertTrue(any("ZZZ is no country tag" in m for m in calls), calls)
        self.assertTrue([f for f in out if f["rule"] == "armies.gather" and "No such army" in f["message"]])
        hint = plan["army_layout"][0]["name_hint"]
        plan["armies"]["gather_into"] = hint
        plan["faction"]["call_allies"] = "none"
        out = cached_lint(plan, self.game)["findings"]
        self.assertFalse([f for f in out if f["rule"] in ("armies.gather", "faction.call_allies")])

    def test_eval_with_game_rows(self):
        ref = self.base
        rows = eval_plan.evaluate(copy.deepcopy(ref), ref, game=self.game)
        self.assertEqual([r for r in rows if r["score"] not in (None, 1.0)], [])
        gen = copy.deepcopy(ref)
        gen["construction_plan"].insert(0, {"id": "cp00_arms_factory_550", "order": 0, "building": "arms_factory",
                                            "state": 550, "when": "1936.01.01"})
        gen["research_path"][0]["techs"].append(sorted(k for k, t in self.game.techs().items() if t["year"] == 1940)[0])
        gen["war"]["guard_states"] = [550, 559]
        gen["army_layout"] = [e for e in gen["army_layout"] if e["name_hint"] != "Jubaland guard"]
        scores = {(r["area"], r["metric"]): r["score"] for r in eval_plan.evaluate(gen, ref, game=self.game)}
        # Eritrea borders a far weaker Ethiopia that Italy attacks: no construction risk there (construction.front)
        self.assertEqual(scores[("construction", "front")], 1.0)
        for key in [("construction", "rail_first"), ("construction", "factory_infra"),
                    ("research", "past_start"), ("army", "guard_cover")]:
            self.assertLess(scores[key], 1.0, key)


def strategist(plan):
    """A seeded copy as a strategist plan: the coverage-build rules report errors."""
    plan = copy.deepcopy(plan)
    plan["_meta"] = {"version": 1, "source": "strategist"}
    return plan


@unittest.skipUnless(HAVE_GAME, f"game files not found at {GAME_DIR}")
class CoverageBuildRules(unittest.TestCase):
    """The W1-2 lint rules on seeded copies of the hand plans."""

    @classmethod
    def setUpClass(cls):
        cls.game = shared_game()
        cls.ita = strategist(load(ITA))
        cls.eth = strategist(load(ETH))

    def run_lint(self, plan, **kw):
        return cached_lint(plan, self.game, **kw)

    def hits(self, plan, rule, severity=None, text=""):
        out = self.run_lint(plan)
        return [f for f in out["findings"] if f["rule"] == rule and (severity is None or f["severity"] == severity)
                and text in f["where"] + " " + f["message"]]

    def assertHit(self, plan, rule, severity, text=""):
        found = self.hits(plan, rule, severity, text)
        self.assertTrue(found, f"no {severity} {rule} containing {text!r}: "
                               f"{[f for f in self.run_lint(plan)['findings'] if f['rule'] == rule]}")
        return found[0]

    def assertNoHit(self, plan, rule, severity=None):
        self.assertEqual(self.hits(plan, rule, severity), [])

    # -------------------------------------------------------------- severity policy
    def test_hand_source_and_flag_downgrade_only_new_rules(self):
        hand = load(ITA)
        self.assertTrue(self.hits(hand, "peace.enemies", "warning"))
        self.assertTrue(self.hits(self.ita, "peace.enemies", "error"))
        out = self.run_lint(self.ita, hand=True)
        self.assertFalse([f for f in out["findings"] if f["rule"] in lint_plan.NEW_RULES and f["severity"] == "error"])
        self.assertTrue([f for f in out["findings"] if f["rule"] == "win.goal" and f["severity"] == "error"])
        rules = set(RULE_LINE.findall(lint_plan.__doc__))
        self.assertLessEqual(lint_plan.NEW_RULES, rules)

    # -------------------------------------------------------------- coverage.checklist
    def test_coverage_checklist(self):
        plan = copy.deepcopy(self.ita)
        del plan["_coverage"]
        self.assertHit(plan, "coverage.checklist", "error", "no _coverage")
        plan = copy.deepcopy(self.ita)
        del plan["_coverage"]["c4"]
        plan["_coverage"]["c11"] = "key:research_path,templates"
        plan["_coverage"]["c26"] = "call:event_rules"
        self.assertHit(plan, "coverage.checklist", "error", "c4 (doctrine path)")
        self.assertHit(plan, "coverage.checklist", "error", "key templates is not in the plan")
        self.assertHit(plan, "coverage.checklist", "error", "plan.event_rules has no item with a call")
        self.assertHit(self.ita, "coverage.checklist", "error", "c3 (force posture")  # na: missing is a gap
        plan["_coverage"] = {c: "na: not applicable here" for c in plan["_coverage"]}
        plan["_coverage"]["c4"] = "md:plan.md section 4"
        self.assertNoHit(plan, "coverage.checklist")

    # -------------------------------------------------------------- posture.shares
    def test_posture_shares(self):
        plan = copy.deepcopy(self.ita)
        plan["force_posture"] = {"reason": "land war; CAS against an enemy without air",
                                 "phases": [{"phase": "base", "land": 60, "air": 40, "navy": 0},
                                            {"phase": "P2_tigray", "land": 50, "air": 30, "navy": 30}]}
        f = self.assertHit(plan, "posture.shares", "warning", "phases[0]")
        self.assertIn("air 0% vs 40%", f["message"])  # every Italian line is land equipment
        self.assertHit(plan, "posture.shares", "error", "land + air + navy is 110")
        plan["force_posture"]["phases"] = [{"phase": "base", "land": 100, "air": 0, "navy": 0}]
        self.assertNoHit(plan, "posture.shares")

    # -------------------------------------------------------------- navy, ports, convoys
    def test_navy_required_and_overseas(self):
        self.assertHit(self.ita, "navy.required", "error", "coastal state")
        f = self.assertHit(self.ita, "navy.overseas", "error", "550, 559, 844")
        self.assertIn("a convoy plan", f["message"])
        plan = copy.deepcopy(self.ita)
        plan["navy"] = {"posture": "coastal", "reason": "no naval enemy; escort the Red Sea convoys"}
        plan["sea_transfer"] = {"convoys": 40, "ports": [550, 559]}
        self.assertNoHit(plan, "navy.required")
        self.assertNoHit(plan, "navy.overseas")
        self.assertNoHit(self.eth, "navy.required")  # landlocked at the start
        self.assertNoHit(self.eth, "navy.overseas")

    def test_port_convoys(self):
        f = self.assertHit(self.ita, "supply.port_convoys", "error", "by sea")
        self.assertIn("0.25 convoys per supply", f["message"])
        plan = copy.deepcopy(self.ita)
        plan["construction_plan"].append({"id": "cp98_naval_base_158", "building": "naval_base", "state": 158,
                                          "province": 11786, "when": "1936.01.01"})
        self.assertHit(plan, "supply.port_convoys", "error", "builds a port in state(s) 158")
        plan["manage"] = {"convoys_free": 0.2}
        self.assertNoHit(plan, "supply.port_convoys")
        plan = copy.deepcopy(self.ita)
        plan["production"].append({"equipment": "convoy_1", "factories": 2})
        self.assertNoHit(plan, "supply.port_convoys")

    # -------------------------------------------------------------- construction.hub_cost
    def test_day_one_hub_in_an_infrastructure_0_state_is_an_error(self):
        plan = copy.deepcopy(self.eth)
        plan["construction_plan"].append({"id": "cp99_supply_node_835", "building": "supply_node", "state": 835,
                                          "when": "1936.01.01"})
        f = self.assertHit(plan, "construction.hub_cost", "error", "cp99")
        self.assertIn("about 2000 days", f["message"])  # 20000 / (2 civs x 5 x 1.0)
        self.assertIn("infrastructure 0", f["message"])
        self.assertIn("plan horizon 1938.01.01", f["message"])

    def test_hub_names_the_railway_and_port_alternatives(self):
        plan = copy.deepcopy(self.ita)
        plan["construction_plan"].insert(0, {"id": "cp01_supply_node_559", "building": "supply_node", "state": 559,
                                             "province": 2020, "when": "1936.01.01"})
        f = self.assertHit(plan, "construction.hub_cost", "warning", "cp01")
        self.assertIn("about 286 days", f["message"])  # 10 free civs, infrastructure 2
        self.assertIn("port alternative: naval_base", f["message"])
        self.assertIn("3.3 vs 2.8", f["message"])
        plan = copy.deepcopy(self.ita)
        plan["construction_plan"].append({"id": "cp05_supply_node_842", "building": "supply_node", "state": 842,
                                          "province": 2072, "when": "state_fully_controlled:842"})
        f = self.assertHit(plan, "construction.hub_cost", "error", "cp05")
        self.assertIn("about 400 days", f["message"])
        self.assertIn("plan horizon 1937.01.01", f["message"])

    # -------------------------------------------------------------- air.base_capacity
    def test_air_base_capacity(self):
        self.assertNoHit(self.ita, "air.base_capacity")  # 120 planes, Eritrea level 3 = 600
        plan = copy.deepcopy(self.ita)
        plan["air_plan"][0]["count"] = 600
        self.assertHit(plan, "air.base_capacity", "warning", "state 550")

    # -------------------------------------------------------------- supply.overdrawn
    def test_supply_overdrawn(self):
        self.assertNoHit(self.ita, "supply.overdrawn")
        plan = copy.deepcopy(self.ita)
        plan.setdefault("manage", {})["overdrawn_floor"] = 20
        self.assertHit(plan, "supply.overdrawn", "warning", "attrition starts")
        plan["manage"]["overdrawn_floor"] = 0.4
        self.assertNoHit(plan, "supply.overdrawn")

    # -------------------------------------------------------------- navy.shape
    def test_navy_shape(self):
        self.assertNoHit(self.ita, "navy.shape")
        plan = copy.deepcopy(self.ita)
        plan["navy"] = {"posture": "coastal", "reserve": ["Old"],
                        "fleets": [{"fleet": "A", "merge": True, "task_force_max": 10, "task_forces": ["X"]},
                                   {"fleet": "B", "task_forces": ["x", "Old"]}]}
        self.assertHit(plan, "navy.shape", "error", "merge and task_force_max")
        self.assertHit(plan, "navy.shape", "error", "planned into 'A'")
        self.assertHit(plan, "navy.shape", "error", "into the reserve")

    # -------------------------------------------------------------- air.deploy
    def test_air_deploy(self):
        self.assertNoHit(self.ita, "air.deploy")
        plan = copy.deepcopy(self.ita)
        plan["air_plan"][0]["deploy"] = True
        plan["air_plan"][0].pop("base_state", None)
        plan["air_plan"][0].pop("base_region", None)
        self.assertHit(plan, "air.deploy", "error", "no base")
        plan["air_plan"][0]["follow_region"] = True
        self.assertNoHit(plan, "air.deploy", "error")
        plan["air_plan"][0].pop("airframe", None)
        plan["air_plan"][0]["wing"] = "1. Stormo"
        self.assertHit(plan, "air.deploy", "error", "needs `airframe`")
        plan = copy.deepcopy(self.ita)
        plan["air_plan"][0]["deploy"] = {"min_planes": 40}
        plan["air_plan"][0]["base_state"] = 842  # no air base there at the start
        self.assertHit(plan, "air.deploy", "warning", "base_state 842")

    # -------------------------------------------------------------- templates
    def test_templates(self):
        plan = copy.deepcopy(self.ita)
        plan["templates"] = [
            {"id": "tiny", "name": "Tiny", "regiments": [["infantry", "infantry"]], "support": [], "role": "line"},
            {"id": "tanks", "name": "Tanks", "regiments": [["modern_armor"] * 5, ["modern_armor"] * 5],
             "support": [], "role": "armour", "xp": 60},
            {"id": "garr", "name": "Garrison", "regiments": ["cavalry", "cavalry"], "support": ["military_police"],
             "role": "garrison"},
        ]
        f = self.assertHit(plan, "army.width_terrain", "error", "templates[0] tiny")
        self.assertIn("mountain", f["message"])  # the highland terrain mix of the theatre
        self.assertFalse([f for f in self.hits(plan, "army.width_terrain") if "garr" in f["where"]])
        what = "modern_armor equipment modern_tank_chassis"  # armour battalions come with their chassis
        self.assertHit(plan, "templates.equipment", "error", what)
        self.assertHit(plan, "templates.xp", "error", "no xp_budget")
        plan["xp_budget"] = {"army": [{"id": "x1", "cost": 50, "purpose": "template", "ref": "template:tanks"}]}
        self.assertHit(plan, "templates.xp", "warning", "budgets 50 XP")
        arche = derive.equipment_archetypes(self.game)
        tech = sorted(t for t, m in derive.tech_meta(self.game).items()
                      if any(arche.get(e, e) == "modern_tank_chassis" for e in m["enables"]))[0]
        plan["research_path"][2]["techs"].append(tech)  # planned for 1938, after the template's 1936
        self.assertFalse(self.hits(plan, "templates.equipment", "error", what))
        self.assertHit(plan, "templates.equipment", "warning", f"{what} needs {tech}")

    # -------------------------------------------------------------- politics.law_gates
    def test_law_gates(self):
        f = self.assertHit(self.ita, "politics.law_gates", "error", "war_economy")
        self.assertIn("war_support > 0.5", f["message"])
        plan = copy.deepcopy(self.ita)
        plan["politics"][0]["when"] = "war_support > 0.5"
        self.assertNoHit(plan, "politics.law_gates", "error")
        self.assertNoHit(plan, "politics.law_gates", "warning")
        # the gate's enemy-industry branch (ic_ratio > 0.4) is named as a way in
        self.assertHit(plan, "politics.law_gates", "info", "industry_ratio:<enemy> > 0.4")
        plan["politics"][0]["when"] = {"all": ["war_support > 0.5", "industry_ratio:ETH > 0.4"]}
        self.assertNoHit(plan, "politics.law_gates")
        plan["politics"][0]["when"] = {"all": ["1936.03.01", "stability >= 0.5"]}
        self.assertHit(plan, "politics.law_gates", "warning", "does not test war_support > 0.5")

    # -------------------------------------------------------------- diplomacy.incoming
    def test_incoming_rules(self):
        plan = copy.deepcopy(self.ita)
        plan["faction"] = {"join": "GER"}
        plan["incoming_proposals"] = [
            {"class": "lend_lease_request", "answer": "accept"},
            {"class": "lend_lease_request", "from": ["SPR"], "answer": "refuse"},
            {"class": "any", "answer": "refuse", "when": "war_support > 0.5"},
            {"class": "guarantee", "from": ["XQZ"], "answer": "accept"},
        ]
        found = [f for f in self.run_lint(plan)["findings"] if f["rule"] == "diplomacy.incoming"]
        got = {(f["severity"], f["where"]) for f in found}
        self.assertIn(("warning", "incoming_proposals[0]"), got)   # accepts every lend-lease request
        self.assertIn(("warning", "incoming_proposals[1]"), got)   # never reached after [0]
        self.assertIn(("error", "incoming_proposals[2]"), got)     # refuses the invitation faction.join wants
        self.assertIn(("error", "incoming_proposals[3]"), got)     # XQZ is no tag
        plan["incoming_proposals"] = [{"class": "lend_lease_request", "from": ["SPR"], "answer": "accept"},
                                      {"class": "any", "answer": "player"}]
        self.assertNoHit(plan, "diplomacy.incoming")

    # -------------------------------------------------------------- occupation.law_shown
    def test_occupation_law_shown(self):
        plan = copy.deepcopy(self.ita)
        plan["occupation"] = {"default_law": "autonomous_occupation",
                              "ladder": ["foreign_civilian_oversight", "brutally_oppressive_occupation"]}
        found = [f for f in self.run_lint(plan)["findings"] if f["rule"] == "occupation.law_shown"]
        # Italy is fascist at the start: the democratic law is not offered, the fascist one is
        self.assertEqual([f["where"] for f in found], ["occupation.default_law"], found)
        self.assertIn("has_government", found[0]["message"])

    # -------------------------------------------------------------- occupation and peace
    def test_occupation_and_peace(self):
        f = self.assertHit(self.ita, "occupation.required", "error", "163, 550, 559, 844 resist")
        self.assertIn("conquers 271", f["message"])
        self.assertHit(self.eth, "occupation.required", "error", "conquers 550, 559, 844")
        self.assertHit(self.ita, "peace.enemies", "error", "ETH")
        plan = copy.deepcopy(self.ita)
        plan["occupation"] = {"default_law": "military_governor_occupation", "harsher_at_resistance": 50}
        plan["peace"] = {"take": [271, 842, 843]}
        self.assertNoHit(plan, "occupation.required")
        self.assertNoHit(plan, "peace.enemies")

    # -------------------------------------------------------------- manage.thresholds
    def test_manage_thresholds(self):
        self.assertHit(self.ita, "manage.thresholds", "error", "no manage key")
        plan = copy.deepcopy(self.ita)
        plan["manage"] = {}
        self.assertNoHit(plan, "manage.thresholds")
        out = self.run_lint(plan)
        self.assertEqual(out["facts"]["manage"]["stability_floor"], 0.5)
        plan["manage"] = {"off": ["stability", "fuel"], "stability_floor": 0.4, "fuel_floor": 0.2,
                          "convoys_free": 0.2}
        self.assertHit(plan, "manage.thresholds", "warning", "rule stability is in manage.off")
        self.assertHit(plan, "manage.thresholds", "warning", "rule fuel is in manage.off")
        # the convoy and fuel rules run now: no "not run by the executor yet" for their thresholds
        self.assertFalse([f for f in self.run_lint(plan)["findings"]
                          if f["rule"] == "manage.thresholds" and "not run by the executor" in f["message"]
                          and f["where"] in ("manage.fuel_floor", "manage.convoys_free")])

    # -------------------------------------------------------------- manage.convoys / manage.fuel
    def test_convoy_rule_must_be_able_to_build_convoys(self):
        plan = copy.deepcopy(self.ita)  # supplies an overseas army by sea
        plan["manage"] = {"convoys_free": 0.2}
        self.assertNoHit(plan, "manage.convoys")
        plan["manage"] = {"convoys_free": 0}
        self.assertHit(plan, "manage.convoys", "error", "manage.convoys_free is 0")
        plan["manage"] = {"off": ["convoys"]}
        self.assertHit(plan, "manage.convoys", "error", "convoys is in manage.off")
        plan["production"].append({"equipment": "convoy_1", "factories": 2})
        self.assertNoHit(plan, "manage.convoys")  # a convoy line builds them
        self.assertNoHit(self.eth, "manage.convoys")  # no sea supply

    def test_fuel_floor_against_the_penalty_ratio_and_imports(self):
        plan = copy.deepcopy(self.ita)
        plan["manage"] = {"fuel_floor": 0.3}
        plan["auto_import"] = {"budget": 3}
        self.assertNoHit(plan, "manage.fuel")
        plan["manage"] = {"fuel_floor": 0.1}
        self.assertHit(plan, "manage.fuel", "warning", "FUEL_PENALTY_START_RATIO 0.25")
        plan["manage"] = {"fuel_floor": 30}  # a percent
        plan["auto_import"] = False
        f = self.assertHit(plan, "manage.fuel", "warning", "allows no import")
        self.assertNotIn("PENALTY", f["message"])
        plan["manage"]["off"] = ["fuel"]
        self.assertNoHit(plan, "manage.fuel")

    # -------------------------------------------------------------- contingency.stall
    def test_a_contingency_phase_that_attacks_nothing_and_never_ends_fails(self):
        plan = copy.deepcopy(self.ita)
        plan["phases"] = list(plan.get("phases") or []) + [
            {"id": "PC_retake", "overrides": {"war": {"axes": []}}}]
        plan["contingencies"] = [{"id": "c_lost", "when": "at_war_with:ETH", "phase": "PC_retake"}]
        self.assertHit(plan, "contingency.stall", "error", "PC_retake")
        plan["phases"][-1]["exit"] = "date >= 1936.06.01"
        self.assertNoHit(plan, "contingency.stall")

    # -------------------------------------------------------------- predicates.unreadable
    def test_goal_on_an_always_unknown_atom_warns(self):
        plan = copy.deepcopy(self.ita)
        plan["goal"] = {"predicates": ["mission_days:ITA_missiolini_conquer_ethiopia > 0",
                                       {"any": ["vp_share:ETH < 0.2", "mission_days:ITA_missiolini_conquer_ethiopia > 0"]}],
                        "deadline": "1936.12.22"}
        plan["checkpoints"] = [{"id": "esc", "by": "1936.06.01", "must": ["var:ITA_escalation < 4"]}]
        f = self.assertHit(plan, "predicates.unreadable", "warning", "goal.predicates[0]")
        self.assertIn("mission_days", f["message"])
        self.assertHit(plan, "predicates.unreadable", "warning", "checkpoints[0].must[0]")
        self.assertFalse(self.hits(plan, "predicates.unreadable", None, "goal.predicates[1]"))  # any[] with a readable atom

    # -------------------------------------------------------------- conquest.mandatory, peaceful route
    def test_goal_state_of_a_country_not_fought_is_a_warning(self):
        plan = copy.deepcopy(self.ita)
        plan["goal"] = dict(plan.get("goal") or {}, predicates=["capitulated:ETH", "state_controller:16=ITA"])
        f = self.assertHit(plan, "conquest.mandatory", "warning", "vp_targets")
        self.assertIn("does not fight", f["message"])
        self.assertFalse([x for x in self.hits(plan, "conquest.mandatory", "error", "vp_targets")
                          if "state 16" in x["message"]])

    # -------------------------------------------------------------- research.idle
    def test_idle_research_slots_with_the_fallback_off_fail(self):
        plan = copy.deepcopy(self.ita)
        first = plan["research_path"][0]
        first["techs"] = first["techs"][:2]
        plan["research_fallback"] = False
        f = self.assertHit(plan, "research.idle", "error", "research_path")
        self.assertIn("nothing planned", f["message"])
        plan["research_fallback"] = True
        f = self.assertHit(plan, "research.idle", "error", "research_path")
        self.assertIn("no plan", f["message"])
        self.assertFalse(self.hits(self.ita, "research.idle", None, "research_path"))

    def test_a_slot_held_for_a_named_tech_is_good_play(self):
        # a deliberate gap (a bonus about to land, a re-order) is right when the plan names what it waits for;
        # it excuses the slot-days it waits, not any amount, and a wait past the banked days warns
        plan = copy.deepcopy(self.ita)
        facts = cached_lint(plan, self.game)["facts"]["research"]
        first = plan["research_path"][0]
        dropped = first["techs"][-1]
        first["techs"] = first["techs"][:-1]
        plan["research_priority"] = (plan.get("research_priority") or []) + [dropped]
        out = cached_lint(plan, self.game)
        unplanned = out["facts"]["research"]["idle_share"]
        self.assertGreaterEqual(unplanned, facts["idle_share"])
        plan["research_waits"] = [{"tech": dropped, "slot": 0, "days": 400, "why": "the focus bonus lands on it"}]
        self.assertFalse(self.hits(plan, "research.idle", "error", "research_path"))
        self.assertHit(plan, "research.idle", "warning", "research_waits[0]")  # 400 days bank only 30
        plan["research_waits"] = [{"tech": "not_a_planned_tech", "why": "x"}]
        self.assertHit(plan, "research.idle", "error", "research_waits[0]")
        plan["research_waits"] = [{"tech": dropped}]
        self.assertHit(plan, "research.idle", "error", "research_waits[0]")  # no reason

    def test_any_idle_slot_time_fails_while_in_time_techs_remain(self):
        # a plan that leaves under a quarter of the slot time empty still wastes it when the country has
        # in-time techs it does not list
        base = cached_lint(self.ita, self.game)["facts"]["research"]
        self.assertLessEqual(base["idle_share"], lint_plan.RESEARCH_IDLE_SLACK)
        plan = copy.deepcopy(self.ita)
        first = plan["research_path"][0]
        for n in range(len(first["techs"]) - 1, 1, -1):
            first["techs"] = first["techs"][:n]
            facts = cached_lint(plan, self.game)["facts"]["research"]
            if facts["idle_share"] > lint_plan.RESEARCH_IDLE_SLACK:
                break
        self.assertLess(facts["idle_share"], 0.25)
        self.assertGreater(facts["unlisted_in_time"], 0)
        f = self.assertHit(plan, "research.idle", "error", "research_path")
        self.assertIn("in-time techs are not listed", f["message"])
        lt = lint_plan.Lint(plan, self.game)
        spare = lt.unlisted_in_time_techs(1936)
        self.assertIn("interwar_antitank", spare)
        listed = {t for b in plan["research_path"] for t in b["techs"]} | set(plan.get("research_priority") or [])
        self.assertFalse(listed & set(spare))
        # the industry branch not taken stays closed, with what stands behind it
        self.assertFalse([t for t in lt.unlisted_in_time_techs(1937) if t.startswith("dispersed_industry")])
        # no naval tech is offered to a plan that lists none (Man the Guns folder names included)
        folders = {t: (lint_plan.researchmod.techs(lt.world)[t]["folders"] or [""])[0] for t in spare}
        self.assertFalse([t for t, f in folders.items() if lint_plan.folder_family(f) == "naval"])

    def test_folder_family(self):
        fam = lint_plan.folder_family
        self.assertEqual([fam(f) for f in ("naval_folder", "mtgnavalfolder", "mtgnavalsupportfolder")], ["naval"] * 3)
        self.assertEqual([fam(f) for f in ("air_techs_folder", "bba_air_techs_folder")], ["air", "air"])
        self.assertEqual([fam(f) for f in ("industry_folder", "infantry_folder", "nsb_armour_folder", "")], [None] * 4)

    # -------------------------------------------------------------- conquest.skipped_near
    def test_near_vp_province_left_untaken_warns(self):
        plan = copy.deepcopy(self.ita)
        plan["vp_targets"] = [e for e in plan["vp_targets"] if e.get("province") != 1984]
        f = self.assertHit(plan, "conquest.skipped_near", "warning", "province 1984")
        self.assertIn("never targeted", f["message"])
        self.assertFalse(self.hits(self.ita, "conquest.skipped_near", None, "province 1984"))

    # -------------------------------------------------------------- production.factories: two pools
    def test_dockyard_lines_count_against_dockyards(self):
        base = cached_lint(self.ita, self.game)
        mils, docks = base["facts"]["military_factories"]["start"], base["facts"]["dockyards"]["start"]
        self.assertEqual(mils, 20)
        self.assertGreater(docks, 7)
        self.assertNoHit(self.ita, "production.factories")
        # a convoy line on 7 dockyards takes no military factory
        plan = copy.deepcopy(self.ita)
        plan["production"].append({"equipment": "convoy_1", "factories": 7})
        self.assertNoHit(plan, "production.factories")
        lt = lint_plan.Lint(plan, self.game)
        self.assertEqual(lt.pool_lines(derive.day("1936.1.1"))["dockyards"], {"convoy_1": 7})
        # more dockyards than the country has is its own finding
        plan["production"][-1]["factories"] = docks + 1
        f = self.assertHit(plan, "production.factories", "error", "dockyards allocated")
        self.assertIn(f"has {docks} dockyards at the start", f["message"])
        self.assertNotIn("military factories", f["message"])
        # and land lines are still held to the military factories
        over = copy.deepcopy(self.ita)
        over["production"].append({"equipment": "infantry_equipment_1", "factories": mils + 1})
        f = self.assertHit(over, "production.factories", "error", "military factories allocated")
        self.assertIn(f"has {mils} military factories at the start", f["message"])

    def test_dated_lines_are_held_to_the_forecast_military_factories(self):
        plan = copy.deepcopy(self.ita)
        lt = lint_plan.Lint(plan, self.game)
        lt.run()
        d = derive.day("1937.6.1")
        mil = lt.military_on(d)
        self.assertIsNotNone(mil)
        used = sum(lt.pool_lines(d)["military"].values())
        plan["production"].append({"equipment": "infantry_equipment_1", "factories": int(mil) - used + 3,
                                   "from": "1937.6.1"})
        f = self.assertHit(plan, "production.factories", "error", "the economy forecast gives")
        self.assertIn("production_priority", f["message"])

    # -------------------------------------------------------------- production remove / replace
    def test_production_remove(self):
        plan = copy.deepcopy(self.ita)
        plan["production"].append({"equipment": "infantry_equipment_1", "remove": True, "from": "1936.06.01"})
        plan["production"].append({"equipment": "support_equipment_1", "replace": "infantry_equipment_1",
                                   "from": "1936.06.01"})
        # the executor runs both: neither warns that it is not read
        self.assertFalse(self.hits(plan, "production.replace", None, "production[4]"))
        self.assertFalse(self.hits(plan, "production.replace", None, "not read"))
        naval = copy.deepcopy(self.ita)
        naval["production"].append({"equipment": "ship_hull_light_1", "remove": True})
        last = "production[%d]" % (len(naval["production"]) - 1)
        # the start Maestrale lines hold destroyers 60-70% built: production.in_progress
        self.assertHit(naval, "production.in_progress", "error", last)
        lt = lint_plan.Lint(plan, self.game)
        lines = lt.active_lines(derive.day("1936.07.01"))
        self.assertEqual(lines, {"artillery_equipment_1": 4, "infantry_equipment_1": 2, "motorized_equipment_1": 5})

    def test_production_replace(self):
        base = copy.deepcopy(self.ita)
        base["research_priority"] = list(base.get("research_priority") or []) + ["improved_infantry_weapons"]
        n = len(base["production"])

        def with_entry(entry):
            plan = copy.deepcopy(base)
            plan["production"].append(entry)
            return plan
        where = "production[%d]" % n
        # a start line moved to the next tier: runnable, no finding
        self.assertFalse(self.hits(with_entry({"equipment": "infantry_equipment_1", "replace": "infantry_equipment_2",
                                               "from": "1937.01.01"}), "production.replace", None, where))
        f = self.assertHit(with_entry({"equipment": "infantry_equipment_1", "replace": "no_such_gun"}),
                           "production.replace", "error", where)
        self.assertIn("unknown equipment no_such_gun", f["message"])
        self.assertHit(with_entry({"equipment": "infantry_equipment_1", "replace": "infantry_equipment_1"}),
                       "production.replace", "error", "own equipment")
        self.assertHit(with_entry({"equipment": "infantry_equipment_1", "replace": "infantry_equipment_2",
                                   "remove": True}), "production.replace", "error", "both removes")
        # a tech nothing in the plan researches
        f = self.assertHit(with_entry({"equipment": "infantry_equipment_1", "replace": "infantry_equipment_3"}),
                           "production.replace", None, where)
        self.assertIn("none at the start or in the research plan", f["message"])
        # no line of that equipment to replace
        self.assertHit(with_entry({"equipment": "anti_air_equipment_2", "replace": "anti_air_equipment_3"}),
                       "production.replace", "warning", "the replace waits")
        self.assertHit(with_entry({"equipment": "infantry_equipment_1", "replace": "infantry_equipment_2",
                                   "switch_at_cover_days": False}),
                       "production.replace", "warning", "keeps building for good")

    def test_designs_decommission(self):
        plan = copy.deepcopy(self.ita)
        plan["designs"] = [{"id": "l2", "kind": "tank", "base": "light_tank_chassis_2", "name": "L6/40 b",
                            "production": "light_tank_chassis_1", "decommission": ["L3/35"]}]
        self.assertNoHit(plan, "designs.decommission")
        bad = copy.deepcopy(plan)
        bad["designs"][0]["decommission"] = ["L6/40 b"]
        self.assertHit(bad, "designs.decommission", "error", "own design")
        bad = copy.deepcopy(plan)
        del bad["designs"][0]["name"]
        self.assertHit(bad, "designs.decommission", "error", "needs the item's `name`")
        bad = copy.deepcopy(plan)
        bad["production"].append({"equipment": "light_tank_chassis_1", "design": "L3/35"})
        self.assertHit(bad, "designs.decommission", "error", "still puts on a line")
        idle = copy.deepcopy(plan)
        del idle["designs"][0]["production"]
        self.assertHit(idle, "designs.decommission", "warning", "waits for such a line for good")

    # -------------------------------------------------------------- wave-2 executor keys
    def test_army_group_marshals_and_navy_admirals(self):
        plan = copy.deepcopy(self.ita)
        # Graziani and Badoglio are field marshals of ITA (Guillet commands before his focus shows him)
        self.assertEqual([f["where"] for f in self.hits(plan, "army.generals", "warning")], ["army_layout[3]"])
        plan["army_group"] = [{"id": "ao", "armies": ["North strike (Army 1)", "North guard"],
                               "marshal": ["Nobody Atall", "Ettore Bastico"]},
                              {"id": "south", "armies": ["South (Army 2)", "South guard"], "marshal": "Giovanni Messe"}]
        plan["navy"] = {"posture": "coastal",
                        "fleets": [{"fleet": "Comando Navale Mar Rosso", "admiral": "Rodolfo Graziani"},
                                   {"fleet": "Comando Navale Libia", "admiral": "Inigo Campioni"}],
                        "admirals": {"Comando Navale Sicilia": "Inigo Campioni"}}
        self.assertHit(plan, "army.generals", "error", "army_group[0].marshal[0] 'Nobody Atall' is not a commander")
        f = self.assertHit(plan, "army.generals", "info", "army_group[0].marshal[1]")
        self.assertIn("promotes him", f["message"])  # a corps commander: the tool promotes him, no error
        self.assertFalse(self.hits(plan, "army.generals", "error", "army_group[0].marshal[1]"))
        self.assertHit(plan, "army.generals", "error", "Giovanni Messe commands more than one army")  # layout + group
        self.assertHit(plan, "army.generals", "error", "navy.fleets[0].admiral 'Rodolfo Graziani'")
        self.assertHit(plan, "army.generals", "error", "Inigo Campioni commands more than one fleet")
        self.assertFalse(self.hits(plan, "army.generals", "error", "navy.fleets[1].admiral 'Inigo Campioni' (I"))

    def test_hold_post_outside_the_guard_states_warns(self):
        plan = copy.deepcopy(self.ita)
        plan["hold_targets"] = [{"id": "h", "army": "South guard", "provinces": [11014]}]  # Jubaland, not 559
        f = self.assertHit(plan, "army.guards", "warning", "hold_targets[0] h")
        self.assertIn("border state(s) 559 lose that guard", f["message"])
        plan["hold_targets"] = [{"id": "h", "army": "South guard", "provinces": [2020, 1964]}]  # inside Somaliland
        self.assertNoHit(plan, "army.guards", "warning")


@unittest.skipUnless(HAVE_GAME, f"game files not found at {GAME_DIR}")
class TacticsRules(unittest.TestCase):
    """The tactics-research rules, each on a seeded copy of a hand plan (as a strategist plan, so errors
    stay errors)."""

    @classmethod
    def setUpClass(cls):
        cls.game = shared_game()
        cls.ita = strategist(load(ITA))
        cls.eth = strategist(load(ETH))

    def hits(self, plan, rule, severity=None, text="", **kw):
        out = cached_lint(plan, self.game, **kw)
        return [f for f in out["findings"] if f["rule"] == rule and (severity is None or f["severity"] == severity)
                and text in f["where"] + " " + f["message"]]

    def assertHit(self, plan, rule, severity, text="", **kw):
        found = self.hits(plan, rule, severity, text, **kw)
        self.assertTrue(found, f"no {severity} {rule} containing {text!r}: {self.hits(plan, rule, **kw)}")
        return found[0]

    def assertNoHit(self, plan, rule, severity=None, text="", **kw):
        self.assertEqual(self.hits(plan, rule, severity, text, **kw), [])

    def plan(self, **changes):
        plan = copy.deepcopy(self.ita)
        plan.update(copy.deepcopy(changes))
        return plan

    def test_defense_lines_need_the_army_out_of_the_war_step(self):
        line = {"id": "v", "army": "Armata del Nord", "kind": "fallback", "states": [842]}
        plan = self.plan(defense_lines=[line])
        plan.setdefault("war", {})["reserve"] = []
        self.assertHit(plan, "orders.defense_reserve", "warning", "not in war.reserve")
        plan["war"]["reserve"] = ["Armata del Nord"]
        self.assertNoHit(plan, "orders.defense_reserve")
        plan["defense_lines"][0]["settings"] = ["ports"]
        self.assertHit(plan, "orders.defense_reserve", "warning", "ignores them")
        plan["defense_lines"][0]["kind"] = "area_defense"
        self.assertNoHit(plan, "orders.defense_reserve")
        # the fallback and area-defence tools are built: no gap shows for the plan key
        self.assertFalse(self.hits(plan, "gap.blocked", "warning", "defense_lines"))

    # -------------------------------------------------------------- capitulation aim and vp selection
    SK_TARGETS = [  # the 1114e pass-2 strategist list: every target in the order the plan took them, 26 VP
        (13238, 842), (13237, 842), (12812, 835), (2072, 842), (5097, 843), (1984, 841), (7980, 835), (5010, 271),
        (8036, 836), (13249, 835), (10775, 836), (13246, 837), (8019, 837), (13247, 837), (13242, 840)]

    def capitulation_plan(self, targets, aim=26, levers=None, **cap):
        plan = self.plan(vp_targets=[dict({"province": t[0], "state": t[1]}, **({"path": t[2]} if len(t) > 2 else {}))
                                     for t in targets])
        plan["goal"] = {"predicates": ["capitulated:ETH"]}
        plan.pop("surrender_goal", None)
        if aim is not None:
            plan["goal"]["capitulation"] = dict(cap, enemy="ETH", vp_needed=aim, levers=levers if levers is not None else [
                {"lever": "war_support", "use": False, "why": "aims at the unlowered threshold"},
                {"lever": "collaboration_government", "use": False, "why": "aims at the unlowered threshold"}])
        out = cached_lint(plan, self.game)
        for e, r in zip(plan["vp_targets"], out["facts"]["vp_selection"]["plan"]):
            e["running_vp"] = r["running_vp"]
        return plan

    def reference_plan(self, ref, **kw):
        return self.capitulation_plan([(r["province"], r["state"], r["path"][:-1]) for r in ref], **kw)

    def selection(self, plan, rule="conquest.vp_selection"):
        return [f for f in cached_lint(plan, self.game)["findings"] if f["rule"] == rule and f["severity"] == "error"]

    def test_vp_selection(self):
        sk = self.capitulation_plan(self.SK_TARGETS, aim=None)
        self.assertTrue(any("states no aim" in f["message"] for f in self.selection(sk)))
        sk = self.capitulation_plan(self.SK_TARGETS)
        bad = self.selection(sk)
        # Dessie (1 VP, cost 9) is taken before Gondar (2 VP, cost 4, one step from Eritrea)
        self.assertTrue(any("5097" in f["where"] and "order: 1984" in f["message"] for f in bad), bad)
        facts = cached_lint(sk, self.game)["facts"]["vp_selection"]
        ref = facts["reference"]
        # FAIR: enemy division positions are private, so no garrison term
        self.assertIn("no garrison term", facts["method"])
        self.assertEqual({r["garrison"] for r in ref}, {0})
        meta = copy.deepcopy(sk)
        meta.setdefault("_meta", {})["mode"] = "meta"
        self.assertIn("enemy start divisions", cached_lint(meta, self.game)["facts"]["vp_selection"]["method"])
        self.assertGreaterEqual(ref[-1]["running_vp"], 26)
        fixed = self.reference_plan(ref)
        self.assertEqual(self.selection(fixed), [])
        self.assertEqual(self.selection(fixed, "conquest.levers"), [])
        # a target past the aim the others do not need
        extra = copy.deepcopy(fixed)
        extra["vp_targets"].append({"province": 8019, "state": 837, "running_vp": ref[-1]["running_vp"] + 1})
        self.assertTrue(any("not needed" in f["message"] for f in self.selection(extra)))
        extra["vp_targets"][-1]["reserve"] = True
        self.assertEqual(self.selection(extra), [])
        # running totals must be the VP held after each target
        wrong = copy.deepcopy(fixed)
        wrong["vp_targets"][0]["running_vp"] += 1
        self.assertTrue(any("running_vp" in f["message"] for f in self.selection(wrong)))

    def test_a_target_that_closes_a_pocket_is_kept_as_info(self):
        # a mid-war plan took two Channel ports that close a pocket and was told to take cheaper points instead:
        # the price counts route and supply, not the armies a closed pocket destroys
        sk = self.capitulation_plan(self.SK_TARGETS)
        self.assertTrue(any("5097" in f["where"] for f in self.selection(sk)))
        row = next(e for e in sk["vp_targets"] if e["province"] == 5097)
        row["closes_pocket"] = "the enemy armies north of the road"
        out = cached_lint(sk, self.game)["findings"]
        self.assertFalse(any("5097" in f["where"] for f in out if f["rule"] == "conquest.vp_selection"
                             and f["severity"] == "error"))
        self.assertTrue(any("5097" in f["where"] and "pocket it closes" in f["message"] for f in out
                            if f["rule"] == "conquest.vp_selection" and f["severity"] == "info"))

    def test_stock_beyond_the_shortfall_covers_losses(self):
        # a save with 77,000 rifles in store was read as 107 short: the stock beyond the divisions' shortfall was
        # discarded before the losses were counted
        from hoi4facts import start_snapshot

        def balance(stock):
            snap = {"format": start_snapshot.FORMAT, "version": 1, "tag": "ITA", "date": "1936.1.1",
                    "stockpile": {"infantry_equipment_1": stock}}
            out = cached_lint(copy.deepcopy(self.ita), self.game, snapshot=snap)
            return out["facts"]["equipment_balance"]["families"]["infantry_equipment"]

        low, high = balance(0), balance(200000)
        self.assertEqual(high["end_balance"] - low["end_balance"], 200000)
        self.assertGreater(high["start_stock_beyond_need"], 0)

    def test_capitulation_levers(self):
        ref = cached_lint(self.capitulation_plan(self.SK_TARGETS), self.game)["facts"]["vp_selection"]["reference"]
        targets = [(r["province"], r["state"], r["path"][:-1]) for r in ref]
        out = cached_lint(self.capitulation_plan(targets), self.game)
        rows = {r["lever"]: r for r in out["facts"]["capitulation_levers"]}
        self.assertEqual(rows["war_support"]["effect_vp"], 10)  # 26 at 50% war support, 16 at 0%
        collab = rows["operation_collaboration_government"]
        self.assertEqual(collab["timeline_days"], {"agency": 30, "recruit": 30, "network": 125, "operation": 90})
        self.assertEqual(collab["earliest_ready"], "1936.10.03")
        self.assertFalse(collab["tool_gap"])  # hoi4_operation_start carries it
        # no lever listed
        plan = self.capitulation_plan(targets, levers=[])
        self.assertEqual(len(self.selection(plan, "conquest.levers")), 2)
        # an aim at the start war support needs a used war support lever
        plan = self.capitulation_plan(targets, aim=22, war_support=0.3)
        self.assertTrue(any("no used war_support lever" in f["message"] for f in self.selection(plan)))
        self.assertTrue(any("not needed" in f["message"] for f in self.selection(plan)))
        plan = self.capitulation_plan(targets, aim=21, war_support=0.3)
        self.assertTrue(any("asks 22" in f["message"] for f in self.selection(plan)))
        # the collaboration operation used: the intelligence key and the operations entry
        used = [{"lever": "war_support", "use": True, "start": "1936.1.1", "cost": "casualties, propaganda",
                 "effect_vp": 4},
                {"lever": "collaboration_government", "use": True, "start": "1936.1.1", "ready_by": "1936.10.3",
                 "cost": "2 operatives, 1000 rifles, 200 support, 10 civilian factories for 60 days", "effect_vp": 1}]
        plan = self.capitulation_plan(targets, levers=used, war_support=0.3, collaboration=0.3)
        msgs = [f["message"] for f in self.selection(plan, "conquest.levers")]
        self.assertFalse(any("set tool_gap" in m for m in msgs), msgs)
        self.assertTrue(any("needs intelligence.agency" in m for m in msgs), msgs)
        self.assertTrue(any("no intelligence.operations entry" in m for m in msgs), msgs)
        plan["intelligence"] = {"agency": True, "upgrades": ["upgrade_training_centers"], "operatives": [
            {"mission": "build_intel_network", "state_id": 271}, {"mission": "build_intel_network", "state_id": 840}]}
        msgs = [f["message"] for f in self.selection(plan, "conquest.levers")]
        self.assertEqual(len(msgs), 1, msgs)
        self.assertIn("no intelligence.operations entry", msgs[0])
        plan["intelligence"]["operatives"] = 2
        plan["intelligence"]["networks"] = [{"target": "ETH"}]
        plan["intelligence"]["operations"] = [{"operation": "operation_collaboration_government", "target": "ETH"}]
        self.assertEqual(self.selection(plan, "conquest.levers"), [])
        self.assertFalse(self.hits(plan, "conquest.tool_gap", "warning"))

    # -------------------------------------------------------------- production
    def test_equipment_balance(self):
        # the shakedown plan: rifles, support and trucks, no artillery line, a 30-day artillery stockpile target
        plan = self.plan(production=[
            {"equipment": "infantry_equipment_1", "factories": 6},
            {"equipment": "support_equipment_1", "factories": 3},
            {"equipment": "motorized_equipment_1", "factories": 11}],
            stockpile_targets={"artillery_equipment": 30})
        plan["armies"]["states"] = [550, 559, 844, 908]  # the East African armies, as the strategist plan had them
        f = self.assertHit(plan, "production.balance", "error", "no production line builds artillery_equipment")
        self.assertIn("stockpile_targets asks for 30 days", f["message"])
        self.assertIn("a month at war", f["message"])
        out = cached_lint(plan, self.game)
        art = out["facts"]["equipment_balance"]["families"]["artillery_equipment"]
        self.assertEqual(art["made"], 0)
        self.assertGreater(art["front_divisions"], 0)
        # the rifles cover the start shortfall and the losses only in the second half of the year
        self.assertHit(plan, "production.balance", "error", "infantry_equipment: the planned lines")
        # the corrected plan: an artillery line from day 0 and trucks moved to the rifle and support lines
        plan["production"] = [{"equipment": "infantry_equipment_1", "factories": 13},
                              {"equipment": "support_equipment_1", "factories": 3},
                              {"equipment": "artillery_equipment_1", "factories": 2},
                              {"equipment": "motorized_equipment_1", "factories": 2}]
        self.assertNoHit(plan, "production.balance", "error")
        out = cached_lint(plan, self.game)
        self.assertGreater(out["facts"]["equipment_balance"]["families"]["artillery_equipment"]["end_balance"], 0)

    def test_equipment_balance_beyond_the_industry(self):
        # Ethiopia has 2 military factories: no line can make the rifles its army starts short of and loses,
        # so the gap is a force-sizing warning, not an error a strategist cannot fix
        plan = copy.deepcopy(self.eth)
        f = self.assertHit(plan, "production.balance", "warning", "infantry_equipment")
        self.assertIn("more than all 2 military factories could make", f["message"])
        self.assertNoHit(plan, "production.balance", "error", "infantry_equipment")
        out = cached_lint(plan, self.game)
        row = out["facts"]["equipment_balance"]["families"]["infantry_equipment"]
        self.assertLess(row["industry_ceiling"], row["start_shortfall"] + row["lost"])
        # Italy's gap is within its industry: still an error
        self.assertHit(self.plan(), "production.balance", "error", "infantry_equipment: the planned lines")

    def test_construction_item_state(self):
        # a strategist plan wrote railway items with a path and a capture trigger but no states: the executor
        # looked the trigger province up in state 0 (never due) and sent from_state 0 (refused, item given up)
        plan = self.plan()
        plan["construction_plan"] = [
            {"id": "r1", "building": "rail_way", "path": [12766, 13250, 13238], "when": "province_controlled:13238"},
            {"id": "r2", "building": "rail_way", "path": [12766, 13238], "from_state": 550, "to_state": 841,
             "when": "province_controlled:13238"},
            {"id": "r3", "building": "rail_way", "path": [12766, 13238], "from_state": 550, "to_state": 842,
             "when": "province_controlled:13238"}]
        f = self.assertHit(plan, "construction.item_state", "error", "construction_plan[0] r1 trigger")
        self.assertIn("never comes due", f["message"])
        self.assertHit(plan, "construction.item_state", "error", "construction_plan[0] r1 railway item without")
        self.assertHit(plan, "construction.item_state", "error", "construction_plan[1] r2 trigger province 13238 lies")
        self.assertNoHit(plan, "construction.item_state", "error", "construction_plan[2]")

    def test_line_output_ramps_new_lines(self):
        plan = self.plan(production=[{"equipment": "infantry_equipment_1", "factories": 10},
                                     {"equipment": "artillery_equipment_1", "factories": 2}])
        plan.pop("production_priority", None)  # no idle-factory feed: the planned factories alone
        lint = lint_plan.Lint(plan, self.game)
        start = derive.day(lint.start)
        day0, later = lint.line_output(start), lint.line_output(start + 180)
        # the start rifle line (and the factories joining it on day 0) run at the line's efficiency at once:
        # 10 factories x the factory speed x that efficiency / the rifle cost
        eff0 = lint.efficiency(lint.production_mods(start)[1], start, start)
        self.assertAlmostEqual(day0["infantry_equipment_1"], 10 * lint.factory_speed(start) * min(
            eff0, [r for r in lint.start_lines() if r["type"] == "infantry_equipment_1"][0]["efficiency"]) / 100
            / 0.5, places=3)
        # a new line starts at the base efficiency and grows toward the cap (cap^2 / e a day)
        self.assertGreater(later["artillery_equipment_1"] / day0["artillery_equipment_1"], 3.0)
        self.assertLessEqual(lint.efficiency(10, start, start + 180), lint.production_mods(start + 180)[1])

    def test_mature_switch(self):
        plan = self.plan()
        plan["production"].append({"equipment": "infantry_equipment_1", "replace": "infantry_equipment_2",
                                   "from": "1937.06.01"})
        # without switch_mature the executor guards the line: the new tier beside it, a whole switch at cover
        f = self.assertHit(plan, "production.mature_switch", "info", "production[4]")
        self.assertIn("switches whole at 30 days of old-gear cover", f["message"])
        self.assertNoHit(plan, "production.mature_switch", "error")
        plan["production"][4]["switch_mature"] = True
        f = self.assertHit(plan, "production.mature_switch", "error", "production[4]")
        self.assertIn("keeps 30%", f["message"])  # parent/child switch of the start rifle line
        plan = self.plan()
        plan["production"] += [{"equipment": "infantry_equipment_1", "remove": True, "from": "1936.09.01"},
                               {"equipment": "infantry_equipment_2", "factories": 9, "from": "1936.09.01"}]
        f = self.assertHit(plan, "production.mature_switch", "error", "production[5] adds infantry_equipment_2")
        self.assertIn("restart at 10%", f["message"])
        # the new tier on its own factories next to the old line is the right way: no finding
        plan = self.plan()
        plan["production"].append({"equipment": "infantry_equipment_2", "factories": 3, "from": "1936.09.01"})
        self.assertNoHit(plan, "production.mature_switch")

    def test_cull(self):
        f = self.assertHit(self.ita, "production.cull", "error", "start line light_tank_chassis_1")
        self.assertIn("L3/35", f["message"])
        plan = self.plan()
        plan["production"].append({"equipment": "light_tank_chassis_1", "remove": True})
        self.assertNoHit(plan, "production.cull", text="light_tank_chassis_1")
        # a land-only posture: the start air lines (no air 0% use) and every start naval line are culled
        plan["force_posture"] = {"reason": "land war", "phases": [{"phase": "base", "land": 100, "air": 0, "navy": 0}]}
        plan["navy"] = {"posture": "none", "reason": "no naval enemy"}
        f = self.assertHit(plan, "production.cull", "error", "gives air 0%")
        self.assertIn("small_plane_cas_airframe_1", f["message"])
        f = self.assertHit(plan, "production.cull", "error", "start line ship_hull_heavy_1")
        self.assertIn("when its unit in progress is done", f["message"])  # the Cavour hulls are 70% built
        # a coastal navy keeps the dockyard lines
        plan["navy"] = {"posture": "coastal", "reason": "escort"}
        self.assertNoHit(plan, "production.cull", text="start line ship_hull")

    def test_unfinished_start_units_are_finished_then_culled(self):
        # a land-only posture with every start naval line removed when its unit in progress is done:
        # production.in_progress asks for exactly these dates, so the cull rule must not ask for earlier ones
        plan = self.plan(navy={"posture": "none", "reason": "no naval enemy"})
        plan["force_posture"] = {"reason": "land war", "phases": [{"phase": "base", "land": 100, "air": 0, "navy": 0}]}
        lt = lint_plan.Lint(plan, self.game)
        start = derive.day("1936.1.1")
        naval = sorted({r["type"] for r in lt.start_lines() if derive.equipment_domain(self.game, r["type"]) == "navy"})
        waits = {}
        for eq in naval:
            fin = lt.unit_finish(eq)
            waits[eq] = fin[0] if fin else start
            plan["production"].append({"equipment": eq, "remove": True, "from": derive.fmt(derive.date_of(waits[eq]))})
        self.assertTrue(any(d > start for d in waits.values()))  # Italy starts with hulls past 10%
        lt = lint_plan.Lint(plan, self.game)
        self.assertEqual(lt.finishing_lines(start), {eq: d for eq, d in waits.items() if d > start})
        self.assertNoHit(plan, "production.in_progress", "error")
        self.assertNoHit(plan, "production.cull", text="gives navy 0%")
        self.assertNoHit(plan, "production.cull", text="start line ship_hull")
        # the same lines kept past their unit are naval production the posture rules out: a phase after the
        # last finish date still finds them
        last = max(waits.values())
        late = copy.deepcopy(plan)
        for x in late["production"]:
            if x.get("remove") and x["equipment"] in naval:
                x["from"] = derive.fmt(derive.date_of(last + 400))
        late["phases"] = [{"id": "after", "enter": f"date>={derive.fmt(derive.date_of(last + 30))}"}]
        late["force_posture"]["phases"].append({"phase": "after", "land": 100, "air": 0, "navy": 0})
        f = self.assertHit(late, "production.cull", "error", "phase after gives navy 0%")
        self.assertIn("ship_hull", f["message"])
        self.assertNoHit(late, "production.cull", text="phase base gives navy 0%")

    def test_day0(self):
        f = self.assertHit(self.ita, "production.day0", "error", "production")
        self.assertIn("1 of the 10 free military factories", f["message"])
        self.assertIn("artillery_equipment_1 (4)", f["message"])
        plan = self.plan()
        plan["production"][0]["factories"] = 10  # infantry: 4 at the start + 6
        self.assertNoHit(plan, "production.day0")
        # a start removal frees its factory into the day-0 pool
        plan["production"].append({"equipment": "light_tank_chassis_1", "remove": True})
        f = self.assertHit(plan, "production.day0", "error", "1 freed by start removals")
        self.assertIn("1 of the 11", f["message"])

    def test_in_progress_and_naval_cap(self):
        plan = self.plan(navy={"posture": "coastal", "reason": "escort the Red Sea convoys"})
        plan["production"] += [{"equipment": "ship_hull_heavy_1", "remove": True},
                               {"equipment": "ship_hull_heavy_2", "remove": True, "from": "1936.03.01"},
                               {"equipment": "ship_hull_light_1", "remove": True, "from": "1937.01.01"},
                               {"equipment": "ship_hull_carrier_1", "remove": True},
                               {"equipment": "ship_hull_heavy_2", "factories": 8}]
        f = self.assertHit(plan, "production.in_progress", "error", "production[4]")
        self.assertIn("Conte Di Cavour Class (70% done on 2 dockyards)", f["message"])
        f = self.assertHit(plan, "production.in_progress", "error", "production[5]")
        self.assertIn("removing ship_hull_heavy_2 on 1936.03.01", f["message"])
        self.assertNoHit(plan, "production.in_progress", text="production[6]")  # the destroyers are done by then
        self.assertHit(plan, "production.in_progress", "warning", "production[7]")  # no start line: no progress known
        f = self.assertHit(plan, "production.naval_cap", "error", "production[8]")
        self.assertIn("at most 5", f["message"])

    # -------------------------------------------------------------- army
    def test_width_terrain(self):
        plan = self.plan(templates=[
            {"id": "wide", "name": "Wide", "regiments": ["infantry"] * 20, "role": "line"},
            {"id": "fourteen", "name": "Fourteen", "regiments": [["infantry"] * 3, ["infantry"] * 3, ["infantry"]],
             "role": "line"},
            {"id": "garr", "name": "Garr", "regiments": ["cavalry"], "role": "garrison"}])
        f = self.assertHit(plan, "army.width_terrain", "error", "templates[0] wide")
        self.assertIn("width 40", f["message"])
        self.assertIn("width 14 fills 0.99", f["message"])
        self.assertNoHit(plan, "army.width_terrain", text="templates[1]")
        self.assertNoHit(plan, "army.width_terrain", text="templates[2]")
        f = self.assertHit(self.eth, "army.width_terrain", "warning", "army_layout")
        self.assertIn("Mehal Sefari width 8", f["message"])
        self.assertNotIn("Chitet Sefari", f["message"])  # 12 wide fills 0.98

    def test_width_stack(self):
        plan = self.plan(templates=[
            {"id": "w24", "name": "W24", "regiments": [["infantry"] * 3] * 4, "role": "line"},
            {"id": "garr", "name": "Garr", "regiments": [["infantry"] * 3] * 4, "role": "garrison"}])
        hits = self.hits(plan, "army.width_stack")
        self.assertTrue(hits)
        for f in hits:
            self.assertIn("full stack", f["message"])
            self.assertNotIn("garr", f["where"])
        # a stack cap at the divisions that fit silences it
        plan["operations"] = [{"id": "op", "stacking": {"max_per_province": 1}}]
        self.assertNoHit(plan, "army.width_stack")

    # -------------------------------------------------------------- war
    def test_supply_floor(self):
        f = self.assertHit(self.ita, "war.supply_floor", "error", "war.supply_floor")
        self.assertIn("35%", f["message"])
        plan = self.plan()
        plan["war"]["supply_floor"] = 50
        self.assertNoHit(plan, "war.supply_floor")
        plan["war"]["supply_floor"] = 40
        self.assertHit(plan, "war.supply_floor", "warning", "below 50% supply")
        plan["war"]["supply_floor"] = 0.5  # a fraction reads the same
        plan["war_by_phase"]["P2_tigray"]["supply_floor"] = 20
        self.assertHit(plan, "war.supply_floor", "error", "war_by_phase.P2_tigray.supply_floor")

    def schema_with(self, **props):
        schema = copy.deepcopy(lint_plan.load_schema())
        schema["definitions"]["war"]["properties"].update(props)
        return schema

    def test_encircle(self):
        plan = self.plan()
        plan["war"]["direct_moves"] = False
        plan["war"].pop("encircle", None)
        self.assertHit(plan, "war.encircle", "info", "measured boldness")
        plan["war"]["encircle"] = False
        self.assertHit(plan, "war.encircle", "warning", "encirclement is off")
        plan["war"]["encircle"] = {"boldness": "measured"}
        self.assertNoHit(plan, "war.encircle")
        strike = [e for e in plan.get("army_layout") or [] if e.get("role") != "guard"]
        if len(strike) >= 2:
            plan["war"]["encircle"] = {"keep_free": len(strike) - 1}
            self.assertHit(plan, "war.encircle", "error", "keep_free")
        plan["war"]["encircle"] = {"armies": ["Nowhere_strike"], "reach": 30}
        if strike:
            self.assertHit(plan, "war.encircle", "error", "'Nowhere_strike'")
        self.assertHit(plan, "war.encircle", "error", "reach 30")
        plan["war"]["encircle"] = {"boldness": "bold"}
        plan["war"]["supply_floor"] = 30
        self.assertHit(plan, "war.encircle", "warning", "attrition starts")
        plan["war"]["direct_moves"] = True
        self.assertHit(plan, "war.encircle", "warning", "direct moves switch encirclement off")

    def test_planning_wait(self):
        self.assertHit(self.ita, "war.planning_wait", "warning", "war.direct_moves")
        plan = self.plan()
        plan["war"]["direct_moves"] = False
        # the executor's planning wait (default on, up to 15 days) is enough
        self.assertNoHit(plan, "war.planning_wait")
        plan["war"]["planning_max_days"] = 6
        self.assertHit(plan, "war.planning_wait", "warning", "12% planning")
        plan["war"]["planning_wait"] = False
        self.assertHit(plan, "war.planning_wait", "error", "war.planning_wait false")
        del plan["war"]["planning_wait"], plan["war"]["planning_max_days"]
        # a schema without the executor keys: an info line, then a named days key
        schema = copy.deepcopy(lint_plan.load_schema())
        for k in [k for k in schema["definitions"]["war"]["properties"] if k.startswith("planning_")]:
            del schema["definitions"]["war"]["properties"][k]
        self.assertHit(plan, "war.planning_wait", "info", "no planning-wait key yet", schema=schema)
        schema["definitions"]["war"]["properties"]["plan_days"] = {"type": "integer", "minimum": 0}
        self.assertHit(plan, "war.planning_wait", "error", "war.plan_days", schema=schema)
        plan["war"]["plan_days"] = 6
        self.assertHit(plan, "war.planning_wait", "warning", "12% planning", schema=schema)
        plan["war"]["plan_days"] = 15
        self.assertNoHit(plan, "war.planning_wait", schema=schema)

    def test_pocket_threshold(self):
        plan = self.plan()
        plan["war_by_phase"]["P2_tigray"]["avoid_pockets"] = False
        self.assertHit(plan, "war.pocket_threshold", "error", "war_by_phase.P2_tigray.avoid_pockets")
        self.assertNoHit(self.ita, "war.pocket_threshold")  # the executor default is 50%
        schema = self.schema_with(pocket_share={"type": "number", "description": "hostile share (default 0.7)"})
        plan = self.plan()
        self.assertHit(plan, "war.pocket_threshold", "warning", "the default 70%", schema=schema)
        plan["war"]["pocket_share"] = 70
        self.assertHit(plan, "war.pocket_threshold", "error", "70% hostile share", schema=schema)
        plan["war"]["pocket_share"] = 0.5
        self.assertNoHit(plan, "war.pocket_threshold", schema=schema)

    # -------------------------------------------------------------- politics
    def test_unneeded_conscription(self):
        plan = self.plan()
        plan["politics"].append({"id": "pol_sbr", "category": "government", "slot": 0,
                                 "idea": "service_by_requirement", "cost": 150})
        f = self.assertHit(plan, "politics.unneeded_conscription", "error", "politics[1] service_by_requirement")
        self.assertIn("-10% factory output", f["message"])
        plan["manage"] = {}
        f = self.assertHit(plan, "politics.unneeded_conscription", "warning", "is unset")
        self.assertIn("scraping_the_barrel", f["message"])
        plan["manage"] = {"conscription_laws": ["limited_conscription", "extensive_conscription"]}
        self.assertNoHit(plan, "politics.unneeded_conscription", "warning")
        self.assertNoHit(self.ita, "politics.unneeded_conscription")

    def test_pp_budget(self):
        self.assertNoHit(self.ita, "politics.pp_budget", "error", "politics[0]")  # 150 PP by late April at 1.30 a day
        # after its one law the plan leaves the power idle for months: no domain without a default use
        f = self.assertHit(self.ita, "politics.pp_budget", "error", "nothing bought for")
        self.assertIn("set politics_auto.order", f["message"])
        out = cached_lint(self.ita, self.game)
        self.assertEqual(out["facts"]["pp_budget"]["spent"], 150)
        self.assertGreater(out["facts"]["pp_budget"]["income"], 350)
        # one standing entry absorbs one buy, not a year of income
        plan = self.plan()
        plan["politics_auto"] = {"order": [{"category": "government", "slot": 3, "ideas": ["ITA_a"], "cost": 50}]}
        self.assertHit(plan, "politics.pp_budget", "error", "politics_auto.order runs out")
        # enough standing entries spend the year's income
        plan["politics_auto"]["order"] += [{"category": "government", "slot": k, "ideas": [f"ITA_{k}"], "cost": 50}
                                           for k in range(4, 9)]
        self.assertNoHit(plan, "politics.pp_budget", "error", "nothing bought for")
        # power held for a named, due pick (the law's 150) is saving, not idle; a threshold above the cheapest
        # entry with no named target warns: early, the best affordable pick is bought at once
        self.assertHit(plan, "politics.pp_budget", "warning", "politics_auto.threshold")
        plan["politics_auto"]["threshold_why"] = "saving for the war economy law"
        self.assertNoHit(plan, "politics.pp_budget", "warning", "politics_auto.threshold")
        plan["politics_auto"]["threshold"] = 0
        del plan["politics_auto"]["threshold_why"]
        self.assertNoHit(plan, "politics.pp_budget", "warning", "politics_auto.threshold")
        plan["politics_auto"]["enabled"] = False
        self.assertHit(plan, "politics.pp_budget", "error", "politics_auto is off")
        plan = self.plan()
        plan["politics"][0]["when"] = "1936.02.01"
        for k, idea in enumerate(["free_trade", "service_by_requirement", "tot_economic_mobilisation"]):
            plan["politics"].append({"id": f"pol_{k}", "category": "government", "slot": k + 3, "idea": idea,
                                     "cost": 150})
        # 1.30 a day: (2 + 0) x (1 + 0.1 Mussolini's trait + the stability factor at 0.76) - 1 for the focus
        f = self.assertHit(plan, "politics.pp_budget", "error", "politics[3]")
        self.assertIn("1.3038 PP a day with a focus running", f["message"])
        self.assertNoHit(plan, "politics.pp_budget", "error", "politics[2]")  # 450 PP by the end of the year
        self.assertNoHit(plan, "politics.pp_budget", "error", "politics[1]")
        f = self.assertHit(plan, "politics.pp_budget", "warning", "politics[0]")
        self.assertIn("85 days after its date", f["message"])
        # a buy dated after the simulated span is a later horizon's: the budget to the stop date does not judge it
        plan = self.plan()
        plan["politics"].append({"id": "pol_late", "category": "government", "slot": 7, "idea": "free_trade",
                                 "cost": 150, "when": "date >= 1950.1.1"})
        self.assertNoHit(plan, "politics.pp_budget", "error", "free_trade")
        self.assertHit(plan, "politics.pp_budget", "info", "left to the later horizons")

    def test_stability_owner(self):
        plan = self.plan()
        plan["manage"] = {"stability_floor": 0.99}
        f = self.assertHit(plan, "manage.stability_owner", "warning", "manage.stability_floor")
        self.assertIn("nothing in politics", f["message"])
        plan["politics_auto"] = {"order": [{"category": "government", "slot": 3, "ideas": ["ITA_a"], "cost": 150,
                                            "when": "stability < 0.99"}]}
        self.assertNoHit(plan, "manage.stability_owner")
        plan = self.plan()
        plan["manage"] = {"stability_floor": 0.01}
        self.assertNoHit(plan, "manage.stability_owner")

    def test_defend_posture(self):
        # Ethiopia is attacked by Italy on the first day: a war that starts in a hold is a defender's
        plan = copy.deepcopy(self.eth)
        plan["war"] = dict(plan.get("war") or {}, axes=[])
        plan["war"].pop("posture", None)
        plan["phases"] = []
        self.assertHit(plan, "war.defend_posture", "warning", "war.posture")
        plan["war"]["posture"] = "defend"
        self.assertNoHit(plan, "war.defend_posture")
        self.assertNoHit(self.ita, "war.defend_posture")  # Italy attacks: its hold prepares

    def test_marshal_hidden_at_start(self):
        # Ethiopia's field marshals show only under their own rule (Hailu, Abba Jofir) or after Rally Around the
        # Emperor (Haile Selassie): the commander tool does not know them at the start
        plan = copy.deepcopy(self.eth)
        names = [e.get("name_hint") for e in plan.get("army_layout") or [] if isinstance(e, dict)][:1]
        plan["army_group"] = [{"id": "g", "name": "North", "armies": names, "marshal": "Haile Selassie"}]
        f = self.assertHit(plan, "army.generals", "warning", "army_group[0].marshal")
        self.assertIn("visible trigger", f["message"])
        self.assertIn("ETH_rally_around_the_emperor", f["message"])
        plan["army_group"][0]["marshal"] = "Hailu Tekle Haymanot"
        self.assertHit(plan, "army.generals", "warning", "army_group[0].marshal")

    def test_capital_open(self):
        # Ethiopia's capital state is Shewa 271: a reserve army there does not hold it
        plan = copy.deepcopy(self.eth)
        plan["phases"] = []
        plan["hold_targets"] = []
        plan["war"] = dict(plan.get("war") or {}, guard_states=[842], reserve=["Imperial reserve"])
        plan["war"].pop("guards", None)
        plan["army_layout"] = [{"name_hint": "Imperial reserve", "role": "guard", "state": 271, "count": 1},
                               {"name_hint": "North", "role": "guard", "state": 842, "count": 7}]
        f = self.assertHit(plan, "war.capital_open", "warning", "war.guard_states")
        self.assertIn("271", f["message"])
        plan["war"]["reserve"] = []
        self.assertNoHit(plan, "war.capital_open")
        plan["war"]["reserve"] = ["Imperial reserve"]
        plan["war"]["guard_states"] = [842, 271]
        self.assertNoHit(plan, "war.capital_open")
        self.assertNoHit(self.ita, "war.capital_open")  # Italy is not attacked on the first day

    def test_disband_locked(self):
        # Ethiopia 1936 (By Blood Alone): Chitet Sefari and Kebur Zabagna are is_locked
        plan = copy.deepcopy(self.eth)
        plan["disband"] = {"templates": ["Chitet Sefari"]}
        self.assertHit(plan, "disband.locked", "error", "disband.templates[0]")
        plan["disband"] = {"templates": ["Mehal Sefari"], "consolidate": {"until_fill": 0.85, "keep": 15}}
        f = self.assertHit(plan, "disband.locked", "info", "disband.consolidate")
        self.assertIn("11 of 21", f["message"])
        plan["disband"] = {"templates": []}
        self.assertNoHit(plan, "disband.locked")

    def test_open_path(self):
        # only Tigray held: Italian land reaches Addis Ababa's state (271) over unheld own states
        plan = copy.deepcopy(self.eth)
        plan["phases"] = []
        plan["hold_targets"] = []
        plan["war"] = dict(plan.get("war") or {}, guard_states=[842], reserve=[])
        plan["war"].pop("guards", None)
        plan["army_layout"] = [{"name_hint": "North", "role": "guard", "state": 842, "count": 7}]
        f = self.assertHit(plan, "war.open_path", "warning", "war.guard_states")
        self.assertIn("capital state 271", f["message"])
        plan["war"]["guard_states"] = [842, 271]
        self.assertNoHit(plan, "war.open_path")

    def test_focus_gate_reach_and_counter_attack(self):
        # the defensive branch excludes Renewed Offensive, so the Northern Thrust behind it can never come
        plan = copy.deepcopy(self.eth)
        plan["focus_path"] = ["ETH_the_second_italo-ethiopian_war", "ETH_falling_back"]
        plan["war"] = dict(plan.get("war") or {}, axes=[], posture="defend")
        plan["phases"] = [{"id": "hold", "enter": "1936.01.01", "overrides": {"war": {"axes": []}}},
                          {"id": "strike", "enter": "focus_done:ETH_northern_thrust",
                           "overrides": {"war": {"axes": [[550]]}}}]
        plan["contingencies"] = []
        f = self.assertHit(plan, "focus.unreachable_gate", "error", "phases[1].enter")
        self.assertIn("ETH_falling_back", f["message"])
        self.assertHit(plan, "war.counter_attack", "warning", "phases")
        # a measurable entry instead: the counter-attack can come
        plan["phases"][1]["enter"] = {"any": ["1936.09.01", "casualty_ratio:ITA >= 2"]}
        self.assertNoHit(plan, "focus.unreachable_gate")
        self.assertNoHit(plan, "war.counter_attack")
        # the offensive branch reaches it
        plan["focus_path"][1] = "ETH_renewed_offensive"
        plan["phases"][1]["enter"] = "focus_done:ETH_northern_thrust"
        self.assertNoHit(plan, "focus.unreachable_gate")

    def test_decision_needs_focus_off_the_path(self):
        # the price-control decisions are shown only after Institute Price Controls (needs Autarky Efforts)
        plan = strategist(load("germany-fair-1936-1938.plan.json"))
        plan["decision_rules"] = [{"id": "dr_tariffs", "decision": "GER_import_tariffs", "when": "date >= 1936.12.15"},
                                  {"id": "dr_never", "decision": "GER_implement_rations", "never": True}]
        plan["focus_path"] = [k for k in plan["focus_path"]
                              if k not in ("GER_autarky_efforts", "GER_institute_price_controls")]
        plan["focus_fallback"] = [k for k in plan.get("focus_fallback") or []
                                  if k not in ("GER_autarky_efforts", "GER_institute_price_controls")]
        f = self.assertHit(plan, "decision.unreachable", "error", "decision_rules[0]")
        self.assertIn("GER_institute_price_controls", f["message"])
        self.assertNoHit(plan, "decision.unreachable", text="decision_rules[1]")
        at = plan["focus_path"].index("GER_the_four_year_plan") + 1
        plan["focus_path"][at:at] = ["GER_autarky_efforts", "GER_institute_price_controls"]
        self.assertNoHit(plan, "decision.unreachable")

    def test_idle_capacity_warnings(self):
        plan = copy.deepcopy(self.ita)
        plan["construction"] = [{"building": "industrial_complex", "count": 2, "states": [2, 158]}]
        plan.pop("construction_fallback_any_own_state", None)
        plan["politics_auto"] = {"enabled": True, "order": [
            {"category": "government", "slot": 4, "ideas": ["ITA_italo_balbo"], "cost": 150}]}
        self.assertHit(plan, "construction.idle", "warning", "158")
        self.assertHit(plan, "politics.open_seat", "warning")
        plan["construction_fallback_any_own_state"] = True
        plan["politics_auto"]["order"].append({"category": "research_production", "slot": 3, "cost": 150})
        self.assertNoHit(plan, "construction.idle")
        self.assertNoHit(plan, "politics.open_seat")

    def test_politics_ideas_are_known_to_the_game(self):
        plan = copy.deepcopy(self.ita)
        plan["politics_auto"] = {"enabled": True, "order": [
            {"category": "government", "slot": 4, "ideas": ["ITA_italo_balbo", "balbo"], "cost": 150}]}
        self.assertHit(plan, "politics.unknown_idea", "error", "balbo")
        plan["politics_auto"]["order"][0]["ideas"] = ["ITA_italo_balbo"]
        self.assertNoHit(plan, "politics.unknown_idea")

    def test_a_column_taller_than_the_designer_opens_is_an_error(self):
        plan = copy.deepcopy(self.ita)
        plan["templates"] = [{"id": "tall", "name": "Tall", "regiments": [["infantry"] * 5], "support": []}]
        self.assertHit(plan, "templates.column_height", "error", "5 battalions")
        plan["templates"][0]["regiments"] = [["infantry"] * 4, ["infantry"]]
        self.assertNoHit(plan, "templates.column_height")

    def test_contingency_at_start(self):
        # the fixture country's history sets its stability: a contingency already true on day one is named
        plan = self.plan()
        plan["contingencies"] = [{"id": "c_low", "when": "stability < 0.99",
                                  "overrides": {"focus_path": ["ITA_a"]}}]
        f = self.assertHit(plan, "contingency.at_start", "warning", "contingencies[c_low].when")
        self.assertIn("in front of the main path", f["message"])
        plan["contingencies"][0]["when"] = "stability < 0.01"
        self.assertNoHit(plan, "contingency.at_start")

    def test_stability_first(self):
        # an owner only in politics_auto waits behind the priced dated picks
        plan = self.plan()
        plan["manage"] = {"stability_floor": 0.99}
        plan["politics"] = [{"id": f"p{k}", "category": "government", "slot": 3 + k, "idea": f"ITA_{k}", "cost": 150}
                            for k in range(2)]
        plan["politics_auto"] = {"order": [{"category": "government", "slot": 5, "ideas": ["ITA_a"], "cost": 150,
                                            "when": "stability < 0.99"}]}
        self.assertHit(plan, "manage.stability_first", "warning", "politics")
        plan["politics"].insert(1, {"id": "ps", "category": "government", "slot": 5, "idea": "ITA_s", "cost": 150,
                                    "purpose": "stability"})
        self.assertNoHit(plan, "manage.stability_first")

    def test_alert_owners(self):
        plan = self.plan()
        f = self.assertHit(plan, "alerts.owner", "warning", "manage.alerts_ignore")
        self.assertIn("has no owner", f["message"])
        plan.setdefault("manage", {})["alerts_ignore"] = ["free_dockyards"]
        hits = self.hits(plan, "alerts.owner", text="free_dockyards")
        self.assertTrue(hits and "without a reason" in hits[0]["message"])
        plan["manage"]["alerts_ignore_why"] = {"free_dockyards": "no ships are needed in this war"}
        self.assertEqual(self.hits(plan, "alerts.owner", text="free_dockyards"), [])
    def test_air_idle_wings(self):
        plan = self.plan()
        f = self.assertHit(plan, "air.idle_wings", "warning", "air_plan")
        self.assertIn("state 158", f["message"])
        # a reason in air.why clears it
        reasoned = dict(plan, air=dict(plan.get("air") or {}, why="home wings guard the capital"))
        self.assertNoHit(reasoned, "air.idle_wings")
        # the medium_plane_airframe_0 wings at home are the idle ones: a selector for each clears them
        plan["air_plan"] = list(plan["air_plan"]) + [
            {"id": f"home_{sid}", "airframe": "medium_plane_airframe_0", "base_state": sid, "mission": "naval_bomber"}
            for sid in (2, 115, 158, 448)]
        self.assertNoHit(plan, "air.idle_wings")
        plan = self.plan(war={"enemies": []})
        plan["goal"] = {}
        self.assertNoHit(plan, "air.idle_wings")

    def test_strike_choice(self):
        plan = self.plan()
        self.assertTrue(any(isinstance(e.get("army"), str) for e in plan["vp_targets"]))
        plan["war"] = dict(plan["war"])
        plan["war"].pop("strike", None)
        self.assertHit(plan, "war.strike_choice", "warning", "war")
        plan["war"]["strike"] = False
        self.assertNoHit(plan, "war.strike_choice")
        plan["war"].pop("strike")
        plan["phases"] = [{"id": "p1", "overrides": {"war": {"strike": {"after_vp": 5}}}}]
        self.assertNoHit(plan, "war.strike_choice")

    def test_politics_available(self):
        # the shakedown plan bought a high-command advisor whose gate needs a focus the path never takes
        plan = self.plan()
        plan["politics"].append({"id": "pol_starace", "category": "military_staff", "slot": 4,
                                 "idea": "ITA_achille_starace", "cost": 50})
        plan["politics_auto"] = {"order": [{"category": "government", "slot": 3, "ideas": ["ITA_a"], "cost": 150}]}
        f = self.assertHit(plan, "politics.available", "error", "politics[1]")
        self.assertIn("has_completed_focus = ITA_army_leaders", f["message"])
        self.assertIn("never buys it", f["message"])
        out = cached_lint(plan, self.game)
        # the executor's reserve: a pick the game cannot take holds nothing back, so the standing order buys
        self.assertEqual(out["facts"]["pp_budget"]["reserved_at_end"], 0)
        self.assertIn("politics_auto.order[0] ITA_a", out["facts"]["pp_budget"]["bought"])
        self.assertIn("politics[1] ITA_achille_starace", out["facts"]["pp_budget"]["not_bought"])
        # so the power no longer sits idle behind the closed pick
        self.assertNoHit(plan, "politics.pp_budget", "error", "nothing bought for")
        # the corrected plan: the focus that opens the gate is on the path, so the pick can be taken
        plan["focus_path"] = ["ITA_army_leaders"] + [k for k in plan.get("focus_path") or [] if k != "ITA_army_leaders"]
        self.assertNoHit(plan, "politics.available")
        # an order entry whose every idea is closed never buys
        plan = self.plan()
        plan["politics_auto"] = {"order": [{"category": "military_staff", "slot": 5, "ideas": ["ITA_achille_starace"]}]}
        self.assertHit(plan, "politics.available", "error", "politics_auto.order[0]")

    # -------------------------------------------------------------- research
    def test_research_ahead(self):
        plan = self.plan()
        plan["research_path"].insert(0, {"techs": ["infantry_weapons2"]})  # a 1938 tech from day one
        f = self.assertHit(plan, "research.ahead", "error", "research_path[0]")
        self.assertIn("2.0 year(s) ahead, x5.0 the time", f["message"])
        self.assertIn("in-year techs of the same fields stay unplanned", f["message"])
        plan["research_bonuses"] = {"infantry_weapons": ["infantry_weapons2"]}
        self.assertNoHit(plan, "research.ahead")
        self.assertNoHit(self.ita, "research.ahead")

    # -------------------------------------------------------------- navy
    def test_invasion_prep_and_sea_control(self):
        plan = self.plan(invasions=[{"id": "alb", "from_state": 849, "target_state": 44,
                                     "armies": ["North strike (Army 1)"]}])  # Puglia to Central Albania
        f = self.assertHit(plan, "navy.invasion_prep", "error", "prepare_days 14 (the default)")
        self.assertIn("needs 50 days", f["message"])  # 60 less mtg_transport's 10
        f = self.assertHit(plan, "navy.invasion_prep", "error", "8 divisions")
        self.assertIn("at most 6", f["message"])  # 4 plus mtg_transport's 2
        f = self.assertHit(plan, "navy.sea_control", "error", "invasions[0] alb")
        self.assertIn("Adriatic Sea", f["message"])
        plan["invasions"][0]["prepare_days"] = 50
        plan["army_layout"][0]["count"] = 6
        plan["navy"] = {"posture": "coastal", "fleets": [
            {"fleet": "Comando Navale Adriatico", "missions": [{"mission": "patrol", "regions": ["Adriatic Sea"]}]}]}
        self.assertNoHit(plan, "navy.invasion_prep")
        self.assertNoHit(plan, "navy.sea_control")

    def test_strike_without_patrol(self):
        plan = self.plan(navy={"posture": "coastal", "fleets": [
            {"fleet": "Comando Navale Adriatico", "missions": [
                {"mission": "strike_force", "regions": ["Adriatic Sea", "Central Mediterranean"]},
                {"mission": "patrol", "regions": ["Adriatic Sea"]}]}]})
        f = self.assertHit(plan, "navy.strike_without_patrol", "warning", "navy.fleets[0].missions[0]")
        self.assertIn("Central Mediterranean", f["message"])
        self.assertNotIn("Adriatic", f["message"])
        plan["navy"]["fleets"][0]["missions"][1]["regions"].append("central mediterranean")
        self.assertNoHit(plan, "navy.strike_without_patrol")

    # -------------------------------------------------------------- peace
    def test_peace_order(self):
        plan = self.plan(peace={"take": [16, 271]})  # Ile de France is never taken, Addis Abeba is
        f = self.assertHit(plan, "peace.order", "info", "peace.take")
        self.assertIn("state 16 is ranked ahead of state 271", f["message"])
        plan["peace"]["take"] = [271, 16]
        self.assertNoHit(plan, "peace.order")

    # -------------------------------------------------------------- construction
    def test_war_civs(self):
        plan = self.plan()
        plan["construction_plan"].append({"id": "cp99_civ", "building": "industrial_complex", "state": 2,
                                          "when": "1936.06.01"})
        f = self.assertHit(plan, "construction.war_civs", "warning", "cp99_civ")
        self.assertIn("214 days before the plan horizon", f["message"])
        self.assertNoHit(self.ita, "construction.war_civs")

    def test_hand_plans_report_the_new_rules_as_warnings(self):
        plan = self.plan()
        plan["_meta"] = {"version": 1, "source": "hand"}
        out = cached_lint(plan, self.game)
        new = {"production.cull", "production.day0", "war.supply_floor"}
        self.assertTrue([f for f in out["findings"] if f["rule"] in new])
        self.assertFalse([f for f in out["findings"] if f["rule"] in new and f["severity"] == "error"])


@unittest.skipUnless(HAVE_GAME, f"game files not found at {GAME_DIR}")
class DeriveReaders(unittest.TestCase):
    """The small readers derive.py gained for the coverage-build rules, against the install."""

    @classmethod
    def setUpClass(cls):
        cls.game = shared_game()

    def test_terrain_widths_match_the_audit(self):
        w = derive.terrain_widths(self.game)
        self.assertEqual({k: (v["width"], v["support"]) for k, v in w.items()},
                         {"plains": (70, 35), "forest": (60, 30), "hills": (70, 35), "mountain": (50, 25),
                          "urban": (80, 40), "jungle": (60, 30), "marsh": (50, 25), "desert": (70, 35)})

    def test_units_and_widths(self):
        u = derive.unit_types(self.game)
        self.assertEqual(u["infantry"]["width"], 2)
        self.assertTrue(u["engineer"]["support"])
        self.assertTrue(u["fire_support"]["regimental"])
        self.assertIn("tech_engineers", derive.subunit_unlocks(self.game)["engineer"])
        self.assertEqual(derive.template_width(self.game, [["infantry"] * 3, ["artillery_brigade"]]), 9)
        self.assertEqual(derive.equipment_domain(self.game, "small_plane_cas_airframe_1"), "air")
        self.assertEqual(derive.equipment_domain(self.game, "convoy_1"), "navy")

    def test_width_fill_with_over_width_and_stacking(self):
        g = self.game
        self.assertEqual(derive.width_fill(g, 35, 50, 1), 0.7)  # a second 35 would be 40% over: it cannot join
        self.assertEqual(derive.width_fill(g, 14, 50, 1), 0.9856)  # 4 x 14 = 56, 12% over: 1.12 x 0.88
        self.assertEqual(derive.width_fill(g, 25, 75, 2), 1.0)
        self.assertGreater(derive.terrain_fill(g, 14, "mountain"), 0.98)
        self.assertLess(derive.terrain_fill(g, 40, "forest"), 0.8)
        mix = {"mountain": 0.4, "hills": 0.3, "plains": 0.3}
        scores = derive.width_scores(g, mix)
        self.assertGreater(scores[14], scores[20])
        self.assertGreater(scores[18], scores[34])

    def test_equipment_and_tech_facts(self):
        g = self.game
        self.assertEqual(derive.equipment_tier_link(g, "infantry_equipment_1", "infantry_equipment_2"), "parent")
        self.assertEqual(derive.equipment_tier_link(g, "infantry_equipment_0", "infantry_equipment_2"), "family")
        self.assertIsNone(derive.equipment_tier_link(g, "infantry_equipment_1", "artillery_equipment_1"))
        self.assertEqual(derive.equipment_family(g, "small_plane_cas_airframe_1"), "small_plane_cas_airframe")
        self.assertEqual(derive.equipment_rows(g)["ship_hull_heavy_2"]["parent"], "ship_hull_heavy_1")
        mods = derive.tech_modifiers(g)
        self.assertEqual(mods["mtg_transport"]["naval_invasion_division_cap"], 2)
        self.assertEqual(mods["mtg_transport"]["naval_invasion_prep_days"], -10)
        self.assertIn("dispersed_industry", derive.tech_meta(g)["concentrated_industry"]["xor"])

    def test_start_production_lines(self):
        from hoi4facts.validate import Report, _world, resolve_meta
        plan = load(ITA)
        w = _world(self.game, resolve_meta(plan, self.game, Report()))
        rows = derive.start_production(w, "ITA")
        cavour = [r for r in rows if r["version"] == "Conte Di Cavour Class"]
        self.assertEqual([(r["factories"], r["progress"]) for r in cavour], [(2, 0.7), (2, 0.7)])
        self.assertIn("light_tank_chassis_1", {r["type"] for r in rows})

    def test_construction_estimate(self):
        from hoi4facts.script import Ctx
        ita = Ctx("ITA", load(ITA)["_validator"]["dlcs"] + self.game.integrated_dlcs())
        civ = derive.free_civilian_factories(self.game, ita, "ITA")
        self.assertEqual((civ["civs"], civ["mils"], civ["free"]), (21, 20, 10))
        self.assertEqual(derive.construction_days(self.game, "supply_node", 10, 2), 286)
        self.assertEqual(derive.construction_days(self.game, "supply_node", 30, 0), 267)  # cap of 15 civs
        self.assertEqual(derive.construction_constants(self.game)["project_cap"], 15)


if __name__ == "__main__":
    unittest.main()


@unittest.skipUnless(HAVE_GAME, f"game files not found at {GAME_DIR}")
class IntelligenceOperations(unittest.TestCase):
    """intelligence.operations: requests the game would never let the plan prepare."""

    @classmethod
    def setUpClass(cls):
        cls.game = shared_game()

    def findings(self, tag, intel):
        plan = copy.deepcopy(load(ITA))
        plan["_validator"] = {"tag": tag, "start_date": "1936.1.1"}
        plan["_meta"] = {"version": 1}
        plan["intelligence"] = intel
        lt = lint_plan.Lint(plan, self.game)
        lt.intelligence_operations()
        return [(f["severity"], f["message"]) for f in lt.findings]

    def test_a_democracy_cannot_run_collaboration_government(self):
        op = {"operation": "operation_collaboration_government", "target": "GER"}
        intel = {"agency": True, "upgrades": ["upgrade_a"] * 5, "operatives": 2, "operations": [op]}
        out = self.findings("FRA", intel)
        self.assertEqual([s for s, _ in out], ["error"])
        self.assertIn("democratic", out[0][1])
        self.assertEqual(self.findings("ITA", intel), [])

    def test_unknown_operation_missing_agency_and_too_few_operatives(self):
        intel = {"agency": False, "operatives": 1, "operations": [
            {"operation": "operation_nope", "target": "ETH"},
            {"operation": "operation_collaboration_government", "target": "ETH"}]}
        out = self.findings("ITA", intel)
        self.assertEqual(sorted(s for s, _ in out), ["error", "error", "warning", "warning"])
        self.assertTrue(any("no such operation" in m for _, m in out))
        self.assertTrue(any("1 slot" in m for _, m in out))

    def test_more_operatives_than_slots(self):
        ops = [{"mission": "build_intel_network", "state_id": 839}, {"mission": "build_intel_network", "state_id": 838},
               {"mission": "propaganda", "target": "ETH"}]
        out = self.findings("ITA", {"agency": True, "upgrades": ["upgrade_training_centers"], "operatives": ops})
        self.assertEqual([s for s, _ in out], ["warning"], out)
        self.assertIn("not a slot", out[0][1])
        five = ["upgrade_a"] * 5
        self.assertEqual(self.findings("ITA", {"agency": True, "upgrades": five, "operatives": ops[:2]}), [])

    def test_an_operation_that_picks_a_location_is_a_tool_gap(self):
        intel = {"agency": True, "upgrades": ["upgrade_a"] * 5, "operatives": 2,
                 "operations": [{"operation": "operation_coordinated_strike", "target": "ETH"}]}
        out = self.findings("ITA", intel)
        self.assertTrue(any(s == "error" and "operation_picks_location" in m for s, m in out), out)
