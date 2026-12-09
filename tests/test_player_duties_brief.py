"""scripts/player_duties_brief.py: the player brief's duties section from the executor's
responder table (the responders.json the executor wrote in live bed c9r-l0b, 9 Dec 2026)."""
import importlib.util
import json
import os
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
_spec = importlib.util.spec_from_file_location(
    "player_duties_brief", ROOT / "scripts" / "player_duties_brief.py"
)
brief = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(brief)
TABLE = ROOT / "tests" / "fixtures" / "responders_c9r_l0b.json"


class PlayerDutiesBrief(unittest.TestCase):
    def setUp(self):
        with open(TABLE, encoding="utf-8") as f:
            self.table = json.load(f)
        self.text = brief.section(self.table)

    def test_every_class_its_steps_and_its_end_default_are_said(self):
        self.assertTrue(self.text.startswith(brief.TITLE))
        for c in self.table["classes"]:
            self.assertIn("**{}**".format(c["class"]), self.text)
            for s in c["steps"]:
                self.assertIn(s["does"], self.text)
            self.assertIn("Without you, at the end: " + c["end_default"]["does"], self.text)

    def test_the_deadlines_and_the_measures_come_from_the_table(self):
        self.assertIn("high: 2 days, medium: 7 days", self.text)
        for c in self.table["classes"]:
            m = c["measured"]
            if m.get("measured") == "none":
                self.assertIn("not measured: " + m["why"], self.text)
            else:
                self.assertIn(m["by"], self.text)
        self.assertIn("any other real problem", self.text)
        self.assertIn("Low severity: never obliged", self.text)

    def test_obliged_off_says_so_and_lists_nothing(self):
        text = brief.section(dict(self.table, obliged_off=True))
        self.assertIn("off in this plan", text)
        self.assertNotIn("**own_state_enemy_held**", text)

    def test_append_writes_the_section_after_the_brief(self):
        with tempfile.TemporaryDirectory() as d:
            out = os.path.join(d, "RUN_BRIEF.txt")
            with open(out, "w", encoding="utf-8") as f:
                f.write("brief\n")
            self.assertEqual(brief.main([str(TABLE), "--append", out]), 0)
            with open(out, encoding="utf-8") as f:
                body = f.read()
        self.assertTrue(body.startswith("brief\n"))
        self.assertIn(brief.TITLE, body)


if __name__ == "__main__":
    unittest.main()
