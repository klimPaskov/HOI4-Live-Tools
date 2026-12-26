"""Exercise Windows junctions and process ownership with a fixture, without launching a game."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time
from types import SimpleNamespace
import unittest
from unittest.mock import patch

from hoi4_live import hotkeys
from hoi4_live.errors import ToolError
from hoi4_live.platform import current, windows_shortcuts as win


class FixtureConfig(dict):
    @property
    def logs_dir(self):
        return str(Path(self.user_dir) / "logs")


@unittest.skipUnless(os.name == "nt", "Windows launcher and directory junctions")
class WindowsShortcutTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        root = Path(tmp.name).resolve()
        game, user = root / "installed", root / "original"
        (game / "interface").mkdir(parents=True)
        (game / "interface" / "test.gui").write_text(
            'guiTypes = { containerWindowType = { name = "panel" buttonType = { name = "toggle" } } }')
        (game / "hoi4.exe").write_bytes(b"fixture")
        (game / "launcher-settings.json").write_text(json.dumps({"version": "fixture", "gameDataPath": str(user)}))
        (game / "unrelated").write_bytes(b"private")
        (user / "keybind_profiles").mkdir(parents=True)
        (user / "keybind_profiles" / "custom.txt").write_text('research_open = { primary = "w" }')
        (user / "settings.txt").write_text('keybind_profile = "custom"')
        (user / "dlc_load.json").write_text('{"enabled_mods":[]}')
        self.original = {p: p.read_bytes() for p in root.rglob("*") if p.is_file()}
        self.cfg = FixtureConfig(window={"process_name": "hoi4.exe"}, launch={"args": []})
        self.cfg.game_dir, self.cfg.user_dir, self.cfg.artifacts_dir = str(game), str(user), str(root / "output")
        self.s = SimpleNamespace(mode="test", cfg=self.cfg, logs=object(), platform=current(),
                                 window=SimpleNamespace(find=lambda: False))
        self.args = dict(debug=False, test_hotkeys=[dict(screen="panel", action="toggle", key="shift+j")])
        for p in (patch.object(win.process, "running_pids", return_value=[]),
                  patch.object(hotkeys, "cache_dir", return_value=root / "cache")):
            p.start()
            self.addCleanup(p.stop)
        self.addCleanup(win.finish, self.s)

    def assert_original(self):
        self.assertIs(self.cfg, self.s.cfg)
        self.assertEqual(self.original, {p: p.read_bytes() for p in self.original})
        self.assertIsNone(self.s._test_hotkeys)

    def test_abort_rolls_back_the_private_image_and_preserves_the_players_profile(self):
        run = win.Run(self.s, self.args)
        folder, profile = Path(self.s.cfg.game_dir), Path(self.s.cfg.user_dir)
        self.assertEqual((folder / "interface").resolve(), Path(self.cfg.game_dir) / "interface")
        self.assertFalse((folder / "unrelated").exists())
        self.assertFalse((folder / "hoi4.exe").samefile(Path(self.cfg.game_dir) / "hoi4.exe"))
        self.assertEqual(json.loads((folder / win._SETTINGS).read_text())["gameDataPath"], profile.as_posix())
        self.assertTrue((profile / "keybind_profiles" / "custom.txt").is_file())
        self.assertEqual(hotkeys.resolve(self.s, "panel", "toggle"), "shift+j")
        self.assertTrue(run.lease.playset.is_file())
        (profile / "keep.save").write_bytes(b"saved during this run")
        self.assertTrue(win.finish(self.s))
        self.assertFalse(folder.exists())
        self.assertFalse(run.lease.playset.exists())
        self.assertEqual((profile / "keep.save").read_bytes(), b"saved during this run")
        self.assert_original()

    def test_watcher_cleans_only_after_the_tracked_child_dies(self):
        run = win.Run(self.s, self.args)
        folder = Path(self.s.cfg.game_dir)
        with subprocess.Popen([sys.executable, "-B", "-c", "import time; time.sleep(20)"],
                              creationflags=subprocess.CREATE_NO_WINDOW) as child:
            try:
                run.lease.watch(current().capture_process_identity(child.pid))
                self.assertFalse(win.finish(self.s))
                self.assertTrue(folder.is_dir() and run.lease.playset.is_file())
                from hoi4_live.tools import session_tools
                with patch.object(session_tools, "_launch") as launch:
                    with self.assertRaisesRegex(ToolError, "still using"):
                        session_tools.hoi4_launch(self.s, {})
                    launch.assert_not_called()
            finally:
                child.terminate()
        deadline = time.monotonic() + 10
        while run.lease.playset.exists() and time.monotonic() < deadline:
            time.sleep(.1)
        self.assertFalse(run.lease.playset.exists())
        self.assertFalse(folder.exists())
        self.assertTrue(win.finish(self.s))
        self.assert_original()

    def test_no_test_launch_in_play_or_over_an_existing_game(self):
        self.s.mode = "play"
        with self.assertRaises(ToolError):
            win.Run(self.s, self.args)
        self.s.mode = "test"
        self.s.window.find = lambda: True
        with self.assertRaises(ToolError):
            win.Run(self.s, self.args)
        self.assertFalse(Path(self.cfg.artifacts_dir).exists())
