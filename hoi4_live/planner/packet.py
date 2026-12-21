"""The update packet: the compact state, the menus with their numbers, the ledger tail and the plan's strategy,
and the prompt a planning model (or the user's agent) answers with a patch.
"""

import json
import re
import os

from . import horizon as hz
from .patch import OPS
from .state import date_text, day_of

PROMPT = """You update a running Hearts of Iron IV campaign plan. The game keeps running; the executor follows
the plan in force until your patch is applied. Answer quickly.

Read the packet (JSON; its path is the last line of this text). It holds the triggers, the game state now, the queues' horizons, a menu per domain with
the calculators' numbers and a default pick, the ledger of what was tried and failed, and the plan's strategy.

Write the answer file (its path is the last line of this text): one JSON object, the patch:
  {{"summary": "<one line>", "reason": "<why>", "escalated": {escalated}, "ops": [...]}}
Operations: {ops}. Every op has "op" and "key" (the plan key, dotted for a sub-key) and exactly the field shown:
  {{"op": "extend", "key": "research_path", "items": [{{"year": 1939, "techs": ["<tech>"], "why": "<why>"}}]}}
  {{"op": "replace_tail", "key": "focus_path", "items": ["<focus id>", "<focus id>"]}}
  {{"op": "set", "key": "politics_auto.order", "value": [<the whole new value>]}}
  {{"op": "add", "key": "production", "item": {{"equipment": "<equipment>", "factories": 2}}}}
  {{"op": "remove", "key": "production", "id": "<the id of a not-done item>"}}
extend and replace_tail take "items" (a list); add takes "item" (one object; leave out "id", it is given one);
set takes "value"; remove takes "id". Keys you may change: the detail keys of the menus (research_path,
focus_path, politics_auto.order, production, production_priority, construction,
construction_fallback_any_own_state, vp_targets, training_rules, stockpile_targets, war.<number keys>).{strategy}

Rules:
* choose from the menus; every number you write comes from a menu or the state, never from memory;
* fix what the triggers name first; keep the default pick unless you can say why another option is better;
* "war" is the war as read now: an enemy listed capitulated is beaten (never plan to finish it), "idle" counts the
  divisions at war standing next to no enemy and in no executing plan, "fronts" the own and enemy divisions per
  hostile neighbour, "operations" each plan operation's phase and due state; own_surrender near its limit loses
  the war;
* "feedback" is what became of your directives, by cause (applied, refused and why, overruled with the runtime's
  numbers, no reader), and what changed in the game since; "ages" is how old each part is: decide what still
  matters when your answer lands days later, the runtime acts at once on breakthroughs, pockets, a border giving
  way and idle divisions beside an enemy; "fronts" fields read UNKNOWN only where no row was read;
* never list again what the state shows done; keep the ids of items you do not change;
* never re-propose what the ledger shows failed or refused: its "why" holds the validator's error lines; answer
  them or choose another way;
* political power idle above the cap and unplanned decisions ("politics") are information, not an order: spend it
  when an entry's value is worth its cost, by the value notes in the entries' why, each with its cost; a decision
  is planned as {{"op": "add", "key": "decision_rules", "item": {{"decision": "<name>", "max": 1, "when": "<a
  condition the state can meet>", "why": "<value against its cost>"}}}};
* every production, politics, design, doctrine, template or research entry you add names its source in its why:
  a playbook row [P file#row], a decision row [D row], a research row [R report row], a guide [G guide section],
  or [NONE: <the reason, e.g. the menu's numbers>];
* no other output file. If nothing should change, write {{"summary": "no change", "ops": []}}.
"""
STRATEGY_ALLOWED = """
This update is ESCALATED: you may also change goal-level keys (phases, checkpoints, war.axes, war.enemies,
horizons, contingencies, goals, operations) when the triggers show the strategy no longer fits; say why in
`reason`."""


def strategy_view(plan, snap):
    day = snap.get("day")
    checkpoints = [c for c in plan.get("checkpoints") or [] if isinstance(c, dict)]
    upcoming = [{"id": c.get("id"), "by": c.get("by"), "must": c.get("must")} for c in checkpoints
                if day is None or (day_of(c.get("by")) or 0) >= day][:3]
    return {"goal": (plan.get("goal") or {}).get("summary"), "deadline": (plan.get("goal") or {}).get("deadline"),
            "phase": snap.get("phase"), "phases": [p.get("id") for p in plan.get("phases") or [] if isinstance(p, dict)],
            "next_checkpoints": upcoming, "horizons": plan.get("horizons"),
            "war": {k: (plan.get("war") or {}).get(k) for k in ("enemies", "axes", "supply_floor")}}


