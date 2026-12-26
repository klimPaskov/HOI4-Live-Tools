"""Session and safety tools: hoi4_status, hoi4_launch, hoi4_new_game, hoi4_load, hoi4_save, hoi4_shutdown, hoi4_lock."""

import os
import json
import time
import uuid

from .. import __version__
from ..errors import CapabilityUnavailable, ModeRefused, ToolError
from ..game import console, dlc_prepare, launch_errors, menu, process, saves, timectl, ui
from ..perception import popups as popups_mod
from ..perception import topbar
from ..platform import display_fit
from .common import MODE, apply_mode, attach, result
from .registry import PLANNED, ToolResult, all_tools, tool


@tool("hoi4_status",
      "Situation check without acting: is the game running, its window and version, the playset, the session mode, "
      "who holds the desktop lock, recent saves, log freshness and (look=true) what the screen shows: screen class, "
      "in-game date, running/paused, open popups and console. Call it first.",
      {"properties": {
          "look": {"type": "boolean", "default": True, "description": "read the screen (date, popups, screen class)"},
          "screenshot": {"type": "boolean", "default": False, "description": "attach a screenshot"}}},
      family="session", lock="none",
      examples=[{"args": {}, "note": "full status"}, {"args": {"look": False}, "note": "process/lock only, instant"}])
def hoi4_status(session, args):
    cfg = session.cfg
    hwnd = session.window.find()
    version, raw = process.game_version(cfg.game_dir) if cfg.game_dir else (None, None)
    data = {
        "server_version": __version__,
        "mode": session.mode,
        "session_kind": "campaign" if session.mode == "campaign" else "testing",
        "test_marks": list(getattr(session, "test_marks", [])),
        # a clean FAIR/META run is a campaign's property: None (not applicable) in testing
        "clean_run": (not getattr(session, "test_marks", [])) if session.mode == "campaign" else None,
        "play_policy": session.play_policy.summary() if hasattr(session, "play_policy") else None,
        "game": {"running": bool(hwnd), "pids": process.running_pids(cfg["window"]["process_name"]),
                 "version": version, "game_dir": cfg.game_dir, "user_dir": cfg.user_dir},
        "playset": process.playset(cfg.user_dir),
        "lock": session.lock.holder(),
        "recent_saves": saves.list_saves(session, limit=5) if os.path.isdir(cfg.saves_dir) else [],
        "logs": {n: (round(session.logs.idle_seconds(n), 1) if session.logs.idle_seconds(n) is not None else None)
                 for n in ("error", "game")},
        "tools": len(all_tools()),
        "planned_tools": PLANNED,
    }
    try:
        from ..perception import uiprofile
        data["ui_profile"] = uiprofile.summary()
    except Exception:
        pass
    data["logs_note"] = "seconds since last write"
    identity = getattr(session, "launched_identity", None)
    data["owned_launch"] = ({"pid": identity.pid, "creation_time": identity.creation_time,
                              "executable_path": identity.executable_path} if identity else None)
    data["owned_launch_status"] = process.launch_status(getattr(session, "launched_pid", None))
    try:
        from ..game import gamemode
        gm = gamemode.current(session)
        if gm.get("known"):
            data["game_mode"] = {k: gm.get(k) for k in ("ironman", "multiplayer", "difficulty", "players", "mods",
                                                        "player", "file")}
    except Exception:
        pass
    res = ToolResult("", data)
    if hwnd:
        try:
            x, y, w, h = session.window.client()
        except CapabilityUnavailable as exc:
            if args["look"] or exc.details.get("capability") != "window geometry":
                raise
            data["window"] = {"geometry_error": exc.details}
        else:
            data["window"] = {"title": session.window.title(), "client": [x, y, w, h],
                              "foreground": session.window.is_foreground()}
            frame = getattr(session.window, "frame", None)
            if frame:
                data["window"]["frame"] = list(frame)
                scale = session.window.frame_scale()
                if scale != (1.0, 1.0):
                    data["window"]["frame_scale"] = [round(scale[0], 4), round(scale[1], 4)]
                    data["window"]["note"] = ("the capture is smaller than the client area; coordinates in tool results "
                                              "are frame pixels and clicks are scaled to the client")
        if args["look"]:
            img = session.grab(focus=False)
            data["capture_method"] = session.capturer.last_method
            if not data["window"]["foreground"] and session.capturer.last_method == "ddagrab":
                data["warning"] = "the game is not the foreground window; the screen read may show other windows"
            state = ui.screen_mod.classify(img, session.ocr, session.logs.idle_seconds("game"))
            data["screen"] = state["screen"]
            data["console_open"] = state["console_open"]
            for k in ("panel", "window"):
                if state.get(k):
                    data[k] = state[k]
            if "date" in state:
                data["date"] = state["date"]["hoi4"]
                data["date_text"] = state["date"]["text"]
                ps, ev = topbar.pause_state(img)
                data["pause_hint"] = ps
            found = popups_mod.detect(img)
            data["popups"] = [{"kind": p.kind, "options": len(p.buttons), "box": p.box} for p in found]
            if args["screenshot"]:
                attach(res, session, img, "status")
    res.summary = (f"HOI4 {'running' if hwnd else 'not running'}; mode {session.mode}; "
                   f"screen {data.get('screen', '-')}" + (f" ({data['panel']} open)" if data.get("panel") else "")
                   + f"; date {data.get('date', '-')}; "
                   f"popups {len(data.get('popups', []))}")
    return res


