"""The strategist's template choice is checked by the battle model (scripts/strategist/sim_consult.py), and the
strategize gate fails when it was not."""
import json
import os
import stat
import sys
import tempfile
import unittest

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, os.path.join(ROOT, "scripts", "strategist"))
import sim_consult  # noqa: E402

COMPUTED = {"tag": "GER", "template": {"attacker": {
    "templates": [{"battalions": {"infantry": 7, "artillery_brigade": 2}, "support": ["engineer"]}],
    "enemy_template": "FRA Division d'Infanterie (fielded 40)", "terrain_shares": {"plains": 0.6, "forest": 0.4},
    "terrain_from": "our border provinces with FRA", "chosen_width": 20}}}

# a stand-in runtime: answers the tools/call with a fixed hoi4_sim search answer (stdlib, no game)
FAKE = r'''#!/usr/bin/env python3
import json, sys
for line in sys.stdin:
    m = json.loads(line)
    if m.get("id") == 2:
        a = m["params"]["arguments"]
        body = {"result": "best: infantry 6, artillery 3 (R 1.21); the incumbent is beaten by 0.08", "record": "sim-1",
                "cite": "hoi4_sim:sim-1", "asked": a}
        print(json.dumps({"jsonrpc": "2.0", "id": 2, "result": {"content": [{"type": "text", "text": json.dumps(body)}]}}))
    elif "id" in m:
        print(json.dumps({"jsonrpc": "2.0", "id": m["id"], "result": {}}))
'''


class SimConsult(unittest.TestCase):
    def setUp(self):
        self.run = tempfile.mkdtemp()
        json.dump(COMPUTED, open(os.path.join(self.run, "computed.json"), "w"))
        self.exe = os.path.join(self.run, "fake-native")
        open(self.exe, "w").write(FAKE)
        os.chmod(self.exe, os.stat(self.exe).st_mode | stat.S_IXUSR)

    def test_the_question_is_the_estimates_own_inputs(self):
        q, why = sim_consult.question(COMPUTED, "attacker", "/game")
        self.assertIsNone(why)
        self.assertEqual(q["versus"], {"template": "Division d'Infanterie", "country": "FRA"})
        self.assertEqual(q["country"], "GER")
        self.assertEqual(q["terrain"], {"plains": 0.6, "forest": 0.4})
        self.assertEqual(q["incumbent"]["regiments"], {"infantry": 7, "artillery_brigade": 2})

    def test_the_gate_fails_when_the_model_was_not_consulted(self):
        self.assertIn("not consulted", sim_consult.gate(self.run))
        rows = sim_consult.consult(self.run, "/game", exe=os.path.join(self.run, "missing"))
        self.assertEqual(rows[0]["status"], "not_consulted")
        self.assertIn("not consulted", sim_consult.gate(self.run))

    @unittest.skipIf(os.name == "nt", "the stand-in runtime is a #! script; the native runtime runs on macOS and Linux only")
    def test_a_consulted_template_passes_and_is_recorded_for_the_scorer(self):
        rows = sim_consult.consult(self.run, "/game", exe=self.exe)
        self.assertEqual(rows[0]["status"], "consulted", rows[0])
        self.assertIsNone(sim_consult.gate(self.run))
        rec = json.load(open(os.path.join(self.run, "sim", "template_attacker.json")))
        self.assertEqual(rec["tool"], "hoi4_sim")
        self.assertEqual(rec["verdict"]["record"], "sim-1")
        self.assertIn("battle model (hoi4_sim op=search, record sim-1)", sim_consult.lines(rows)[0])

    def test_no_enemy_or_terrain_is_named_not_guessed(self):
        c = json.loads(json.dumps(COMPUTED))
        c["template"]["attacker"]["terrain_shares"] = None
        q, why = sim_consult.question(c, "attacker", "/game")
        self.assertIsNone(q)
        self.assertIn("no terrain", why)


if __name__ == "__main__":
    unittest.main()
