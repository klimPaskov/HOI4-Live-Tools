"""Use the active interface's shortcuts and remember only observed outcomes."""

import json
import os
from pathlib import Path
import sys
import tempfile
import threading
import time
import zipfile

from .errors import LockBusy, ToolError
from .hotkey_files import binding, catalogue_id, discover
from .platform.filelock import file_gate


_INPUT_NAMES = {"ESCAPE": "esc", "RETURN": "enter", "KP_PLUS": "add", "KP_MINUS": "subtract", "KP_ENTER": "numenter",
                "KP_DIVIDE": "divide", "KP_MULTIPLY": "multiply", "KP_DECIMAL": "decimal",
                **{"KP_%d" % i: "num%d" % i for i in range(10)}}
_LOCK = threading.RLock()
_ERRORS = (OSError, ValueError, AttributeError, KeyError, TypeError, RecursionError, zipfile.BadZipFile)


def cache_dir():
    if sys.platform == "win32":
        base = Path(os.environ.get("LOCALAPPDATA") or Path.home() / "AppData" / "Local")
    elif sys.platform == "darwin":
        base = Path.home() / "Library" / "Caches"
    else:
        base = Path(os.environ.get("XDG_CACHE_HOME") or Path.home() / ".cache")
    return base / "hoi4_live" / "hotkeys" / "v1"


def _signature(row):
    return json.dumps({k: v for k, v in row.items() if k not in ("last_checked", "result")},
                      sort_keys=True, ensure_ascii=False, separators=(",", ":"))


def _previous(path, current):
    try:
        if not path.is_file() or path.is_symlink():
            return {}
        saved = json.loads(path.read_text(encoding="utf-8"))
        if (not isinstance(saved, dict) or type(saved.get("schema")) is not int or saved["schema"] != 1
                or saved.get("fingerprint") != current["fingerprint"]
                or catalogue_id(saved) != catalogue_id(current)):
            return {}
        return {_signature(row): row for row in saved["entries"]
                if isinstance(row, dict) and row.get("result") == "verified"
                and type(row.get("last_checked")) is int and not row.get("own")}
    except _ERRORS:
        return {}


def _private_mod(descriptor):
    import re
    return bool(descriptor and re.fullmatch(r"mod/hoi4_live_hotkeys_[0-9a-f]{32}\.mod", descriptor))


def remember(catalogue, path=None, changed=None):
    """Reconcile checks only. The cache cannot supply new keys, widgets or input commands."""
    # A second client attached to an already running test reads the staged GUI
    # from disk. Its rows carry the private descriptor instead of the lease.
    if (any(_private_mod(m["id"]) for m in catalogue["mod_set"])
            or any(r["own"] or r["source"]["kind"] == "test" for r in catalogue["entries"])):
        return
    try:
        path = Path(path) if path else cache_dir() / (catalogue_id(catalogue) + ".json")
        path.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
        with file_gate(str(path.with_suffix(".lock"))):
            previous = _previous(path, catalogue)
            for row in catalogue["entries"]:
                if row is changed:
                    continue
                prior = previous.get(_signature(row))
                if prior:
                    row.update(result=prior["result"], last_checked=prior["last_checked"])
            with tempfile.NamedTemporaryFile(mode="w", dir=path.parent, encoding="utf-8",
                                             delete=False, newline="\n") as f:
                temp = Path(f.name)
                try:
                    json.dump(catalogue, f, ensure_ascii=False, separators=(",", ":"))
                    f.write("\n")
                except BaseException:
                    f.close()
                    temp.unlink(missing_ok=True)
                    raise
            try:
                temp.replace(path)
            finally:
                temp.unlink(missing_ok=True)
    except (LockBusy, OSError):
        # A read-only cache must not invalidate an effect already observed in the game.
        return


def _stamp(path):
    try:
        st = path.stat()
        return st.st_mtime_ns, st.st_size
    except OSError:
        return None


def _paths(session):
    cfg = getattr(session, "cfg", None)
    game, user = getattr(cfg, "game_dir", None), getattr(cfg, "user_dir", None)
    if not isinstance(game, (str, Path)) or not isinstance(user, (str, Path)) or not game or not user:
        return None
    return Path(game), Path(user)


class Active:
    def __init__(self, catalogue, files, dependencies=()):
        self.catalogue = catalogue
        self.files = files
        self.index = {}
        for row in catalogue["entries"]:
            self.index.setdefault((row["screen"], row["action"]), []).append(row)
        self.dependencies = {path: _stamp(path) for path in dependencies}
        self.checked = time.monotonic()

    def unchanged(self):
        # A single navigation can resolve several controls. Poll the source tree
        # once per second at most, always checking process and profile separately.
        now = time.monotonic()
        if now - self.checked < 1:
            return True
        self.checked = now
        return all(_stamp(path) == old for path, old in self.dependencies.items())

    def choose(self, screen, action):
        candidates = self.index.get((screen, action), ())
        if not candidates:
            return None
        # The same action can occur in two layouts, e.g. wide and narrow map bars.
        # A chord that is identical in both is safe. Diverging definitions need a button.
        for result in ("verified", "unchecked", "unconfirmed"):
            for slot in ("primary", "secondary"):
                rows = [r for r in candidates if r["slot"] == slot]
                if len({(r["key"], tuple(r["modifiers"])) for r in rows}) > 1:
                    continue
                if rows and rows[0]["key"] and rows[0]["result"] == result:
                    return rows[0]
        return None


