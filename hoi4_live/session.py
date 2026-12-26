"""The session: one object that owns configuration, the desktop lock, the game window, capture, input, OCR, logs,
the session mode and the artifacts folder. Every tool receives it as its first argument.

Heavy members (OCR host) start lazily and stop on shutdown, so an idle server costs almost nothing.
"""

import atexit
import datetime
import logging
import os
import threading
import time
import uuid

from . import config as config_mod
from . import perf
from . import platform
from .desktop.capture import Capturer
from .desktop.images import save_artifact
from .desktop.inputs import Input
from .desktop.lock import DesktopLock
from .desktop.window import GameWindow
from .errors import ToolError
from .game.logs import Logs

log = logging.getLogger("hoi4_live.session")


class Cancelled(ToolError):
    pass


# Tools that outside TESTING and CAMPAIGN answer only some queries (the campaign limits come from play_policy.json).
PLAY_LIMITED = {"hoi4_save_query": {"info"}}


def session_mode(configured, env_test_mode=None):
    """The session mode: "test" when HOI4_TEST_MODE is truthy or the config says so, "campaign" when the config
    says so, else "play" (review 1210 finding 8: never testing by accident)."""
    if str(env_test_mode or "").strip().lower() in ("1", "true", "on", "yes"):
        return "test"
    return configured if configured in ("test", "campaign", "play") else "play"


