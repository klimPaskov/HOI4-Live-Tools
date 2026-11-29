"""evaluators/logistics.py: the fuel ledger (capacity, gain, use, stock target per war day) and the axis supply graph
(widest railway path, sources, the installed game's Germany against Poland when present); divstats fuel per battalion."""
import os
import sys
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import evaluators_fixture as fx  # noqa: E402

from hoi4facts import divstats  # noqa: E402
from hoi4facts.evaluators import logistics  # noqa: E402

BUILDINGS = """
buildings = {
    e121_silo = { base_cost = 5000 country_modifiers = { modifiers = { max_fuel_building = 10.0 } } }
    e121_refinery = { base_cost = 14500 country_modifiers = { modifiers = { fuel_gain_from_states = 2.0 } } }
}
"""
DEFINES = """
NDefines.NCountry.BASE_FUEL_CAPACITY = 1000
NDefines.NCountry.BASE_FUEL_GAIN = 2.0
NDefines.NCountry.BASE_FUEL_GAIN_PER_OIL = 2
NDefines.NCountry.STARTING_FUEL_RATIO = 0.25
NDefines.NMilitary.ARMY_FUEL_COST_MULT = 0.5
NDefines.NMilitary.ARMY_COMBAT_FUEL_MULT = 1.0
NDefines.NMilitary.ARMY_MOVEMENT_FUEL_MULT = 1.0
NDefines.NAir.FUEL_COST_MULT = 0.35
"""
EXTRA = {"common/buildings/zz_e121.txt": BUILDINGS, "common/defines/zz_e121.lua": DEFINES}


class FuelLedgerTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.sit = fx.situation(state={"buildings": {"e121_silo": 2, "e121_refinery": 1}, "resources": {"oil": 3}},
                               extra=EXTRA)

    def test_capacity_and_gain_from_the_buildings(self):
        r = logistics.fuel(self.sit, [])
        self.assertEqual(r["capacity"], 1000 + 1000 * 2 * 10)
        f = 1 + self.sit.modifier("fuel_gain_factor")
        fs = 1 + self.sit.modifier("fuel_gain_factor_from_states")
        self.assertAlmostEqual(r["gain_hour"], round(2 + 2 * 3 * f + 2 * 1 * fs, 2))
        self.assertEqual(r["levels"], {"e121_silo": 2.0, "e121_refinery": 1.0})
        self.assertIsNone(r["days_carried"])                       # nothing burns: the stock does not fall

    def test_use_target_and_fixes(self):
        divs = [{"name": "armour", "count": 4, "fuel": 25.0}]
        r = logistics.fuel(self.sit, divs, war_days=30)
        use = 4 * 25.0 * 0.5 * (1 + 1)
        self.assertAlmostEqual(r["use_hour"], use)
        self.assertEqual(r["per_war_day"], round(24 * (use - r["gain_hour"])))
        self.assertEqual(r["target"], round(30 * 24 * (use - r["gain_hour"])))
        self.assertGreater(r["shortfall"], 0)
        self.assertEqual(r["refineries_for_shortfall"]["building"], "e121_refinery")
        self.assertEqual(r["silos"]["building"], "e121_silo")      # the target is above capacity
        self.assertAlmostEqual(r["days_carried"], round(r["stock_at_war"] / r["per_war_day"], 1))

    def test_history_fuel_ratio_sets_the_start_stock(self):
        """A history file's set_fuel_ratio is the day-one stock (GER 0.8: g126b/g129a read 0.80 of capacity);
        STARTING_FUEL_RATIO is only the default when the history sets none."""
        base = os.path.join(fx.GAME, "history", "countries", "AAA - Alpha.txt")
        with open(base, encoding="utf-8") as fh:
            hist = fh.read() + "\nset_fuel_ratio = 0.8\n"
        sit = fx.situation(state={"buildings": {"e121_silo": 2}, "resources": {"oil": 0}},
                           extra=dict(EXTRA, **{"history/countries/AAA - Alpha.txt": hist}))
        r = logistics.fuel(sit, [])
        self.assertAlmostEqual(r["stock_now"], 0.8 * r["capacity"], delta=1)
        self.assertIn("set_fuel_ratio 0.8", r["stock_from"])
        d = logistics.fuel(self.sit, [])
        self.assertAlmostEqual(d["stock_now"], 0.25 * d["capacity"], delta=1)
        self.assertIn("STARTING_FUEL_RATIO", d["stock_from"])

    def test_live_stock_and_planes(self):
        sit = fx.situation(state={"fuel": {"stock": 500.0, "capacity": 900.0}, "resources": {"oil": 0}}, extra=EXTRA)
        r = logistics.fuel(sit, [], planes=[{"name": "f", "count": 100, "fuel": 0.2, "mission": "AIR_SUPERIORITY"}])
        self.assertEqual(r["capacity"], 900)
        self.assertEqual(r["stock_now"], 500)
        self.assertEqual(r["stock_from"], "live snapshot")
        self.assertAlmostEqual(r["use_hour"], round(100 * 0.2 * 1.0 * 0.35, 2))


