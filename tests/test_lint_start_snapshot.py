"""A lint start snapshot (scripts/hoi4facts/start_snapshot.py), lint_plan --start-snapshot and the collector
(scripts/collect_start_snapshot.py). Every snapshot and tool answer here is invented.

The lint tests read the installed game and are skipped without it."""

import copy
import json
import os
import sys
import tempfile
import unittest

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, os.path.join(ROOT, "scripts"))

from hoi4facts import lint_plan, start_snapshot  # noqa: E402
from hoi4facts.validate import SNAPSHOT_OOB, oob_of, start_oobs  # noqa: E402
import collect_start_snapshot as collector  # noqa: E402

PLANS = os.path.join(ROOT, "skills", "hoi4-campaign-playbook", "plans")
GAME_DIR = os.environ.get("HOI4_DIR", lint_plan.DEFAULT_GAME_DIR)
HAVE_GAME = os.path.isfile(os.path.join(GAME_DIR, "map", "provinces.bmp"))
_GAME = []


def game():
    if not _GAME:
        _GAME.append(lint_plan.load_game(GAME_DIR))
    return _GAME[0]


def italy_plan():
    with open(os.path.join(PLANS, "italy-ethiopia-1936.plan.json"), encoding="utf-8") as fh:
        return json.load(fh)


def invented(**kw):
    """An invented Italian start: 50 military factories, two lines of 20 and 30, at war with Ethiopia."""
    snap = {"format": start_snapshot.FORMAT, "version": 1, "tag": "ITA", "date": "1936.1.1",
            "factories": {"military": 50, "civilian": 40, "naval": 12},
            "production_lines": [{"equipment": "infantry_equipment_1", "factories": 20, "kind": "military"},
                                 {"equipment": "artillery_equipment_1", "factories": 30, "kind": "military"}],
            "stockpile": {"infantry_equipment_1": 12345},
            "wars": [{"enemy": "ETH"}, {"enemy": "XXA"}], "capitulated": ["XXA"],
            "political_power": 321.0, "research": {"completed": ["infantry_weapons"], "slot_count": 4},
            "air_wings": [{"name": "1 Stormo", "type": "small_plane_airframe_1", "aircraft": 100, "base_state": 2}]}
    snap.update(kw)
    return snap


class SnapshotFormatTest(unittest.TestCase):
    def test_problems_name_what_is_missing(self):
        self.assertEqual(start_snapshot.problems(invented()), [])
        bad = start_snapshot.problems({"format": "x", "version": 2, "date": "soon", "factories": []})
        self.assertTrue(any("format" in b for b in bad))
        self.assertTrue(any("version" in b for b in bad))
        self.assertTrue(any("tag" in b for b in bad))
        self.assertTrue(any("date" in b for b in bad))
        self.assertTrue(any("factories" in b for b in bad))

    def test_every_field_names_its_tool_or_bridge(self):
        for field, (tool, what, status) in start_snapshot.FIELDS.items():
            self.assertIn(status, ("read", "action", "partial", "bridge"), field)
            self.assertTrue(what, field)
            if status == "bridge":
                self.assertEqual(tool, "bridge", field)
            else:
                self.assertTrue(tool.startswith("hoi4_"), field)

    def test_merge_meta_takes_the_snapshot_start(self):
        meta = start_snapshot.merge_meta({"tag": "ITA", "start_date": "1936.1.1", "completed_focuses": ["a"]},
                                         invented(date="1937.03.05", focus={"completed": ["b", "c"]}))
        self.assertEqual(meta["start_date"], "1937.3.5")
        self.assertEqual(meta["completed_focuses"], ["b", "c"])
        self.assertEqual(meta["completed_techs"], ["infantry_weapons"])
        self.assertEqual(meta["_snapshot_digest"], start_snapshot.digest(invented(date="1937.03.05",
                                                                                   focus={"completed": ["b", "c"]})))

    def test_factory_total_prefers_the_game_count(self):
        self.assertEqual(start_snapshot.factory_total(invented(), "military", 7), 50)
        self.assertEqual(start_snapshot.factory_total(invented(factories={}), "military", 7), 7)
        self.assertEqual(start_snapshot.factory_total(None, "naval", 3), 3)

    def test_divisions_without_templates_keep_the_scenario_oob(self):
        snap = invented(divisions=[{"id": "1", "template": None, "state": 2}],
                        templates={"Fanteria": {"regiments": {"infantry": 6}}})
        self.assertIsNone(start_snapshot.oob_rows(snap))
        self.assertTrue(any("divisions and templates are the scenario's" in x
                            for x in start_snapshot.summary(snap)["limits"]))
        typed = invented(divisions=[{"id": "1", "template": "Fanteria", "state": 2}],
                         templates={"Fanteria": {"regiments": [["infantry", "infantry"], ["infantry"]]}})
        rows = start_snapshot.oob_rows(typed)
        self.assertEqual(rows["templates"], {"Fanteria"})
        self.assertEqual(rows["divisions"][0]["state"], 2)
        meta = {"_snapshot": typed}
        self.assertEqual(start_oobs(None, meta), [SNAPSHOT_OOB])
        self.assertEqual(oob_of(None, SNAPSHOT_OOB, None, meta)["divisions"][0]["template"], "Fanteria")

    def test_snapshot_game_overlays_owners_and_buildings_at_its_day_only(self):
        class FakeGame:
            def __init__(self):
                self._cache = {}

            def cached(self, name, fn):
                if name not in self._cache:
                    self._cache[name] = fn()
                return self._cache[name]

            def state_facts(self, ctx, start_date="1936.1.1"):
                return {1: {"owner": "ITA", "controller": "ITA", "vps": {}},
                        2: {"owner": "ITA", "controller": "ITA", "vps": {}},
                        3: {"owner": "ETH", "controller": "ETH", "vps": {}}}

            def states(self):
                return {1: {"provinces": [10]}, 2: {"provinces": [20]}, 3: {"provinces": [30, 31]}}

        base = FakeGame()
        snap = invented(states={"2": {"owner": "ITA", "controller": "ITA"}, "3": {"owner": "ETH", "controller": "ITA"}},
                        factories={"military": 9, "by_state": {"2": {"military": 4, "air_base": 3}}})
        g = start_snapshot.SnapshotGame(base, snap)
        self.assertEqual(g.state_owners(None, "1936.1.1"), {1: None, 2: "ITA", 3: "ETH"})
        self.assertEqual(g.state_facts(None, "1936.1.1")[3]["controller"], "ITA")
        self.assertEqual(g.state_owners(None, "1937.1.1"), {1: "ITA", 2: "ITA", 3: "ETH"})  # another day: the base
        self.assertEqual(start_snapshot.control_provinces(g, None, "1936.1.1", snap), {20, 30, 31})
        built = g.cached("derive:statebuildings:ITA:None:1936.1.1", lambda: {2: {"arms_factory": 1}})
        self.assertEqual(built[2], {"arms_factory": 4, "air_base": 3})
        self.assertNotIn("derive:statebuildings:ITA:None:1936.1.1", base._cache)  # the start stays in the view
        g.cached("techs", lambda: ["shared"])
        self.assertIn("techs", base._cache)  # start-free tables are the Game's


