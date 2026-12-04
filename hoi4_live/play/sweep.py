"""hoi4_ui_sweep: every map mode and every top-bar window opened in turn, each with a screenshot, the text review
(hoi4_ui_text) and the new log lines, for the interface review of a testing session.

Nothing is listed here: the map modes are the enum of the runtime's own hoi4_map_mode schema, the top-bar windows are
the shown, enabled buttons of the interface tree's `topbar` window (hoi4_ui_inspect), so a mod's own buttons are
swept too. Each step is one ordinary player input through the runtime's tools (hoi4_map_mode, hoi4_ui_act); a
button the runtime refuses (forbidden, irreversible, a dialog) is recorded and skipped. After every step the game
process is checked: when it is gone the sweep stops with one blocker finding (the step, the last actions, the crash
logs' tails), which the testing session writes for it.
"""

import json
import time

SWEEP_TOOL = {
    "name": "hoi4_ui_sweep",
    "description": "Testing sessions only. Opens every map mode (from hoi4_map_mode's own list) and every top-bar "
                   "window (the shown, enabled buttons of the interface tree's topbar, a mod's own included) in "
                   "turn; for each: a screenshot (saved, file path returned; images only with images:true), the "
                   "text review of hoi4_ui_text (raw keys, missing localisation, unresolved $VARIABLES$) and the "
                   "new error.log lines; a window opened is closed again by the same button. A game that exits "
                   "during the sweep stops it with one blocker finding (step, last actions, crash logs). Each "
                   "step is an ordinary player input. parts: [\"map_modes\", \"topbar\"] (default both); skip: "
                   "button ids or map modes to leave out.",
    "inputSchema": {"type": "object", "properties": {
        "parts": {"type": "array", "items": {"type": "string", "enum": ["map_modes", "topbar"]}},
        "skip": {"type": "array", "items": {"type": "string"}, "maxItems": 100},
        "images": {"type": "boolean", "default": False},
        "wait_ms": {"type": "integer", "minimum": 200, "maximum": 5000, "default": 900}},
        "additionalProperties": False},
}


def body_of(result):
    for item in (result or {}).get("content") or []:
        if isinstance(item, dict) and item.get("type") == "text":
            try:
                body = json.loads(item.get("text") or "")
                return body if isinstance(body, dict) else {"result": body}
            except ValueError:
                return {"text": item.get("text")}
    return {}


def map_modes(tools):
    for tool in tools:
        if tool.get("name") == "hoi4_map_mode":
            props = (tool.get("inputSchema") or {}).get("properties") or {}
            return list((props.get("mode") or {}).get("enum") or [])
    return []


def topbar_buttons(inspect_body):
    out = []
    for window in inspect_body.get("windows") or []:
        if window.get("window") != "topbar":
            continue
        for w in window.get("widgets") or []:
            if w.get("kind") in ("button", "checkbox") and w.get("enabled", True) is not False and w.get("at"):
                out.append(w["id"])
    return out


def sweep(call, tools, args, game_alive, sleep=time.sleep):
    """Run the sweep through `call(name, args) -> MCP result`. Returns (body, images)."""
    parts = args.get("parts") or ["map_modes", "topbar"]
    skip = set(args.get("skip") or [])
    want_images = bool(args.get("images"))
    wait = (args.get("wait_ms") or 900) / 1000.0
    steps, findings, images = [], [], []
    names = {t.get("name") for t in tools}

    def look(label, panel=None):
        """Screenshot, text review and new log lines after one step."""
        out = {}
        shot_args = {"name": label[:40]}
        if panel:
            shot_args["panel"] = panel
        shot = call("hoi4_screenshot", shot_args)
        sb = body_of(shot)
        if shot.get("isError") and panel:          # the window's rectangle unknown: the whole window
            shot = call("hoi4_screenshot", {"name": label[:40]})
            sb = body_of(shot)
        out["screenshot"] = sb.get("file") or sb.get("error")
        if want_images:
            images.extend(c for c in shot.get("content") or [] if isinstance(c, dict) and c.get("type") == "image")
        if "hoi4_ui_text" in names:
            tb = body_of(call("hoi4_ui_text", {"window": panel} if panel else {}))
            for f in tb.get("findings") or []:
                findings.append(dict(f, step=label))
            out["text_findings"] = len(tb.get("findings") or [])
        if "hoi4_logs" in names:
            lb = body_of(call("hoi4_logs", {"log": "error", "since": "sweep"}))
            out["new_error_lines"] = lb.get("lines") or lb.get("entries") or []
            call("hoi4_logs", {"set_mark": "sweep"})
        return out

    def gone(label):
        if game_alive():
            return None
        return {"stopped": "game_exited", "at_step": label}

    if "hoi4_logs" in names:
        call("hoi4_logs", {"set_mark": "sweep"})
    stop = None
    if "map_modes" in parts:
        for mode in map_modes(tools):
            if mode in skip:
                continue
            label = "map_" + mode
            r = call("hoi4_map_mode", {"mode": mode})
            step = {"step": label, "ok": not r.get("isError")}
            if r.get("isError"):
                step["refused"] = body_of(r).get("error")
            stop = gone(label)
            if stop:
                steps.append(step)
                break
            sleep(wait)
            step.update(look(label))
            stop = gone(label)
            steps.append(step)
            if stop:
                break
        if not stop and "political" in map_modes(tools):
            call("hoi4_map_mode", {"mode": "political"})
    if not stop and "topbar" in parts:
        before = body_of(call("hoi4_ui_inspect", {"window": "topbar"}))
        for button in topbar_buttons(before):
            if button in skip or button.split("/")[-1] in skip:
                continue
            label = "topbar_" + button.split("/")[-1]
            r = call("hoi4_ui_act", {"widget": button, "wait_ms": int(wait * 1000)})
            rb = body_of(r)
            step = {"step": label, "widget": button, "ok": not r.get("isError")}
            stop = gone(label)
            if stop:
                steps.append(step)
                break
            if r.get("isError"):
                step["refused"] = rb.get("error")
                steps.append(step)
                continue
            opened = ((rb.get("changed") or {}).get("windows_opened") or (rb.get("changed") or {}).get("opened")
                      or [])
            opened = [o if isinstance(o, str) else (o or {}).get("window") or (o or {}).get("id") for o in opened]
            step["opened"] = [o for o in opened if o]
            step.update(look(label, step["opened"][0] if step["opened"] else None))
            if step["opened"]:
                closed = call("hoi4_ui_act", {"widget": button, "wait_ms": int(wait * 1000)})
                step["closed_again"] = not closed.get("isError")
            stop = gone(label)
            steps.append(step)
            if stop:
                break
    body = {"steps": steps, "findings": findings,
            "counts": {"steps": len(steps), "findings": len(findings),
                       "refused": sum(1 for s in steps if s.get("refused")),
                       "with_error_lines": sum(1 for s in steps if s.get("new_error_lines"))}}
    if stop:
        body["stopped"] = stop
    return body, images
