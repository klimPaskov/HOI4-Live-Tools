"""Start the installed Linux supervisor on a verified local X display."""

import argparse
import json
import os
from pathlib import Path
import re
import socket
import stat
import struct
import subprocess
import sys
import tempfile
import time

from .. import config, hotkeys, test_hotkeys
from ..hotkey_files import discover
from .linux_process import capture_process_identity
from .native_reader import installed_binary


def display_settings(env):
    match = re.fullmatch(r"(?:unix)?:([0-9]+)(?:\.[0-9]+)?", env.get("DISPLAY", ""))
    if not match or int(match[1]) > 65535:
        raise ValueError("Start this command in a local X11 or Xwayland desktop session.")
    number = int(match[1])
    auth = Path(env.get("XAUTHORITY") or (Path.home() / ".Xauthority")).absolute()
    metadata = auth.lstat()
    if not stat.S_ISREG(metadata.st_mode) or metadata.st_uid != os.getuid() or metadata.st_mode & 0o077:
        raise ValueError("The X authority file must be private and belong to your user.")
    with socket.socket(socket.AF_UNIX) as peer:
        peer.settimeout(3)
        peer.connect(f"/tmp/.X11-unix/X{number}")
        pid, uid, _ = struct.unpack("3i", peer.getsockopt(socket.SOL_SOCKET, socket.SO_PEERCRED, 12))
        if uid != os.getuid():
            raise ValueError("Use a local X display owned by your user.")
        server = capture_process_identity(pid)
    return {"number": number, "xauthority": str(auth),
            "server": {"pid": pid, "start_ticks": str(server.start_ticks), "uid": uid,
                       "exe": server.executable_path}}


def launch_settings(prefix, cfg, playset, vanilla):
    if not cfg.game_exe or not Path(cfg.game_exe).is_file():
        raise ValueError('Game missing. Run hoi4-live game-dir "/path/to/Hearts of Iron IV".')
    user = Path(cfg.user_dir).absolute()
    data = {"executable": str(Path(cfg.game_exe).resolve()), "run_directory": str(prefix / "run" / "current"),
            "display": display_settings(os.environ), "without_steam_client": True}
    for key, name in (("settings_seed", "settings.txt"), ("dlc_signature_seed", "dlc_signature")):
        if (user / name).is_file():
            data[key] = str(user / name)
    if not vanilla:
        selected = Path(playset).absolute() if playset else user / "dlc_load.json"
        if playset or selected.exists():
            if not selected.is_file():
                raise ValueError("Select an existing dlc_load.json or use --vanilla.")
            data["playset"] = str(selected)
    return data


def _private_directory(path):
    info = path.lstat()
    if not stat.S_ISDIR(info.st_mode) or info.st_uid != os.getuid() or info.st_mode & 0o077:
        raise ValueError(f"{path} must be a private directory owned by your user.")


def _shortcuts(cfg, data, root, requests, vanilla):
    """Resolve the same playset the native launcher will mount."""
    user = Path(cfg.user_dir).absolute()
    playset = data.get("playset")
    try:
        catalogue, files = discover(Path(data["executable"]).parent, user, playset=playset, vanilla=vanilla)
    except (OSError, ValueError, KeyError) as exc:
        if requests is not None:
            raise ValueError(f"Cannot prepare temporary shortcuts. {exc}") from exc
        print("Shortcut discovery unavailable.", file=sys.stderr)
        return None
    hotkeys.remember(catalogue)
    if catalogue["profile"]:
        seed = user / "keybind_profiles" / (catalogue["profile"] + ".txt")
        if seed.is_file():
            data["keybind_profile_seed"] = str(seed)
    if requests is None:
        return None
    run = Path(tempfile.mkdtemp(prefix="test-keys-", dir=root))
    profile = run / "profile"
    try:
        proof = test_hotkeys.claim(run, profile)
        lease = test_hotkeys.prepare(run, profile, proof=proof, testing=True, catalogue=catalogue,
                                     gui_files=files, requests=requests, source_playset=playset)
    except BaseException:
        if not any(run.iterdir()):
            run.rmdir()
        raise
    data["playset"] = str(lease.playset)
    return lease


