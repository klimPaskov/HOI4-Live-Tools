"""The post-mortem at a run's end (scripts/postmortem_at_end.py): the harness's end cause and its class, the
findings a reader meets first, one writer per run, and waiting for the end. Invented run folders only."""
import importlib.util
import json
import os
import shutil
import tempfile
import time
import unittest

from hoi4_live.observe import postmortem as P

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


if __name__ == "__main__":
    unittest.main()
