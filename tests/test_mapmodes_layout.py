"""The map mode panel's layout read from interface files (invented files, no game data)."""

import os
import tempfile
import unittest
from types import SimpleNamespace
from unittest import mock

import helpers  # noqa: F401
from hoi4_live.game import mapmodes_layout, mapview

VANILLA_LIKE = """
guiTypes = {
	containerWindowType = {
		name = "MapmodesInterface_Ingame"
		position = { x=-600 y=-200 }
		size = { width=300 height=30 }
		Orientation = lower_RIGHT
		buttonType = { name = "other" position = { x=1 y=1 } shortcut = "ctrl+f" }
		containerWindowType = {
			name = "big_column"
			buttonType = { name = "b1" position = { x=500 y=40 } shortcut = "F1" }
			buttonType = { name = "b2" position = { x=500 y=90 } shortcut = "F2" }
			buttonType = { name = "b3" position = { x=500 y=140 } shortcut = "F3" }
		}
		buttonType = { name = "s4" position = { x=550 y=40 } shortcut = "F4" }
	}
}
"""
MOVED = """
guiTypes = {
	containerWindowType = {
		name = "MapmodesInterface_Ingame"
		position = { x=20 y=300 }
		orientation = "UPPER_LEFT"
		containerWindowType = {
			name = "col"
			position = { x=10 y=5 }
			buttonType = { name = "b1" position = { x=0 y=0 } shortcut = "F1" }
			buttonType = { name = "b2" position = { x=0 y=50 } shortcut = "F2" }
		}
	}
}
"""


def write(base, text):
    d = os.path.join(base, "interface")
    os.makedirs(d, exist_ok=True)
    with open(os.path.join(d, "mapmodes_interface.gui"), "w", encoding="utf-8") as f:
        f.write(text)
    return base


class LayoutTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory(prefix="hoi4live_mm_")
        self.addCleanup(self.tmp.cleanup)
        self.game = write(os.path.join(self.tmp.name, "game"), VANILLA_LIKE)
        self.mod = write(os.path.join(self.tmp.name, "mod"), MOVED)

    def test_the_game_file_is_read(self):
        lay = mapmodes_layout.read(self.game)
        self.assertEqual((lay["orientation"], lay["position"]), ("lower_right", (-600, -200)))
        self.assertEqual(lay["buttons"], {"F1": (500, 40), "F2": (500, 90), "F3": (500, 140), "F4": (550, 40)})
        self.assertEqual(mapmodes_layout.origin(lay, 1920, 1080), (1320, 880))

    def test_a_mod_file_wins_and_container_offsets_add_up(self):
        lay = mapmodes_layout.read(self.game, [self.mod])
        self.assertEqual(lay["buttons"], {"F1": (10, 5), "F2": (10, 55)})
        self.assertEqual(mapmodes_layout.origin(lay, 1920, 1080), (20, 300))

    def test_a_mod_without_the_file_falls_back_to_the_game(self):
        empty = os.path.join(self.tmp.name, "empty")
        os.makedirs(empty)
        self.assertEqual(mapmodes_layout.read(self.game, [empty])["position"], (-600, -200))

    def test_nothing_readable_gives_none(self):
        self.assertIsNone(mapmodes_layout.read(os.path.join(self.tmp.name, "none")))
        bad = write(os.path.join(self.tmp.name, "bad"), "guiTypes = { containerWindowType = { name = \"x\" } }")
        self.assertIsNone(mapmodes_layout.read(bad))


class CalibrateTests(unittest.TestCase):
    def session(self, tmp, game, user_dir):
        cfg = SimpleNamespace(game_dir=game, user_dir=user_dir, artifacts_dir=os.path.join(tmp, "art"))
        return SimpleNamespace(cfg=cfg, window=SimpleNamespace(size=lambda: (1920, 1080)))

    def test_buttons_are_probed_where_the_interface_file_puts_them(self):
        with tempfile.TemporaryDirectory(prefix="hoi4live_mm_") as tmp:
            game = write(os.path.join(tmp, "game"), VANILLA_LIKE)
            s = self.session(tmp, game, os.path.join(tmp, "user"))
            seen = []

            def title(session, x, y):
                seen.append((x, y))
                return None
            with mock.patch.object(mapview, "_mode_title", side_effect=title):
                mapview.calibrate_modes(s, force=True)
            self.assertIn((1320 + 500 + 18, 880 + 36), seen)           # first probe of the big column
            self.assertTrue(any(x == 1320 + 550 + 9 and y == 880 + 40 + 9 for x, y in seen))   # F4

    def test_without_any_file_the_vanilla_constants_are_kept(self):
        with tempfile.TemporaryDirectory(prefix="hoi4live_mm_") as tmp:
            s = self.session(tmp, os.path.join(tmp, "nogame"), os.path.join(tmp, "user"))
            seen = []
            with mock.patch.object(mapview, "_mode_title", side_effect=lambda se, x, y: seen.append((x, y))):
                mapview.calibrate_modes(s, force=True)
            self.assertIn((1920 - 631 + 564 + 18, 1080 - 244 + 44), seen)

    def test_a_changed_layout_invalidates_the_cache(self):
        with tempfile.TemporaryDirectory(prefix="hoi4live_mm_") as tmp:
            game = write(os.path.join(tmp, "game"), VANILLA_LIKE)
            s = self.session(tmp, game, os.path.join(tmp, "user"))
            calls = []
            with mock.patch.object(mapview, "_mode_title", side_effect=lambda se, x, y: calls.append(1) or "Terrain"):
                mapview.calibrate_modes(s, force=True)
                n = len(calls)
                mapview.calibrate_modes(s)
                self.assertEqual(len(calls), n)                         # cached
                write(game, MOVED)
                mapview.calibrate_modes(s)
                self.assertGreater(len(calls), n)                       # layout changed: probed again


if __name__ == "__main__":
    unittest.main()
