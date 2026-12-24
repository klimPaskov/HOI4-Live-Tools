"""Game mode from a save associated with the current owned run.

An Ironman save is binary (`HOI4bin`), a plain text save starts `HOI4txt`; the text header lists `player_countries`
(more than one entry or a named user means multiplayer), `difficulty`, `mods` and the `ironman=` flag of the
game rules block. Ironman and multiplayer change what the tools may do: no console, no manual saves, a shared
clock. `hoi4_status` reports the mode, and `check()` is what tools that need the console or a manual save call to
refuse with an explanation. The signals come from save files only: an Ironman launch has not been verified live.
"""

import copy
import math
import os
import re
import sys
import time

from ..errors import ToolError

HEAD_BYTES = 400_000


def _wall_time():
    """Compare Windows file times with an equally precise UTC clock.

    Python before 3.13 uses a coarser clock on Windows. The autosave from
    this tick can already be visible but appear newer than time.time().
    Keep the strict load boundary and the rejection of future timestamps.
    """
    if sys.platform == "win32" and sys.version_info < (3, 13):
        import ctypes
        try:
            precise = ctypes.windll.kernel32.GetSystemTimePreciseAsFileTime
        except AttributeError:
            return time.time()
        ticks = ctypes.c_uint64()
        precise.argtypes = [ctypes.POINTER(ctypes.c_uint64)]
        precise.restype = None
        precise(ctypes.byref(ticks))
        # FILETIME counts 100 ns units from 1601. Convert to the Unix epoch.
        return (ticks.value - 116_444_736_000_000_000) / 10_000_000
    return time.time()


def read_header(path):
    """{ironman, multiplayer, difficulty, mods, players, binary, version, date, player} from a save's first bytes."""
    with open(path, "rb") as f:
        data = f.read(HEAD_BYTES)
    out = {"file": os.path.basename(path), "binary": data[:7] == b"HOI4bin"}
    if out["binary"]:
        out.update({"ironman": True, "multiplayer": None, "difficulty": None, "mods": None, "players": None})
        return out
    text = data.decode("utf-8", "replace")
    m = re.search(r'^difficulty="([^"]*)"', text, re.M)
    out["difficulty"] = m.group(1) if m else None
    m = re.search(r'^version="([^"]*)"', text, re.M)
    out["version"] = m.group(1) if m else None
    m = re.search(r'^date="([^"]*)"', text, re.M)
    out["date"] = m.group(1) if m else None
    m = re.search(r'^player="([^"]*)"', text, re.M)
    out["player"] = m.group(1) if m else None
    block = re.search(r"player_countries=\{(.*?)\n\}", text, re.S)
    users = re.findall(r'user="([^"]*)"', block.group(1)) if block else []
    out["players"] = len(users) or None
    out["multiplayer"] = len(users) > 1
    m = re.search(r"mods=\{(.*?)\}", text, re.S)
    out["mods"] = re.findall(r'"([^"]+)"', m.group(1)) if m else []
    m = re.search(r"^\s*ironman=(\d)", text, re.M)
    out["ironman"] = bool(m and m.group(1) == "1")
    return out


def newest_save(session):
    d = session.cfg.saves_dir
    try:
        files = [os.path.join(d, f) for f in os.listdir(d) if f.lower().endswith(".hoi4")]
    except OSError:
        return None
    candidates = []
    for path in files:
        try:
            candidates.append((os.path.getmtime(path), path))
        except OSError:
            pass
    return max(candidates)[1] if candidates else None


def begin_run(session, started_wall=None):
    """Forget unrelated save metadata at owned launch or before a new campaign."""
    session.started_as = session.started_country = None
    session.country_via = {}
    if hasattr(session, "begin_telemetry"):
        session.begin_telemetry()
    session._game_mode_started_wall = _wall_time() if started_wall is None else started_wall
    session._game_mode_save = None
    session._mode_cache = None
    session._game_mode_baseline = _baseline_saves(session)


