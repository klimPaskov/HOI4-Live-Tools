"""Checks a testing session composes from the native runtime's test tools and the game's and mod's files.

    explain            a false OR / AND / scope block of hoi4_check_trigger asked again by its children (once
                       deeper), so the answer names the child that failed
    hoi4_check_focus   can the country take this focus, and what blocks it: the focus's own `available` block, each
                       prerequisite group (has_completed_focus) and each mutually exclusive focus, every one asked
                       in the running game through hoi4_check_trigger; the focus is found in the merged
                       common/national_focus files (game, then the enabled mods in load order)
    hoi4_smoke_namespace  every event of a namespace (from the merged events files) fired once per option, the
                       option chosen, and the new error.log lines read after each; a game that exits stops it

Nothing here is a fixed list: focuses, events and options come from the files and the game.
"""

import json
import os
import re

from .sweep import body_of

LOGIC = {"AND", "OR"}
CHECK_FOCUS_TOOL = {
    "name": "hoi4_check_focus",
    "description": "Testing sessions: can this country take this focus, and what blocks it. The focus is read from "
                   "the game's and the enabled mods' national_focus files; its `available` block, each prerequisite "
                   "group and each mutually exclusive focus are asked in the running game (hoi4_check_trigger "
                   "through the console; a test tool, marks a campaign). Answers can_take (true/false/null), the "
                   "file, and per part its result with the failing conditions named.",
    "inputSchema": {"type": "object", "properties": {
        "focus": {"type": "string", "pattern": "^[A-Za-z0-9_.\\-]+$"},
        "tag": {"type": "string", "pattern": "^[A-Z][A-Z0-9]{2}$"}},
        "required": ["focus"], "additionalProperties": False},
}
SMOKE_TOOL = {
    "name": "hoi4_smoke_namespace",
    "description": "Testing sessions: every event of a namespace (read from the game's and the enabled mods' event "
                   "files) fired with hoi4_fire_event once per option, that option chosen with hoi4_event_choose, "
                   "and the new error.log lines read after each; a game that exits stops it with a blocker "
                   "finding. Console use: marks a campaign. max_events caps the events (default 30).",
    "inputSchema": {"type": "object", "properties": {
        "namespace": {"type": "string", "pattern": "^[A-Za-z0-9_]+$"},
        "tag": {"type": "string", "pattern": "^[A-Z][A-Z0-9]{2}$"},
        "max_events": {"type": "integer", "minimum": 1, "maximum": 300, "default": 30},
        "options": {"type": "boolean", "default": True, "description": "false: fire each event once, no choice"}},
        "required": ["namespace"], "additionalProperties": False},
}


# ---------------------------------------------------------------------------------------------------------------
# script text


def strip_comments(text):
    return re.sub(r"#[^\n]*", "", text)


def split_top(text):
    """Top-level items of a script body: `key = value` or `key = { ... }` (key, operator, raw value)."""
    items, i, n = [], 0, len(text)
    token = re.compile(r"\s*([^\s={}<>]+)\s*(=|<|>|<=|>=)\s*")
    while i < n:
        m = token.match(text, i)
        if not m:
            i += 1
            continue
        key, op, j = m.group(1), m.group(2), m.end()
        if j < n and text[j] == "{":
            depth, k = 1, j + 1
            while k < n and depth:
                depth += {"{": 1, "}": -1}.get(text[k], 0)
                k += 1
            items.append((key, op, text[j:k]))
            i = k
        else:
            v = re.match(r'"[^"]*"|[^\s{}]+', text[j:])
            value = v.group(0) if v else ""
            items.append((key, op, value))
            i = j + len(value)
    return items


def inner(block):
    return block[1:-1] if block.startswith("{") and block.endswith("}") else block


