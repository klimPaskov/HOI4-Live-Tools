"""The packet a review gets: compact, structured, built by code; never a raw dump; a hard size cap.

Sources: the trigger's own row (the operational judge's evidence for operation_failing), the operation's rows in the
plan in force (and the checkpoints, contingencies and other operations that name its enemies), the relevant state
from the run's latest snapshot (RUN/state/*.json: the operation's formations and their fronts, supply,
organisation, casualties and surrender per enemy, the battles against those enemies and the enemy divisions our
country sees in them), what was tried (the judge's `tried`, the executor's operation memory, earlier patches for
this operation and how they ended), the plan's goal and play-mode constraints, and the lessons that match.

The cap is in characters of the JSON (`MAX_CHARS`, a setting); over it, parts are cut in a fixed order (battles,
lessons, related rows, long texts) and the packet says what was cut. Tokens are estimated as characters / 4.
"""

import copy
import json

from . import rows as rw
from . import triggers as tg

MAX_CHARS = 32000
TEXT_CAP = 240
SCHEMA = "hoi4-live/review-packet/1"


def _short(v, cap=TEXT_CAP):
    """A row with long texts shortened and private underscore keys dropped."""
    if isinstance(v, dict):
        return {k: _short(x, cap) for k, x in v.items() if not str(k).startswith("_")}
    if isinstance(v, list):
        return [_short(x, cap) for x in v]
    if isinstance(v, str) and len(v) > cap:
        return v[:cap] + "..."
    return v


def _row(plan, lst, rid):
    for r in plan.get(lst) or []:
        if isinstance(r, dict) and r.get("id") == rid:
            return r
    return None


def _enemies(op):
    return [e for e in (op or {}).get("enemies") or [] if isinstance(e, str)]


def related_rows(plan, op):
    """Checkpoints whose `must` names one of the operation's enemies (and the contingencies they call), and the
    other operations sharing an enemy (id, enemies, armies only)."""
    tags = _enemies(op)
    out = {"checkpoints": [], "contingencies": [], "operations": []}
    if not tags:
        return out
    named = set()
    for c in plan.get("checkpoints") or []:
        text = json.dumps(c.get("must"))
        if any(t in text for t in tags):
            out["checkpoints"].append({k: c.get(k) for k in ("id", "by", "must", "else") if k in c})
            e = str(c.get("else") or "")
            if e.startswith("contingency:"):
                named.add(e.split(":", 1)[1])
    for c in plan.get("contingencies") or []:
        if c.get("id") in named:
            out["contingencies"].append(_short(c, 160))
    for o in plan.get("operations") or []:
        if o is op or not isinstance(o, dict):
            continue
        if set(_enemies(o)) & set(tags):
            out["operations"].append({"id": o.get("id"), "enemies": _enemies(o),
                                      "armies": [f.get("army") for f in o.get("formations") or []]})
    return out


def state_part(snap, op):
    """The relevant state as our country sees it, from one snapshot."""
    if not isinstance(snap, dict):
        return {"note": "no snapshot"}
    tags = set(_enemies(op))
    names = [f.get("army") for f in (op or {}).get("formations") or [] if f.get("army")]
    land = snap.get("land") or {}
    armies = []
    for a in land.get("armies") or []:
        if a.get("army") not in names and not any(n.startswith(a.get("army") or "\0") for n in names):
            continue
        armies.append({"army": a.get("army"), "group": a.get("group"), "divisions": a.get("divisions"),
                       "executing": a.get("executing"), "orders": a.get("battle_plan_orders"),
                       "org": a.get("organisation_mean"), "supply": a.get("supply_mean"),
                       "supply_lowest": a.get("supply_lowest"), "planning": (a.get("planning") or {}).get("mean"),
                       "states": a.get("states")})
    groups = {a["group"] for a in armies if a.get("group")}
    fronts = []
    for g in land.get("groups") or []:
        if g.get("group") not in groups:
            continue
        for o in g.get("orders") or []:
            fronts.append({"group": g.get("group"), "id": o.get("id"), "kind": o.get("kind"),
                           "divisions": o.get("divisions"), "executing": o.get("executing"),
                           "states": o.get("states"),
                           "offensives": [{"targets": x.get("target_states"), "path": x.get("path_states"),
                                           "divisions": x.get("divisions"), "executing": x.get("executing")}
                                          for x in o.get("offensives") or []]})
    wars = snap.get("wars") or {}
    per = {t: {k: e.get(k) for k in ("casualties_own", "casualties_enemy", "surrender_progress", "capitulated",
                                       "states_controlled", "states_owned", "vp_total", "vp_held_by_us")}
           for t, e in (wars.get("per_enemy") or {}).items() if t in tags}
    borders = [{k: b.get(k) for k in ("tag", "own_states", "their_states", "divisions")}
               for b in wars.get("borders") or [] if b.get("tag") in tags]
    battles = []
    seen_enemy = 0
    for b in (snap.get("battles") or {}).get("list") or []:
        if not tags & set(b.get("enemy") or []):
            continue
        seen_enemy += (b.get("their_engaged") or 0) + (b.get("their_reserve") or 0)
        battles.append({k: b.get(k) for k in ("province", "state", "terrain", "we", "winning", "hours",
                                               "our_engaged", "our_reserve", "their_engaged", "their_reserve",
                                               "our_org", "their_org", "our_supply", "our_planning")})
    ex = ((snap.get("executor") or {}).get("operations") or {}).get((op or {}).get("id")) or {}
    return {"date": snap.get("date"), "armies": armies, "fronts": fronts, "enemies": per, "borders": borders,
            "battles": battles, "enemy_divisions_seen_in_battle": seen_enemy,
            "executor_operation": {k: ex.get(k) for k in ("phase", "executing", "prepared", "exhausted",
                                                           "resting", "lent", "fought")}}


