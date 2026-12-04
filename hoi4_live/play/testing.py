"""Testing mode through the hoi4-live-play proxy: the user's running game, no campaign plan, every tool open.

`hoi4-live mcp` is the one command an MCP client starts. While no campaign runs (`hoi4-live play`), the proxy serves
a testing session from here: on the first tool call it finds the one game process of this user (the configured
executable), makes a run folder `runs/<stamp>-testing` with no plan.json (so the native runtime serves a testing
session: console, effects, events, logs, screenshots, no FAIR or META rule), attaches to the game and starts the
native runtime on that folder. Calls are forwarded with the input lease and a request id added, and the runtime's
answer is passed through whole (images included). When the game process is gone, the next call answers one finding
`game_exited` with the last actions, the tails of the game's crash logs and its newest crash folders; the call after
that attaches again to a new game.

`hoi4-live test --launch` (macOS and Linux: `launch_for_testing`) starts the game executable itself with `-debug`
for a testing session: never through Steam and never while Steam runs (Steam would show the game as played), the
process it starts is the one it owns and waits for, and the game's settings files are copied before the start and
put back after the game exits when the game changed them. Nothing here starts the game unless the user ran that
command in a terminal.

Every outside effect (process listing, attach, the runtime, the clock) is an argument, so the whole path is tested
without a game.
"""

import collections
import json
import os
import shutil
import subprocess
import threading
import time

from . import game, runs, supervisor
from . import checks
from .sweep import SWEEP_TOOL, sweep

STATIC_TOOL = {
    "name": "hoi4_ui_static",
    "description": "Files only, no game needed: a mod's interface checked before the game starts: sprites a .gui "
                   "names that no .gfx defines, mod sprites whose texture is in no layer, .gui text and tooltip keys "
                   "without localisation, duplicate sprite / window / localisation definitions, scripted GUI "
                   "window names no .gui element has. Every finding is a CANDIDATE until confirmed live. game "
                   "defaults to the running or configured game's folder.",
    "inputSchema": {"type": "object", "properties": {
        "mod": {"type": "string", "minLength": 1}, "game": {"type": "string"},
        "language": {"type": "string", "default": "english"}}, "required": ["mod"], "additionalProperties": False},
}
from .native import Native, NativeError

HOLDER = "hoi4-live-test"
LEASE_SECONDS = 900
RENEW_EVERY = 300
LAST_ACTIONS = 15
LOG_TAIL = 40
CRASH_LOGS = ("exceptions.log", "error.log", "system_debug.log")
STEAM_NAMES = {"steam", "steam_osx", "steamwebhelper", "steam helper", "steam.exe", "steamwebhelper.exe"}
NO_GAME = ("No game is running and no campaign is active. Start Hearts of Iron IV with your mods (or, in a "
           "terminal, `hoi4-live test --launch` starts it with -debug), start or load a game, then call again: "
           "this server then attaches and serves a testing session (every tool, no campaign rules).")


def _error(code, message, **extra):
    body = {"error": dict({"code": code, "message": message}, **extra)}
    return {"content": [{"type": "text", "text": json.dumps(body, ensure_ascii=False)}], "isError": True}


def _ok(body):
    return {"content": [{"type": "text", "text": json.dumps(body, ensure_ascii=False)}], "isError": False}


def _body(result):
    """The JSON body of a native tool result (its first text item), or {}."""
    for item in (result or {}).get("content") or []:
        if isinstance(item, dict) and item.get("type") == "text":
            try:
                body = json.loads(item.get("text") or "")
                return body if isinstance(body, dict) else {"result": body}
            except ValueError:
                return {"text": item.get("text")}
    return {}


def tail(path, lines=LOG_TAIL):
    try:
        with open(path, "rb") as f:
            f.seek(0, os.SEEK_END)
            size = f.tell()
            f.seek(max(0, size - 64 * 1024))
            text = f.read().decode("utf-8", errors="replace")
    except OSError:
        return None
    return text.splitlines()[-lines:]


def crash_evidence(user_dir, since=None):
    """The game's own crash traces: the tails of its logs and the newest crash folders (newer than `since`)."""
    out = {"logs": {}, "crash_folders": []}
    if not user_dir:
        return out
    for name in CRASH_LOGS:
        lines = tail(os.path.join(user_dir, "logs", name))
        if lines is not None:
            out["logs"][name] = lines
    folder = os.path.join(user_dir, "crashes")
    try:
        entries = [(os.path.getmtime(os.path.join(folder, n)), n) for n in os.listdir(folder)]
    except OSError:
        entries = []
    for mtime, name in sorted(entries, reverse=True)[:3]:
        if since is None or mtime >= since - 5:
            out["crash_folders"].append(os.path.join(folder, name))
    return out