def tails(plan):
    techs = hz.planned_techs(plan)
    auto = plan.get("politics_auto") if isinstance(plan.get("politics_auto"), dict) else {}
    return {"research_planned_tail": techs[-12:], "focus_path": plan.get("focus_path"),
            "focus_fallback": plan.get("focus_fallback"), "politics_auto.order": auto.get("order"),
            "production": [{k: e.get(k) for k in ("id", "equipment", "factories", "remove")}
                           for e in plan.get("production") or [] if isinstance(e, dict)],
            "production_priority": plan.get("production_priority"),
            "construction": [{k: e.get(k) for k in ("building", "states", "count")}
                             for e in plan.get("construction") or [] if isinstance(e, dict)]}


def state_view(snap):
    keep = ("date", "player", "wars", "pp", "pp_gain", "civ_idle", "slots", "researching", "focus", "phase",
            "shortages", "fill_low", "armies", "lines")
    out = {k: snap.get(k) for k in keep}
    out["focuses_done"] = len(snap.get("focuses_done") or [])
    out["research_done_recent"] = (snap.get("research_done") or [])[-10:]
    return out


def decision_rows(names, game_dir):
    """[{decision, cost, effect}] of the named decisions from common/decisions (cost and complete_effect, else
    remove_effect (a timed decision), as the game files write them, the effect cut to 400 characters); a name not found keeps cost and effect None."""
    import glob
    import re
    want = {n: {"decision": n, "cost": None, "effect": None} for n in names or []}
    if game_dir and want:
        for f in sorted(glob.glob(os.path.join(game_dir, "common", "decisions", "*.txt"))):
            try:
                with open(f, encoding="utf-8-sig", errors="replace") as fh:
                    text = re.sub(r"#[^\n]*", "", fh.read())
            except OSError:
                continue
            for n, row in want.items():
                if row["cost"] is not None or row["effect"] is not None:
                    continue
                m = re.search(r"(?m)^\s*%s\s*=\s*\{" % re.escape(n), text)
                if not m:
                    continue
                depth, i = 1, m.end()
                while depth and i < len(text):
                    depth += {"{": 1, "}": -1}.get(text[i], 0)
                    i += 1
                body = text[m.end():i - 1]
                c = re.search(r"(?m)^\s*cost\s*=\s*([^\s{}]+)", body)
                row["cost"] = c.group(1) if c else None
                e = re.search(r"complete_effect\s*=\s*\{", body) or re.search(r"remove_effect\s*=\s*\{", body)
                if e:
                    d2, j = 1, e.end()
                    while d2 and j < len(body):
                        d2 += {"{": 1, "}": -1}.get(body[j], 0)
                        j += 1
                    row["effect"] = " ".join(body[e.end():j - 1].split())[:400]
    return list(want.values())


def politics_view(plan, snap, game_dir=None):
    """What political power can buy and why nothing is bought: the pool, the gain, the cap, the executor's report
    (offers, each seat's line, the picks not held with their failing condition), the seats that hold nothing, and
    the plan's priced entries not held with their `when`, cost and value note (the why cites the evaluator's rank:
    evaluators/focus.py pp_sinks). Stream 11 Dec, update 89: 653 PP over a cap of 400 and an empty menu."""
    auto = plan.get("politics_auto") if isinstance(plan.get("politics_auto"), dict) else {}
    rep = snap.get("politics_report") or {}
    pool = snap.get("pp")
    cap = auto.get("cap")
    lines = [str(x) for x in rep.get("order") or []]
    picks = [str(x) for x in rep.get("picks") or []]
    waiting = {x.split(" ", 1)[0] for x in lines if " waits" in x}
    not_held = []
    for e in plan.get("politics") or []:
        if isinstance(e, dict) and any(str(e.get("idea")) in x and "not held" in x for x in picks):
            not_held.append({k: e.get(k) for k in ("id", "idea", "category", "slot", "cost", "when")})
            not_held[-1]["why"] = str(e.get("why") or "")[:240]
    for e in auto.get("order") or []:
        if isinstance(e, dict) and "%s:%s" % (e.get("category"), e.get("slot")) in waiting:
            not_held.append({"id": "politics_auto.order %s:%s" % (e.get("category"), e.get("slot")),
                             "ideas": e.get("ideas"), "cost": e.get("cost"), "when": e.get("when"),
                             "why": str(e.get("why") or "")[:240]})
    return {"pool": pool, "gain": snap.get("pp_gain"), "cap": cap, "threshold": auto.get("threshold"),
            "over_cap": isinstance(pool, (int, float)) and isinstance(cap, (int, float)) and pool > cap,
            "offers": rep.get("offers"), "seats": lines[:20], "held": picks,
            "empty_seats": [x for x in lines if "holds nothing" in x], "not_held": not_held,
            "decisions_unplanned": decision_rows(snap.get("decisions_unplanned"), game_dir)}


