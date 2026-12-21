"""The plan's order and times for focuses, kept through every re-plan.

A focus whose reward (or an event it fires) gives a war goal, a claim, an annexation, a puppet, a declaration, a pact,
a faction or a guarantee is "dated" (hoi4facts Game.dated_effects, read from common/national_focus and events: no list
of names). A dated focus never starts before the time the plan gives it: the date floor of its `focus_when` and its
place in the researched schedule (`_route_focus_schedule`). The planner records which of the plan's focuses are dated
once per run (_meta.dated_focuses, with the approved rows); the gates refuse a candidate that lets a dated focus start
earlier than the plan allows, naming the row; the re-plan fills an idle slot from the schedule, never with a dated
focus before its time.

c10b-b9f3fcdf stream (19 Dec 2026): a re-plan on 1936.02.08 read an empty focus offer, called every plan key a misfit,
cut focus_path from 59 to 10 keys and focus_when from 71 to 22 rows; GER_anschluss lost "date >= 1938.5.26" and was
the 5th focus taken.
"""

import re

from .state import day_of

DATED = "dated_focuses"
FLOOR = re.compile(r"^\s*date\s*(>=|>)\s*(\d{4}\.\d{1,2}\.\d{1,2})\s*$")


def _day(text):
    try:
        return day_of(text)
    except Exception:  # noqa: BLE001 - an unreadable date gives no floor
        return None


def when_floor(cond):
    """The latest top-level "date >= D" (or "date > D") floor of a focus_when predicate (a string, or {"all": [...]}),
    as date text; None without one. A floor inside an "any" is no floor (another branch may hold earlier)."""
    atoms = [cond] if isinstance(cond, str) else (cond.get("all") if isinstance(cond, dict) else None) or []
    best = None
    for a in atoms:
        m = FLOOR.match(a) if isinstance(a, str) else None
        if m and (best is None or (_day(m.group(2)) or 0) > (_day(best) or 0)):
            best = m.group(2)
    return best


def schedule(plan):
    """[(focus, start date text)] of the researched schedule, in its order."""
    out = []
    for r in plan.get("_route_focus_schedule") or [] if isinstance(plan, dict) else []:
        if isinstance(r, dict) and isinstance(r.get("id"), str):
            out.append((r["id"], r.get("start")))
        elif isinstance(r, str):
            out.append((r, None))
    return out


def plan_time(plan, key, base_floors=None):
    """The earliest day the plan gives `key`: the later of its focus_when floor (the approved one when recorded) and
    its schedule start; None when the plan gives no time."""
    days = []
    fw = plan.get("focus_when") if isinstance(plan.get("focus_when"), dict) else {}
    for f in ((base_floors or {}).get(key), when_floor(fw.get(key))):
        if f:
            days.append(_day(f))
    for k, start in schedule(plan):
        if k == key and start:
            days.append(_day(start))
    days = [d for d in days if d is not None]
    return max(days) if days else None


def classify(plan, tree):
    """{focus: [dated effects]} for the plan's focuses (path, fallback, harmless, schedule, focus_when) whose game
    effects are dated; {} without the tree."""
    if not tree:
        return {}
    keys = set()
    for k in ("focus_path", "focus_fallback", "focus_harmless"):
        keys |= {x for x in plan.get(k) or [] if isinstance(x, str)}
    keys |= {k for k, _ in schedule(plan)}
    keys |= set(plan.get("focus_when") or {}) if isinstance(plan.get("focus_when"), dict) else set()
    return {k: list((tree.get(k) or {}).get("dated") or []) for k in sorted(keys) if (tree.get(k) or {}).get("dated")}


def recorded(plan):
    m = plan.get("_meta") if isinstance(plan, dict) else None
    got = m.get(DATED) if isinstance(m, dict) else None
    return got if isinstance(got, dict) else None


def _floors(base):
    """{focus: floor date} from the approved rows (adapt.approved_rows focus_when:<key>)."""
    return {k.split(":", 1)[1]: (v or {}).get("floor") for k, v in (base or {}).items() if k.startswith("focus_when:")}