def _validate_campaign_playset(cfg):
    """Only vanilla or the reviewed observational helper may enter a campaign.

    Other support mods require review before joining this allowlist. Never echo
    an unrelated private mod's descriptor or display name into the error.
    """
    from ..telemetry import modgen, playset
    try:
        with open(playset.dlc_load_path(cfg.user_dir), encoding="utf-8") as stream:
            data = json.load(stream)
    except FileNotFoundError:
        return
    except (OSError, ValueError):
        raise ToolError("campaign playset cannot be verified", {"error": "campaign_playset_unverified"})
    enabled = data.get("enabled_mods", []) if isinstance(data, dict) else None
    if not isinstance(enabled, list) or enabled not in ([], [playset.ENTRY]):
        raise ToolError("campaign launch requires vanilla or only the reviewed observational telemetry mod; "
                        "enable campaign telemetry while the game is closed to prepare a backed-up playset",
                        {"error": "campaign_mods_unreviewed"})
    if not enabled:
        return
    manifest = modgen.read_manifest(cfg.user_dir)
    if not modgen.campaign_compatible(manifest):
        raise ToolError("regenerate campaign-safe telemetry before launching",
                        {"error": "campaign_telemetry_unverified"})
    try:
        descriptor = modgen._read_script(modgen.descriptor_path(cfg.user_dir))
        expected = os.path.realpath(modgen.mod_dir(cfg.user_dir))
        matches = (isinstance(descriptor, dict) and isinstance(descriptor.get("path"), str)
                   and os.path.realpath(descriptor["path"]) == expected
                   and not descriptor.get("replace_path") and not descriptor.get("dependencies"))
    except (OSError, ValueError, TypeError):
        matches = False
    if not matches:
        raise ToolError("telemetry descriptor does not resolve to the reviewed observational helper",
                        {"error": "campaign_telemetry_descriptor_unverified"})


def _apply_dlc(session, source=None):
    """Copy the DLC files into the run's user folder. The launch order is: prepare, launch."""
    if session.mode == "campaign":
        raise ModeRefused("the DLC prepare step is for test runs with their own user folder; a campaign plays from "
                          "the normal user folder")
    process.refuse_running_steam()
    if process.running_pids(session.cfg["window"]["process_name"]):
        raise ToolError("the game is running; prepare the DLC files before launching it",
                        {"error": "dlc_prepare_game_running"})
    session.dlc_prepared = True            # set first: a copy that fails half way is still undone by the restore
    rep = dlc_prepare.apply(session.cfg.user_dir, source or session.cfg.dlc_source_dir, session.dlc_backup_root)
    session.dlc_prepared = not rep["same_folder"]
    return rep