class FuelBuildAndTrainingTest(unittest.TestCase):
    """Refineries counted with their peace output, silos when the target is above capacity, training against the
    stock (study g126b: thirteen training wings emptied the stock by June 1936)."""

    @classmethod
    def setUpClass(cls):
        cls.sit = fx.situation(state={"buildings": {"e121_silo": 2}, "resources": {"oil": 0}}, extra=EXTRA)
        cls.divs = [{"name": "armour", "count": 4, "fuel": 25.0}]

    def solve_holds(self, r, war_days):
        rf, sl = r["refineries_for_shortfall"], r.get("silos") or {"count": 0, "per_level": 0}
        from hoi4facts.world import day_number
        hb = (day_number(r["war_date"]) - day_number(rf["built_by"])) * 24
        cap = r["capacity"] + sl["count"] * sl["per_level"]
        stock = min(cap, r["stock_now"] + r["gain_hour"] * hb + rf["count"] * rf["per_level_hour"] * hb)
        need = (r["use_hour"] - r["gain_hour"] - rf["count"] * rf["per_level_hour"]) * 24 * war_days
        return stock >= need - 1

    def test_peace_output_lowers_the_refinery_count(self):
        r = logistics.fuel(self.sit, self.divs, war_date="1937.1.1", war_days=30)
        self.assertTrue(self.solve_holds(r, 30))
        self.assertLessEqual(r["refineries_for_shortfall"]["count"], r["refineries_war_only"]["count"])
        self.assertEqual(r["build_cost"], r["refineries_for_shortfall"]["count"] * 14500 + r["silos"]["count"] * 5000)
        late = logistics.fuel(self.sit, self.divs, war_date="1937.1.1", war_days=30, build_date="1936.12.1")
        self.assertGreaterEqual(late["refineries_for_shortfall"]["count"], r["refineries_for_shortfall"]["count"])
        self.assertEqual([x["built_by"] for x in r["by_build_date"]][0], self.sit.world.date)

    def test_training_burns_the_peace_stock_and_the_budget_says_how_many(self):
        base = logistics.fuel(self.sit, self.divs, war_date="1936.3.1", war_days=1)
        t = logistics.fuel(self.sit, self.divs, war_date="1936.3.1", war_days=1, training={"planes": 10, "fuel": 0.5})
        per = 0.5 * logistics.mission_costs(self.sit).get("TRAINING", 1.0) * 0.35
        hours = t["peace_training"]["hours"]
        self.assertAlmostEqual(t["peace_training"]["fuel_hour"], round(10 * per, 2))
        self.assertAlmostEqual(base["stock_at_war"] - t["stock_at_war"],
                               min(base["stock_at_war"], 10 * per * hours), delta=1)
        tb = logistics.fuel(self.sit, [], war_date="1936.3.1", war_days=1, training={"planes": 0, "fuel": 0.5},
                            floor=0.25)["training_budget"]
        self.assertEqual(tb["floor_from"], "given (plan manage.air_training_fuel)")
        self.assertEqual(tb["planes_steady"], int(base["gain_hour"] / per))
        keep = 0.25 * base["capacity"]
        self.assertEqual(tb["planes_until_war"],
                         max(0, int((base["stock_now"] + base["gain_hour"] * hours - keep) / (per * hours))))


