"""Review REVIEW-TESTMODE-1210 finding 8: the Python server is PLAY by default (no test tools, no hidden save
reads), TESTING only when switched on, CAMPAIGN as before."""
import os
import tempfile
import unittest

from hoi4_live import config
from hoi4_live.errors import ModeRefused
from hoi4_live.session import Session, session_mode


class PlayDefault(unittest.TestCase):
    def test_the_mode_is_play_unless_switched(self):
        self.assertEqual(config.DEFAULTS["mode"], "play")
        self.assertEqual(session_mode("play"), "play")
        self.assertEqual(session_mode(None), "play")
        self.assertEqual(session_mode("bogus"), "play")
        self.assertEqual(session_mode("play", "1"), "test")
        self.assertEqual(session_mode("campaign", "0"), "campaign")
        self.assertEqual(session_mode("test"), "test")

    def _session(self, mode):
        d = tempfile.mkdtemp()
        cfg = config.load(overrides={"mode": mode, "artifacts_dir": d,
                                     "lock": {"path": os.path.join(d, "t.lock"), "wait_seconds": 1}})
        return Session(cfg)

    def test_play_refuses_test_tools_and_hidden_save_reads(self):
        old = os.environ.pop("HOI4_TEST_MODE", None)
        try:
            s = self._session("play")
            self.assertEqual(s.mode, "play")
            with self.assertRaises(ModeRefused) as c:
                s.authorize_tool("hoi4_console", {"commands": ["tag"]}, test_only=True)
            self.assertEqual(c.exception.details["error"], "test_mode_required")
            for way in ("HOI4_TEST_MODE=1", "HOI4_LIVE_MODE=test", '"mode": "test" in config.json'):
                self.assertIn(way, str(c.exception))
            with self.assertRaises(ModeRefused) as c:
                s.authorize_tool("hoi4_save_query", {"save": "latest", "query": "get", "path": "countries/SOV"})
            self.assertEqual(c.exception.details["error"], "hidden_by_fog")
            self.assertIsNone(s.authorize_tool("hoi4_save_query", {"save": "latest", "query": "info"}))
            self.assertIsNone(s.authorize_tool("hoi4_overview", {}))
            t = self._session("test")
            self.assertIsNone(t.authorize_tool("hoi4_console", {"commands": ["tag"]}, test_only=True))
            self.assertIsNone(t.authorize_tool("hoi4_save_query", {"query": "get"}))
        finally:
            if old is not None:
                os.environ["HOI4_TEST_MODE"] = old

    def test_each_way_the_refusal_names_switches_test_mode_on(self):
        from unittest import mock
        with tempfile.TemporaryDirectory() as d:
            path = os.path.join(d, "config.json")
            for text, env in (('{"mode": "test"}', {}), ("{}", {"HOI4_LIVE_MODE": "test"}), ("{}", {"HOI4_TEST_MODE": "1"})):
                with open(path, "w", encoding="utf-8-sig") as f:      # as PowerShell writes it
                    f.write(text)
                with mock.patch.dict(os.environ, {"HOI4_LIVE_CONFIG": path, **env}):
                    if "HOI4_TEST_MODE" not in env:
                        os.environ.pop("HOI4_TEST_MODE", None)
                    if "HOI4_LIVE_MODE" not in env:
                        os.environ.pop("HOI4_LIVE_MODE", None)
                    self.assertEqual(Session(config.load()).mode, "test", (text, env))

    def test_the_agent_cannot_switch_play_to_test(self):
        old = os.environ.pop("HOI4_TEST_MODE", None)
        try:
            s = self._session("play")
            with self.assertRaises(ModeRefused) as c:
                s.set_mode("test")
            self.assertEqual(c.exception.details["error"], "mode_change_refused")
            self.assertEqual(s.mode, "play")
            self.assertEqual(s.set_mode("campaign"), "campaign")   # stricter is always allowed
            with self.assertRaises(ModeRefused):
                s.set_mode("test")
        finally:
            if old is not None:
                os.environ["HOI4_TEST_MODE"] = old


if __name__ == "__main__":
    unittest.main()
