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
# the marker an advanced declaration carries in its why: the drift never pushes it back out (adapt.advance)
ADVANCED = "[advanced "
# The plan supplied to the run is the owner's approved plan (its dates and rows stay):
# the planner records its dated rows once, at its first update, in _meta.approved_rows; no automatic rule moves, shifts
# or removes them, and the gates refuse a candidate that does (gates.invariants). Rows added during the run (next goals,
# re-plan rules, stage rows) are the planner's own and adapt. CAMP39 c5cd11ea 1618/1823: the drift moved P3's exit
# "date >= 1940.5.10" to 1941.04.23 and P4 was never entered while the West war ran.
APPROVED = "approved_rows"
APPROVED_FIELDS = ("expect", "latest", "prior_source")


# ---------------------------------------------------------------------------------------------- approved rows
def _dated_lists():
    out = {k: tuple(v) for k, v in list(DATED_LISTS.items()) + list(COND_LISTS.items())}
    for k in PRIOR_LISTS:
        out.setdefault(k, ())
    return out


def approved_rows(plan, stage=False):
    """{"<list>:<id>": {field: value}}: the dated fields (the list's date fields, expect, latest, prior_source) of
    every row with an id in the plan's dated lists, and focus_deadlines:<focus>. Rows a stage wrote during the run
    (source "stage") are the planner's own and left out unless `stage`."""
    out = {}
    for key, fields in _dated_lists().items():
        rows = plan.get(key) if isinstance(plan, dict) else None
        for r in rows if isinstance(rows, list) else []:
            if isinstance(r, dict) and r.get("id") and (stage or r.get("source") != "stage"):
                out["%s:%s" % (key, r["id"])] = {f: r[f] for f in fields + APPROVED_FIELDS if f in r}
    dl = plan.get("focus_deadlines") if isinstance(plan, dict) else None
    for k, v in (dl.items() if isinstance(dl, dict) else ()):
        out["focus_deadlines:%s" % k] = {"by": v}
    # a focus window's date floor: the plan's time for that focus (dated.when_floor); never lowered or dropped while
    # the focus stays planned
    from .dated import when_floor
    fw = plan.get("focus_when") if isinstance(plan, dict) else None
    for k, v in (fw.items() if isinstance(fw, dict) else ()):
        floor = when_floor(v)
        if floor:
            out["focus_when:%s" % k] = {"floor": floor}
    return out


def approved(plan):
    """The approved rows recorded in the plan's _meta, or None (a plan the planner has not seen yet: nothing kept)."""
    m = plan.get("_meta") if isinstance(plan, dict) else None
    got = m.get(APPROVED) if isinstance(m, dict) else None
    return got if isinstance(got, dict) else None


def with_approved(plan):
    """The plan with its approved rows recorded (a copy; unchanged when already recorded)."""
    if approved(plan) is not None:
        return plan
    out = dict(plan)
    out["_meta"] = dict(plan.get("_meta") or {}, **{APPROVED: approved_rows(plan)})
    return out


def approved_changes(base, plan):
    """["<list>:<id> <field> <old> -> <new>" or "<list>:<id> removed"]: the approved rows `plan` no longer carries
    as recorded in `base` (approved()). A focus deadline may leave with its focus (the re-plan); it never moves."""
    now = approved_rows(plan, stage=True)
    planned = {k for key in ("focus_path", "focus_fallback") for k in plan.get(key) or [] if isinstance(k, str)}
    out = []
    for k in sorted(base or {}):
        if k not in now:
            # a focus the game no longer offers leaves focus_deadlines with it (replan); its date never moves. Its
            # window leaves with it only when the focus left the plan's lists: a planned focus keeps its floor
            if k.startswith("focus_deadlines:"):
                continue
            if k.startswith("focus_when:") and k.split(":", 1)[1] not in planned:
                continue
            out.append("%s removed" % k)
            continue
        was, got = base[k] or {}, now[k]
        for f in sorted(set(was) | set(got)):
            if was.get(f) != got.get(f):
                out.append("%s %s %s -> %s" % (k, f, json_short(was.get(f)), json_short(got.get(f))))
    return out


def json_short(v):
    import json
    return json.dumps(v, ensure_ascii=False, sort_keys=True)[:80]


def _kept(plan):
    """The keys of the rows no automatic rule may change (approved())."""
    return set(approved(plan) or ())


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