@tool("hoi4_prepare",
      "Prepare the run's user folder for a launch without the Steam client, which keeps the DLC. A game started "
      "without the Steam client finds no DLC in a user folder that lacks launcher-v2.sqlite and dlc_signature. action=apply copies those two files from the normal user folder "
      "(config dlc_source_dir) into the run's folder (user_dir, e.g. a scratch folder set by HOI4_LIVE_USER_DIR) "
      "after backing up what they replace. action=restore puts the original state back once the game has exited "
      "(hoi4_shutdown does that by itself). action=status only reports. Nothing is copied when the run's folder is "
      "the normal one. Launch order: hoi4_prepare, hoi4_launch, test, hoi4_shutdown.",
      {"properties": {
          "action": {"type": "string", "enum": ["status", "apply", "restore"], "default": "apply"},
          "source_dir": {"type": "string",
                         "description": "folder to copy the two files from (default: config dlc_source_dir, the "
                                        "normal Paradox user folder)"},
          "force": {"type": "boolean", "default": False,
                    "description": "restore: also restore a file that changed after the copy (the changed file is kept "
                                   "next to the backup as <name>.after-run), and restore while a game still runs"}}},
      family="session", lock="none",
      annotations={"readOnlyHint": False, "destructiveHint": False, "idempotentHint": True},
      examples=[{"args": {}, "note": "copy the DLC files"},
                {"args": {"action": "status"}, "note": "what each folder holds and whether a prepare is needed"},
                {"args": {"action": "restore"}, "note": "after the game exited, if hoi4_shutdown was not used"}])
def hoi4_prepare(session, args):
    cfg = session.cfg
    action = args["action"]
    if action == "status":
        data = dlc_prepare.status(cfg.user_dir, args.get("source_dir") or cfg.dlc_source_dir, session.dlc_backup_root)
        data["steam_running"] = sorted({n for n, _ in process.steam_processes()})
        data["game_running"] = bool(process.running_pids(cfg["window"]["process_name"]))
        return result("DLC files: " + data["reason"], **data)
    if action == "apply":
        rep = _apply_dlc(session, args.get("source_dir"))
        if rep["same_folder"]:
            return result("the run's user folder is the normal one and has both DLC files; nothing to copy", **rep)
        return result(f"DLC files ready in {cfg.user_dir} ({len(rep['copied'])} copied); "
                      "hoi4_shutdown restores the folder", **rep)
    if process.running_pids(cfg["window"]["process_name"]) and not args["force"]:
        raise ToolError("the game is running; restore after it exited (force=true restores anyway)",
                        {"error": "dlc_restore_game_running"})
    rep = dlc_prepare.restore(cfg.user_dir, session.dlc_backup_root, force=args["force"])
    if not rep["conflicts"]:
        session.dlc_prepared = False
    if rep.get("nothing_to_restore"):
        return result("nothing to restore: no DLC prepare is active for this user folder", **rep)
    if rep["conflicts"]:
        return result(f"{len(rep['conflicts'])} file(s) left as they are: " + "; ".join(rep["conflicts"]), **rep)
    return result(f"user folder restored ({len(rep['restored'])} replaced by the original, "
                  f"{len(rep['removed'])} copies removed)", **rep)


def _check_launch_alive(session, pid, crashes_before):
    """Fail a launch at once when the owned process is gone or the game opened its fatal-error dialog (issue #30)."""
    identity = getattr(session, "launched_identity", None)
    created = identity.creation_time if identity is not None and getattr(identity, "pid", pid) == pid else None
    try:
        launch_errors.check_process(session, pid, created)
    except ToolError as exc:
        if session.dlc_prepared and not exc.details.get("dialog_pid"):
            session.restore_dlc_after_exit()
        new = process.crash_dirs(session.cfg.user_dir) - crashes_before
        if new:
            exc.details["crash"] = sorted(new)
        raise


def _wait_game_gone(session, pid, timeout):
    """True once the game process is really gone: the pid is dead and no longer listed, and it was not just a reused
    pid (creation time of the owned launch). An exit code seen a few seconds before the process list clears used to
    make hoi4_shutdown restore the DLC files too early (issue #29)."""
    identity = getattr(session, "launched_identity", None)
    created = identity.creation_time if identity is not None and getattr(identity, "pid", pid) == pid else None
    return process.wait_gone(pid, created, session.cfg["window"]["process_name"], timeout)