def native_factory(binary, run):
    return Native([binary, "--session", os.path.join(run, "session.json"), "--mac-input", run],
                  os.path.join(run, "native.stderr"))


class TestingSession:
    """One testing session at a time, against the user's running game; started on the first call."""

    def __init__(self, prefix, binary, exe, user_dir, finder=game.find_games, attacher=None, factory=native_factory,
                 alive=None, clock=time.time, new_run=runs.new_run):
        from . import start  # the attach helper; imported here so start.py may import this module
        self.prefix = prefix
        self.binary = binary
        self.exe = exe
        self.user_dir = user_dir
        self.finder = finder
        self.attacher = attacher or start.attach
        self.factory = factory
        self.alive = alive or start.pid_alive
        self.clock = clock
        self.new_run = new_run
        self.lock = threading.RLock()
        self.native = None
        self.run = None
        self.pid = None
        self.started = None
        self.tools = []
        self.leased = set()
        self.takes_request_id = set()
        self.token = None
        self.last_renew = 0.0
        self.counter = 0
        self.last = collections.deque(maxlen=LAST_ACTIONS)
        self.findings = []

    # ---------------------------------------------------------------------------------------------- start / end
    def _close(self):
        native, self.native = self.native, None
        if native is not None:
            try:
                if self.token and native.alive():
                    native.call("hoi4_input_lease", {"op": "release", "lease_token": self.token}, timeout=10)
            except Exception:  # noqa: BLE001 - closing anyway
                pass
            try:
                native.close()
            except Exception:  # noqa: BLE001
                pass
        self.token = None

    def _stderr_code(self):
        lines = tail(os.path.join(self.run, "native.stderr"), 20) if self.run else None
        return supervisor.stderr_code("\n".join(lines or [])) or "native_start_failed"

    def game_gone(self):
        """The finding for a game process that went away under the session (a crash or a close)."""
        finding = {"code": "game_exited",
                   "message": "the game process %s is gone; a crash or a close. The last actions and the game's "
                              "own crash traces follow; the next call attaches to a new game." % self.pid,
                   "run": self.run, "pid": self.pid, "at_unix": int(self.clock()),
                   "last_actions": list(self.last)}
        finding.update(crash_evidence(self.user_dir, self.started))
        self.findings.append(finding)
        try:
            runs.write_json(os.path.join(self.run, "game_exited.json"), finding)
        except (OSError, TypeError):
            pass
        self._close()
        self.pid = None
        self.last.clear()
        return finding

    def ensure(self):
        """None when the session serves; else an MCP error result saying why."""
        if self.native is not None and self.pid and not self.alive(self.pid):
            finding = self.game_gone()
            return _error("game_exited", finding["message"], finding=finding)
        if self.native is not None and self.native.alive():
            return None
        if self.native is not None:          # the runtime exited while the game still runs
            code = self._stderr_code()
            self._close()
            return _error(code, "the native runtime exited: %s (details: %s); the next call starts it again"
                          % (supervisor.START_STEPS.get(code, "see native.stderr"),
                             os.path.join(self.run, "native.stderr")))
        if not self.binary or not os.path.isfile(self.binary):
            return _error("native_missing", "the native runtime is not installed at %s: run hoi4-live doctor"
                          % self.binary)
        pids = self.finder(self.exe) if self.exe else []
        if not pids:
            return _error("no_game", NO_GAME, exe=self.exe)
        if len(pids) > 1:
            return _error("several_games", "more than one game process of this user runs (%s): close all but one"
                          % ", ".join(map(str, pids)))
        if self.run is None or self.pid != pids[0]:
            self.run = self.new_run(self.prefix, "testing")
            runs.write_json(os.path.join(self.run, "testing.json"),
                            {"kind": "testing", "pid": pids[0], "exe": self.exe, "started_unix": int(self.clock())})
            ok, text = self.attacher(self.binary, pids[0], self.run)
            if not ok:
                self.run = None
                return _error("attach_failed", "could not attach to the game (process %d): %s; run hoi4-live doctor"
                              % (pids[0], text[-600:]))
            runs.link_saves(self.user_dir, self.run)
        self.pid = pids[0]
        self.started = self.started or self.clock()
        native = self.factory(self.binary, self.run)
        try:
            native.initialize()
            listed = native.tools()
        except Exception:  # noqa: BLE001 - its reason is in its stderr
            listed = None
        if listed is None or not native.alive():
            self.native = native
            code = self._stderr_code()
            self._close()
            return _error(code, "the native runtime did not start: %s (details: %s)"
                          % (supervisor.START_STEPS.get(code, "see native.stderr"),
                             os.path.join(self.run, "native.stderr")))
        self.native = native
        self.tools = listed
        self.leased = {t["name"] for t in listed if supervisor.takes(t, "lease_token")}
        self.takes_request_id = {t["name"] for t in listed if supervisor.takes(t, "request_id")}
        self._acquire()
        return None

    def _acquire(self):
        err, lease = self.native.call("hoi4_input_lease", {"op": "acquire", "holder": HOLDER,
                                                          "seconds": LEASE_SECONDS})
        self.token = None if err else lease.get("lease_token")
        self.last_renew = self.clock()
        return self.token

    def _renew(self):
        if not self.token or self.clock() - self.last_renew < RENEW_EVERY:
            return
        err, _ = self.native.call("hoi4_input_lease", {"op": "renew", "lease_token": self.token,
                                                      "seconds": LEASE_SECONDS})
        self.last_renew = self.clock()
        if err:
            self._acquire()

    # ---------------------------------------------------------------------------------------------- calls
    def player_tools(self):
        if not self.tools:
            return None
        shown = supervisor.player_tools(self.tools)
        for tool in shown:
            if tool.get("name") == "hoi4_check_trigger":
                (tool.get("inputSchema") or {}).setdefault("properties", {})["explain"] = {
                    "type": "boolean", "description": "a false OR/AND/scope block is asked again by its children "
                                                      "(this session; two levels)"}
        return shown + self.extra_tools()

    @staticmethod
    def extra_tools():
        """The tools this session adds to the runtime's own."""
        return [dict(SWEEP_TOOL), dict(STATIC_TOOL), dict(checks.CHECK_FOCUS_TOOL), dict(checks.SMOKE_TOOL)]

    def status(self):
        return {"mode": "testing", "state": "serving" if self.native is not None else "not attached",
                "run": self.run, "game_pid": self.pid, "lease": bool(self.token),
                "last_actions": list(self.last), "findings": len(self.findings),
                "next": None if self.native is not None else NO_GAME}

    def _native_args(self, name, args):
        args = dict(args or {})
        if (name in self.leased or (name in supervisor.LEASED_WITH and supervisor.LEASED_WITH[name] in args)) \
                and self.token:
            args["lease_token"] = self.token
        if name in self.takes_request_id and "request_id" not in args:
            self.counter += 1
            args["request_id"] = "t%d-%d" % (int(self.started or 0) % 100000, self.counter)
        return args

    def _forward(self, name, args):
        try:
            result = self.native.rpc("tools/call", {"name": name, "arguments": self._native_args(name, args)})
        except NativeError as exc:
            if self.pid and not self.alive(self.pid):
                finding = self.game_gone()
                return _error("game_exited", finding["message"], finding=finding)
            return _error(exc.code, exc.message)
        if result.get("isError") and (_body(result).get("error") or {}).get("code") == "lease_expired":
            if self._acquire():
                return self._forward(name, args)
        return result

    def _forward_logged(self, name, arguments):
        self.last.append({"tool": name, "args": {k: v for k, v in arguments.items() if k != "lease_token"},
                          "unix": int(self.clock())})
        return self._forward(name, arguments)

    def call(self, name, arguments):
        """The MCP result of one tool call in the testing session (content passed through, images included)."""
        arguments = arguments or {}
        with self.lock:
            if name == "hoi4_run":
                op = arguments.get("op")
                if op == "stop":
                    self._close()
                    return _ok({"stopped": True, "mode": "testing", "run": self.run,
                                "message": "the testing session let go of the game (it keeps running)"})
                if op in (None, "status"):
                    return _ok(dict(self.status(), findings_list=self.findings[-3:]))
                return _error("invalid_arguments", "in a testing session hoi4_run takes op status or stop")
            if name == STATIC_TOOL["name"]:          # files only: no game needed
                return self._static(arguments)
            refused = self.ensure()
            if refused is not None:
                return refused
            self._renew()
            if name == "hoi4_batch":
                return self._batch(arguments)
            if name == SWEEP_TOOL["name"]:
                return self._sweep(arguments)
            if name == checks.CHECK_FOCUS_TOOL["name"]:
                return _ok(checks.check_focus(self.call, self.roots(), arguments.get("focus") or "",
                                              arguments.get("tag")))
            if name == checks.SMOKE_TOOL["name"]:
                if not arguments.get("namespace"):
                    return _error("invalid_arguments", "namespace: the events' namespace")
                body = checks.smoke_namespace(self.call, self.roots(), arguments,
                                              lambda: bool(self.pid) and self.alive(self.pid))
                if body.get("stopped") and self.native is not None:
                    body["blocker"] = self.game_gone()
                return _ok(body)
            if name == "hoi4_check_trigger" and "explain" in arguments:
                want = arguments.pop("explain")
                first = self._forward_logged(name, arguments)
                return checks.explain(self.call, arguments, first, depth=2) if want else first
            if name in supervisor.HIDDEN or name not in {t["name"] for t in self.tools}:
                return _error("tool_not_available", "%s is not a tool of this runtime" % name)
            result = self._forward_logged(name, arguments)
            if result.get("isError") and (_body(result).get("error") or {}).get("code") in supervisor.GONE \
                    and self.pid and not self.alive(self.pid):
                finding = self.game_gone()
                return _error("game_exited", finding["message"], finding=finding)
            return result

    def game_dir(self):
        """<game>/hoi4.app/Contents/MacOS/hoi4 on macOS, <game>/hoi4 elsewhere: the folder with interface/."""
        game_dir = os.path.dirname(self.exe) if self.exe else None
        while game_dir and not os.path.isdir(os.path.join(game_dir, "interface")) \
                and os.path.dirname(game_dir) != game_dir:
            game_dir = os.path.dirname(game_dir)
        return game_dir if game_dir and os.path.isdir(os.path.join(game_dir, "interface")) else None

    def roots(self):
        return checks.content_roots(self.game_dir(), self.user_dir or "")

    def _static(self, args):
        from .. import ui_static
        game_dir = args.get("game") or self.game_dir()
        if not args.get("mod"):
            return _error("invalid_arguments", "mod: the mod's folder")
        try:
            return _ok(ui_static.check(args["mod"], game_dir or "", args.get("language") or "english"))
        except ValueError as exc:
            return _error("invalid_arguments", str(exc))

    def _sweep(self, args):
        body, images = sweep(self.call, self.tools, args, lambda: bool(self.pid) and self.alive(self.pid))
        if body.get("stopped") and self.native is not None:
            body["blocker"] = self.game_gone()
        result = _ok(body)
        result["content"] += images
        return result

    def _batch(self, args):
        calls = args.get("calls")
        if not isinstance(calls, list) or not 1 <= len(calls) <= 20:
            return _error("invalid_arguments", "calls must list 1 to 20 items, each [tool, {arguments}]")
        results, images = [], []
        for n, item in enumerate(calls):
            if not isinstance(item, list) or not item or not isinstance(item[0], str) \
                    or (len(item) > 1 and not isinstance(item[1], dict)) or item[0] in ("hoi4_batch", "hoi4_run"):
                results.append({"n": n, "isError": True, "body": {"error": {"code": "invalid_arguments",
                                "message": "each item is [tool, {arguments}] (not hoi4_batch or hoi4_run)"}}})
                continue
            out = self.call(item[0], dict(item[1]) if len(item) > 1 else {})
            body = _body(out)
            results.append({"n": n, "tool": item[0], "isError": bool(out.get("isError")),
                            "body": body if args.get("full") else supervisor.shrink(body, 1500)})
            images += [c for c in out.get("content") or [] if isinstance(c, dict) and c.get("type") == "image"]
            if (body.get("error") or {}).get("code") == "game_exited":
                break
        result = _ok({"results": results})
        result["isError"] = all(r["isError"] for r in results)
        result["content"] += images
        return result

    def close(self):
        with self.lock:
            self._close()