def replan(plan, snap, offers, refused, why, tree=None, regime=False):
    """A patch that takes the focuses the game can never start (refused, or impossible by the tree) out of the plan,
    keeping the order and windows of the rest; after a change of government (`regime`) what the game offers goes
    first. `refused`: [{"domain", "key"}] (keys.refused); `tree`: the focus tree
    {key: {"prereq", "exclusive"}} from the game files (facts.focus_tree), so the new path is one the game allows."""
    offers = offers or {}
    bad = {}
    for r in refused or []:
        bad.setdefault(r.get("domain"), set()).add(r.get("key"))
    ops = []
    done = set(snap.get("focuses_done") or []) | ({snap["focus"]} if snap.get("focus") else set())
    # focus: only a key the game can never start (refused; with the tree: not in it, or exclusive with a done focus)
    # is a misfit and leaves the path; a key that exists but is not offered yet is not one (its prerequisites or its
    # window come later), and an empty offer read is no evidence. The rest keeps its order and its focus_when and
    # focus_deadlines rows. c10b-b9f3fcdf (1936.02.08): an empty read cut the path from 59 to 10 keys and focus_when
    # from 71 to 22 rows, and GER_anschluss lost its date floor.
    path = [k for k in plan.get("focus_path") or [] if isinstance(k, str)]
    fb = [k for k in plan.get("focus_fallback") or [] if isinstance(k, str)]
    misfit = set(bad.get("focus", set()))
    if tree:
        for k in path + fb:
            row = tree.get(k)
            if k not in done and (row is None or set(row.get("exclusive") or ()) & done):
                misfit.add(k)
    misfit -= done
    left = [k for k in path if k not in done and k not in misfit]
    tail = list(left)
    offered = [k for k in offers.get("focus") or [] if k not in done]
    if regime and offered:
        # a new government (a capitulation, a coup): the plan's path was made for the old one, so what the game
        # offers now goes first, the plan's keys the tree still allows after it (1941.09.21)
        tail = _tree_order([k for k in offered if k not in left] + left, done, tree)
    elif not left:
        # nothing of the path is left: the next entries of the researched schedule the game allows now, a dated focus
        # never before its time (dated.next_entries); past them the runtime takes focus_fallback by itself
        from . import dated as dt
        tail = dt.next_entries(plan, snap, tree, misfit=misfit, lists=())
    if misfit & set(path) or tail != [k for k in path if k not in done]:
        if tail or misfit & set(path):
            ops.append({"op": "replace_tail", "key": "focus_path", "items": tail})
        for key in ("focus_deadlines", "focus_when"):
            d = plan.get(key)
            if isinstance(d, dict) and set(d) & misfit:
                ops.append({"op": "set", "key": key, "value": {k: v for k, v in d.items() if k not in misfit}})
    if set(fb) & misfit:
        ops.append({"op": "set", "key": "focus_fallback", "value": [k for k in fb if k not in misfit]})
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
    out = {"summary": "re-plan from what the game offers now (%s)" % why, "reason": why, "escalated": True,
           "ops": ops}
    if misfit or regime:
        # the focuses the game can never start leave the path (dated.order_violations lets these go); after a change
        # of government the old path is void
        out["misfits"] = sorted(misfit | (set(path) if regime else set()))
    return out


def _version(eq):
    tail = str(eq).rpartition("_")[2]
    return int(tail) if tail.isdigit() else 0


# ---------------------------------------------------------------------------------------------- dates
def _missed_checkpoints(plan, plan_state):
    unmet = ((plan_state or {}).get("strategy") or {}).get("checkpoint_unmet") or {}
    return {k for k, v in unmet.items() if v}


