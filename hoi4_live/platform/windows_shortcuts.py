"""A Windows test launch owns its launcher settings, game executable and profile.

The Windows game reads gameDataPath even with -userdir. Only installed static data
directories may be junctions. A watcher can retire the private copy after a lost client.
"""
import copy
import json
import os
import stat
import tempfile
from pathlib import Path

from .. import hotkeys, test_hotkeys as keys
from ..errors import ToolError
from ..game import process
from ..game.logs import Logs
from ..hotkey_files import discover

_DATA = frozenset("""
assets browser cef common country_metadata crash_reporter dlc dlc_metadata documentation events gfx history
integrated_dlc interface keybinds keybind_profiles localisation map music pdx_browser pdx_online_assets
portraits previewer_assets script sound tutorial tweakergui_assets
""".split())
_FILES = frozenset("""
hoi4.exe hoi4.exe.manifest icudtl.dat pdxsdk.dll steam_api64.dll steam_appid.txt checksum_manifest.txt
clausewitz_branch.txt clausewitz_rev.txt hoi4_branch.txt hoi4_rev.txt settings-layout.json shaderc.exe
railway_mapicon_bg.dds tut_supply_mapmode_img.png
""".split())
_SETTINGS = "launcher-settings.json"


def _junction(path, target):
    return (path.lstat().st_reparse_tag == stat.IO_REPARSE_TAG_MOUNT_POINT
            and path.resolve(strict=True) == target)


def _image(lease, source):
    import _winapi

    folder = lease.root / "game"
    profile = lease.playset.parent
    settings = json.loads(keys._read(source / _SETTINGS).decode("utf-8-sig"))
    keys._require(isinstance(settings.get("gameDataPath"), str), "Missing launcher gameDataPath.")
    settings["gameDataPath"] = profile.as_posix()
    files = {_SETTINGS: keys._json(settings)}
    directories = []
    for path in source.iterdir():
        name = path.name.casefold()
        if name in _DATA:
            keys._check(path, folder=True)
            directories.append(path.name)
        elif name in _FILES:
            files[path.name] = keys._read(path)
    keys._require("hoi4.exe" in {name.casefold() for name in files}, "Missing Windows executable.")
    folder.mkdir()
    with lease._update() as state:
        state["windows_image"] = dict(directory=keys._check(folder, folder=True), source=str(source),
                                      files={n: keys._digest(v) for n, v in files.items()}, links=directories)
    for name, body in files.items():
        keys._new(folder / name, body)
    for name in directories:
        target = source / name
        _winapi.CreateJunction(str(target), str(folder / name))
        keys._require(_junction(folder / name, target), "Unrecognised private data link.")
    keys._require(process.user_dir_check(str(folder), str(profile)) is None,
                  "The private launcher would use a different profile.")
    return folder


def remove_image(root, image):
    """Unlink only this run's junctions, never visit their contents or remove an unknown file."""
    folder = root / "game"
    if not os.path.lexists(folder):
        return
    keys._require(os.name == "nt" and image["directory"] == keys._check(folder, folder=True),
                  "The private game directory changed.")
    source = Path(image["source"])
    links, files = [], []
    for name in image["links"]:
        keys._require(name.casefold() in _DATA, "Invalid private game link.")
        path = folder / name
        if os.path.lexists(path):
            keys._require(_junction(path, source / name), "The private game link changed.")
            links.append(path)
    for name, digest in image["files"].items():
        keys._require(name.casefold() in _FILES or name == _SETTINGS, "Invalid private game file.")
        path = folder / name
        if os.path.lexists(path):
            keys._require(keys._digest(keys._read(path)) == digest, "The private game file changed.")
            files.append(path)
    for path in links:
        path.rmdir()
    for path in files:
        path.unlink()
    if not any(folder.iterdir()):
        folder.rmdir()


def _seed(user, profile, name):
    # Keep logs and saves with this private profile after the shortcut mod is gone.
    paths = [Path("settings.txt")]
    if name:
        paths.append(Path("keybind_profiles") / (name + ".txt"))
    for rel in paths:
        if (user / rel).is_file():
            dest = profile / rel
            dest.parent.mkdir(exist_ok=True)
            keys._check(dest.parent, folder=True)
            keys._new(dest, keys._read(user / rel))


class Run:
    def __init__(self, session, args):
        if session.mode != "test" or session.platform.name != "windows" or os.name != "nt":
            raise ToolError("Temporary launch shortcuts require Windows TESTING.", {"error": "test_only"})
        cfg = session.cfg
        if (args.get("restart") or args.get("prepare_dlc") or args.get("allow_user_dir_mismatch")
                or getattr(session, "dlc_prepared", False) or getattr(session, "config_session", None)):
            raise ToolError("Use a fresh launch without restart, DLC preparation or a user folder override.")
        launch_args = cfg["launch"]["debug_args" if args["debug"] else "args"]
        if any(str(arg).casefold().startswith("-userdir") for arg in launch_args):
            raise ToolError("Temporary shortcuts need the run's private user folder.")
        if process.running_pids(cfg["window"]["process_name"]) or session.window.find():
            raise ToolError("Temporary shortcuts need a new game process.", {"error": "existing_process"})
        game, user = Path(cfg.game_dir).resolve(strict=True), Path(cfg.user_dir).resolve(strict=True)
        catalogue, files = discover(game, user)
        playset = user / "dlc_load.json"
        hotkeys.remember(catalogue)
        parent = Path(cfg.artifacts_dir).resolve() / "shortcut-runs"
        keys._require(not any(p == parent or p in parent.parents for p in (user, game)),
                      "Keep shortcut runs outside the game and player folders.")
        parent.mkdir(parents=True, exist_ok=True)
        keys._check(parent, folder=True)
        for old in parent.glob("test-keys-*"):
            if old.is_dir():
                keys.recover(old)
        root = Path(tempfile.mkdtemp(prefix="test-keys-", dir=parent))
        profile = root / "profile"
        self.cfg, self.logs = cfg, session.logs
        self.pid = None
        self.lease = None
        try:
            self.lease = keys.prepare(root, profile, proof=keys.claim(root, profile), testing=True,
                                      catalogue=catalogue, gui_files=files, requests=args["test_hotkeys"],
                                      source_playset=playset if playset.is_file() else None)
            private = copy.copy(cfg)
            private.game_dir = str(_image(self.lease, game))
            private.user_dir = str(profile)
            _seed(user, profile, catalogue["profile"])
            active = hotkeys.Active(self.lease.catalogue, files)
            logs = Logs(private.logs_dir)
        except BaseException:
            if self.lease:
                self.lease.close()
            if not any(root.iterdir()):
                root.rmdir()
            raise
        session.cfg, session.logs = private, logs
        session._test_hotkeys = active
        session._shortcut_run = self

    def describe(self):
        return [{"screen": r["screen"], "action": r["action"], "key": r["raw"]} for r in self.lease.entries]


def finish(session):
    """Restore the server's view only after its own game exits. A live game retains its watcher."""
    run = getattr(session, "_shortcut_run", None)
    if not isinstance(run, Run):
        return True
    if run.pid and (process.launch_status(run.pid) or {}).get("running"):
        return False
    if not run.lease.close():
        return False
    session.cfg, session.logs = run.cfg, run.logs
    session._test_hotkeys = session._shortcut_run = None
    session._telemetry = None
    hotkeys.invalidate(session)
    return True
