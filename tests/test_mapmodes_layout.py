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
        lay = mapmodes_layout.read(self.game, [{"path": self.mod, "replace_path": []}])
        self.assertEqual(lay["buttons"], {"F1": (10, 5), "F2": (10, 55)})
        self.assertEqual(mapmodes_layout.origin(lay, 1920, 1080), (20, 300))

    def test_a_mod_without_the_file_falls_back_to_the_game(self):
        empty = os.path.join(self.tmp.name, "empty")
        os.makedirs(empty)
        self.assertEqual(mapmodes_layout.read(self.game, [{"path": empty}])["position"], (-600, -200))
        # a mod that replaces the interface folder drops the game's file
        self.assertIsNone(mapmodes_layout.read(self.game, [{"path": empty, "replace_path": ["interface"]}]))

    def test_comments_and_nested_braces_do_not_end_the_window(self):
        text = MOVED.replace('containerWindowType = {\n\t\tname = "Map',
                             '# } position = { x=1 "\n\tcontainerWindowType = {\n\t\ta = { b = { c = "}" } }\n'
                             '\t\tname = "Map')
        lay = mapmodes_layout.parse(text)
        self.assertEqual((lay["position"], len(lay["buttons"])), ((20, 300), 2))

    def test_nothing_readable_gives_none(self):
        self.assertIsNone(mapmodes_layout.read(os.path.join(self.tmp.name, "none")))
        bad = write(os.path.join(self.tmp.name, "bad"), "guiTypes = { containerWindowType = { name = \"x\" } }")
        self.assertIsNone(mapmodes_layout.read(bad))

    def test_an_unparsable_mod_file_gives_no_layout_and_names_the_file(self):
        bad = write(os.path.join(self.tmp.name, "bad"), "guiTypes = { containerWindowType = { name = \"x\" } }")
        lay, reason = mapmodes_layout.read_status(self.game, [{"path": bad, "replace_path": []}])
        self.assertIsNone(lay)                                    # not the game's file: the game shows the mod's
        self.assertIn(os.path.join(bad, "interface", "mapmodes_interface.gui"), reason)
        self.assertEqual(mapmodes_layout.read_status(self.game), (mapmodes_layout.read(self.game), None))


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

    def playset(self, tmp, text):
        """A user folder with one enabled mod holding the given interface file."""
        user = os.path.join(tmp, "user")
        mod = write(os.path.join(tmp, "mod"), text)
        os.makedirs(os.path.join(user, "mod"))
        with open(os.path.join(user, "dlc_load.json"), "w", encoding="utf-8") as f:
            f.write('{"enabled_mods": ["mod/a.mod"]}')
        with open(os.path.join(user, "mod", "a.mod"), "w", encoding="utf-8") as f:
            f.write('name="a"\npath="%s"\n' % mod.replace("\\", "/"))
        return user

    def probe(self, session):
        seen = []
        with mock.patch.object(mapview, "_mode_title", side_effect=lambda se, x, y: seen.append((x, y)) or "Terrain"):
            modes = mapview.calibrate_modes(session, force=True)
        return seen, modes

    def test_an_enabled_mods_file_is_used_and_only_its_buttons_are_probed(self):
        with tempfile.TemporaryDirectory(prefix="hoi4live_mm_") as tmp:
            game = write(os.path.join(tmp, "game"), VANILLA_LIKE)
            s = self.session(tmp, game, self.playset(tmp, MOVED))
            seen, modes = self.probe(s)
            self.assertEqual(seen[0], (20 + 10 + 18, 300 + 1))          # the mod's panel, not the game's
            self.assertEqual(set(modes), {"F1"})                        # no F4..F10 in it: none probed

    def test_main_buttons_in_a_row_are_probed_one_by_one(self):
        row = MOVED.replace("x=0 y=50", "x=60 y=0")
        with tempfile.TemporaryDirectory(prefix="hoi4live_mm_") as tmp:
            s = self.session(tmp, None, self.playset(tmp, row))
            seen, modes = self.probe(s)
            self.assertEqual(seen, [(48, 323), (108, 323)])
            self.assertEqual(set(modes), {"F1", "F2"})

    def test_a_column_maps_each_title_to_its_own_shortcut(self):
        reordered = VANILLA_LIKE.replace('shortcut = "F1"', 'shortcut = "X1"').replace(
            'shortcut = "F2"', 'shortcut = "F1"').replace('shortcut = "F3"', 'shortcut = "F2"').replace(
            'shortcut = "X1"', 'shortcut = "F3"')                 # top to bottom: F3, F1, F2
        titles = {40: "Terrain", 90: "State", 140: "Resources"}
        with tempfile.TemporaryDirectory(prefix="hoi4live_mm_") as tmp:
            s = self.session(tmp, None, self.playset(tmp, reordered))

            def title(session, x, y):
                if x != 1320 + 500 + 18:
                    return None
                return next((t for by, t in titles.items() if 880 + by <= y < 880 + by + 36), None)
            with mock.patch.object(mapview, "_mode_title", side_effect=title):
                modes = mapview.calibrate_modes(s, force=True)
            self.assertEqual(modes, {"F3": "Terrain", "F1": "State", "F2": "Resources"})
            self.assertIsNone(mapview.layout_unknown(s))

    def test_the_vanilla_column_keeps_scan_order(self):
        titles = {40: "Terrain", 90: "State", 140: "Resources"}
        with tempfile.TemporaryDirectory(prefix="hoi4live_mm_") as tmp:
            game = write(os.path.join(tmp, "game"), VANILLA_LIKE)
            s = self.session(tmp, game, os.path.join(tmp, "user"))

            def title(session, x, y):
                if x != 1320 + 500 + 18:
                    return None
                return next((t for by, t in titles.items() if 880 + by <= y < 880 + by + 36), None)
            with mock.patch.object(mapview, "_mode_title", side_effect=title):
                modes = mapview.calibrate_modes(s, force=True)
            self.assertEqual(modes, {"F1": "Terrain", "F2": "State", "F3": "Resources"})

    def test_an_unparsable_enabled_mod_file_is_reported(self):
        with tempfile.TemporaryDirectory(prefix="hoi4live_mm_") as tmp:
            game = write(os.path.join(tmp, "game"), VANILLA_LIKE)
            s = self.session(tmp, game, self.playset(tmp, "guiTypes = { broken"))
            self.assertIsNone(mapview.layout_for(s))
            self.assertIn("mapmodes_interface.gui", mapview.layout_unknown(s))

    def test_an_unknown_orientation_keeps_every_vanilla_constant(self):
        with tempfile.TemporaryDirectory(prefix="hoi4live_mm_") as tmp:
            s = self.session(tmp, None, self.playset(tmp, MOVED.replace("UPPER_LEFT", "CENTER")))
            self.assertIsNone(mapview.layout_for(s))
            self.assertEqual(mapview.origin_for(None, 1920, 1080), (1289, 836))

    def test_stale_button_positions_are_not_clicked(self):
        with tempfile.TemporaryDirectory(prefix="hoi4live_mm_") as tmp:
            game = write(os.path.join(tmp, "game"), VANILLA_LIKE)
            s = self.session(tmp, game, os.path.join(tmp, "user"))
            self.probe(s)
            self.assertIn("F1", mapview._mode_xy(s))
            write(game, MOVED)
            self.assertEqual(mapview._mode_xy(s), {})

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