def _supervise(command, env, data, lease):
    """Keep cleanup independent of the lifetime of the CLI and its server."""
    directory = Path(data["run_directory"])
    lease.expect_mirror(directory / "userdata")
    for row in lease.entries:
        print(f"Test shortcut {row['screen']}.{row['action']} = {row['raw']}", file=sys.stderr)
    supervisor = subprocess.Popen(command, env=env)
    launched = capture_process_identity(supervisor.pid, str(command[0]))
    lease.watch(launched, final=False)
    while supervisor.poll() is None:
        try:
            manifest = json.loads((directory / "session.json").read_text(encoding="utf-8"))
        except (FileNotFoundError, json.JSONDecodeError):
            time.sleep(0.1)
            continue
        saved = manifest["supervisor"]
        if (saved["pid"] != launched.pid or int(saved["start_ticks"]) != launched.start_ticks
                or saved["exe"] != launched.executable_path):
            raise ValueError("The launch supervisor changed during shortcut setup.")
        game = manifest["game"]
        child = capture_process_identity(game["pid"], data["executable"])
        if child.start_ticks != int(game["start_ticks"]) or child.executable_path != game["exe"]:
            raise ValueError("The game changed during shortcut setup.")
        lease.mirror(directory / "userdata")
        lease.watch(child)
        break
    return supervisor.wait()


def start(prefix, *, playset=None, vanilla=False, testing=False, hotkey_file=None):
    import fcntl
    if hotkey_file is not None and not testing:
        raise ValueError("Temporary shortcuts need start --test.")
    requests = None
    if hotkey_file is not None:
        requests = json.loads(Path(hotkey_file).read_text(encoding="utf-8-sig"))
        if not isinstance(requests, list) or not requests:
            raise ValueError("Expected a non-empty list of test shortcuts.")
    binary = installed_binary(prefix, "linux")
    if not binary:
        raise ValueError("No matching Linux runtime is installed. Run hoi4-live update.")
    cfg = config.load(str(prefix / "config.json"))
    data = launch_settings(prefix, cfg, playset, vanilla)
    root = prefix / "run"
    root.mkdir(mode=0o700, exist_ok=True)
    _private_directory(root)
    with os.fdopen(os.open(root / "start.lock", os.O_WRONLY | os.O_CREAT | os.O_NOFOLLOW, 0o600), "wb") as lock:
        try:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError as exc:
            raise ValueError("A Linux game is already supervised by this installation.") from exc
        # Inspect the ownership journal before rotating the path to which it refers.
        for run in root.glob("test-keys-*"):
            _private_directory(run)
            if not test_hotkeys.recover(run):
                raise ValueError("A game still uses temporary test shortcuts.")
        current = root / "current"
        if current.exists() or current.is_symlink():
            _private_directory(current)
            # Never replace saves or move a live endpoint, even if a different
            # supervisor was started outside the CLI.
            if (current / "control.sock").exists():
                with socket.socket(socket.AF_UNIX) as peer:
                    peer.settimeout(3)
                    try:
                        peer.connect(str(current / "control.sock"))
                    except (FileNotFoundError, ConnectionRefusedError):
                        pass
                    else:
                        raise ValueError("The current game is still running.")
            current.rename(root / f"previous-{time.time_ns()}")
        lease = _shortcuts(cfg, data, root, requests, vanilla)
        try:
            with tempfile.NamedTemporaryFile(mode="w", encoding="utf-8", dir=root, suffix=".json") as launch:
                json.dump(data, launch)
                launch.flush()
                env = dict(os.environ)
                if testing:
                    env["HOI4_TEST_MODE"] = "1"
                else:
                    env.pop("HOI4_TEST_MODE", None)
                print("Using", data.get("playset", "an empty playset"), file=sys.stderr, flush=True)
                command = [binary, "--serve", launch.name]
                if lease:
                    return _supervise(command, env, data, lease)
                return subprocess.call(command, env=env)
        finally:
            if lease and lease.close() and not any(lease.root.iterdir()):
                lease.root.rmdir()


def main():
    parser = argparse.ArgumentParser(prog="hoi4-live start")
    parser.add_argument("--prefix", type=Path, required=True)
    mods = parser.add_mutually_exclusive_group()
    mods.add_argument("--playset")
    mods.add_argument("--vanilla", action="store_true")
    parser.add_argument("--test", action="store_true")
    parser.add_argument("--hotkeys", type=Path, help="temporary shortcut requests for --test")
    args = parser.parse_args()
    try:
        return start(args.prefix.absolute(), playset=args.playset, vanilla=args.vanilla, testing=args.test,
                     hotkey_file=args.hotkeys)
    except (OSError, ValueError) as exc:
        print(f"Cannot start the Linux game. {exc}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
