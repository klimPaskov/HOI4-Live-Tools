"""M7: experiment manifest format, parser and validation (no runner)."""

import copy
import json
import os
import subprocess
import sys
import tempfile
import unittest

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, ROOT)

from hoi4_live.analytics import experiment  # noqa: E402
from hoi4_live.analytics.experiment import ManifestError, parse, run_counts, validate  # noqa: E402

A, B, C, E = "a" * 64, "b" * 64, "c" * 64, "e" * 64

GOOD = {
    "id": "exp-2026-12-09-ger-ic-defines",
    "hypothesis": "Raising the factory output define lifts German military IC by 1941 without breaking AI play.",
    "purpose": "claim",
    "primary_metric": {"id": "ind.ic.mil", "entity": "country:GER", "at": "1941.01.01.01"},
    "secondary_metrics": [{"id": "pol.pp", "from": "1936.01.01.01", "to": "1941.01.01.01"}],
    "arms": [{"name": "baseline", "mods": [], "defines_patch": None},
             {"name": "variant", "mods": ["balance_mod@" + A],
              "defines_patch": {"path": "defines/variant.lua", "sha256": B}}],
    "runs_per_arm": 5,
    "mod_under_test": {"id": "balance_mod", "sha256": A, "version": "0.3"},
    "game": {"version": "1.19.4.1", "exe_sha256": E},
    "start": {"tag": "GER", "date": "1936.01.01.01", "save_sha256": C},
    "rules": {"difficulty": "normal", "ai": "historical"},
    "player": {"kind": "executor"},
    "horizon": "1941.01.01.01",
    "stopping": {"max_runs_per_arm": 10, "stop_when": "both arms reach runs_per_arm complete clean runs",
                 "max_real_hours": 24},
    "evidence": {"clean_only": True},
    "scenarios": ["ger-1936"],
    "holdout_scenarios": ["ger-1939"],
    "objectives": [{"metric": "ind.ic.mil", "op": ">=", "value": 400, "intent": "balance"}],
}


def edited(**changes):
    doc = copy.deepcopy(GOOD)
    for k, v in changes.items():
        if v is None:
            doc.pop(k, None)
        else:
            doc[k] = v
    return doc