def early(plan, snap, dated, base=None):
    """{focus: why} for each dated focus not done that the plan lets start before its time: it is in focus_path or
    focus_fallback and its focus_when floor is earlier than the plan's time for it (or missing) while today is
    earlier still."""
    today = snap.get("day") if isinstance(snap.get("day"), int) else _day(snap.get("date"))
    if today is None or not dated:
        return {}
    done = set(snap.get("focuses_done") or []) | ({snap["focus"]} if snap.get("focus") else set())
    floors = _floors(base)
    listed = [k for key in ("focus_path", "focus_fallback") for k in plan.get(key) or [] if isinstance(k, str)]
    fw = plan.get("focus_when") if isinstance(plan.get("focus_when"), dict) else {}
    out = {}
    for k in listed:
        if k not in dated or k in done or k in out:
            continue
        due = plan_time(plan, k, floors)
        if due is None or due <= today:
            continue
        have = _day(when_floor(fw.get(k))) if when_floor(fw.get(k)) else None
        if have is None or have < due:
            out[k] = "focus_when:%s floor %s, the plan's time %s (%s)" % (
                k, when_floor(fw.get(k)) or "none", _text(due), ", ".join(dated[k][:3]))
    return out


def _text(day):
    from .state import date_text
    try:
        return date_text(day)
    except Exception:  # noqa: BLE001
        return str(day)


def violations(incumbent, candidate, snap):
    """["dated focus <key> ...: <why>"] for the dated focuses the candidate lets start earlier than the incumbent did
    (a floor dropped or lowered, a dated focus listed without its time)."""
    dated = recorded(candidate) or recorded(incumbent)
    if not dated:
        return []
    from .adapt import approved
    base = approved(incumbent)
    was = early(incumbent, snap, dated, base)
    now = early(candidate, snap, dated, base)
    return ["dated focus %s would start before the plan's time: %s" % (k, why) for k, why in sorted(now.items())
            if k not in was]


def next_entries(plan, snap, tree=None, dated=None, misfit=(), lists=("focus_harmless", "focus_fallback")):
    """The focuses an idle slot may take now, in order: the researched schedule's entries not done whose
    prerequisites are done (the tree) and that are not dated before their time; then the plan's harmless and fallback
    entries under the same rule."""
    today = snap.get("day") if isinstance(snap.get("day"), int) else _day(snap.get("date"))
    done = set(snap.get("focuses_done") or []) | ({snap["focus"]} if snap.get("focus") else set())
    dated = dated if dated is not None else (recorded(plan) or {})
    from .adapt import approved
    floors = _floors(approved(plan))
    out = []
    cands = [k for k, _ in schedule(plan)] + [k for key in lists for k in plan.get(key) or [] if isinstance(k, str)]
    for k in cands:
        if k in done or k in out or k in misfit:
            continue
        row = (tree or {}).get(k)
        if tree:
            if row is None or set(row.get("exclusive") or ()) & done:
                continue
            if not all(set(g) & done for g in row.get("prereq") or [] if g):
                continue
        if k in dated:
            due = plan_time(plan, k, floors)
            if due is not None and today is not None and due > today:
                continue
        out.append(k)
    return out


def order_violations(incumbent, candidate, snap, allowed_out=()):
    """["focus_path ..."]: a candidate that drops a still planned focus of the incumbent's open path (other than
    `allowed_out`, the misfits the re-plan named), changes the order of the ones it keeps, or puts in a focus that is
    neither in the researched schedule nor among the plan's harmless and fallback entries. The planner may add after
    and fill before; it never scrambles what is still valid (c10b-b9f3fcdf: model answers cut the 59-key path to 4
    economy keys, and the war focuses came back later without their order)."""
    done = set(snap.get("focuses_done") or []) | ({snap["focus"]} if snap.get("focus") else set())

    def open_path(p):
        return [k for k in p.get("focus_path") or [] if isinstance(k, str) and k not in done]

    was, now = open_path(incumbent), open_path(candidate)
    if was == now:
        return []
    out = []
    gone = [k for k in was if k not in now and k not in allowed_out]
    if gone:
        out.append("focus_path drops %s: still planned and valid; the researched order keeps them (name a "
                   "refusal by the game to take one out)" % ", ".join(gone[:6]))
    kept = [k for k in now if k in was]
    if kept != [k for k in was if k in now]:
        out.append("focus_path reorders the planned focuses %s: the researched order stays; fill before them or "
                   "add after them" % ", ".join(kept[:6]))
    # the researched schedule says which focuses belong to the plan; a plan without one (or a new government's)
    # takes additions from the game's offers, judged by the offers gate
    known = schedule(incumbent) and {k for k, _ in schedule(incumbent)} | {k for key in ("focus_harmless", "focus_fallback")
                                                   for k in incumbent.get(key) or [] if isinstance(k, str)}
    if known:
        new = [k for k in now if k not in was and k not in known]
        if new:
            out.append("focus_path adds %s: neither in the researched schedule nor among the plan's harmless and "
                       "fallback focuses" % ", ".join(new[:6]))
    return out
