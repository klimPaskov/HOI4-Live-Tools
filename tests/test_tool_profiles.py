"""Tool profiles in tools/list: testing by default, campaign, full; every tool callable by name in every profile."""

import json
import os
import unittest
from unittest import mock

from helpers import make_session

from hoi4_live import tools  # noqa: F401  (registers tools)
from hoi4_live.tools import profiles, registry
from test_protocol import INIT, by_id, run_server

# Python (Windows) server: the testing profile lists the session, test and read tools of a mod-testing run. It grows
# only on purpose: raise this with the reason in the commit.
TESTING_BUDGET = 27000


def size(listing):
    return len(json.dumps(listing, ensure_ascii=False, separators=(",", ":")))


class ToolProfiles(unittest.TestCase):
    def setUp(self):
        profiles.choose(None)
        self.addCleanup(profiles.choose, None)
        patcher = mock.patch.dict(os.environ)
        patcher.start()
        self.addCleanup(patcher.stop)
        os.environ.pop(profiles.ENV, None)

    def test_profile_contents(self):
        testing = {t["name"] for t in profiles.listing("testing")}
        campaign = {t["name"] for t in profiles.listing("campaign")}
        full = {t["name"] for t in profiles.listing("full")}
        self.assertEqual(full, {t.name for t in registry.all_tools()})
        self.assertEqual(testing, profiles.TESTING & full)
        for name in ("hoi4_console", "hoi4_eval_effect", "hoi4_fire_event", "hoi4_logs", "hoi4_screenshot"):
            self.assertIn(name, testing)
            self.assertIn(name, full)
        self.assertNotIn("hoi4_console", campaign)
        self.assertIn("hoi4_army", campaign)
        self.assertNotIn("hoi4_army", testing)

    def test_testing_profile_stays_within_budget(self):
        self.assertLess(size(profiles.listing("testing")), TESTING_BUDGET)
        self.assertLess(size(profiles.listing("testing")), size(profiles.listing("campaign")))
        self.assertLess(size(profiles.listing("campaign")), size(profiles.listing("full")))

    def test_choice_order(self):
        session = make_session()
        self.assertEqual(profiles.active(session)[0], "testing")
        os.environ[profiles.ENV] = "full"
        self.assertEqual(profiles.active(session), ("full", profiles.ENV))
        self.assertEqual(profiles.active(session, "campaign")[0], "campaign")
        profiles.choose("campaign")
        self.assertEqual(profiles.active(session), ("campaign", "hoi4_status"))

    def test_listing_by_profile_and_call_outside_it(self):
        out, _ = run_server([INIT,
                             {"jsonrpc": "2.0", "id": 2, "method": "tools/list"},
                             {"jsonrpc": "2.0", "id": 3, "method": "tools/list", "params": {"profile": "full"}},
                             {"jsonrpc": "2.0", "id": 4, "method": "tools/call",
                              "params": {"name": "hoi4_status", "arguments": {"tools": "military",
                                                                              "describe": ["hoi4_orders"]}}},
                             {"jsonrpc": "2.0", "id": 5, "method": "tools/call",
                              "params": {"name": "hoi4_orders", "arguments": {"bogus": 1}}}])
        r = by_id(out)
        listed = {t["name"] for t in r[2]["result"]["tools"]}
        self.assertNotIn("hoi4_orders", listed)
        self.assertIn("hoi4_orders", {t["name"] for t in r[3]["result"]["tools"]})
        found = r[4]["result"]["structuredContent"]
        self.assertEqual(found["described"]["tools"][0]["name"], "hoi4_orders")
        self.assertIn("hoi4_orders", [e["name"] for e in found["directory"]["by_family"]["military"]])
        # not listed, still known: the call reaches the tool's own argument check, never "unknown tool"
        self.assertNotIn("error", r[5])
        self.assertIn("bogus", json.dumps(r[5]["result"]))


if __name__ == "__main__":
    unittest.main()
