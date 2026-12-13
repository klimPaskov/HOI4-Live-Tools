"""The automatic post-mortem of a finished run: one command, one output folder, no model.

  python -m hoi4_live.observe.postmortem RUN OUT [--base-plan PLAN] [--extract SCRIPT]

reads the run's records (never edits them) and writes into OUT:

  monitor/            the monitor replayed over the run with the current code (issues.jsonl,
                      escalations, lessons_refused.jsonl), a fresh lesson store in monitor/learned
  replay/             the replay-gate fixtures: the replay extraction script (SCRIPT, or the
                      HOI4_EXTRACT_REPLAY variable) called on every snapshot date of the run
  analytics.sqlite    the run imported into an analytics store (hoi4_live.analytics.import_run)
  FAULTS.json         every fault row (issues the replay opened, executor orders not applied or
                      diverged, refused player calls) classed C1..C13 (CODE_CLASS below)
  LESSONS.json        the lessons the replay admitted and the closes it refused, with causes
  FINDINGS.json       what a reader should meet first, most severe first: how the run ended (the harness
                      cause and its class), own states lost during the run (and the warning that came
                      before), strikes committed below the strength their own line said they needed,
                      and the executor's own "finding:" lines
  POSTMORTEM.md       the findings, then the counts, a page

At a run's end the harness calls scripts/postmortem_at_end.py RUN (see there): the same post-mortem, written
beside the run folder as RUN.postmortem, with no model call.

A step that cannot run (no extract script, no analytics package) is recorded with its reason and
the others still run.
"""
from __future__ import annotations

import argparse
import contextlib
import glob
import json
import os
import re
import subprocess
import sys
import time
from collections import Counter, defaultdict

from . import issue_rules as R

CLASS_NAMES = {
    "C1": "Enemy on own soil, no responder",
    "C2": "Operations own armies and the plan does not adapt",
    "C3": "Duty does not reach a reader",
    "C4": "Issue pipeline integrity",
    "C5": "Land orders not applied or not read back",
    "C6": "Battle conduct: losing attacks are not stopped",
    "C7": "Idle capacity pools",
    "C8": "Production, equipment, construction",
    "C9": "Trade and resources",
    "C10": "Air",
    "C11": "Events and unlabelled game alerts",
    "C12": "Affairs orders not applied",
    "C13": "Player tool contract",
}

# issue codes by class C1..C13
CODE_CLASS = {
    "C1": ("own_state_enemy_held", "threatened_state_undefended", "front_without_divisions", "army_without_order",
           "armies_idle_at_war", "order_not_executing",
           "victory_points_flat", "own_state_lost", "not_enough_garrison", "operation_failing",
           "default_overcommitted"),
    "C2": ("checkpoint_missed", "army_outside_group_front", "plan_order_without_divisions", "force_behind_plan",
           "doctrine_done_not_held"),
    "C4": ("war_started", "enemy_capitulated", "read_errors", "torn_read", "memory_growth", "game_not_advancing",
           "lane_wait_outlived", "lane_silent", "lane_due_idle"),
    "C6": ("battle_being_lost", "losing_exchange", "attacking_exhausted", "province_overstacked", "starving_hubs_low",
           "battle_low_organisation", "battle_reserve_waiting", "supply_collapsing", "cut", "planning_near_zero",
           "offensive_at_own_state", "offensive_off_line", "battle_across_river"),
    "C8": ("division_no_equipment", "equipment_short", "equipment_depleting", "outdated_equipment_in_production",
           "missing_equipment_production", "few_manpower", "weak_formation_fielded", "plan_row_no_line",
           "train_line_missing", "free_civilian_factories", "civilian_factories_idle", "free_military_factories",
           "military_factories_unassigned", "deployment_ready"),
    "C9": ("insufficient_resources", "unfulfilled_import_requests", "resource_deficit", "import_above_need"),
    "C10": ("air_wings_without_mission", "air_away_from_front", "air_reserve_unused"),
    "C11": ("events_open", "events_or_decisions_timeout", "game_alert_unknown"),
    "C12": ("raid_available", "resistance_above_target", "decryption_unread", "doctrine_track_no_mastery"),
    "C13": ("invalid_arguments",),
}
# executor order kinds by class (game-actions.jsonl action.kind prefixes)
KIND_CLASS = (
    ("army_", "C5"), ("division_", "C5"), ("general_", "C5"),
    ("construction_", "C8"), ("production_", "C8"), ("design_", "C8"), ("train", "C8"), ("railway_", "C8"),
    ("template_", "C8"),
    ("trade_", "C9"), ("auto_import", "C9"),
    ("air_", "C10"),
    ("event_", "C11"), ("ui_act", "C11"),
    ("diplomacy_", "C12"), ("decision_", "C12"), ("volunteers", "C12"), ("research_", "C12"), ("fleet_", "C12"),
    ("focus_", "C12"), ("mio_", "C12"), ("politics_", "C12"), ("officer_corps", "C12"), ("resistance", "C12"),
    ("occupation", "C12"), ("espionage", "C12"), ("naval_", "C12"),
)
ECHO_PREFIXES = ("issue:", "lane_wait_outlived:", "duty:")