def from_config(prefix, binary):
    """The testing session of this install: the game executable and user folder from the user's settings."""
    exe = user_dir = None
    try:
        from .. import config
        cfg = config.get()
        exe = cfg.game_exe if cfg.game_dir else None
        user_dir = cfg.user_dir
    except Exception:  # noqa: BLE001 - no settings: the session answers no_game with the step
        pass
    return TestingSession(prefix, binary, exe, user_dir)


# -------------------------------------------------------------------------------------------------------------
# hoi4-live test --launch: the game started with -debug, owned, its settings put back


def steam_running(processes):
    return sorted({os.path.basename(path).lower() for _pid, _uid, path in processes
                   if os.path.basename(path).lower() in STEAM_NAMES})


def launch_for_testing(prefix, exe, user_dir, out, extra=(), system=None, processes=None, popen=subprocess.Popen,
                       finder=game.find_games, allow_steam=False, wait=True, now=None):
    """Start the game executable with -debug, wait for it to exit, put its settings files back. Exit code."""
    system = system or game.system_name()
    if system == "windows":
        out.write("On Windows the Python server starts the game for testing: hoi4_launch with debug true.\n")
        return 2
    if not exe or not os.path.isfile(exe):
        out.write("The game executable was not found (%s): run hoi4-live game-dir with the game's folder.\n" % exe)
        return 2
    if finder(exe):
        out.write("The game already runs: no launch needed. Your MCP client's hoi4-live-play server (hoi4-live mcp) "
                  "attaches to it on its first call.\n")
        return 0
    rows = game.list_processes(system) if processes is None else processes
    steam = steam_running(rows)
    if steam and not allow_steam:
        out.write("Steam is running (%s). This command starts the game binary itself and never while Steam runs; "
                  "close Steam first, or start the game from Steam with -debug in its launch options.\n"
                  % ", ".join(steam))
        return 3
    run = runs.new_run(prefix, "testing-launch", now)
    if user_dir and os.path.isdir(user_dir):
        runs.record_user_files(user_dir, run)
    args = [exe, "-debug"] + [a for a in extra if a]
    process = popen(args, cwd=os.path.dirname(exe), stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                    stderr=subprocess.DEVNULL, start_new_session=True)
    owned = {"pid": process.pid, "args": args, "started_unix": int(time.time()), "run": run}
    runs.write_json(os.path.join(run, "launched.json"), owned)
    out.write("Started the game for testing (process %d, %s). Start or load a game in it; your MCP client's "
              "hoi4-live-play server (hoi4-live mcp) attaches on its first call and serves a testing session.\n"
              "This terminal waits for the game to exit and then puts its settings files back (Ctrl+C stops "
              "waiting; the game keeps running and its files are left as they are).\nRun folder: %s\n"
              % (process.pid, " ".join(args[1:]), run))
    if not wait:
        return 0
    try:
        code = process.wait()
    except KeyboardInterrupt:
        out.write("\nStopped waiting; the game keeps running.\n")
        return 130
    restored = restore_user_files(run)
    owned.update(exit_code=code, ended_unix=int(time.time()), restored=restored)
    runs.write_json(os.path.join(run, "launched.json"), owned)
    out.write("The game exited (code %s).%s\n" % (code, (" Settings put back: %s." % ", ".join(restored))
                                                   if restored else " Its settings files are unchanged."))
    return 0


