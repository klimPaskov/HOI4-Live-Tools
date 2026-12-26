"""The state recorder, its findings, the sitrep, the diff and the history."""
from __future__ import annotations

import copy
import json
import os
import tempfile
import shutil
import unittest
from unittest import mock

from hoi4_live.observe import findings as F
from hoi4_live.observe import history, sitrep
from hoi4_live.observe.recorder import Recorder
from hoi4_live.observe.replay import ReplayClient, load_calls, replay_run
from hoi4_live.observe.snapshot import build

HERE = os.path.dirname(os.path.abspath(__file__))
RECORDED = os.path.join(HERE, "fixtures", "observe", "recorded_bodies.json")


def snap(date="1940.06.01.12", **over):
    s = {
        "schema": 1, "date": date, "player": "GER", "country": "German Reich", "speed": 3, "paused": False,
        "trigger": "week",
        "politics": {"political_power": 100.0, "stability": 0.7, "war_support": 0.6},
        "economy": {"factories": {"civilian": 50, "military": 40, "naval": 0}, "civilian_idle": 0,
                    "civilian_on_construction": 45, "resources": {}},
        "production": {"lines": [{"equipment": "infantry_equipment_1", "kind": "military", "factories": 40}],
                       "military_assigned": 40, "naval_assigned": 0, "stockpile": [], "resource_shortages": []},
        "construction": {"queue": [], "queued": 4},
        "research": {"slots": [{"slot": 0, "researching": "a"}], "idle_slots": 0},
        "doctrines": {"experience": {}, "folders": []},
        "leaders": {"commanders": [], "without_commander": []},
        "land": {"armies": [], "groups": [], "divisions": [], "unassigned": 0},
        "stacking": {"provinces": []},
        "wars": {"at_war": True, "enemies": ["FRA"], "per_enemy": {}, "own_states_lost": [], "threatened": [],
                 "borders": [], "states_controlled": [64, 42, 6]},
        "air": {"wings": [], "regions": {}, "wings_without_region": [], "wings_without_mission": [],
                "aircraft_total": 0},
        "navy": {"fleets": [], "convoys": {}},
        "special_projects": {}, "alerts": [], "events_open": [], "omissions": [], "executor": {},
    }
    for k, v in over.items():
        if isinstance(v, dict) and isinstance(s.get(k), dict):
            s[k] = {**s[k], **v}
        else:
            s[k] = v
    return s


def army(name, divisions, orders=None, group=None, commander="A General", planning=None, states=None):
    return {"army": name, "group": group, "commander": commander, "divisions": divisions,
            "states": states or {"6": divisions}, "planning": planning or {"mean": 0.3, "max": 0.35},
            "orders": orders or [], "executing": bool(orders)}


def front(states, divisions, offensives=None, executing=True):
    return {"kind": "front", "states": states, "divisions": divisions, "executing": executing,
            "offensives": offensives or []}


def codes(fs):
    return [f["code"] for f in fs]


