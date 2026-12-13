"""The offline replay of a run's recorded planner updates (replay_updates.py) on an invented miniature run: a skipped
update, a DeepSeek answer that was not JSON, a patch refused whole at the gates for one bad op."""

import json
import os
import tempfile
import time
import unittest

from hoi4_live.planner import replay_updates as ru

PLAN = {"_meta": {"version": 1}, "focus_path": ["F_a"], "production": [], "war": {"enemies": []}}


class Replay(unittest.TestCase):
    def test_transitions(self):
        run = tempfile.mkdtemp()
        out = os.path.join(run, "out")
        pdir = os.path.join(run, "planner")
        with open(os.path.join(run, "plan.json"), "w") as f:
            json.dump(PLAN, f)
        rows = [
            {"update": 1, "date": "1940.1.1", "day": 700000, "triggers": ["schedule"],
             "proposals": [{"proposer": "model", "result": "skipped: 6 model calls in the last hour (ceiling 6)"}]},
            {"update": 2, "date": "1940.1.9", "day": 700008, "triggers": ["checkpoint:cp_x"],
             "proposals": [{"proposer": "model", "provider": "deepseek", "seconds": 60, "tokens": 29000,
                            "note": "DeepSeek: the answer is not JSON", "result": "no patch"}]},
            {"update": 3, "date": "1940.2.1", "day": 700031, "triggers": ["horizon_low:focus"],
             "proposals": [{"proposer": "model", "seconds": 30, "tokens": 9000, "result": "gates: validate"}]},
        ]
        t = time.time() - 3600
        for i, r in enumerate(rows):
            d = os.path.join(pdir, "update-%d" % r["update"])
            os.makedirs(d)
            with open(os.path.join(d, "packet.json"), "w") as f:
                json.dump({"state": {"focuses_done": ["F_a"]}, "triggers": [
                    {"id": x, "kind": ru.KIND_OF.get(x.split(":")[0], x), "why": "x"} for x in r["triggers"]]}, f)
            os.utime(os.path.join(d, "packet.json"), (t + 600 * i, t + 600 * i))
        with open(os.path.join(pdir, "update-3", "patch.json"), "w") as f:
            json.dump({"summary": "s", "ops": [{"op": "extend", "key": "focus_path", "items": ["F_b"]},
                                               {"op": "set", "key": "war.enemies", "value": ["ZZZ"]}]}, f)
        with open(os.path.join(pdir, "journal.jsonl"), "w") as f:
            f.write("\n".join(json.dumps(r) for r in rows) + "\n")
        summary = ru.replay(run, out)
        got = {json.loads(l)["update"]: json.loads(l) for l in open(os.path.join(out, "updates.jsonl"))}
        self.assertTrue(got[1]["new"].startswith("called"))                 # value 2 at an empty hour
        self.assertTrue(got[2]["new"].startswith("retried"))
        self.assertEqual(got[3]["new"], "applied 1 of 2 ops; repair round for 1")
        self.assertIn("strategy key", got[3]["refused"][0]["why"])
        self.assertEqual(summary["ops_applied"], 1)


if __name__ == "__main__":
    unittest.main()
