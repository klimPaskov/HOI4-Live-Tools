"""The hoi4.exe process: launch (normal or -debug), crash detection, and stopping only a process we identify.

The game is started detached and outside any job object of the MCP client, so closing the agent session never
takes the game down with it. The playset (dlc_load.json) and settings are never modified here.
"""

import json
import os
import re
import subprocess
import sys
import time

from .. import platform
from ..errors import ToolError

DETACHED_PROCESS = 0x00000008
CREATE_NEW_PROCESS_GROUP = 0x00000200
CREATE_BREAKAWAY_FROM_JOB = 0x01000000
_LAUNCHES = {}  # retain handles so an unexpected exit has an observable exit code


def game_version(game_dir):
    try:
        with open(os.path.join(game_dir, "launcher-settings.json"), encoding="utf-8") as f:
            data = json.load(f)
        return data.get("version"), data.get("rawVersion")
    except (OSError, ValueError):
        return None, None


def game_data_path(game_dir):
    """Where the game reads and writes its user folder: `gameDataPath` in launcher-settings.json (the game ignores
    environment variables for it). The launcher's tokens `%USER_DOCUMENTS%` (Windows) and `$LINUX_DATA_HOME` (Linux)
    both stand for the folder that holds `Paradox Interactive` in the normal user folder. None when the file or the key
    is missing, or the value holds a token this code does not know."""
    if not game_dir:
        return None
    try:
        with open(os.path.join(game_dir, "launcher-settings.json"), encoding="utf-8-sig") as f:
            raw = json.load(f).get("gameDataPath")
    except (OSError, ValueError, AttributeError):
        return None
    if not isinstance(raw, str) or not raw.strip():
        return None
    for token in ("%USER_DOCUMENTS%", "$LINUX_DATA_HOME"):
        if token in raw:
            raw = raw.replace(token, os.path.dirname(os.path.dirname(platform.current().user_dir())))
    if re.search(r"%\w+%|\$\{?[A-Z_]+", raw):
        return None
    return os.path.normpath(os.path.expanduser(raw))


def _same_folder(a, b):
    if os.path.normcase(os.path.normpath(a)) == os.path.normcase(os.path.normpath(b)):
        return True
    try:
        return os.path.samefile(a, b)          # a junction, a symlink or another spelling of one folder
    except OSError:
        return False


def _follows_userdir_argument():
    """The macOS and Linux games use a `-userdir=` argument. The Windows game ignored it when it was tried (18 Dec 2026)."""
    return platform.current().name != "windows"


def launch_user_dir(game_dir, launch_args=()):
    """The user folder the launched game uses: the last `-userdir=` launch argument where the game follows it (it
    overrides the setting, and a relative one is taken from the game folder), else `gameDataPath`. None when neither
    says."""
    given = [a.split("=", 1)[1].strip().strip('"') for a in launch_args
             if isinstance(a, str) and a.lower().startswith("-userdir=")]
    if given and given[-1] and _follows_userdir_argument():
        path = os.path.expanduser(given[-1])
        if not os.path.isabs(path) and game_dir:
            path = os.path.join(game_dir, path)
        return os.path.normpath(path)
    return game_data_path(game_dir)


def user_dir_check(game_dir, user_dir, launch_args=()):
    """None when the folder the server reads (mods, logs, settings) is the folder the game uses; otherwise a dict
    naming both, so a scratch `HOI4_LIVE_USER_DIR` that the game does not follow is reported at launch."""
    used = launch_user_dir(game_dir, launch_args)
    if used is None or not user_dir:
        return None
    if _same_folder(used, user_dir):
        return None
    setting = ("set gameDataPath in the game's launcher-settings.json to the server's folder before launching (and put it "
               "back afterwards), or point user_dir at the game's folder.")
    if _follows_userdir_argument():
        how = "Pass -userdir=<the server's folder> in launch.args, or " + setting
    else:
        how = setting[0].upper() + setting[1:] + " A -userdir= argument does not count: the Windows game ignored it."
    return {"warning": "the game will use a different user folder than this server reads: its playset, logs and "
                       "settings are not the ones the interface profile and the log tools use. " + how,
            "game_reads": used, "server_reads": os.path.normpath(user_dir)}