class CollectorTest(unittest.TestCase):
    READS = {
        "hoi4_overview": {"player": "ITA", "date": {"year": 1938, "month": 4, "day": 2},
                          "focus": {"key": "ITA_x"}, "research": [{"slot": 1, "researching": "t2"},
                                                                  {"slot": 0, "researching": "t1"}]},
        "hoi4_economy": {"player": "ITA", "factory_trigger_count": {"military": 30, "civilian": 25, "naval": 6},
                         "political_power": {"exact_rational": {"numerator": 12345, "denominator": 100}}},
        "hoi4_states": {"states": [{"state_id": 2, "owner": "ITA", "controller": "ITA",
                                    "buildings": {"air_base": 2, "arms_factory": 9},
                                    "factories": {"military": 9, "civilian": 3, "naval": 0}},
                                   {"state_id": 7, "owner": "ETH", "controller": "ITA",
                                    "factories": {"military": 1, "civilian": 0, "naval": 0}}]},
        "hoi4_production_lines": {"lines": [{"equipment_id": "infantry_equipment_1", "line_kind": "military",
                                             "factory_counters": {"active_factories_raw_signed": 12},
                                             "output": {"efficiency": 55.5}}]},
        "hoi4_stockpile": {"equipment": [{"archetype": "infantry_equipment", "variants": [
            {"type": "infantry_equipment_1", "amount": 100.0}, {"type": "infantry_equipment_1", "amount": 5.0}]}]},
        "hoi4_template_get": {"templates": [{"template": "Fanteria", "columns": [["infantry", "infantry"]],
                                             "support": ["engineer"], "regimental_support": []}]},
        "hoi4_armies": {"armies": [{"army": "1a Armata", "army_group": "Gruppo", "commander": "X", "main_state": 2,
                                    "divisions": ["d1", "d2"], "states": {"2": 2}}]},
        "hoi4_army_state": {"divisions": [{"id": "d1", "template": "Fanteria", "province": 100, "army": "a1"},
                                          {"id": "d2", "template": "Fanteria", "province": 101, "army": "a1"}],
                            "groups": [{"id": "a1", "name": "1a Armata", "commander": "X"},
                                       {"id": "g1", "name": "Gruppo", "commander": "M"}]},
        "hoi4_air": {"wings": [{"wing": "1 Stormo", "aircraft_type": "small_plane_airframe_1", "aircraft": 50,
                                "air_base": {"state_id": 2}, "region": {"id": 9}}]},
        "hoi4_fleets": {"fleets": [{"fleet": "Squadra", "home_port": {"state_id": 2, "province": 99},
                                    "task_forces": [{"ships_by_type": {"destroyer": 3}},
                                                    {"ships_by_type": {"destroyer": 1, "submarine": 2}}]}]},
        "hoi4_focus_completed": {"completed": ["ITA_a"], "active_key": "ITA_x"},
        "hoi4_research": {"researched": [{"id": "t0"}, {"id": "t00"}]},
        "hoi4_economy_detail": {"laws": {"economy": {"id": "war_economy"}, "conscription": {"id": "volunteer_only"}},
                                "fuel": {"stock": 500.0}},
        "hoi4_wars": {"wars": {"enemies": ["ETH"]}},
        "hoi4_diplomacy_state": {"faction": {"in_faction": False}},
        "hoi4_country_status": {"fields": {"stability": {"value": 0.6}, "war_support": {"value": 0.4},
                                           "manpower": {"value": 1000.0}}},
        "hoi4_convoys": {"convoys": {"total": 50, "free": 20}},
    }

    def test_build_maps_each_read(self):
        snap = collector.build(copy.deepcopy(self.READS))
        self.assertEqual(start_snapshot.problems(snap), [])
        self.assertEqual((snap["tag"], snap["date"]), ("ITA", "1938.4.2"))
        self.assertEqual(snap["factories"]["military"], 30)
        self.assertEqual(snap["factories"]["by_state"]["2"], {"air_base": 2, "arms_factory": 9,
                                                               "industrial_complex": 3, "dockyard": 0})
        self.assertEqual(snap["states"]["7"], {"owner": "ETH", "controller": "ITA"})
        self.assertEqual(snap["production_lines"][0]["factories"], 12)
        self.assertEqual(snap["stockpile"], {"infantry_equipment_1": 105.0})
        self.assertEqual(snap["templates"]["Fanteria"]["regiments"], [["infantry", "infantry"]])
        self.assertEqual([d["army"] for d in snap["divisions"]], ["1a Armata", "1a Armata"])
        self.assertEqual(snap["army_groups"], [{"name": "Gruppo", "commander": "M"}])
        self.assertEqual(snap["air_wings"][0]["base_state"], 2)
        self.assertEqual(snap["navy"]["fleets"][0]["ships"], {"destroyer": 4, "submarine": 2})
        self.assertEqual(snap["focus"], {"completed": ["ITA_a"], "current": "ITA_x"})
        self.assertEqual(snap["research"]["slots"], ["t1", "t2"])
        self.assertEqual(snap["laws"], {"economy": "war_economy", "mobilization": "volunteer_only"})
        self.assertEqual(snap["wars"], [{"enemy": "ETH"}])
        self.assertEqual(snap["faction"], {"name": None, "members": []})
        self.assertEqual(snap["political_power"], 123.45)
        self.assertEqual(snap["convoys"], {"total": 50, "free": 20})
        self.assertEqual(snap["read"]["missing"], ["advisors", "capitulated", "ideas"])

    def test_without_army_state_divisions_carry_no_template(self):
        reads = copy.deepcopy(self.READS)
        del reads["hoi4_army_state"]
        snap = collector.build(reads)
        self.assertEqual([d["template"] for d in snap["divisions"]], [None, None])
        self.assertIsNone(start_snapshot.oob_rows(snap))

    def test_only_pure_reads_are_called(self):
        names = [t for t, _ in collector.READS]
        self.assertFalse(set(names) & set(collector.NEVER))
        with open(os.path.join(ROOT, "docs", "TOOL_REFERENCE.md"), encoding="utf-8") as fh:
            ref = fh.read()
        for t in names:
            head = ref.split(f"### `{t}`", 1)
            self.assertEqual(len(head), 2, t)
            first = [ln for ln in head[1].splitlines() if ln.strip()][0]
            self.assertTrue(first.startswith("_read_."), f"{t}: {first[:40]}")

    def test_from_calls_takes_the_last_good_answer(self):
        with tempfile.TemporaryDirectory() as d:
            path = os.path.join(d, "calls.jsonl")
            rows = [{"tool": "hoi4_economy", "utc": 1, "body": json.dumps({"player": "ITA", "n": 1})},
                    {"tool": "hoi4_economy", "utc": 2, "body": json.dumps({"player": "ITA", "n": 2})},
                    {"tool": "hoi4_economy", "utc": 3, "isError": True, "body": "no"},
                    {"tool": "hoi4_states", "utc": 4, "args": {"query": "64"}, "body": {"states": []}},
                    {"tool": "hoi4_template_get", "utc": 5, "args": {"template": "X"}, "body": {"templates": []}},
                    {"tool": "hoi4_army_move", "utc": 6, "body": {}}]
            with open(path, "w", encoding="utf-8") as fh:
                fh.write("\n".join(json.dumps(r) for r in rows) + "\n")
            reads, when = collector.read_calls(path)
            self.assertEqual(reads["hoi4_economy"]["n"], 2)
            self.assertNotIn("hoi4_states", reads)
            self.assertNotIn("hoi4_template_get", reads)
            self.assertNotIn("hoi4_army_move", reads)
            reads, _ = collector.read_calls(path, before_utc=1)
            self.assertEqual(reads["hoi4_economy"]["n"], 1)


