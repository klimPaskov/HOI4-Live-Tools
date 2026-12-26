"""Use the reader installed next to this server. The game never belongs to this subprocess.

On Windows the reader observes the exact game window already selected by the desktop backend.
Closing this connection leaves the game alone. Only transport state is reused. Every answer
is a fresh read. Linux clients use the native supervisor directly.
"""

import json
import os
from pathlib import Path
import subprocess
import threading

from .. import __version__, game_calendar
from ..errors import ToolError
from ..play.native import Native, NativeError


def installed_binary(prefix, system):
    """Never use a binary found on PATH or left behind by a failed update."""
    if system not in ("windows", "linux"):
        return None
    prefix = Path(prefix)
    binary = prefix / "native" / ("hoi4-live-native.exe" if system == "windows" else "hoi4-live-native")
    try:
        record = json.loads((prefix / "install.json").read_text(encoding="utf-8"))
        native = record["native"]
        if (record["version"] == native["version"] == __version__ and native["status"] == "installed"
                and native["platform"] == system + "-x86_64" and Path(native["path"]) == binary
                and binary.is_file()):
            return str(binary)
    except (OSError, KeyError, TypeError, ValueError):
        pass
    return None


def _failure(code, message):
    return ToolError(message, {"error": code, "source": "native"})


def _target(session):
    launched = session.launched_identity
    if session.owned_process_only or (launched is not None and session.platform.pid_alive(launched.pid)):
        identity = session.require_owned_game()
    else:
        window = session.window
        if not window.find() or window.process_ids() != [window.pid]:
            raise _failure("no_session", "Open one Hearts of Iron IV game window before reading it.")
        identity = session.platform.capture_process_identity(window.pid)
        if identity != window.identity:
            raise _failure("ownership_changed", "The game window changed while its identity was being checked.")
    return ["--windows-read", str(identity.pid), str(identity.creation_time), identity.executable_path]


class Reader:
    def __init__(self, session, prefix=None):
        self.session = session
        self.system = getattr(session.platform, "name", None)
        self.binary = (installed_binary(prefix or Path(__file__).resolve().parents[3], self.system)
                       if self.system == "windows" else None)
        self._lock = threading.RLock()
        self._client = self._key = self._unsupported = None
        self._seen_live = False

    def close(self):
        with self._lock:
            if self._client is not None:
                self._client.close(timeout=1)
            self._client = self._key = self._unsupported = None
            self._seen_live = False

    def _open(self, target, testing):
        # A testing session can be entered only at startup. Never inherit a broader mode
        # from a sibling process, or keep it when the session switches into a campaign.
        env = dict(os.environ, HOI4_TEST_MODE="1" if testing else "0")

        def start(args, **kw):
            return subprocess.Popen(args, env=env, creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0), **kw)

        self._client = Native([self.binary, *target], os.devnull, popen=start)
        info = self._client.initialize(timeout=5).get("serverInfo") or {}
        if info.get("name") != "hoi4-live-native" or info.get("version") != __version__:
            self.close()
            raise _failure("runtime_mismatch", "The native reader and the server differ. Run hoi4-live update.")

    def read(self, tool, args=None):
        if not self.binary:
            raise _failure("reader_unavailable", "No matching native reader is installed. Run hoi4-live update.")
        with self._lock:
            try:
                target = _target(self.session)
                testing = self.session.mode == "test"
                key = (target, testing)
                if key != self._key or not self._client.alive():
                    self.close()
                    self._open(target, testing)
                    self._key = key
                if self._unsupported:
                    raise _failure(*self._unsupported)
                while True:
                    failed, data = self._client.call(tool, args or {}, timeout=5)
                    if not isinstance(data, dict) or not data or "text" in data:
                        raise ValueError("invalid native reply")
                    if not failed and "error" not in data:
                        self._seen_live = True
                        return data
                    error = data.get("error") or {}
                    code = error.get("code", "reader_unavailable")
                    why = error.get("message", "The native reader could not read this game.")
                    if code == "single_player_required" and self._seen_live:
                        # Loading a save can replace the objects that proved single player.
                        # close() clears _seen_live. Only one fresh proof is allowed, and
                        # only for this exact process in the same mode.
                        self.close()
                        if (_target(self.session), self.session.mode == "test") != key:
                            raise _failure("ownership_changed", "The game changed during the read.")
                        self._open(target, testing)
                        self._key = key
                        continue
                    if code == "unsupported_build":
                        self._unsupported = (code, why)
                    raise _failure(code, why)
            except ToolError as exc:
                if exc.details.get("error") not in ("unsupported_build", "torn_read", "capability_unavailable",
                                                    "invalid_arguments", "test_mode_required"):
                    self.close()
                raise
            except (NativeError, OSError, RuntimeError, ValueError, TypeError, AttributeError) as exc:
                self.close()
                raise _failure("reader_unavailable", "The native reader did not answer for this game.") from exc