def _load(session):
    private = getattr(session, "_test_hotkeys", None)
    if isinstance(private, Active):
        return private
    paths = _paths(session)
    if not paths:
        return None
    game, user = paths
    # HOI4 loads the interface at startup. Never reuse an earlier process's verified key.
    window = getattr(session, "window", None)
    try:
        console = session.cfg["console"]["toggle_key"]
    except (TypeError, KeyError, AttributeError):
        console = None
    stamp = (game, user, getattr(window, "pid", None), getattr(session, "launched_identity", None), console,
             _stamp(game / "launcher-settings.json"), _stamp(user / "dlc_load.json"), _stamp(user / "settings.txt"))
    cache = getattr(session, "_hotkey_cache", None)
    if isinstance(cache, tuple) and cache[0] == stamp and cache[1].unchanged():
        return cache[1]
    try:
        dependencies = set()
        catalogue, files = discover(game, user, dependencies=dependencies)
        # Reconstruct engine defaults from trusted configuration before reconciling checks.
        for action, key in (("menu", "esc"), ("console", console)):
            if isinstance(key, str) and key and not any(
                row["screen"] == "@engine" and row["action"] == action for row in catalogue["entries"]
            ):
                catalogue["entries"].append(binding("@engine", action, key,
                                                     dict(kind="engine", file=None, line=None, mod=None)))
        remember(catalogue)
        active = Active(catalogue, files, dependencies)
    except _ERRORS:
        session._hotkey_cache = None
        return None
    session._hotkey_cache = stamp, active
    return active


def invalidate(session):
    with _LOCK:
        session._hotkey_cache = None


def fingerprint(session):
    with _LOCK:
        active = _load(session)
        if not active:
            return ""
        # A test mod adds its unique run id to the private catalogue. It never has
        # the source fingerprint used for the player's durable observations.
        return active.catalogue.get("fingerprint") or catalogue_id(active.catalogue)


def gui_text(session, relative_path):
    with _LOCK:
        active = _load(session)
        return active.files.get(str(relative_path).replace("\\", "/")) if active else None


def _target(session, screen, action, fallback_key):
    active = _load(session)
    if active and (screen, action) in active.index:
        return active, active.choose(screen, action)
    if fallback_key and (screen == "@engine" or (not active and not _paths(session))):
        # Synthetic sessions or older games can still use their existing control.
        # Never reinstate a shortcut removed by an active profile or mod.
        row = binding(screen, action, fallback_key, dict(kind="engine", file=None, line=None, mod=None))
        if active and row["key"]:
            active.catalogue["entries"].append(row)
            active.index[screen, action] = [row]
        return active, row
    return active, None


def _combo(row):
    if not row or not row["key"]:
        return None
    key = _INPUT_NAMES.get(row["key"], row["key"].lower())
    return "+".join([*row["modifiers"], key])


def resolve(session, screen, action, *, fallback_key=None):
    """Resolve without sending input or claiming a successful action."""
    with _LOCK:
        return _combo(_target(session, screen, action, fallback_key)[1])


def describe(session, screen=None, action=None):
    """Names available on this launch, including any private TESTING overlay."""
    with _LOCK:
        active = _load(session)
        if not active:
            return {}
        if not screen:
            return {"screens": sorted({key[0] for key in active.index})}
        buttons = []
        for (window, name), rows in active.index.items():
            if window != screen or (action and name != action):
                continue
            row = active.choose(window, name)
            buttons.append(dict(action=name, key=_combo(row), own=any(r["own"] for r in rows),
                                result=row["result"] if row else "unavailable"))
        return {"screen": screen, "buttons": buttons}


def temporary(session, screen, action):
    """Only private TESTING bindings can stand for saved places."""
    if getattr(session, "mode", None) != "test":
        return False
    with _LOCK:
        _, row = _target(session, screen, action, None)
        return bool(row and (row["own"] or _private_mod(row["source"].get("mod"))))


def patience(session):
    """Seconds to wait for the game to show an effect. A game that answered slowly before gets longer."""
    return min(20.0, max(8.0, 4 * getattr(session, "_reaction", 0.0)))


def confirm(session, check):
    """Poll the game's state until check() holds. A quick game returns at the first poll."""
    waited, delay, limit = 0.0, .1, patience(session)
    while True:
        session.sleep(delay)
        started = time.monotonic()
        seen = check()
        waited += delay + time.monotonic() - started
        if seen or waited >= limit:
            if seen:
                session._reaction = max(waited, .8 * getattr(session, "_reaction", 0.0))
            return seen
        delay = min(.5, delay * 1.5)


def try_action(session, screen, action, verify, *, fallback_key=None, press=None):
    """Try one chord on the caller's confirmed screen. Only a fresh state check can verify it.

    An unconfirmed press never retires the key: a slow or covered game looks the same as a dead one. Its other
    binding is tried first next time, and only a confirmation reaches the disk."""
    with _LOCK:
        active, row = _target(session, screen, action, fallback_key)
        combo = _combo(row)
        if not combo:
            return False
        send = press or session.input.key
        try:
            send(combo)
        except ToolError as exc:
            if exc.details.get("error") not in ("unknown_key", "unsupported_key", "reserved_key"):
                raise
            ok, outcome = False, "failed"            # the input layer cannot send this chord at all
        else:
            ok = bool(verify())
            outcome = "verified" if ok else "unconfirmed"
        if active:
            row.update(last_checked=int(time.time()), result=outcome)
            if active is not getattr(session, "_test_hotkeys", None):
                remember(active.catalogue, changed=row)
        return ok
