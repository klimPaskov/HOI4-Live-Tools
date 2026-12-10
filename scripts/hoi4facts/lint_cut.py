"""Plan-origin and coverage checks of a campaign plan, by its path (lint_plan.py main adds them).

  plan.origin    (warning) a campaign plan with no pipeline manifest beside it (agents-manifest.json or
                 manifest.txt in the plan's folder): nothing says which researched plan and steps it came from
  plan.coverage  (error) a cut plan (a leg, a stage) that lacks what the full researched plan does inside the cut's
                 dates: an operation whose war is declared in the window (or declared earlier and not yet begun at
                 the cut's start), or vp_targets rows due in the window whose state the player does not control at
                 the start. The full plan is `--full PATH` or the cut's `_validator.full_plan` (relative to the cut).
                 A row the cut leaves out on purpose is named in `_cut.omitted` {id: why}.

J2c (10 Dec 2026): the France beds ran plan-1211, a fresh plan whose single western operation dropped Weserübung,
and the hand cut of the 1940 leg lost all 161 vp_targets rows of its window; neither was caught before a run.
Nothing here names a country: dates, ids and states come from the two plans and the start snapshot.
"""

import json
import os
import re

MANIFESTS = ("agents-manifest.json", "manifest.txt", "manifest.json")
DATE_ATOM = re.compile(r"date\s*>=\s*(\d{3,4})\.(\d{1,2})\.(\d{1,2})")
WAR_ATOM = re.compile(r"at_war_with:([A-Z0-9]{3})")


def plan_mode(plan):
    """The session mode the executor reads (session_mode.rs plan_mode): the first nested mode of _validator, _meta,
    run_spec, _run_spec, else the top-level mode; lower case, "" when none."""
    for key in ("_validator", "_meta", "run_spec", "_run_spec"):
        v = plan.get(key)
        if isinstance(v, dict) and isinstance(v.get("mode"), str) and v["mode"].strip():
            return v["mode"].strip().lower()
    return plan["mode"].strip().lower() if isinstance(plan.get("mode"), str) else ""


def is_campaign(plan):
    return plan_mode(plan) not in ("test", "testing")


def day(text):
    """(y, m, d) of "Y.M.D[.H]", or None."""
    if not isinstance(text, str):
        return None
    parts = text.strip().split(".")
    if len(parts) < 3 or not all(p.isdigit() for p in parts[:3]):
        return None
    return tuple(int(p) for p in parts[:3])


def origin_findings(plan, plan_path):
    if not plan_path or not is_campaign(plan):
        return []
    folder = os.path.dirname(os.path.abspath(plan_path))
    if any(os.path.exists(os.path.join(folder, m)) for m in MANIFESTS):
        return []
    return [{"severity": "warning", "rule": "plan.origin", "where": "_meta",
             "message": "no pipeline manifest beside the plan (%s): nothing records the researched plan, the cut and "
                        "the steps it came from; build it with the strategist pipeline (or the cut's builder), which "
                        "writes one" % " or ".join(MANIFESTS)}]


def _window(cut):
    v = cut.get("_validator") if isinstance(cut.get("_validator"), dict) else {}
    start = day(v.get("start_date"))
    stop = day(v.get("stop_date")) or day(cut.get("stop_on_date"))
    return start, stop


def _declarations(plan):
    """target -> the earliest `date >= ` of a declare_war item on it."""
    out = {}
    for item in plan.get("diplomacy") or []:
        if not isinstance(item, dict) or "declare" not in json.dumps(item.get("action")):
            continue
        target = item.get("target") or item.get("tag")
        dates = [tuple(int(x) for x in m) for m in DATE_ATOM.findall(json.dumps(item.get("when")))]
        if target and dates:
            out[target] = min(out.get(target, min(dates)), min(dates))
    return out


def _op_date(op, decl):
    targets = WAR_ATOM.findall(json.dumps(op.get("execute_on"))) or list(op.get("enemies") or [])
    dates = [decl[t] for t in targets if t in decl]
    return min(dates) if dates else None