class PeaceLedgerTest(unittest.TestCase):
    """The peace ledger: income without a factor on the base gain, each consumer, the zero and floor dates."""

    def test_income_takes_the_factor_on_oil_and_refineries_only(self):
        sit = fx.situation(state={"buildings": {"e121_refinery": 1}, "resources": {"oil": 1},
                                  "modifiers": {"fuel_gain_factor": 0.1, "fuel_gain_factor_from_states": 0.5}},
                           extra=EXTRA)
        inc = logistics.fuel_income(sit)
        self.assertAlmostEqual(inc["hour"], 2 + 2 * 1 * 1.1 + 2 * 1 * 1.5)
        self.assertEqual(inc["oil_from"], "live snapshot (excess oil)")
        self.assertAlmostEqual(logistics.fuel_income(sit, oil=0)["hour"], 2 + 3.0)

    def test_nothing_burns_the_stock_rises_to_the_capacity(self):
        sit = fx.situation(state={"fuel": {"stock": 500.0, "capacity": 900.0}, "resources": {"oil": 0},
                                  "date": "1936.1.1"}, extra=EXTRA)
        r = logistics.peace_fuel(sit, "1936.12.1")
        self.assertIsNone(r["zero_date"])
        self.assertAlmostEqual(r["net_hour"], r["income"]["hour"])
        self.assertEqual(r["by_month"][-1]["stock"], 900)          # capped at the capacity
        self.assertEqual(r["fixes"], {})

    def test_air_training_drains_to_a_dated_zero(self):
        sit = fx.situation(state={"fuel": {"stock": 1000.0, "capacity": 2000.0}, "resources": {"oil": 0},
                                  "date": "1936.1.1"}, extra=EXTRA)
        r = logistics.peace_fuel(sit, "1937.1.1", air_training={"planes": 100, "fuel": 1.0}, floor=0.25)
        per = 100 * 1.0 * logistics.mission_costs(sit).get("TRAINING", 1.0) * 0.35
        self.assertAlmostEqual(r["use_hour"], round(per, 3))
        net = r["income"]["hour"] - per
        self.assertAlmostEqual(r["net_hour"], round(net, 3))
        from hoi4facts.world import day_number
        self.assertEqual(day_number(r["zero_date"]) - day_number("1936.1.1"), int(1000 / (-net * 24)))
        self.assertEqual(day_number(r["floor_date"]) - day_number("1936.1.1"), int(500 / (-net * 24)))
        self.assertEqual(r["fixes"]["largest_consumer"], "air training: 100 planes")
        self.assertEqual(r["fixes"]["refineries"]["building"], "e121_refinery")
        self.assertGreaterEqual(r["fixes"]["oil_to_import"] * 2.0 * (1 + sit.modifier("fuel_gain_factor")), -net)


class RailTest(unittest.TestCase):
    def test_widest_path_keeps_the_best_bottleneck(self):
        g = {"railways": [{"level": 1, "provinces": [1, 2, 3]}, {"level": 3, "provinces": [1, 4, 5, 3]}]}
        edges = logistics._rail_edges(g)
        best = logistics.widest_rail(edges, 1, {1, 2, 3, 4, 5})
        self.assertEqual(best[3][0], 3)                           # the longer level-3 line beats the level-1 one
        self.assertEqual(best[3][1], 3)
        self.assertEqual(logistics._rail_segment(best, 3), [(1, 4), (4, 5), (5, 3)])
        self.assertNotIn(6, best)

    def test_no_map_is_said(self):
        sit = fx.situation(extra=EXTRA)
        r = logistics.axis_supply(sit, "BBB")
        self.assertIn("error", r)


class DivisionFuelTest(unittest.TestCase):
    def test_fuel_once_per_battalion_with_the_own_mult(self):
        sit = fx.situation(state={"techs": ["e_inf", "t_a"]})
        data = divstats.Data(sit.game)
        data.units["e121_mot"] = {"width": 2.0, "support": False, "need": {"e121_truck": 36.0}, "factors": {},
                                  "max_strength": 10.0, "max_organisation": 30.0, "categories": set(), "types": set(),
                                  "logistic": {"own_equipment_fuel_consumption_mult": 0.5}, "transport": None,
                                  "affects_speed": True, "terrain_move": {}}
        data.units["e121_log"] = dict(data.units["e121_mot"], support=True, need={},
                                      logistic={"fuel_consumption_factor": -0.1})
        data.equipment["e121_truck"] = {"stats": {}, "logistic": {"fuel_consumption": 1.2, "maximum_speed": 12.0},
                                        "archetype": None, "year": 0.0, "parent": None, "type": None,
                                        "is_archetype": False, "module_mult": {}}
        div = divstats.division(data, ["e121_mot", "e121_mot"], ["e121_log"], {}, [])
        self.assertAlmostEqual(div["fuel"], round(2 * 1.2 * 0.5 * (1 - 0.1), 3))


