"""evaluators/force.py: force needed and the land doctrines compared; the installed game when present
(Germany against Poland, Hungary against Czechoslovakia)."""
import os
import sys
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import evaluators_fixture as fx  # noqa: E402

from hoi4facts.evaluators import force  # noqa: E402


TRACKS = """
infantry = { mastery = { multiplier = 1.0 categories = { category_all_infantry } } }
support = { mastery = { multiplier = 1.0 categories = { category_artillery } } }
"""
SUBDOCTRINES = """
e_hold = { track = infantry xp_cost = 100 available = { always = yes }
    infantry = { defense = 0.2 }
    rewards = { r1 = { infantry = { soft_attack = 0.1 } } r2 = { infantry = { breakthrough = 0.5 } } } }
e_push = { track = infantry xp_cost = 100 available = { always = yes } xor = { e_guns }
    infantry = { breakthrough = 0.3 soft_attack = 0.2 }
    rewards = { r1 = { infantry = { soft_attack = 0.1 } } } }
e_locked = { track = infantry xp_cost = 100 available = { has_completed_special_project = e_project }
    infantry = { defense = 5.0 } }
e_guns = { track = support xp_cost = 100 available = { always = yes } xor = { e_push }
    infantry = { soft_attack = 0.05 } }
e_plain = { track = support xp_cost = 100 available = { }
    infantry = { soft_attack = 0.01 } }
"""


UNITS = """
sub_units = {
    infantry = { group = infantry combat_width = 2 manpower = 1000 max_organisation = 30 max_strength = 10
        need = { infantry_equipment = 100 } }
}
"""
EQUIPMENT = """
equipments = {
    infantry_equipment = { is_archetype = yes build_cost_ic = 0.43 soft_attack = 3 hard_attack = 0.5 defense = 20
        breakthrough = 2 }
    infantry_equipment_1 = { year = 1936 archetype = infantry_equipment build_cost_ic = 0.5 soft_attack = 4
        hard_attack = 0.5 defense = 22 breakthrough = 3 }
}
"""


class SubdoctrineFixtureTest(unittest.TestCase):
    def test_one_per_track_by_value_with_gate_and_xor(self):
        sit = fx.situation(state={"techs": ["e_inf"]}, extra={
            "common/doctrines/tracks/land_doctrine_tracks.txt": TRACKS,
            "common/doctrines/subdoctrines/land/e121.txt": SUBDOCTRINES,
            "common/units/infantry.txt": UNITS, "common/units/equipment/zz_e121_inf.txt": EQUIPMENT})
        r = force.subdoctrines(sit, ["BBB"], reach=1)
        tracks = {t["track"]: t for t in r["tracks"]}
        self.assertEqual(set(tracks), {"infantry", "support"})
        inf = {c["subdoctrine"]: c for c in tracks["infantry"]["candidates"]}
        self.assertIsNotNone(inf["e_locked"]["gate"])                      # a special project: never chosen
        self.assertNotEqual(tracks["infantry"]["chosen"], "e_locked")
        self.assertGreater(inf["e_hold"]["results"]["all"]["value"], inf["e_hold"]["results"]["base"]["value"])
        chosen = {t["chosen"] for t in r["tracks"]}
        self.assertFalse({"e_push", "e_guns"} <= chosen)                   # xor across tracks
        self.assertIn(tracks["support"]["chosen"], ("e_guns", "e_plain"))
        sup = {c["subdoctrine"]: c for c in tracks["support"]["candidates"]}
        self.assertIsNone(sup["e_plain"]["gate"])                           # an empty `available` is open


def _read(date, grand, tracks):
    return {"date": date, "read": {"folders": [{"folder": "land", "grand_doctrine": {"id": grand}, "tracks": [
        {"track": t, "subdoctrine": {"id": s} if s else None, "mastery": m, "banked_mastery": 0.0}
        for t, s, m in tracks]}], "cost_reductions": {"entries": [
            {"name": "e_school", "folder": "land", "reduction": 0.25, "uses_left": 1},
            {"name": "e_academy", "folder": "land", "reduction": 0.5, "uses_left": 2},
            {"name": "e_spent", "folder": "land", "reduction": 0.5, "uses_left": 0},
            {"name": "e_navy", "folder": "naval", "reduction": 0.5, "uses_left": 1}]}}}