def _mentions(value, tokens):
    return tg.mentions(json.dumps(value, ensure_ascii=False), tokens)


def subject_rows(plan, tokens, per_list=6):
    """The declared rows and section keys (rows.py) whose text names a subject token: what the review may change
    about this subject, as the plan has it now (texts shortened)."""
    tokens = [t for t in tokens or () if t]
    out = {}
    if not tokens:
        return out
    for lst in rw.ROW_LISTS:
        hit = [_short(r, 160) for r in plan.get(lst) or [] if isinstance(r, dict) and _mentions(r, tokens)]
        if hit:
            out[lst] = hit[:per_list]
    for sec in rw.SECTIONS:
        v = plan.get(sec)
        if isinstance(v, dict):
            hit = {k: _short(x, 160) for k, x in v.items() if not str(k).startswith("_")
                   and (_mentions({k: x}, tokens))}
            if hit:
                out[sec] = hit
    return out


def economy_part(snap, tokens):
    """The state a non-operation review needs, as our country sees it: factories, lines, stockpile cover and
    shortages, idle research, overdrawn provinces, the executor's failing orders and the findings on the subject."""
    if not isinstance(snap, dict):
        return {"note": "no snapshot"}
    eco, prod = snap.get("economy") or {}, snap.get("production") or {}
    ex = snap.get("executor") or {}
    tokens = [t for t in tokens or () if t]
    return {"date": snap.get("date"),
            "factories": eco.get("factories"), "civilian_idle": eco.get("civilian_idle"),
            "fuel": eco.get("fuel"),
            "resources_short": sorted(k for k, v in (eco.get("resources") or {}).items()
                                      if isinstance(v, dict) and v.get("short")),
            "lines": prod.get("line_total"), "military_assigned": prod.get("military_assigned"),
            "stockpile": prod.get("stockpile"), "resource_shortages": (prod.get("resource_shortages") or [])[:8],
            "research_idle_slots": (snap.get("research") or {}).get("idle_slots"),
            "overdrawn_provinces": ((snap.get("stacking") or {}).get("overdrawn_provinces") or [])[:6],
            "executor_failures": [f for f in ex.get("failures") or [] if not tokens or _mentions(f, tokens)][:6],
            "executor_blocked": (ex.get("blocked") or [])[:6] if isinstance(ex.get("blocked"), list) else ex.get("blocked"),
            "checkpoints_passed": ex.get("checkpoints_passed"), "checkpoints": ex.get("checkpoints"),
            "findings": [_short(f, 200) for f in snap.get("findings") or [] if tokens and _mentions(f, tokens)][:4]}