def find_block(text, key, value):
    """The body of the `key = { ... }` block whose `id = value`, from a file's text."""
    for k, _op, raw in split_top(text):
        if raw.startswith("{"):
            body = inner(raw)
            items = split_top(body)
            if any(ik == "id" and iv.strip('"') == value for ik, _o, iv in items) and k.lower() == key:
                return body
            found = find_block(body, key, value) if k.lower() in ("focus_tree", "shared_focus") else None
            if found is not None:
                return found
    return None


# ---------------------------------------------------------------------------------------------------------------
# the merged files


def content_roots(game_dir, user_dir):
    """[game, mod 1, mod 2, ...]: the enabled mods of dlc_load.json in load order (their descriptor's path)."""
    roots = [game_dir] if game_dir else []
    try:
        with open(os.path.join(user_dir, "dlc_load.json"), encoding="utf-8") as f:
            enabled = json.load(f).get("enabled_mods") or []
    except (OSError, ValueError, TypeError, AttributeError):
        enabled = []
    for rel in enabled:
        try:
            with open(os.path.join(user_dir, rel), encoding="utf-8-sig", errors="replace") as f:
                text = strip_comments(f.read())
        except OSError:
            continue
        m = re.search(r'\b(?:path|archive)\s*=\s*"([^"]+)"', text)
        if m:
            path = m.group(1)
            roots.append(path if os.path.isabs(path) else os.path.join(user_dir, path))
    return roots


def merged_files(roots, sub, ext=".txt"):
    """rel path -> full path under `sub`, a later root's file replacing an earlier one's."""
    files = {}
    for root in roots:
        base = os.path.join(root, sub)
        for dirpath, _dirs, names in os.walk(base):
            for name in names:
                if name.lower().endswith(ext):
                    full = os.path.join(dirpath, name)
                    files[os.path.relpath(full, root)] = full
    return files


def read(path):
    try:
        with open(path, encoding="utf-8-sig", errors="replace") as f:
            return strip_comments(f.read())
    except OSError:
        return ""


# ---------------------------------------------------------------------------------------------------------------
# checks


def explain(call, args, result, depth=1):
    """Ask the children of each false block condition again; adds `explained` to the result's body."""
    body = body_of(result)
    check = body.get("check") or body
    unmet = check.get("unmet") or []
    explained = []
    for row in unmet[:4]:
        cond = row.get("condition") or ""
        items = split_top(cond)
        if len(items) != 1 or not items[0][2].startswith("{"):
            continue
        key, _op, raw = items[0]
        if key.upper() == "NOT":
            continue
        children = split_top(inner(raw))
        if not children:
            continue
        if key.upper() in LOGIC:
            trigger = inner(raw)
        else:
            trigger = " ".join("%s = { %s %s %s }" % (key, ck, co, cv) for ck, co, cv in children)
        sub_args = {k: v for k, v in args.items() if k not in ("trigger", "explain", "request_id")}
        sub = call("hoi4_check_trigger", dict(sub_args, trigger=trigger))
        sb = body_of(sub)
        entry = {"condition": cond, "children": (sb.get("check") or sb).get("conditions") or sb.get("error")}
        if depth > 1 and not sub.get("isError"):
            entry["deeper"] = body_of(explain(call, sub_args, sub, depth - 1)).get("explained")
        explained.append(entry)
    body["explained"] = explained
    return {"content": [{"type": "text", "text": json.dumps(body, ensure_ascii=False)}]
            + [c for c in result.get("content") or [] if c.get("type") == "image"],
            "isError": bool(result.get("isError"))}