class FindingFixtures(unittest.TestCase):
    def test_air_force_left_over_poland(self):
        regions = {6: 5, 980: 5, 34: 5, 81: 38, 85: 38}
        air = {"regions": {"38": {"name": "Western Poland", "aircraft": 1300,
                                  "missions": {"cas": 800, "air_superiority": 500}},
                           "5": {"name": "Benelux Region", "aircraft": 1400,
                                 "missions": {"air_superiority": 1400}}},
               "aircraft_total": 2700, "wings": [], "wings_without_mission": []}
        land = {"armies": [army("Armee Nord", 20, [front([6, 980], 20)])], "groups": [], "divisions": [],
                "unassigned": 0}
        prev = [snap(d, air=air, land=land) for d in ("1940.05.11.00", "1940.05.18.00", "1940.05.25.00")]
        now = snap("1940.06.01.00", air=air, land=land)
        fs = F.findings(now, prev, regions)
        hit = [f for f in fs if f["code"] == "air_away_from_front"]
        self.assertEqual(len(hit), 1)
        self.assertEqual(hit[0]["subject"], "38")
        self.assertEqual(hit[0]["numbers"]["aircraft"], 1300)
        self.assertEqual(hit[0]["numbers"]["snapshots"], 3)
        self.assertIn("Western Poland", hit[0]["text"])
        self.assertIn("48% of the air force", hit[0]["text"])
        # in peace the planes may sit anywhere
        self.assertNotIn("air_away_from_front", codes(F.findings(snap(air=air, land=land, wars={"at_war": False}),
                                                                 [], regions)))

    def test_28_divisions_in_one_province_at_30_percent(self):
        divs = [{"id": f"d{i}", "army": "Armee Mitte", "province": 516, "state": 6, "supply": 30.0}
                for i in range(28)]
        now = snap(land={"armies": [army("Armee Mitte", 28, [front([6], 28)])], "groups": [],
                         "divisions": divs, "unassigned": 0},
                   stacking={"provinces": [{"province": 516, "state": 6, "divisions": 28, "supply": 11.0,
                                            "demand": 36.0, "headroom": -25.0},
                                           {"province": 600, "state": 6, "divisions": 3, "supply": 9.0,
                                            "demand": 4.0, "headroom": 5.0}]})
        fs = F.findings(now, [])
        hit = [f for f in fs if f["code"] == "province_overstacked"]
        self.assertEqual(len(hit), 1)
        self.assertEqual(hit[0]["severity"], "high")
        self.assertEqual(hit[0]["numbers"]["divisions"], 28)
        self.assertIn("28 divisions draw 36.0 supply where the province gives 11.0", hit[0]["text"])
        self.assertIn("their supply is 30%", hit[0]["text"])
        self.assertIn("carries about 8", hit[0]["text"])

    def test_army_with_no_order(self):
        land = {"armies": [army("Panzergruppe Nord", 16), army("Armee Süd", 20, group="Army Group 1"),
                           army("Armee Nord", 12, [front([6], 12)])],
                "groups": [{"group": "Army Group 1", "field_marshal": "Rundstedt",
                            "orders": [front([6, 977], 20)]}],
                "divisions": [], "unassigned": 0}
        fs = F.findings(snap(land=land), [])
        hit = [f for f in fs if f["code"] == "army_without_order"]
        self.assertEqual([f["subject"] for f in hit], ["Panzergruppe Nord"])  # the group's front covers Süd
        self.assertEqual(hit[0]["severity"], "high")
        peace = F.findings(snap(land=land, wars={"at_war": False}), [])
        self.assertEqual([f["severity"] for f in peace if f["code"] == "army_without_order"], ["low"])
        # p129a: an operation prepared and waiting for its declaration makes it a fault before the war
        ex = {"operations": {"op_poland": {"prepared": True, "executing": False, "ended": False}}}
        before = [f for f in F.findings(snap(land=land, wars={"at_war": False}, executor=ex), [])
                  if f["code"] == "army_without_order"]
        self.assertEqual([f["severity"] for f in before], ["high"])
        self.assertIn("op_poland waits for its declaration", before[0]["text"])
        self.assertTrue(before[0]["numbers"]["before_declaration"])
        done = {"operations": {"op_poland": {"prepared": True, "executing": True, "ended": False}}}
        self.assertEqual([f["severity"] for f in F.findings(snap(land=land, wars={"at_war": False}, executor=done), [])
                          if f["code"] == "army_without_order"], ["low"])

    def test_arrows_that_do_not_execute_and_an_army_outside_its_groups_front(self):
        # t1939n: Army Group 2's front executing, its 37 divisions on idle arrows;
        # Armee Süd on an area defence inside the group
        idle = {"id": 109, "target_states": [977], "divisions": 37, "executing": False}
        empty = {"id": 112, "target_states": [977], "divisions": 0, "executing": False}
        land = {"armies": [army("Army 2", 23, group="Army Group 2"),
                           army("Armee Süd", 15, [{"kind": "area_defense", "states": [], "offensives": []}],
                                group="Army Group 2"),
                           army("Army 6", 24, [front([978, 42], 24)])],
                "groups": [{"group": "Army Group 2", "field_marshal": "Rundstedt",
                            "orders": [front([35, 7], 37, [idle, empty])]}],
                "divisions": [], "unassigned": 0}
        fs = F.findings(snap(land=land), [])
        hit = [f for f in fs if f["code"] == "arrow_not_executing"]
        self.assertEqual([f["subject"] for f in hit], ["Army Group 2"])
        self.assertEqual(hit[0]["numbers"]["divisions"], 37)
        out = [f for f in fs if f["code"] == "army_outside_group_front"]
        self.assertEqual([f["subject"] for f in out], ["Armee Süd"])  # the hold front of Army 6 is no case
        peace = F.findings(snap(land=land, wars={"at_war": False}), [])
        self.assertFalse([f for f in peace if f["code"] in ("arrow_not_executing", "army_outside_group_front")])

    def test_armies_on_holds_at_war_are_named_with_their_loans(self):
        # w96d: Army 1 (24) and Armee West Sued (18) on area defences at home all war
        hold = [{"kind": "area_defense", "states": [3], "offensives": []}]
        land = {"armies": [army("Army 1", 24, hold), army("Armee West Sued", 18, hold),
                           army("Army 6", 24, [front([978, 42], 24)])],
                "groups": [], "divisions": [], "unassigned": 0}
        s = snap(land=land)
        s["executor"] = {"operations": {"op_france": {"lent": ["Army 1"]}}}
        hit = [f for f in F.findings(s, []) if f["code"] == "armies_idle_at_war"]
        self.assertEqual(len(hit), 1)
        self.assertEqual(hit[0]["numbers"]["divisions"], 42)
        self.assertIn("Army 1 (24, lent to op_france)", hit[0]["text"])
        self.assertIn("Armee West Sued (18)", hit[0]["text"])
        peace = F.findings(snap(land=land, wars={"at_war": False}), [])
        self.assertFalse([f for f in peace if f["code"] == "armies_idle_at_war"])

    def test_free_field_marshal_and_a_group_without_one(self):
        land = {"armies": [army("Armee Pommern", 23, [front([980], 23)], group="Army Group 2")],
                "groups": [{"group": "Army Group 2", "field_marshal": None, "orders": []}],
                "divisions": [], "unassigned": 0}
        leaders = {"commanders": [{"name": "Fedor von Bock", "rank": "field_marshal", "assigned_to": None},
                                  {"name": "Hermann Hoth", "rank": "general", "assigned_to": "Armee Pommern"}]}
        fs = F.findings(snap(land=land, leaders=leaders), [])
        hit = [f for f in fs if f["code"] == "army_group_without_field_marshal"]
        self.assertEqual(len(hit), 1)
        self.assertIn("Fedor von Bock", hit[0]["text"])
        self.assertEqual(hit[0]["numbers"]["divisions"], 23)
        # the server's omission row owns the check when it is there: reported once, from the server
        om = [{"item": "army_group_without_field_marshal", "days_open": 20,
               "todo": "hoi4_army_commander", "owner": "group_marshals"}]
        fs = F.findings(snap(land=land, leaders=leaders, omissions=om), [])
        hit = [f for f in fs if f["code"] == "army_group_without_field_marshal"]
        self.assertEqual(len(hit), 1)
        self.assertEqual(hit[0]["owner"], "server omissions")

    def test_political_power_banked_with_an_affordable_law(self):
        law = [{"name": "partial_economic_mobilisation", "cost": 150}]
        prev = [snap("1940.05.15.00", politics={"political_power": 480.0})]
        now = snap("1940.06.01.00", politics={"political_power": 540.0, "affordable": law})
        fs = F.findings(now, prev)
        hit = [f for f in fs if f["code"] == "political_power_unspent"]
        self.assertEqual(len(hit), 1)
        self.assertIn("political power 540 banked, +60 in 14 days", hit[0]["text"])
        self.assertIn("partial_economic_mobilisation (150)", hit[0]["text"])
        # saving for a costlier pick: not a finding
        saving = snap("1940.06.01.00", politics={"political_power": 540.0, "affordable": law,
                                                 "saving_for": {"name": "war_economy", "cost": 600}})
        self.assertNotIn("political_power_unspent", codes(F.findings(saving, prev)))
        # falling but still above the price with the pick open: still a finding (1939.03.21:
        # 793 -> 683 read as "being spent" and closed while the pick stayed open)
        spent = snap("1940.06.01.00", politics={"political_power": 400.0, "affordable": law})
        hit = [f for f in F.findings(spent, prev) if f["code"] == "political_power_unspent"]
        self.assertIn("political power 400 banked, -80 in 14 days", hit[0]["text"])
        # spent below every affordable price: not a finding
        low = snap("1940.06.01.00", politics={"political_power": 120.0, "affordable": law})
        self.assertNotIn("political_power_unspent", codes(F.findings(low, prev)))
        # nothing affordable and no game mark: not a finding
        none = snap("1940.06.01.00", politics={"political_power": 540.0})
        self.assertNotIn("political_power_unspent", codes(F.findings(none, prev)))
        # the game's own mark is enough
        marked = snap("1940.06.01.00", politics={"political_power": 540.0},
                      alerts=[{"alert": "modify_government"}])
        self.assertIn("political_power_unspent", codes(F.findings(marked, prev)))


