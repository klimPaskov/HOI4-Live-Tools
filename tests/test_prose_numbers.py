"""plan.prose_numbers (scripts/hoi4facts/prose_numbers.py): the prose of a plan may not contradict its rows.

The cases are the contradictions of the frozen Germany film plan of 5 Dec 2026 (cut6): its line template row was
9 infantry + 2 line artillery (24 wide) while force_design said 7 + 2 at width 20 and a horizon 21; its tank row
was 11 medium + 8 motorised (38 wide) while force_design said 5 medium at width 26; the fighter line was 3
factories on 1937.1.1 while the budget said 7. Widths are the 1.20.1 common/units combat_width values.
"""
import os
import sys
import unittest

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, os.path.join(ROOT, "scripts"))

from hoi4facts import prose_numbers as pn  # noqa: E402

WIDTHS = {"infantry": 2.0, "artillery_brigade": 3.0, "medium_armor": 2.0, "motorized": 2.0, "light_armor": 2.0,
          "mountaineers": 2.0, "fire_support": 0.0}


def plan_cut6(**extra):
    plan = {
        "templates": [
            {"id": "t_pzm_1", "name": "Panzer-Division (M)", "base": "Infanterie-Division (mot.)", "role": "armour",
             "regiments": [["motorized"] * 4, ["motorized"] * 4, ["medium_armor"] * 4, ["medium_armor"] * 4,
                           ["medium_armor"] * 3],
             "why": "the start motorised template (9 motorised, 3 columns) is edited ONCE in place and renamed"},
            {"id": "t_inf_art", "name": "Infanterie-Division", "base": "Infanterie-Division", "role": "line",
             "regiments": [["infantry"] * 3, ["infantry"] * 3, ["infantry"] * 3, ["artillery_brigade"] * 2],
             "why": "e111: kept as e104's 9 infantry + 2 line artillery: Width 24"},
            {"id": "t_gebirg", "name": "Gebirgs-Brigade", "role": "line",
             "regiments": [["mountaineers"] * 3] * 3, "why": "18 wide so two fit a one-direction mountain fight"},
        ],
        "production": [
            {"equipment": "small_plane_airframe_1", "from": "1936.1.1", "remove": True},
            {"equipment": "small_plane_airframe_1", "from": "1936.07.01", "factories": 3},
            {"equipment": "small_plane_airframe_1", "from": "1938.6.1", "factories": 11},
            {"equipment": "small_plane_cas_airframe_1", "from": "1938.1.1", "factories": 7},
            {"equipment": "infantry_equipment_1", "from": "1936.1.1", "factories": 15},
            {"equipment": "infantry_equipment_1", "from": "1939.9.1", "factories": 22},
        ],
        "air_plan": [{"id": "ap_1", "deploy": {"wing_size": 100, "max_wings": 2}}],
    }
    plan.update(extra)
    return plan


def found(plan, widths=WIDTHS):
    return pn.findings(plan, widths)