def class_of_kind(kind):
    kind = str(kind or "").replace("hoi4_", "", 1)
    for prefix, cls in KIND_CLASS:
        if kind.startswith(prefix):
            return cls
    return None


def class_of_issue(key, code, subject=None):
    """(class, why) of one issue the replay opened."""
    if key.startswith(ECHO_PREFIXES):
        return "C4", "an echo of another issue"
    base = code.split(":")[0]
    if base.startswith("game_alert") and base != "game_alert_unknown":
        return "C4", "a game alert filed twice (bare code and game_alert:)"
    if base.startswith("frame_"):
        return "C11", "an unlabelled alert frame"
    for cls, codes in CODE_CLASS.items():
        if base in codes:
            return cls, base
    if base in ("tool_failing", "readback_no_change", "refusal_retried_unchanged", "executor_repeated_refusal",
                "duplicate_action", "noop_call"):
        tool = str(subject or key.split(":", 1)[-1])
        m = re.search(r'"kind": "([a-z_]+)"', tool) or re.search(r"hoi4_([a-z_]+)", tool)
        cls = class_of_kind(m.group(1)) if m else None
        return (cls or "C13"), f"{base} of {m.group(1) if m else tool[:40]}"
    if R.subject_kind(base) == "pool":
        return "C7", base
    if R.subject_kind(base) == "fleet":
        return "C12", base
    if base.startswith(("air_", "fleet_", "naval_")):
        return ("C10" if base.startswith("air_") else "C12"), base
    return None, base


def _jsonl(path):
    out = []
    try:
        with open(path, encoding="utf-8") as f:
            for line in f:
                try:
                    out.append(json.loads(line))
                except ValueError:
                    continue
    except OSError:
        pass
    return out


def snapshot_dates(run):
    dates = set()
    for p in glob.glob(os.path.join(run, "state", "*.json")):
        name = os.path.basename(p)[:-5]
        dates.add(re.sub(r"-\d+$", "", name))
    return sorted(dates)


def step_monitor(run, out):
    from .monitor import Monitor
    mout = os.path.join(out, "monitor")
    os.makedirs(mout, exist_ok=True)
    with contextlib.redirect_stdout(sys.stderr):
        events = Monitor(run, mout, replay=True, store=os.path.join(mout, "learned")).replay()
    return events


def step_fixtures(run, out, script, base_plan):
    if not script or not os.path.exists(script):
        return {"ok": False, "skipped": "no extract_replay.py (pass --extract or set HOI4_EXTRACT_REPLAY)"}
    dates = snapshot_dates(run)
    if not dates:
        return {"ok": False, "skipped": "the run recorded no snapshots (state/ is empty)"}
    plan = base_plan or os.path.join(run, "plan.json")
    if not os.path.exists(plan):
        return {"ok": False, "skipped": "no base plan (run/plan.json missing; pass --base-plan)"}
    dest = os.path.join(out, "replay")
    os.makedirs(dest, exist_ok=True)
    p = subprocess.run([sys.executable, "-I", script, run, plan, dest] + dates, capture_output=True, text=True)
    made = sorted(d for d in os.listdir(dest) if os.path.isdir(os.path.join(dest, d)))
    return {"ok": p.returncode == 0, "dates": dates, "fixtures": made, "returncode": p.returncode,
            "stderr_tail": p.stderr[-600:]}


def step_analytics(run, out):
    try:
        from ..analytics import import_run, open_store
    except ImportError as ex:
        return {"ok": False, "skipped": f"no analytics package ({ex})"}
    db = os.path.join(out, "analytics.sqlite")
    try:
        conn = open_store(db, role="analyst")
        rep = import_run(conn, run)
        conn.close()
    except Exception as ex:  # the post-mortem records the failure and goes on
        return {"ok": False, "error": f"{type(ex).__name__}: {ex}"}
    keep = {k: v for k, v in (rep or {}).items() if isinstance(v, (int, float, str)) or k in ("files", "counts")}
    keep["icg"] = step_icg(db, out)
    return dict({"ok": True, "store": db}, **keep)


