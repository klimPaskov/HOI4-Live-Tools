"""The post-mortem at a run's end (scripts/postmortem_at_end.py): the harness's end cause and its class, the
findings a reader meets first, one writer per run, and waiting for the end. Invented run folders only."""
import importlib.util
import json
import os
import shutil
import subprocess
import sys
import tempfile
import time
import unittest
from unittest import mock

from hoi4_live import platform
from hoi4_live.observe import postmortem as P
from hoi4_live.platform.filelock import file_gate

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
_spec = importlib.util.spec_from_file_location("postmortem_at_end", os.path.join(ROOT, "scripts", "postmortem_at_end.py"))
AT_END = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(AT_END)

DEAD_PID = 2 ** 22 + 12345          # above the system's pid range: never a live process


def write(path, data):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "w", encoding="utf-8") as f:
        if isinstance(data, str):
            f.write(data)
        elif isinstance(data, list):
            f.write("".join(json.dumps(r) + "\n" for r in data))
        else:
            json.dump(data, f)


STRIKE = ("acted: own soil 7: strike on 701 (5.0 enemy counted, 10 needed; in contact 1, can reach 80 by hoi4_reach, "
          "can give 30, committed 3) (default): staged first")
STRIKE_OK = ("acted: own soil 8: strike on 801 (1.0 enemy counted, 2 needed; in contact 3, can reach 80 by "
             "hoi4_reach, can give 9, committed 2) (default): attack at once")


