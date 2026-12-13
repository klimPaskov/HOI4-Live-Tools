"""route.py declarations accept the joiners the route itself computes (D4: faction, guarantors, overlord, protectors).

The executor's widening rule refuses a declaration that would bring in a country outside its joiners_ok; live it
refused a declaration whose expected joiners stood only in its why text. Placeholder tags, no real country.
"""
import os
import re
import sys
import unittest

sys.path.insert(0, os.path.join(os.path.dirname(os.path.dirname(os.path.abspath(__file__))), "scripts"))
from strategist import route  # noqa: E402


class _Game:
    def __init__(self, tags):
        self.tags = tags

    def country_tags(self):
        return list(self.tags)

    def files(self, _path):
        return []


class _World:
    """The slice of route.World that joiners() reads: start factions, guarantees and subjects per country."""

    def __init__(self, countries):
        self.countries = countries
        self.game = _Game(countries)

    def country(self, tag):
        c = self.countries[tag]
        return {k: [{"v": x} for x in c.get(k, [])] for k in ("faction", "guarantees", "subjects")}

    def cached(self, _key, fn):
        return fn()


WORLD = _World({
    "AAA": {},                                   # us
    "TGT": {"faction": ["TGT", "FAC"]},          # the target, in a faction with FAC
    "FAC": {"faction": ["TGT", "FAC"]},
    "GUA": {"guarantees": ["TGT"]},              # guarantees the target
    "OVR": {"subjects": ["TGT"]},                # the target's overlord
    "SEC": {},                                   # a second target of the same war
    "NON": {"guarantees": ["XXX"]},              # guarantees XXX only
    "XXX": {},
})


def _war(targets, joiners):
    return {"theatre": {}, "kind": "war", "focus": "AAA_focus", "focus_name": "f", "condition": "focus_completed:AAA_focus",
            "targets": targets, "attacked_with": [], "joiners": joiners, "expected": "1939.09.01",
            "demand_first": False, "expire_days": 0, "gates": []}


def _why_joiners(row):
    m = re.search(r"joiners ([A-Z0-9, ]+)$", row.get("why", ""))
    return {x.strip() for x in m.group(1).split(",")} if m and m.group(1).strip() != "none" else set()


class DeclarationJoiners(unittest.TestCase):
    def test_route_joiners_are_the_targets_allies_and_guarantors(self):
        got, why = route.joiners(WORLD, ["TGT"], "AAA")
        self.assertEqual(set(got), {"FAC", "GUA", "OVR"})
        self.assertNotIn("NON", got)
        self.assertTrue(all(why[j] for j in got))

    def test_every_declaration_that_names_joiners_accepts_them(self):
        j, _ = route.joiners(WORLD, ["TGT", "SEC"], "AAA")
        rows = route.plan_rows("AAA", [_war(["TGT", "SEC"], j), _war(["XXX"], route.joiners(WORLD, ["XXX"], "AAA")[0])])
        decl = [r for r in rows["diplomacy"] if r["action"] == "declare"]
        self.assertEqual({r["target"] for r in decl}, {"TGT", "SEC", "XXX"})
        for r in decl:
            # general: whoever the why text names as a joiner is in joiners_ok, and the target never is
            self.assertLessEqual(_why_joiners(r), set(r["joiners_ok"]), r)
            self.assertNotIn(r["target"], r["joiners_ok"])
        tgt = next(r for r in decl if r["target"] == "TGT")
        self.assertEqual(set(tgt["joiners_ok"]), {"FAC", "GUA", "OVR", "SEC"})   # the co-target is declared on too
        self.assertEqual(next(r for r in decl if r["target"] == "XXX")["joiners_ok"], ["NON"])

    def test_a_reference_declaration_accepts_the_route_joiners(self):
        from strategist import assemble
        early = dict(_war(["TGT"], ["FAC", "GUA"]), expected="1939.09.01")
        late = dict(_war(["XXX"], ["GUA", "NON"]), expected="1941.06.22")
        route_ = {"wars": [early, late]}
        row = {"id": "d", "action": "declare", "target": "TGT", "joiners_ok": ["OWN"]}
        assemble._accept_joiners(row, route_)
        self.assertEqual(row["joiners_ok"], ["FAC", "GUA", "OWN"])      # the route's joiners, its own list kept
        # a target the route has only as a joiner accepts the other sides of the wars open by its date
        row = {"id": "g", "action": "declare", "target": "GUA", "expect": "1940.05.10"}
        assemble._accept_joiners(row, route_)
        self.assertEqual(row["joiners_ok"], ["FAC", "TGT"])
        row = {"id": "h", "action": "declare", "target": "GUA", "when": {"all": ["date >= 1940.5.10"]}}
        assemble._accept_joiners(row, route_)
        self.assertEqual(row["joiners_ok"], ["FAC", "TGT"])                  # undated row: its when's date
        row = {"id": "i", "action": "declare", "target": "GUA", "when": "date >= 1939.8.20"}
        assemble._accept_joiners(row, route_)
        self.assertEqual(row["joiners_ok"], ["FAC", "TGT"])                  # the route's estimate runs a little later


if __name__ == "__main__":
    unittest.main()