def step_icg(db, out):
    """The run's own military and naval IC per day in the IC Graphs collector format (out/icgraphs.txt), so the
    run opens in IC Graphs and compares with other runs; {"lines", "days"} or the reason it was not written."""
    try:
        from ..analytics import open_store
        from ..analytics.importers import icgraphs
        conn = open_store(db, role="analyst")
        try:
            sess = conn.execute("SELECT id FROM session ORDER BY id DESC LIMIT 1").fetchone()
            if not sess:
                return {"skipped": "no session"}
            rep = icgraphs.export_output(conn, os.path.join(out, "icgraphs.txt"), sess[0])
        finally:
            conn.close()
    except Exception as ex:  # recorded, never fatal
        return {"error": f"{type(ex).__name__}: {ex}"}
    days = set()
    with open(os.path.join(out, "icgraphs.txt"), encoding="utf-8") as fh:
        for line in fh:
            days.add(" ".join(line.split()[1:4]))    # "3 Jan, 1936"
    return {"lines": rep["lines"], "days": len(days), "sources": rep["sources"]}


def step_behind(run, out, analytics):
    """Where the run was behind its plan's checkpoints and the AI baseline, from the store step_analytics wrote
    (hoi4_live/analytics/checkpoints.py): {"behind": rows, "from": {...}, "lines": [...], "series_read": n}."""
    if not (analytics or {}).get("ok"):
        return {"skipped": "no analytics store"}
    try:
        from ..analytics import checkpoints
        rep, _pk = checkpoints.run_report(run, analytics["store"])
    except Exception as ex:  # recorded, never fatal
        return {"error": f"{type(ex).__name__}: {ex}"}
    checkpoints.note_read(run, "postmortem", rep)
    return {"first": rep["first"], "last": rep["last"], "series_read": rep["series_read"],
            "targets_due": sum(1 for r in rep["rows"] if r["status"] != "after_run"),
            "behind": [{k: r[k] for k in ("date", "metric", "source", "want", "have", "at", "gap")}
                       for r in rep["behind"]],
            "from": rep["from"], "lines": checkpoints.lines(rep), "due": due_measures(rep)}


def due_measures(rep):
    """{"<metric>|plan" or "<metric>|ai_baseline": targets due in the run} (the lookback's measured runs)."""
    due = {}
    for r in rep["rows"]:
        if r["status"] in ("met", "behind"):
            k = "%s|%s" % (r["metric"], "plan" if r["source"] == "plan" else "ai_baseline")
            due[k] = due.get(k, 0) + 1
    return due


# ------------------------------------------------------------------------------------- how the run ended
END_CLASSES = {"STOP": "normal_end", "LIFETIME-CAP": "time_cap", "GAME-DIED": "game_fault",
               "LAUNCH-FAILED": "launch_fault", "RUNNING": None}


def _json(path):
    try:
        with open(path, encoding="utf-8") as f:
            return json.load(f)
    except (OSError, ValueError):
        return None


def _pid_alive(pid):
    """Through the platform layer: os.kill(pid, 0) would end the process on Windows."""
    from ..errors import CapabilityUnavailable
    from ..platform import current
    try:
        return bool(current().pid_alive(int(pid)))
    except (CapabilityUnavailable, OSError, TypeError, ValueError):
        return False


def end_cause(run):
    """How the run ended, from the harness's own records: {"cause", "class", "text"}.

    failure.json (the launcher's startup failure) -> LAUNCH-FAILED; closed.txt (endrun.sh, the harness's normal
    close) -> STOP; closed.json (the supervisor, written at every end of the game) without closed.txt -> LIFETIME-CAP
    when the supervisor's deadline had passed, else GAME-DIED; none of them while the game's pid lives -> RUNNING."""
    fail = _json(os.path.join(run, "failure.json"))
    if fail is not None:
        return _cause("LAUNCH-FAILED", f"the launch failed: {str(fail.get('error') or fail)[:200]}")
    try:
        with open(os.path.join(run, "closed.txt"), encoding="utf-8") as f:
            closed = f.read().strip()
    except OSError:
        closed = ""
    if "closed by endrun" in closed:
        how = closed.split(": ", 1)[-1]
        return _cause("STOP", f"closed by the harness ({how})")
    sup = _json(os.path.join(run, "closed.json"))
    ident = _json(os.path.join(run, "identity.json")) or {}
    pid = (ident.get("game") or {}).get("pid")
    if sup is None:
        if pid is not None and _pid_alive(pid):
            return _cause("RUNNING", "the game still runs")
        if pid is None:
            return _cause("RUNNING", "no game was recorded (identity.json missing)")
        return _cause("GAME-DIED", "the game is gone and nothing closed the run (no closed.txt, no closed.json)")
    ready = _json(os.path.join(run, "ready.json")) or {}
    deadline = ready.get("original_deadline_epoch")
    try:
        ended = os.path.getmtime(os.path.join(run, "closed.json"))
    except OSError:
        ended = None
    rc = sup.get("game_returncode")
    if deadline and ended and ended >= float(deadline) - 60:
        return _cause("LIFETIME-CAP", f"the launcher's lifetime cap ended the game (return code {rc})")
    return _cause("GAME-DIED", f"the game ended without the harness closing it (return code {rc})")


