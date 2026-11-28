"""Computed against measured: the formulas the three 1936 Germany studies checked (political power a day, start
stability, research days, construction speed). The fixture tests pin the terms; the real-file tests (local, with
HOI4_EVAL_GAME) hold the numbers the studies read."""
import os
import sys
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import evaluators_fixture as fx  # noqa: E402

from hoi4facts import calc  # noqa: E402

LEADER = """
characters = {
    AAA_leader = { name = AAA_leader country_leader = { ideology = fascism_ideology traits = { e138_strongman } } }
    AAA_other_leader = { name = AAA_other_leader country_leader = { ideology = conservatism traits = { e138_weak } } }
}
"""
TRAITS = """
@e138_pp = 0.1
leader_traits = {
    e138_strongman = { random = no sprite = 3 political_power_factor = @e138_pp stability_factor = 0.05 }
    e138_weak = { political_power_factor = -0.5 }
}
"""
DEFINES = "NDefines.NPolitics.BASE_STABILITY_PARTY_POPULARITY_FACTOR = 0.15\n"


def extra():
    with open(os.path.join(fx.GAME, "history", "countries", "AAA - Alpha.txt"), encoding="utf-8") as fh:
        hist = fh.read()
    hist += "\nrecruit_character = AAA_other_leader\nrecruit_character = AAA_leader\n" \
            "set_popularities = { fascism = 40 democratic = 60 }\n"
    return {"common/characters/zz_e138.txt": LEADER, "common/country_leader/zz_e138.txt": TRAITS,
            "common/defines/zz_e138.lua": DEFINES, "history/countries/AAA - Alpha.txt": hist}


class LeaderTermsTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.sit = fx.situation(extra=extra())

    def test_the_ruling_party_leader_and_its_traits(self):
        lead = self.sit.world.country_leader("AAA")
        self.assertEqual(lead["id"], "AAA_leader")                 # the other recruited leader is not fascist
        self.assertEqual(lead["modifiers"], {"political_power_factor": 0.1, "stability_factor": 0.05})

    def test_leader_traits_are_country_modifiers(self):
        rows = [r for r in self.sit.modifiers()[1] if r[0].startswith("country leader")]
        self.assertEqual(sorted(r[1] for r in rows), ["political_power_factor", "stability_factor"])

    def test_pp_terms_read_the_leader_and_the_party(self):
        w = self.sit.world
        gain, factor = calc.pp_modifiers(w, "AAA")
        self.assertAlmostEqual(factor, 0.1)
        hist = w.country("AAA")["stability"]["v"]
        # history + popularity 40 x 0.15 + the leader's 0.05 + aaa_spirit's 0.05
        self.assertAlmostEqual(calc.start_stability(w, "AAA"), min(1.0, hist + 0.40 * 0.15 + 0.05 + 0.05), places=4)


REAL = fx.real_situation("GER")


@unittest.skipIf(REAL is None, "needs the installed game (HOI4_EVAL_GAME)")
class GermanyMeasuredTest(unittest.TestCase):
    def test_pp_a_day_matches_the_studies(self):
        """g115a, g126b, g129a: +10.59 PP in 8 days and +9.26 in 7 with a focus running at stability 0.81 = 1.324."""
        w = REAL.world
        gain, factor = calc.pp_modifiers(w, "GER")
        rates = calc.pp_rates(w, gain, factor, 0.81, None)
        self.assertAlmostEqual(rates["per_day_focus"], 1.324, places=3)
        self.assertAlmostEqual(calc.start_stability(w, "GER"), 0.81, places=2)   # 0.7 + 0.06 party + 0.05 Reichstag

    def test_research_days_match_the_studies(self):
        """basic_machine_tools 163 computed, its slot turned to concentrated_industry on day 157-162 (g126b, g129a);
        electronic_mechanical_engineering 109, radio began on day 99-109 (all three)."""
        from hoi4facts.evaluators import research
        m = research.Model(REAL)
        for tech, lo, hi in (("basic_machine_tools", 156, 164), ("electronic_mechanical_engineering", 98, 110)):
            days = m.days(tech, 0)
            self.assertTrue(lo <= days <= hi, (tech, days))


if __name__ == "__main__":
    unittest.main()