class MoreFindings(unittest.TestCase):
    def test_alert_icons_no_tool_names_are_something_to_learn(self):
        now = snap("1940.06.01.00", alerts=[{"alert": "decisions_available", "frame": 3},
                                            {"alert": None, "frame": 41}, {"alert": None, "frame": 41}])
        hit = [f for f in F.findings(now, []) if f["code"] == "game_alert_unknown"]
        self.assertEqual(len(hit), 1)
        self.assertIn("frames 41", hit[0]["text"])
        self.assertIn("hoi4_ui_inspect", hit[0]["text"])
        named = snap("1940.06.01.00", alerts=[{"alert": "decisions_available", "frame": 3}])
        self.assertNotIn("game_alert_unknown", codes(F.findings(named, [])))

    def test_armies_and_groups_over_their_commanders_limits(self):
        # s55a: Armee West Nord held 35 divisions under a general who leads 24
        now = snap("1940.06.01.00", land={
            "armies": [{"army": "Armee West Nord", "divisions": 35, "division_limit": 24,
                        "orders": [{"kind": "front", "divisions": 35}]},
                       {"army": "Armee Nord", "divisions": 28, "division_limit": 30,
                        "orders": [{"kind": "front", "divisions": 28}]},
                       {"army": "Army 9", "divisions": 26, "orders": [{"kind": "front", "divisions": 26}]}],
            "groups": [{"group": "Army Group 1", "army_limit": 2, "armies": ["A", "B", "C"]},
                       {"group": "Army Group 2", "armies": ["D", "E"]}]})
        fs = F.findings(now, [])
        over = sorted(f["subject"] for f in fs if f["code"] == "army_over_limit")
        self.assertEqual(over, ["Armee West Nord", "Army 9"])
        groups = [f["subject"] for f in fs if f["code"] == "group_over_limit"]
        self.assertEqual(groups, ["Army Group 1"])

    def test_losing_exchange_and_flat_victory_points(self):
        prev = [snap("1940.05.18.00", wars={"per_enemy": {"BEL": {"at_war": True, "casualties_own": 10000,
                                                                  "casualties_enemy": 9000,
                                                                  "vp_held_by_us": 5, "vp_total": 86}}})]
        now = snap("1940.06.01.00", wars={"per_enemy": {"BEL": {"at_war": True, "casualties_own": 31000,
                                                                "casualties_enemy": 13000,
                                                                "vp_held_by_us": 5, "vp_total": 86}}})
        fs = F.findings(now, prev)
        lose = [f for f in fs if f["code"] == "losing_exchange"][0]
        self.assertEqual((lose["numbers"]["lost"], lose["numbers"]["dealt"]), (21000, 4000))
        self.assertIn("victory_points_flat", codes(fs))

    def test_skirmish_noise_is_not_an_exchange(self):
        prev = [snap("1940.05.18.00", wars={"per_enemy": {"NZL": {"at_war": True, "casualties_own": 60,
                                                                  "casualties_enemy": 12}}})]
        now = snap("1940.06.01.00", wars={"per_enemy": {"NZL": {"at_war": True, "casualties_own": 70,
                                                                "casualties_enemy": 12}}})
        self.assertNotIn("losing_exchange", codes(F.findings(now, prev)))

    def test_offensive_at_own_state_and_planning_near_zero(self):
        off = {"target_states": [42], "path_states": [6], "executing": False}
        land = {"armies": [army("PG Ost", 9, [front([6], 9, [off], executing=False)],
                                planning={"mean": 0.0, "max": 0.002})], "groups": [], "divisions": [],
                "unassigned": 0}
        fs = codes(F.findings(snap(land=land), []))
        self.assertIn("offensive_at_own_state", fs)
        self.assertIn("planning_near_zero", fs)

    def test_agency_without_a_network_abroad_and_resistance_over_its_target(self):
        home = {"mission": "counter_intelligence", "mission_target": "GER"}
        now = snap(intelligence={"created": True, "networks": [],
                                 "operatives": {"idle": 0, "list": [home, dict(home)]}},
                   occupation={"law": {"key": "martial_law_occupation"}, "states": [
                       {"state": 7, "name": "Holland", "resistance": 11.1, "resistance_target": 10.0},
                       {"state": 6, "name": "Flanders", "resistance": 6.4, "resistance_target": 10.0}]})
        fs = F.findings(now, [])
        self.assertIn("intel_no_network_abroad", codes(fs))
        res = [f for f in fs if f["code"] == "resistance_above_target"]
        self.assertEqual(len(res), 1)
        self.assertIn("Holland 11/10", res[0]["text"])
        # a network abroad, or an operative abroad: nothing to say
        ok = snap(intelligence={"created": True, "networks": [{"target": "FRA", "strength": 20}],
                                "operatives": {"list": [home]}})
        self.assertNotIn("intel_no_network_abroad", codes(F.findings(ok, [])))

    def test_executor_repeated_refusal_and_idle_assignables(self):
        ex = {"game_hour": 1000, "failures": [{"what": "hoi4_air_mission {...}", "count": 4, "last_hour": 990}]}
        now = snap(executor=ex, economy={"civilian_idle": 6, "factories": {"civilian": 50, "military": 45}},
                   research={"slots": [], "idle_slots": 2})
        fs = codes(F.findings(now, []))
        for c in ("executor_repeated_refusal", "civilian_factories_idle", "military_factories_unassigned",
                  "research_slot_idle"):
            self.assertIn(c, fs)

    def test_findings_remember_how_long_they_are_open(self):
        land = {"armies": [army("Lost Army", 5)], "groups": [], "divisions": [], "unassigned": 0}
        p1 = snap("1940.05.18.00", land=land)
        p1["findings"] = F.findings(p1, [])
        now = snap("1940.05.25.00", land=land)
        f = [x for x in F.findings(now, [p1]) if x["code"] == "army_without_order"][0]
        self.assertEqual(f["open_snapshots"], 1)


