"""Offline test-only overlays. Child processes below are short-lived Python fixtures."""
import dataclasses
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import time
import unittest
from unittest.mock import patch

from hoi4_live import test_hotkeys as hk
from hoi4_live.hotkey_files import binding, discover
from hoi4_live.platform import current


GUI = '''guiTypes = {
    containerWindowType = {
        name = "topbar"
        # guiButtonType = { name = "menu" shortcut = "b" }
        guiButtonType = { name = "open" shortcut = "a" }
        guiButtonType = { name = "menu" text = "{ # }" }
        containerWindowType = { name = "nested"
            buttonType = { name = "flag" }
        }
    }
}'''
REQUEST = {"screen": "topbar", "action": "menu"}
OTHER = {"screen": "topbar", "action": "flag"}
GUI_NAME = "interface/tabs/topbar.gui"
SILENT = dict(creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0))
ROOT = str(Path(__file__).resolve().parents[1])


def wait_for(predicate):
    deadline = time.monotonic() + 15
    while not predicate():
        if time.monotonic() >= deadline:
            raise AssertionError("The private shortcut watcher did not reach its expected state.")
        time.sleep(0.05)


class TestPrivateHotkeys(unittest.TestCase):
    def test_map_shortcuts_are_temporary_and_only_accept_state_ids(self):
        for action in ("state_0", "state_7 } foo = {", "state_9999999999"):
            with self.assertRaises(ValueError):
                self.stage([dict(screen=hk.PLACES, action=action)])
        lease = self.stage([dict(screen=hk.PLACES, action="state_55", key="shift+j"), REQUEST])
        gui, = self.user.glob("mod/*/interface/hoi4_live_places.gui")
        script, = self.user.glob("mod/*/common/scripted_guis/hoi4_live_places.txt")
        self.assertIn('shortcut = "shift+j"', gui.read_text())
        self.assertIn("state_55_click = { goto_state = 55 }", script.read_text())
        self.assertTrue(lease.close())
        self.assertFalse(gui.exists() or script.exists())

    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.base = Path(tmp.name).resolve()
        self.run = self.base / "run"
        self.run.mkdir()
        self.user = self.run / "profile"
        self.gui = {GUI_NAME: GUI}
        self.catalogue = dict(schema=1, game_version="fixture", mod_set=[], profile="",
                              entries=[binding("topbar", "open", "a", {"kind": "shortcut"})])

    def stage(self, requests=None, **changes):
        args = dict(proof=hk.claim(self.run, self.user), testing=True,
                    catalogue=self.catalogue, gui_files=self.gui,
                    requests=[REQUEST] if requests is None else requests)
        args.update(changes)
        lease = hk.prepare(self.run, self.user, **args)
        self.addCleanup(lease.close)
        return lease

    def child(self):
        proc = subprocess.Popen([sys.executable, "-B", "-c", "import time; time.sleep(45)"], **SILENT)
        self.addCleanup(self.stop, proc)
        return proc

    @staticmethod
    def stop(proc):
        if proc.poll() is None:
            proc.terminate()
        proc.wait(timeout=10)

    def test_inject_unique_unbound_buttons_and_cleanup_on_failed_start(self):
        original = json.dumps(self.catalogue)
        lease = self.stage([REQUEST, dict(OTHER, key="b")])
        self.assertEqual(["C", "B"], [row["key"] for row in lease.entries])
        self.assertEqual(["topbar", "nested", "flag"], lease.entries[1]["path"])
        self.assertTrue(all(row["own"] and row["source"]["kind"] == "test" for row in lease.entries))
        self.assertEqual(original, json.dumps(self.catalogue))
        self.assertEqual(GUI, self.gui[GUI_NAME])
        name = json.loads(lease.playset.read_bytes())["enabled_mods"][-1]
        self.assertEqual(lease.catalogue["mod_set"][-1]["id"], name)
        overlay = self.user / name[:-4] / GUI_NAME
        text = overlay.read_text(encoding="utf-8")
        self.assertEqual(GUI, text.replace(' shortcut = "c" ', "").replace(' shortcut = "b"  ', " "))
        for row in lease.entries:
            self.assertIn('shortcut = "' + row["raw"] + '"', text.splitlines()[row["source"]["line"] - 1])
        self.assertTrue(lease.close())
        self.assertTrue(lease.close())
        self.assertEqual([], list(self.run.iterdir()))

    def test_stage_source_with_relative_and_archive_mods_in_order(self):
        source = self.base / "source"
        local = source / "mod" / "Local Mod"
        local.mkdir(parents=True)
        archive = self.base / "Archive.zip"
        archive.write_bytes(b"fixture")
        playset = source / "dlc_load.json"
        mods = ["mod/Local.mod", "mod/ugc_3.mod"]
        load = dict(disabled_dlcs=["dlc/example.dlc"], enabled_mods=mods)
        playset.write_text(json.dumps(load), encoding="utf-8")
        (source / mods[0]).write_text('name="Local #1"\ntags={"Demo"}\npath="mod/Local Mod" # path=ignored\n',
                                      encoding="utf-8-sig")
        (source / mods[1]).write_text(f'archive="{archive.as_posix()}"', encoding="utf-8")
        first = {p: p.read_bytes() for p in source.rglob("*") if p.is_file()}
        self.catalogue["mod_set"] = [{"id": name, "name": "", "version": ""} for name in mods]
        self.user.mkdir()
        lease = self.stage(source_playset=playset)
        staged = json.loads(lease.playset.read_bytes())
        self.assertEqual(mods, staged["enabled_mods"][:-1])
        self.assertEqual(load["disabled_dlcs"], staged["disabled_dlcs"])
        self.assertIn(f'path="{local.as_posix()}" # path=ignored', (self.user / mods[0]).read_text(encoding="utf-8"))
        self.assertEqual((source / mods[1]).read_bytes(), (self.user / mods[1]).read_bytes())
        save = self.user / "unrelated.sav"
        save.write_bytes(b"game")
        self.assertTrue(lease.close())
        self.assertEqual([save], list(self.user.iterdir()))
        self.assertEqual(first, {p: p.read_bytes() for p in source.rglob("*") if p.is_file()})

    def test_refuse_non_test_bad_claim_ambiguous_bound_unsafe_and_reserved(self):
        for changes in (dict(testing=False), dict(testing=1), dict(proof=None),
                        dict(gui_files={"interface/../oops.gui": GUI}),
                        dict(gui_files={"interface/Z:bad.gui": GUI}),
                        dict(gui_files={GUI_NAME: GUI, "interface/other.gui": GUI}),
                        dict(gui_files={GUI_NAME: GUI.replace('name = "menu"', 'name="menu" keybind=""')}),
                        dict(requests=[REQUEST, REQUEST]), dict(requests=[dict(REQUEST, action="unknown")]),
                        dict(requests=[dict(REQUEST, action="open")]), dict(requests=[]),
                        dict(requests=[dict(REQUEST, key="a")]), dict(requests=[dict(REQUEST, key="alt+f4")]),
                        dict(requests=[dict(REQUEST, key="ctrl+shift+f10")]),
                        dict(requests=[dict(REQUEST, key="win+R")]),
                        dict(requests=[dict(REQUEST, key="shift+ctrl+Z"), dict(OTHER, key="ctrl+shift+z")])):
            with self.subTest(changes=list(changes)), self.assertRaises(ValueError):
                self.stage(**changes)
        self.assertEqual([], list(self.run.iterdir()))
        with self.assertRaises(ValueError):
            hk.claim(self.run, self.base / "profile")
        self.user.mkdir()
        (self.user / "settings.txt").write_bytes(b"preserve")
        with self.assertRaises(ValueError):
            hk.claim(self.run, self.user)

    def test_source_discovery_roundtrip_with_profile_and_mod_override(self):
        game = self.base / "game"
        (game / "interface").mkdir(parents=True)
        (game / "launcher-settings.json").write_text('{"version":"fixture"}', encoding="utf-8")
        (game / "interface" / "topbar.gui").write_text(GUI.replace('name = "menu"', 'name="menu" shortcut="c"'),
                                                       encoding="utf-8")
        source = self.base / "private-source"
        mod = source / "mod" / "Example"
        (mod / "interface").mkdir(parents=True)
        (mod / "interface" / "topbar.gui").write_text(GUI, encoding="utf-8")
        (source / "mod" / "ex.mod").write_text('name="Example" path="mod/Example"', encoding="utf-8")
        playset = source / "dlc_load.json"
        playset.write_text('{"enabled_mods":["mod/ex.mod"]}', encoding="utf-8")
        self.catalogue, self.gui = discover(game, source)
        lease = self.stage([dict(REQUEST, key="ctrl+shift+c")], source_playset=playset)
        rebuilt, _ = discover(game, self.user)
        menu = [row for row in rebuilt["entries"] if row["action"] == "menu"]
        self.assertEqual(1, len(menu))
        self.assertEqual(("C", ["ctrl", "shift"]), (menu[0]["key"], menu[0]["modifiers"]))
        self.assertEqual(lease.entries[0]["source"]["mod"], menu[0]["source"]["mod"])
        lease.close()
        self.assertEqual(GUI, (mod / "interface" / "topbar.gui").read_text(encoding="utf-8"))

    def test_partial_stage_failure_rolls_back(self):
        write = hk._new

        def fail_gui(path, data):
            if path.suffix == ".gui":
                raise OSError("fixture disk error")
            write(path, data)

        with patch.object(hk, "_new", side_effect=fail_gui), self.assertRaises(OSError):
            self.stage()
        self.assertEqual([], list(self.run.iterdir()))

    def test_wrong_incarnation_is_refused_and_live_game_keeps_files(self):
        lease = self.stage()
        proc = self.child()
        identity = current().capture_process_identity(proc.pid)
        with self.assertRaises(ValueError):
            lease.watch(dataclasses.replace(identity, creation_time=identity.creation_time + 1))
        lease.watch(identity, final=False)
        lease.watch(identity)
        self.assertFalse(lease.close())
        self.assertFalse(hk.recover(self.run))
        self.assertTrue(lease.playset.exists())
        self.stop(proc)
        wait_for(lambda: not (self.run / hk._JOURNAL).exists())
        self.assertTrue(lease.close())
        self.assertFalse(self.user.exists())

    def test_recover_native_copy_before_controller_can_report_game_identity(self):
        lease = self.stage()
        user = self.run.parent / "current" / "userdata"
        lease.expect_mirror(user)
        shutil.copytree(self.user, user)
        load = json.loads(lease.playset.read_bytes())
        name = load["enabled_mods"][-1]
        self.assertTrue((user / name).is_file())
        self.assertTrue(lease.close())
        self.assertFalse((user / name).exists())
        self.assertEqual(json.loads((user / "dlc_load.json").read_bytes())["enabled_mods"], [])

    def test_preexisting_native_userdata_is_not_claimed(self):
        lease = self.stage()
        user = self.run.parent / "current" / "userdata"
        user.mkdir(parents=True)
        with self.assertRaises(ValueError):
            lease.expect_mirror(user)

    def test_native_copy_is_detached_after_exit_only(self):
        lease = self.stage()
        proc = self.child()
        lease.watch(current().capture_process_identity(proc.pid))
        user = self.run.parent / "current" / "userdata"
        (user / "mod").mkdir(parents=True)
        name = lease.entries[0]["source"]["mod"]
        shutil.copyfile(lease.playset, user / "dlc_load.json")
        shutil.copyfile(self.user / name, user / name)
        unrelated = user / "mod" / "real.mod"
        unrelated.write_bytes(b"unrelated")
        with self.assertRaises(ValueError):
            lease.mirror(self.user)
        lease.mirror(user)
        self.assertFalse(lease.close())
        self.assertTrue((user / name).is_file())
        self.stop(proc)
        self.assertTrue(lease.close())
        self.assertFalse((user / name).exists())
        self.assertEqual([], json.loads((user / "dlc_load.json").read_bytes())["enabled_mods"])
        self.assertEqual(b"unrelated", unrelated.read_bytes())

    def test_stale_recovery_checks_identity_and_preserves_modified_artifacts(self):
        with patch.object(hk, "_spawn_watcher", return_value=None):
            lease = self.stage()
        proc = self.child()
        lease.watch(current().capture_process_identity(proc.pid))
        self.stop(proc)
        before = lease.playset.read_bytes()
        lease.playset.write_bytes(b"new owner")
        with self.assertRaises(ValueError):
            hk.recover(self.run)
        self.assertEqual(b"new owner", lease.playset.read_bytes())
        lease.playset.write_bytes(before)
        self.assertTrue(hk.recover(self.run))
        self.assertTrue(hk.recover(self.run))
        self.assertFalse(self.user.exists())

    def test_recovery_refuses_a_directory_link_to_an_original(self):
        with patch.object(hk, "_spawn_watcher", return_value=None):
            lease = self.stage()
        staged = self.user / "mod"
        other = self.base / "outside"
        staged.rename(other)
        try:
            try:
                staged.symlink_to(other, target_is_directory=True)
            except OSError:
                self.skipTest("directory symlinks require a Windows privilege")
            with self.assertRaises(ValueError):
                lease.close()
            self.assertTrue(any(other.glob("*.mod")))
        finally:
            if staged.is_symlink():
                staged.unlink()
            other.rename(staged)

    def test_independent_watcher_after_controller_crash(self):
        # The controller owns a lease on a harmless Python process. The watcher
        # must outlive the controller and wait for that exact process to exit.
        proc = self.child()
        code = """
import os, sys
from pathlib import Path
from hoi4_live import test_hotkeys as hk
root = Path(sys.argv[1])
user = root / 'profile'
lease = hk.prepare(root, user, proof=hk.claim(root,user), testing=True,
                   catalogue=dict(schema=1, mod_set=[], entries=[]),
                   gui_files={'interface/demo.gui': 'windowType={name=menu buttonType={name=test}}'},
                   requests=[dict(screen='menu',action='test')])
lease.watch(hk.current().capture_process_identity(int(sys.argv[2])))
os._exit(37)
"""
        result = subprocess.run([sys.executable, "-B", "-c", code, str(self.run), str(proc.pid)],
                                cwd=ROOT, timeout=20, **SILENT)
        self.assertEqual(37, result.returncode)
        self.assertFalse(hk.recover(self.run))
        self.assertTrue((self.user / "dlc_load.json").exists())
        self.stop(proc)
        wait_for(lambda: not (self.run / hk._JOURNAL).exists())
        self.assertFalse(self.user.exists())


if __name__ == "__main__":
    unittest.main()
