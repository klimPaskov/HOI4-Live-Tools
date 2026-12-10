"""The post-mortem command: one run folder in, one output folder out (replay fixtures by the
extract script, the analytics import, faults by class C1..C13, lessons admitted and refused)."""
import json
import os
import shutil
import sys
import tempfile
import unittest

from hoi4_live.observe import postmortem as P

STUB = """import os, sys
run, plan, out = sys.argv[1:4]
for d in sys.argv[4:]:
    os.makedirs(os.path.join(out, d), exist_ok=True)
    open(os.path.join(out, d, "snapshot.json"), "w").write("{}")
"""


class PostMortem(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.mkdtemp()
        self.run = os.path.join(self.tmp, "bed")
        os.makedirs(os.path.join(self.run, "state"))
        f = [{"code": "own_state_enemy_held", "subject": "5", "text": "x"}]
        for date, utc, fs in (("1940.09.03.09", 10, f), ("1940.09.12.09", 20, [])):
            with open(os.path.join(self.run, "state", date + ".json"), "w") as fh:
                json.dump({"date": date, "utc": utc, "findings": fs,
                           "wars": {"at_war": True, "own_states_lost": [{"state": 5}] if fs else []}}, fh)
        with open(os.path.join(self.run, "plan.json"), "w") as fh:
            json.dump({}, fh)
        with open(os.path.join(self.run, "game-actions.jsonl"), "w") as fh:
            fh.write(json.dumps({"id": "a1", "status": "NotApplied", "unix_ms": 15000,
                                 "action": {"kind": "army_front", "army": "Armee Nord", "state_id": 5},
                                 "detail": {"orders": 0}}) + "\n")
        with open(os.path.join(self.run, "calls.jsonl"), "w") as fh:
            fh.write(json.dumps({"utc": 12, "source": "player", "tool": "hoi4_focus_start",
                                 "body": {"error": {"code": "not_allowed", "message": "no"}}}) + "\n")
        self.script = os.path.join(self.tmp, "extract_replay.py")
        with open(self.script, "w") as fh:
            fh.write(STUB)

    def tearDown(self):
        shutil.rmtree(self.tmp, ignore_errors=True)

    def test_one_command_one_folder(self):
        out = os.path.join(self.tmp, "pm")
        before = sorted(os.listdir(self.run))
        res = P.run_postmortem(self.run, out, script=self.script)
        self.assertEqual(sorted(os.listdir(self.run)), before)             # the run is read only
        self.assertEqual(res["fixtures"]["fixtures"], ["1940.09.03.09", "1940.09.12.09"])
        self.assertIn("ok", res["analytics"])
        c = res["faults"]["counts"]
        self.assertGreaterEqual(c["C1"], 1)        # own soil
        self.assertGreaterEqual(c["C5"], 1)        # the front order not applied
        self.assertGreaterEqual(c["C13"], 1)       # the refused player call
        for name in ("FAULTS.json", "LESSONS.json", "POSTMORTEM.md"):
            self.assertTrue(os.path.exists(os.path.join(out, name)))
        le = res["lessons"]
        self.assertTrue(le["admitted"] or le["refused"])

    def test_no_script_is_recorded_and_the_rest_runs(self):
        res = P.run_postmortem(self.run, os.path.join(self.tmp, "pm2"), script=os.path.join(self.tmp, "none.py"))
        self.assertIn("skipped", res["fixtures"])
        self.assertIn("C1", res["faults"]["counts"])

    def test_classes(self):
        self.assertEqual(P.class_of_issue("duty:x:1", "duty:x:1")[0], "C4")
        self.assertEqual(P.class_of_issue("tool_failing:hoi4_army_front", "tool_failing", "hoi4_army_front")[0], "C5")
        self.assertEqual(P.class_of_issue("free_dockyards", "free_dockyards")[0], "C7")
        self.assertEqual(P.class_of_kind("air_mission"), "C10")

    def test_out_inside_the_run_is_refused(self):
        with self.assertRaises(SystemExit):
            P.main([self.run, os.path.join(self.run, "pm")])


if __name__ == "__main__":
    unittest.main()
