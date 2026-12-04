"""Test plan validation and the derived exploration list (TEST-PLAN-SPEC sections 1 and 3).

Everything is checked before the game is touched: the plan's shape, every id against the mod's files, every step and
check against the tools the connected server advertises. A claim that cannot be checked is refused with its reason up
front; nothing is skipped silently.
"""

import json
import os
import re

from ..protocol.schema import ValidationError, validate as schema_validate

SCHEMA_PATH = os.path.join(os.path.dirname(__file__), "test_plan.schema.json")
FORMAT = "hoi4-test-plan/1"
# The native console types US-ANSI key codes; these characters have none (native test_tools.rs).
DEFAULT_SWEEPS = ["error_log", "loc", "sprites", "illegal_position", "event_text", "run_time", "map_modes",
                  "topbar_windows", "old_save"]
NATIVE_UNTYPABLE = set("$^|\\~`")
FIREABLE = ("country_event", "news_event")
CHANGED_KINDS = ("files", "events", "focuses", "decisions", "ideas", "gui_windows", "loc_keys", "defines", "flags",
                 "scripted_effects", "scripted_triggers")
# What closes each gap, for refusals (modding-research-1204/PLAN.md).
GAP = {
    "days_native": "bounded time steps are not in this runner on the native server yet (hoi4_time + hoi4_wait_for)",
    "launch": "the session cannot relaunch the game in another mode (macOS: launch control, PLAN item 4)",
    "gui": "opening a mod's own window needs the UI walk (PLAN item 9, MODE-2)",
    "define": "a define needs a balance run (PLAN items 10-11, MODE-3)",
    "scripted": "scripted effects and triggers are checked through the claims that use them (no own derivation yet)",
}


class Refused(Exception):
    def __init__(self, code, reason):
        super().__init__(reason)
        self.code, self.reason = code, reason


def load_schema():
    with open(SCHEMA_PATH, encoding="utf-8") as f:
        return json.load(f)


def server_kind(tools):
    """'native' when the server answers events by hoi4_event_choose (the macOS runtime), else 'python'."""
    return "native" if "hoi4_event_choose" in tools else "python"


def _need(tools, name):
    if tools is not None and name not in tools:
        raise Refused("tool_missing", f"the server does not advertise {name}")


def _option_index(idx, event, option):
    ev = idx.events.get(event) if idx else None
    if isinstance(option, int):
        if ev and option >= len(ev["options"]):
            raise Refused("unknown_option", f"{event} has {len(ev['options'])} option(s) in "
                                            f"{ev['file']}:{ev['line']}, not {option + 1}")
        return option
    if not ev:
        raise Refused("unknown_option", f"option {option!r} of {event}: the event is not in the files")
    for i, o in enumerate(ev["options"]):
        name = o.get("name") or ""
        if name == option or name.endswith("." + option):
            return i
    raise Refused("unknown_option", f"{event} has no option named {option!r} ({ev['file']}:{ev['line']})")


def _typable(text, server):
    if server == "native":
        bad = sorted(set(text) & NATIVE_UNTYPABLE)
        if bad:
            raise Refused("untypable", f"the native console cannot type {' '.join(bad)} in {text[:60]!r}")


def step_call(step, server, tools, idx):
    """(tool, args) for one plan step on this server, or Refused."""
    if "effect" in step:
        _need(tools, "hoi4_eval_effect")
        _typable(step["effect"], server)
        args = {"effect": step["effect"]}
        if step.get("scope"):
            args["scope"] = step["scope"]
        return "hoi4_eval_effect", args
    if "console" in step:
        _need(tools, "hoi4_console")
        for c in step["console"]:
            _typable(c, server)
        return "hoi4_console", {"commands": list(step["console"])}
    if "fire_event" in step:
        _need(tools, "hoi4_fire_event")
        ev = idx.events.get(step["fire_event"]) if idx else None
        if idx is not None and ev is None:
            raise Refused("unknown_id", f"event {step['fire_event']} is in neither the mod's nor the game's events/")
        if ev and ev["type"] not in FIREABLE:
            raise Refused("not_fireable", f"{step['fire_event']} is a {ev['type']}: the console's `event` fires "
                                          f"country and news events only")
        args = {"event": step["fire_event"]}
        if step.get("tag"):
            args["tag"] = step["tag"]
        return "hoi4_fire_event", args
    if "choose" in step:
        ch = step["choose"]
        if server == "native":
            _need(tools, "hoi4_event_choose")
            if idx is not None and ch["event"] not in idx.events:
                raise Refused("unknown_id", f"event {ch['event']} is not in the files")
            if isinstance(ch["option"], int):
                _option_index(idx, ch["event"], ch["option"])
            return "hoi4_event_choose", {"event": ch["event"], "option": ch["option"]}
        _need(tools, "hoi4_popups")
        return "hoi4_popups", {"action": "answer", "option": _option_index(idx, ch["event"], ch["option"])}
    if "days" in step:
        if server == "native":
            raise Refused("not_built", GAP["days_native"])
        _need(tools, "hoi4_time")
        return "hoi4_time", {"action": "step", "days": step["days"]}
    if "tool" in step:
        _need(tools, step["tool"])
        if step["tool"] == "hoi4_test":
            raise Refused("nested", "a test plan cannot call hoi4_test")
        return step["tool"], dict(step.get("args") or {})
    raise Refused("empty_step", f"a step needs one of effect, console, fire_event, choose, days, tool: {step}")