# A launch with a mod profile whose screen settled (the setup log idle this long) and reads as something other than
# a main menu on this many polls in a row stops with `main_menu_unrecognised` instead of waiting for the timeout (a
# mod's own main menu). Vanilla launches wait to the timeout.
MENU_UNRECOGNISED_IDLE_S = 45
MENU_UNRECOGNISED_POLLS = 6


def _ui_profile(session):
    """Resolve the interface profile (uiprofile) for the playset; an invalid profile stops the launch."""
    from ..perception import uiprofile
    prof = uiprofile.ensure(session)
    if prof.errors:
        raise ToolError("the interface profile is invalid: " + "; ".join(prof.errors),
                        {"error": "ui_profile_invalid", "errors": list(prof.errors)})
    return prof


@tool("hoi4_launch",
      "Start Hearts of Iron IV (normal, or -debug) with the current playset and wait for the main menu. If the game "
      "already runs it is left alone (restart=true quits it through its own menu first). The playset and settings "
      "are never changed. A -debug launch fails at once when the game reports a MAP_ERROR (it waits on an OK "
      "dialog), with the error lines and a screenshot; a normal launch lists them as map_errors. An overhaul mod's "
      "main menu, month names and window titles come from its own interface and localisation files, or from a "
      "hoi4_live_profile.json; a screen that settles without any main-menu anchor fails with "
      "main_menu_unrecognised and the anchors it looked for, instead of waiting for the timeout.",
      {"properties": {
          "debug": {"type": "boolean", "default": False, "description": "launch with -debug"},
          "wait_menu": {"type": "boolean", "default": True},
          "allow_user_dir_mismatch": {"type": "boolean", "default": False,
                                      "description": "launch even when the game's user folder (gameDataPath in "
                                                     "launcher-settings.json; on macOS and Linux a -userdir= "
                                                     "argument comes first) is not the folder this server reads"},
          "restart": {"type": "boolean", "default": False, "description": "quit a running game first"},
          "prepare_dlc": {"type": "boolean", "default": False,
                          "description": "copy launcher-v2.sqlite and dlc_signature into the run's user folder first "
                                         "(see hoi4_prepare); hoi4_shutdown puts the folder back"},
          "test_hotkeys": {
              "type": "array", "minItems": 1,
              "description": "Windows TESTING only. Start in a private profile with temporary shortcuts for "
                             "unbound buttons. Supply screen and action names from the GUI. Omit key to choose "
                             "a free letter or chord. For a saved map place, use screen hoi4_live_places and "
                             "action state_<id>. The temporary mod is removed after exit.",
              "items": {"type": "object", "required": ["screen", "action"], "additionalProperties": False,
                        "properties": {"screen": {"type": "string"}, "action": {"type": "string"},
                                       "key": {"type": "string"}}}},
          "timeout_s": {"type": "integer", "minimum": 30, "maximum": 1800, "default": 900},
          "mode": MODE}},
      family="session", lock="acting",
      examples=[{"args": {}, "note": "normal launch"}, {"args": {"debug": True}, "note": "debug build"},
                {"args": {"debug": True, "prepare_dlc": True}, "note": "scratch user folder: keep the DLC without Steam"}])
def hoi4_launch(session, args):
    from ..platform import windows_shortcuts
    if not windows_shortcuts.finish(session):
        raise ToolError("A private test is still using its shortcuts. Wait for that game to exit.")
    apply_mode(session, args)
    if "test_hotkeys" not in args:
        return _launch(session, args)
    try:
        run = windows_shortcuts.Run(session, args)
    except (OSError, KeyError, ValueError) as exc:
        raise ToolError(f"Could not prepare temporary shortcuts. {exc}", {"error": "test_hotkeys"}) from exc
    try:
        return _launch(session, args, run)
    finally:
        windows_shortcuts.finish(session)