def playset(user_dir):
    """Enabled mods from dlc_load.json (read only)."""
    try:
        with open(os.path.join(user_dir, "dlc_load.json"), encoding="utf-8") as f:
            data = json.load(f)
    except (OSError, ValueError):
        return None
    mods = []
    for m in data.get("enabled_mods", []):
        name = m
        p = os.path.join(user_dir, m)
        try:
            with open(p, encoding="utf-8", errors="replace") as f:
                for line in f:
                    if line.strip().startswith("name"):
                        name = line.split("=", 1)[1].strip().strip('"')
                        break
        except OSError:
            pass
        mods.append({"descriptor": m, "name": name})
    return {"enabled_mods": mods, "disabled_dlcs": data.get("disabled_dlcs", [])}


def crash_dirs(user_dir):
    d = os.path.join(user_dir, "crashes")
    try:
        return set(os.listdir(d))
    except OSError:
        return set()


# No Steam variables (SteamAppId, SteamGameId, STEAM_COMPAT_*, the overlay preload ...) reach the game. Refusing to
# launch while a Steam client or steamcmd runs is opt-in: set HOI4_LIVE_REQUIRE_STEAM_CLOSED=1.
REQUIRE_STEAM_CLOSED_ENV = "HOI4_LIVE_REQUIRE_STEAM_CLOSED"
WINDOWS_STEAM = ("steam.exe", "steamcmd.exe", "steamwebhelper.exe")
POSIX_STEAM = ("steam", "steamcmd", "steamwebhelper", "steam_osx", "steam.sh", "steamcmd.sh")


def steam_processes(plat=None, windows=None):
    """(name, pid) of every running Steam client, web helper or steamcmd process."""
    plat = plat or platform.current()
    windows = sys.platform == "win32" if windows is None else windows
    return [(n, pid) for n in (WINDOWS_STEAM if windows else POSIX_STEAM) for pid in plat.find_processes(n)]


def steam_check_required(env=None):
    """True when the environment asks for launches to be refused while Steam runs (off by default)."""
    value = (os.environ if env is None else env).get(REQUIRE_STEAM_CLOSED_ENV, "")
    return value.strip().lower() in ("1", "true", "yes", "on")


def refuse_running_steam(plat=None, windows=None, env=None):
    """Raise when Steam runs and HOI4_LIVE_REQUIRE_STEAM_CLOSED asks for that check; otherwise do nothing."""
    if not steam_check_required(env):
        return
    found = steam_processes(plat, windows)
    if found:
        names = ", ".join(sorted({n for n, _ in found}))
        raise ToolError(f"Steam is running ({names}) and {REQUIRE_STEAM_CLOSED_ENV} is set; "
                        "close Steam and steamcmd, or unset it, before launching the game.")


def launch_env(base=None):
    """The environment for the game: the caller's, without any Steam variable or Steam overlay preload."""
    env = dict(os.environ if base is None else base)
    for key in list(env):
        if key.lower().startswith("steam") or key.upper().startswith("ENABLE_VK_LAYER_VALVE"):
            del env[key]
    for key in ("LD_PRELOAD", "DYLD_INSERT_LIBRARIES"):
        if key in env:
            kept = [p for p in env[key].replace(";", ":").split(":") if p and "gameoverlayrenderer" not in p]
            if kept:
                env[key] = ":".join(kept)
            else:
                del env[key]
    return env


def launch(game_dir, args):
    exe = platform.current().game_executable(game_dir) or os.path.join(game_dir, "hoi4.exe")
    if not os.path.exists(exe):
        raise ToolError(f"the game executable was not found in {game_dir}; set game_dir in config.json")
    refuse_running_steam()
    env = launch_env()
    if sys.platform != "win32":
        # Detached from this process on POSIX; a macOS launch through `open` or the Steam URL is a Mac task.
        p = subprocess.Popen([exe] + list(args), cwd=game_dir, start_new_session=True, stdin=subprocess.DEVNULL, env=env,
                             stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, close_fds=True)
        _LAUNCHES[p.pid] = p
        return p.pid
    flags = DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP
    for extra in (CREATE_BREAKAWAY_FROM_JOB, 0):
        try:
            p = subprocess.Popen([exe] + list(args), cwd=game_dir, creationflags=flags | extra, env=env,
                                 stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                                 close_fds=True)
            _LAUNCHES[p.pid] = p
            return p.pid
        except OSError:
            if extra == 0:
                raise
    return None