def restore_user_files(run):
    """Copy back each settings file the game changed since record_user_files; the names restored."""
    before = runs.read_json(os.path.join(run, "user-files.json"))
    if not before:
        return []
    now = runs.user_files_state(before["user_dir"])
    restored = []
    for name in runs.USER_FILES:
        copy = os.path.join(run, "user-files", name)
        if before["files"].get(name) != now.get(name) and os.path.isfile(copy):
            shutil.copyfile(copy, os.path.join(before["user_dir"], name))
            restored.append(name)
    return restored


def main(argv=None):
    """hoi4-live test [--launch] [--allow-steam] [GAME ARGS...]: what a testing session needs, or start the game."""
    import argparse
    import sys
    from .proxy import native_binary
    parser = argparse.ArgumentParser(prog="hoi4-live test", description=main.__doc__)
    parser.add_argument("--prefix", required=True)
    parser.add_argument("--launch", action="store_true", help="start the game with -debug (never through Steam)")
    parser.add_argument("--allow-steam", action="store_true", help="launch even while Steam runs")
    parser.add_argument("extra", nargs="*", help="more game arguments, after --")
    args = parser.parse_args(argv)
    prefix = os.path.abspath(args.prefix)
    session = from_config(prefix, native_binary(prefix))
    out = sys.stdout
    if args.launch:
        return launch_for_testing(prefix, session.exe, session.user_dir, out, extra=args.extra,
                                  allow_steam=args.allow_steam)
    pids = session.finder(session.exe) if session.exe else []
    binary_ok = bool(session.binary and os.path.isfile(session.binary))
    out.write("Testing mode (the default): your MCP client's hoi4-live-play server (`hoi4-live mcp`) serves a testing "
              "session against the running game whenever no campaign runs: every tool, the console, effects, "
              "events, logs and screenshots, no FAIR or META rule.\n"
              "  native runtime: %s\n  game executable: %s\n  game running: %s\n"
              % (session.binary if binary_ok else "NOT INSTALLED (run hoi4-live doctor)", session.exe,
                 ", ".join(map(str, pids)) if pids else "no (start it, or: hoi4-live test --launch)"))
    return 0 if binary_ok else 1


if __name__ == "__main__":
    import sys
    sys.exit(main())
