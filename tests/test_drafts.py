"""The post-mortem drafts its own fixes (drafts.py): a scenario cut for every fault class, a typed edit for the
battery to judge, a knowledge line; a retreat from a stronger method the reference backs is filed as that
method's fault; decision records explain a class. Invented records only."""
import json
import os
import shutil
import tempfile
import unittest

from hoi4_live.observe import drafts as D


def scan():
    return {"faults": [
        {"class": "refused orders", "what": "hoi4_railway_build:route_not_controlled", "count": 40,
         "first_date": "1939.08.23.24", "last_date": "1945.09.01.03", "unix": [100.0, 900.0]},
        {"class": "refused orders", "what": "hoi4_army_move:action_not_applied", "count": 3,
         "first_date": "1940.05.01", "last_date": "1940.05.02", "unix": [200.0, 210.0]},
        {"class": "orders undone", "what": "army_plan execute then clear_orders encirclement", "count": 6,
         "first_date": "1941.07.01", "last_date": "1941.07.20", "unix": [300.0, 400.0]},
        {"class": "responder never helps", "what": "lane:construction", "count": 24, "first_date": None,
         "last_date": None, "unix": None},
        {"class": "pauses", "what": "paused by game:autosave (open at the end)", "count": 1,
         "first_date": "1945.09.01", "last_date": "1945.09.01", "unix": [1.0, 2.0]},
        {"class": "pauses", "what": "paused by game:autosave", "count": 1,
         "first_date": "1944.01.01", "last_date": "1944.01.01", "unix": [1.0, 2.0]}],
        "resent_unchanged": {"top": [{"order": "construction plan cp_x rail_way in 6", "code": "route_not_controlled",
                                      "n": 9}]}}


REFUSALS = [{"unix": 100.0 + i, "date": "1939.08.24", "subject": "construction plan cp_x rail_way in 6",
             "code": "route_not_controlled", "since_last": {"unchanged": i > 0}} for i in range(3)]