def check_tools(check, server, tools):
    """The tools one expectation needs, or Refused."""
    if "trigger" in check:
        _need(tools, "hoi4_check_trigger")
        if len(check["trigger"]) > 6000:
            raise Refused("too_long", "the trigger is longer than hoi4_check_trigger takes")
        _typable(check["trigger"], server)
        return ["hoi4_check_trigger"]
    if "event_open" in check:
        name = "hoi4_events" if server == "native" else "hoi4_popups"
        _need(tools, name)
        return [name]
    if "read" in check:
        _need(tools, check["read"]["tool"])
        if not any(k in check for k in ("equals", "delta", "min", "max")):
            raise Refused("no_expectation", "a read check needs equals, delta, min or max")
        return [check["read"]["tool"]]
    if "log" in check:
        _need(tools, "hoi4_logs")
        if check["log"] == "system_debug" and server == "python":
            raise Refused("not_built", "the Python hoi4_logs does not read system_debug.log")
        return ["hoi4_logs"]
    if "screenshot" in check:
        _need(tools, "hoi4_screenshot")
        sc = check["screenshot"]
        if not (sc.get("window") or sc.get("region") or sc.get("panel")):
            raise Refused("no_opener", "a screenshot check names a window, region or panel")
        if sc.get("panel") and sc["panel"] != "console":
            raise Refused("not_built", f"panel {sc['panel']!r}: only the console panel is located by name; "
                                       + GAP["gui"])
        if not check.get("look_for"):
            raise Refused("no_expectation", "a screenshot check says what to look for (look_for)")
        return ["hoi4_screenshot"]
    raise Refused("empty_check", f"a check needs trigger, event_open, read, log or screenshot: {check}")


def validate_plan(plan, idx=None, tools=None, server=None):
    """{ok, errors, refused, claims, changed_missing, not_covered, derived, server}. `idx` None skips the file checks,
    `tools` None skips the tool checks (both said in `notes`)."""
    out = {"ok": True, "errors": [], "refused": [], "claims": [], "changed_missing": [], "not_covered": [],
           "notes": []}
    try:
        plan = schema_validate(load_schema(), plan, "plan")
    except ValidationError as e:
        out["ok"] = False
        out["errors"].append(str(e))
        return out, None
    server = server or (server_kind(tools) if tools is not None else "python")
    out["server"] = server
    if idx is None:
        out["notes"].append("no mod index: ids were not checked against the files")
    if tools is None:
        out["notes"].append("no tool list: steps were not checked against the server")
    tools = set(tools) if tools is not None else None
    changed = plan.get("changed") or {}
    if idx is not None:
        for kind in CHANGED_KINDS:
            for ident in changed.get(kind, []):
                if kind in ("scripted_effects", "scripted_triggers"):
                    continue
                if not idx.has(kind, ident):
                    out["changed_missing"].append({"kind": kind, "id": ident,
                                                   "reason": f"not found in the mod's (or the game's) files"})
    if out["changed_missing"]:
        out["ok"] = False
        out["errors"].append(f"{len(out['changed_missing'])} changed id(s) not in the files")
    seen = set()
    for c in plan["claims"]:
        if c["id"] in seen:
            out["errors"].append(f"claim id {c['id']} used twice")
            out["ok"] = False
        seen.add(c["id"])
        row = {"id": c["id"], "calls": [], "checks": []}
        try:
            for part in ("setup", "act", "restore"):
                for s in c.get(part, []):
                    row["calls"].append([part] + list(step_call(s, server, tools, idx)))
            for ch in c["expect"]:
                row["checks"].append(check_tools(ch, server, tools))
        except Refused as r:
            out["refused"].append({"claim": c["id"], "code": r.code, "reason": r.reason})
            row["refused"] = r.reason
        out["claims"].append(row)
    modes = (plan.get("budget") or {}).get("launch_modes") or []
    if len(modes) > 1:
        out["not_covered"].append({"item": "launch mode " + " and ".join(modes[1:]),
                                   "reason": "the run uses the mode the game is in; " + GAP["launch"]})
    for b in plan.get("blockers", []):
        if b.startswith("claim:") and b[6:] not in seen:
            out["errors"].append(f"blocker {b} names no claim")
            out["ok"] = False
    return out, plan