def _cause(token, text):
    return {"cause": token, "class": END_CLASSES[token], "text": text}


# ------------------------------------------------------------------------------------- findings
STRIKE = re.compile(r"own soil (?P<soil>\d+): strike on (?P<target>\d+) \((?P<enemy>[\d.]+) enemy counted, "
                    r"(?P<need>\d+) needed;[^)]*?can give (?P<give>\d+), committed (?P<committed>\d+)\)")
EXEC_FINDING = re.compile(r"finding: ([^;]+?)(?:\s*\(|;|$)")
STATE_NAME = re.compile(r"own state (?P<name>.+?) is held by (?P<holder>[A-Z0-9]{3})")
SEVERITY = {"high": 0, "medium": 1, "low": 2}


def war_reads(run):
    """The game's reads of which own states the enemy holds, oldest first: [(date, {state ids})]. From the
    state recorder's snapshots (wars.own_states_lost) and every hoi4_wars answer in calls.jsonl whose
    occupied_own_states list is not cut, dated by the newest dated read before it."""
    from .runlogs import body_date
    rows = []
    for p in glob.glob(os.path.join(run, "state", "*.json")):
        d = _json(p) or {}
        w = d.get("wars")
        if d.get("date") and isinstance(w, dict) and isinstance(w.get("own_states_lost"), list):
            occ = {str(s.get("state") if isinstance(s, dict) else s) for s in w["own_states_lost"]}
            rows.append((float(d.get("utc") or 0), d["date"], occ))
        elif d.get("date"):
            rows.append((float(d.get("utc") or 0), d["date"], None))
    for c in _jsonl(os.path.join(run, "calls.jsonl")):
        b = c.get("body")
        occ = None
        if c.get("tool") == "hoi4_wars" and isinstance(b, dict) and not b.get("occupied_own_states_truncated") \
                and isinstance(b.get("occupied_own_states"), list):
            occ = {str(s.get("state_id", s.get("state")) if isinstance(s, dict) else s)
                   for s in b["occupied_own_states"]}
        rows.append((float(c.get("utc") or 0), body_date(b), occ))
    rows.sort(key=lambda r: r[0])
    out, date = [], None
    for _utc, d, occ in rows:
        date = d or date
        if occ is not None and date:
            out.append((date, occ))
    return out


def findings(run, events, end=None):
    """What a reader meets first, most severe first: [{"severity", "kind", "text", "evidence"}]."""
    out = []
    end = end or end_cause(run)
    if end["class"] not in ("normal_end", None):
        out.append({"severity": "high", "kind": "run_end", "text": f"run ended {end['cause']}: {end['text']}",
                    "evidence": "failure.json / closed.txt / closed.json"})
    # own states lost during the run: held at the start is the bed's premise, falling later is a loss
    opens = [e for e in events if e.get("event") == "open"]
    first = min((e.get("date") or "" for e in opens), default="")
    last = max((e.get("date") or "" for e in events), default="")
    warned = {}
    closed_at = {}
    for e in events:
        k = e.get("key") or ""
        if e.get("event") == "open" and k.startswith("threatened_state_undefended:"):
            warned.setdefault(k.split(":", 1)[1], e.get("date"))
        if e.get("event") in ("resolved", "close", "closed") and k.startswith("own_state_enemy_held:"):
            closed_at.setdefault(k.split(":", 1)[1], e.get("date"))
    reads = war_reads(run)
    if reads:
        last = reads[-1][0]
    seen = set()
    for e in opens:
        k = e.get("key") or ""
        if not k.startswith("own_state_enemy_held:") or (e.get("date") or "") <= first:
            continue
        sid = k.split(":", 1)[1]
        if sid in seen:
            continue
        seen.add(sid)
        m = STATE_NAME.search(e.get("text") or "")
        name = f"{m.group('name')} ({sid})" if m else f"state {sid}"
        holder = f" to {m.group('holder')}" if m else ""
        w = warned.get(sid)
        lost_on = e.get("date") or ""
        back = next((d for d, occ in reads if d > lost_on and sid not in occ), None)
        still = bool(reads) and sid in reads[-1][1]
        if not still and closed_at.get(sid, "") > lost_on:
            after = f"; held again by {closed_at[sid]}"
        elif not still and back:
            after = f"; held again by {back} (the game's read)"
        else:
            after = f"; not taken back by the last reading ({last})"
        text = (f"own state {name} lost{holder} on {lost_on}"
                + (f"; warned undefended since {w}" if w and w <= lost_on else "") + after)
        out.append({"severity": "high", "kind": "own_state_lost", "text": text, "evidence": k})
    # strikes the executor committed below the strength its own line said they need
    outcomes = _jsonl(os.path.join(run, "issue_outcomes.jsonl"))
    texts = [(o.get("hour"), str(o.get("reason") or "") + " " + str(o.get("effect") or "")) for o in outcomes]
    ps = _json(os.path.join(run, "plan_state.json")) or {}
    for k, v in sorted(((ps.get("oblige") or {}).get("issued") or {}).items()):
        texts.append((None, str(v)))
    strikes = {}
    for hour, t in texts:
        for m in STRIKE.finditer(t):
            key = (m.group("soil"), m.group("target"))
            if key not in strikes or (hour or 0) < (strikes[key][0] or 0):
                strikes[key] = (hour, m)
    for (soil, target), (hour, m) in sorted(strikes.items()):
        need, give, got = int(m.group("need")), int(m.group("give")), int(m.group("committed"))
        if got < need:
            spare = f", {give} could be given" if give > got else ""
            out.append({"severity": "high", "kind": "strike_undersized",
                        "text": f"strike for own soil {soil} on province {target}: {got} of {need} needed committed"
                                f"{spare} ({m.group('enemy')} enemy counted)",
                        "evidence": "issue_outcomes.jsonl / plan_state.json oblige.issued: " + m.group(0)[:200]})
    # the executor's own findings, once each
    said = [str(o.get("effect")).strip() for o in outcomes if o.get("closed") == "finding" and o.get("effect")]
    said = list(dict.fromkeys(said))
    for _hour, t in texts:
        for m in EXEC_FINDING.finditer(t):
            f = m.group(1).strip()
            if f and f not in said:
                said.append(f)
    for f in said:
        out.append({"severity": "medium", "kind": "executor_finding", "text": f if len(f) <= 200 else f[:197] + "...",
                    "evidence": "issue_outcomes.jsonl"})
    out.sort(key=lambda r: SEVERITY.get(r["severity"], 3))
    return out