def build(plan, snap, h, triggers, menus, ledger, escalated, game_dir=None):
    out = _build(plan, snap, h, triggers, menus, ledger, escalated)
    view = politics_view(plan, snap, game_dir)
    if view["over_cap"] or view["decisions_unplanned"] or any(t.get("domain") == "politics" or "politics" in str(t.get("id")) for t in triggers):
        out["politics"] = view
    return out


def _build(plan, snap, h, triggers, menus, ledger, escalated):
    return {
        "date": snap.get("date") or (date_text(snap["day"]) if snap.get("day") is not None else None),
        "escalated": escalated,
        "triggers": [{k: t.get(k) for k in ("id", "kind", "class", "why")} for t in triggers],
        "state": state_view(snap),
        "horizons": {d: {"days": v.get("days"), "low": v.get("low"), "why": v.get("why")} for d, v in h.items()},
        "menus": {d: {k: m.get(k) for k in ("need", "options", "default", "progress") if m.get(k) is not None}
                  for d, m in menus.items()},
        "ledger": ledger.tail(15) if ledger else [],
        "strategy": strategy_view(plan, snap),
        "plan_now": tails(plan),
    }


NEW_GOALS = """

This update is a NEW-GOALS request (packet "request"): the plan's ground changed ({why}). Do not patch dates:
answer with a new goal and operation set for the country as it is now, from what the game offers (packet
"offers", "state"): `goals` rows ({{"id", "aim", "done": "<condition>", "by": "<date>", "assumes": ["<condition
the goal rests on>"], "why"}}) and the operations, phases and checkpoints that reach them, each with the
assumptions it rests on. The computed default is in force until your answer is applied; by {deadline} it stands."""


def prompt(packet_path, answer_path, escalated, request=None):
    text = PROMPT.format(packet=packet_path, answer=answer_path, escalated=json.dumps(bool(escalated)),
                         ops="|".join(OPS), strategy=STRATEGY_ALLOWED if escalated else "")
    from .strategic import PROMPT as STRATEGIC
    text += STRATEGIC
    tail = "\nPacket: `%s`\nAnswer file: `%s`\n" % (packet_path, answer_path)
    if request and request.get("type") == "new_goals":
        text += NEW_GOALS.format(why=request.get("why", "")[:300], deadline=request.get("deadline_date") or
                                 "the deadline")
    # the paths change every update: last, so the text before them is the same every time (a prompt cache holds it)
    return text + tail


# ------------------------------------------------------------------------------------------ delta and the picture
# A rehearsal record: 177 planner updates, each packet 40-51 KB, about 31 KB of it (the whole plan, the menus, the
# principles, the politics view) sent unchanged every time. Each model call is a fresh process, so nothing can be
# left out: an unchanged large part is sent as a compact standing summary (ids kept, so an op can still name them),
# a changed part whole, the new ledger rows only, and the stable parts first so a prompt cache can hold them.
STABLE_FIRST = ("principles", "strategy", "strategic")
SUMMARIZED = ("plan_now", "menus", "politics", "principles", "strategy", "knowledge", "offers")


def _short(v, n=160):
    if isinstance(v, dict):
        idv = v.get("id") or v.get("name") or v.get("equipment") or v.get("decision")
        rest = [str(v.get(k)) for k in ("equipment", "factories", "count", "default", "need", "state") if
                v.get(k) is not None and v.get(k) != idv][:2]
        return ":".join([str(idv)] + rest)[:n] if idv is not None else json.dumps(v, ensure_ascii=False)[:n]
    return v if isinstance(v, (int, float, bool)) or v is None else str(v)[:n]