class WarsCapitulated(unittest.TestCase):
    def test_the_games_capitulated_flag_reaches_per_enemy(self):
        from hoi4_live.observe.snapshot import _wars
        raw = {"wars": {"wars": {"at_war": True, "enemies": ["HOL", "BEL"], "capitulated": ["HOL"],
                                 "wars": [{"enemy": {"tag": "HOL"}, "enemy_capitulated": True,
                                           "enemy_surrender_progress": 1.0},
                                          {"enemy": {"tag": "BEL"}, "enemy_capitulated": False}]}}}
        w = _wars(raw, {}, "GER")
        self.assertIs(w["per_enemy"]["HOL"]["capitulated"], True)
        self.assertEqual(w["per_enemy"]["HOL"]["surrender_progress"], 1.0)
        self.assertIs(w["per_enemy"]["BEL"]["capitulated"], False)
        self.assertEqual(w["capitulated"], ["HOL"])


class RecordedBodies(unittest.TestCase):
    def setUp(self):
        with open(RECORDED) as f:
            self.raw = json.load(f)

    def test_build_from_recorded_reads(self):
        raw = dict(self.raw)
        states = {"LUX": raw.pop("states_LUX")}
        s = build(raw, states_by_tag=states, trigger="start")
        self.assertEqual(s["date"], "1940.07.26.08")
        self.assertEqual(s["player"], "GER")
        self.assertTrue(s["land"]["armies"])
        a = s["land"]["armies"][0]
        self.assertEqual(a["army"], "Panzergruppe Ost")
        self.assertEqual(a["orders"][0]["kind"], "front")
        self.assertEqual(a["orders"][0]["offensives"][0]["target_states"], [980])
        self.assertEqual(s["land"]["groups"][0]["field_marshal"], None)
        self.assertEqual(s["stacking"]["provinces"][0]["divisions"], 24)
        self.assertGreater(s["air"]["regions"]["5"]["aircraft"], 1000)
        hol = s["wars"]["per_enemy"]["HOL"]
        self.assertGreater(hol["casualties_own"], 0)
        self.assertGreater(hol["casualties_enemy"], 0)
        self.assertEqual(s["wars"]["per_enemy"]["LUX"]["vp_total"], 5.0)
        self.assertEqual(s["economy"]["factories"]["military"], 109)
        fs = F.findings(s, [], {6: 5, 980: 5, 34: 5, 977: 5})
        self.assertIn("province_overstacked", codes(fs))
        self.assertIn("air_away_from_front", codes(fs))  # the wings left in the Polish regions
        text = sitrep.render({**s, "findings": fs}, [], "fixture")
        self.assertTrue(text.startswith("SITREP fixture 1940.07.26.08"))
        self.assertIn("WHAT IS WRONG", text)
        self.assertIn("NOT READABLE", text)

    def test_the_session_kind_and_run_marks_come_from_hoi4_session(self):
        raw = dict(self.raw)
        raw.pop("states_LUX", None)
        raw["overview"] = dict(raw.get("overview") or {}, default_mode="testing")
        s = build(raw, trigger="start")
        self.assertEqual(s["mode"], "testing")
        self.assertFalse(s["session_known"])
        raw["overview"].update(default_mode="play", session_mode="testing")
        s = build(raw, trigger="start")
        self.assertEqual(s["mode"], "testing")
        self.assertFalse(s["session_known"])
        self.assertIsNone(s["clean_run"])
        raw["session"] = {"session": "campaign", "rules": "fair", "clean_run": False,
                          "marks": [{"tool": "hoi4_console", "game_date": "1936.2.3.15"},
                                    {"tool": "hoi4_eval_effect"}]}
        s = build(raw, trigger="start")
        self.assertEqual((s["mode"], s["rules"], s["clean_run"]), ("campaign", "fair", False))
        self.assertEqual(s["test_marks"], 2)
        self.assertEqual(s["test_mark_tools"], ["hoi4_console", "hoi4_eval_effect"])
        self.assertTrue(s["session_known"])