# ------------------------------------------------------------------- operations at war that do not execute
ATTACK_KINDS = ("front", "offensive", "kind_3", "spearhead")   # an army's attack line (area_defense is a hold)
IDLE_SHARE = 0.5   # idle: on most reads no attack line executes, or most of its attacking armies never execute one


def run_tag(run):
    """The run's country: run_spec.json, request.json (queue legs), else the plan's _meta.tag."""
    for name in ("run_spec.json", "request.json"):
        t = (_json(os.path.join(run, name)) or {}).get("tag")
        if t:
            return str(t)
    return ((_json(os.path.join(run, "plan.json")) or {}).get("_meta") or {}).get("tag")


def operations_idle(run):
    """Per operation at war (from the first day the war on one of its enemies was valued, or the executor judged it
    failing: planner journal trigger operation_failing:<op>): from that day on, the daily hoi4_armies reads (calls.jsonl) counted for armies with an attack line and armies executing it.
    [{"op", "enemies", "from", "reads", "idle_reads", "attack_armies_max", "executing_max", "armies_idle",
    "triggers", "idle"}] (idle: no attack executing on most reads)."""
    from .runlogs import body_date
    plan = _json(os.path.join(run, "plan.json")) or {}
    ops = {o.get("id"): o for o in plan.get("operations") or [] if isinstance(o, dict) and o.get("id")}
    first, count = {}, Counter()
    for r in _jsonl(os.path.join(run, "planner", "journal.jsonl")):
        for t in r.get("triggers") or []:
            if isinstance(t, str) and t.startswith("operation_failing:"):
                op = t.split(":", 1)[1]
                count[op] += 1
                if r.get("date") and (op not in first or str(r["date"]) < first[op]):
                    first[op] = str(r["date"])
    # an operation is measured from the day it was judged failing or, earlier, the first day the war on one of its
    # enemies was valued (war_value.jsonl: the wars the run fought)
    for w in _jsonl(os.path.join(run, "war_value.jsonl")):
        d = str(w.get("date") or "")
        for op, o in ops.items():
            if d and w.get("war") in (o.get("enemies") or []) and (op not in first or d < first[op]):
                first[op] = d
    reads, date = [], None
    rows = [(float(d.get("utc") or 0), {"date": {"text": d["date"]}}, None)
            for d in (_json(p) or {} for p in glob.glob(os.path.join(run, "state", "*.json"))) if d.get("date")]
    rows += [(float(c.get("utc") or 0), c.get("body"), c.get("tool")) for c in _jsonl(os.path.join(run, "calls.jsonl"))]
    rows.sort(key=lambda r: r[0])   # most calls carry no date: the newest dated read or state snapshot before them
    for _u, b, tool in rows:
        date = body_date(b) or date
        if tool == "hoi4_armies" and isinstance(b, dict) and isinstance(b.get("armies"), list) and date:
            att, ex = set(), set()
            for a in b["armies"]:
                rows = [p for p in a.get("plan") or [] if isinstance(p, dict) and p.get("kind") in ATTACK_KINDS]
                if rows:
                    att.add(a.get("army"))
                    if any(p.get("executing") for p in rows):
                        ex.add(a.get("army"))
            reads.append((date, att, ex))
    out = []
    for op, frm in sorted(first.items()):
        rs = [r for r in reads if r[0][:10] >= frm.replace("-", ".")[:10]]
        if not rs:
            continue
        idle = [r for r in rs if r[1] and not r[2]]
        never = set().union(*(r[1] for r in rs)) - set().union(*(r[2] for r in rs))
        out.append({"op": op, "enemies": (ops.get(op) or {}).get("enemies") or [], "from": frm, "last": rs[-1][0],
                    "reads": len(rs), "idle_reads": len(idle),
                    "attack_armies_max": max(len(r[1]) for r in rs), "executing_max": max(len(r[2]) for r in rs),
                    "armies_idle": sorted(a for a in never if a), "triggers": count[op],
                    "idle": len(idle) > IDLE_SHARE * len(rs)
                    or len(never) >= IDLE_SHARE * max(len(r[1]) for r in rs) > 0})
    return out


