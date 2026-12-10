"""The automatic post-mortem of a finished run: one command, one output folder, no model.

  python -m hoi4_live.observe.postmortem RUN OUT [--base-plan PLAN] [--extract SCRIPT]

reads the run's records (never edits them) and writes into OUT:

  monitor/            the monitor replayed over the run with the current code (issues.jsonl,
                      escalations, lessons_refused.jsonl), a fresh lesson store in monitor/learned
  replay/             the replay-gate fixtures: seat C's extract_replay.py (SCRIPT, or the
                      HOI4_EXTRACT_REPLAY variable) called on every snapshot date of the run
  analytics.sqlite    the run imported into an analytics store (hoi4_live.analytics.import_run)
  FAULTS.json         every fault row (issues the replay opened, executor orders not applied or
                      diverged, refused player calls) classed C1..C13 (W/c8/b-evidence/CLASSES.md)
  LESSONS.json        the lessons the replay admitted and the closes it refused, with causes
  POSTMORTEM.md       the counts, a page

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

# issue codes by class (the members of CLASSES.md, plus the classes added since)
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
    return dict({"ok": True, "store": db}, **keep)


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


def render(run, res):
    f, le = res["faults"], res["lessons"]
    lines = [f"# Post-mortem of {os.path.basename(os.path.abspath(run))}", "",
             "## Steps",
             f"- monitor replay: {res['monitor']['issues']} issue events, {res['monitor']['escalated']} escalations",
             f"- replay fixtures: {json.dumps({k: v for k, v in res['fixtures'].items() if k != 'stderr_tail'})[:300]}",
             f"- analytics import: {json.dumps(res['analytics'])[:300]}", "",
             "## Faults by class (C1..C13)", "", "| Class | Name | Rows | Sources |", "|---|---|---|---|"]
    for cls in list(CLASS_NAMES) + ["unclassed"]:
        n = f["counts"].get(cls, 0)
        src = ", ".join(f"{k} {v}" for k, v in sorted((f["by_source"].get(cls) or {}).items()))
        lines.append(f"| {cls} | {CLASS_NAMES.get(cls, '-')} | {n} | {src or '-'} |")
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
    ap.add_argument("--extract", help="seat C's extract_replay.py (default: HOI4_EXTRACT_REPLAY)")
    a = ap.parse_args(argv)
    if os.path.abspath(a.out).startswith(os.path.abspath(a.run) + os.sep):
        ap.error("OUT must be outside the run folder (the run's records are read only)")
    res = run_postmortem(a.run, a.out, a.base_plan, a.extract)
    print(json.dumps({"out": os.path.abspath(a.out), "faults": res["faults"]["counts"],
                      "lessons_admitted": len(res["lessons"]["admitted"]),
                      "lessons_refused": len(res["lessons"]["refused"]),
                      "fixtures": len(res["fixtures"].get("fixtures") or []),
                      "analytics_ok": res["analytics"].get("ok")}))
    return 0


if __name__ == "__main__":
    sys.exit(main())