def _launch(session, args, shortcut_run=None):
    cfg = session.cfg
    prof = _ui_profile(session)
    if process.running_pids(cfg["window"]["process_name"]) and not session.window.find():
        raise ToolError("a game process is already running without a usable owned window; not launching another",
                        {"error": "existing_process"})
    if session.window.find() and not args["restart"]:
        return result("HOI4 is already running; nothing launched", already_running=True,
                      pids=process.running_pids())
    launch_args = list(cfg["launch"]["debug_args" if args["debug"] else "args"])
    mismatch = process.user_dir_check(cfg.game_dir, cfg.user_dir, launch_args)
    if mismatch and not args.get("allow_user_dir_mismatch"):
        raise ToolError("not launching: the game would use a different user folder than this server reads. "
                        + mismatch["warning"] + " Pass allow_user_dir_mismatch=true to launch anyway.",
                        {"error": "user_dir_mismatch", **mismatch})
    if session.window.find() and args["restart"]:
        session.require_owned_game()
        menu.quit_to_desktop(session)
        pid = session.window.pid
        if not _wait_game_gone(session, pid, 90):
            raise ToolError("the running game did not exit through its menu; not relaunching")
        if getattr(session, "config_session", None) is not None:
            restored = session.restore_configs_after_exit()
            if restored and restored["conflicts"]:
                raise ToolError("configuration changed outside recorded writes; resolve preserved backup conflicts before relaunch",
                                {"config_restore": restored})
    display_warning = display_fit.warning(cfg.user_dir)
    if display_warning:
        session.report(display_warning)
    crashes_before = process.crash_dirs(cfg.user_dir)
    t0 = time.time()
    if session.mode == "campaign":
        session.play_policy.validate_launch_arguments(launch_args)
        _validate_campaign_playset(cfg)
    session.platform.preflight_game_launch()
    dlc = _apply_dlc(session) if args.get("prepare_dlc") else None
    backup = session.prepare_config_session() if session.mode == "campaign" else None
    if backup:
        session.config_owner_id = uuid.uuid4().hex
        backup.mark_game_starting(session.config_owner_id)
    from ..game import gamemode
    gamemode.begin_run(session, t0)
    session.logs.mark("launch", ("error", "game", "system", "setup"))   # before the start: early errors count too
    try:
        pid = process.launch(cfg.game_dir, launch_args)
    except (OSError, ToolError):
        if backup:
            backup.mark_game_exited(session.config_owner_id, attest_game_files=True)
            backup.restore()
        if dlc:
            session.restore_dlc_after_exit()
        raise
    session.launched_pid = pid
    if shortcut_run:
        shortcut_run.pid = pid
    session.launched_identity = session.platform.capture_process_identity(pid, cfg.game_exe)
    if shortcut_run:
        shortcut_run.lease.watch(session.launched_identity)
    if backup:
        backup.mark_game_started(session.config_owner_id)
    if hasattr(session.window, "bind_identity"):
        session.window.bind_identity(session.launched_identity)
    elif hasattr(session.window, "expected_identity"):
        session.window.expected_identity = session.launched_identity
    if getattr(session, "_memory_process", None) is not None:
        session._memory_process.close()
    session._memory_process = session._memory_reader = None
    session._telemetry = None
    session.date_uncertain = True
    data = {"pid": pid, "args": launch_args, "debug": args["debug"], "dlc_prepare": dlc,
            "ui_profile": "vanilla" if prof.is_vanilla else prof.summary(),
            "user_dir_check": mismatch,
            "owned_launch": {"pid": pid, "creation_time": session.launched_identity.creation_time,
                             "executable_path": session.launched_identity.executable_path}}
    if shortcut_run:
        data["test_hotkeys"] = shortcut_run.describe()
    if display_warning:
        data["display_warning"] = display_warning
    # window
    deadline = t0 + args["timeout_s"]
    while time.time() < deadline and not session.window.find():
        session.sleep(2)
        session.report("waiting for the game window")
        _check_launch_alive(session, pid, crashes_before)       # first: it names the exit code, dialog and log lines
        if process.crash_dirs(cfg.user_dir) - crashes_before:
            session.restore_dlc_after_exit()
            raise ToolError("the game crashed during startup", {"crash": sorted(process.crash_dirs(cfg.user_dir) - crashes_before)})
    if not session.window.find():
        raise ToolError("no game window appeared", data)
    data["window_after_s"] = round(time.time() - t0, 1)
    if args["wait_menu"]:
        # loading: logs move; the menu is up when they settle and OCR finds the main-menu buttons
        session.sleep(20)
        unrecognised = 0
        while time.time() < deadline:
            session.check_cancel()
            _check_launch_alive(session, pid, crashes_before)   # first: it names the exit code, dialog and log lines
            new = process.crash_dirs(cfg.user_dir) - crashes_before
            if new:
                session.restore_dlc_after_exit()
                raise ToolError("the game crashed during startup", {"crash": sorted(new)})
            session.window.close_notepad_logs()
            launch_errors.check(session, args["debug"])          # a MAP_ERROR dialog: fail now, not at the timeout
            idle = session.logs.idle_seconds("setup") or 0
            if idle > 10:
                try:
                    ok, texts = menu.main_menu_visible(session)
                except ToolError:
                    ok, texts = False, []
                launch_errors.check(session, args["debug"], texts)
                if ok:
                    break
                # a mod profile's settled screen that reads as something else: name what is missing. A vanilla
                # launch, or a garbled read of a main-menu label, keeps waiting to the timeout (a slow vanilla load
                # with text on screen, or an OCR that misreads "Single Player", is not a mod's own menu)
                other = (not prof.is_vanilla and bool(texts) and idle > MENU_UNRECOGNISED_IDLE_S
                         and not menu.near_main_menu(texts))
                unrecognised = unrecognised + 1 if other else 0
                if unrecognised >= MENU_UNRECOGNISED_POLLS:
                    raise menu.main_menu_unrecognised(texts, data)
            session.report(f"loading ({int(time.time() - t0)} s)")
            session.sleep(4)
        else:
            raise ToolError("timed out waiting for the main menu", data)
        session.window.pin_client()
        data["menu_after_s"] = round(time.time() - t0, 1)
        map_errors = launch_errors.map_error_lines(session)
        if map_errors:
            data["map_errors"] = map_errors                      # without -debug these are only lines in error.log
    img = session.grab()
    res = ToolResult(f"HOI4 launched (pid {pid}) in {round(time.time() - t0)} s", data)
    return attach(res, session, img, "launch")