class PoliticsIdeas(unittest.TestCase):
    def test_the_snapshot_lists_the_active_ideas_and_advisers(self):
        raw = {"economy_detail": {"laws": {"trade": {"id": "free_trade"}},
                                  "other_ideas": [{"id": "GER_hjalmar_schacht", "modifiers": []},
                                                  {"id": "sour_loser", "modifiers": []}]}}
        p = build(raw)["politics"]
        self.assertEqual(p["ideas"], ["GER_hjalmar_schacht", "sour_loser"])
        self.assertEqual(p["laws"], {"trade": "free_trade"})
        self.assertFalse(any(m.startswith("ideas") for m in p["missing"]))
        self.assertIn("ideas (hoi4_economy_detail other_ideas unread)", build({})["politics"]["missing"])


class RecorderLoop(unittest.TestCase):
    def setUp(self):
        self.dir = tempfile.mkdtemp()
        with open(RECORDED) as f:
            self.raw = json.load(f)
        self.date = "1940.07.26.08"
        self.enemies = ["HOL"]
        self.calls = []

    def client(self, tool, args):
        self.calls.append(tool)
        if tool == "hoi4_overview":
            b = copy.deepcopy(self.raw["overview"])
            b["date"]["text"] = self.date
            return b
        if tool == "hoi4_wars":
            b = copy.deepcopy(self.raw["wars"])
            b["wars"]["enemies"] = list(self.enemies)
            return b
        key = {"hoi4_armies": "armies", "hoi4_supply": "supply", "hoi4_air_regions": "air_regions",
               "hoi4_war_stats": "war_stats", "hoi4_economy": "economy",
               "hoi4_production_lines": "production_lines", "hoi4_stockpile": "stockpile"}.get(tool)
        if key:
            return self.raw[key]
        if tool == "hoi4_states" and args.get("query") == "LUX":
            return self.raw["states_LUX"]
        return {"error": {"code": "not_in_fixture"}}

    def test_the_recorder_writes_each_snapshot_to_the_analytics_store_with_the_line_ic(self):
        from hoi4_live.analytics import open_store
        db = os.path.join(self.dir, "library.sqlite")
        # the recorded page is partial (4 lines read of 11 known): the store keeps no per-line IC for it
        with mock.patch.dict(os.environ, {"HOI4_ANALYTICS_STORE": db}):
            Recorder(self.dir, self.client, every_days=7).poll()
        conn = open_store(db)
        self.assertNotIn("line.ic", {r[0] for r in conn.execute("SELECT key FROM metric")})
        self.assertGreater(conn.execute("SELECT count(*) FROM point").fetchone()[0], 0)
        conn.close()
        # a whole list: the per-line IC is stored
        shutil.rmtree(self.dir)
        os.makedirs(self.dir)
        self.raw["production_lines"]["known_line_count"] = 4
        with mock.patch.dict(os.environ, {"HOI4_ANALYTICS_STORE": db}):
            rec = Recorder(self.dir, self.client, every_days=7)
            p = rec.poll()
        with open(p) as f:
            lines = json.load(f)["production"]["lines"]
        self.assertTrue(any(ln.get("ic_last_day") for ln in lines))
        conn = open_store(db)
        n = conn.execute("SELECT count(*) FROM point").fetchone()[0]
        keys = {r[0] for r in conn.execute("SELECT key FROM metric")}
        self.assertGreater(n, 0)
        self.assertIn("line.ic", keys)

    def test_without_the_store_variable_the_recorder_writes_no_store(self):
        with mock.patch.dict(os.environ, {}, clear=False):
            os.environ.pop("HOI4_ANALYTICS_STORE", None)
            Recorder(self.dir, self.client, every_days=7).poll()
        self.assertFalse([n for n in os.listdir(self.dir) if n.endswith(".sqlite")])

    def test_snapshots_on_start_week_war_and_operation_phase(self):
        rec = Recorder(self.dir, self.client, every_days=7)
        p = rec.poll()
        self.assertTrue(p.endswith("1940.07.26.08.json"))
        self.assertEqual(rec.prev[-1]["trigger"], "start")
        self.assertTrue(os.path.exists(os.path.join(self.dir, "SITREP.txt")))
        self.date = "1940.07.30.08"
        self.assertIsNone(rec.poll())  # four days: not due
        self.enemies = ["HOL", "BEL"]
        p = rec.poll()
        self.assertIn("war_declared:BEL", rec.prev[-1]["trigger"])
        with open(os.path.join(self.dir, "plan_state.json"), "w") as f:
            json.dump({"done": {"op:op_west:exec": 1, "op:op_west:draw:A:6": 1}}, f)
        p = rec.poll()
        self.assertIn("operation:op_west:executing", rec.prev[-1]["trigger"])
        self.date = "1940.08.07.08"
        p = rec.poll()
        self.assertEqual(rec.prev[-1]["trigger"], "week")
        self.assertEqual(rec.prev[-1]["executor"]["operations"]["op_west"]["phase"], "executing")
        # only read-lane tools were called
        leased = {"hoi4_politics_options", "hoi4_decisions_list", "hoi4_trade", "hoi4_plan"}
        self.assertFalse(leased & set(self.calls))
        snaps = history.load_run(self.dir)
        self.assertEqual(len(snaps), 4)
        out = history.render(snaps, "planes")
        self.assertIn("Benelux", out.splitlines()[0])
        d = sitrep.diff(snaps[0], snaps[-1])
        self.assertTrue(d.startswith("CHANGES 1940.07.26.08 -> 1940.08.07.08"))
        self.assertIn("now at war with BEL", d)

    def test_the_production_list_is_read_past_its_first_page(self):
        first = [{"equipment_id": "convoy_1", "line_kind": "naval",
                  "factory_counters": {"active_factories_raw_signed": 0}}] * 128
        rest = [{"equipment_id": "medium_tank_chassis_1", "line_kind": "military",
                 "factory_counters": {"active_factories_raw_signed": 20,
                                      "requested_factories_raw_signed": 20}}]
        base = self.client

        def client(tool, args):
            if tool == "hoi4_production_lines":
                self.calls.append(tool)
                return {"lines": first if not args.get("offset") else rest}
            return base(tool, args)
        rec = Recorder(self.dir, client, every_days=7)
        raw, _, ms = rec.read_all()
        self.assertEqual(len(raw["production_lines"]["lines"]), 129)
        self.assertEqual(raw["production_lines"]["lines"][-1]["equipment_id"], "medium_tank_chassis_1")
        self.assertEqual(self.calls.count("hoi4_production_lines"), 2)
        self.assertIn("production_lines_pages", ms)

    def test_a_failed_page_is_read_again_and_a_partial_list_is_marked(self):
        # bu161c-f: a torn page ended the list at 128/256/384 of ~400 lines, and the lines behind
        # it (fighters, CAS) read as idle factories and as no line at all
        first = [{"equipment_id": "convoy_1", "line_kind": "naval",
                  "factory_counters": {"active_factories_raw_signed": 0}}] * 128
        rest = [{"equipment_id": "small_plane_airframe_1", "line_kind": "military",
                 "factory_counters": {"active_factories_raw_signed": 6,
                                      "requested_factories_raw_signed": 6}}]
        base = self.client
        fails = {"n": 1}

        def client(tool, args):
            if tool == "hoi4_production_lines":
                self.calls.append(tool)
                if not args.get("offset"):
                    return {"lines": first, "next_offset": 128, "known_line_count": 129}
                if fails["n"] > 0:
                    fails["n"] -= 1
                    return {"error": {"code": "torn_read", "message": "Snapshot witness changed"}}
                return {"lines": rest, "next_offset": None, "known_line_count": 129}
            return base(tool, args)
        rec = Recorder(self.dir, client, every_days=7)
        raw, _, _ = rec.read_all()
        self.assertEqual(len(raw["production_lines"]["lines"]), 129)
        self.assertTrue(build(raw)["production"]["lines_complete"])
        fails["n"] = 2
        raw, _, _ = rec.read_all()
        self.assertEqual(len(raw["production_lines"]["lines"]), 128)
        prod = build(raw)["production"]
        self.assertFalse(prod["lines_complete"])
        snap = {"economy": {"factories": {"military": 40}}, "production": prod}
        self.assertNotIn("military_factories_unassigned", [f["code"] for f in F.assignable(snap, None)])

    def test_replay_of_a_call_log(self):
        log = os.path.join(self.dir, "calls.jsonl")
        with open(log, "w") as f:
            for i, date in enumerate(["1940.07.01.00", "1940.07.03.00", "1940.07.09.00"]):
                ov = copy.deepcopy(self.raw["overview"])
                ov["date"]["text"] = date
                f.write(json.dumps({"utc": i * 10 + 1, "tool": "hoi4_armies", "args": {},
                                    "isError": False, "body": self.raw["armies"]}) + "\n")
                f.write(json.dumps({"utc": i * 10 + 2, "tool": "hoi4_overview", "args": {},
                                    "isError": False, "body": ov}) + "\n")
        out = os.path.join(self.dir, "replay")
        rec = Recorder(out, ReplayClient(load_calls(log)), run_files=False)
        written = replay_run(log, rec)
        self.assertEqual(len(written), 2)  # start, then a week later
        self.assertEqual(history.load_run(out)[0]["land"]["armies"][0]["army"], "Panzergruppe Ost")