class Drafts(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.mkdtemp()
        self.run = os.path.join(self.tmp, "runA")
        os.makedirs(self.run)
        self.claims = os.path.join(self.tmp, "claims.jsonl")
        with open(self.claims, "w") as f:
            f.write(json.dumps({"id": "R-1", "claim": "encirclements destroy divisions outright and win the war",
                                "kinds": ["rule"], "status": "unverified"}) + "\n")
        self.old = D.CLAIMS
        D.CLAIMS = self.claims
        with open(os.path.join(self.run, "decisions.jsonl"), "w") as f:
            f.write(json.dumps({"kind": "war_started", "date": "1939.09.01"}) + "\n")
            f.write(json.dumps({"v": 1, "unix_ms": 99000, "date": "1939.08.23", "by": "lane:construction",
                                "kind": "choose", "chose": {"id": "cp_x", "order": "hoi4_railway_build"},
                                "why": "plan row", "rejected": [{"id": "cp_y"}],
                                "assumptions": [{"id": "route:ours", "holds": False}]}) + "\n")

    def tearDown(self):
        D.CLAIMS = self.old
        shutil.rmtree(self.tmp, ignore_errors=True)

    def test_every_class_gets_its_drafts(self):
        s = D.draft(self.run, scan(), self.tmp, REFUSALS)
        with open(os.path.join(self.tmp, "drafts", "INDEX.json")) as f:
            idx = json.load(f)["drafts"]
        by = {r["what"]: r for r in idx}
        self.assertEqual(s["classes"], 6)                     # two autosave spans are one class
        self.assertEqual(s["knowledge"], 6)
        self.assertEqual(s["scenario"], 5)                    # the responder class has no game date
        rail = by["hoi4_railway_build:route_not_controlled"]
        self.assertEqual(rail["edit"]["kind"], "held_refusal_dependency")
        self.assertIn("control of the states", rail["edit"]["hold_until"])
        self.assertEqual(rail["scenario"]["from"], "1939.8.21")
        self.assertEqual(rail["scenario"]["to"], "1939.8.28")  # the first week, not six years
        self.assertTrue(rail["judge"])
        self.assertEqual(rail["explained_by"][0]["assumptions_false"], ["route:ours"])
        self.assertEqual(by["hoi4_army_move:action_not_applied"]["edit"]["kind"], "fault")
        self.assertEqual(by["lane:construction"]["edit"]["kind"], "chooser_weight")
        self.assertEqual(s["explained"], 1)
        with open(os.path.join(self.tmp, "drafts", "cut.sh")) as f:
            self.assertEqual(sum(1 for l in f if l.startswith("python3")), 5)
        with open(os.path.join(self.tmp, "drafts", "knowledge.jsonl")) as f:
            k = [json.loads(l) for l in f]
        self.assertTrue(all(x["status"] == "unverified" and x["source"]["kind"] == "run" for x in k))

    def test_a_retreat_the_reference_backs_is_a_fault_of_the_method(self):
        D.draft(self.run, scan(), self.tmp, REFUSALS)
        with open(os.path.join(self.tmp, "drafts", "INDEX.json")) as f:
            r = [x for x in json.load(f)["drafts"] if x["class"] == "orders undone"][0]
        e = r["edit"]
        self.assertEqual((e["kind"], e["method"], e["reference"]), ("method_fault", "encirclement", ["R-1"]))
        self.assertIsNone(r["judge"])                         # nothing for the battery to admit: a fault to fix
        # without a reference the retreat stays a proposal and says what was searched
        with open(self.claims, "w") as f:
            f.write("")
        D.draft(self.run, scan(), self.tmp, REFUSALS)
        with open(os.path.join(self.tmp, "drafts", "INDEX.json")) as f:
            r = [x for x in json.load(f)["drafts"] if x["class"] == "orders undone"][0]
        self.assertEqual(r["edit"]["kind"], "invariant")
        self.assertIn("nothing says", r["edit"]["reference_checked"])

    def test_a_verdict_beside_a_draft_counts_as_judged(self):
        D.draft(self.run, scan(), self.tmp, REFUSALS)
        with open(os.path.join(self.tmp, "drafts", "INDEX.json")) as f:
            first = json.load(f)["drafts"][0]["id"]
        with open(os.path.join(self.tmp, "drafts", first + ".verdict.json"), "w") as f:
            f.write("{}")
        self.assertEqual(D.draft(self.run, scan(), self.tmp, REFUSALS)["judged"], 1)


class NewReturnedGone(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.mkdtemp()
        self.run = os.path.join(self.tmp, "runB")
        os.makedirs(self.run)
        self.reg = os.path.join(self.tmp, "FAULT-TABLE.md")
        with open(self.reg, "w") as f:
            f.write("| # | class |\n|---|---|\n| 7 | Repeated refused orders: railway_build route_not_controlled 3601 |\n"
                    "| 9 | Game paused, nothing resumed: autosave |\n")
        self.status = os.path.join(self.tmp, "STATUS.md")
        with open(self.status, "w") as f:
            f.write("- (seat X) row 9 DONE: the runtime resumes a pause\n")

    def tearDown(self):
        shutil.rmtree(self.tmp, ignore_errors=True)

    def test_new_returned_still_open_gone(self):
        base = os.path.join(self.tmp, "runA.postmortem", "drafts")
        os.makedirs(base)
        with open(os.path.join(base, "INDEX.json"), "w") as f:
            json.dump({"run": "runA", "drafts": [
                {"key": "orders undone|army_plan execute then clear_orders encirclement"},
                {"key": "duplicate dispatches|production_add N"}],
                "comparison": {"gone_keys": ["responder never helps|lane:construction"]}}, f)
        out = os.path.join(self.tmp, "runB.postmortem")
        s = D.draft(self.run, scan(), out, REFUSALS, register=[self.reg, self.status])
        c = s["comparison"]
        with open(os.path.join(out, "drafts", "INDEX.json")) as f:
            st = {r["what"]: r["status"] for r in json.load(f)["drafts"]}
        self.assertTrue(c["baseline"].endswith(os.path.join("runA.postmortem", "drafts", "INDEX.json")))
        self.assertEqual(st["hoi4_railway_build:route_not_controlled"], "still_open")    # register row 7, open
        self.assertEqual(st["paused by game:autosave"], "returned")                     # register row 9 DONE
        self.assertEqual(st["lane:construction"], "returned")                            # gone last time, back
        self.assertEqual(st["army_plan execute then clear_orders encirclement"], "still_open")
        self.assertEqual(st["hoi4_army_move:action_not_applied"], "new")
        self.assertEqual((c["gone"], c["returned"]), (1, 2))
        with open(os.path.join(out, "drafts", "DRAFTS.md")) as f:
            self.assertIn("RETURNED: 2", f.read())


if __name__ == "__main__":
    unittest.main()


class DecisionRecordLocation(unittest.TestCase):
    """A run keeps RUN/decisions.jsonl, a bed RUN/full/decision_record.jsonl (a cut of a real bed's rows)."""
    FIX = os.path.join(os.path.dirname(__file__), "fixtures", "bed_cut")

    def test_bed_layout(self):
        recs = D.decision_records(self.FIX)
        self.assertGreater(len(recs), 50)
        self.assertTrue(all(r.get("v") == 1 and r.get("by") for r in recs))

    def test_folder_inside_the_bed(self):
        inner = tempfile.mkdtemp(dir=self.FIX)
        try:
            self.assertEqual(len(D.decision_records(inner)), len(D.decision_records(self.FIX)))
        finally:
            shutil.rmtree(inner)

    def test_run_layout_and_none(self):
        # the lookup also reads the parent folder: the run sits in a folder of its own, never
        # directly in the shared temp folder (another process's record there is not this run's)
        outer = tempfile.mkdtemp()
        d = os.path.join(outer, "run")
        os.mkdir(d)
        try:
            self.assertIsNone(D.decision_path(d))
            with open(os.path.join(d, "decisions.jsonl"), "w") as f:
                f.write(json.dumps({"v": 1, "by": "x", "kind": "k"}) + "\n")
            self.assertEqual(len(D.decision_records(d)), 1)
        finally:
            shutil.rmtree(outer)


class BedSummary(unittest.TestCase):
    def test_summary_written_beside_score(self):
        d = tempfile.mkdtemp()
        try:
            os.makedirs(os.path.join(d, "postmortem", "drafts"))
            idx = {"summary": {"decision_records": 9, "classes": 2, "explained": 1},
                   "drafts": [{"class": "a", "what": "w1", "count": 3, "explained_by": []},
                              {"class": "b", "what": "w2", "count": 5, "explained_by": [1]}]}
            with open(os.path.join(d, "postmortem", "drafts", "INDEX.json"), "w") as f:
                json.dump(idx, f)
            r = D.bed_summary(d, rerun=False)
            self.assertEqual((r["pm_records"], r["pm_classes"], r["pm_explained"]), (9, 2, 1))
            self.assertEqual(r["pm_top_unexplained"][0]["what"], "w1")
            self.assertTrue(os.path.isfile(os.path.join(d, "postmortem_summary.md")))
        finally:
            shutil.rmtree(d)