@unittest.skipUnless(HAVE_GAME, f"game files not found at {GAME_DIR}")
class LintWithSnapshotTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.game = game()
        cls.plan = italy_plan()
        cls.base = lint_plan.lint(copy.deepcopy(cls.plan), cls.game)
        cls.snap = lint_plan.lint(copy.deepcopy(cls.plan), cls.game, snapshot=invented())
        cls.after = lint_plan.lint(copy.deepcopy(cls.plan), cls.game)

    def test_the_world_starts_from_the_snapshot(self):
        f = self.snap["facts"]
        self.assertEqual(f["military_factories"]["start"], 50)
        self.assertEqual(f["day0"]["military_factories"], 50)
        self.assertEqual(f["day0"]["on_start_lines"], 50)
        self.assertEqual(f["start_snapshot"]["tag"], "ITA")
        self.assertIn("production_lines", f["start_snapshot"]["provided"])
        self.assertIn("templates", f["start_snapshot"]["from_history"])
        self.assertNotEqual(self.base["facts"]["military_factories"]["start"], 50)

    def test_no_snapshot_leaks_into_a_later_lint(self):
        self.assertEqual(json.dumps(self.base, sort_keys=True, default=sorted),
                         json.dumps(self.after, sort_keys=True, default=sorted))
        self.assertNotIn("start_snapshot", self.base["facts"])

    def test_world_country_wars_and_air(self):
        lt = lint_plan.Lint(copy.deepcopy(self.plan), self.game, snapshot=invented())
        w = lt.world
        self.assertEqual(w.at_war_with("ITA"), ["ETH"])  # XXA capitulated: out of the start wars
        c = w.country("ITA")
        self.assertEqual(c["political_power"]["v"], 321.0)
        self.assertEqual(c["research_slots"]["v"], 4)
        self.assertEqual(c["stockpile"][0]["amount"], 12345)
        self.assertEqual(w.oob("ITA")["air"][0]["amount"], 100)
        self.assertEqual([r["factories"] for r in lt.start_lines()], [20, 30])
        self.assertEqual(lt.capitulation_days()["XXA"], lint_plan.derive.day("1936.1.1") - 1)

    def test_a_snapshot_of_another_country_is_an_error(self):
        out = lint_plan.lint(copy.deepcopy(self.plan), self.game, snapshot=invented(tag="ETH"))
        self.assertTrue(any(f["rule"] == "plan.start_snapshot" and f["severity"] == "error" and "ETH" in f["message"]
                            for f in out["findings"]))

    def test_the_plan_may_name_its_snapshot(self):
        with tempfile.TemporaryDirectory() as d:
            path = os.path.join(d, "snap.json")
            with open(path, "w", encoding="utf-8") as fh:
                json.dump(invented(), fh)
            plan = copy.deepcopy(self.plan)
            plan.setdefault("_validator", {})["start_snapshot"] = path
            lt = lint_plan.Lint(plan, self.game)
            self.assertIsNotNone(lt.snapshot)
            self.assertEqual(lt.facts["start_snapshot"]["digest"], start_snapshot.digest(invented()))
            plan["_validator"]["start_snapshot"] = os.path.join(d, "missing.json")
            lt = lint_plan.Lint(plan, self.game)
            self.assertIsNone(lt.snapshot)
            self.assertTrue(any(f["rule"] == "plan.start_snapshot" for f in lt.findings))

    def test_main_resolves_the_named_snapshot_beside_the_plan(self):
        with tempfile.TemporaryDirectory() as d:
            with open(os.path.join(d, "snap.json"), "w", encoding="utf-8") as fh:
                json.dump(invented(), fh)
            plan = copy.deepcopy(self.plan)
            plan.setdefault("_validator", {})["start_snapshot"] = "snap.json"
            with open(os.path.join(d, "plan.json"), "w", encoding="utf-8") as fh:
                json.dump(plan, fh)
            self.assertEqual(start_snapshot.resolve_path(os.path.join(d, "plan.json"), "snap.json"),
                             os.path.join(d, "snap.json"))


if __name__ == "__main__":
    unittest.main()
