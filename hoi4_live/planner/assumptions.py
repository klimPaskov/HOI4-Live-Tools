"""Goals and operations carry the assumptions they rest on; the planner re-checks them from every picture.

A goal or operation row may carry `assumes`: a list of conditions in the plan's predicate language (the executor's
plan_predicate). When one that held stops holding, the row's ground is gone and the campaign layer is asked for a NEW
goal and operation set (a `new_goals` request with a deadline and a default), never a patch of dates. Implicit
assumptions are checked too: a goal whose `done` holds is met (early or not), and every goal met means the next ones.

Only conditions the planner's own snapshot decides are judged here (wars, states controlled, factories, divisions,
dates, focuses); the rest return None (unknown) and are left to the executor, whose `assumption_broken` events reach
the same trigger. Nothing here names a country, a state or a date.
"""

import re

from .state import day_of

CMP = re.compile(r"^\s*(\w+)(?::(\w+))?\s*(>=|<=|>|<|==|=)\s*([-\d.]+)\s*$")
DATE = re.compile(r"^\s*date\s*(>=|<=|>|<|==|=)\s*(\d{4}\.\d{1,2}\.\d{1,2})\s*$")


def _cmp(a, op, b):
    return {">=": a >= b, "<=": a <= b, ">": a > b, "<": a < b, "==": a == b, "=": a == b}[op]


def _divisions(snap):
    armies = snap.get("armies") or {}
    if isinstance(armies, dict):
        rows = armies.values()
    else:
        rows = armies
    n = 0
    for a in rows:
        if isinstance(a, dict):
            n += int(a.get("divisions") or a.get("division_count") or 0)
    return n


def holds(cond, snap):
    """True / False / None (the snapshot cannot decide it)."""
    if isinstance(cond, dict):
        if "all" in cond:
            got = [holds(c, snap) for c in cond["all"]]
            return False if False in got else (None if None in got else True)
        if "any" in cond:
            got = [holds(c, snap) for c in cond["any"]]
            return True if True in got else (None if None in got else False)
        if "not" in cond:
            g = holds(cond["not"], snap)
            return None if g is None else not g
        return None
    if isinstance(cond, list):
        return holds({"all": cond}, snap)
    if not isinstance(cond, str):
        return None
    c = cond.strip()
    if c.startswith("not:") or c.startswith("!"):
        g = holds(c[4:] if c.startswith("not:") else c[1:], snap)
        return None if g is None else not g
    m = DATE.match(c)
    if m:
        d = day_of(m.group(2))
        return None if d is None or snap.get("day") is None else _cmp(snap["day"], m.group(1), d)
    head, _, arg = c.partition(":")
    if head == "at_war_with" and snap.get("wars_known", True):
        return arg in set(snap.get("wars") or [])
    if head == "not_at_war" and snap.get("wars_known", True):
        return arg not in set(snap.get("wars") or []) if arg else not snap.get("wars")
    if head == "at_war" and snap.get("wars_known", True):
        return bool(snap.get("wars"))
    if head == "controls_state":
        ctl = (snap.get("controllers") or {})
        if str(arg) not in ctl:
            return None
        return ctl[str(arg)] == snap.get("player")
    if head in ("focus_done", "focus_completed"):
        return True if arg in set(snap.get("focuses_done") or []) else None  # not seen done: maybe unread
    m = CMP.match(c)
    if m:
        name, tag, op, num = m.group(1), m.group(2), m.group(3), float(m.group(4))
        if name == "factories" and (tag in (None, snap.get("player"))) and snap.get("factories_total") is not None:
            return _cmp(float(snap["factories_total"]), op, num)
        if name == "divisions" and tag is None and snap.get("armies") is not None:
            return _cmp(float(_divisions(snap)), op, num)
    return None


_TABLE = []


def syntax_errors(cond):
    """The plan predicate grammar's problems with `cond` (hoi4facts/validate.py parse_predicate with the schema's
    atom table, as the validator and the executor read it); [] when it parses. Without the planning tools: a
    plain shape check."""
    if not _TABLE:
        try:
            import json as _json
            import os as _os
            import sys as _sys
            from .facts import REPO, tools_dir
            d = tools_dir()
            if d and d not in _sys.path:
                _sys.path.insert(0, d)
            from hoi4facts.validate import parse_predicate
            with open(_os.path.join(REPO, "skills", "hoi4-campaign-playbook", "plan.schema.json"),
                      encoding="utf-8") as f:
                table = _json.load(f)["definitions"]["predicate"]["x-atoms"]
            _TABLE.append((parse_predicate, table))
        except Exception:  # no planning tools here: the shape check below
            _TABLE.append(None)
    if _TABLE[0] is None:
        ok = isinstance(cond, (str, dict, list)) and bool(cond)
        return [] if ok else ["%r is not a condition" % (cond,)]
    fn, table = _TABLE[0]
    try:
        return [p for _, p in fn(cond, table)[1]]
    except Exception as e:
        return ["%r: %s" % (cond, e)]


def rows(plan):
    """(kind, row) for every goal and operation that carries assumptions or a done condition."""
    for key in ("goals", "operations"):
        for r in plan.get(key) or []:
            if isinstance(r, dict) and r.get("id"):
                yield key, r


def fresh_memory():
    return {"held": {}, "met": {}, "broken": {}}


def watch(plan, snap, memory):
    """Events from the plan's own assumptions: assumption_broken (a condition that held no longer holds), goal_met (a goal's done holds), goals_met (every goal with a done condition met).
    `memory` (fresh_memory()) keeps what held, so each break is told once until it holds again."""
    out = []
    day = snap.get("day")
    for key, r in rows(plan):
        rid = r["id"]
        for i, cond in enumerate(r.get("assumes") or []):
            cid = "%s#%d" % (rid, i)
            g = holds(cond, snap)
            if g is True:
                memory["held"][cid] = day
                memory["broken"].pop(cid, None)
            elif g is False and cid in memory["held"] and cid not in memory["broken"]:
                memory["broken"][cid] = day
                out.append({"kind": "assumption_broken", "day": day, "detail": {
                    "id": rid, "row": key, "assumption": cond, "held_until": memory["held"][cid],
                    "why": "%s %s rests on %s, which no longer holds" % (key[:-1], rid, _text(cond))}})
        if key == "goals" and r.get("done") and rid not in memory["met"] and holds(r["done"], snap) is True:
            memory["met"][rid] = day
            by = day_of(r.get("by"))
            early = by is not None and day is not None and by - day > 30
            out.append({"kind": "goal_met", "day": day, "detail": {
                "id": rid, "early_days": (by - day) if early else 0,
                "why": "goal %s met%s" % (rid, " %d days early" % (by - day) if early else "")}})
    goals = [r for k, r in rows(plan) if k == "goals" and r.get("done")]
    if goals and all(r["id"] in memory["met"] for r in goals) and not memory.get("all_met"):
        memory["all_met"] = day
        out.append({"kind": "goals_met", "day": day, "detail": {
            "id": "plan", "why": "every goal with a done condition is met (%s)" % ", ".join(r["id"] for r in goals)}})
    return out


def _text(cond):
    import json
    return cond if isinstance(cond, str) else json.dumps(cond)[:160]
