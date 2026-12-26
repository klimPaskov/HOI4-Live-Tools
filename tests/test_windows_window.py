"""Windows window discovery after the bound game exits (seen live on 1.19.4.1: a relaunch in the same server
failed with "owned process has exited")."""
import sys
import unittest
from collections import namedtuple
from unittest.mock import Mock, patch

from hoi4_live.errors import ToolError

Identity = namedtuple("Identity", "pid creation_time executable_path")
OLD = Identity(41, 1000, r"C:\games\hoi4.exe")
NEW = Identity(52, 2000, r"C:\games\hoi4.exe")


class Exited(RuntimeError):
    pass


@unittest.skipUnless(sys.platform == "win32", "Windows window backend")
class ExitedGameTests(unittest.TestCase):
    def setUp(self):
        from hoi4_live.platform.windows_window import GameWindow
        self.backend = Mock()
        self.window = GameWindow(process_backend=self.backend, expected_identity=OLD)
        self.win32 = patch("hoi4_live.platform.windows_window.win32").start()
        self.addCleanup(patch.stopall)
        self.win32.find_processes.return_value = []
        self.win32.enum_windows.return_value = []

    def test_exited_bound_process_has_no_window_and_is_forgotten(self):
        self.backend.capture_process_identity.side_effect = Exited("owned process has exited")
        self.win32.pid_alive.return_value = False
        self.assertIsNone(self.window.find())
        self.assertIsNone(self.window.pid)
        self.window.bind_identity(NEW)        # a relaunch can bind its new process
        self.assertEqual(self.window.pid, NEW.pid)

    def test_live_process_that_cannot_be_verified_still_fails(self):
        self.backend.capture_process_identity.side_effect = Exited("access denied")
        self.win32.pid_alive.return_value = True
        with self.assertRaises(Exited):
            self.window.find()

    def test_reused_pid_is_still_refused(self):
        self.backend.capture_process_identity.return_value = Identity(41, 9999, OLD.executable_path)
        with self.assertRaisesRegex(ToolError, "identity changed"):
            self.window.find()

    def test_only_the_current_games_clean_debug_log_can_close(self):
        self.window.find = Mock(return_value=12)
        self.win32.find_processes.return_value = [50]
        self.win32.window_pid.side_effect = lambda h: h
        titles = {50: "error.log - Notepad", 51: "error.log - Notepad"}
        self.win32.window_text.side_effect = titles.get
        self.win32.enum_windows.return_value = [50, 51]
        self.backend.capture_process_identity.side_effect = lambda pid: (
            OLD if pid == OLD.pid else Identity(50, 2000, r"C:\Windows\notepad.exe"))
        self.assertEqual(self.window.close_notepad_logs(), [titles[50]])
        self.win32.find_processes.assert_called_once_with("notepad.exe", parent_pid=OLD.pid)
        self.win32.post_close.assert_called_once_with(50)
        titles[50] = "*error.log - Notepad"
        self.assertEqual(self.window.close_notepad_logs(only=50), [])
        self.win32.post_close.assert_called_once()

    @patch("hoi4_live.platform.windows_window.time")
    def test_notification_waits_without_input_and_rechecks_the_window(self, clock):
        self.window.pin = False
        self.window.require = Mock(return_value=12)
        self.win32.window_text.return_value = "New notification"
        self.win32.foreground.side_effect = [20, 20, 12, 12]
        clock.monotonic.side_effect = [0, 0, 12]
        self.window.ensure_foreground()
        self.win32.focus.assert_not_called()
        self.assertEqual(self.window.require.call_count, 3)
        self.win32.foreground.side_effect = [20]
        clock.monotonic.side_effect = [0, 20]
        with self.assertRaisesRegex(ToolError, "still in front"):
            self.window.ensure_foreground()
        self.win32.focus.assert_not_called()
        self.window.require.side_effect = [12, 13]
        self.win32.foreground.side_effect = [20]
        clock.monotonic.side_effect = [0, 1]
        with self.assertRaisesRegex(ToolError, "window changed"):
            self.window.ensure_foreground()
        self.win32.focus.assert_not_called()


if __name__ == "__main__":
    unittest.main()
