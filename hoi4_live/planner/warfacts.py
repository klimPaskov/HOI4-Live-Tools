"""The war facts the planner and the strategist reason from, read live (hoi4_wars, hoi4_armies) and from the run's
own records; nothing assumed, no country or date in the code.

CAMP39 (v1203, 77f03a32, 15 Dec 2026): the planner wrote "finish Poland" 109 days after Poland capitulated and never
named the ~115 divisions that stood idle in the east while France held its border with 28 divisions against none of
ours (tests/fixtures/camp39_live_run/reads/1939.12.20.json). Its packets had no capitulation flag, no fronts, no own
surrender, no idle count and no operations; and an answer built on 1939.09.03 was applied about 150 game days later.

    from_wars(body, date, capitulated_on)   hoi4_wars -> compact facts (capitulated with the first date seen, surrender
                                            progress per enemy and own, fronts with own and enemy divisions, contact)
    idle(war_facts, armies)                 divisions idle at war: not in a state next to an enemy, not in an
                                            executing battle plan
    operations(plan, snap, record_rows)     the plan's operations: their phase (the runtime's operation_phase rows)
                                            and due state (due, done, not due, late) from the live facts
    view(plan, snap, record_rows)           the packet's `war` part
    premises(packet_snap, now_snap, patch)  why a model answer no longer fits the game (the stale-answer guard)
    measure(atom, snap)                     an atom's measured value where the snapshot holds it (date-push rows)
"""

import json
import re

from .state import day_of

# plan keys (planner_rules) and their meaning when a plan does not set them; each is read here and only here
RULES_KEY = "planner_rules"
DEFAULT_IDLE_SHARE = 0.5     # the owner's brief (15 Dec): "more than half the divisions idle at war"
DEFAULT_IDLE_DAYS = 14       # the campaign bed's own end rule for an idle army at war (campaign39.json end_condition)


def rules(plan):
    """The plan's planner_rules with their defaults: stale_answer_days (None: the trigger schedule's war or peace
    period, triggers.SCHEDULE), idle_share, idle_days."""
    r = (plan or {}).get(RULES_KEY) or {}
    out = {"stale_answer_days": r.get("stale_answer_days"),
           "idle_share": r.get("idle_share", DEFAULT_IDLE_SHARE),
           "idle_days": r.get("idle_days", DEFAULT_IDLE_DAYS),
           # adapt.advance: the game days ahead of today an advanced declaration is dated (unset: today; the
           # executor still checks every other atom of its condition when it fires)
           # (unset: computed, preparation_lead + march; a number is the march lead when the armies are not yet at the
           # border and the march cannot be measured)
           "declare_lead_days": r.get("declare_lead_days")}
    return out


_DEFINES = {}


def define(name, snap=None):
    """A game define's number: the snapshot's own `defines`, else common/defines/*.lua of the game folder
    (facts.game_dir; the last file that sets it wins), else None. Nothing is assumed."""
    v = ((snap or {}).get("defines") or {}).get(name)
    if isinstance(v, (int, float)):
        return float(v)
    if name not in _DEFINES:
        out = None
        try:
            import glob
            import os
            from .facts import game_dir
            root = game_dir()
            for f in sorted(glob.glob(os.path.join(root, "common", "defines", "*.lua"))) if root else []:
                with open(f, encoding="utf-8", errors="replace") as fh:
                    text = re.sub(r"--[^\n]*", "", fh.read())
                for m in re.finditer(r"(?<![A-Za-z0-9_])%s\s*=\s*(-?[0-9]*\.?[0-9]+)" % re.escape(name), text):
                    out = float(m.group(1))
        except (OSError, ImportError):
            out = None
        _DEFINES[name] = out
    return _DEFINES[name]