def optional(session, tool):
    """A missing runtime, no game, a new build or a refused sample leaves the regular source in use."""
    reader = getattr(session, "native_reader", None)
    if reader is not None and reader.binary:
        try:
            return reader.read(tool)
        except ToolError as exc:
            if exc.details.get("error") == "single_player_required":
                raise
    return None


def clock(overview):
    """Translate the engine's zero-based speed and display hour into the screen server's units."""
    try:
        date = overview["date"]
        year, month, day, hour = (date[k] for k in ("year", "month", "day", "display_hour"))
        speed, paused = overview["speed"], overview["paused"]
        if (not all(type(n) is int for n in (year, month, day, hour, speed, date["raw"]))
                or not 1 <= hour <= 24 or not 0 <= speed <= 4 or type(paused) is not bool):
            raise ValueError
        game_calendar.hours(year, month, day, hour)
        return {"date": f"{year}.{month}.{day}.{hour}", "text": date["text"], "running": not paused,
                "speed": speed + 1, "player": overview["player"], "source": "native"}
    except (ValueError, KeyError, TypeError) as exc:
        raise _failure("invalid_date", "The live game clock could not be verified.") from exc


def economy_fields(data):
    """Player-facing units, separate from the state ownership totals in hoi4_factories."""
    counts = data.get("factory_trigger_count") or {}
    pp = data.get("political_power") or {}
    units = pp.get("raw_units_per_point")
    return {"civilian_factories": counts.get("civilian"), "military_factories": counts.get("military"),
            "dockyards": counts.get("naval"),
            "political_power": pp["raw_signed"] / units if units and "raw_signed" in pp else None,
            "stability": data.get("stability"), "war_support": data.get("war_support")}


def player_snapshot(session, *, economy=True, divisions=True):
    """Keep only results from the very same process, build, player and game hour."""
    reader = session.native_reader
    with reader._lock:
        overview = reader.read("hoi4_overview")
        live = clock(overview)
        key, client = reader._key, reader._client
        country = {"name": overview.get("country"), "research": {"total": overview["research_slots"]}}
        live.update(country=country, paused=not live["running"], speed_internal=live["speed"] - 1,
                    date_raw=overview["date"]["raw"], build_id=overview["build_id"])
        if "focus" in overview:
            live["focus"] = overview["focus"]
        if "research" in overview:
            slots = overview["research"]
            busy = sum(slot.get("researching") is not None for slot in slots)
            country["research"].update(busy=busy, idle=len(slots) - busy, slots=slots)

        def same_hour(tool):
            part = optional(session, tool)
            if (part and key == reader._key and client is reader._client and part.get("player") == live["player"]
                    and part.get("build_id") == live["build_id"]
                    and (part.get("date") or {}).get("raw") == live["date_raw"]):
                return part
            return None

        if economy:
            data = same_hour("hoi4_economy")
            if data:
                fields = economy_fields(data)
                country.update({k: v for k, v in fields.items() if v is not None})
                country["factories"] = {"civilian": fields["civilian_factories"],
                                        "military": fields["military_factories"], "dockyards": fields["dockyards"]}
                if "civilian_factories_available_for_projects" in data:
                    country["factories"]["civilian_for_construction"] = data["civilian_factories_available_for_projects"]
        if divisions:
            army = same_hour("hoi4_army")
            if army:
                country["division_count"] = army["count"]
        return live