def operation_findings(ops):
    """One high finding per idle operation (the lookback's game section and the stage packet read high findings)."""
    out = []
    for o in ops:
        if not o["idle"]:
            continue
        out.append({"severity": "high", "kind": "operation_idle",
                    "text": f"{o['op']} at war ({', '.join(o['enemies']) or '?'}) from {o['from']} (judged failing "
                            f"{o['triggers']} times): up to {o['attack_armies_max']} armies held an attack line, at "
                            f"most {o['executing_max']} executing on any of {o['reads']} daily army reads to "
                            f"{o['last']}; never executed: {', '.join(o['armies_idle'][:8])}",
                    "evidence": "calls.jsonl hoi4_armies plan[].executing; planner/journal.jsonl operation_failing"})
    return out


def write_operation_lessons(run, ops, store, tag=None):
    """A lesson per idle operation in the learned store (<store>/lessons/operation_idle_<op>_failed.json; a repeat
    adds its evidence): measured by the lookback on the post-mortems' "operations" rows. Returns the paths."""
    paths = []
    name = os.path.basename(os.path.abspath(run))
    for o in ops:
        if not o["idle"] or not store:
            continue
        lid = re.sub(r"[^a-z0-9_]+", "_", f"operation_idle_{o['op']}_failed".lower())
        path = os.path.join(store, "lessons", lid + ".json")
        le = _json(path) or {}
        ev = f"{name} {o['from']}..{o['last']}: {len(o['armies_idle'])} armies never executed their attack line " \
             f"over {o['reads']} daily army reads (up to {o['attack_armies_max']} held one, at most " \
             f"{o['executing_max']} executing)"
        evidence = [e for e in le.get("evidence") or [] if not str(e).startswith(name + " ")] + [ev]
        le.update({"id": lid,
                   "statement": f"{o['op']} went to war and its armies' attack lines did not execute: the operation "
                                "took no ground while the executor judged it failing. Before the war day the plan must "
                                "show each attacking army's order executing (an executed battle plan or offensive "
                                "read back as executing), and the executor must re-issue or escalate when the armies "
                                "read stays not executing",
                   "situation": {"code": f"operation_idle:{o['op']}", "when": "an operation at war"},
                   "tried": f"the plan's {o['op']} as cut for the leg", "outcome": "failed", "evidence": evidence,
                   "scope": f"country:{tag}" if tag else "any", "confidence": le.get("confidence", 0.6),
                   "status": le.get("status", "active"), "source": "postmortem:operation_idle",
                   "learned_on": le.get("learned_on") or {"game_version": "", "mod_set": ""},
                   "updated_unix": int(time.time())})
        os.makedirs(os.path.dirname(path), exist_ok=True)
        tmp = path + ".tmp"
        with open(tmp, "w", encoding="utf-8") as fh:
            json.dump(le, fh, ensure_ascii=False, indent=1)
        os.replace(tmp, path)
        paths.append(path)
    return paths