def preparation_lead(plan, snap):
    """(days, why): the days the planning bonus of the attacking armies takes to fill before a declared war, the cap
    over its gain a day (plan units.planning_cap else define PLANNING_MAX; define PLANNING_GAIN). (None, why) when a
    number is not readable."""
    cap = ((plan or {}).get("units") or {}).get("planning_cap")
    cap = float(cap) if isinstance(cap, (int, float)) else define("PLANNING_MAX", snap)
    gain = define("PLANNING_GAIN", snap)
    if not cap or not gain or gain <= 0:
        return None, "PLANNING_MAX / PLANNING_GAIN not readable"
    return int(-(-cap // gain)), "planning cap %g over %g a day" % (cap, gain)


def operation_for(plan, target):
    """The plan's operation that fights `target` (its enemies, else its execute atom)."""
    for o in (plan or {}).get("operations") or []:
        if isinstance(o, dict) and (target in (o.get("enemies") or [])
                                    or ("at_war_with:%s" % target) in json.dumps(o.get("execute_on") or "")):
            return o
    return None


def manning(plan, snap, target):
    """What the target's operation needs against what stands: {operation, need, have, border, at_border, armies,
    ready, manned} from the operation's formations (the divisions its armies are planned with), the armies the packet
    reads and the own states of the operation's front. `ready`: the named armies exist with the divisions planned;
    `manned`: that many divisions stand in the front's own states now. None when the plan has no such operation,
    no front states or the snapshot no armies."""
    op = operation_for(plan, target)
    armies = snap.get("armies") if isinstance(snap.get("armies"), dict) else None
    if not op or not armies:
        return None
    fronts = op.get("front")
    fronts = fronts if isinstance(fronts, list) else [fronts] if isinstance(fronts, dict) else []
    border = sorted({s for f in fronts if isinstance(f, dict) for s in f.get("own_states") or [] if isinstance(s, int)})
    need = have = at_border = 0
    named = []
    for f in op.get("formations") or []:
        if not isinstance(f, dict) or not f.get("army"):
            continue
        d = f.get("divisions")
        planned = sum(v for v in d.values() if isinstance(v, int)) if isinstance(d, dict) else d if isinstance(d, int) else 0
        a = armies.get(f["army"]) or {}
        need += planned
        have += min(planned, a.get("divisions") or 0)
        where = a.get("states") if isinstance(a.get("states"), dict) else {}
        at_border += sum(c for s, c in where.items() if isinstance(c, int) and _int(s) in border)
        named.append(f["army"])
    if not need or not border:
        return None
    return {"operation": op.get("id"), "need": need, "have": have, "border": border, "at_border": min(at_border, need),
            "armies": sorted(set(named)), "ready": have >= need, "manned": at_border >= need}


def _tag(v):
    if isinstance(v, dict):
        return v.get("tag")
    return v if isinstance(v, str) else None


def from_wars(body, date=None, capitulated_on=None):
    """Compact facts of one hoi4_wars body; None when the body has no war part. `capitulated_on` ({tag: date}) is
    the caller's memory of the first date each enemy was seen capitulated: kept and filled here."""
    if not isinstance(body, dict):
        return None
    wo = body.get("wars")
    if not isinstance(wo, dict):
        return None
    seen = capitulated_on if capitulated_on is not None else {}
    enemies = {}
    for w in wo.get("wars") or []:
        if not isinstance(w, dict):
            continue
        tag = _tag(w.get("enemy"))
        if not tag:
            continue
        land = w.get("enemy_land") or {}
        enemies[tag] = {"capitulated": w.get("enemy_capitulated"),
                        "surrender": w.get("enemy_surrender_progress"),
                        "surrender_limit": w.get("enemy_surrender_progress_limit"),
                        "land_front": w.get("land_front"),
                        "states_controlled": land.get("states_controlled") if isinstance(land, dict) else None}
    cap = {t for t in wo.get("capitulated") or [] if isinstance(t, str)}
    cap |= {t for t, e in enemies.items() if e.get("capitulated")}
    for t in sorted(cap):
        if t not in seen and date:
            seen[t] = date
        enemies.setdefault(t, {})["capitulated"] = True
    for t, e in enemies.items():
        if t in seen:
            e["capitulated_on"] = seen[t]
    fronts = []
    contact = set()
    for b in body.get("borders") or []:
        if not isinstance(b, dict) or not b.get("hostile"):
            continue
        tag = b.get("neighbour_tag")
        if tag in cap:
            continue
        est = b.get("neighbour_army_estimate") or {}
        fronts.append({"enemy": tag, "own_divisions": b.get("own_divisions_in_border_states"),
                       "enemy_divisions": b.get("neighbour_divisions_in_border_states"),
                       "enemy_army_estimate": est.get("ledger_text") if isinstance(est, dict) else None,
                       "own_border_states": b.get("own_border_states"),
                       "uncovered_states": len(b.get("uncovered_own_border_states") or [])})
        contact.update(s for s in b.get("own_border_states") or [] if isinstance(s, int))
    for s in body.get("threatened_own_states") or []:
        if isinstance(s, dict) and isinstance(s.get("state_id"), int) and not set(s.get("hostile_tags") or []) <= cap:
            contact.add(s["state_id"])
    for s in body.get("enemy_held_adjacent_states") or []:
        if isinstance(s, dict) and s.get("controller") not in cap:
            contact.update(x for x in s.get("adjacent_own_states") or [] if isinstance(x, int))
    active = sorted(t for t in (wo.get("enemies") or enemies) if t not in cap)
    return {"date": date, "at_war": bool(wo.get("at_war")), "enemies": enemies, "capitulated": sorted(cap),
            "active_enemies": active,
            "land_fronts": sorted(t for t, e in enemies.items() if e.get("land_front") and t not in cap),
            "own_surrender": wo.get("own_surrender_progress"),
            "own_surrender_limit": wo.get("own_surrender_progress_limit"),
            "fronts": fronts, "contact_states": sorted(contact)}


def idle(war_facts, armies):
    """{divisions, total, share, at_war, armies, basis} or None without both reads. A division counts idle when its
    army executes no battle plan and the state it stands in touches no active enemy (a hostile border state, a
    threatened own state, a state next to enemy-held land)."""
    if not war_facts or not armies:
        return None
    contact = set(war_facts.get("contact_states") or [])
    total = idle_n = 0
    rows = []
    for name, a in sorted(armies.items()):
        n = a.get("divisions") or 0
        if not isinstance(n, int):
            continue
        total += n
        if a.get("executing"):
            continue
        where = a.get("states")
        if isinstance(where, dict):
            here = sum(c for s, c in where.items() if isinstance(c, int) and _int(s) not in contact)
        elif isinstance(where, list):
            here = 0 if any(_int(s) in contact for s in where) else n
        else:
            continue
        here = min(here, n)
        if here:
            idle_n += here
            rows.append({"army": name, "idle": here, "of": n})
    at_war = bool(war_facts.get("at_war") and war_facts.get("active_enemies"))
    rows.sort(key=lambda r: -r["idle"])
    return {"divisions": idle_n if at_war else 0, "total": total,
            "share": round(idle_n / total, 3) if total and at_war else 0.0, "at_war": at_war, "armies": rows[:8],
            "basis": "hoi4_armies states per army vs hoi4_wars contact states (hostile borders, threatened, next to "
                     "enemy-held land); an army executing a battle plan is not idle"}


def _int(v):
    try:
        return int(v)
    except (TypeError, ValueError):
        return None


def phases(record_rows):
    """{operation: {phase, from, date, reason}}: the last operation_phase row of each operation."""
    out = {}
    for r in record_rows or []:
        if isinstance(r, dict) and r.get("kind") == "operation_phase" and r.get("operation"):
            keep = out.get(r["operation"], {}).get("waiting")
            out[r["operation"]] = {k: r.get(k) for k in ("chosen", "from", "date", "day", "reason") if r.get(k)}
            if keep:
                out[r["operation"]]["waiting"] = keep
        elif isinstance(r, dict) and r.get("kind") == "operation_waiting" and r.get("operation"):
            # the executor's ownership row: free (its execute condition does not hold: it owns nothing) or own
            out.setdefault(r["operation"], {})["waiting"] = {k: r.get(k) for k in ("chosen", "reason", "hour", "value")
                                                            if r.get(k) is not None}
    return out


class PhaseReader:
    """The operation_phase rows of the decision record, read on from where the last read stopped (a live record grows
    to hundreds of MB; a phase row from the war's first day must still count)."""

    def __init__(self):
        self.path, self.offset, self.rows = None, 0, {}

    def read(self, path):
        if path != self.path:
            self.path, self.offset, self.rows = path, 0, {}
        try:
            with open(path, "rb") as f:
                f.seek(self.offset)
                data = f.read()
        except OSError:
            return list(self.rows.values())
        end = data.rfind(b"\n")
        if end < 0:
            return list(self.rows.values())
        self.offset += end + 1
        for line in data[:end].split(b"\n"):
            if b'"operation_phase"' not in line and b'"operation_waiting"' not in line:
                continue
            try:
                r = json.loads(line)
            except ValueError:
                continue
            if isinstance(r, dict) and r.get("kind") in ("operation_phase", "operation_waiting") and r.get("operation"):
                self.rows[(r["kind"], r["operation"])] = r
        return list(self.rows.values())


def operations(plan, snap, record_rows=None):
    """The plan's operations with their runtime phase and their due state from the live facts: done (every enemy
    capitulated), due (at war with one of its enemies), late (not due and past its latest), not_due."""
    ph = phases(record_rows)
    cap = set(snap.get("capitulated") or [])
    wars = set(snap.get("wars") or []) | set(((snap.get("war_facts") or {}).get("active_enemies")) or [])
    today = snap.get("day")
    out = []
    for o in (plan or {}).get("operations") or []:
        if not isinstance(o, dict) or not o.get("id"):
            continue
        enemies = [t for t in o.get("enemies") or [] if isinstance(t, str)]
        if enemies and set(enemies) <= cap:
            due = "done"
        elif set(enemies) & (wars - cap):
            due = "due"
        else:
            latest = day_of(o.get("latest"))
            due = "late" if latest is not None and today is not None and today > latest else "not_due"
        row = {"id": o["id"], "enemies": enemies, "due": due,
               "capitulated": sorted(set(enemies) & cap) or None}
        # THE OPERATION'S TRUE STATE (AU9 F4: the packet said op_france was due while its execute condition,
        # at_war_with:HOL, could no longer hold after HOL capitulated and the op owned nothing for 153 days): its
        # execute condition, whether it holds now (each at_war_with atom against the wars read, None unknown), and
        # the executor's ownership row (free / own, why, its armies)
        ex = o.get("execute_on")
        if ex is not None:
            row["execute_on"] = ex
            row["execute_holds"] = _war_atoms_hold(ex, wars - cap)
        p = ph.get(o["id"])
        if p:
            row["phase"] = p.get("chosen")
            row["phase_since"] = p.get("date") or p.get("day")
            w = p.get("waiting")
            if w:
                row["owner"] = w.get("chosen")
                if w.get("chosen") == "free":
                    row["due"] = "free"
                    row["why_not_executing"] = w.get("reason")
                    row["armies_released"] = w.get("value")
        if due == "due" and row.get("execute_holds") is False:
            row["due"] = "free" if row.get("due") == "free" else "blocked"
            row.setdefault("why_not_executing", "its execute condition %s cannot hold: %s" % (
                json.dumps(ex), "capitulated %s" % ", ".join(sorted(set(_war_tags(ex)) & cap))
                if set(_war_tags(ex)) & cap else "not at war with the country it names"))
        out.append({k: v for k, v in row.items() if v is not None})
    return out


def _war_tags(cond):
    return re.findall(r"at_war_with:([A-Z][A-Z0-9]{2})", json.dumps(cond))


def _war_atoms_hold(cond, wars):
    """True / False for a condition made of at_war_with atoms (all / any / not), None when it has other atoms."""
    if isinstance(cond, str):
        m = re.match(r"^\s*at_war_with:([A-Z][A-Z0-9]{2})\s*$", cond)
        return (m.group(1) in wars) if m else None
    if isinstance(cond, dict):
        if "not" in cond:
            v = _war_atoms_hold(cond["not"], wars)
            return None if v is None else not v
        for k, f in (("all", all), ("any", any)):
            if isinstance(cond.get(k), list):
                vals = [_war_atoms_hold(x, wars) for x in cond[k]]
                if None in vals:
                    return None
                return f(vals)
    return None


def view(plan, snap, record_rows=None):
    """The packet's `war` part: what is true of the war now, read, never inferred."""
    wf = snap.get("war_facts")
    if not wf:
        return None
    out = {"read": wf.get("date"), "at_war": wf.get("at_war"),
           "active_enemies": wf.get("active_enemies"),
           "capitulated": [{"tag": t, "since": (wf["enemies"].get(t) or {}).get("capitulated_on")}
                           for t in wf.get("capitulated") or []],
           "enemy_surrender": {t: e.get("surrender") for t, e in wf["enemies"].items()
                               if e.get("land_front") and not e.get("capitulated")},
           "own_surrender": wf.get("own_surrender"), "own_surrender_limit": wf.get("own_surrender_limit"),
           "fronts": wf.get("fronts"), "idle": snap.get("idle"),
           "operations": operations(plan, snap, record_rows)}
    return {k: v for k, v in out.items() if v not in (None, [], {})}


# ---------------------------------------------------------------- stale answers
TAG = re.compile(r"\b[A-Z][A-Z0-9]{2}\b")


def premises(packet_snap, now_snap, patch, max_days=None):
    """Reasons a model answer built on `packet_snap` no longer fits `now_snap` ([] when it still fits):
    an enemy the answer names capitulated since; a war began or ended since; the game ran more than `max_days`
    game days between the packet and now."""
    if not isinstance(now_snap, dict) or now_snap is packet_snap:
        return []
    why = []
    text = json.dumps(patch or {}, ensure_ascii=False)
    named = set(TAG.findall(text))
    newly = set(now_snap.get("capitulated") or []) - set(packet_snap.get("capitulated") or [])
    hit = sorted(newly & named)
    if hit:
        why.append({"premise": "enemy_capitulated", "tags": hit,
                    "why": "the answer gives orders about %s, capitulated since the packet" % ", ".join(hit)})
    before = set(packet_snap.get("wars") or [])
    after = set(now_snap.get("wars") or [])
    # a war counts when the answer names its enemy or it has a land front (a dominion joining far away does not)
    fronts = set(((now_snap.get("war_facts") or {}).get("land_fronts")) or []) | \
        set(((packet_snap.get("war_facts") or {}).get("land_fronts")) or [])
    changed = (before ^ after) & (named | fronts)
    if packet_snap.get("wars_known") and now_snap.get("wars_known") and changed:
        why.append({"premise": "war_changed", "began": sorted(changed & (after - before)),
                    "ended": sorted(changed & (before - after)),
                    "why": "a war the answer depends on began or ended since the packet: %s" % ", ".join(sorted(changed))})
    d0, d1 = packet_snap.get("day"), now_snap.get("day")
    if max_days is not None and isinstance(d0, int) and isinstance(d1, int) and d1 - d0 > max_days:
        why.append({"premise": "too_old", "days": d1 - d0, "max_days": max_days,
                    "why": "the game ran %d days since the packet (the plan allows %d)" % (d1 - d0, max_days)})
    return why


# ---------------------------------------------------------------- measured values for reason rows
def measure(atom, snap):
    """The measured value of a plan predicate atom where the planner's snapshot holds it, else None."""
    a = str(atom)
    m = re.match(r"\s*(\w+):([^<>=!]+?)\s*(?:(>=|<=|>|<|==)\s*(\S+))?\s*$", a)
    if not m:
        m2 = re.match(r"\s*(pp)\s*(>=|<=|>|<)\s*(\S+)", a)
        return snap.get("pp") if m2 else None
    kind, arg = m.group(1), m.group(2).strip()
    if kind == "factories" and arg == snap.get("player"):
        return snap.get("factories_total")
    if kind == "tech_researched":
        return arg in set(snap.get("research_done") or [])
    if kind == "focus_completed":
        return arg in set(snap.get("focuses_done") or [])
    if kind in ("capitulated", "won"):
        return arg in set(snap.get("capitulated") or [])
    if kind == "at_war_with":
        return arg in set(snap.get("wars") or [])
    if kind == "controls_state":
        ctl = (snap.get("controllers") or {}).get(arg)
        return None if ctl is None or not snap.get("player") else ctl == snap.get("player")
    if kind == "equipment_fill":
        f = ((snap.get("armies") or {}).get(arg) or {}).get("fill")
        return f
    if kind == "divisions" and arg == "total":
        return sum(a.get("divisions") or 0 for a in (snap.get("armies") or {}).values())
    return None


# the atom kinds measure() reads from a snapshot (the plan-cut lint reports a checkpoint atom of any other kind)
MEASURED_KINDS = ("factories", "tech_researched", "focus_completed", "capitulated", "won", "at_war_with",
                  "controls_state", "equipment_fill", "divisions")


def measurable(atom):
    """False when the planner can never measure the atom (a kind or a form measure() has no reader for, e.g.
    divisions:<template>): a checkpoint of it moves nothing and reports checkpoint_unmeasurable."""
    a = str(atom)
    if re.match(r"\s*pp\s*(>=|<=|>|<)", a):
        return True
    m = re.match(r"\s*(\w+):([^<>=!]+?)\s*(?:(>=|<=|>|<|==)\s*\S+)?\s*$", a)
    if not m or m.group(1) not in MEASURED_KINDS:
        return False
    return m.group(1) != "divisions" or m.group(2).strip() == "total"


def holds(atom, snap):
    """True / False when the planner's snapshot decides a plan predicate atom, None when it cannot be measured (an
    army or a template the save does not have, a value not read). CAMP39 18b95510: two checkpoints whose atoms
    measured None (an absent army, an absent template) pushed the Low Countries war past the end of the game."""
    v = measure(atom, snap)
    if v is None:
        return None
    if isinstance(v, bool):
        return v
    m = re.search(r"(>=|<=|>|<|==)\s*(-?[0-9.]+)\s*$", str(atom))
    if not m:
        return bool(v)
    try:
        x, lim = float(v), float(m.group(2))
    except (TypeError, ValueError):
        return None
    return {">=": x >= lim, "<=": x <= lim, ">": x > lim, "<": x < lim, "==": x == lim}[m.group(1)]
