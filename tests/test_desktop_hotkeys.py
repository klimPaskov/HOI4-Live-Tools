"""Verify each shortcut through the screen it controls."""
import unittest
from types import SimpleNamespace
from unittest.mock import Mock, patch

import needs
needs.require_cv2()

from hoi4_live import hotkeys
from hoi4_live.errors import ToolError
from hoi4_live.game import mapview, panels, timectl
from hoi4_live.hotkey_files import binding
from hoi4_live.tools.lowlevel import hoi4_shortcuts


def session(*controls):
    rows = [binding(screen, widget, key, dict(kind="shortcut")) for screen, widget, key in controls]
    return SimpleNamespace(
        _test_hotkeys=hotkeys.Active(dict(entries=rows), {}),
        window=SimpleNamespace(size=lambda: (1920, 1080)), park_cursor=Mock(), input=Mock(),
        calibration={}, sleep=Mock(), grab=Mock(), cfg=SimpleNamespace())


class DesktopKeyTests(unittest.TestCase):
    def test_map_shortcuts_need_a_reference_and_confirmed_arrival_in_this_game(self):
        s = session(("hoi4_live_places", "state_55", "shift+j"))
        row = s._test_hotkeys.catalogue["entries"][0]
        row["own"] = True
        s.mode, s.window.pid = "test", 42
        s._test_hotkeys.catalogue["fingerprint"] = "run"
        marker, arrived = mapview._saved_place(s, 55)
        self.assertFalse(arrived)
        s.input.key.assert_not_called()
        s._place_markers[marker] = (1610, 1010)
        with patch.object(mapview, "camera_on_minimap", side_effect=[(1700, 1050), (1611, 1009)]):
            self.assertEqual(mapview.go_to_id(s, 55)["by"], "shortcut")
        self.assertEqual(row["result"], "verified")
        s.window.pid = 43
        self.assertFalse(mapview._saved_place(s, 55)[1])
        s.window.pid, s.mode = 42, "campaign"
        self.assertEqual(mapview._saved_place(s, 55), (None, False))
        s.input.key.assert_called_once_with("shift+j")

    def test_mod_shortcut_needs_a_confirmed_screen_and_a_new_result(self):
        s = session(("survey", "show_report", "shift+j"))
        s.ocr = Mock()
        frame = lambda text: SimpleNamespace(lines=[SimpleNamespace(text=text)])
        frames = iter([frame("Another panel"), frame("Survey Report"), frame("Survey"), frame("Report")])
        s.ocr.recognize.side_effect = lambda *a, **k: next(frames, frame("Report"))
        args = dict(screen="survey", action="show_report", visible="survey", expect="report", press=True)
        self.assertIn("survey", hoi4_shortcuts(s, {}).data["screens"])
        for _ in range(2):
            with self.assertRaises(ToolError):
                hoi4_shortcuts(s, args)
        s.input.key.assert_not_called()
        self.assertTrue(hoi4_shortcuts(s, args).data["verified"])
        s.input.key.assert_called_once_with("shift+j")
        with self.assertRaises(ToolError):      # already visible: nothing is pressed
            hoi4_shortcuts(s, args)
        s.ocr.recognize.side_effect = lambda *a, **k: frame("Survey")
        with self.assertRaises(ToolError):
            hoi4_shortcuts(s, args)
        self.assertEqual(s.input.key.call_count, 2)
        self.assertEqual(hotkeys.resolve(s, "survey", "show_report"), "shift+j")

    def test_a_slow_game_is_waited_for_and_a_silent_key_stays_usable(self):
        layout = {"orientation": "upper_left", "position": (0, 0), "widgets": {"F1": "x", "F2": "y"},
                  "variants": {"F1": [(1, 2)], "F2": [(1, 40)]}}
        for answer in (1, 3, 6, None):
            with self.subTest(answer=answer):
                s = session((mapview._PANEL, "x", "q"), ("survey", "report", "shift+j"))
                clock = [0.0]

                def sleep(seconds):
                    clock[0] += seconds

                def drawn():
                    return answer is not None and s.input.key.called and clock[0] >= answer

                s.sleep = sleep
                s.ocr = Mock()
                s.ocr.recognize.side_effect = lambda *a, **k: SimpleNamespace(
                    lines=[SimpleNamespace(text="Survey Report" if drawn() else "Survey")])
                with patch.object(mapview, "layout_for", return_value=layout), \
                        patch.object(mapview.time, "sleep", sleep), \
                        patch.object(mapview.mapmodes, "templates", return_value=object()), \
                        patch.object(mapview.mapmodes, "selected", side_effect=lambda *a:
                                     (drawn() or s.input.click.called, (18, 17))), \
                        patch.object(mapview, "calibrate_modes") as tooltips:
                    mapview.set_mode(s, "F1")
                tooltips.assert_not_called()
                s.input.key.assert_called_once_with("q")
                self.assertEqual(s.input.click.called, answer is None)
                s.input.reset_mock()
                clock[0] = 0.0
                args = dict(screen="survey", action="report", visible="survey", expect="report", press=True)
                if answer is None:
                    with self.assertRaises(ToolError):
                        hoi4_shortcuts(s, args)
                else:
                    self.assertTrue(hoi4_shortcuts(s, args).data["verified"])
                    self.assertLess(clock[0], answer + 0.6)
                s.input.key.assert_called_once_with("shift+j")
                self.assertEqual(hotkeys.resolve(s, "survey", "report"), "shift+j")

    def test_research_uses_the_players_key_even_when_the_carrier_is_off_screen(self):
        s = session(("topbar", "technology_button_shortcut", "ctrl+w"))
        with patch.object(panels, "current", return_value=None), patch.object(panels, "dismiss_notices"), \
                patch.object(panels, "wait_panel", return_value="research"), patch.object(panels.time, "sleep"):
            self.assertEqual(panels.open_panel(s, "research"), "research")
        s.input.key.assert_called_once_with("ctrl+w")
        self.assertEqual(s._test_hotkeys.catalogue["entries"][0]["result"], "verified")

    def test_speed_moves_just_one_level_and_never_blindly_resets_the_bar(self):
        s = session(("topbar", "button_speedup", "shift+p"))
        with patch.object(timectl.topbar, "speed_level", side_effect=[4, 5, 5]):
            self.assertEqual(timectl.set_speed(s, 5), 5)
        s.input.key.assert_called_once_with("shift+p")
        s.sleep.assert_called_once_with(.1)
        with patch.object(timectl.topbar, "speed_level", return_value=None), self.assertRaises(ToolError):
            timectl.set_speed(s, 3)
        self.assertEqual(s.input.key.call_count, 1)

    def test_find_honours_a_removed_binding_and_confirms_the_fallback_before_pasting(self):
        s = session((mapview._PANEL, "open_find_view_button", ""))
        seen = object()
        with patch.object(mapview.mapmodes_layout, "click_button", return_value=True) as click, \
                patch.object(mapview, "_find_open", return_value=(True, seen)), patch.object(mapview.time, "sleep"):
            self.assertEqual(mapview._press_find(s), (True, seen))
        click.assert_called_once_with(s, "mapmodes_interface", mapview._PANEL, "open_find_view_button")
        s.input.key.assert_not_called()

    def test_map_slot_uses_the_mod_chord_and_verifies_the_selected_sprite(self):
        s = session((mapview._PANEL, "mapmode_button_5", "ctrl+k"))
        layout = {"orientation": "lower_right", "position": (-600, -200),
                  "widgets": {"F4": "mapmode_button_5"}, "variants": {"F4": [(570, 60)]}}
        off, on = (False, (1900, 949)), (True, (1900, 949))
        with patch.object(mapview, "layout_for", return_value=layout), patch.object(mapview.time, "sleep"), \
                patch.object(mapview.mapmodes, "templates", return_value=object()), \
                patch.object(mapview.mapmodes, "selected", side_effect=[off, on, on]) as selected:
            self.assertEqual(mapview.set_mode(s, "F4"), "F4")
            self.assertEqual(mapview.set_mode(s, "F4"), "F4")
        self.assertEqual(selected.call_args.args[1], [(1890, 940)])
        s.input.key.assert_called_once_with("ctrl+k")
        s.input.click.assert_not_called()
        self.assertEqual(s._test_hotkeys.catalogue["entries"][0]["result"], "verified")

    def test_focused_text_box_makes_a_failed_map_chord_fall_back_to_the_button(self):
        s = session((mapview._PANEL, "x", "q"))
        layout = {"orientation": "upper_left", "position": (0, 0), "widgets": {"F1": "x"},
                  "variants": {"F1": [(1, 2)]}}
        with patch.object(mapview, "layout_for", return_value=layout), \
                patch.object(mapview.mapmodes, "templates", return_value=object()), \
                patch.object(mapview.mapmodes, "selected", side_effect=lambda *a:
                             (s.input.click.called, (18, 17))):
            mapview.set_mode(s, "F1")
        s.input.key.assert_called_once_with("q")
        s.input.click.assert_called_once_with(18, 17)
        self.assertEqual(s._test_hotkeys.catalogue["entries"][0]["result"], "unconfirmed")
