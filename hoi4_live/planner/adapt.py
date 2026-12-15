"""The plan adapts to the game as it is: keys the game refuses are re-planned from what it offers now, dates are
expectations that move with the state, and a plan whose goals are met or impossible gets the next goals.

Stream 2 (11-12 Dec): Germany capitulated on 1941.09.21 and became a democratic republic with 0 divisions. Every
focus, design and adviser key of the plan was refused, every dated rule expired, and nothing re-planned: the
country idled four game years. The owner (11 Dec): "the whole point is to make everything adaptable".

    replan(plan, snap, offers, refused, why)      -> patch: the refused or unoffered keys out, offered keys in
    drift(plan, snap, plan_state)                 -> (days, evidence): how late the state runs against the plan
    shift(plan, snap, days, why)                  -> patch: the dated rules not yet due move by the drift
    defeated(snap)                                -> True after a capitulation / change of government at peace
    next_goals(plan, snap, why, defeated)         -> patch: goals from the position (recovery when defeated)
    adapt(plan, snap, offers, refused, plan_state, events) -> (patch or None, notes)

Every patch is escalated with its reason, so the gates and the journal carry why. Dates are kept: a moved row keeps
its researched date in its why ("[expected <date>, moved <n> days: <why>]") and RUN/planner/expectations.json
(update.py) keeps the first-seen researched date of every row. No tag, state id, key
or date is written in here: everything comes from the plan, the reads and the offers.
"""

import copy
import math
import re

from .offers import family
from .state import date_text, day_of

DATE_ATOM = re.compile(r"(date\s*(?:>=|>|==|<=|<)?\s*:?\s*|^)(\d{4}\.\d{1,2}\.\d{1,2})")
# the dated fields of the plan format that carry a war or strategy expectation (moved with the drift); economy
# rows (production.from, construction_plan.when, research_path.not_before) are "not before" floors and stay
DATED_LISTS = {"checkpoints": ("by",), "goals": ("by",), "vp_targets": ("by",)}
COND_LISTS = {"diplomacy": ("when",), "phases": ("enter", "exit"), "contingencies": ("when",),
              "decision_rules": ("when",), "operations": ("execute_on",)}
# the lists that carry the date as a prior in their own fields (FORMAT-NEEDS F1: expect, latest, prior_source)
PRIOR_LISTS = ("diplomacy", "operations", "invasions", "goals", "checkpoints")
MIN_DRIFT = 30
# the declarations: an automatic drift moves one at most to its researched `latest` (its researched date plus this
# window when the row names no latest); a later war needs an explicit planner directive with its rationale
DECLARE_ACTIONS = ("declare", "declare_war")
WAR_SHIFT_WINDOW_DAYS = 60
RECOVERY_DAYS = 365


# ---------------------------------------------------------------------------------------------- re-plan keys
def _tree_order(keys, done, tree):
    """The keys in an order the game's tree allows: each after its prerequisites (done or earlier in the list),
    none mutually exclusive with a done or an earlier key; a key that cannot be placed is left out. Without the
    tree (no game files) the keys stay as they are."""
    if not tree:
        return list(keys)
    have, out, rest = set(done), [], list(keys)
    for _ in range(len(rest) + 1):
        moved = False
        for k in list(rest):
            row = tree.get(k) or {}
            if set(row.get("exclusive") or ()) & have:
                rest.remove(k)
                continue
            if all(set(g) & have for g in row.get("prereq") or [] if g):
                out.append(k)
                have.add(k)
                rest.remove(k)
                moved = True
        if not moved:
            break
    return out


