"""All-country economy rows from a plain-text save (invented save, same shape as a real one)."""

import os
import shutil
import sys
import tempfile
import unittest

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, ROOT)

from hoi4_live.analytics import economy, saves_economy as se  # noqa: E402


def line(kind, equip_id, active, req, effs):
    return ("\t\t\t%s_lines={\n\t\t\t\tid={ id=1 type=56 }\n\t\t\t\tproduced=0.4\n\t\t\t\tactive_factories=%d\n"
            "\t\t\t\trequested_factories=%d\n\t\t\t\tequipment_variant_index={ id=%d type=70 }\n"
            "\t\t\t\tfactory_efficiencies={\n\t\t\t\t\t%s\n\t\t\t\t}\n\t\t\t\tresources={\n\t\t\t\t\t{\n"
            "\t\t\t\t\t\tresource=steel\n\t\t\t\t\t}\n\t\t\t\t}\n\t\t\t}\n"
            % (kind, active, req, equip_id, " ".join("%.5f" % e for e in effs)))


def state(owner, civ, arms, dock):
    b = "\t\tbuildings={\n\t\t\tinfrastructure={\n\t\t\t\tlevel=2\n\t\t\t\tlevel=8\n\t\t\t}\n"
    for name, lv in (("arms_factory", arms), ("industrial_complex", civ), ("dockyard", dock)):
        if lv:
            b += "\t\t\t%s={\n\t\t\t\tlevel=%d\n\t\t\t\tpartial_health=0\n\t\t\t}\n" % (name, lv)
    return "\t1={\n" + b + "\t\t}\n\t\towner=\"%s\"\n\t}\n" % owner


def save_text(date="1936.2.1.12", mil_eff=(50.0, 50.0, 40.0)):
    return ("HOI4txt\nplayer=\"AAA\"\ndate=\"%s\"\nequipments={\n\tinfantry_equipment_1={\n\t\tid={ id=7 type=70 }\n"
            "\t}\n\tship_hull_light_1={\n\t\tid={ id=8 type=70 }\n\t}\n}\nstates={\n%s%s%s}\ncountries={\n"
            "\tAAA={\n\t\tproduction={\n%s%s\t\t}\n\t}\n\tBBB={\n\t\tproduction={\n\t\t}\n\t}\n}\n"
            % (date, state("AAA", 4, 1, 0), state("AAA", 2, 0, 3), state("BBB", 1, 0, 0),
               line("military", 7, 2, 3, mil_eff + (10.0,) * 5), line("naval", 8, 1, 1, (80.0, 20.0))))


