"""Lint for scripts/hoi4facts/evaluate.py's command table: a bad conflict merge (a duplicated subparser, a pasted block,
a command left out of the table) fails here at once, on every Python version CI runs, instead of only on the version whose
argparse happens to refuse it."""
import ast
import os
import sys
import unittest

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, os.path.join(ROOT, "scripts"))
SRC = os.path.join(ROOT, "scripts", "hoi4facts", "evaluate.py")


def tree():
    with open(SRC, encoding="utf-8") as fh:
        text = fh.read()
    return text, ast.parse(text)


def commands_node(mod):
    for node in mod.body:
        if isinstance(node, ast.Assign) and any(isinstance(t, ast.Name) and t.id == "COMMANDS" for t in node.targets):
            return node
    return None


def add_calls(mod):
    """The names given to parser()'s add("name", ...) and sub.add_parser("name") calls, in order."""
    fn = next((n for n in mod.body if isinstance(n, ast.FunctionDef) and n.name == "parser"), None)
    out = []
    for node in ast.walk(fn) if fn else []:
        if isinstance(node, ast.Call) and node.args and isinstance(node.args[0], ast.Constant):
            f = node.func
            name = f.id if isinstance(f, ast.Name) else (f.attr if isinstance(f, ast.Attribute) else None)
            if name in ("add", "add_parser") and isinstance(node.args[0].value, str):
                out.append((name, node.args[0].value, node.lineno))
    return out


def bodies(mod):
    """Every statement list in the module (function bodies, branches, loops)."""
    for node in ast.walk(mod):
        for field in ("body", "orelse", "finalbody"):
            stmts = getattr(node, field, None)
            if isinstance(stmts, list) and stmts and isinstance(stmts[0], ast.stmt):
                yield node, stmts