class Session:
    def __init__(self, cfg=None, backend=None):
        self.cfg = cfg or config_mod.get()
        self.platform = backend or platform.current()
        c = self.cfg
        self.mode = session_mode(c.mode, os.environ.get("HOI4_TEST_MODE"))
        self._campaign_latched = self.mode == "campaign"
        from .game.play_policy import PlayPolicy
        self.play_policy = PlayPolicy(getattr(c, "play_mode", "fair"), session_id=uuid.uuid4().hex)
        self.lock = DesktopLock(c.lock_path, c["lock"]["stale_seconds"], c["lock"]["wait_seconds"], backend=self.platform)
        w = c["window"]
        self.window = self.platform.make_window(w["process_name"], w["title_prefix"], w["pin_client_to_origin"])
        if getattr(self.platform, "name", None) == "macos":
            self.window.system_log = os.path.join(c.logs_dir, "system.log")
        cap = c["capture"]
        self.capturer = self.platform.make_capturer(self.window, cap["ffmpeg"], cap["method"], cap["output_idx"], cap["timeout_seconds"])
        i = c["input"]
        self.input = self.platform.make_input(self.window, i["key_delay"], i["type_delay"], i["click_hold"], i["settle"])
        self.logs = Logs(c.logs_dir)
        perf.instrument(self.capturer, ["grab"], "grab")
        perf.instrument(self.input, ["click", "key", "type_text", "drag", "scroll", "move"], "input")
        self._ocr = None
        self._telemetry = None
        self.briefings = []                  # previous briefings of this server session (for deltas)
        self.popup_log = []                  # popups seen and answered this session (for briefings)
        self._call = threading.local()
        self.started = time.time()
        self.run_id = datetime.datetime.now().strftime("%Y%m%d_%H%M%S")
        self.artifacts_dir = os.path.join(c.artifacts_dir, self.run_id)
        self.last_popups = []
        self.test_marks = []                    # test tools used in a campaign (mark_test_tool)
        self.launched_pid = None
        self.launched_identity = None
        self.dlc_restore_grace_s = 15
        self.config_session = None
        self.config_owner_id = None
        self.dlc_prepared = False           # hoi4_prepare copied the DLC files into the run's user folder
        self.owned_process_only = self._campaign_latched or os.environ.get("HOI4_LIVE_OWNED_ONLY", "0") == "1"
        self._memory_process = None
        self._memory_reader = None
        from .platform.native_reader import Reader
        self.native_reader = Reader(self)
        self.governor = None
        self.calibration = {}
        self.ui_mutex = threading.RLock()       # keyboard and mouse sections: acting tools, the background clock
        self.clock = None                       # the latest AdvanceRun (hoi4_advance, hoi4_clock)
        self.standing = None                    # standing orders (state/standing.py)
        self.date_uncertain = False
        self.image_mode = "all"                 # all | errors | none: screenshots attached to results
        self.call_log_path = os.environ.get("HOI4_LIVE_CALL_LOG") or c.data.get("call_log") or ""
        try:
            self.logs.mark("session", ("error", "game", "system"))
        except OSError:
            pass
        atexit.register(self.shutdown)

    def set_mode(self, mode):
        from .errors import ModeRefused
        if mode == "campaign" and getattr(self, "_shortcut_run", None) is not None:
            from .platform import windows_shortcuts
            if not windows_shortcuts.finish(self):
                raise ModeRefused("Temporary test shortcuts cannot be used in a campaign.")
        if mode not in ("test", "campaign"):
            raise ModeRefused("mode must be test or campaign")
        if mode == "test" and self._campaign_latched:
            raise ModeRefused("campaign sessions cannot return to test mode; use a separate QA session")
        if mode == "test" and self.mode != "test":
            # review 1210 findings 1, 8: test mode is switched on by the operator at the start (config, environment),
            # never by a tool call of the playing agent
            raise ModeRefused("test mode is switched on at the session's start (config mode \"test\" or "
                              "HOI4_TEST_MODE=1), not by a tool call", {"error": "mode_change_refused"})
        self.mode = mode
        self._campaign_latched |= mode == "campaign"
        if mode == "campaign":
            self.owned_process_only = True
        return mode

    def authorize_tool(self, name, arguments, test_only=False):
        """TESTING (switched on explicitly) checks nothing. PLAY (the default) checks no FAIR/META rule but refuses
        the test tools and the hidden save reads. In a CAMPAIGN (FAIR or META) a test tool is refused
        (test_tool_not_in_campaign: live zs c5, 10 Dec, an effect ran in a FAIR campaign) and nothing is marked; every
        other tool goes through the play policy."""
        if self.mode == "campaign" or self._campaign_latched or arguments.get("mode") == "campaign":
            self.set_mode("campaign")
            if test_only:
                from .errors import ModeRefused
                raise ModeRefused(f"{name} is a test tool: never in a campaign (fair or meta: no console, effects, "
                                  f"events or save edits); mod testing runs in a separate testing session; nothing "
                                  f"was sent and the run stays as clean as it was",
                                  {"error": "test_tool_not_in_campaign"})
            return self.play_policy.authorize(name, arguments, test_only=False)
        if self.mode == "play":
            from .errors import ModeRefused
            if test_only:
                raise ModeRefused(f"{name} is a test tool and this server runs in play mode. Switch test mode on, then "
                                  f"restart the client: HOI4_TEST_MODE=1 in the env block of the client's server entry, or "
                                  f"HOI4_LIVE_MODE=test, or \"mode\": \"test\" in config.json (of an install: the file beside "
                                  f"the app folder, not the one in it)", {"error": "test_mode_required"})
            if name in PLAY_LIMITED and arguments.get("query", "info") not in PLAY_LIMITED[name]:
                raise ModeRefused(f"{name} {arguments.get('query')!r} reads values the player's interface does "
                                  f"not show; only {sorted(PLAY_LIMITED[name])} outside test mode",
                                  {"error": "hidden_by_fog"})

    def mark_test_tool(self, name, arguments):
        """Record that a test tool ran in this campaign: the run is no longer a clean FAIR/META run (never bar
        evidence, never a FAIR showcase). One JSON line in <artifacts>/test_marks.jsonl, kept in test_marks for
        hoi4_status and the report. Written before the tool runs, since a failed call may still have typed."""
        import json
        try:
            from .tools.campaign_loop_tools import current_date
            date = current_date(self)
        except Exception:
            date = None
        mark = {"tool": name, "unix_ms": int(time.time() * 1000), "game_date": date,
                "rules": getattr(self.play_policy, "mode", None),
                "request": {k: v for k, v in (arguments or {}).items() if k != "lease_token"}}
        self.test_marks.append(mark)
        try:
            os.makedirs(self.artifacts_dir, exist_ok=True)
            with open(os.path.join(self.artifacts_dir, "test_marks.jsonl"), "a", encoding="utf-8") as f:
                f.write(json.dumps(mark, default=str) + "\n")
        except OSError as exc:
            from .errors import ToolError
            raise ToolError(f"the run mark could not be written, nothing was sent: {exc}",
                            {"error": "run_mark_unwritable"})
        log.warning("run mark: %s", mark)
        return mark

    def prepare_config_session(self):
        """Take byte-exact backups before campaign launch or playset mutation."""
        if self.config_session is None or self.config_session.manifest["state"] == "restored":
            from .game.session_backup import ConfigSession
            self.config_session = ConfigSession.begin(
                self.cfg.user_dir, os.path.join(self.cfg.artifacts_dir, "config_backups"))
        return self.config_session

    def restore_configs_after_exit(self):
        """Restore only when the retained owned launch has verifiably exited.

        Unknown external/game rewrites remain conflicts, never blindly accepted
        as owned writes. A recovery journal stays outside Git for those cases.
        """
        from .game import process
        if self.config_session is None:
            return None
        state = process.launch_status(self.launched_pid)
        if not state or state["running"] or process.running_pids(self.cfg["window"]["process_name"]):
            raise ToolError("owned launch exit is not verified or another game is running; configuration preserved")
        game = self.config_session.manifest.get("game")
        if game and game["phase"] != "exited":
            self.config_session.mark_game_exited(self.config_owner_id, attest_game_files=True)
        return self.config_session.restore()

    @property
    def dlc_backup_root(self):
        return os.path.join(self.cfg.artifacts_dir, "dlc_backups")

    def restore_dlc_after_exit(self):
        """Undo this session's hoi4_prepare once the game has exited. None when nothing was prepared.

        A failure is reported in the result and never raised: the shutdown that called this already succeeded, and
        the journal stays for `hoi4_prepare action=restore`."""
        if not self.dlc_prepared:
            return None
        from .game import dlc_prepare, process
        # the process list can still show the game for a few seconds after it exited: give it a short grace first
        if not process.wait_no_game(self.cfg["window"]["process_name"], self.dlc_restore_grace_s):
            return {"restored": [], "removed": [], "conflicts": {},
                    "error": "a game is still running; the DLC files stay in place until it exits"}
        try:
            out = dlc_prepare.restore(self.cfg.user_dir, self.dlc_backup_root)
        except (ToolError, OSError) as exc:        # a file in use on Windows raises PermissionError
            return {"restored": [], "removed": [], "conflicts": {}, "error": str(exc)}
        if not out["conflicts"]:
            self.dlc_prepared = False
        return out

    # ------------------------------------------------------------------ per-call context
    def begin_call(self, name, progress=None, cancel=None):
        """Enter a tool call; nested calls (hoi4_scenario steps) inherit the outer progress and cancel hooks.
        Returns the previous context for end_call()."""
        prev = (getattr(self._call, "name", None), getattr(self._call, "progress", None),
                getattr(self._call, "cancel", None))
        self._call.name = name
        self._call.progress = progress if progress is not None else prev[1]
        self._call.cancel = cancel if cancel is not None else prev[2]
        return prev

    def end_call(self, prev=None):
        prev = prev or (None, None, None)
        self._call.name, self._call.progress, self._call.cancel = prev

    def report(self, message, value=None, total=None):
        """Progress notification to the client (if it asked for progress) and a heartbeat for the lock."""
        log.info("progress: %s", message)
        cb = getattr(self._call, "progress", None)
        if cb:
            try:
                cb(message, value, total)
            except Exception as e:          # a closed client pipe must never abort an action half-way
                log.warning("progress callback failed: %s", e)
        if self.lock.held_by_us():
            self.lock.refresh()

    def check_cancel(self):
        ev = getattr(self._call, "cancel", None)
        if ev is not None and ev.is_set():
            raise Cancelled("cancelled by the client")

    def sleep(self, seconds):
        """Sleep in small steps so cancellation is noticed."""
        t0 = time.time()
        try:
            self._sleep(seconds)
        finally:
            perf.add("sleep", time.time() - t0)

    def _sleep(self, seconds):
        end = time.time() + seconds
        while True:
            self.check_cancel()
            left = end - time.time()
            if left <= 0:
                return
            time.sleep(min(0.25, left))

    # ------------------------------------------------------------------ members
    @property
    def ocr(self):
        if self._ocr is None:
            from .ocr.winocr import OcrHost
            o = self.cfg["ocr"]
            self._ocr = OcrHost(o["language"], o["idle_shutdown_seconds"], o["request_timeout_seconds"])
            perf.instrument(self._ocr, ["recognize"], "ocr")
        return self._ocr

    def begin_telemetry(self):
        """A load or new game can append to the same log, even at the same game date."""
        self._telemetry_start = self.logs._stat("game")
        self.telemetry_days_dropped = sum(map(len, self._telemetry.history.values())) if self._telemetry else 0
        self._telemetry = None

    @property
    def telemetry(self):
        """The telemetry store (HOI4LIVE lines of game.log), refreshed on every access (a cheap byte delta)."""
        if self._telemetry is None:
            from .telemetry.parser import TelemetryStore
            self._telemetry = TelemetryStore(os.path.join(self.cfg.logs_dir, "game.log"))
            mark = getattr(self, "_telemetry_start", None)
            if mark:
                self._telemetry.offset, self._telemetry.head = mark.size, mark.head
            try:
                from .telemetry import modgen
                man = modgen.read_manifest(self.cfg.user_dir) or {}
                self._telemetry.set_catalog(man.get("techs"))
                self._telemetry.set_focus_catalog(man.get("focuses"), man.get("generation"))
            except Exception as e:
                log.warning("telemetry catalog not read: %s", e)
        try:
            self._telemetry.refresh()
        except OSError as e:
            log.warning("telemetry refresh failed: %s", e)
        if self.mode == "campaign":
            from .telemetry import modgen
            manifest = modgen.read_manifest(self.cfg.user_dir)
            if not modgen.campaign_compatible(manifest):
                raise ToolError("campaign telemetry is not installed; enable it while the game is closed",
                                {"error": "campaign_telemetry_required"})
            if self._telemetry.generation != manifest["generation"]:
                raise ToolError("no fresh records from this campaign telemetry generation yet",
                                {"error": "campaign_telemetry_not_active"})
        return self._telemetry

    def require_game(self):
        hwnd = self.window.require()
        if self.owned_process_only:
            self.require_owned_game()
        return hwnd

    def require_owned_game(self):
        """Validate our launch, including creation time, without reading game memory."""
        from .memory.winproc import MemoryReadError
        identity = self.launched_identity
        if identity is None or self.launched_pid != identity.pid:
            raise ToolError("this session did not launch the game; wait for it to exit, then hoi4_launch",
                            {"error": "unowned_process"})
        # A second game must not redirect UI actions away from the owned instance.
        if not self.window.find() or self.window.pid != identity.pid:
            raise ToolError("the game window does not belong to this session's launch",
                            {"error": "unowned_process"})
        try:
            current = self.platform.capture_process_identity(identity.pid, identity.executable_path)
        except (OSError, MemoryReadError) as exc:
            raise ToolError("owned game exited or its identity cannot be verified",
                            {"error": "unowned_process"}) from exc
        if current != identity:
            raise ToolError("game PID was reused; refusing access", {"error": "unowned_process"})
        return identity

    def memory_snapshot(self, clock_only=False):
        """Prefer the installed, build-checked reader. Legacy layouts require our own launch."""
        if getattr(self, "native_reader", None) and self.native_reader.binary:
            from .platform.native_reader import player_snapshot
            return player_snapshot(self, economy=not clock_only, divisions=not clock_only)
        from .memory.winproc import ReadOnlyProcess, MemoryReadError
        from .memory.reader import MemoryReader
        from .memory.pe import load_rtti
        identity = self.require_owned_game()
        if self.platform.name != "windows":
            from .errors import CapabilityUnavailable
            raise CapabilityUnavailable("live memory layout", self.platform.name,
                                        "no independently validated build/architecture layout is registered",
                                        "Use fresh own-country telemetry and UI observations")
        try:
            if self._memory_process is None or self._memory_process.closed:
                img, rtti = load_rtti(identity.executable_path)
                proc = ReadOnlyProcess(identity, owned=True)
                try:
                    module = proc.module_info()
                    reader = MemoryReader(proc, module.base, img.build_key, rtti, module_size=module.size)
                except BaseException:
                    proc.close()
                    raise
                self._memory_process, self._memory_reader = proc, reader
            return self._memory_reader.clock_snapshot() if clock_only else self._memory_reader.snapshot()
        except (OSError, MemoryReadError, ValueError) as exc:
            raise ToolError(str(exc), {"error": "memory_unavailable", "fallback": "hoi4_briefing"}) from exc

    # ------------------------------------------------------------------ capture
    def grab(self, focus=None):
        """Screenshot of the game client as an RGB numpy array.

        ddagrab copies the monitor, so the game must be on top. When the lock is ours (acting tools) the game is
        brought to the foreground first; read-only callers get PrintWindow when it works, otherwise ddagrab of
        whatever is visible (flagged in self.capturer.last_method)."""
        self.require_game()
        if focus is None:
            focus = self.lock.held_by_us()
        if focus and not self.window.is_foreground():
            self.window.ensure_foreground()
            time.sleep(0.3)
        try:
            return self.capturer.grab()
        except ToolError as e:
            # a blank PrintWindow frame and a ddagrab timeout happen now and then while the game is busy (seen
            # in phase 4 right after painting a battle plan line): one more try after a pause
            log.warning("capture failed (%s); retrying", e)
            time.sleep(1.0)
            return self.capturer.grab()

    def artifact(self, img, name):
        return save_artifact(img, self.artifacts_dir, name)

    def artifact_path(self, name):
        os.makedirs(self.artifacts_dir, exist_ok=True)
        return os.path.join(self.artifacts_dir, name)

    def park_cursor(self):
        """Compatibility hook: leave the cursor at its last intentional position.

        Automatic edge parking can scroll the map and surprises the user. A
        tooltip/action must move only to its actual observed target.
        """
        return None

    # ------------------------------------------------------------------ lifecycle
    def shutdown(self):
        run = getattr(self, "clock", None)
        if run is not None and not run.done.is_set():
            # a background advance must not leave the game running unattended: stop it (it pauses the game)
            try:
                run.stop()
                run.join(20)
            except Exception:
                pass
            if not run.done.is_set():
                log.warning("session shutdown deferred: background clock still owns resources")
                return False
        # Release only input held by this adapter, while it still owns the
        # desktop lease. Never race a tool which is midway through an action.
        if not self.ui_mutex.acquire(timeout=1):
            log.warning("session shutdown deferred: input action still running")
            return False
        try:
            close_input = getattr(self.input, "close", None)
            if callable(close_input):
                close_input()
        except Exception:
            log.exception("could not release session-held input during shutdown")
        finally:
            self.ui_mutex.release()
        if getattr(self, "_shortcut_run", None) is not None:
            try:
                from .platform import windows_shortcuts
                windows_shortcuts.finish(self)
            except (OSError, ValueError):
                log.exception("could not finish the private test launch")
        try:
            if getattr(self, "native_reader", None):
                self.native_reader.close()
            if self._memory_process is not None:
                self._memory_process.close()
                self._memory_process = self._memory_reader = None
        except Exception:
            pass
        try:
            if self._ocr is not None:
                self._ocr.close()
                self._ocr = None
        except Exception:
            pass
        try:
            self.lock.release_all()
        except Exception:
            pass
