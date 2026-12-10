"""The metric registry (DESIGN.md 2.1-2.2, INCREMENT-1 section 3)."""

import copy
import json
import os
import sys
import unittest

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, ROOT)

from hoi4_live.analytics import registry  # noqa: E402

IMPORTABLE = """
pol.pp pol.stability pol.war_support mp.available pol.command_power pol.world_tension
ind.factories.civ ind.factories.mil ind.factories.nav ind.civ.on_construction ind.civ.idle ind.civ.consumer_goods
ind.civ.traded_est ind.mil.on_lines ind.nav.on_lines ind.lines.count con.queue con.factories_working
line.factories line.requested line.units_per_day line.efficiency line.efficiency_cap
ind.ic.mil ind.ic.nav line.ic ind.ic.per_effective_factory
eq.stockpile eq.net eq.produced eq.fielded_short
res.produced res.needed res.balance res.imported res.exported res.shortages
fuel.stock fuel.capacity convoys.total convoys.in_use
land.divisions templates.count army.divisions army.org_mean army.supply_mean army.supply_lowest
div.strength div.org div.supply div.equipment_fill
xp.army xp.air xp.navy air.aircraft wing.aircraft navy.ships
bat.count war.enemies war.states_controlled war.own_states_lost war.casualties_own war.casualties_enemy war.value
sup.mean sup.lowest rs.idle_slots occ.resistance occ.compliance ops.read_ms
""".split()


class Registry(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.reg = registry.load()
        with open(registry.DEFAULT_PATH, "r", encoding="utf-8") as f:
            cls.doc = json.load(f)

    def test_loads_with_unique_ids(self):
        ids = [(e["id"], e["version"]) for e in self.doc["metrics"]]
        self.assertEqual(len(ids), len(set(ids)))
        self.assertGreaterEqual(len(self.reg), 126)

    def test_every_design_row_is_present(self):
        rows = {e.get("design_row") for e in self.doc["metrics"]}
        self.assertTrue(set(range(1, 127)) <= rows, sorted(set(range(1, 127)) - rows))

    def test_the_70_importable_ids(self):
        # 69 + war.value (the per-war value, war_value.jsonl)
        self.assertEqual(len(IMPORTABLE), 70)
        self.assertEqual(len(set(IMPORTABLE)), 70)
        imap = registry.importer_map(self.reg)
        self.assertEqual(set(imap), set(IMPORTABLE))
        for mid in IMPORTABLE:
            e = self.reg[mid]
            self.assertIn(e["kind"], registry.KINDS, mid)
            self.assertIn(e["visibility"], registry.VISIBILITY, mid)
            self.assertIn(e["status"], ("active", "estimated"), mid)
            self.assertTrue(e["unit"] and e["sources"] and e["evidence"], mid)

    def test_visibility_and_estimates_as_specified(self):
        self.assertEqual(self.reg["pol.world_tension"]["visibility"], "SEEN")
        self.assertEqual(self.reg["war.casualties_enemy"]["visibility"], "SEEN")
        self.assertEqual(self.reg["war.casualties_own"]["visibility"], "OWN")
        self.assertEqual(self.reg["ops.read_ms"]["visibility"], "OPS")
        self.assertEqual(self.reg["war.border_divisions"]["visibility"], "OMNI")
        for mid in ("ind.civ.traded_est", "res.imported", "res.exported", "ind.ic.per_effective_factory"):
            self.assertEqual(self.reg[mid]["status"], "estimated", mid)
        self.assertEqual(self.reg["ind.ic.mil"]["kind"], "flow")
        self.assertEqual(self.reg["war.casualties_own"]["kind"], "cumulative")
        self.assertEqual(self.reg["ind.factories.mil"]["kind"], "stock")
        self.assertEqual(self.reg["ind.ic.construction"]["status"], "needs_binding")

    def _invalid(self, mutate):
        doc = copy.deepcopy(self.doc)
        mutate(doc)
        with self.assertRaises(registry.RegistryError):
            registry.validate(doc)

    def test_validation_refuses_bad_entries(self):
        self._invalid(lambda d: d["metrics"].append(copy.deepcopy(d["metrics"][0])))
        self._invalid(lambda d: d["metrics"][0].update(kind="gauge"))
        self._invalid(lambda d: d["metrics"][0].update(visibility="ALL"))
        self._invalid(lambda d: d["metrics"][0].update(status="maybe"))
        self._invalid(lambda d: d["metrics"][0].pop("unit"))

        def mapping_on_unsourced(d):
            e = next(m for m in d["metrics"] if m["id"] == "pol.pp")
            e["status"] = "no_source"
        self._invalid(mapping_on_unsourced)

        def bad_agg(d):
            e = next(m for m in d["metrics"] if m["id"] == "line.factories")
            e["importer"]["live_run_v1"]["agg"] = "median"
        self._invalid(bad_agg)

    def test_definition_hash_changes_with_the_definition(self):
        e = dict(self.reg["pol.pp"])
        h = registry.definition_sha256(e)
        e["unit"] = "pp"
        self.assertNotEqual(h, registry.definition_sha256(e))


if __name__ == "__main__":
    unittest.main()