def _baseline_saves(session):
    """Exclude unchanged prelaunch files even on coarse wall clocks.

    Metadata inventory is bounded; an unreadable or oversized directory leaves
    automatic association unavailable, while a verified save/load still works.
    """
    baseline = set()
    try:
        with os.scandir(session.cfg.saves_dir) as entries:
            for count, entry in enumerate(entries):
                if count >= 4096:
                    return None
                if entry.name.lower().endswith(".hoi4"):
                    baseline.add(_signature(entry.path))
    except FileNotFoundError:
        return baseline
    except (OSError, AttributeError, TypeError):
        return None
    return baseline


def _signature(path):
    st = os.stat(path)
    return (os.path.realpath(path), st.st_dev, st.st_ino, st.st_size, st.st_mtime_ns)


def bind_save(session, path):
    """Called ONLY after a verified ordinary save/load, never for a guessed newest save."""
    signature = _signature(path)
    session._game_mode_save = (signature, _wall_time())
    session._mode_cache = None


def current(session, *, prefer_newer=False):
    """Only verified loaded/saved files or saves newer than this owned run qualify.

    A recent save from another campaign is not the current game at the menu.
    No run anchor means unknown; file timestamps alone cannot establish a run.
    """
    now = _wall_time()
    started = getattr(session, "_game_mode_started_wall", None)
    bound = getattr(session, "_game_mode_save", None)
    p = None
    source = None
    if isinstance(bound, tuple) and len(bound) == 2:
        signature, observed = bound
        try:
            if (0 <= now - observed <= FRESH_SECONDS and _signature(signature[0]) == signature):
                p, source = signature[0], "verified_save_or_load"
        except (OSError, TypeError, ValueError, IndexError):
            pass
    if p and prefer_newer:
        # A later autosave may reflect a moved capital. Mode checks keep the verified binding.
        newer = newest_save(session)
        baseline = getattr(session, "_game_mode_baseline", None)
        try:
            if (newer and isinstance(baseline, set) and observed < os.path.getmtime(newer) <= _wall_time()
                    and _signature(newer) not in baseline):
                p, source = newer, "save_written_during_current_run"
        except OSError:
            pass
    if p is None:
        if (type(started) not in (int, float) or not math.isfinite(started) or not 0 < started <= now):
            return {"known": False, "reason": "no_current_run_save_evidence"}
        baseline = getattr(session, "_game_mode_baseline", None)
        if not isinstance(baseline, set):
            return {"known": False, "reason": "prelaunch_save_inventory_unavailable"}
        p = newest_save(session)
        try:
            if p and _signature(p) in baseline:
                return {"known": False, "reason": "unchanged_prelaunch_save"}
            written = os.path.getmtime(p) if p else None
        except OSError:
            written = None
        if written is None or written < started or not 0 <= _wall_time() - written <= FRESH_SECONDS:
            return {"known": False, "reason": "no_fresh_save_from_current_run"}
        source = "save_written_during_current_run"
    try:
        key = (_signature(p), started, source)
    except OSError:
        return {"known": False, "reason": "save_unavailable"}
    cache = getattr(session, "_mode_cache", None)
    if isinstance(cache, tuple) and cache[0] == key:
        return copy.deepcopy(cache[1])
    try:
        h = read_header(p)
        if _signature(p) != key[0]:
            return {"known": False, "reason": "save_changed_while_reading"}
        h.update(known=True, source=source)
    except OSError:
        h = {"known": False}
    session._mode_cache = (key, h)
    return copy.deepcopy(h)


FRESH_SECONDS = 6 * 3600


def check(session, what):
    """Refuse incompatible actions only on fresh, current-run save evidence.

    A verified load can bind an older file; an unrelated recent save cannot.
    Unknown save metadata does not invent an Ironman or multiplayer claim.
    """
    m = current(session)
    if m.get("ironman"):
        raise ToolError(f"{what} is not possible in an Ironman game (no console, no manual saves)",
                        {"game_mode": m, "error": "ironman"})
    if m.get("multiplayer"):
        raise ToolError(f"{what} is not possible in a multiplayer game", {"game_mode": m, "error": "multiplayer"})
    return m