class Ends(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.mkdtemp()
        self.run = os.path.join(self.tmp, "bed")
        write(os.path.join(self.run, "identity.json"), {"game": {"pid": DEAD_PID}})

    def tearDown(self):
        shutil.rmtree(self.tmp, ignore_errors=True)

    def test_each_end_and_its_class(self):
        write(os.path.join(self.run, "identity.json"), {"game": {"pid": os.getpid()}})
        self.assertEqual(P.end_cause(self.run)["cause"], "RUNNING")
        write(os.path.join(self.run, "identity.json"), {"game": {"pid": DEAD_PID}})
        self.assertEqual(P.end_cause(self.run)["class"], "game_fault")          # gone, nothing closed it
        write(os.path.join(self.run, "closed.json"), {"game_returncode": -11})
        write(os.path.join(self.run, "ready.json"), {"original_deadline_epoch": time.time() + 3600})
        e = P.end_cause(self.run)
        self.assertEqual((e["cause"], e["class"]), ("GAME-DIED", "game_fault"))
        self.assertIn("-11", e["text"])
        write(os.path.join(self.run, "ready.json"), {"original_deadline_epoch": time.time() - 5})
        self.assertEqual(P.end_cause(self.run)["class"], "time_cap")
        write(os.path.join(self.run, "closed.txt"), "2026-12-10T07:00:00 closed by endrun.sh: SIGTERM\n")
        self.assertEqual(P.end_cause(self.run)["class"], "normal_end")
        write(os.path.join(self.run, "failure.json"), {"error": "Owned game exited during startup"})
        self.assertEqual(P.end_cause(self.run)["class"], "launch_fault")


class Findings(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.mkdtemp()
        self.run = os.path.join(self.tmp, "bed")
        write(os.path.join(self.run, "closed.txt"), "x closed by endrun.sh: SIGTERM")
        write(os.path.join(self.run, "issue_outcomes.jsonl"), [
            {"hour": 100, "id": "G-own_state_enemy_held:7", "outcome": "obliged:lane:war", "reason": STRIKE},
            {"hour": 120, "id": "G-own_state_enemy_held:8", "outcome": "obliged:lane:war", "reason": STRIKE_OK},
            {"hour": 130, "closed": "finding", "effect": "fewer in battle than staged for a day: 1 of 3 on 701"},
            {"hour": 140, "closed": "executor", "reason": "x; finding: 2 of Army A sent again onto 9 still idle (ids)"},
        ])
        self.events = [
            {"event": "open", "key": "own_state_enemy_held:7", "date": "1939.05.01.01",
             "text": "own state Inventia is held by XXA"},
            {"event": "open", "key": "threatened_state_undefended:9", "date": "1939.05.01.01", "text": "x"},
            {"event": "open", "key": "own_state_enemy_held:9", "date": "1939.05.04.10",
             "text": "own state Fabula is held by XXA"},
            {"event": "open", "key": "own_state_enemy_held:11", "date": "1939.05.05.10", "text": "own state Ora is held by XXB"},
            {"event": "close", "key": "own_state_enemy_held:11", "date": "1939.05.06.10"},
            {"event": "overdue", "key": "x", "date": "1939.05.08.00"},
        ]

    def tearDown(self):
        shutil.rmtree(self.tmp, ignore_errors=True)

    def test_lost_states_and_an_undersized_strike_come_first(self):
        fs = P.findings(self.run, self.events)
        texts = [f["text"] for f in fs]
        high = [f for f in fs if f["severity"] == "high"]
        self.assertEqual(fs[:len(high)], high)
        lost = [f["text"] for f in fs if f["kind"] == "own_state_lost"]
        self.assertEqual(len(lost), 2)                         # 7 was held at the start: the bed's premise
        self.assertIn("Fabula (9) lost to XXA on 1939.05.04.10; warned undefended since 1939.05.01.01", lost[0])
        self.assertIn("not taken back by the last reading (1939.05.08.00)", lost[0])
        self.assertIn("held again by 1939.05.06.10", lost[1])
        strikes = [f["text"] for f in fs if f["kind"] == "strike_undersized"]
        self.assertEqual(strikes, ["strike for own soil 7 on province 701: 3 of 10 needed committed, "
                                   "30 could be given (5.0 enemy counted)"])
        self.assertIn("fewer in battle than staged for a day: 1 of 3 on 701", texts)
        self.assertIn("2 of Army A sent again onto 9 still idle", texts)
        self.assertFalse(any(f["kind"] == "run_end" for f in fs))

    def test_a_died_run_is_the_first_finding(self):
        os.remove(os.path.join(self.run, "closed.txt"))
        write(os.path.join(self.run, "closed.json"), {"game_returncode": -9})
        fs = P.findings(self.run, self.events)
        self.assertEqual(fs[0]["kind"], "run_end")
        self.assertIn("GAME-DIED", fs[0]["text"])


class AtEnd(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.mkdtemp()
        self.run = os.path.join(self.tmp, "bed")
        write(os.path.join(self.run, "identity.json"), {"game": {"pid": os.getpid()}})
        write(os.path.join(self.run, "issues.jsonl"), "")

    def tearDown(self):
        shutil.rmtree(self.tmp, ignore_errors=True)

    def test_a_running_run_is_left_alone_and_an_ended_one_written_once_beside_it(self):
        self.assertEqual(AT_END.main([self.run]), 0)
        out = self.run + ".postmortem"
        self.assertFalse(os.path.exists(os.path.join(out, "END.json")))
        write(os.path.join(self.run, "closed.txt"), "x closed by endrun.sh: SIGTERM")
        self.assertEqual(AT_END.main([self.run]), 0)
        with open(os.path.join(out, "END.json"), encoding="utf-8") as f:
            rec = json.load(f)
        self.assertEqual(rec["end"]["class"], "normal_end")
        self.assertTrue(os.path.exists(os.path.join(out, "POSTMORTEM.md")))
        with open(os.path.join(out, "POSTMORTEM.md"), encoding="utf-8") as f:
            self.assertTrue(f.read().split("\n")[2].startswith("Run end: STOP (normal_end)"))
        stamp = os.path.getmtime(os.path.join(out, "END.json"))
        self.assertEqual(AT_END.main([self.run]), 0)                 # once
        self.assertEqual(os.path.getmtime(os.path.join(out, "END.json")), stamp)

    def test_waiting_gives_the_harness_its_grace_then_takes_the_death(self):
        t = [0.0]
        steps = []

        def sleep(s):
            t[0] += s
            steps.append(t[0])
            if t[0] == 20:                       # the game dies; nobody closes the run
                write(os.path.join(self.run, "identity.json"), {"game": {"pid": DEAD_PID}})
                write(os.path.join(self.run, "closed.json"), {"game_returncode": -6})
        end = AT_END.wait_for_end(self.run, 1, poll=10, grace=60, clock=lambda: t[0], sleep=sleep)
        self.assertEqual(end["cause"], "GAME-DIED")
        self.assertGreaterEqual(t[0], 80)

    def test_the_harness_close_ends_the_wait_at_once(self):
        t = [0.0]

        def sleep(s):
            t[0] += s
            write(os.path.join(self.run, "closed.json"), {"game_returncode": 0})
            write(os.path.join(self.run, "closed.txt"), "x closed by endrun.sh: SIGTERM")
        end = AT_END.wait_for_end(self.run, 1, poll=10, grace=60, clock=lambda: t[0], sleep=sleep)
        self.assertEqual((end["cause"], t[0]), ("STOP", 10))


class EveryOS(unittest.TestCase):
    """What the Windows checks need: no OS-only module at import, a lock and a liveness check that work anywhere."""

    # POSIX-only modules: hidden on a POSIX machine they stand in for Windows. Windows-only ones are not hidden,
    # since Windows' own standard library needs them; the Windows checks import for real there.
    HIDDEN = ("fcntl", "termios", "pwd", "grp", "resource")

    def test_the_script_and_the_monitor_import_with_os_only_modules_hidden(self):
        code = "\n".join([
            "import importlib, importlib.util, os, pkgutil, sys",
            "for m in %r: sys.modules[m] = None" % (self.HIDDEN,),
            "sys.path.insert(0, %r)" % ROOT,
            "import hoi4_live.observe as O",
            "for i in pkgutil.iter_modules(O.__path__): importlib.import_module('hoi4_live.observe.' + i.name)",
            "for rel in ('scripts/postmortem_at_end.py', 'scripts/observe/observe.py'):",
            "    spec = importlib.util.spec_from_file_location('m' + str(len(rel)), os.path.join(%r, rel))" % ROOT,
            "    spec.loader.exec_module(importlib.util.module_from_spec(spec))",
            "print('ok')",
        ])
        r = subprocess.run([sys.executable, "-c", code], stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                           universal_newlines=True, timeout=120)
        self.assertEqual((r.returncode, r.stdout.strip()), (0, "ok"), r.stderr[-2000:])

    def test_no_lock_module_is_imported_at_module_level(self):
        """The standard library may load fcntl or msvcrt itself; the script and the helper import them only inside
        the function that locks."""
        import ast
        for rel in (("scripts", "postmortem_at_end.py"), ("hoi4_live", "platform", "filelock.py")):
            with open(os.path.join(ROOT, *rel), encoding="utf-8") as f:
                tree = ast.parse(f.read())
            top, todo = [], list(tree.body)
            while todo:
                node = todo.pop()
                if isinstance(node, (ast.FunctionDef, ast.AsyncFunctionDef, ast.ClassDef)):
                    continue
                if isinstance(node, ast.Import):
                    top += [n.name for n in node.names]
                elif isinstance(node, ast.ImportFrom):
                    top.append(node.module or "")
                todo += list(ast.iter_child_nodes(node))
            self.assertEqual([m for m in top if m.split(".")[0] in ("fcntl", "msvcrt")], [], "/".join(rel))

    def test_a_second_writer_is_kept_out_by_the_lock(self):
        tmp = tempfile.mkdtemp()
        self.addCleanup(shutil.rmtree, tmp, True)
        run = os.path.join(tmp, "bed")
        write(os.path.join(run, "identity.json"), {"game": {"pid": DEAD_PID}})
        write(os.path.join(run, "closed.txt"), "x closed by endrun.sh: SIGTERM")
        out = run + ".postmortem"
        with file_gate(out + ".lock", timeout=0):
            self.assertEqual(AT_END.main([run]), 0)
            self.assertFalse(os.path.exists(os.path.join(out, "END.json")))
        self.assertEqual(AT_END.main([run]), 0)
        self.assertTrue(os.path.exists(os.path.join(out, "END.json")))

    def test_liveness_asks_the_platform_layer_and_never_signals(self):
        asked = []

        class Fake:
            def pid_alive(self, pid):
                asked.append(pid)
                return pid == 42
        platform.set_backend(Fake())
        self.addCleanup(platform.set_backend, None)
        with mock.patch("os.kill", side_effect=AssertionError("os.kill ends the process on Windows")):
            self.assertEqual((P._pid_alive(42), P._pid_alive("7"), P._pid_alive(None)), (True, False, False))
        self.assertEqual(asked, [42, 7])


if __name__ == "__main__":
    unittest.main()