def faults(run, events, escalations):
    rows = []
    seen = set()
    for e in events:
        if e.get("event") != "open" or e.get("key") in seen:
            continue
        seen.add(e["key"])
        code = e["key"].split(":")[0] if not e["key"].startswith(ECHO_PREFIXES) else e["key"]
        cls, why = class_of_issue(e["key"], code, (e.get("numbers") or {}).get("subject"))
        rows.append({"source": "issue", "class": cls, "what": e["key"][:160], "why": why, "date": e.get("date")})
    for e in events:   # the monitor's own integrity: closes whose cause was not read
        if e.get("event") == "ended_unknown" and e.get("cause") in ("undeclared", "no_subject"):
            rows.append({"source": "close", "class": "C4", "what": e["key"][:160],
                         "why": f"closed without a reader ({e.get('cause')})", "date": e.get("date")})
    for a in _jsonl(os.path.join(run, "game-actions.jsonl")):
        if a.get("status") not in ("NotApplied", "Diverged"):
            continue
        act = a.get("action") or {}
        detail = json.dumps(a.get("detail"), ensure_ascii=False)[:160] if a.get("detail") else ""
        rows.append({"source": "executor", "class": class_of_kind(act.get("kind")) or "C12",
                     "what": f"{act.get('kind')} {a.get('status')} {act.get('army') or act.get('state_id') or ''}".strip(),
                     "why": detail})
    for c in _jsonl(os.path.join(run, "calls.jsonl")):
        b = c.get("body") if isinstance(c.get("body"), dict) else {}
        if c.get("source") == "player" and isinstance(b.get("error"), dict):
            rows.append({"source": "player", "class": "C13", "what": f"{c.get('tool')} {b['error'].get('code')}",
                         "why": str(b["error"].get("message") or "")[:160]})
    wakes = [r for r in escalations if not r.get("skipped") and not r.get("bundled_into")]
    if wakes:
        rows.append({"source": "escalations", "class": "C3", "what": f"{len(wakes)} player wakes",
                     "why": "escalation packets delivered (each a wake)", "count": len(wakes)})
    by = defaultdict(list)
    for r in rows:
        by[r["class"] or "unclassed"].append(r)
    counts = {cls: sum(r.get("count", 1) if r["source"] == "escalations" else 1 for r in by.get(cls, []))
              for cls in list(CLASS_NAMES) + ["unclassed"]}
    return {"counts": counts, "by_source": {cls: dict(Counter(r["source"] for r in rs)) for cls, rs in by.items()},
            "rows": rows}


def lessons(out, events):
    admitted = [{"lesson": e.get("lesson"), "issue": e.get("key"), "outcome": e.get("outcome"),
                 "confidence": e.get("confidence"), "date": e.get("date")}
                for e in events if e.get("event") == "lesson"]
    refused = _jsonl(os.path.join(out, "monitor", "lessons_refused.jsonl"))
    causes = Counter(re.sub(r"\d+", "N", (r.get("why") or "").split(" (")[0])[:80] for r in refused)
    return {"admitted": admitted, "refused": refused, "refused_by_cause": dict(causes.most_common())}


def war_values(out, run=None):
    """{war: {"first", "last", "min", "days", "first_below_zero"}} from the replayed monitor's war_value.jsonl (the
    one "are we winning" value per war per game day, hoi4_live/analytics/war_value.py), else the run's own file."""
    from ..analytics import war_value as wv
    path = os.path.join(out, "monitor", wv.FILE)
    if not os.path.exists(path) and run:
        path = os.path.join(run, wv.FILE)
    res = {}
    for war, pts in wv.series(path).items():
        vals = [(d, v) for d, v in pts if v is not None]
        if not vals:
            continue
        below = next((d for d, v in vals if v < 0), None)
        res[war] = {"first": vals[0], "last": vals[-1], "min": min(vals, key=lambda x: x[1]), "days": len(vals),
                    "first_below_zero": below}
    return res


