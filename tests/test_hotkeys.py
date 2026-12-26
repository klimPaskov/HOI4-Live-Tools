"""Bindings are resolved from the active game. Cached observations never supply keys."""

import json
from pathlib import Path
from tempfile import TemporaryDirectory
from types import SimpleNamespace
import unittest
from unittest.mock import patch
from zipfile import ZipFile

from hoi4_live import hotkeys
from hoi4_live.hotkey_files import catalogue_id, chord, discover


def write(path, text):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text, encoding="utf-8")
    return path


def gui(*buttons):
    return 'guiTypes = { containerWindowType = { name = "topbar"\n' + "".join(
        'buttonType = { name = "%s" %s }\n' % b for b in buttons) + "} }"


class Shortcuts(unittest.TestCase):
    def setUp(self):
        tmp = TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        root = Path(tmp.name)
        self.game, self.user, self.cache = root / "game", root / "user", root / "cache"
        self.user.mkdir()
        self.version = write(self.game / "launcher-settings.json", '{"version":"beta build 1"}')
        self.gui = write(self.game / "interface/topbar.gui",
                         gui(("politics", 'shortcut = "q"'), ("tech", "keybind = research_open")))
        write(self.game / "keybinds/default.txt", 'research_open = { primary = "W" secondary = "R" }')
        self.pressed = []
        self.session = SimpleNamespace(
            cfg=SimpleNamespace(game_dir=self.game, user_dir=self.user),
            input=SimpleNamespace(key=self.pressed.append), window=SimpleNamespace(pid=31))
        cache = patch.object(hotkeys, "cache_dir", return_value=self.cache)
        cache.start()
        self.addCleanup(cache.stop)

    def resolve(self, action="tech"):
        return hotkeys.resolve(self.session, "topbar", action, fallback_key="w")

    def try_key(self, result):
        return hotkeys.try_action(self.session, "topbar", "tech", lambda: result)

    def test_selected_player_profile_replaces_all_slots_and_empty_is_binding(self):
        write(self.game / "keybind_profiles/custom.txt", 'research_open = { primary = "ctrl+w" }')
        self.assertEqual(self.resolve(), "w")
        write(self.user / "settings.txt", "keybind_profile = custom")
        self.assertEqual(self.resolve(), "ctrl+w")
        write(self.user / "keybind_profiles/custom.txt", 'research_open = { primary = "" }')
        hotkeys.invalidate(self.session)
        self.assertIsNone(self.resolve())
        self.assertFalse(self.try_key(True))
        self.assertEqual(self.pressed, [])

    def test_mod_layers_replace_files_and_directories_in_launcher_order(self):
        write(self.user / "mod/a.mod", 'name="A" path="mod/a" replace_path="interface"')
        write(self.user / "mod/a/interface/a.gui", gui(("a", "shortcut=A")))
        write(self.user / "mod/b.mod", 'name="B" version="3" archive="mod/b.zip"')
        with ZipFile(self.user / "mod/b.zip", "w") as archive:
            archive.writestr("interface/a.gui", gui(("b", "shortcut=B")))
        play = write(self.user / "dlc_load.json", '{"enabled_mods":["mod/a.mod","mod/b.mod"]}')
        self.assertEqual([self.resolve(k) for k in ("politics", "a", "b")], [None, None, "b"])
        first = hotkeys.fingerprint(self.session)
        write(play, '{"enabled_mods": ["mod/b.mod","mod/a.mod"]}')
        self.assertEqual([self.resolve(k) for k in ("a", "b")], ["a", None])
        self.assertNotEqual(first, hotkeys.fingerprint(self.session))
        self.assertNotIn(str(self.user), next(self.cache.glob("*.json")).read_text())

    def test_later_unbound_button_overrides_earlier_shortcut(self):
        write(self.game / "interface/zz.gui", gui(("politics", "")))
        self.assertIsNone(self.resolve("politics"))
        self.assertEqual(self.resolve(), "w")

    def test_duplicate_buttons_require_unambiguous_chord(self):
        write(self.gui, gui(("tech", "shortcut=W"), ("tech", "shortcut=R")))
        self.assertFalse(self.try_key(True))
        write(self.gui, gui(("tech", "shortcut=W"), ("tech", "")))
        hotkeys.invalidate(self.session)
        self.assertFalse(self.try_key(True))
        self.assertEqual(self.pressed, [])
        write(self.gui, gui(("tech", "shortcut=W"), ("tech", "shortcut=W")))
        hotkeys.invalidate(self.session)
        self.assertTrue(self.try_key(True))
        self.assertEqual(self.pressed, ["w"])

    def test_failed_primary_never_replayed_by_same_call(self):
        self.assertFalse(self.try_key(False))
        self.assertEqual(self.pressed, ["w"])
        self.assertEqual(self.resolve(), "r")
        self.assertTrue(self.try_key(True))
        self.assertEqual(self.pressed, ["w", "r"])
        self.session.window.pid += 1
        self.assertEqual(self.resolve(), "r")
        write(self.gui, gui(("tech", "shortcut=F2")))
        with patch.object(hotkeys.time, "monotonic", return_value=10**12):
            self.assertEqual(self.resolve(), "f2")
        self.assertEqual(self.pressed, ["w", "r"])

    def test_carry_engine_checks_only_for_identical_game(self):
        self.assertFalse(hotkeys.try_action(self.session, "@engine", "menu", lambda: False, fallback_key="esc"))
        self.assertEqual(hotkeys.resolve(self.session, "@engine", "menu", fallback_key="esc"), "esc")
        self.assertTrue(hotkeys.try_action(self.session, "@engine", "menu", lambda: True, fallback_key="esc"))
        hotkeys.invalidate(self.session)
        write(self.version, '{"version":"beta build 22"}')
        self.assertEqual(hotkeys.resolve(self.session, "@engine", "menu", fallback_key="esc"), "esc")
        self.assertEqual(len(list(self.cache.glob("*.json"))), 2)

    def test_invalid_cache_never_directs_input(self):
        catalogue, _ = discover(self.game, self.user)
        target = self.cache / (catalogue_id(catalogue) + ".json")
        write(target, "broken")
        self.assertEqual(self.resolve(), "w")
        saved = json.loads(target.read_text())
        for row in saved["entries"]:
            row.update(key="X", result="verified", last_checked=1)
        for invalid in [saved, {**saved, "game_version": []}, {**saved, "schema": 42}]:
            write(target, json.dumps(invalid))
            hotkeys.invalidate(self.session)
            self.assertEqual(self.resolve(), "w")
        self.assertFalse(self.pressed)

    def test_session_private_rows_do_not_reach_disk(self):
        catalogue, files = discover(self.game, self.user)
        row = next(r for r in catalogue["entries"] if r["action"] == "tech")
        row.update(own=True, key="Z", raw="Z")
        row["source"]["kind"] = "test"
        self.session._test_hotkeys = hotkeys.Active(catalogue, files)
        self.assertTrue(self.try_key(True))
        self.assertEqual(self.pressed, ["z"])
        self.assertFalse(self.cache.exists())
        del self.session._test_hotkeys
        self.assertEqual(self.resolve(), "w")

    def test_reserved_and_unknown_keys_cannot_be_sent(self):
        for raw in ("alt+f4", "ctrl+escape", "alt+tab", "ctrl+ctrl+w", "meta+w", "ctrl+", "bad"):
            self.assertEqual(chord(raw), (None, []), raw)
        self.assertEqual(chord("SHIFT+Control+Page_Down"), ("PAGEDOWN", ["ctrl", "shift"]))
        write(self.user / "dlc_load.json", '{"enabled_mods": ["../outside.mod"]}')
        self.assertIsNone(self.resolve())
        self.assertFalse(self.pressed)
