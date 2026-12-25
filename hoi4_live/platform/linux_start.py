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

from .. import config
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


def start(prefix, *, playset=None, vanilla=False, testing=False):
    import fcntl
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
        with tempfile.NamedTemporaryFile(mode="w", encoding="utf-8", dir=root, suffix=".json") as launch:
            json.dump(data, launch)
            launch.flush()
            env = dict(os.environ)
            if testing:
                env["HOI4_TEST_MODE"] = "1"
            print("Using", data.get("playset", "an empty playset"), file=sys.stderr, flush=True)
            return subprocess.call([binary, "--serve", launch.name], env=env)


def main():
    parser = argparse.ArgumentParser(prog="hoi4-live start")
    parser.add_argument("--prefix", type=Path, required=True)
    mods = parser.add_mutually_exclusive_group()
    mods.add_argument("--playset")
    mods.add_argument("--vanilla", action="store_true")
    parser.add_argument("--test", action="store_true")
    args = parser.parse_args()
    try:
        return start(args.prefix.absolute(), playset=args.playset, vanilla=args.vanilla, testing=args.test)
    except (OSError, ValueError) as exc:
        print(f"Cannot start the Linux game. {exc}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