def launch_status(pid):
    """Status only for our retained launch handle, never an arbitrary/recycled PID."""
    child = _LAUNCHES.get(pid)
    if child is None:
        return None
    code = child.poll()
    return {"pid": pid, "running": code is None, "exit_code": code}


def running_pids(name=None):
    return platform.current().find_processes(name or platform.current().game_process_name)


def wait_exit(pid, timeout=60):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        child = _LAUNCHES.get(pid)
        # poll reaps an exited owned POSIX child. kill(pid, 0) alone still sees
        # its zombie and otherwise waits until the timeout despite actual exit.
        if child is not None and child.poll() is not None:
            return True
        if not platform.current().pid_alive(pid):
            return True
        time.sleep(1)
    return False


def owned_process_present(pid, creation_time=None, name=None, plat=None):
    """True while the process this server launched is still there: its pid is alive or still listed under the image
    name, and (when `creation_time` is known) it is the same process, not a recycled pid.

    The exit-code check alone can say "exited" while the image is still being torn down and the process list shows
    hoi4.exe for a few more seconds (issue #29), so both views must agree before the game counts as gone."""
    plat = plat or platform.current()
    listed = False
    if name:
        listed = pid in (running_pids(name) if plat is platform.current() else plat.find_processes(name))
    alive = listed or plat.pid_alive(pid)
    child = _LAUNCHES.get(pid)
    if child is not None and child.poll() is not None and not listed:
        return False                                   # our own child exited and the list no longer shows it
    if not alive:
        return False
    if creation_time is not None:
        try:
            now = plat.capture_process_identity(pid).creation_time
        except Exception:
            return True                                # cannot read it: assume it is still the same process
        if now != creation_time:
            return False                               # the pid was reused by a different process
    return True


def wait_gone(pid, creation_time=None, name=None, timeout=60, plat=None, clock=time.monotonic, sleep=time.sleep):
    """Wait until the launched game process is gone (see owned_process_present). True when it is, False at the timeout."""
    deadline = clock() + timeout
    while True:
        if not owned_process_present(pid, creation_time, name, plat):
            return True
        if clock() >= deadline:
            return False
        sleep(0.5)


def wait_no_game(name, timeout=15, clock=time.monotonic, sleep=time.sleep):
    """Wait until no process with this image name is listed. True when none is, False at the timeout."""
    deadline = clock() + timeout
    while running_pids(name):
        if clock() >= deadline:
            return False
        sleep(0.5)
    return True


def command_line(pid, timeout=20):
    """The command line of a running process, or None when it cannot be read (used on failure paths only)."""
    try:
        if sys.platform == "win32":
            cmd = ["powershell", "-NoProfile", "-NonInteractive", "-Command",
                   f"(Get-CimInstance Win32_Process -Filter 'ProcessId={int(pid)}').CommandLine"]
        else:
            cmd = ["ps", "-p", str(int(pid)), "-o", "args="]
        out = subprocess.run(cmd, capture_output=True, text=True, timeout=timeout, stdin=subprocess.DEVNULL)
    except (OSError, subprocess.SubprocessError, ValueError):
        return None
    text = out.stdout.strip()
    return text or None


_ERROR_ARG_RX = re.compile(r'-(error_\w+)\s+(?:"([^"]*)"|(\S+))', re.I)


def parse_error_dialog(cmdline):
    """The title and message of the helper process the game starts to show a fatal error ("-error_title ..."), or
    None when the command line is not one. Every `-error_*` argument is kept under its own name."""
    if not cmdline or "-error_title" not in cmdline.lower():
        return None
    args = {}
    for m in _ERROR_ARG_RX.finditer(cmdline):
        args[m.group(1).lower()] = m.group(2) if m.group(2) is not None else m.group(3)
    title = args.pop("error_title", None)
    message = next((args[k] for k in ("error_message", "error_text", "error_msg", "error_body") if k in args), None)
    if message is None and args:
        message = next(iter(args.values()))
    return {"title": title, "message": message, "arguments": args}


def error_dialogs(owned_pid, name, reader=None):
    """Error-dialog helper processes of the game: other `name` processes started with -error_title."""
    out = []
    for pid in running_pids(name):
        if pid == owned_pid:
            continue
        parsed = parse_error_dialog((reader or command_line)(pid))
        if parsed:
            parsed["pid"] = pid
            out.append(parsed)
    return out


def kill(pid):
    """Last resort for a frozen game: terminate exactly this pid (never by image name)."""
    return platform.current().terminate(pid)