class HistoryPaths(unittest.TestCase):
    def test_paths(self):
        s = snap(stacking={"provinces": [{"province": 516, "divisions": 24}]},
                 air={"regions": {"5": {"aircraft": 10, "name": "B"}, "38": {"aircraft": 3, "name": "P"}}})
        self.assertEqual(history.extract(s, "stacking.provinces[province=516].divisions"), {"value": 24})
        self.assertEqual(history.extract(s, "planes"), {"5": 10, "38": 3})
        self.assertEqual(history.extract(s, "pp"), {"value": 100.0})
        self.assertEqual(history.extract(s, "air.wings_without_mission.#"), {"value": 0})


def battles_body():
    """hoi4_battles as the server answers it: the Belgian forest attack of the 23 Nov study session
    (province 3488, 23 divisions, 4 in the line and 19 in reserve) and a Dutch defence we are losing."""
    def side(role, tags, engaged, reserve, org, hours_left, planning=0.33, tactic="tactic_shock"):
        return {"role": role, "tags": tags, "tactic": tactic, "divisions": engaged + reserve,
                "engaged": engaged, "reserve": reserve, "org_engaged_mean": org, "planning_mean": planning,
                "supply_mean": 1.0, "hours_until_broken": hours_left,
                "engaged_divisions": [{"template": "Infanterie-Division"}]}
    return {"country": "GER", "battles": 2, "summary": {"attacking": 1, "defending": 1,
            "divisions_engaged": 5, "divisions_in_reserve": 19},
            "list": [
                {"id": 5346, "province": 3488, "state": 980, "terrain": "forest", "hours": 72,
                 "since": {"iso": "1940-05-11 06:00"}, "our_side": "attacker",
                 "width": {"terrain": 60.0, "per_extra_direction": 30.0, "directions": 2,
                           "attacker_max": 90.0, "attacker_engaged": 72.0, "full": True},
                 "winning": "defender",
                 "lines": [{"line": "terrain", "side": "attacker", "value": -0.15},
                           {"line": "river", "side": "attacker", "divisions_crossing": 13,
                            "crossings": [{"from": 3448, "river": "small", "value": -0.3}]}],
                 "attacker": side("attacker", ["GER"], 4, 19, 34.9, 122.0),
                 "defender": side("defender", ["BEL"], 5, 0, 33.0, 205.0, 0.0, "tactic_basic_defend"),
                 "not_read": ["night"]},
                {"id": 5343, "province": 6500, "state": 35, "terrain": "plains", "hours": 86,
                 "since": {"iso": "1940-05-11 00:00"}, "our_side": "attacker",
                 "width": {"terrain": 70.0, "per_extra_direction": 35.0, "directions": 1,
                           "attacker_max": 70.0, "attacker_engaged": 12.0, "full": False},
                 "winning": "defender", "lines": [],
                 "attacker": side("attacker", ["GER"], 1, 0, 13.6, 20.0, tactic="tactic_basic_attack"),
                 "defender": side("defender", ["HOL"], 2, 0, 51.6, 900.0, 0.0, "tactic_ambush")},
            ]}