def drift(plan, snap, plan_state=None, window=400, since=None, detail=False, report=None):
    """(days, evidence): how many days the game runs behind the plan's researched expectations, the median lateness
    of the expectations due in the last `window` days that are not met (focus deadlines not done, checkpoints the
    executor judged unmet). 0 when on time or unknown. `since`: the first day whose expectations count: a run that
    starts from a save is not late for what fell due before it played, and a lateness one shift has answered is not
    counted again (else every update moves the same lateness once more and the dated rows never come due).
    A missed checkpoint counts late only on an atom the snapshot measures unmet (warfacts.holds False); one whose
    unmet atoms all measure None is `unmeasurable` (a row in `report`, never lateness), one the snapshot measures
    met is not late (CAMP39 18b95510: an absent army and an absent template moved the Low Countries war twice)."""
    today = snap.get("day")
    if today is None:
        return (0, [], []) if detail else (0, [])
    if since is not None:
        window = min(window, today - since)
    from .warfacts import measure, holds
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
        if isinstance(ck, dict) and ck.get("id") in missed and not _moved(ck):
            # a checkpoint a shift has moved is not counted again: its lateness was answered once (CAMP39 c5cd11ea
            # 1618: a missed `by` moved to today was missed again next update, 7 shifts, 348 days)
            d = day_of(ck.get("by"))
            if d is not None and today - window <= d < today:
                must = ck.get("must") if isinstance(ck.get("must"), list) else [ck.get("must")] if ck.get("must") else []
                verdict = {str(a): holds(a, snap) for a in must if isinstance(a, str)}
                row = {"checkpoint": ck["id"], "by": ck.get("by"), "days_late": today - d, "required": must,
                       "measured": {str(a): measure(a, snap) for a in must},
                       "unmeasurable": sorted(a for a, v in verdict.items() if v is None)}
                if not any(v is False for v in verdict.values()):
                    # nothing measured unmet: an unmeasurable checkpoint (or one met by now) is not lateness
                    if row["unmeasurable"] and report is not None:
                        report.append(dict(row, kind="checkpoint_unmeasurable", date=snap.get("date"),
                                           note="its unmet atoms cannot be measured: not counted late, moves no "
                                                "declaration"))
                    continue
                late.append((today - d, "checkpoint %s expected by %s" % (ck["id"], ck.get("by"))))
                rows.append(row)
    if not late:
        return (0, [], []) if detail else (0, [])
    late.sort()
    if detail:
        rows.sort(key=lambda r: -r["days_late"])
        return late[len(late) // 2][0], [w for _, w in late], rows
    return late[len(late) // 2][0], [w for _, w in late]


MOVED = re.compile(r"moved -?\d+ days")


def _moved(row):
    """True when a shift has moved the row (its prior_source or why carries the move)."""
    return bool(MOVED.search(str(row.get("prior_source") or "")) or MOVED.search(str(row.get("why") or "")))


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
    # a declaration moves only on lateness measured whole: a checkpoint with an atom the snapshot cannot measure (an
    # absent army or template, a value not read) is no reason to move a war (CAMP39 18b95510)
    basis = [b for b in (basis or []) if not b.get("unmeasurable")]
    kept = _kept(plan)
    ops, war_shifts, held, reasons = [], {}, [], []
    for key, fields in list(DATED_LISTS.items()) + list(COND_LISTS.items()):
        rows = plan.get(key)
        if not isinstance(rows, list):
            continue
        out, changed = [], False
        for r in rows:
            if not isinstance(r, dict) or "%s:%s" % (key, r.get("id")) in kept:
                # an approved row keeps its dates: the lateness is a reading for the planner (adapt.lateness)
                out.append(r)
                continue
            rd = days
            if key == "diplomacy" and r.get("action") in DECLARE_ACTIONS:
                rd = _war_room(r, fields, days) if basis and ADVANCED not in str(r.get("why") or "") else 0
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
                # a dated target moves when it is still ahead; one that came due unmet keeps its date, so the
                # lateness it measured lies before the answered shift and is counted once (CAMP39 c5cd11ea 1618: a
                # missed `by` moved to today was missed again at the next update, 7 shifts, 348 days)
                if d is not None and d >= today:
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
        moved = {k: (date_text(day_of(v) + days) if day_of(v) is not None and day_of(v) >= today
                     and "focus_deadlines:%s" % k not in kept else v) for k, v in dl.items()}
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


def lateness(plan, snap, plan_state=None, since=None, measured=None):
    """The planner's reading of how late the state runs against the plan (drift), or None when on time: days, the
    late expectations, and the note that the approved plan keeps its dates, so the planner answers the lateness with
    directives (forces, production, operations), never by moving the plan."""
    days, evidence, basis = measured or drift(plan, snap, plan_state, since=since, detail=True)
    if not days:
        return None
    return {"kind": "lateness", "days": days, "date": snap.get("date"), "late": evidence[:6],
            "rows": [{k: b.get(k) for k in ("checkpoint", "focus", "by", "days_late", "required")} for b in basis[:6]],
            "approved_rows_kept": len(_kept(plan)),
            "note": "the approved plan keeps its dates and rows: answer the lateness with directives, not plan moves"}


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


# ---------------------------------------------------------------------------------------------- earlier wars
def _positive_atoms(cond):
    """The string atoms a condition requires (its `all` lists and bare strings); `not` / `any` parts are left to the
    executor, which checks the whole condition when the row fires."""
    if isinstance(cond, str):
        return [cond]
    if isinstance(cond, list):
        return [a for c in cond for a in _positive_atoms(c)]
    if isinstance(cond, dict) and "all" in cond:
        return _positive_atoms(cond["all"])
    return []


def _cannot_improve(plan, snap):
    """The force's gain over the series window (analytics/series.py force.flat_growth) when it is under the plan's
    signal_rules.flat_growth: waiting adds no divisions, so it is no reason to hold a war. None otherwise."""
    from ..analytics import series
    lim = series.rules(plan)["flat_growth"]
    for row in snap.get("series_signals") or []:
        if isinstance(row, dict) and row.get("id") == "force.flat_growth" and isinstance(row.get("value"), (int, float)):
            return row["value"] if row["value"] < lim else None
    return None


def advance(plan, snap):
    """patch or None: the declarations whose date is still ahead move EARLIER, never to today: the earliest date is
    today + the operation's preparation (the planning cap over its daily gain, warfacts.preparation_lead) + the march
    (0 when the operation's divisions already stand at its front states, else planner_rules.declare_lead_days; with
    neither, no move). Conditions, all measured true (an unmeasured atom is no pass): (1) every other atom the row
    requires (focus, war goal, capitulations, controlled states); (2) every atom of the checkpoints dated up to the
    declaration (the force: unmet or unmeasured blocks it, a flat force does not excuse it); (3) the new war's
    operation has its force (warfacts.manning: the planned divisions exist in the named armies) and the army waits:
    idle at war above planner_rules.idle_share (idle alone is not enough), or at peace with the checkpoints met. The
    executor still checks the whole condition when the row fires. Each move writes a declaration_moved reason row
    (direction earlier) with the measured values. CAMP39 fbcd34ad: the Low Countries moved 05.10 -> 02.27 on idle
    share 0.526 with every controls_state atom None and fired into an empty border; CAMP39 18b95510: 78-110 of
    125-133 divisions idle at war for months and the West's date could only move later."""
    from .warfacts import holds, manning, preparation_lead, rules as wrules
    today = snap.get("day")
    rows = plan.get("diplomacy")
    if today is None or not isinstance(rows, list):
        return None
    r_ = wrules(plan)
    prep, prep_why = preparation_lead(plan, snap)
    wars = set(snap.get("wars") or [])
    idle = snap.get("idle") if isinstance(snap.get("idle"), dict) else {}
    idle_ok = bool(idle.get("at_war")) and (idle.get("share") or 0) >= r_["idle_share"]
    flat = _cannot_improve(plan, snap)
    kept = _kept(plan)
    out, changed, war_shifts, reasons = [], False, {}, []
    for r in rows:
        if not (isinstance(r, dict) and r.get("action") in DECLARE_ACTIONS and r.get("id")) or r.get("target") in wars \
                or "diplomacy:%s" % r["id"] in kept:
            out.append(r)
            continue
        atoms = _positive_atoms(r.get("when"))
        dates = [m.group(2) for a in atoms for m in [DATE_ATOM.search(a)] if m and "date" in a]
        gate = max((day_of(d) for d in dates if day_of(d) is not None), default=None)
        if gate is None or prep is None:
            out.append(r)
            continue
        man = manning(plan, snap, r.get("target"))
        # the earliest date: today + the operation's preparation + the march to its border (0 when the force already
        # stands there; else the plan's own lead key; not measurable and no key: no move)
        if man and man["manned"]:
            march, march_why = 0, "the operation's divisions stand at its border"
        elif isinstance(r_["declare_lead_days"], (int, float)):
            march, march_why = int(r_["declare_lead_days"]), "planner_rules.declare_lead_days"
        else:
            march, march_why = None, "the march is not measurable and the plan has no declare_lead_days"
        if march is None:
            out.append(r)
            continue
        to_day = today + max(prep, 0) + max(march, 0)
        if gate <= to_day:
            out.append(r)
            continue
        pre = {a: holds(a, snap) for a in atoms if not DATE_ATOM.search(a)}
        deps = [c for c in plan.get("checkpoints") or [] if isinstance(c, dict) and day_of(c.get("by")) is not None
                and day_of(c.get("by")) <= gate]
        force = {}
        for c in deps:
            must = c.get("must") if isinstance(c.get("must"), list) else [c.get("must")] if c.get("must") else []
            for a in must:
                if isinstance(a, str):
                    force["%s: %s" % (c.get("id"), a)] = holds(a, snap)
        unmet = sorted(k for k, v in force.items() if v is False)
        measured = {"earliest": date_text(to_day), "lead_days": {"preparation": prep, "preparation_why": prep_why,
                                                                     "march": march, "march_why": march_why},
                    "manning": man, "idle_share": idle.get("share"), "idle_divisions": idle.get("divisions"),
                    "divisions": idle.get("total"), "at_war": bool(wars), "idle_share_rule": r_["idle_share"],
                    "force_unmet": unmet[:8], "force_gain_flat": flat,
                    "unmeasurable": sorted(k for k, v in list(pre.items()) + list(force.items()) if v is None)[:12],
                    "prepare": pre}
        # moving a war EARLIER needs its conditions measured true: an unmeasured atom is not a pass, and a flat
        # force does not excuse an unmet one (the plan carries no row that says the war does not depend on it)
        blocked = sorted(a for a, v in pre.items() if v is not True)
        force_ok = not unmet and all(v is True for v in force.values())
        # idle share alone is no reason: the new war's border is manned and the operation's force is there
        ready_ok = bool(man and man["ready"])
        army_ok = (idle_ok or (not wars and force_ok and any(v is True for v in force.values()))) and ready_ok
        if blocked or not force_ok or not army_ok:
            out.append(r)
            continue
        new = date_text(to_day)
        old_dates = set(dates)
        r2 = copy.deepcopy(r)
        r2["when"] = _set_dates(r2.get("when"), old_dates, new)
        if day_of(r2.get("expect")) is not None and day_of(r2["expect"]) > to_day:
            r2["expect"] = new
        first = _expected(r, ("when",))
        why = ("%s %s -> %s on %s: %s]" % (ADVANCED, date_text(gate), new, snap.get("date"),
               "army idle at war %s of %s" % (idle.get("divisions"), idle.get("total")) if idle_ok
               else "force measured met at peace"))
        r2["why"] = "%s %s" % (str(r.get("why") or ""), why)
        out.append(r2)
        changed = True
        war_shifts[r["id"]] = to_day - gate
        reasons.append({"kind": "declaration_moved", "direction": "earlier", "row": r["id"], "target": r.get("target"),
                        "from": date_text(gate), "to": new, "days": to_day - gate, "researched": first,
                        "date": snap.get("date"), "measured": measured,
                        "basis": [{"checkpoint": c.get("id"), "by": c.get("by")} for c in deps][-4:]})
    if not changed:
        return None
    return {"summary": "declarations moved earlier: %s" % ", ".join("%s to %s" % (x["row"], x["to"]) for x in reasons),
            "reason": "the force the declaration waits for is there and the army waits for it", "escalated": True,
            "ops": [{"op": "set", "key": "diplomacy", "value": out}], "war_shifts": war_shifts, "war_held": [],
            "reasons": reasons}


def _set_dates(cond, old, new):
    if isinstance(cond, str):
        return DATE_ATOM.sub(lambda m: m.group(1) + new if m.group(2) in old and "date" in m.group(1) else m.group(0),
                             cond)
    if isinstance(cond, list):
        return [_set_dates(c, old, new) for c in cond]
    if isinstance(cond, dict):
        return {k: _set_dates(v, old, new) for k, v in cond.items()}
    return cond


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
          since=None, report=None):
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
        p = replan(plan, snap, offers, refused, why, tree, regime="regime_changed" in kinds or is_def)
        if p:
            patches.append(p)
            notes.append(p["summary"])
    if not is_def:
        # declarations earlier first (every update: the army_idle and enemy_capitulated triggers among them); an
        # advanced row is not pushed back out by the drift in the same update
        early = advance(plan, snap)
        if early:
            patches.append(early)
            notes.append(early["summary"])
        days, evidence, basis = drift(plan, snap, plan_state, since=since, detail=True, report=report)
        if days >= MIN_DRIFT and _kept(plan) and report is not None:
            # the approved rows keep their dates: the lateness is a reading in the date record and the packet
            report.append(lateness(plan, snap, plan_state, since, (days, evidence, basis)))
        if days >= MIN_DRIFT:
            p = shift(dict(plan, diplomacy=early["ops"][0]["value"]) if early else plan, snap, days, "the state runs %d days behind the researched expectations (%s)"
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
    out["war_shifts"], out["war_held"], out["reasons"] = {}, [], []
    misfits = sorted({k for p in patches for k in p.get("misfits") or ()})
    if misfits:
        out["misfits"] = misfits
    for p in patches:
        out["war_shifts"].update(p.get("war_shifts") or {})
        out["war_held"] += p.get("war_held") or []
        out["reasons"] += p.get("reasons") or []
    for k in ("war_shifts", "war_held", "reasons"):
        if not out[k]:
            out.pop(k)
    return out, notes