class DoctrineSwapAndMasteryTest(unittest.TestCase):
    """The swap price stacks every reduction held; a swap loses all mastery; the mastery rate is measured, never
    assumed (live 126/129: GER 105.29 -> 80.29 XP with 0.25 + 0.5 held; 1688.8 mastery lost)."""

    def setUp(self):
        self.sit = fx.situation(state={"techs": ["e_inf"]}, extra={
            "common/doctrines/tracks/land_doctrine_tracks.txt": TRACKS,
            "common/doctrines/subdoctrines/land/e121.txt": SUBDOCTRINES,
            "common/defines/zz_e135.lua": "NDefines.NDoctrines.MAX_MONTHLY_MASTERY_GAIN = 40.0\n"})

    def test_price_is_the_sum_of_the_land_reductions_held(self):
        live = _read("1936.7.1", "e_grand", [("infantry", "e_hold", 120.0)])["read"]
        p = force.swap_price(self.sit, "land", live=live, xp_cost=100)
        self.assertEqual(p["sum"], 0.75)                       # spent and naval reductions left out
        self.assertEqual(p["price"], 25.0)
        self.assertEqual(force.swap_price(self.sit, "land", xp_cost=100)["price"], 100.0)
        loss = force.swap_loss(self.sit, "land", live)
        self.assertEqual(loss["mastery"], 120.0)
        self.assertEqual(loss["subdoctrines"], ["e_hold"])

    def test_mastery_measured_from_two_reads_and_bounded(self):
        reads = [_read("1936.6.1", "e_grand", [("infantry", "e_hold", 50.0), ("support", None, None)]),
                 _read("1936.7.1", "e_grand", [("infantry", "e_hold", 80.0), ("support", None, None)])]
        m = force.mastery_reach(self.sit, "1936.12.27", "land", reads)
        inf = m["tracks"]["infantry"]
        self.assertEqual(inf["rate_day"], 1.0)                  # 30 mastery in 30 days
        self.assertEqual(inf["reach"], 80.0 + 179)              # to 1936.12.27
        self.assertLessEqual(inf["reach"] - inf["now"], inf["bound"])
        fast = [reads[0], _read("1936.7.1", "e_grand", [("infantry", "e_hold", 500.0)])]
        f = force.mastery_reach(self.sit, "1936.12.27", "land", fast)["tracks"]["infantry"]
        self.assertEqual(f["reach"], 500.0 + f["bound"])        # a measured rate above the cap is capped
        self.assertFalse(m["determined"])                       # the support track has no reading
        self.assertIn("support", m["statement"])
        self.assertEqual(force.rewards_by([None, None, 50.0], 100.0, 249.0), 2)   # cumulative: 100, 200, 250
        self.assertEqual(force.rewards_by([None, None, 50.0], 100.0, 250.0), 3)
        off = force.mastery_reach(self.sit, "1937.1.1", "land")
        self.assertIn("engine side", off["statement"])


@unittest.skipUnless(fx.real_situation("GER") is not None, "installed game not found (HOI4_EVAL_GAME / HOI4_DIR)")
class ForceRealGameTest(unittest.TestCase):
    def test_doctrine_prices_from_the_focus_trees(self):
        ger = fx.real_situation("GER")
        tree = {r["focus"]: r for r in force.doctrine_reductions(ger)}
        self.assertEqual((tree["GER_autonomy_in_the_kriegsschulen"]["reduction"],
                          tree["GER_autonomy_in_the_kriegsschulen"]["uses"]), (0.5, 2))
        p = force.swap_price(ger, "land", ["GER_panzer_troops_school", "GER_autonomy_in_the_kriegsschulen"],
                             xp_cost=100)
        self.assertEqual(p["price"], 25.0)                      # the w92b bed: 105.29 -> 80.29
        self.assertEqual(force.doctrine_reductions(fx.real_situation("SOV")), [])
        for tag in ("ITA", "JAP", "HUN", "ETH"):
            self.assertTrue(force.doctrine_reductions(fx.real_situation(tag)), tag)
        m = force.mastery_reach(ger, "1939.9.1")
        self.assertEqual(m["cap_month"], 40.0)
        self.assertEqual(m["tracks"]["armor"]["knee_manpower"], 10000)   # 100000 / the armour multiplier 10


    def test_force_and_doctrines_germany_poland(self):
        sit = fx.real_situation("GER")
        r = force.needed(sit, "POL", "1939.9.1")
        self.assertGreater(r["enemy"]["divisions"], r["enemy"]["divisions_start"])
        self.assertEqual(r["front_provinces"], 25)
        self.assertGreaterEqual(r["total"], r["front_provinces"])
        d = force.doctrines(sit, ["POL"])
        names = {x["doctrine"] for x in d["rows"]}
        self.assertTrue({"new_mobile_warfare", "superior_firepower", "grand_battleplan", "mass_assault"} <= names)
        self.assertEqual(d["held"], ["new_mobile_warfare"])
        rows = {x["doctrine"]: x for x in d["rows"]}
        gbp = rows["grand_battleplan"]["attack"]["attacker"]["base"]["T14"]
        nmw = rows["new_mobile_warfare"]["attack"]["attacker"]["base"]["T14"]
        self.assertAlmostEqual(gbp["planning"], 0.3 + 0.1 - 0.01 * 14 / 2)      # PLANNING_MAX + max_planning - decay
        self.assertGreater(gbp["R"], nmw["R"])                                   # the higher cap, before milestones
        self.assertIn("coordination_bonus", rows["grand_battleplan"]["unvalued"]["all milestones"])
        self.assertEqual(rows["grand_battleplan"]["price"], 100.0)               # no reduction held at the start
        self.assertEqual(rows["grand_battleplan"]["swap"]["replaces"], "new_mobile_warfare")
        self.assertEqual(rows["new_mobile_warfare"]["price"], 0.0)

    def test_subdoctrines_germany_poland(self):
        r = force.subdoctrines(fx.real_situation("GER", "1939.9.1", bookmark="1936.1.1"), ["POL"],
                               grand="grand_battleplan")
        self.assertEqual(r["grand"], ["grand_battleplan"])
        self.assertEqual(len(r["tracks"]), 4)
        self.assertTrue(all(t["chosen"] for t in r["tracks"]))

    def test_force_minor(self):
        r = force.needed(fx.real_situation("HUN"), "CZE", "1938.1.1")
        self.assertGreater(r["total"], 0)

if __name__ == "__main__":
    unittest.main()