@unittest.skipUnless(fx.REAL and os.path.isdir(os.path.join(fx.REAL, "common", "units")), "no installed game")
class RealGameTest(unittest.TestCase):
    def test_germany_poland_axes(self):
        sit = fx.real_situation("GER", "1939.9.1", bookmark="1936.1.1")
        r = logistics.axis_supply(sit, "POL", div_supply=2.3, divisions=3)
        axes = {a["enemy_state"]: a for a in r["axes"]}
        self.assertGreaterEqual(len(axes), 5)
        self.assertTrue(all(a["supply"] >= 0 for a in axes.values()))
        fed = [s for a in axes.values() for s in a["sources"] if "port" in (s.get("fed_from") or "")]
        self.assertTrue(fed)                                       # East Prussia: fed through its port
        self.assertTrue(any(a["advance"] and a["advance"][0]["best"] < max(a["flows"].values(), default=9)
                            for a in axes.values() if a["flows"]))
        self.assertGreater(r["capital_supply"], 5)

    def test_germany_fuel(self):
        sit = fx.real_situation("GER", "1939.9.1", bookmark="1936.1.1")
        r = logistics.fuel(sit, [{"name": "armour", "count": 6, "fuel": 24.0}], war_date="1939.9.1", war_days=30)
        self.assertGreater(r["capacity"], 50000)
        self.assertGreater(r["gain_hour"], 2)
        self.assertGreater(r["days_carried"], 0)
        self.assertIn("AIR_SUPERIORITY", logistics.mission_costs(sit))
        self.assertEqual(logistics.mission_costs(sit)["TRAINING"], 0.6)

    def test_germany_fuel_build_by_date_and_training_budget(self):
        sit = fx.real_situation("GER", "1939.9.1", bookmark="1936.1.1")
        divs = [{"name": "armour", "count": 21, "fuel": 24.3}]
        planes = [{"name": "cas", "count": 1270, "fuel": 0.21, "mission": "CAS"}]
        r = logistics.fuel(sit, divs, war_date="1939.9.1", war_days=30, planes=planes, build_date="1938.7.1",
                           training={"planes": 0, "fuel": 0.21})
        self.assertLess(r["refineries_for_shortfall"]["count"], r["refineries_war_only"]["count"])
        counts = [x["refineries"] for x in r["by_build_date"]]
        self.assertEqual(counts, sorted(counts))                   # a later build needs more refineries
        tb = r["training_budget"]
        self.assertAlmostEqual(tb["per_plane_hour"], round(0.21 * 0.6 * 0.35, 4))
        self.assertGreater(tb["planes_steady"], 0)
        drained = logistics.fuel(sit, [], war_date="1936.6.29", training={"planes": 13 * 66, "fuel": 0.21})
        self.assertLess(drained["stock_at_war"], drained["stock_now"])  # g126b: training wings drain the stock


@unittest.skipUnless(fx.REAL and os.path.isdir(os.path.join(fx.REAL, "common", "units")), "no installed game")
class RealPeaceFuelTest(unittest.TestCase):
    """Against the build-up bu141a (1.20.1, GER): income 4.20 an hour after free trade (excess oil 4 - 3 = 1), and
    Panzergruppe Ost's exercise (3 Panzer-Division + 1 motorised) 23.7 an hour measured."""

    def test_germany_resources_take_the_infrastructure_bonus(self):
        sit = fx.real_situation("GER", "1936.1.1")
        bal = sit.world.resources("GER")["balance"]
        self.assertEqual(bal["oil"]["produced"], 4.0)              # read live: 4
        self.assertEqual(bal["steel"]["produced"], 301.0)          # read live: 301
        self.assertEqual(bal["oil"]["balance"], 3.0)               # limited_exports: 4 - 1
        self.assertEqual(bal["steel"]["exported"], 75.0)           # 301 x 0.25 = 75.25 in whole units

    def test_germany_peace_ledger_matches_the_build_up(self):
        sit = fx.real_situation("GER", "1936.1.1")
        pz = {d["template"]: d for d in logistics.fielded_divisions(sit)}
        self.assertAlmostEqual(pz["Panzer-Division"]["fuel"], 12.6)       # Panzer I Ausf. A 2.25 x 4 + 3 x 1.2
        self.assertIn("Panzer I Ausf. A", pz["Panzer-Division"]["equipment"][0])
        self.assertEqual(pz["Infanterie-Division"]["fuel"], 0.0)
        r = logistics.peace_fuel(sit, "1939.8.20", exercise="all", trade_law="free_trade")
        self.assertAlmostEqual(r["income"]["hour"], 4.2, places=3)
        self.assertAlmostEqual(r["use_hour"] / 23.7, 1.0, delta=0.1)
        none = logistics.peace_fuel(sit, "1939.8.20", exercise=["Infanterie-Division"], trade_law="free_trade")
        self.assertEqual(none["use_hour"], 0.0)
        self.assertIsNone(none["zero_date"])

    def test_germany_fleet_training_matches_study_g141a(self):
        """g141a trained every German task force with nothing else burning: 42.8 an hour (limited exports, 01.16-02.23)."""
        sit = fx.real_situation("GER", "1936.1.1")
        r = logistics.peace_fuel(sit, "1936.12.1", fleet_training="all")
        self.assertAlmostEqual(r["use_hour"] / 42.8, 1.0, delta=0.1)
        self.assertTrue(all("variant" in x["why"] for x in r["rows"]))

    def test_four_countries(self):
        for tag in ("GER", "ITA", "SOV", "JAP"):
            sit = fx.real_situation(tag, "1936.1.1")
            r = logistics.peace_fuel(sit, "1939.9.1", exercise="all", fleet_training="all")
            self.assertGreater(r["income"]["hour"], 0, tag)
            self.assertTrue(any(d["fuel"] > 0 for d in r["fielded"]), tag)
            self.assertTrue(any(x["name"].startswith("fleet training") and x["hour"] > 0 for x in r["rows"]), tag)


if __name__ == "__main__":
    unittest.main()
