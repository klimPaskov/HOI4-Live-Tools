"""evaluators/focus.py: the reward walker, goals and constraints, the order under prerequisites and exclusions;
the installed game when present (Germany with goals, Hungary)."""
import os
import sys
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import evaluators_fixture as fx  # noqa: E402

from hoi4facts.evaluators import focus  # noqa: E402
from test_evaluators_construction import BUILDINGS  # noqa: E402


class FocusFixtureTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.sit = fx.situation(extra=BUILDINGS, state={"factories": {"civilian": 10, "military": 10, "naval": 0}})

    def test_order_values_buildings_and_respects_exclusions(self):
        r = focus.evaluate(self.sit, count=5, research_model=False)
        order = [o["focus"] for o in r["order"]]
        self.assertEqual(order[0], "AAA_root")
        self.assertFalse({"AAA_left", "AAA_right"} <= set(order))
        left = [o for o in r["order"] if o["focus"] == "AAA_left"]
        self.assertTrue(left and left[0]["parts"]["build arms_factory x2"]["per_year"] == 2.0)
        self.assertIn("add_political_power", r["order"][0]["unvalued"])

    def test_no_war_constraint_drops_the_wargoal_focus(self):
        r = focus.evaluate(self.sit, goals=["no_war:BBB"], count=5, research_model=False)
        self.assertIn("AAA_right", r["dropped"])
        self.assertNotIn("AAA_right", [o["focus"] for o in r["order"]])

    def test_walker_ideas_timed_and_removed(self):
        w = focus.Walker(self.sit)
        out = {"lin": 0.0, "quad": 0.0, "stock": 0.0, "parts": {}, "unvalued": [], "ideologies": set(),
               "war_with": set()}
        w.ideas = {"x": {"industrial_capacity_factory": 0.1}}
        w.walk([("add_timed_idea", [("idea", "x"), ("days", "365")]), ("remove_ideas", "x")], 1.0, out)
        self.assertAlmostEqual(out["stock"], 0.1 * 10)
        self.assertAlmostEqual(out["lin"], -0.1 * 10)

    def test_modelled_modifiers_are_only_priced_once(self):
        from unittest.mock import patch
        from hoi4facts.evaluators import experience
        ctx = focus.SinkContext(self.sit, focus.value.bases(self.sit))
        walker = focus.Walker(self.sit)
        ctx._xp, ctx._train = (0.25, "doctrine"), 120
        walker.xp_price = ctx._xp[0]
        mods = {"experience_gain_army_factor": 0.1, "experience_gain_army": 0.01}
        original = dict(mods)
        with patch.object(experience, "evaluate", return_value={"army": {"income": 0.08}}):
            annual = (0.1 * 0.08 + 0.01) * 365 * walker.xp_price / 2
            linear, compounded, unknown = walker.mods_coef(mods)
            self.assertEqual((linear, unknown), (0, []))
            self.assertAlmostEqual(compounded, annual)
            self.assertAlmostEqual(ctx.value(mods)[0], annual * ctx.years)
        self.assertEqual(mods, original)
        total, parts, _ = ctx.value({"training_time_factor": -0.1, "industrial_capacity_factory": 0.2})
        self.assertAlmostEqual(total, 0.1 * 10 * 120 / 365 + 0.2 * 10)
        self.assertAlmostEqual(total, sum(parts.values()))
        ctx._xp = (0, None)
        self.assertEqual(ctx.value(mods), focus.value.held(mods, ctx.base))

    def test_political_power_at_the_price_of_what_it_buys(self):
        ideas = """
ideas = {
    economy = {
        e_cheap = { cost = 50 modifier = { industrial_capacity_factory = 0.1 } }
        e_dear = { cost = 150 modifier = { industrial_capacity_factory = 0.1 } }
        e_locked = { cost = 10 allowed = { always = no } modifier = { industrial_capacity_factory = 0.5 } }
        e_other = { cost = 10 allowed = { original_tag = BBB } modifier = { industrial_capacity_factory = 0.5 } }
    }
    trade_laws = {
        e_law_a = { cost = 100 modifier = { industrial_capacity_factory = 0.2 } }
        e_law_b = { cost = 100 modifier = { industrial_capacity_factory = 0.1 } }
    }
}
"""
        sit = fx.situation(extra=dict(BUILDINGS, **{"common/ideas/e119.txt": ideas,
                                                    "common/defines/zz_pp.lua":
                                                    "NDefines.NCountry.BASE_POLITICAL_POWER_INCREASE = 2\n"}),
                           state={"factories": {"civilian": 10, "military": 10, "naval": 0}})
        names = {n for n, _, _, _ in focus.pp_sinks(sit)}
        self.assertFalse({"e_locked", "e_other"} & names)               # never on offer / another country's
        price, how = focus.pp_price(sit, focus.value.bases(sit), years=4.0)
        # one per category, best first: e_cheap (1/50 a power), e_law_a (2/100); e_dear and e_law_b not bought
        self.assertAlmostEqual(price, (1.0 + 2.0) / (50 + 100))
        self.assertIn("e_cheap", how)
        w = focus.Walker(sit)
        out = {"lin": 0.0, "quad": 0.0, "stock": 0.0, "parts": {}, "unvalued": [], "ideologies": set(),
               "war_with": set()}
        w.walk([("add_political_power", "100")], 1.0, out)
        self.assertAlmostEqual(out["lin"], 100 * price)
        self.assertNotIn("add_political_power", out["unvalued"])


    def test_army_experience_at_the_power_it_costs(self):
        ideas = """
ideas = {
    economy = { e_cheap = { cost = 50 modifier = { industrial_capacity_factory = 0.1 } } }
}
"""
        traits = """
@e_gain = 0.25
leader_traits = {
    e_chief_trait = { experience_gain_army = @e_gain }
    e_better_trait = { experience_gain_army = 1.0 }
}
"""
        chars = """
characters = {
    AAA_chief = { name = AAA_chief advisor = { slot = army_chief idea_token = AAA_chief cost = 100
        traits = { e_chief_trait } } }
    AAA_later = { name = AAA_later advisor = { slot = army_chief idea_token = AAA_later cost = 50
        available = { OR = { has_completed_focus = AAA_root has_completed_focus = AAA_left } }
        traits = { e_better_trait } } }
}
"""
        sit = fx.situation(extra=dict(BUILDINGS, **{"common/ideas/e121.txt": ideas,
                                                    "common/country_leader/e121.txt": traits,
                                                    "common/characters/AAA.txt": chars,
                                                    "common/defines/zz_pp.lua":
                                                    "NDefines.NCountry.BASE_POLITICAL_POWER_INCREASE = 2\n"}),
                           state={"factories": {"civilian": 10, "military": 10, "naval": 0}})
        names = {n for n, _, _, _ in focus.pp_sinks(sit)}
        self.assertIn("AAA_chief", names)
        self.assertNotIn("AAA_later", names)                            # its OR of focuses is closed now
        pp, _ = focus.pp_price(sit, focus.value.bases(sit), years=4.0)
        xp, how = focus.xp_price(sit, pp, years=4.0)
        self.assertAlmostEqual(xp, 100 / (0.25 * 365 * 4) * pp)          # the @constant resolved
        self.assertIn("AAA_chief", how)
        w = focus.Walker(sit)
        out = {"lin": 0.0, "quad": 0.0, "stock": 0.0, "parts": {}, "unvalued": [], "ideologies": set(),
               "war_with": set()}
        w.walk([("army_experience", "25")], 1.0, out)
        self.assertAlmostEqual(out["lin"], 25 * xp)
        self.assertNotIn("army_experience", out["unvalued"])


    def test_concerns_traits_and_scripted_allowed(self):
        ideas = """
ideas = {
    industrial_concern = {
        e_concern = { cost = 150 research_bonus = { e_cat = 0.15 } traits = { e_concern_trait } }
        e_foreign = { cost = 10 allowed = { e_is_bbb = yes } modifier = { industrial_capacity_factory = 0.5 } }
    }
}
"""
        traits = """
leader_traits = {
    e_concern_trait = { random = no sprite = 4 industrial_capacity_factory = 0.05 }
}
"""
        sit = fx.situation(extra=dict(BUILDINGS, **{"common/ideas/e135.txt": ideas,
                                                    "common/country_leader/e135.txt": traits,
                                                    "common/scripted_triggers/e135.txt":
                                                    "e_is_bbb = { OR = { original_tag = BBB } }\n"}),
                           state={"factories": {"civilian": 10, "military": 10, "naval": 0}})
        sinks = {n: m for n, _, _, m in focus.pp_sinks(sit)}
        self.assertNotIn("e_foreign", sinks)                             # BBB's, through the scripted trigger
        self.assertEqual(sinks["e_concern"], {"industrial_capacity_factory": 0.05, "research_bonus:e_cat": 0.15})
        ctx = focus.SinkContext(sit, focus.value.bases(sit))
        ctx._share["e_cat"] = 0.2
        tot, parts, _ = ctx.value(sinks["e_concern"])
        w = focus.value.weight("research_speed_factor", ctx.base)
        self.assertAlmostEqual(parts["research_bonus:e_cat"], 0.15 * 0.2 * w)
        self.assertAlmostEqual(tot, 0.05 * 10 + 0.15 * 0.2 * w)          # sprite/random are not modifiers
        ctx._train, ctx._army = 120.0, False
        _, parts, unval = ctx.value({"training_time_army_factor": -0.1})
        self.assertAlmostEqual(parts["training_time_army_factor"], 0.1 * 10 * 120 / 365)
        self.assertNotIn("training_time_army_factor", unval)


