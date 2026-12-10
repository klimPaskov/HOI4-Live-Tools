"""F21/F28 (W/c9/live/FAULTS.md): issues_open.json kept the first 60 open issues, overdue first; on
the 1940 save all enemy-held own states fell outside the cut and the executor had no duty for them
for eight game days. The cut orders by severity then age, keeps every row of the top severity class
present, and counts what it cut per class."""
import json
import os
import shutil
import tempfile
import unittest

from hoi4_live.observe.issues import Detector

FIX = os.path.join(os.path.dirname(__file__), "fixtures", "monitor", "w16b_open.json")


class Cut(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.mkdtemp()

    def tearDown(self):
        shutil.rmtree(self.tmp, ignore_errors=True)

    def test_w16b_every_high_row_is_written_and_the_cut_is_counted(self):
        with open(FIX, encoding="utf-8") as f:
            rows = json.load(f)["rows"]
        det = Detector(self.tmp)
        for r in sorted(rows, key=lambda r: r["date"]):
            det._set_date(r["date"])
            code = r["key"].split(":")[0]
            it = det.raise_issue(r["key"], code, r["text"] or code, r["severity"], origin="snapshot")
            it["overdue"] = r["overdue"]
        det.flush()
        with open(os.path.join(self.tmp, "issues_open.json"), encoding="utf-8") as f:
            doc = json.load(f)
        keys = {i["key"] for i in doc["issues"]}
        high = {r["key"] for r in rows if r["severity"] == "high"}
        self.assertEqual(high - keys, set())
        self.assertEqual(sum(1 for k in keys if k.startswith("own_state_enemy_held")), 21)
        self.assertTrue(doc["partial"])
        n = {s: sum(1 for r in rows if r["severity"] == s) for s in ("high", "medium", "low")}
        written = {s: sum(1 for i in doc["issues"] if i["severity"] == s) for s in n}
        self.assertEqual(doc["cut"], {s: n[s] - written[s] for s in n if n[s] - written[s]})
        sev = [i["severity"] for i in doc["issues"]]
        self.assertEqual(sev, sorted(sev, key=["high", "medium", "low"].index))   # severity, then age

    def test_a_short_list_is_whole(self):
        det = Detector(self.tmp)
        det._set_date("1940.01.01.00")
        det.raise_issue("x", "research_slot_idle", "x", "medium", origin="snapshot")
        det.flush()
        with open(os.path.join(self.tmp, "issues_open.json"), encoding="utf-8") as f:
            doc = json.load(f)
        self.assertFalse(doc["partial"])
        self.assertEqual(doc["cut"], {})


if __name__ == "__main__":
    unittest.main()