def summarize(v, items=24):
    """A compact standing summary of a packet part: lists as short id strings (first `items`, then the count),
    dicts key by key one level down, text cut."""
    if isinstance(v, list):
        out = [_short(x) for x in v[:items]]
        return out + (["... %d in all" % len(v)] if len(v) > items else [])
    if isinstance(v, dict):
        return {k: (summarize(x, 8) if isinstance(x, (list, dict)) else _short(x)) for k, x in v.items()}
    return _short(v, 400)


# what the model needs to answer a timed-out trigger whatever the trim: what happened, the war and the state now
TRIM_KEEP = ("date", "escalated", "triggers", "request", "war", "state", "military", "fronts", "feedback", "ages")


def trim(packet, level):
    """The packet a retry after a timeout reads: from level 1 every part but TRIM_KEEP as its summary (ids kept; the
    full packet is in packet.full.json), from level 2 the kept parts' lists cut to their first rows too."""
    out = {}
    for k, v in packet.items():
        if k in TRIM_KEEP or k == "unchanged":
            out[k] = v if level < 2 or k in ("date", "escalated", "triggers", "request") else summarize(v, items=8)
        else:
            out[k] = summarize(v, items=12)
    out["trimmed"] = {"level": level, "note": "a retry after a timed-out call: parts summarized, ids kept"}
    return out


def tokens(packet):
    """The packet's size in tokens, as characters over four (what the journal records for a call)."""
    return len(json.dumps(packet, ensure_ascii=False)) // 4


def compact(packet, previous):
    """The packet the model reads: stable parts first; a large part unchanged since `previous` (the last packet a
    model answered) as its summary, listed in "unchanged"; plan_now sub-key by sub-key; the ledger's new rows."""
    prev = previous if isinstance(previous, dict) else {}
    out, unchanged = {}, []
    keys = [k for k in STABLE_FIRST if k in packet] + [k for k in packet if k not in STABLE_FIRST]
    for k in keys:
        v = packet[k]
        if k == "plan_now" and isinstance(v, dict) and isinstance(prev.get(k), dict):
            part = {}
            for sk, sv in v.items():
                if prev[k].get(sk) == sv:
                    part[sk] = summarize(sv)
                    unchanged.append("plan_now.%s" % sk)
                else:
                    part[sk] = sv
            out[k] = part
        elif k == "ledger" and isinstance(v, list) and isinstance(prev.get(k), list):
            seen = {json.dumps(x, sort_keys=True) for x in prev[k]}
            new = [x for x in v if json.dumps(x, sort_keys=True) not in seen]
            out[k] = new
            if len(new) < len(v):
                unchanged.append("ledger (%d rows already shown)" % (len(v) - len(new)))
        elif k in SUMMARIZED and k in prev and prev[k] == v:
            out[k] = summarize(v)
            unchanged.append(k)
        else:
            out[k] = v
    if unchanged:
        out["unchanged"] = {"since": prev.get("date"), "parts": unchanged,
                            "note": "summarized: unchanged since the last packet answered; ids are kept"}
    return out


MILITARY_SNAP = ("wars", "fronts", "operations", "invasions", "losses", "loss_ratio", "casualty_ratio",
                 "enemy_surrender", "surrender", "odds", "planning", "armies", "enemies", "enemy", "threats",
                 "enemies_by_sea", "theatres")
ECONOMY_SNAP = ("factories", "civ", "mil", "dockyards", "civ_idle", "mil_idle", "construction_queue", "construction",
                "deficits", "shortages", "stockpile", "fuel", "resources", "research_slots", "researching", "slots")
MILITARY_ROWS = ("shape", "operation", "invasion", "invasion_assess", "odds", "overrule", "overruled", "stall",
                 "encirclement", "front")


def record_path(run_dir):
    """The runtime's decision record: RUN/decision_record.jsonl in a live run, RUN/full/ in a kept bed copy."""
    for p in (os.path.join(run_dir, "decision_record.jsonl"), os.path.join(run_dir, "full", "decision_record.jsonl")):
        if os.path.exists(p):
            return p
    return os.path.join(run_dir, "decision_record.jsonl")