def replan(plan, snap, offers, refused, why, tree=None):
    """A patch that takes the refused keys (and the plan keys the offers show unavailable) out of the plan and puts
    what the game offers now in their place. `refused`: [{"domain", "key"}] (keys.refused); `tree`: the focus tree
    {key: {"prereq", "exclusive"}} from the game files (facts.focus_tree), so the new path is one the game allows."""
    offers = offers or {}
    bad = {}
    for r in refused or []:
        bad.setdefault(r.get("domain"), set()).add(r.get("key"))
    ops = []
    done = set(snap.get("focuses_done") or []) | ({snap["focus"]} if snap.get("focus") else set())
    # focus: the plan's open keys the game can start first, then the open tree's offers, then the unknown ones
    path = [k for k in plan.get("focus_path") or [] if isinstance(k, str)]
    unav = set((offers.get("focus_unavailable") or {})) | bad.get("focus", set())
    offered = [k for k in offers.get("focus") or [] if k not in done]
    if unav & set(path) or (offers.get("focus") is not None and not any(k in offered for k in path if k not in done)):
        left = [k for k in path if k not in done and k not in unav]
        now = [k for k in left if k in offered] + [k for k in offered if k not in left]
        tail = _tree_order(now + [k for k in left if k not in now], done | set(
            k for k in path if k in done), tree)
        if tail != [k for k in path if k not in done]:
            ops.append({"op": "replace_tail", "key": "focus_path", "items": tail})
            listed = set(tail) | done | {k for k in plan.get("focus_fallback") or [] if k not in unav}
            for key in ("focus_deadlines", "focus_when"):
                d = plan.get(key)
                if isinstance(d, dict) and set(d) - listed:
                    ops.append({"op": "set", "key": key, "value": {k: v for k, v in d.items() if k in listed}})
        fb = [k for k in plan.get("focus_fallback") or [] if isinstance(k, str)]
        if set(fb) & unav:
            ops.append({"op": "set", "key": "focus_fallback", "value": [k for k in fb if k not in unav]})
    # research: refused techs out of the path
    if bad.get("research"):
        items, changed = [], False
        for item in plan.get("research_path") or []:
            if isinstance(item, dict) and isinstance(item.get("techs"), list):
                techs = [t for t in item["techs"] if t not in bad["research"]]
                changed |= len(techs) != len(item["techs"])
                if techs:
                    items.append(dict(item, techs=techs))
            elif isinstance(item, str):
                changed |= item in bad["research"]
                if item not in bad["research"]:
                    items.append(item)
            else:
                items.append(item)
        if changed:
            ops.append({"op": "set", "key": "research_path", "value": items})
    # production: lines on a design the game does not offer are re-pointed to the family's producible design
    producible = offers.get("production")
    rows = [r for r in plan.get("production") or [] if isinstance(r, dict)]
    if rows and (bad.get("production") or producible is not None):
        fams = {}
        for eq in producible or []:
            fams.setdefault(family(eq), []).append(eq)
        new_rows, moved = [], []
        for r in rows:
            eq = r.get("equipment")
            if not isinstance(eq, str) or r.get("remove"):
                new_rows.append(r)
                continue
            gone = eq in bad.get("production", set()) or (producible is not None and eq not in producible
                                                         and family(eq) not in fams)
            if not gone:
                new_rows.append(r)
                continue
            alt = sorted(fams.get(family(eq)) or [], key=_version)
            if alt and alt[-1] != eq:
                new_rows.append(dict(r, equipment=alt[-1], why="%s [re-pointed from %s: %s]" % (
                    r.get("why", ""), eq, "not offered now")))
            moved.append(eq)
        if moved:
            ops.append({"op": "set", "key": "production", "value": new_rows})
    # politics: refused ideas out of the auto order (an emptied entry takes the first idea the game offers)
    if bad.get("politics"):
        auto = plan.get("politics_auto") if isinstance(plan.get("politics_auto"), dict) else {}
        order, changed = [], False
        for e in auto.get("order") or []:
            if isinstance(e, dict) and isinstance(e.get("ideas"), list) and set(e["ideas"]) & bad["politics"]:
                ideas = [i for i in e["ideas"] if i not in bad["politics"]]
                e = dict(e, ideas=ideas) if ideas else {k: v for k, v in e.items() if k != "ideas"}
                changed = True
            order.append(e)
        if changed:
            ops.append({"op": "set", "key": "politics_auto.order", "value": order})
        for p in plan.get("politics") or []:
            if isinstance(p, dict) and p.get("id") and (p.get("idea") in bad["politics"] or
                                                        set(p.get("ideas") or []) & bad["politics"]):
                ops.append({"op": "remove", "key": "politics", "id": p["id"]})
    # designs whose base the game refused
    for d in plan.get("designs") or []:
        if isinstance(d, dict) and d.get("id") and bad.get("designs") and \
                set(str(v) for v in d.values() if isinstance(v, str)) & bad["designs"]:
            ops.append({"op": "remove", "key": "designs", "id": d["id"]})
    # decisions the game enables with no plan entry get a rule (taken by value by the executor)
    have = {r.get("decision") for r in plan.get("decision_rules") or [] if isinstance(r, dict)}
    for dec in offers.get("decisions") or []:
        if dec not in have and snap.get("date"):
            ops.append({"op": "add", "key": "decision_rules", "item": {
                "decision": dec, "max": 1, "when": "date >= %s" % str(snap["date"])[:10],
                "why": "re-plan %s: enabled by the game with no plan entry (%s)" % (snap["date"], why)}})
    if not ops:
        return None
    return {"summary": "re-plan from what the game offers now (%s)" % why, "reason": why, "escalated": True,
            "ops": ops}