class Battles(unittest.TestCase):
    def test_battle_read_becomes_findings_and_a_sitrep_block(self):
        with open(RECORDED) as f:
            raw = json.load(f)
        states = {"LUX": raw.pop("states_LUX")}
        raw["battles"] = battles_body()
        s = build(raw, states_by_tag=states, trigger="start")
        self.assertTrue(s["battles"]["readable"])
        self.assertEqual(s["battles"]["list"][0]["our_reserve"], 19)
        fs = F.findings(s, [], {})
        got = codes(fs)
        self.assertIn("battle_reserve_waiting", got)
        self.assertIn("battle_across_river", got)
        self.assertIn("battle_being_lost", got)
        self.assertIn("battle_low_organisation", got)
        text = " ".join(f["text"] for f in fs if f["code"] == "battle_reserve_waiting")
        self.assertIn("19 of our divisions in reserve", text)
        out = sitrep.render(s, [], "t", fs)
        self.assertIn("BATTLES 2", out)
        self.assertIn("3488 (forest, st 980) we attacker vs BEL 72h: line 4+19 reserve", out)

    def test_no_battle_read_is_marked_missing(self):
        s = build({}, trigger="start")
        self.assertFalse(s["battles"]["readable"])

    def test_attacks_lost_at_less_organisation_than_the_defender_read_attacking_exhausted(self):
        # w129a: France attacked at organisation 26-36, 4-7 of 6-11 attacks lost
        def row(win, ours, theirs):
            return {"province": 1, "we": "attacker", "winning": win, "our_org": ours,
                    "their_org": theirs, "our_planning": 0.12, "enemy": ["FRA"]}
        snap = {"battles": {"readable": True, "list": [
            row("defender", 31.0, 55.0), row("defender", 28.0, 60.0), row("attacker", 40.0, 20.0)]}}
        got = [f for f in F.attacking_exhausted(snap)]
        self.assertEqual([f["code"] for f in got], ["attacking_exhausted"])
        self.assertEqual(got[0]["subject"], "FRA")
        self.assertIn("2 of our 3 attacks", got[0]["text"])
        # most attacks won, or lost at more organisation than theirs: not exhaustion
        snap["battles"]["list"] = [row("defender", 31.0, 55.0), row("attacker", 40.0, 20.0),
                                   row("defender", 60.0, 50.0)]
        self.assertEqual(F.attacking_exhausted(snap), [])
        # the executor's own word, from its done-memory (runfiles)
        from hoi4_live.observe import runfiles
        ops = runfiles.operations({"op:op_france:exec": 1, "op:op_france:exhausted:Army 7": 2,
                                   "op:op_france:readyheld:Army 9": 3})
        self.assertEqual(ops["op_france"]["exhausted"], ["Army 7"])
        self.assertEqual(ops["op_france"]["resting"], ["Army 9"])
        got = F.attacking_exhausted({"executor": {"operations": ops}})
        self.assertEqual([(f["code"], f["subject"]) for f in got], [("attacking_exhausted", "Army 7")])