@tool("hoi4_new_game",
      "Start a new game from the main menu (or from a running game with exit_to_menu=true): Single Player, New "
      "Game, the scenario (bookmark label, e.g. '1939'), a major country by its name on the Select Country screen, "
      "START. start=false stops at the ready screen for rules review. In test mode `tag` switches to any "
      "country afterwards with the console. Otherwise waits until the map is up.",
      {"properties": {
          "bookmark": {"type": "string", "description": "scenario label regex, e.g. '1936' or 'August, 1939'"},
          "country": {"type": "string", "description": "a major's name as shown, e.g. 'United States', 'German Reich'"},
          "start": {"type": "boolean", "default": True,
                    "description": "false prepares the ready screen without clicking START"},
          "rules": {"type": "string", "enum": ["inspect", "reset_defaults"],
                    "description": "with start=false, inspect custom rules or click their normal Reset and Apply"},
          "exit_to_menu": {"type": "boolean", "default": False,
                           "description": "resign the running game first (unsaved progress is lost)"},
          "tag": {"type": "string", "pattern": "^[A-Z][A-Z0-9]{2}$", "description": "switch to this tag (test mode)"},
          "mode": MODE}},
      family="session", lock="acting",
      examples=[{"args": {"country": "United States"}, "note": "1936 USA"},
                {"args": {"country": "German Reich", "tag": "SWE"}, "note": "start, then tag-switch to Sweden (test mode)"},
                {"args": {"bookmark": "1939", "country": "Soviet Union", "exit_to_menu": True}}])