def military_view(snap, run_dir=None, rows=8):
    """The military picture, compact: the snapshot's war parts, the last decision rows of the operation layer
    (shape chosen with value and runner-up, invasion assessments, odds, overrules) from RUN/full/decision_record.jsonl,
    and the scorecard gaps from the benchmark file HOI4_BENCHMARKS names. Absent parts are absent, never invented."""
    out = {k: snap[k] for k in MILITARY_SNAP if snap.get(k) not in (None, [], {})}
    if run_dir:
        # the runtime's daily picture (fronts with odds, operations, losses, surrender) where the snapshot has none
        try:
            with open(os.path.join(run_dir, "planner", "strategy", "picture.json"), encoding="utf-8") as f:
                rp = (json.load(f) or {}).get("picture") or {}
            if not isinstance(rp, dict):
                raise ValueError("picture is not an object")   # a record row that kept only the picture's size
            out.update({k: rp[k] for k in MILITARY_SNAP if k not in out and rp.get(k) not in (None, [], {})})
        except (OSError, ValueError, AttributeError):
            pass
    econ = {k: snap[k] for k in ECONOMY_SNAP if snap.get(k) not in (None, [], {})}
    if econ:
        out["economy"] = econ
    if run_dir:
        path = record_path(run_dir)
        try:
            with open(path, "rb") as f:
                f.seek(0, 2)
                start = max(0, f.tell() - 200000)
                f.seek(start)
                # the first line is cut only when the read starts inside the file
                tail = f.read().decode("utf-8", "replace").splitlines()[1 if start else 0:]
            got = []
            for line in reversed(tail):
                try:
                    r = json.loads(line)
                except ValueError:
                    continue
                kind = str(r.get("kind") or r.get("by") or "")
                if any(m in kind for m in MILITARY_ROWS):
                    got.append({k: r.get(k) for k in ("day", "date", "hour", "by", "kind", "object", "operation",
                                                       "rule", "choice", "from", "chosen", "value", "runner_up",
                                                       "why", "reason") if r.get(k) is not None})
                if len(got) >= rows:
                    break
            if got:
                out["decisions"] = list(reversed(got))
        except OSError:
            pass
    if run_dir:
        sig = analytics_signals(run_dir, snap.get("date"))
        if sig:
            out["analytics"] = sig
    bench = os.environ.get("HOI4_BENCHMARKS")
    if bench:
        try:
            with open(bench, encoding="utf-8") as f:
                b = json.load(f)
            gaps = b.get("gaps") if isinstance(b, dict) else None
            if gaps:
                out["scorecard_gaps"] = summarize(gaps, 12)
        except (OSError, ValueError):
            pass
    return out


UNKNOWN = "UNKNOWN"
FRONT_ROWS = ("allocation", "stretch_attack", "stretch_sized", "operation_phase", "operation_assessment", "air_day",
              "prepare_ready")


def _unknown(why):
    return "%s (%s)" % (UNKNOWN, why)


def _picture_fronts(run_dir, snap):
    """{enemy tag: front row} from the runtime's daily picture (planner/strategy/picture.json: own divisions on the
    border, attack and defend odds from the front model), else from the snapshot's fronts. Whole borders, not stretches."""
    rows = []
    try:
        with open(os.path.join(run_dir, "planner", "strategy", "picture.json"), encoding="utf-8") as f:
            pic = (json.load(f) or {}).get("picture")
        rows = pic.get("fronts") if isinstance(pic, dict) else []
    except (OSError, ValueError, AttributeError):
        rows = []
    if not rows and isinstance(snap.get("fronts"), list):
        rows = [dict(r, own=r.get("own", r.get("own_divisions"))) for r in snap["fronts"] if isinstance(r, dict)]
    return {r.get("enemy"): r for r in rows or [] if isinstance(r, dict) and r.get("enemy")}


def _first(d, *names):
    """The first of these fields present in the row (None when none is)."""
    for n in names:
        v = d.get(n)
        if isinstance(v, (int, float)) and not isinstance(v, bool):
            return v
    return None


_SUPPLY = re.compile(r"supply\s+(-?\d+(?:\.\d+)?)")


def _supply_from(ready):
    """The supply the operation layer read when it judged readiness (the prepare_ready reason names it)."""
    if not isinstance(ready, dict):
        return None
    v = ready.get("supply")
    if isinstance(v, (int, float)) and not isinstance(v, bool):
        return v
    m = _SUPPLY.search(str(ready.get("reason") or ""))
    return float(m.group(1)) if m else None