def coverage_findings(cut, full, snapshot=None):
    if not is_campaign(cut) or not isinstance(full, dict):
        return []
    start, stop = _window(cut)
    omitted = ((cut.get("_cut") or {}).get("omitted") or {}) if isinstance(cut.get("_cut"), dict) else {}
    snap = snapshot if isinstance(snapshot, dict) else {}
    tag = snap.get("tag") or ((cut.get("_meta") or {}).get("tag") if isinstance(cut.get("_meta"), dict) else None)
    begun = {w.get("enemy") for w in snap.get("wars") or [] if isinstance(w, dict)} | set(snap.get("capitulated") or [])
    out = []
    have = {o.get("id") for o in cut.get("operations") or [] if isinstance(o, dict)}
    decl = _declarations(full)
    missing = []
    for op in full.get("operations") or []:
        if not isinstance(op, dict) or not op.get("id") or op["id"] in have or op["id"] in omitted:
            continue
        when = _op_date(op, decl)
        if when is None or (stop and when > stop):
            continue
        if start and when < start:
            # declared before the cut starts: due only while its war has not begun at the start
            enemies = set(WAR_ATOM.findall(json.dumps(op.get("execute_on"))) or op.get("enemies") or [])
            if not snap or enemies & begun:
                continue
        missing.append("%s (%d.%d.%d)" % ((op["id"],) + when))
    if missing:
        out.append({"severity": "error", "rule": "plan.coverage", "where": "operations",
                    "message": "the full plan's operation(s) inside the cut's dates are missing: %s; carry them over "
                               "or name each in _cut.omitted with its reason" % ", ".join(missing)})
    held = {int(s) for s, r in (snap.get("states") or {}).items()
            if isinstance(r, dict) and tag and r.get("controller") == tag and str(s).isdigit()}
    have_vp = {v.get("id") for v in cut.get("vp_targets") or [] if isinstance(v, dict)}
    lost = []
    for v in full.get("vp_targets") or []:
        if not isinstance(v, dict) or v.get("id") in have_vp or v.get("id") in omitted:
            continue
        by = day(v.get("by"))
        if by is None or (stop and by > stop) or (start and by < start and (not snap or v.get("state") in held)):
            continue
        if v.get("state") in held:
            continue
        lost.append(v.get("id"))
    if lost:
        out.append({"severity": "error", "rule": "plan.coverage", "where": "vp_targets",
                    "message": "%d vp_targets row(s) of the full plan due inside the cut's dates are missing (first: %s);"
                               " carry them over or name them in _cut.omitted" % (len(lost), ", ".join(map(str, lost[:5])))})
    return out


def full_plan_path(cut, cut_path, given=None):
    if given:
        return given
    v = cut.get("_validator") if isinstance(cut.get("_validator"), dict) else {}
    rel = v.get("full_plan")
    if isinstance(rel, str) and rel and cut_path:
        return rel if os.path.isabs(rel) else os.path.join(os.path.dirname(os.path.abspath(cut_path)), rel)
    return None


def snapshot_of(cut, cut_path):
    v = cut.get("_validator") if isinstance(cut.get("_validator"), dict) else {}
    rel = v.get("start_snapshot")
    if not (isinstance(rel, str) and rel and cut_path):
        return None
    path = rel if os.path.isabs(rel) else os.path.join(os.path.dirname(os.path.abspath(cut_path)), rel)
    try:
        with open(path, encoding="utf-8") as f:
            return json.load(f)
    except (OSError, ValueError):
        return None


def findings(cut, cut_path, full_path=None):
    out = origin_findings(cut, cut_path)
    path = full_plan_path(cut, cut_path, full_path)
    if path and os.path.abspath(path) != os.path.abspath(cut_path or ""):
        try:
            with open(path, encoding="utf-8") as f:
                full = json.load(f)
        except (OSError, ValueError) as exc:
            out.append({"severity": "error", "rule": "plan.coverage", "where": "_validator.full_plan",
                        "message": "the full plan %s cannot be read: %s" % (path, exc)})
            full = None
        out += coverage_findings(cut, full, snapshot_of(cut, cut_path))
    return out