def build(trigger, plan, snap=None, history=(), lessons=(), max_chars=MAX_CHARS, version=None, issues=(),
          judged=()):
    """The packet (dict) and its size {chars, tokens_estimate, cut}. `issues` are the run's open issues on the
    trigger's subject, `judged` the operational judge's open rows (operation_failing raised/updated)."""
    op = _row(plan, "operations", trigger.get("operation")) if trigger.get("operation") else None
    row = trigger.get("row") or {}
    ev = row.get("evidence") if isinstance(row.get("evidence"), dict) else {}
    goal = plan.get("goal")
    fair = plan.get("constraints") if isinstance(plan.get("constraints"), dict) else {}
    packet = {
        "schema": SCHEMA,
        "plan_version": version,
        "trigger": {"kind": trigger.get("kind"), "state": row.get("state"), "operation": trigger.get("operation"),
                    "severity": row.get("severity"), "verdict": row.get("verdict"), "summary": row.get("summary"),
                    "day": row.get("day"), "checkpoint": row.get("checkpoint"), "reason": row.get("reason"),
                    "with": row.get("with")},
        "evidence": copy.deepcopy(ev),
        "goal": _short(goal, 400),
        "play_mode": plan.get("play_mode") or (plan.get("_meta") or {}).get("play_mode") or "fair",
        "constraints": sorted(k for k, v in fair.items() if not str(k).startswith("_")
                              and (v.get("value") if isinstance(v, dict) else v) not in (None, False)),
        "operation": _short(op) if op else None,
        "related": related_rows(plan, op) if op else {},
        "state": state_part(snap, op) if op else economy_part(snap, trigger.get("subject")),
        "subject": sorted(trigger.get("subject") or ()),
        "requests": [r for r in trigger.get("reasons") or [] if r][-6:],
        "plan_rows": {} if op else subject_rows(plan, trigger.get("subject")),
        "issues": [_short(i, 200) for i in issues][:6],
        "judged": [_short(j, 200) for j in judged][:4],
        "tried": {"judge": ev.get("tried"), "expected_rule": ev.get("expected_rule"),
                  "earlier_patches": [h for h in history][-4:]},
        "lessons": list(lessons)[:6],
        "answer": {
            "write": "rows of the declared lists (%s) named by id, or by key for production "
                     "{equipment, from}, training {template}, mio {organisation, line}: change {list,id|key,"
                     "set:{dotted key: value}}, add {list,row}, remove {list,id|key}; keys of the declared sections "
                     "(%s): {section, op:set, set:{dotted key: value}}; ids and keys stay stable"
                     % (", ".join(rw.ROW_LISTS), ", ".join(rw.SECTIONS)),
            "with": "reasoning: two lines; expect: {by_days, one of progress_at_least | lag_days_at_most | "
                    "verdict_not (an operation's judge readings) | quiet: true (no repeat of this subject)}",
            "executor_fault": "when the plan already asks for what the request wants and the executor does not do "
                              "it, answer {no_change: true, executor_fault: {lane, why}, reasoning: [2 lines]}",
            "base_version": version,
            "never": "orders, the goal, the play mode's rules, war enemies, diplomacy, console or test tools, "
                     "keys outside the declared set",
        },
    }
    cut = []

    def size():
        return len(json.dumps(packet, ensure_ascii=False, separators=(",", ":")))

    steps = [
        ("battles", lambda: packet["state"].__setitem__("battles", (packet["state"].get("battles") or [])[:6])),
        ("lessons", lambda: packet.__setitem__("lessons", packet["lessons"][:2])),
        ("related contingencies", lambda: packet["related"].__setitem__("contingencies", [
            {"id": c.get("id")} for c in packet["related"].get("contingencies") or []])),
        ("operation texts", lambda: packet.__setitem__("operation", _short(op, 60) if op else None)),
        ("plan rows", lambda: packet.__setitem__("plan_rows", {k: (v[:2] if isinstance(v, list) else v)
                                                               for k, v in packet["plan_rows"].items()})),
        ("findings", lambda: packet["state"].__setitem__("findings", [])),
        ("battles", lambda: packet["state"].__setitem__("battles", [])),
        ("army states", lambda: [a.pop("states", None) for a in packet["state"].get("armies") or []]),
    ]
    for name, step in steps:
        if size() <= max_chars:
            break
        if packet.get("state") is not None or name not in ("battles", "army states"):
            try:
                step()
                cut.append(name)
            except (AttributeError, TypeError):
                pass
    n = size()
    packet["size"] = {"chars": n, "tokens_estimate": n // 4, "cap_chars": max_chars, "cut": cut,
                      "over_cap": n > max_chars}
    return packet