@unittest.skipUnless(fx.real_situation("GER") is not None, "installed game not found (HOI4_EVAL_GAME / HOI4_DIR)")
class FocusRealGameTest(unittest.TestCase):
    def test_power_sinks_priced_by_what_they_do(self):
        ger = fx.real_situation("GER")
        ctx = focus.SinkContext(ger, focus.value.bases(ger))
        sinks = {n: m for n, _, _, m in focus.pp_sinks(ger)}
        self.assertNotIn("CHI_mining_commission", sinks)                 # China's, through its scripted trigger
        self.assertNotIn("sprite", sinks["ludwig_beck"])
        xp, how = ctx.xp()
        self.assertGreater(xp, 0)                                        # army experience at the doctrine price
        self.assertIn("XP", how)
        for name, key in (("ludwig_beck", "army"), ("ludwig_beck", "experience_gain_army"),
                          ("wilhelm_keitel", "training_time_army_factor"), ("ferdinand_schorner", "army"),
                          ("krupp", "research_bonus:industry")):
            tot, parts, _ = ctx.value(sinks[name])
            self.assertGreater(parts.get(key, 0), 0, (name, key))
        self.assertEqual(focus.Walker(ger).xp_idea, how)


    def test_focus_germany_goals_and_hungary(self):
        r = focus.evaluate(fx.real_situation("GER"), goals=["ideology:fascism", "no_war:SOV"], count=4)
        self.assertEqual(r["order"][0]["focus"], "GER_the_four_year_plan")
        self.assertIn("GER_war_with_the_ussr", r["dropped"])
        h = focus.evaluate(fx.real_situation("HUN"), count=3)
        self.assertEqual(len(h["order"]), 3)

if __name__ == "__main__":
    unittest.main()
