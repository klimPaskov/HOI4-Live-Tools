"""The installed Linux entry needs neither a handwritten display identity nor a mutable playset."""

import json
import os
from pathlib import Path
import socket
import struct
import sys
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch

from hoi4_live.platform import linux_start


@unittest.skipUnless(sys.platform == "linux", "Linux local X display and permissions")
class StartTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.exe = self.root / "hoi4"
        self.exe.touch()
        self.user = self.root / "my mods"
        self.user.mkdir()
        self.cfg = SimpleNamespace(game_exe=self.exe, user_dir=self.user)
        self.playset = self.user / "dlc_load.json"
        self.playset.write_text('{"enabled_mods":["mod/check.mod"]}')

    def test_display_uses_the_peer_not_an_environment_pid(self):
        auth = self.root / "authority"
        auth.touch(mode=0o600)
        env = {"DISPLAY": ":74.0", "XAUTHORITY": str(auth)}
        with patch.object(socket, "socket") as sock:
            peer = sock.return_value.__enter__.return_value
            peer.getsockopt.return_value = struct.pack("3i", os.getpid(), os.getuid(), os.getgid())
            actual = linux_start.display_settings(env)
            peer.connect.assert_called_once_with("/tmp/.X11-unix/X74")
            self.assertEqual(actual["server"]["pid"], os.getpid())
            self.assertTrue(actual["server"]["start_ticks"].isdigit())
            self.assertEqual(actual["xauthority"], str(auth))
            peer.getsockopt.return_value = struct.pack("3i", os.getpid(), os.getuid() + 1, os.getgid())
            with self.assertRaises(ValueError):
                linux_start.display_settings(env)
        with self.assertRaises(ValueError):
            linux_start.display_settings(dict(env, DISPLAY="host:74"))

    @patch.object(linux_start, "display_settings", return_value={"number": 74})
    def test_only_a_test_launch_can_use_a_temporary_last_mod(self, _display):
        (self.root / "launcher-settings.json").write_text('{"version":"fixture"}')
        (self.root / "interface").mkdir()
        (self.root / "interface/test.gui").write_text(
            'guiTypes = { containerWindowType = { name = "panel" buttonType = { name = "inspect" } } }')
        (self.user / "settings.txt").write_text('keybind_profile="mine"')
        (self.user / "keybind_profiles").mkdir()
        profile = self.user / "keybind_profiles/mine.txt"
        profile.write_text('research_open = { primary="a" }')
        self.playset.write_text('{"enabled_mods":[]}')
        request = self.root / "keys.json"
        request.write_text('[{"screen":"panel","action":"inspect","key":"shift+j"}]')

        def verify(command, env, data, lease):
            self.assertEqual(env["HOI4_TEST_MODE"], "1")
            self.assertEqual(data["keybind_profile_seed"], str(profile))
            self.assertEqual(data["playset"], str(lease.playset))
            self.assertEqual(lease.entries[0]["raw"], "shift+j")
            self.assertEqual(len(json.loads(lease.playset.read_text())["enabled_mods"]), 1)
            self.assertEqual(json.loads(Path(command[2]).read_text()), data)
            return 0

        with self.assertRaises(ValueError):
            linux_start.start(self.root, hotkey_file=request)
        with patch.object(linux_start, "installed_binary", return_value="/runtime"), \
                patch.object(linux_start.config, "load", return_value=self.cfg), \
                patch.object(linux_start.hotkeys, "cache_dir", return_value=self.root / "cache"), \
                patch.object(linux_start, "_supervise", side_effect=verify) as supervise:
            self.assertEqual(linux_start.start(self.root, testing=True, hotkey_file=request), 0)
            supervise.assert_called_once()
        self.assertEqual(self.playset.read_text(), '{"enabled_mods":[]}')
        self.assertEqual(list((self.root / "run").glob("test-keys-*")), [])

    @patch.object(linux_start, "display_settings", return_value={"number": 74})
    def test_start_keeps_the_playset_previous_saves_and_one_stable_endpoint(self, _display):
        previous = self.root / "run" / "current"
        previous.parent.mkdir(mode=0o700)
        previous.mkdir(mode=0o700)
        (previous / "save").write_text("mine")

        def verify(command, env):
            self.assertEqual(command[:2], ["/runtime", "--serve"])
            path = Path(command[2])
            self.assertEqual(path.stat().st_mode & 0o077, 0)
            data = json.loads(path.read_text())
            self.assertEqual(data["playset"], str(self.playset))
            self.assertEqual(data["run_directory"], str(previous))
            self.assertFalse(previous.exists())
            self.assertTrue(data["without_steam_client"])
            self.assertEqual(env["HOI4_TEST_MODE"], "1")
            return 0

        with patch.object(linux_start, "installed_binary", return_value="/runtime"), \
                patch.object(linux_start.config, "load", return_value=self.cfg), \
                patch.object(linux_start.subprocess, "call", side_effect=verify):
            self.assertEqual(linux_start.start(self.root, testing=True), 0)
        self.assertEqual(next(previous.parent.glob("previous-*/save")).read_text(), "mine")
        self.assertEqual(json.loads(self.playset.read_text())["enabled_mods"], ["mod/check.mod"])
        self.assertNotIn("playset", linux_start.launch_settings(self.root, self.cfg, None, True))
        with self.assertRaises(ValueError):
            linux_start.launch_settings(self.root, self.cfg, self.user / "missing", False)
