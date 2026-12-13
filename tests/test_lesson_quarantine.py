"""The lesson quarantine command: dry run by default, moves only what the audit rejects for the run,
marks the unverifiable lessons in a sidecar, never edits a lesson."""
import contextlib
import io
import json
import os
import shutil
import tempfile
import unittest

from hoi4_live.observe import quarantine


class Quarantine(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.mkdtemp()
        self.store = os.path.join(self.tmp, "learned")
        os.makedirs(os.path.join(self.store, "lessons"))
        for lid in ("bad_worked", "kept_worked", "old_worked", "other_worked"):
            with open(os.path.join(self.store, "lessons", lid + ".json"), "w", encoding="utf-8") as f:
                json.dump({"id": lid, "outcome": "worked"}, f)
        self.audit = os.path.join(self.tmp, "lesson_audit.json")
        with open(self.audit, "w", encoding="utf-8") as f:
            json.dump({"summary": {"runs_rederived": {"runb": {}}}, "lessons": {
                "bad_worked": {"runs": ["runa", "runb"], "rederived": {"runb": "not_admitted"}},
                "kept_worked": {"runs": ["runb"], "rederived": {"runb": "kept"}},
                "old_worked": {"runs": ["runa"], "rederived": {}},
                "other_worked": {"runs": ["runc", "runa"], "rederived": {}}}}, f)
        self.dest = os.path.join(self.store, "quarantine-x")
        self.side = os.path.join(self.store, "unverified-x.json")
        quiet = contextlib.redirect_stdout(io.StringIO())
        quiet.__enter__()
        self.addCleanup(quiet.__exit__, None, None, None)

    def tearDown(self):
        shutil.rmtree(self.tmp, ignore_errors=True)

    def _args(self, *extra):
        return ["--store", self.store, "--audit", self.audit, "--run", "runb", "--dest", self.dest,
                "--sidecar", self.side] + list(extra)

    def _files(self):
        out = []
        for root, _, names in os.walk(self.store):
            out += [os.path.relpath(os.path.join(root, n), self.store) for n in names]
        return sorted(out)

    def test_dry_run_writes_nothing(self):
        before = self._files()
        self.assertEqual(quarantine.main(self._args()), 0)
        self.assertEqual(self._files(), before)

    def test_apply_moves_the_rejected_and_marks_the_unverifiable(self):
        with open(os.path.join(self.store, "lessons", "old_worked.json"), "rb") as f:
            old = f.read()
        self.assertEqual(quarantine.main(self._args("--apply")), 0)
        self.assertEqual(sorted(os.listdir(os.path.join(self.store, "lessons"))),
                         ["kept_worked.json", "old_worked.json", "other_worked.json"])
        with open(os.path.join(self.dest, "MANIFEST.json"), encoding="utf-8") as f:
            man = json.load(f)
        self.assertEqual([m["id"] for m in man["moved"]], ["bad_worked"])
        self.assertEqual(man["moved"][0]["other_runs"], ["runa"])
        self.assertTrue(os.path.isfile(os.path.join(self.dest, "bad_worked.json")))
        with open(self.side, encoding="utf-8") as f:
            side = json.load(f)
        self.assertEqual(sorted(side["lessons"]), ["old_worked", "other_worked"])
        with open(os.path.join(self.store, "lessons", "old_worked.json"), "rb") as f:
            self.assertEqual(f.read(), old)   # marked in the sidecar, never edited
        # a second apply finds the manifest and the sidecar and stops before moving anything
        with self.assertRaises(SystemExit):
            quarantine.main(self._args("--apply"))

    def test_a_beds_lessons_move_when_the_bed_is_their_only_evidence(self):
        bed = os.path.join(self.tmp, "bedrun")
        os.makedirs(bed)
        with open(os.path.join(bed, "launch.json"), "w") as f:
            f.write("{}")
        old = os.path.getmtime(os.path.join(bed, "launch.json")) - 10
        for fn in os.listdir(os.path.join(self.store, "lessons")):
            os.utime(os.path.join(self.store, "lessons", fn), (old, old))
        for lid, ev in (("hand_failed", ["bedrun 1940: x"]), ("mixed_worked", ["runa 1939: y", "bedrun 1940: z"])):
            with open(os.path.join(self.store, "lessons", lid + ".json"), "w", encoding="utf-8") as f:
                json.dump({"id": lid, "evidence": ev}, f)
        p = quarantine.plan(self.store, self.audit, "runb", self.dest, self.side, bed=bed)
        self.assertEqual(sorted(m["id"] for m in p["move"]), ["bad_worked", "hand_failed"])
        self.assertIn("mixed_worked", [u["id"] for u in p["unverified"]])


    def test_a_lesson_written_in_the_launch_clock_tick_is_the_beds(self):
        """A coarse file clock (Windows) gives launch.json and a lesson written just after it the same time."""
        bed = os.path.join(self.tmp, "bedrun")
        os.makedirs(bed)
        launch = os.path.join(bed, "launch.json")
        with open(launch, "w") as f:
            f.write("{}")
        old = os.path.getmtime(launch) - 10
        for fn in os.listdir(os.path.join(self.store, "lessons")):
            os.utime(os.path.join(self.store, "lessons", fn), (old, old))
        same = os.path.join(self.store, "lessons", "hand_failed.json")
        with open(same, "w", encoding="utf-8") as f:
            json.dump({"id": "hand_failed", "evidence": ["bedrun 1940: x"]}, f)
        t = os.path.getmtime(launch)
        os.utime(same, (t, t))
        p = quarantine.plan(self.store, self.audit, "runb", self.dest, self.side, bed=bed)
        self.assertIn("hand_failed", [m["id"] for m in p["move"]])

if __name__ == "__main__":
    unittest.main()
