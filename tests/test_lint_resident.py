"""The resident plan-tool worker (scripts/plan_tools_server.py) and the lint's per-run memos: the answers are the
command line's, line for line, and a second plan reads no game file again. Counts, not wall times.
Needs the installed game (skipped without it)."""

import json
import os
import subprocess
import sys
import unittest

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, os.path.join(ROOT, "scripts"))
sys.path.insert(0, ROOT)

from hoi4facts import derive, lint_plan, script  # noqa: E402
import plan_tools_server as srv  # noqa: E402
from hoi4_live.planner import gates  # noqa: E402

PLANS = os.path.join(ROOT, "skills", "hoi4-campaign-playbook", "plans")
GAME_DIR = os.environ.get("HOI4_DIR", lint_plan.DEFAULT_GAME_DIR)
HAVE_GAME = os.path.isfile(os.path.join(GAME_DIR, "map", "provinces.bmp"))
EXAMPLES = sorted(f for f in os.listdir(PLANS) if f.endswith(".plan.json"))[:2]


class Memos(unittest.TestCase):
    def test_dates_memoised_same_answers(self):
        for t in ("1936.1.1", "1939-09-01", " 1940.5.10 ", "", None, 5, (1936, 1, 1), "x"):
            self.assertEqual(script.date_tuple(t), script.date_tuple(t))
        self.assertEqual(derive.day("1936.1.1"), 1936 * 365)
        self.assertEqual(derive.day("1936.13.40"), derive.day("1936.12.31"))
        self.assertIsNone(derive.day("soon"))
        self.assertEqual(derive.day((1936, 2, 1)), 1936 * 365 + 31)


@unittest.skipUnless(HAVE_GAME, "needs the installed game")
class Resident(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.fns = srv.tools()

    def argv(self, name, tool):
        p = os.path.join(PLANS, name)
        return [p, "--json", "--game", GAME_DIR] if tool == "lint" else [p, "--strict", "--game", GAME_DIR]

    def cli(self, name, tool):
        script_path = os.path.join(ROOT, "scripts", "hoi4facts", "lint_plan.py" if tool == "lint" else "validate_plan.py")
        if tool == "validate":
            script_path = os.path.join(ROOT, "scripts", "validate_plan.py")
        p = subprocess.run([sys.executable, "-I", script_path] + self.argv(name, tool), capture_output=True, text=True,
                           encoding="utf-8", errors="replace")
        return p.returncode, (p.stdout or "") + (p.stderr or "")

    def test_worker_answers_are_the_command_lines(self):
        for name in EXAMPLES:
            for tool in ("lint", "validate"):
                got, want = srv.run_one(self.fns, tool, self.argv(name, tool)), self.cli(name, tool)
                if tool == "validate":
                    self.assertEqual(got, want, (name, tool))
                    continue
                # a few lint messages name one member of a set (which of two scripted effects), and that pick differs
                # from one process to the next (hash order), command line against command line too: compare the
                # findings by rule, severity and place, and the counts
                self.assertEqual(got[0], want[0])
                a, b = json.loads(got[1]), json.loads(want[1])
                key = lambda d: sorted((f["severity"], f["rule"], str(f.get("where"))) for f in d["findings"])  # noqa: E731
                self.assertEqual(key(a), key(b), (name, tool))
                self.assertEqual((a["errors"], a["warnings"], a["infos"]), (b["errors"], b["warnings"], b["infos"]))

    def test_a_second_plan_reads_no_game_file(self):
        name = EXAMPLES[0]
        srv.run_one(self.fns, "lint", self.argv(name, "lint"))
        plan = json.load(open(os.path.join(PLANS, name), encoding="utf-8"))
        plan["why_changed"] = "a patch touching one key"
        import tempfile
        with tempfile.TemporaryDirectory() as d:
            p = os.path.join(d, "plan.json")
            json.dump(plan, open(p, "w"))
            builds, parses = [], []
            real_game, real_parse = lint_plan.Game.__init__, script.parse_file
            lint_plan.Game.__init__ = lambda self, *a, **k: (builds.append(1), real_game(self, *a, **k))[1]
            script.parse_file = lambda *a, **k: (parses.append(a[0]), real_parse(*a, **k))[1]
            try:
                parsed_before = len(parses)
                rc, out = srv.run_one(self.fns, "lint", [p, "--json", "--game", GAME_DIR])
            finally:
                lint_plan.Game.__init__ = real_game
                script.parse_file = real_parse
        self.assertIn(rc, (0, 1))
        self.assertEqual(builds, [], "the game is built once per process")
        # the only file parsed again is not a game file: the plan is JSON; every game file came from the first run
        self.assertEqual(len(parses) - parsed_before, 0)

    def test_gates_use_the_worker_and_match_the_command_line(self):
        plan = json.load(open(os.path.join(PLANS, EXAMPLES[0]), encoding="utf-8"))
        tools = gates.ToolGates(os.path.join(ROOT, "scripts"), GAME_DIR)
        cli = gates.ToolGates(os.path.join(ROOT, "scripts"), GAME_DIR, resident=False)
        try:
            a, b = tools.counts(plan), cli.counts(plan)
            self.assertEqual(a, b)
            self.assertEqual(tools.runs["resident"], 2)
            self.assertEqual(tools.runs["process"], 0)
            self.assertEqual(cli.runs["process"], 2)
        finally:
            tools.close()

    def test_injected_runner_is_never_resident(self):
        seen = []
        tools = gates.ToolGates("/nowhere", runner=lambda argv: (seen.append(argv), (0, "lint: 0 error(s)"))[1])
        tools.counts({"_meta": {}})
        self.assertEqual(len(seen), 2)
        self.assertIsNone(tools._resident)


if __name__ == "__main__":
    unittest.main()