def hoi4_new_game(session, args):
    apply_mode(session, args)
    if args.get("tag") and not args.get("start", True):
        raise ToolError("tag switching requires starting a test-mode game", {"field": "tag"})
    if args.get("rules") and args.get("start", True):
        raise ToolError("rules review requires start=false", {"field": "start"})
    pre = None
    if session.window.find():
        state, _ = ui.classify(session)
        if state["screen"] in ("map", "esc_menu"):
            if not args["exit_to_menu"]:
                raise ToolError("a game is running; pass exit_to_menu=true to resign it (save first if needed)",
                                {"field": "exit_to_menu"})
            pre = menu.quit_to_main_menu(session)
    rep = menu.new_game(session, country=args.get("country"), bookmark=args.get("bookmark"),
                        start=args.get("start", True))
    if pre:
        rep["exited_previous_game"] = pre
    if rep.get("prepared"):
        if args.get("rules"):
            rep["rules_review"] = menu.review_setup_rules(session, reset=args["rules"] == "reset_defaults")
        return attach(ToolResult("new game prepared; review rules before START", rep),
                      session, session.grab(), "new_game_prepared")
    if args.get("tag"):
        if session.mode != "test":
            raise ToolError("tag switching is a console command; use test mode")
        rep["tag"] = console.run(session, [f"tag {args['tag']}"])
    session.started_as = args.get("tag")
    d, img = timectl.read_date(session)
    rep["date"] = d.get("hoi4")
    if d.get("hoi4"):
        rep["telemetry_days_dropped"] = session.telemetry_days_dropped
    res = ToolResult(f"new game started; date {d.get('hoi4')}", rep)
    return attach(res, session, img, "new_game")


@tool("hoi4_load",
      "Load a save (by name, without .hoi4) through the game's Load Game dialog, from the map or the main menu. "
      "Verifies that the map date afterwards matches the save. Any save may be loaded; none is modified.",
      {"properties": {
          "save": {"type": "string", "minLength": 1, "description": "save name without .hoi4"},
          "mode": MODE,
          "timeout_s": {"type": "integer", "minimum": 30, "maximum": 1800}},
       "required": ["save"]},
      family="session", lock="acting",
      examples=[{"args": {"save": "qa_001_fresh_head"}, "note": "fresh 1936 USA test save"}])
def hoi4_load(session, args):
    apply_mode(session, args)
    from ..game import gamemode
    rep = saves.load(session, args["save"], args.get("timeout_s"))
    if rep.get("date_matches") is True:
        gamemode.bind_save(session, saves.save_path(session, args["save"]))
        session.started_as = rep.get("player")
    if rep.get("date_on_screen"):
        rep["telemetry_days_dropped"] = session.telemetry_days_dropped
    img = session.grab()
    res = ToolResult(f"loaded {rep['loaded']}: map date {rep['date_on_screen']} (save {rep.get('save_date')})", rep)
    if rep.get("date_matches") is False:
        res.summary += " - WARNING: date differs from the save header"
    return attach(res, session, img, "after_load")


@tool("hoi4_save",
      "Save the running game. The name always gets the hoi4live_ prefix (other saves are never written). Test mode "
      "uses the console `save`; campaign mode uses the Save Game dialog. Waits until the file is complete and "
      "reports its player and date.",
      {"properties": {
          "name": {"type": "string", "minLength": 1, "maxLength": 80, "description": "letters, digits, _ and -"},
          "overwrite": {"type": "boolean", "default": True}},
       "required": ["name"]},
      family="session", lock="acting",
      examples=[{"args": {"name": "smoke"}, "note": "writes save games/hoi4live_smoke.hoi4"}])
def hoi4_save(session, args):
    rep = saves.save(session, args["name"], args["overwrite"])
    from ..game import gamemode
    gamemode.bind_save(session, rep["path"])
    return result(f"saved {rep['name']}.hoi4 ({rep['size_mb']} MB, {rep.get('player')}, {rep.get('date')})", **rep)


@tool("hoi4_shutdown",
      "Quit Hearts of Iron IV through its own menu. Needs confirm=true. force=true terminates a frozen game, but only "
      "the process this server launched. The game is shared: prefer leaving it running and paused.",
      {"properties": {
          "confirm": {"type": "boolean", "description": "must be true"},
          "force": {"type": "boolean", "default": False}},
       "required": ["confirm"]},
      family="session", lock="acting",
      examples=[{"args": {"confirm": True}, "note": "graceful quit"}])
def hoi4_shutdown(session, args):
    from ..platform import windows_shortcuts
    try:
        return _shutdown(session, args)
    finally:
        windows_shortcuts.finish(session)