class EvaluateCommandTableLint(unittest.TestCase):
    def setUp(self):
        self.text, self.mod = tree()

    def test_one_definition_per_top_level_name(self):
        seen = {}
        for node in self.mod.body:
            if isinstance(node, (ast.FunctionDef, ast.ClassDef)):
                self.assertNotIn(node.name, seen, f"{node.name} defined twice (lines {seen.get(node.name)} and "
                                                  f"{node.lineno}): a merge kept both sides")
                seen[node.name] = node.lineno

    def test_table_is_one_entry_a_line_sorted_and_unique(self):
        node = commands_node(self.mod)
        self.assertIsNotNone(node, "COMMANDS table missing")
        d = node.value
        self.assertIsInstance(d, ast.Dict)
        keys = [k.value for k in d.keys]
        dup = sorted({k for k in keys if keys.count(k) > 1})
        self.assertFalse(dup, f"COMMANDS repeats {dup}")
        self.assertEqual(keys, sorted(keys), "COMMANDS entries out of alphabetical order (keep it sorted so two "
                                             "branches adding commands touch different lines)")
        lines = [k.lineno for k in d.keys]
        self.assertEqual(len(set(lines)), len(lines), "COMMANDS must hold one entry a line")
        funcs = {n.name for n in self.mod.body if isinstance(n, ast.FunctionDef)}
        for k, v in zip(keys, d.values):
            self.assertIsInstance(v, ast.Name, f"COMMANDS[{k!r}] is not a function name")
            self.assertIn(v.id, funcs, f"COMMANDS[{k!r}] -> {v.id}, which is not defined")
        values = [v.id for v in d.values]
        self.assertEqual(len(set(values)), len(values), "one handler serves two commands")

    def test_every_command_has_exactly_one_subparser(self):
        keys = [k.value for k in commands_node(self.mod).value.keys]
        adds = [name for kind, name, _ in add_calls(self.mod) if kind == "add"]
        dup = sorted({a for a in adds if adds.count(a) > 1})
        self.assertFalse(dup, f"parser() adds these subcommands twice: {dup} (Python 3.9 allows it, 3.11+ refuses)")
        self.assertEqual(sorted(adds), sorted(keys), "parser()'s subcommands and COMMANDS differ")

    def test_no_repeated_statement_runs_and_no_code_after_a_return(self):
        for owner, stmts in bodies(self.mod):
            dumps = [ast.dump(s) for s in stmts]
            for i in range(1, len(dumps)):
                prev, cur = stmts[i - 1], stmts[i]
                self.assertFalse(
                    isinstance(prev, (ast.Return, ast.Raise, ast.Continue, ast.Break)),
                    f"line {cur.lineno}: code after a return/raise (a pasted hunk?)")
                if dumps[i] == dumps[i - 1] and not isinstance(cur, ast.Expr):
                    self.fail(f"line {cur.lineno}: the same statement twice in a row (a merge kept both sides)")
            # a run of 3+ statements repeated inside the same body: a block pasted twice
            n = len(dumps)
            for size in range(3, n // 2 + 1):
                seen = {}
                for i in range(0, n - size + 1):
                    key = tuple(dumps[i:i + size])
                    if key in seen and i >= seen[key] + size:
                        self.fail(f"lines {stmts[seen[key]].lineno} and {stmts[i].lineno}: the same {size} statements "
                                  "twice in one block (a pasted hunk)")
                    seen.setdefault(key, i)

    def test_the_parser_builds_and_every_command_answers_help(self):
        from hoi4facts import evaluate
        ap = evaluate.parser()
        for name in evaluate.COMMANDS:
            with self.assertRaises(SystemExit) as cm, open(os.devnull, "w") as null:
                old = sys.stdout
                sys.stdout = null
                try:
                    ap.parse_args([name, "--help"])
                finally:
                    sys.stdout = old
            self.assertEqual(cm.exception.code, 0, name)


class LintCatchesBadMerges(unittest.TestCase):
    """The lint's own checks on small broken sources (so a refactor of the lint cannot turn it into a no-op)."""

    def run_lint(self, src):
        t = EvaluateCommandTableLint("test_table_is_one_entry_a_line_sorted_and_unique")
        t.text, t.mod = src, ast.parse(src)
        errors = []
        for name in ("test_one_definition_per_top_level_name", "test_table_is_one_entry_a_line_sorted_and_unique",
                     "test_every_command_has_exactly_one_subparser",
                     "test_no_repeated_statement_runs_and_no_code_after_a_return"):
            try:
                getattr(t, name)()
            except AssertionError as e:
                errors.append(str(e))
        return errors

    GOOD = ("def cmd_a(a, s):\n    return 1, []\n\n\ndef cmd_b(a, s):\n    return 2, []\n\n\n"
            "COMMANDS = {\n    \"a\": cmd_a,\n    \"b\": cmd_b,\n}\n\n\n"
            "def parser():\n    def add(n):\n        return n\n    add(\"a\")\n    add(\"b\")\n")

    def test_good_source_passes(self):
        self.assertEqual(self.run_lint(self.GOOD), [])

    def test_duplicate_subparser_fails(self):
        self.assertTrue(self.run_lint(self.GOOD + "    add(\"b\")\n"))

    def test_duplicate_key_fails(self):
        self.assertTrue(self.run_lint(self.GOOD.replace("\"b\": cmd_b,\n", "\"b\": cmd_b,\n    \"b\": cmd_b,\n")))

    def test_one_line_table_fails(self):
        self.assertTrue(self.run_lint(self.GOOD.replace("{\n    \"a\": cmd_a,\n    \"b\": cmd_b,\n}",
                                                        "{\"a\": cmd_a, \"b\": cmd_b}")))

    def test_pasted_block_fails(self):
        body = "    x = 1\n    y = x + 1\n    z = y * 2\n"
        src = self.GOOD.replace("def cmd_a(a, s):\n    return 1, []",
                                "def cmd_a(a, s):\n" + body + body + "    return z, []")
        self.assertTrue(self.run_lint(src))

    def test_code_after_return_fails(self):
        self.assertTrue(self.run_lint(self.GOOD.replace("    return 1, []", "    return 1, []\n    x = 2")))

    def test_duplicate_function_fails(self):
        self.assertTrue(self.run_lint(self.GOOD + "\n\ndef cmd_a(a, s):\n    return 3, []\n"))


if __name__ == "__main__":
    unittest.main()