def render(run, res):
    f, le = res["faults"], res["lessons"]
    end = res.get("end") or {}
    lines = [f"# Post-mortem of {os.path.basename(os.path.abspath(run))}", "",
             f"Run end: {end.get('cause')} ({end.get('class')}): {end.get('text')}", "",
             f"## Findings ({len(res.get('findings') or [])})", ""]
    for r in res.get("findings") or []:
        lines.append(f"- **{r['severity']}** {r['kind']}: {r['text']}")
    if not res.get("findings"):
        lines.append("- none")
    lines += ["",
             "## Steps",
             f"- monitor replay: {res['monitor']['issues']} issue events, {res['monitor']['escalated']} escalations",
             f"- replay fixtures: {json.dumps({k: v for k, v in res['fixtures'].items() if k != 'stderr_tail'})[:300]}",
             f"- analytics import: {json.dumps(res['analytics'])[:300]}", "",
             "## Faults by class (C1..C13)", "", "| Class | Name | Rows | Sources |", "|---|---|---|---|"]
    for cls in list(CLASS_NAMES) + ["unclassed"]:
        n = f["counts"].get(cls, 0)
        src = ", ".join(f"{k} {v}" for k, v in sorted((f["by_source"].get(cls) or {}).items()))
        lines.append(f"| {cls} | {CLASS_NAMES.get(cls, '-')} | {n} | {src or '-'} |")
    lines += ["", "## Are we winning (war value per war, -1..1; hoi4_live/analytics/war_value.py)", ""]
    for war, w in sorted((res.get("war_value") or {}).items()):
        lines.append(f"- {war}: {w['first'][1]} on {w['first'][0]} -> {w['last'][1]} on {w['last'][0]} "
                     f"(lowest {w['min'][1]} on {w['min'][0]}; {w['days']} days"
                     + (f"; below 0 first on {w['first_below_zero']}" if w['first_below_zero'] else "") + ")")
    if not res.get("war_value"):
        lines.append("- no war with contact in the run")
    beh = res.get("behind") or {}
    lines += ["", "## Behind the plan and the AI baseline (own series from the analytics store)", ""]
    lines += beh.get("lines") or [f"- not measured: {beh.get('skipped') or beh.get('error') or 'no target due'}"]
    lines += ["", f"## Lessons: {len(le['admitted'])} admitted, {len(le['refused'])} closes refused", ""]
    for a in le["admitted"]:
        lines.append(f"- admitted {a['lesson']} ({a['outcome']}, {a['confidence']}) from {a['issue']}")
    lines.append("")
    for why, n in le["refused_by_cause"].items():
        lines.append(f"- refused {n}: {why}")
    return "\n".join(lines) + "\n"


def run_postmortem(run, out, base_plan=None, script=None):
    run = os.path.abspath(run)
    os.makedirs(out, exist_ok=True)
    script = script or os.environ.get("HOI4_EXTRACT_REPLAY")
    events = step_monitor(run, out)
    escalations = _jsonl(os.path.join(out, "monitor", "escalations.jsonl"))
    res = {"run": run,
           "monitor": {"issues": len(events), "escalated": sum(1 for e in events if e.get("event") == "escalated")},
           "fixtures": step_fixtures(run, out, script, base_plan),
           "analytics": step_analytics(run, out)}
    res["faults"] = faults(run, events, escalations)
    res["lessons"] = lessons(out, events)
    res["end"] = end_cause(run)
    res["findings"] = findings(run, events, res["end"])
    res["war_value"] = war_values(out, run)
    res["behind"] = step_behind(run, out, res["analytics"])
    try:
        res["operations"] = operations_idle(run)
        res["findings"] = operation_findings(res["operations"]) + res["findings"]
        from ..planner.lookback import store_for
        res["operation_lessons"] = write_operation_lessons(run, res["operations"], store_for(run), run_tag(run))
    except Exception as ex:  # recorded, never fatal
        res["operations"] = {"error": f"{type(ex).__name__}: {ex}"}
    with open(os.path.join(out, "FINDINGS.json"), "w", encoding="utf-8") as fh:
        json.dump({"end": res["end"], "findings": res["findings"], "war_value": res["war_value"],
                   "behind": res["behind"], "operations": res["operations"]}, fh,
                  ensure_ascii=False, indent=1)
    with open(os.path.join(out, "FAULTS.json"), "w", encoding="utf-8") as fh:
        json.dump(res["faults"], fh, ensure_ascii=False, indent=1)
    with open(os.path.join(out, "LESSONS.json"), "w", encoding="utf-8") as fh:
        json.dump(res["lessons"], fh, ensure_ascii=False, indent=1)
    with open(os.path.join(out, "POSTMORTEM.md"), "w", encoding="utf-8") as fh:
        fh.write(render(run, res))
    return res


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("run", help="the finished run folder (read only)")
    ap.add_argument("out", help="a new folder for the post-mortem")
    ap.add_argument("--base-plan", help="the plan the run started from (default RUN/plan.json)")
    ap.add_argument("--extract", help="the replay extraction script (default: HOI4_EXTRACT_REPLAY)")
    a = ap.parse_args(argv)
    if os.path.abspath(a.out).startswith(os.path.abspath(a.run) + os.sep):
        ap.error("OUT must be outside the run folder (the run's records are read only)")
    res = run_postmortem(a.run, a.out, a.base_plan, a.extract)
    print(json.dumps({"out": os.path.abspath(a.out), "end": res["end"]["cause"],
                      "findings": [r["text"] for r in res["findings"][:5]], "faults": res["faults"]["counts"],
                      "lessons_admitted": len(res["lessons"]["admitted"]),
                      "lessons_refused": len(res["lessons"]["refused"]),
                      "fixtures": len(res["fixtures"].get("fixtures") or []),
                      "analytics_ok": res["analytics"].get("ok")}))
    return 0


if __name__ == "__main__":
    sys.exit(main())
