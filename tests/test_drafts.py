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


if __name__ == "__main__":
    unittest.main()