class SaveEconomy(unittest.TestCase):
    def setUp(self):
        self.dir = tempfile.mkdtemp()
        self.save = os.path.join(self.dir, "autosave.hoi4")
        with open(self.save, "w", encoding="utf-8", newline="\n") as f:
            f.write(save_text())

    def tearDown(self):
        shutil.rmtree(self.dir, ignore_errors=True)

    def test_parse_rows(self):
        out = se.parse_save(self.save)
        self.assertEqual(out["date"], "1936.2.1.12")
        a = out["countries"]["AAA"]
        self.assertEqual((a["fac.mil"], a["fac.mil.req"], a["lines.mil"]), (2.0, 3.0, 1))
        self.assertAlmostEqual(a["fac.mil.eff"], 1.0)           # only the first two slots (50% and 50%) work
        self.assertEqual((a["fac.nav"], a["fac.nav.eff"]), (1.0, 0.8))
        self.assertEqual((a["fac.civ"], a["fac.arms"], a["fac.dock"]), (6, 1, 3))   # building levels of own states
        self.assertEqual(a["lines"], [["mil", "infantry_equipment_1", 2.0, 3.0], ["nav", "ship_hull_light_1", 1.0, 1.0]])
        self.assertEqual(out["countries"]["BBB"]["fac.civ"], 1)
        self.assertNotIn("ic.mil", a)                            # no estimate without the game's defines

    def test_ic_is_an_estimate_from_the_games_defines_only(self):
        defines = os.path.join(self.dir, "game", "common", "defines")
        os.makedirs(defines)
        with open(os.path.join(defines, "00_defines.lua"), "w") as f:
            f.write("NProduction = {\n POWERED_FACTORY_SPEED_MIL = 4.5,\n POWERED_FACTORY_SPEED_NAV = 2.5,\n}\n")
        a = se.parse_save(self.save, os.path.join(self.dir, "game"))["countries"]["AAA"]
        self.assertAlmostEqual(a["ic.mil"], 4.5)
        self.assertAlmostEqual(a["ic.nav"], 2.0)
        self.assertEqual(se.SaveEconomy(None).kind("r", "AAA", "ic.mil"), "estimate_uncalibrated")
        self.assertEqual(se.SaveEconomy(None).kind("r", "AAA", "fac.mil"), "exact")

    def test_ingest_keeps_rows_and_deletes_the_save(self):
        store = se.SaveEconomy(os.path.join(self.dir, "rows.jsonl"))
        big = os.path.getsize(self.save)
        out = store.ingest(self.save)
        self.assertFalse(os.path.exists(self.save))              # a parsed save is not kept
        self.assertEqual(out["month"], "1936.02.01")
        self.assertLess(os.path.getsize(store.path), big)
        self.assertEqual(store.countries(), ["AAA", "BBB"])
        self.assertEqual(store.daily("r", "AAA", "fac.mil"), {"1936.02.01": 2.0})

    def test_ten_years_cost_megabytes(self):
        store = se.SaveEconomy(os.path.join(self.dir, "rows.jsonl"))
        for i in range(120):
            y, m = 1936 + i // 12, i % 12 + 1
            p = os.path.join(self.dir, "a%d.hoi4" % i)
            with open(p, "w", encoding="utf-8", newline="\n") as f:
                f.write(save_text("%d.%d.1.12" % (y, m)))
            store.ingest(p)
        self.assertEqual(sorted(os.listdir(self.dir)), ["autosave.hoi4", "rows.jsonl"])   # no save left over
        self.assertLess(os.path.getsize(store.path), 2 * 1024 * 1024)           # tiny; real: 90 countries
        self.assertEqual(len(store.daily("r", "AAA", "fac.mil")), 120)

    def test_a_campaign_session_is_refused_and_the_save_kept(self):
        store = se.SaveEconomy(os.path.join(self.dir, "rows.jsonl"))
        for mode in ("fair", "meta", "campaign", "FAIR"):
            with self.assertRaises(se.SaveError):
                store.ingest(self.save, mode=mode)
        self.assertTrue(os.path.exists(self.save))
        self.assertFalse(os.path.exists(store.path))

    def test_binary_save_is_refused_with_the_reason(self):
        p = os.path.join(self.dir, "bin.hoi4")
        with open(p, "wb") as f:
            f.write(b"HOI4bin" + b"\0" * 20)
        with self.assertRaises(se.SaveError) as cm:
            se.parse_save(p)
        self.assertIn("save_as_binary", str(cm.exception))

    def test_economy_call_monthly_with_gap_and_kinds(self):
        store = se.SaveEconomy(os.path.join(self.dir, "rows.jsonl"))
        for date in ("1936.1.1.12", "1936.2.1.12", "1936.4.1.12"):      # March is missing
            p = os.path.join(self.dir, "x.hoi4")
            with open(p, "w", encoding="utf-8", newline="\n") as f:
                f.write(save_text(date))
            store.ingest(p)
        out = economy.economy_analysis(store, "run", countries=["AAA"], names=("fac.mil", "ic.mil"), step="month")
        row = out["countries"]["AAA"]["fac.mil"]
        self.assertEqual((row["status"], row["missing_days"], row["kind"]), ("gaps", ["1936.03.01"], "exact"))
        self.assertEqual(out["countries"]["AAA"]["ic.mil"]["status"], "empty")     # no defines given: no estimate
        self.assertEqual(out["exact_series"], ["fac.mil"])
        self.assertEqual(out["estimate_series"], ["ic.mil"])


if __name__ == "__main__":
    unittest.main()