def _version(eq):
    tail = str(eq).rpartition("_")[2]
    return int(tail) if tail.isdigit() else 0


# ---------------------------------------------------------------------------------------------- dates
def _missed_checkpoints(plan, plan_state):
    unmet = ((plan_state or {}).get("strategy") or {}).get("checkpoint_unmet") or {}
    return {k for k, v in unmet.items() if v}


def drift(plan, snap, plan_state=None, window=400, since=None, detail=False):
    """(days, evidence): how many days the game runs behind the plan's researched expectations, the median lateness
    of the expectations due in the last `window` days that are not met (focus deadlines not done, checkpoints the
    executor judged unmet). 0 when on time or unknown. `since`: the first day whose expectations count: a run that
    starts from a save is not late for what fell due before it played, and a lateness one shift has answered is not
    counted again (else every update moves the same lateness once more and the dated rows never come due)."""
    today = snap.get("day")
    if today is None:
        return (0, [], []) if detail else (0, [])
    if since is not None:
        window = min(window, today - since)
    from .warfacts import measure
    rows = []
    done = set(snap.get("focuses_done") or [])
    late = []
    for key, date in (plan.get("focus_deadlines") or {}).items():
        d = day_of(date)
        if d is not None and today - window <= d < today and key not in done:
            late.append((today - d, "focus %s expected by %s" % (key, date)))
            rows.append({"focus": key, "by": date, "days_late": today - d, "required": "focus_completed:%s" % key,
                         "measured": False})
    missed = _missed_checkpoints(plan, plan_state)
    for ck in plan.get("checkpoints") or []:
        if isinstance(ck, dict) and ck.get("id") in missed:
            d = day_of(ck.get("by"))
            if d is not None and today - window <= d < today:
                late.append((today - d, "checkpoint %s expected by %s" % (ck["id"], ck.get("by"))))
                must = ck.get("must") if isinstance(ck.get("must"), list) else [ck.get("must")] if ck.get("must") else []
                rows.append({"checkpoint": ck["id"], "by": ck.get("by"), "days_late": today - d,
                             "required": must, "measured": {str(a): measure(a, snap) for a in must}})
    if not late:
        return (0, [], []) if detail else (0, [])
    late.sort()
    if detail:
        rows.sort(key=lambda r: -r["days_late"])
        return late[len(late) // 2][0], [w for _, w in late], rows
    return late[len(late) // 2][0], [w for _, w in late]


def _shift_text(text, start, days):
    def sub(m):
        d = day_of(m.group(2))
        if d is None or d < start:
            return m.group(0)
        return m.group(1) + date_text(d + days)
    return DATE_ATOM.sub(sub, text)


def _shift_cond(cond, start, days):
    if isinstance(cond, str):
        return _shift_text(cond, start, days)
    if isinstance(cond, list):
        return [_shift_cond(c, start, days) for c in cond]
    if isinstance(cond, dict):
        return {k: _shift_cond(v, start, days) for k, v in cond.items()}
    return cond


def shift(plan, snap, days, why, missed=(), basis=None):
    """The dated war and strategy rules whose researched date is still ahead of the plan's progress (after today -
    days) move by `days`; each moved row keeps its researched date in expect.date. A declaration moves only with its
    reason row (`basis`: drift(detail=True)'s late checkpoints and focuses, each required vs measured); without a
    basis no declaration moves (CAMP39: the Low Countries declaration moved twice with no reason anyone could read)."""
    today = snap.get("day")
    if not days or today is None:
        return None
    start = today - days
    missed = set(missed or ())
    ops, war_shifts, held, reasons = [], {}, [], []
    for key, fields in list(DATED_LISTS.items()) + list(COND_LISTS.items()):
        rows = plan.get(key)
        if not isinstance(rows, list):
            continue
        out, changed = [], False
        for r in rows:
            if not isinstance(r, dict):
                out.append(r)
                continue
            rd = days
            if key == "diplomacy" and r.get("action") in DECLARE_ACTIONS:
                rd = _war_room(r, fields, days) if basis else 0
                if rd < days:
                    held.append(r.get("id"))
                if rd <= 0:
                    out.append(r)
                    continue
            r2 = copy.deepcopy(r)
            if key in PRIOR_LISTS:
                # F1: the date is a prior in `expect` / `latest`; the row fires on its condition
                for f in ("expect", "latest"):
                    d = day_of(r2.get(f))
                    if d is not None and d >= start:   # as a date inside a condition: ahead of the progress
                        r2[f] = date_text(d + rd)
            for f in fields:
                if f not in r2:
                    continue
                if f != "by":
                    r2[f] = _shift_cond(r2[f], start, rd)
                    continue
                d = day_of(r2[f])
                # a dated target moves when it is still ahead, or when it came due unmet (a met one stays)
                if d is not None and (d >= today or (d >= start and r.get("id") in missed)):
                    r2[f] = date_text(d + rd)
            if r2 != r and rd != days:
                why_r = "held at its researched latest; %s" % why
            else:
                why_r = why
            if r2 != r and key == "diplomacy" and r.get("action") in DECLARE_ACTIONS and r.get("id"):
                war_shifts[r["id"]] = rd
                reasons.append({"kind": "declaration_moved", "row": r["id"], "target": r.get("target"),
                                "from": _first_date(r, fields) or r.get("expect"),
                                "to": _first_date(r2, fields) or r2.get("expect"), "days": rd,
                                "researched": _expected(r, fields), "date": snap.get("date"),
                                "basis": (basis or [])[:4]})
            if r2 != r:
                # the researched date stays: in prior_source (F1 lists; the moved date in `expect`) or the row's
                # why, and first seen in RUN/planner/expectations.json (update.Updater._expectations)
                first = _expected(r, fields)
                if key in PRIOR_LISTS:
                    moved = r2.get("expect") if r.get("expect") else _first_date(r2, fields) or r2.get("by")
                    if moved:
                        r2["expect"] = moved
                    r2["prior_source"] = "researched %s, moved %d days: %s" % (first, rd, why_r[:160])
                else:
                    r2["why"] = "%s [expected %s, moved %d days: %s]" % (
                        re.sub(r" \[expected [^\]]*\]$", "", str(r.get("why") or "")), first, rd, why_r[:160])
                changed = True
            out.append(r2)
        if changed:
            ops.append({"op": "set", "key": key, "value": out})
    dl = plan.get("focus_deadlines")
    if isinstance(dl, dict):
        moved = {k: (date_text(day_of(v) + days) if day_of(v) is not None and day_of(v) >= start else v)
                 for k, v in dl.items()}
        if moved != dl:
            ops.append({"op": "set", "key": "focus_deadlines", "value": moved})
    if not ops:
        return None
    summary = "dates moved %d days: %s" % (days, why)
    if held:
        summary += "; declarations held at their researched latest (a later war needs a planner directive): %s" \
            % ", ".join(str(h) for h in held)
    return {"summary": summary, "reason": why, "escalated": True, "ops": ops, "war_shifts": war_shifts,
            "war_held": held, "reasons": reasons}


def _war_room(row, fields, days):
    """How many of `days` an automatic drift may move a declaration: up to its researched latest (the researched
    date plus the row's latest - expect window, else WAR_SHIFT_WINDOW_DAYS). Unknown dates: none."""
    first = day_of(_expected(row, fields))
    gate = day_of(row.get("expect") or _first_date(row, fields))
    if first is None or gate is None:
        return 0
    lat, exp = day_of(row.get("latest")), day_of(row.get("expect"))
    window = lat - exp if lat is not None and exp is not None and lat >= exp else WAR_SHIFT_WINDOW_DAYS
    return max(0, min(days, first + window - gate))


def _expected(row, fields):
    """The researched date of a row: the one its prior_source or why names from an earlier move, else its expect,
    else its first date."""
    m = re.search(r"(?:\[expected|^researched) (\d{4}\.\d{1,2}\.\d{1,2})", str(row.get("prior_source") or "")) or \
        re.search(r"\[expected (\d{4}\.\d{1,2}\.\d{1,2})", str(row.get("why") or ""))
    return m.group(1) if m else (row.get("expect") or _first_date(row, fields) or row.get("by"))


def _first_date(row, fields):
    for f in fields:
        m = DATE_ATOM.search(str(row.get(f) or ""))
        if m:
            return m.group(2)
    return None


# ---------------------------------------------------------------------------------------------- goals
def defeated(snap):
    """A capitulated country: its government changed, it is at peace and it has no army left."""
    divs = sum(int(a.get("divisions") or 0) for a in (snap.get("armies") or {}).values() if isinstance(a, dict))
    return bool(snap.get("government_changed")) and not snap.get("wars") and divs == 0


def _forbidden(plan):
    """Tags a constraint (a person's directive) forbids a war on."""
    out = set()
    for v in (plan.get("constraints") or {}).values():
        val = v.get("value") if isinstance(v, dict) else None
        for a in (val or {}).get("forbid") or [] if isinstance(val, dict) else []:
            if ":" in str(a):
                out.add(str(a).split(":", 1)[1])
    return out


def next_goals(plan, snap, why, is_defeated=False, facts=None):
    """The next goals from the position. A defeated country's goal becomes recovery (industry, a field army, the
    stability and war support to fight again); otherwise expansion towards the owner's standing goal (world
    conquest): a build-up goal now and a request for the next target in the reason (the model or the stage
    writer names it from the reads)."""
    today = snap.get("day")
    if today is None:
        return None
    by = date_text(today + RECOVERY_DAYS)
    tag = snap.get("player") or ""
    fac = snap.get("factories_total")
    ids = {g.get("id") for g in plan.get("goals") or [] if isinstance(g, dict)}
    stamp = str(snap.get("date") or "")[:10].replace(".", "_")
    rows = []
    if is_defeated:
        if fac:
            rows.append({"id": "g_recover_industry_%s" % stamp, "aim": "rebuild industry after the defeat",
                         "done": "factories:%s >= %d" % (tag, math.ceil(round(fac * 1.25, 6))), "by": by})
        rows += [{"id": "g_recover_stability_%s" % stamp, "aim": "a stable country that can rearm",
                  "done": "stability >= 0.6", "by": by},
                 {"id": "g_recover_war_support_%s" % stamp, "aim": "the war support to fight again",
                  "done": "war_support >= 0.5", "by": by}]
        aim = "recovery: rebuild industry, stability and war support, then a field army; then expand again"
    else:
        if fac:
            rows.append({"id": "g_buildup_%s" % stamp, "aim": "build up for the next war",
                         "done": "factories:%s >= %d" % (tag, math.ceil(round(fac * 1.15, 6))), "by": by})
        aim = "the next conquest towards world conquest"
    extra = []
    if not is_defeated:
        taken = {str(g.get("done") or "").split(":", 1)[1] for g in plan.get("goals") or []
                 if isinstance(g, dict) and str(g.get("done") or "").startswith("capitulated:")
                 and g.get("id") in ids and not _met(g, snap)}
        obj = next_objective(snap, facts, exclude=_forbidden(plan) | taken | set(snap.get("wars") or []))
        if obj:
            t = obj["tag"]
            aim = "the next conquest towards world conquest: %s" % obj["why"]
            rows.append({"id": "g_next_%s_%s" % (t.lower(), stamp), "aim": "%s capitulates" % t,
                         "done": "capitulated:%s" % t, "assumes": ["exists:%s" % t],
                         "expect": date_text(today + RECOVERY_DAYS), "prior_source": "computed from the live state"})
            enemies = list((plan.get("war") or {}).get("enemies") or [])
            if t not in enemies:
                extra.append({"op": "set", "key": "war.enemies", "value": enemies + [t]})
            if not any(isinstance(r, dict) and r.get("target") == t and r.get("action") in ("declare_war", "declare")
                       for r in plan.get("diplomacy") or []):
                # declared once the wars in hand are over; the executor's declaration gates (border cover, the
                # war goal) still apply
                extra.append({"op": "add", "key": "diplomacy", "item": {
                    "id": "dip_next_%s_%s" % (t.lower(), stamp), "action": "declare_war", "target": t,
                    "when": {"all": ["not_at_war:%s" % w for w in sorted(snap.get("wars") or [])]}
                    if snap.get("wars") else "date >= %s" % snap.get("date"), "expect": date_text(today + 60), "prior_source": "computed from the live state",
                    "why": "%s [NONE: computed next objective, the model leads when present]" % obj["why"]}})
    rows = [dict(r, source="computed", why="%s (%s)" % (aim, why)) for r in rows if r["id"] not in ids]
    if not rows:
        return None
    return {"summary": "next goals: %s" % aim, "reason": why, "escalated": True,
            "ops": [{"op": "add", "key": "goals", "item": r} for r in rows] + extra}


def _met(goal, snap):
    from .assumptions import holds
    return holds(goal.get("done"), snap) is True


def next_objective(snap, facts, exclude=()):
    """The most valuable reachable objective from the live state: the foreign country that holds the most victory
    points in states bordering the ones we control (the map graph), with the states it holds there. None without
    the map or the controllers read. The model, when present, leads the choice; this is the default."""
    if facts is None or not hasattr(facts, "state_neighbours"):
        return None
    me = snap.get("player")
    if not me:
        return None
    # the controllers read (own and enemy states), the rest estimated from the game's start owners
    ctl = dict(getattr(facts, "start_controllers", lambda: {})() or {})
    ctl.update({int(k): v for k, v in (snap.get("controllers") or {}).items() if str(k).isdigit() and v})
    if not ctl:
        return None
    nb, val = facts.state_neighbours(), facts.state_values()
    ours = [s for s, t in ctl.items() if t == me]
    border = {}
    for s in ours:
        for n in nb.get(s, ()):
            t = ctl.get(n)
            if t and t != me and t not in exclude:
                border.setdefault(t, set()).add(n)
    if not border:
        return None
    total = {}
    for s, t in ctl.items():
        total[t] = total.get(t, 0.0) + val.get(s, 0.0)

    def score(t):
        return (sum(val.get(s, 0.0) for s in border[t]), total.get(t, 0.0), len(border[t]))
    tag = max(sorted(border), key=score)
    return {"tag": tag, "border_states": sorted(border[tag]), "vp_bordering": score(tag)[0],
            "vp_total": total.get(tag, 0.0),
            "why": "%s holds %.0f victory points in %d states on our border (%.0f in all): the most of any neighbour"
                   % (tag, score(tag)[0], len(border[tag]), total.get(tag, 0.0))}


def mark_broken(plan, broken, snap):
    """The default for a broken assumption: the row says so in its why (the executor's rule ends or holds an
    operation whose ground is gone; the campaign layer is asked for a new goal and operation set)."""
    ops = []
    by_key = {}
    for b in broken or []:
        by_key.setdefault(b.get("row"), {}).setdefault(b.get("id"), []).append(b)
    for key, ids in by_key.items():
        rows_ = plan.get(key)
        if key not in ("goals", "operations") or not isinstance(rows_, list):
            continue
        out, changed = [], False
        for r in rows_:
            if isinstance(r, dict) and r.get("id") in ids:
                tag = "[assumption broken %s: %s]" % (snap.get("date"), "; ".join(
                    str(b.get("assumption"))[:80] for b in ids[r["id"]]))
                if tag not in str(r.get("why") or ""):
                    r = dict(r, why=("%s %s" % (r.get("why") or "", tag)).strip())
                    changed = True
            out.append(r)
        if changed:
            ops.append({"op": "set", "key": key, "value": out})
    if not ops:
        return None
    return {"summary": "assumptions broken: %s" % ", ".join(sorted({b.get("id") for b in broken}))[:200],
            "reason": "the ground of these rows no longer holds; a new goal and operation set is asked",
            "escalated": True, "ops": ops}


# ---------------------------------------------------------------------------------------------- all of it
def adapt(plan, snap, offers=None, refused=None, plan_state=None, kinds=(), tree=None, broken=None, facts=None,
          since=None):
    """(patch or None, notes): what the plan needs now that the state differs from it. `kinds`: the trigger kinds
    of this update (regime_changed, key_refused, slot_idle, expectation_missed, goal_impossible, goals_met)."""
    notes, patches = [], []
    kinds = set(kinds or ())
    is_def = defeated(snap)
    if refused or offers or kinds & {"regime_changed", "key_refused", "slot_idle"}:
        why = "the game refuses %s" % ", ".join(sorted({"%s %s" % (r["domain"], r["key"]) for r in refused or []}))[:200] \
            if refused else "the plan's keys do not fit what the game offers now"
        if "regime_changed" in kinds:
            why = "the government changed; " + why
        p = replan(plan, snap, offers, refused, why, tree)
        if p:
            patches.append(p)
            notes.append(p["summary"])
    if not is_def:
        days, evidence, basis = drift(plan, snap, plan_state, since=since, detail=True)
        if days >= MIN_DRIFT:
            p = shift(plan, snap, days, "the state runs %d days behind the researched expectations (%s)"
                      % (days, "; ".join(evidence[:3])), _missed_checkpoints(plan, plan_state), basis)
            if p:
                patches.append(p)
                notes.append(p["summary"])
    if broken:
        p = mark_broken(plan, broken, snap)
        if p:
            patches.append(p)
            notes.append(p["summary"])
    if is_def or kinds & {"goals_met", "goal_impossible"}:
        p = next_goals(plan, snap, "defeated: capitulation and a new government at peace" if is_def else
                       "the plan's goals are met or impossible", is_def, facts)
        if p:
            patches.append(p)
            notes.append(p["summary"])
    if not patches:
        return None, notes
    from .patch import merge
    out = merge(patches, summary="; ".join(notes)[:300])
    out["escalated"] = True
    for p in patches:
        if p.get("war_shifts") or p.get("war_held"):
            out["war_shifts"], out["war_held"] = p.get("war_shifts") or {}, p.get("war_held") or []
        if p.get("reasons"):
            out["reasons"] = p["reasons"]
    return out, notes
