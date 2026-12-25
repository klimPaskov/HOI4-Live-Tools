"""Save metadata must belong to this run before it is called current."""
import os
from pathlib import Path
import tempfile
import time
from types import SimpleNamespace
import unittest
from unittest import mock

import helpers  # noqa: F401
from hoi4_live.game import gamemode


class GameModeFreshnessTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.session = SimpleNamespace(cfg=SimpleNamespace(saves_dir=self.tmp.name))
        self.path = Path(self.tmp.name) / "old.hoi4"
        self.path.write_text('HOI4txt\nplayer="GER"\ndifficulty="normal"\n ironman=1\n')

    def test_recent_save_before_launch_is_not_current(self):
        self.assertFalse(gamemode.current(self.session)["known"])
        gamemode.begin_run(self.session, time.time())
        self.assertFalse(gamemode.current(self.session)["known"])

    def test_equal_timestamp_prelaunch_save_is_not_current(self):
        written = os.path.getmtime(self.path)
        gamemode.begin_run(self.session, written)
        with mock.patch.object(gamemode.time, 'time', return_value=written + 1):
            self.assertFalse(gamemode.current(self.session)["known"])

    def test_unavailable_prelaunch_inventory_requires_verified_binding(self):
        with mock.patch.object(gamemode.os, 'scandir', side_effect=PermissionError):
            gamemode.begin_run(self.session, time.time() - 10)
        self.assertFalse(gamemode.current(self.session)["known"])
        gamemode.bind_save(self.session, str(self.path))
        self.assertTrue(gamemode.current(self.session)["known"])

    def test_new_save_is_evidence_but_new_campaign_clears_it(self):
        gamemode.begin_run(self.session, time.time() - 10)
        self.path.write_text('HOI4txt\nplayer="GER"\ndifficulty="normal"\n ironman=1\n# written after launch\n')
        now = time.time() - 1
        os.utime(self.path, (now, now))
        result = gamemode.current(self.session)
        self.assertTrue(result["known"])
        result["ironman"] = False
        self.assertTrue(gamemode.current(self.session)["ironman"])
        gamemode.begin_run(self.session)
        self.assertFalse(gamemode.current(self.session)["known"])

    def test_verified_load_can_bind_old_file_and_detect_replacement(self):
        old = time.time() - 24 * 3600
        os.utime(self.path, (old, old))
        gamemode.begin_run(self.session)
        gamemode.bind_save(self.session, str(self.path))
        self.assertEqual(gamemode.current(self.session)["source"], "verified_save_or_load")
        self.path.write_text('HOI4txt\nplayer="POL"\n')
        os.utime(self.path, (old, old))
        self.assertFalse(gamemode.current(self.session)["known"])

    def test_missing_save_or_future_timestamp_is_unknown(self):
        gamemode.begin_run(self.session, time.time() - 10)
        future = time.time() + 100
        os.utime(self.path, (future, future))
        self.assertFalse(gamemode.current(self.session)["known"])
        self.path.unlink()
        self.assertFalse(gamemode.current(self.session)["known"])

    def test_windows_save_written_between_coarse_ticks_keeps_the_strict_time_bounds(self):
        import ctypes
        # The old Windows wall clock still reports the start of this tick.
        # The load, a pre-load file and an autosave have distinct file times.
        tick = 1_772_000_000
        fine_ms = 6

        def precise_clock(pointer):
            ticks = (tick + 11_644_473_600) * 10_000_000 + fine_ms * 10_000
            ctypes.cast(pointer, ctypes.POINTER(ctypes.c_uint64))[0] = ticks

        kernel = mock.Mock()
        kernel.GetSystemTimePreciseAsFileTime.side_effect = precise_clock
        win = SimpleNamespace(platform="win32", version_info=(3, 9))
        with mock.patch.object(gamemode, "sys", win, create=True), \
                mock.patch.object(gamemode.time, "time", return_value=tick), \
                mock.patch.object(ctypes, "windll", SimpleNamespace(kernel32=kernel), create=True):
            gamemode.begin_run(self.session, tick - 30)
            os.utime(self.path, (tick - 10, tick - 10))
            gamemode.bind_save(self.session, str(self.path))
            auto = self.path.with_name("autosave.hoi4")
            auto.write_text('HOI4txt\nplayer="POL"\n')
            def current_at(ms):
                stamp = tick + ms / 1000
                os.utime(auto, (stamp, stamp))
                return gamemode.current(self.session, prefer_newer=True).get("player")

            fine_ms = 12
            self.assertEqual(current_at(4), "GER")
            self.assertEqual(current_at(10), "POL")
            self.assertEqual(current_at(14), "GER")
            self.session._game_mode_save = None
            self.assertIsNone(current_at(14))
            self.assertEqual(current_at(10), "POL")

    def test_torn_read_is_rejected(self):
        gamemode.begin_run(self.session, time.time() - 10)
        self.path.write_text('HOI4txt\nplayer="GER"\n# new save\n')
        now = time.time() - 1
        os.utime(self.path, (now, now))
        original = gamemode.read_header
        def changed(path):
            result = original(path)
            self.path.write_text('HOI4txt\nplayer="POL"\n')
            return result
        with mock.patch.object(gamemode, "read_header", side_effect=changed):
            self.assertFalse(gamemode.current(self.session)["known"])


if __name__ == "__main__":
    unittest.main()