class Manifest(unittest.TestCase):
    def assertRefused(self, doc, fragment):
        out = validate(doc)
        self.assertFalse(out["ok"], out)
        self.assertTrue(any(fragment in e for e in out["errors"]), out["errors"])

    def test_good_manifest_is_normalised(self):
        out = validate(GOOD)
        self.assertTrue(out["ok"], out["errors"])
        self.assertEqual(out["warnings"], [])
        m = out["manifest"]
        self.assertEqual(m["arms"][1]["mods"], [{"id": "balance_mod", "sha256": A}])
        self.assertEqual(m["telemetry"], "player")
        self.assertFalse(m["seed"]["controllable"])
        self.assertEqual(parse(json.dumps(GOOD))["id"], GOOD["id"])

    def test_fewer_than_five_runs_cannot_claim(self):
        self.assertRefused(edited(runs_per_arm=4), "too few runs for a claim")
        doc = edited(runs_per_arm=3, purpose="exploratory")
        doc["stopping"] = dict(doc["stopping"], max_runs_per_arm=3)
        self.assertTrue(validate(doc)["ok"])
        self.assertRefused(edited(runs_per_arm=True), "positive integer")

    def test_checksums_required(self):
        self.assertRefused(edited(mod_under_test={"id": "balance_mod"}), "needs its sha256")
        self.assertRefused(edited(mod_under_test="balance_mod"), "<id>@<sha256>")
        arms = copy.deepcopy(GOOD["arms"])
        arms[1]["defines_patch"] = {"path": "defines/variant.lua"}
        self.assertRefused(edited(arms=arms), "defines_patch")
        self.assertRefused(edited(game={"version": "1.19.4.1"}), "exe_sha256")
        self.assertRefused(edited(start={"tag": "GER", "date": "1936.01.01.01"}), "save_sha256")

    def test_arms(self):
        self.assertRefused(edited(arms=GOOD["arms"][:1]), "at least two")
        twins = [dict(GOOD["arms"][0]), dict(GOOD["arms"][0], name="again")]
        self.assertRefused(edited(arms=twins), "same mods")
        dup = [GOOD["arms"][0], dict(GOOD["arms"][1], name="baseline")]
        self.assertRefused(edited(arms=dup), "duplicate arm name")

    def test_metrics(self):
        self.assertRefused(edited(primary_metric={"id": "no.such.metric"}), "not in the metric registry")
        self.assertRefused(edited(primary_metric={"id": "ind.ic.mil", "at": "1941-01-01"}), "not a game date")
        omni = [m for m, e in experiment.registry_mod.load().items() if e["visibility"] == "OMNI"
                and e["status"] in ("active", "estimated")]
        if omni:
            self.assertRefused(edited(primary_metric={"id": omni[0]}), "telemetry")
            self.assertTrue(validate(edited(primary_metric={"id": omni[0]}, telemetry="testing"))["ok"])
        planned = [m for m, e in experiment.registry_mod.load().items() if e["status"] not in ("active", "estimated")]
        if planned:
            self.assertRefused(edited(primary_metric={"id": planned[0]}), "no source yet")

    def test_stop_rule_and_dates(self):
        self.assertRefused(edited(stopping={"max_runs_per_arm": 4, "stop_when": "x", "max_real_hours": 1}),
                           ">= runs_per_arm")
        self.assertRefused(edited(stopping={"max_runs_per_arm": 9, "stop_when": "", "max_real_hours": 1}),
                           "stop_when")
        self.assertRefused(edited(stopping={"max_runs_per_arm": 9, "stop_when": "x", "max_real_hours": 0}),
                           "max_real_hours")
        self.assertRefused(edited(horizon="1935.01.01.01"), "after start.date")
        self.assertRefused(edited(stopping=None), "missing stopping")

    def test_edited_saves_and_test_mode_never_count(self):
        self.assertRefused(edited(evidence={"clean_only": False}), "never count as clean")
        self.assertRefused(edited(evidence={"clean_only": True, "allow_edited_saves": True}), "not allowed")
        self.assertRefused(edited(evidence={"clean_only": True, "allow_test_mode": True}), "not allowed")
        self.assertEqual(run_counts({"clean": True, "status": "complete"}), (True, "clean"))
        self.assertEqual(run_counts({"clean": True, "save_edited": True})[1], "edited save")
        self.assertEqual(run_counts({"clean": True, "mode": "test"})[1], "test-mode run")
        self.assertFalse(run_counts({"clean": 1, "test_marks": 3})[0])
        self.assertFalse(run_counts({"clean": False})[0])
        self.assertFalse(run_counts({"clean": True, "status": "incomplete"})[0])

    def test_holdout_and_objectives(self):
        self.assertRefused(edited(holdout_scenarios=["ger-1936"]), "overlap")
        self.assertIn("no holdout", validate(edited(holdout_scenarios=[]))["warnings"][0])
        self.assertRefused(edited(objectives=[{"metric": "ind.ic.mil", "op": "~", "value": 1, "intent": "bug"}]),
                           "objectives[0]")
        self.assertRefused(edited(objectives=[{"metric": "ind.ic.mil", "op": ">=", "value": 1, "intent": "?"}]),
                           "intent")

    def test_parse_and_cli(self):
        with self.assertRaises(ManifestError) as cm:
            parse("{not json")
        self.assertIn("not JSON", cm.exception.errors[0])
        with self.assertRaises(ManifestError) as cm:
            parse(json.dumps(edited(runs_per_arm=2, id="bad id")))
        self.assertEqual(len(cm.exception.errors), 2)
        with tempfile.TemporaryDirectory() as d:
            for name, doc, code in (("good.json", GOOD, 0), ("bad.json", edited(runs_per_arm=1), 1)):
                path = os.path.join(d, name)
                with open(path, "w", encoding="utf-8") as f:
                    json.dump(doc, f)
                p = subprocess.run([sys.executable, "-m", "hoi4_live.analytics", "manifest", path], cwd=ROOT,
                                   stdout=subprocess.PIPE, stderr=subprocess.PIPE, universal_newlines=True,
                                   timeout=60)
                self.assertEqual(p.returncode, code, p.stderr)
                self.assertEqual(json.loads(p.stdout)["ok"], code == 0)


if __name__ == "__main__":
    unittest.main()