def _shutdown(session, args):
    if not args["confirm"]:
        raise ToolError("confirm must be true to quit the game", {"field": "confirm"})
    if not session.window.find():
        restored = None
        if getattr(session, "config_session", None) is not None:
            restored = session.restore_configs_after_exit()
        return result("HOI4 is not running", config_restore=restored, dlc_restore=session.restore_dlc_after_exit())
    pid = session.window.pid
    session.require_owned_game()
    if args["force"]:
        if pid != session.launched_pid:
            raise ToolError("force only terminates a game this server launched; quit it through the menu instead")
        process.kill(pid)
        exited = _wait_game_gone(session, pid, 30)
        restored = session.restore_configs_after_exit() if exited and getattr(session, "config_session", None) else None
        return result(f"termination requested for pid {pid}", pid=pid, exited=exited, config_restore=restored,
                      dlc_restore=session.restore_dlc_after_exit() if exited else None)
    menu.quit_to_desktop(session)
    exited = _wait_game_gone(session, pid, 120)
    restored = session.restore_configs_after_exit() if exited and getattr(session, "config_session", None) else None
    return result("game exited" if exited else "quit requested; the game is still closing", pid=pid, exited=exited,
                  config_restore=restored, dlc_restore=session.restore_dlc_after_exit() if exited else None)


@tool("hoi4_lock",
      "Desktop lock and session safety. status: who holds %TEMP%/hoi4_live_desktop.lock. acquire: hold it across "
      "several tool calls (a multi-step test run); release: give it back (always do this at the end). set_mode: "
      "enter campaign mode or confirm test mode. Enable test mode at startup. record: append one JSON line "
      "per tool call (time, tool, argument summary, outcome) to `path` for overlaying a screen recording; an "
      "empty path stops it.",
      {"properties": {
          "action": {"type": "string", "enum": ["status", "acquire", "release", "set_mode", "record", "set_images", "set_pace"],
                     "default": "status"},
          "path": {"type": "string", "description": "record: the .jsonl file to append to; empty stops recording"},
          "pace": {"description": "set_pace: careful (1.0), normal (0.6), fast (0.35), faster (0.2) or a number "
                                  "0.05-2: the factor on every fixed wait of the UI tools",
                   "anyOf": [{"type": "string", "enum": ["careful", "normal", "fast", "faster"]},
                             {"type": "number", "minimum": 0.05, "maximum": 2}]},
          "images": {"type": "string", "enum": ["all", "errors", "none"],
                     "description": "set_images: which results carry a screenshot (errors: only failures; faster)"},
          "purpose": {"type": "string", "default": "hoi4-live-tools run"},
          "wait_s": {"type": "integer", "minimum": 0, "maximum": 600, "default": 20},
          "mode": {"type": "string", "enum": ["test", "campaign"]}}},
      family="session", lock="none",
      examples=[{"args": {"action": "acquire", "purpose": "event 006 test"}},
                {"args": {"action": "release"}}, {"args": {"action": "set_mode", "mode": "campaign"}},
                {"args": {"action": "record", "path": "C:/recordings/campaign/calls.jsonl"}}])
def hoi4_lock(session, args):
    a = args["action"]
    if a == "acquire":
        session.lock.acquire(args["purpose"], args["wait_s"], sticky=True)
    elif a == "release":
        session.lock.release(force_sticky=True)
    elif a == "set_mode":
        if not args.get("mode"):
            raise ToolError("set_mode needs mode", {"field": "mode"})
        apply_mode(session, args)
    elif a == "set_pace":
        from .. import perf
        p = args.get("pace")
        if p is None:
            raise ToolError("set_pace needs pace", {"field": "pace"})
        perf.set_pace(perf.PACES[p] if isinstance(p, str) else p, session)
    elif a == "set_images":
        if not args.get("images"):
            raise ToolError("set_images needs images (all, errors or none)", {"field": "images"})
        session.image_mode = args["images"]
    elif a == "record":
        if "path" not in args:
            raise ToolError("record needs path (empty to stop)", {"field": "path"})
        session.call_log_path = os.path.abspath(args["path"]) if args["path"] else ""
    return result(f"lock {a}: holder {session.lock.holder()}; mode {session.mode}"
                  + (f"; call log {session.call_log_path or 'off'}" if a == "record" else ""),
                  lock=session.lock.holder(), mode=session.mode, path=session.lock.path, pid=os.getpid(),
                  call_log=session.call_log_path or None, images=session.image_mode,
                  pace=__import__("hoi4_live.perf", fromlist=["x"]).pace_factor())