# -- the derived exploration list ------------------------------------------------------------------------------------

def _item(items, kind, about, rule, depth, live=False, **how):
    key = (kind, about) if kind in ("loc", "sprite", "flag", "sweep") else (kind, about, json.dumps(how, sort_keys=True))
    if key in items["_seen"]:
        return
    items["_seen"].add(key)
    items["list"].append({"id": f"X{len(items['list']) + 1}", "kind": kind, "about": about, "rule": rule,
                          "depth": depth, "live": live, **how})


def _loc_items(items, idx, keys, owner, depth):
    for k in keys:
        if k:
            _item(items, "loc", k, f"loc key of {owner}", depth, key=k, owner=owner)


def _event_items(items, idx, eid, depth, why, scope_tag):
    ev = idx.events.get(eid)
    if not ev:
        return []
    _loc_items(items, idx, [ev["title"], ev["desc"]] + [o["name"] for o in ev["options"]], f"event {eid}", depth)
    if ev["picture"]:
        _item(items, "sprite", ev["picture"], f"picture of event {eid}", depth, name=ev["picture"],
              owner=f"event {eid}", file=ev["file"], line=ev["line"])
    if ev["type"] in FIREABLE and not ev["hidden"]:
        for i, o in enumerate(ev["options"]):
            _item(items, "event_option", f"{eid} option {i + 1}", f"every option of {why}", depth, live=True,
                  event=eid, option=i, option_key=o["name"], tag=scope_tag)
    nxt = [c["event"] for c in idx.event_calls if c["from_kind"] == "event" and c["from_id"] == eid]
    prev = [c["from_id"] for c in idx.event_calls if c["event"] == eid and c["from_kind"] == "event"]
    for c in idx.event_calls:
        if c["from_kind"] == "event" and c["from_id"] == eid and c["event"] not in idx.events:
            _item(items, "unknown_event_call", c["event"], f"event {eid} fires it", depth, event=c["event"],
                  file=c["file"], line=c["line"], owner=f"event {eid}")
    return [("event", x) for x in nxt + prev if x in idx.events]


def _flag_neighbours(idx, kind, ident):
    out = []
    for flag, places in idx.flags_set.items():
        if any(p["kind"] == kind and p["id"] == ident for p in places):
            out += [(r["kind"], r["id"]) for r in idx.flags_read.get(flag, []) if (r["kind"], r["id"]) != (kind, ident)]
    for flag, places in idx.flags_read.items():
        if any(p["kind"] == kind and p["id"] == ident for p in places):
            out += [(r["kind"], r["id"]) for r in idx.flags_set.get(flag, []) if (r["kind"], r["id"]) != (kind, ident)]
    return out