def check_focus(call, roots, focus, tag=None):
    files = merged_files(roots, os.path.join("common", "national_focus"))
    body, where = None, None
    for rel, full in sorted(files.items()):
        text = read(full)
        if focus not in text:
            continue
        body = find_block(text, "focus", focus)
        if body is not None:
            where = rel
            break
    if body is None:
        return {"error": {"code": "focus_not_found",
                          "message": "no focus %s in common/national_focus of the game or the enabled mods" % focus}}
    items = split_top(body)
    parts = []
    scope = {"scope": tag} if tag else {}

    def ask(kind, trigger, want=True):
        r = body_of(call("hoi4_check_trigger", dict(scope, trigger=trigger)))
        c = r.get("check") or r
        got = c.get("result")
        parts.append({"part": kind, "trigger": trigger[:400], "result": got,
                      "blocks": None if got is None else (got != want),
                      "unmet": c.get("unmet"), "error": r.get("error")})

    for k, _o, v in items:
        kl = k.lower()
        if kl == "available" and v.startswith("{") and inner(v).strip():
            ask("available", inner(v).strip())
        elif kl == "prerequisite" and v.startswith("{"):
            names = [iv for ik, _io, iv in split_top(inner(v)) if ik.lower() == "focus"]
            if names:
                ask("prerequisite", "OR = { %s }" % " ".join("has_completed_focus = %s" % n for n in names))
        elif kl == "mutually_exclusive" and v.startswith("{"):
            for ik, _io, iv in split_top(inner(v)):
                if ik.lower() == "focus":
                    ask("mutually_exclusive", "has_completed_focus = %s" % iv, want=False)
    ask("not_already_done", "has_completed_focus = %s" % focus, want=False)
    blocks = [p for p in parts if p["blocks"]]
    unknown = [p for p in parts if p["blocks"] is None]
    return {"focus": focus, "file": where, "tag": tag,
            "can_take": False if blocks else (None if unknown else True),
            "blocked_by": [p["part"] for p in blocks], "parts": parts,
            "note": "the focus tree's own conditions and a focus in progress are not asked; bypass is not used"}


def namespace_events(roots, namespace):
    ids = []
    for _rel, full in sorted(merged_files(roots, "events").items()):
        text = read(full)
        if namespace not in text:
            continue
        for m in re.finditer(r"\bid\s*=\s*(%s\.\d+)\b" % re.escape(namespace), text):
            if m.group(1) not in ids:
                ids.append(m.group(1))
    return ids


def smoke_namespace(call, roots, args, game_alive):
    ns = args["namespace"]
    events = namespace_events(roots, ns)
    cap = args.get("max_events") or 30
    tag = {"tag": args["tag"]} if args.get("tag") else {}
    steps, stopped = [], None
    for event in events[:cap]:
        option, options = 0, None
        while True:
            call("hoi4_logs", {"set_mark": "smoke"})
            fired = call("hoi4_fire_event", dict(tag, event=event))
            fb = body_of(fired)
            step = {"event": event, "fired": not fired.get("isError")}
            if fired.get("isError"):
                step["error"] = fb.get("error")
            shown = body_of(call("hoi4_events", {}))
            open_events = shown.get("events") or []
            if options is None:
                last = open_events[-1] if open_events else {}
                options = len(last.get("options") or last.get("option_texts") or []) if last else 0
            if open_events and args.get("options", True) is not False:
                last = open_events[-1]
                key = last.get("id") or last.get("event") or last.get("title") or event
                chosen = call("hoi4_event_choose", {"event": str(key), "option": option})
                step["option"] = option
                step["chosen"] = not chosen.get("isError")
                if chosen.get("isError"):
                    step["choose_error"] = body_of(chosen).get("error")
            elif not open_events:
                step["window"] = "none shown (hidden event, or its trigger was false)"
            logs = body_of(call("hoi4_logs", {"log": "error", "since": "smoke"}))
            step["new_error_lines"] = logs.get("lines") or []
            steps.append(step)
            if not game_alive():
                stopped = {"stopped": "game_exited", "at": "%s option %s" % (event, option)}
                break
            option += 1
            if args.get("options", True) is False or option >= max(options or 0, 1):
                break
        if stopped:
            break
    return {"namespace": ns, "events_found": len(events), "events_run": len({s["event"] for s in steps}),
            "steps": steps, "with_error_lines": sum(1 for s in steps if s.get("new_error_lines")),
            **({"stopped": stopped} if stopped else {}),
            **({"not_run": events[cap:]} if len(events) > cap else {})}