def fronts_view(snap, run_dir=None, rows=14):
    """The fronts block (DECISIONS part 2/3): per front and stretch, our standing and the runtime's own need, the enemy
    next to it, the attack odds, the operation and its phase, from the decision rows the runtime already writes
    (RUN/decision_record.jsonl: lane:units allocation, stretch_attack, stretch_sized, operation_phase,
    operation_assessment, lane:air air_day). The need is the runtime's number (the allocation row's `need`, the same
    hold_need the allocation funds), never a second model. A value no row carries is named UNKNOWN with the missing
    reader, never left out and never invented. None when no war is on or no allocation row has been written."""
    if not run_dir or not (snap.get("wars") or snap.get("at_war")):
        return None
    latest, per_key = {}, {"stretch_attack": {}, "stretch_sized": {}, "operation_phase": {}, "operation_assessment": {},
                        "prepare_ready": {}}
    try:
        with open(record_path(run_dir), "rb") as f:
            f.seek(0, 2)
            size = f.tell()
            f.seek(max(0, size - 1500000))
            tail = f.read().decode("utf-8", "replace").splitlines()[1 if size > 1500000 else 0:]
    except OSError:
        return None
    for line in reversed(tail):
        if not any(k in line for k in FRONT_ROWS):
            continue
        try:
            r = json.loads(line)
        except ValueError:
            continue
        kind = r.get("kind")
        if kind not in FRONT_ROWS:
            continue
        if kind in per_key:
            key = r.get("segment") if kind == "prepare_ready" else \
                r.get("operation") if kind.startswith("operation") else tuple(sorted(r.get("states") or [])) or r.get("army")
            per_key[kind].setdefault(key, r)
        elif kind not in latest and (kind != "allocation" or r.get("stretches")):
            latest[kind] = r
    alloc = latest.get("allocation")
    if not alloc:
        return None
    day_hour = alloc.get("hour")
    stretches = [s for s in alloc.get("stretches") or [] if isinstance(s, dict)]
    stretches.sort(key=lambda s: -(s.get("need") or 0))

    def num(v, why):
        return v if isinstance(v, (int, float)) and not isinstance(v, bool) else _unknown(why)

    by_tag = _picture_fronts(run_dir, snap)
    out_rows = []
    for s in stretches[:rows]:
        key = str(s.get("key"))
        state, _, tag = key.partition(":")
        try:
            sid = int(state)
        except ValueError:
            sid = None
        atk = next((r for r in per_key["stretch_attack"].values() if sid is not None and sid in (r.get("states") or [])), None)
        sized = next((r for r in per_key["stretch_sized"].values() if sid is not None and sid in (r.get("states") or [])), None)
        op = (atk or sized or {}).get("operation")
        ph = per_key["operation_phase"].get(op) if op else None
        asm = per_key["operation_assessment"].get(op) if op else None
        ready = per_key["prepare_ready"].get(key)
        ready_basis = "this stretch"
        if not ready:
            # the newest readiness read of any stretch against the same enemy (the operation's own read)
            ready = next((r for k, r in per_key["prepare_ready"].items() if str(k).partition(":")[2] == tag), None)
            ready_basis = "operation against %s (%s)" % (tag, (ready or {}).get("segment"))
        tagf = by_tag.get(tag) or {}
        if not op and ready and ready.get("operation"):
            op = ready["operation"]
            ph = per_key["operation_phase"].get(op)
            asm = per_key["operation_assessment"].get(op)
        covered = alloc.get("covered") if isinstance(alloc.get("covered"), dict) else {}
        standing = s.get("front") if isinstance(s.get("front"), (int, float)) else covered.get(key)
        standing_from = "allocation row of this stretch"
        if not isinstance(standing, (int, float)) and isinstance(tagf.get("own"), (int, float)):
            standing, standing_from = tagf["own"], "all divisions on the border with %s (the stretch's share not read)" % tag
        # the enemy: what is seen next to the stretch and the runtime's total estimate are two numbers, never one
        # (FORCE1 renames the allocation's force fields: read by name, the first present wins, absent ones tolerated)
        seen = _first(s, "enemy_seen", "seen")
        total = _first(s, "enemy_estimate", "enemy_total", "enemy_expected", "enemy")
        odds, odds_from = (atk or {}).get("attack_p"), "stretch_attack row of this stretch"
        if odds is None and ready and isinstance(ready.get("odds_now"), (int, float)):
            odds, odds_from = ready["odds_now"], "prepare_ready row, " + ready_basis
        if odds is None and isinstance(tagf.get("attack_odds"), (int, float)):
            odds, odds_from = tagf["attack_odds"], "front model, whole border with %s" % tag
        sup = _supply_from(ready)
        row = {
            "key": key, "enemy": tag or _unknown("no tag in key"),
            "own_standing": num(standing, "allocation row: no covered count for this stretch"),
            "own_standing_basis": standing_from if isinstance(standing, (int, float)) else None,
            "own_hold_quota": num(s.get("hold"), "allocation row: no hold quota"),
            "own_attack_quota": num(s.get("attack"), "allocation row: no attack quota"),
            "need": num(s.get("need"), "allocation row: no hold_need"),
            "enemy_seen": num(seen, "allocation row: enemy_seen not read"),
            "enemy_estimated_total": num(total, "allocation row: no total estimate"),
            "enemy_attack": num(s.get("enemy_attack"), "allocation row: enemy_attack not read"),
            "odds": num(odds, "no stretch_attack or prepare_ready row for this stretch"),
            "odds_source": odds_from if isinstance(odds, (int, float)) else None,
            "odds_verdict": (atk or {}).get("chosen") or (ready or {}).get("chosen") or
            _unknown("no stretch_attack or prepare_ready row for this stretch"),
            "supply": num(sup, "no prepare_ready row against this enemy (its reason carries the supply)"),
            "air": ("ready" if ready.get("air") is True else "not ready") if ready and isinstance(ready.get("air"), bool)
            else _unknown("air is read per region (see fronts.air) and per operation (prepare_ready)"),
            "operation": op or (ready or {}).get("operation") or _unknown("no row names the operation for this stretch"),
            "phase": (ph or {}).get("chosen") or (_unknown("no operation_phase row for " + op) if op else
                                                  _unknown("no operation")),
        }
        for k in ("odds_source", "own_standing_basis"):
            if row[k] is None:
                del row[k]
        if isinstance(sup, (int, float)):
            row["supply_source"] = "prepare_ready row, " + ready_basis
        if asm:
            row["operation_verdict"] = asm.get("chosen")
        if isinstance(row["need"], (int, float)) and isinstance(row["own_standing"], (int, float)):
            row["short"] = max(0, row["need"] - row["own_standing"])
        out_rows.append(row)
    block = {"read_hour": day_hour, "basis": "decision_record.jsonl allocation/stretch_attack/stretch_sized/operation_phase rows "
             "(need = the allocation's own hold_need)",
             "enemy_note": "enemy_seen is what our units see next to the stretch; enemy_estimated_total is the runtime's "
             "estimate of all it can bring there. Neither alone is the enemy's strength.", "stretches": out_rows}
    if len(stretches) > rows:
        block["unshown"] = len(stretches) - rows
    air = latest.get("air_day")
    sup = (air or {}).get("superiority") if isinstance(air, dict) else None
    block["air"] = {"hold_share": sup.get("hold_share"), "regions_fought": sup.get("fought_regions")} if isinstance(sup, dict) \
        else _unknown("no air_day row")
    if alloc.get("attack_ratio") is not None:
        block["attack_ratio"] = alloc["attack_ratio"]
    return block


def analytics_signals(run_dir, date=None, rows=10):
    """The campaign series' decision rows (RUN/analytics/signals.json, written live by hoi4_live.analytics.series):
    the actionable ones (suggests other than hold), each with its value, the lane that owns it and its basis. Every
    read is counted in RUN/analytics/signals_read.jsonl (the evidence that a decider consumed them)."""
    d = os.path.join(run_dir, "analytics")
    try:
        with open(os.path.join(d, "signals.json"), encoding="utf-8") as f:
            doc = json.load(f)
    except (OSError, ValueError):
        return None
    sig = [r for r in doc.get("signals") or [] if isinstance(r, dict) and r.get("suggests") not in (None, "hold", "track")]
    if not sig:
        return None
    sig = sig[:rows]
    try:
        with open(os.path.join(d, "signals_read.jsonl"), "a", encoding="utf-8") as f:
            f.write(json.dumps({"reader": "planner.packet", "date": date, "series_date": doc.get("date"),
                                "ids": [r.get("id") for r in sig]}) + "\n")
    except OSError:
        pass
    return {"series_date": doc.get("date"),
            "signals": [{k: r.get(k) for k in ("id", "value", "unit", "suggests", "reader", "basis") if r.get(k) is not None}
                        for r in sig]}
