"""The owner's admitted principles of an escalation's domain reach the monitor's escalation packet
(hoi4_live/observe/escalation.py). J2c (10 Dec 2026): 20 principles in the lookback digest, 0 in 26 packets.
The principles below are invented."""

import json
import os
import tempfile
import unittest
from unittest import mock

from hoi4_live.observe.escalation import Escalator, principle_domain


class EscalationPrinciples(unittest.TestCase):
    def test_the_domains_principles_are_in_the_packet_and_its_record(self):
        with tempfile.TemporaryDirectory() as tmp:
            learned = os.path.join(tmp, "learned")
            os.makedirs(learned)
            rows = [{"id": "P1", "principle": "an invented land rule", "why": "an invented cause", "domain": "land",
                     "source": "n1", "since": "2026-12-01"},
                    {"id": "P2", "principle": "an invented navy rule", "why": "an invented cause", "domain": "navy",
                     "source": "n2", "since": "2026-12-01"},
                    {"id": "P3", "principle": "an invented strategy rule", "why": "an invented cause",
                     "domain": "strategy", "source": "n3", "since": "2026-12-01"}]
            with open(os.path.join(learned, "principles.jsonl"), "w") as f:
                f.write("\n".join(json.dumps(r) for r in rows) + "\n")
            issue = {"id": "I0001", "key": "army_without_order:Army 2", "code": "army_without_order",
                     "class": "gameplay", "severity": "high", "lane": "war", "text": "army Army 2 has no order",
                     "state": "open"}
            self.assertEqual(principle_domain(issue), "land")
            esc = Escalator(os.path.join(tmp, "out"), live=False)
            with mock.patch.dict(os.environ, {"HOI4_LIVE_LEARNED": learned}):
                rec = esc._send("overdue", issue, "1940.05.13.20", True, "overdue", True)
            self.assertEqual(rec["principles"], ["P1", "P3"])
            with open(os.path.join(tmp, "out", "escalations", "I0001-1940051320.md")) as f:
                packet = f.read()
            self.assertIn("PRINCIPLE P1 [land]", packet)
            self.assertNotIn("P2", packet)


if __name__ == "__main__":
    unittest.main()