class WarCadence(unittest.TestCase):
    def test_a_war_day_without_a_war_turn_is_an_issue_with_its_cause(self):
        # p141b: 51 of 84 war days without an acting war turn
        from hoi4_live.observe import findings as Fd
        from hoi4_live.observe import issue_rules
        def snap(silent):
            return {"lane_turns": [{"kind": "war_idle", "war_days": 10, "silent_days": len(silent),
                                    "silent": [{"day": d, "cause": c} for d, c in silent]}]}
        a = snap([(1, "the war's turn was not offered in 2 tick(s): the wall went to: politics 21.0 s")])
        got = Fd.war_cadence(a, [])
        self.assertEqual([f["code"] for f in got], ["war_day_without_turn"])
        self.assertIn("politics 21.0 s", got[0]["text"])
        self.assertIn("war_day_without_turn", issue_rules.RULES)
        # nothing new since the previous snapshot: no finding; one more day: one finding of 1
        self.assertEqual(Fd.war_cadence(a, [a]), [])
        b = snap([(1, "x"), (4, "offered 3 time(s), 2 war order(s) waited for the input every time")])
        got = Fd.war_cadence(b, [a])
        self.assertEqual(got[0]["numbers"]["new"], 1)
        self.assertIn("day 4", got[0]["text"])
        self.assertNotIn("day 1", got[0]["text"])
        # no row (no war): nothing
        self.assertEqual(Fd.war_cadence({}, []), [])


class EquipmentShort(unittest.TestCase):
    def test_a_short_archetype_names_what_its_lines_make_not_an_unread_net(self):
        # t1939n: "+0.0/day" for support equipment whose line made 4.25 a day
        from hoi4_live.observe import findings as Fd
        row = {"archetype": "support_equipment", "fielded_short": 126.0, "stockpile": 0.0,
               "net_per_day": None, "produced_per_day": 4.25, "production_lines": 1}
        got = [f for f in Fd.supply_and_stock({"production": {"stockpile": [row]}})
               if f["code"] == "equipment_short"]
        self.assertEqual(got[0]["severity"], "medium")
        self.assertIn("make 4.2/day", got[0]["text"])
        self.assertIn("30 days", got[0]["text"])
        none = dict(row, produced_per_day=0.0, production_lines=0)
        got = [f for f in Fd.supply_and_stock({"production": {"stockpile": [none]}})
               if f["code"] == "equipment_short"]
        self.assertEqual(got[0]["severity"], "high")
        self.assertIn("add a line", got[0]["text"])


if __name__ == "__main__":
    unittest.main()