class ProseNumbersTests(unittest.TestCase):
    def test_cut6_line_row_why_contradicts_its_template(self):
        plan = plan_cut6(force_design={"land": [
            {"template": "Infanterie-Division", "role": "line",
             "why": "attack line: 7 infantry + 2 line artillery, width 20 [R land A10, land §3 1939-41 line offence] "
                    "| PE8: the group front's three armies (24 each), 9 inf + 2 line art"}]})
        msgs = [m for _, m in found(plan)]
        self.assertEqual(len(msgs), 2, msgs)
        self.assertTrue(any("'width 20'" in m and "24 wide" in m for m in msgs))
        self.assertTrue(any("'7 infantry'" in m and "9 infantry" in m for m in msgs))

    def test_cut6_force_design_names_a_template_the_plan_lacks_and_a_wrong_tank_width(self):
        plan = plan_cut6(force_design={"why": (
            "The force outfights the game's own AI: the attack infantry is the new Infanterie-Division (A) "
            "(7 infantry + 2 line artillery, width 20), the armour the new Panzer-Division (M) (5 medium + 8 "
            "motorised, width 26) beside the three start Panzer-Divisionen")}, xp_budget={"army": [
                {"why": "edit Infanterie-Division (mot.) into the tank division"}]})
        msgs = [m for _, m in found(plan)]
        self.assertTrue(any("'Infanterie-Division (A)'" in m for m in msgs), msgs)
        self.assertTrue(any("'width 26'" in m and "38 wide" in m for m in msgs), msgs)
        self.assertTrue(any("'5 medium'" in m and "11 medium_armor" in m for m in msgs), msgs)
        # the (A) variant's own numbers are not pinned on the plan's Infanterie-Division
        self.assertFalse(any("'width 20'" in m for m in msgs), msgs)
        # a base template the rows name is known
        self.assertFalse(any("(mot.)" in m for m in msgs), msgs)
        self.assertEqual(len(msgs), 3, msgs)

    def test_cut6_horizon_role_width_against_every_template_of_the_role(self):
        plan = plan_cut6(horizons=[{"id": "h1", "intent": "factories, 21-width line divisions fully equipped"}])
        msgs = [m for _, m in found(plan)]
        self.assertEqual(len(msgs), 1, msgs)
        self.assertIn("18/24 wide", msgs[0])
        plan["horizons"][0]["intent"] = "factories, 24-width line divisions fully equipped"
        self.assertEqual(found(plan), [])

    def test_cut6_budget_factories_against_the_line_on_the_date(self):
        plan = plan_cut6(force_design={"budget": [
            {"from": "1937.1.1", "why": "fighters 7 factories from 1937.1.1 (the 41 military factories of the "
                                        "forecast): 1,480 fighters staged over Poland by 1939.8.10"},
            {"from": "1938.10.1", "why": "CAS 7 and the medium line 9 on the 51 military factories of 1938.10"}]})
        msgs = found(plan)
        self.assertEqual(len(msgs), 1, msgs)
        self.assertEqual(msgs[0][0], "force_design.budget[0].why")
        self.assertIn("give 3", msgs[0][1])

    def test_a_family_before_its_first_row_has_no_factories(self):
        plan = plan_cut6(force_design={"budget": [{"from": "1937.1.1", "why": "CAS 4 factories from 1937.1.1"}]})
        self.assertIn("give 0", found(plan)[0][1])

    def test_history_citations_stocks_and_underscore_sections_are_not_claims(self):
        plan = plan_cut6(
            force_design={"land": [{"template": "Infanterie-Division",
                                    "why": "line: 9 infantry [G guide: 7 infantry, width 20] | e104: width 20"}]},
            production=plan_cut6()["production"] + [
                {"equipment": "infantry_equipment_1", "from": "1940.7.1", "factories": 25,
                 "why": "the remaining factories go by priority (g17m2 read: 98 military factories, rifles 13,146, "
                        "mediums 5,691)"}],
            _meta={"edits": [{"why": "NEW t_inf_a Infanterie-Division (A) 7+2 width 20"}]})
        self.assertEqual(found(plan), [])

    def test_another_subject_before_the_numbers_is_skipped(self):
        # templates[0].why speaks of the start motorised template's 9 motorised battalions, not of its own 8
        self.assertEqual(found(plan_cut6()), [])

    def test_rows_blocks_render_from_the_rows_and_a_stale_one_fails(self):
        plan = plan_cut6(goal={"why": "line divisions [rows template:Infanterie-Division: 7 infantry, width 20]; "
                                      "fighters [rows line:small_plane_airframe@1939.1.1: ]"})
        msgs = [m for _, m in found(plan)]
        self.assertEqual(len(msgs), 2, msgs)
        self.assertEqual(pn.regenerate(plan, WIDTHS), 2)
        self.assertIn("[rows template:Infanterie-Division: 9 infantry + 2 artillery_brigade, width 24]",
                      plan["goal"]["why"])
        self.assertIn("[rows line:small_plane_airframe@1939.1.1: small_plane_airframe 11 factories on 1939.1.1]",
                      plan["goal"]["why"])
        self.assertEqual(found(plan), [])
        self.assertEqual(pn.regenerate(plan, WIDTHS), 0)

    def test_a_block_naming_nothing_fails(self):
        plan = plan_cut6(goal={"why": "[rows template:Panzer-Division (Z): x]"})
        self.assertIn("names nothing", found(plan)[0][1])

    def test_wing_size_claims(self):
        plan = plan_cut6(air={"why": "the fighters fly in wings of 200 planes"})
        self.assertIn("100 planes", found(plan)[0][1])
        plan["air"]["why"] = "the fighters fly in 100-plane wings"
        self.assertEqual(found(plan), [])

    def test_without_unit_widths_counts_are_still_checked(self):
        plan = plan_cut6(force_design={"land": [{"template": "Infanterie-Division",
                                                 "why": "attack line: 7 infantry + 2 line artillery, width 20"}]})
        msgs = [m for _, m in found(plan, None)]
        self.assertEqual(len(msgs), 1, msgs)
        self.assertIn("'7 infantry'", msgs[0])

    def test_validator_and_lint_hooks_report_errors(self):
        from hoi4facts import validate

        class Rep:
            def __init__(self):
                self.errors = []

            def error(self, m):
                self.errors.append(m)

        plan = plan_cut6(horizons=[{"id": "h1", "intent": "21-width line divisions"}])
        rep = Rep()
        validate.check_prose_numbers(None, plan, rep)
        self.assertEqual(len(rep.errors), 0)  # no game: widths unknown, no width claim can be judged

        class FakeLint:
            def __init__(self, plan):
                self.plan, self.game, self.found = plan, None, []

            def add(self, *a):
                self.found.append(a)

        plan["force_design"] = {"land": [{"template": "Infanterie-Division", "why": "line: 7 infantry"}]}
        lint = FakeLint(plan)
        pn.check(lint)
        self.assertEqual([f[:2] for f in lint.found], [("error", pn.RULE)])


if __name__ == "__main__":
    unittest.main()