def derive(plan, idx):
    """The exploration list: every item from a rule on the changed ids and the mod's files (spec section 3)."""
    ex = plan.get("explore") or {}
    depth_max = ex.get("depth", 1)
    sweeps = ex.get("sweeps") or DEFAULT_SWEEPS
    tag = (plan.get("game") or {}).get("country")
    items = {"list": [], "_seen": set()}
    changed = plan.get("changed") or {}
    kinds = {"events": "event", "focuses": "focus", "decisions": "decision"}
    frontier = [(kinds[k], i) for k in kinds for i in changed.get(k, [])]
    done = set()
    for depth in range(0, depth_max + 1):
        nxt = []
        for kind, ident in frontier:
            if (kind, ident) in done:
                continue
            done.add((kind, ident))
            why = f"{kind} {ident}" + (" (changed)" if depth == 0 else " (neighbour)")
            if kind == "event":
                nxt += _event_items(items, idx, ident, depth, why, tag)
            elif kind == "focus":
                f = idx.focuses.get(ident)
                if not f:
                    continue
                _loc_items(items, idx, [ident, ident + "_desc"], f"focus {ident}", depth)
                if isinstance(f["icon"], str):
                    _item(items, "sprite", f["icon"], f"icon of focus {ident}", depth, name=f["icon"],
                          owner=f"focus {ident}", file=f["file"], line=f["line"])
                if f["available"]:
                    _item(items, "trigger_fact", f"focus {ident} available", "a focus's available block", depth,
                          live=True, trigger=f["available"], tag=tag)
                for p in f["prerequisites"] + f["mutually_exclusive"]:
                    if p not in idx.focuses:
                        _item(items, "unknown_focus_ref", p, f"focus {ident} names it", depth, focus=p,
                              file=f["file"], line=f["line"], owner=f"focus {ident}")
                nxt += [("focus", p) for p in f["prerequisites"] + f["mutually_exclusive"] if p in idx.focuses]
                nxt += [("focus", o) for o, g in idx.focuses.items() if ident in g["prerequisites"]
                        or ident in g["mutually_exclusive"]]
                for i in f["ideas"]:
                    _loc_items(items, idx, [i], f"idea {i} (added by focus {ident})", depth)
            elif kind == "decision":
                d = idx.decisions.get(ident)
                if not d:
                    continue
                _loc_items(items, idx, [ident, ident + "_desc"], f"decision {ident}", depth)
                if d["category"] in idx.categories:
                    _loc_items(items, idx, [d["category"]], f"category of decision {ident}", depth)
                for part in ("visible", "available"):
                    if d[part]:
                        _item(items, "trigger_fact", f"decision {ident} {part}", f"a decision's {part} block", depth,
                              live=True, trigger=d[part], tag=tag)
            nxt += [(k, i) for k, i in _flag_neighbours(idx, kind, ident) if k in ("event", "focus", "decision")]
        frontier = nxt
    owners = {(kinds[k], i) for k in kinds for i in changed.get(k, [])}
    touched = sorted({f for table in (idx.flags_set, idx.flags_read) for f, places in table.items()
                      if any((p["kind"], p["id"]) in owners for p in places)})
    for flag in touched:
        _item(items, "flag", flag, "a flag a changed item sets or reads", 0, flag=flag)
    for k in changed.get("loc_keys", []):
        _item(items, "loc", k, "a changed loc key", 0, key=k, owner="the plan")
        for g in idx.gui_texts.get(k, []):
            _item(items, "gui_text", f"{g['element']} in {g['file']}", f"a window that shows {k}", 1,
                  key=k, file=g["file"], line=g["line"], element=g["element"])
    for w in changed.get("gui_windows", []):
        win = idx.windows.get(w)
        if win:
            for r in idx.gui_sprite_refs:
                if r["file"] == win["file"]:
                    _item(items, "sprite", r["name"], f"used in {win['file']}", 1, name=r["name"],
                          owner=f"window {w}", file=r["file"], line=r["line"])
            _item(items, "gui_window", w, "a changed window", 0, file=win["file"], line=win["line"])
    for d in changed.get("defines", []):
        _item(items, "define", d, "a changed define", 0)
    for flag in changed.get("flags", []):
        _item(items, "flag", flag, "a changed flag", 0, flag=flag)
    for s in sweeps:
        _item(items, "sweep", s, "sweep", 9, sweep=s)
    lst = items["list"]
    if not ("loc" in sweeps):
        lst = [i for i in lst if i["kind"] != "loc"]
    if not ("sprites" in sweeps):
        lst = [i for i in lst if i["kind"] != "sprite"]
    cap = ex.get("max_items", 60)
    live = [i for i in lst if i["live"]]
    if ex.get("live") is False:
        cut = live
    else:
        cut = live[cap:]
    keep = [i for i in lst if i not in cut]
    return keep, [{"item": f"{i['kind']} {i['about']}", "reason": "explore.live false" if ex.get("live") is False
                   else f"over the cap of {cap} live items"} for i in cut]


def ids_in_line(line, idx):
    """Which mod file or mod id a log line names (attribution of error.log lines)."""
    low = line.replace("\\", "/").lower()
    for f in sorted(idx.mod_files, key=len, reverse=True):
        if f.lower() in low:
            return f
    for table in (idx.events, idx.focuses, idx.decisions, idx.ideas):
        for ident, e in table.items():
            if e.get("in_mod") and re.search(r"(?<![A-Za-z0-9_.])" + re.escape(ident) + r"(?![A-Za-z0-9_])", line):
                return e["file"]
    return None
