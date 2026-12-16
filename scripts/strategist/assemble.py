#!/usr/bin/env python3
"""Assemble a campaign plan from the route's derivation (route.py) in the plan format's dated-row fields (expect, latest,
prior_source on the dated rows; assumes on goals and operations).

Two modes:
  --reference PLAN  the reference plan supplies what the route cannot yet derive (economy, research, production,
                    templates, army layout, commanders, air, navy); the route overlays what it derives: every war
                    gate gets the route's condition and expected date, every operation the route's force, axes
                    and assumptions. Every top-level section is labelled in `_route_meta.sections` as `route`,
                    `route+reference` or `reference (carried)`, so nothing carried passes as derived.
  (no reference)    a skeleton from the route alone: focus path, declarations, operations, invasions, goals and
                    checkpoints. The lint then names what is missing, which is the honest measure of the route.

Nothing here names a country: the tag comes from the route file.
"""
import argparse
import copy
import json
import os
import re
import sys

sys.path.insert(0, os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
from hoi4facts import derive  # noqa: E402


def _plus(day_str, n):
    return derive.fmt(derive.date_of(derive.day(day_str) + n))

ROUTE_SECTIONS = ("focus_path", "diplomacy", "operations", "invasions", "goals", "checkpoints")


def _wars_by_target(route):
    out = {}
    for w in route["wars"]:
        for t in w["targets"] + w.get("attacked_with", []):
            out.setdefault(t, w)
    return out


def _route_note(w):
    th = w["theatre"]
    return {"expected": w["expected"], "condition": w["condition"], "kind": w["kind"], "focus": w["focus"],
            "targets": w["targets"], "attacked_with": w.get("attacked_with", []), "joiners": w["joiners"],
            "joiners_why": w.get("joiners_why", {}),
            "force": th.get("force"), "axes": th.get("axes", [])[:4], "target_line": th.get("target_line"),
            "holds": th.get("holds", []), "border_provinces": th.get("border_provinces"),
            "enemy_divisions": th.get("enemy_divisions"), "worth": th.get("worth"),
            "sea_targets": th.get("sea_targets", []), "sea_landing_states": th.get("sea_landing_states", [])}


def _claims_for(route, kind, target):
    for row in route["rows"].get(kind, []):
        if target in (row.get("enemies") or []) or row.get("target") == target:
            return {"rests_on": row.get("_claims", []), "recheck": row.get("_claims_recheck", [])}
    return {"rests_on": [], "recheck": []}


def _f1(row, w, assumes=False, late=60):
    """The dated-row fields on a reference row: the route's date is the prior; the reference's own date, if any,
    is kept in prior_source."""
    old = row.get("expect")
    row["expect"] = w["expected"]
    row["latest"] = _plus(w["expected"], late)
    row["prior_source"] = f"route {w['kind']} via {w.get('focus') or 'closing step'}" + (f"; reference had {old}" if old else "")
    if assumes:
        joined = [f"at_war_with:{j}" for j in w.get("joiners", []) if j not in w["targets"]]
        if joined:
            row["assumes"] = sorted(set(row.get("assumes") or []) | set(joined))


JOINER_WINDOW_DAYS = 60   # the route's estimate of a war's date may run this far past a hand row's date (route LATE_DAYS)


def _accept_joiners(row, route):
    """A reference declaration accepts the joiners the route computes for its war (route.joiners_ok: the target's
    faction, guarantors, overlord and protectors, and the war's other targets), kept with its own list. A target the
    route has only as a joiner of other wars (declared on by hand) accepts the other sides of those wars that open
    by its date (a later war's bloc is not this war's). The executor's widening rule refuses a declaration that
    brings in a country outside joiners_ok."""
    t = row.get("target")
    dates = [row["expect"]] if isinstance(row.get("expect"), str) else \
        re.findall(r"date\s*>=?\s*(\d{3,4}\.\d{1,2}\.\d{1,2})", json.dumps(row.get("when")))
    by = max((derive.day(d) or 0 for d in dates), default=None)
    ws = [w for w in route.get("wars", []) if t in w.get("targets", [])][:1] or \
         [w for w in route.get("wars", []) if t in w.get("joiners", [])
          and (by is None or (derive.day(w.get("expected")) or 0) <= by + JOINER_WINDOW_DAYS)]
    if not ws or not isinstance(t, str):
        return
    from strategist.route import joiners_ok
    got = {j for w in ws for j in joiners_ok(w, t)} | {j for j in row.get("joiners_ok") or [] if isinstance(j, str)}
    if got:
        row["joiners_ok"] = sorted(got)


def with_reference(route, ref):
    plan = copy.deepcopy(ref)
    wt = _wars_by_target(route)
    covered, report, over = set(), [], {}
    for d in plan.get("diplomacy", []):
        if d.get("action") != "declare":
            continue
        _accept_joiners(d, route)
        w = wt.get(d.get("target"))
        if not w:
            report.append({"row": d.get("id"), "match": "none", "note": "reference declaration the route does not derive"})
            continue
        over[d.get("id")] = {"expect": w["expected"], "condition": w["condition"], "kind": w["kind"],
                             "joiners": w["joiners"], "claims": _claims_for(route, "diplomacy", d.get("target"))}
        _f1(d, w)
        covered.add(id(w))
        report.append({"row": d.get("id"), "match": w["focus"], "expect": w["expected"]})
    for op in plan.get("operations", []):
        ws = [wt[e] for e in op.get("enemies", []) if e in wt]
        if not ws:
            report.append({"row": op.get("id"), "match": "none", "note": "reference operation the route does not derive"})
            continue
        w = ws[0]
        over[op.get("id")] = dict(_route_note(w), claims=_claims_for(route, "operations", w["targets"][0]))
        _f1(op, w, assumes=True)
        covered.add(id(w))
        report.append({"row": op.get("id"), "match": w["focus"] or w["kind"], "expect": w["expected"]})
    # owners the route predicts by the war day (a treaty's claims passing to the claimant) become the operation's
    # own assumptions, so the lint checks its lines under them and the planner re-plans when one breaks
    moved = {}
    for a in route.get("assumptions", []):
        m = re.match(r"treaty_([a-z0-9]{3})_takes_claims$", str(a.get("id")))
        if m:
            for st in a.get("states") or []:
                moved[st] = m.group(1).upper()
    for op in plan.get("operations", []):
        drawn = set()
        for blk in [op] + list(op.get("formations") or []):
            off = blk.get("offensive") if isinstance(blk.get("offensive"), dict) else {}
            drawn |= set(off.get("axis") or []) | set(off.get("target_line") or [])
        add = sorted(f"owner:{st} == {moved[st]}" for st in drawn if moved.get(st) in set(op.get("enemies") or []))
        if add:
            op["assumes"] = sorted(set(op.get("assumes") or []) | set(add))
            op["prior_source"] = (op.get("prior_source") or "") + "; assumes the treaty's claims pass before the war day (route W4)"
    # expect/latest/prior_source sit on the rows; the rest of the overlay beside them
    plan["_route_rows"] = over
    unplaced = [_route_note(w) for w in route["wars"] if id(w) not in covered]
    plan["_route_unplaced_wars"] = unplaced
    plan["_route_focus_schedule"] = [r for r in route["path"] if r.get("id")][:200]
    plan["_route_open_goals"] = route.get("after", [])
    # research the route needs by a date (the invasion caps of a landing): kept where the reference already
    # starts it early enough, otherwise a dated block of its own ahead of the year's blocks
    rp = plan.setdefault("research_path", [])
    checks = []
    for need in route["rows"].get("_research_needs", []):
        lat = derive.day(need["latest_start"])
        where = None
        for i, b in enumerate(rp):
            if need["tech"] in (b.get("techs") or []):
                nb = derive.day(b["not_before"]) if b.get("not_before") else derive.day(f"{b.get('year') or 1936}.1.1")
                where = (i, nb)
                break
        if where and where[1] <= lat:
            checks.append({"tech": need["tech"], "theatre": need["theatre"], "kept": f"research_path[{where[0]}]",
                           "latest_start": need["latest_start"], "done_by": need["done_by"]})
            continue
        if where:
            rp[where[0]]["techs"] = [t for t in rp[where[0]]["techs"] if t != need["tech"]]
        y = derive.date_of(lat)[0]
        pos = next((i for i, b in enumerate(rp) if (b.get("year") or 0) >= y), len(rp))
        rp.insert(pos, {"year": y, "not_before": need["latest_start"].replace(".0", "."), "techs": need["chain"],
                        "why": f"route: {need['theatre']} needs {need['tech']} by {need['done_by']} (invasion caps +"
                               f"{need['adds']['division_cap']:g} divisions an order, +{need['adds']['plan_cap']:g} orders); "
                               f"{need['days']} days on one slot"})
        checks.append({"tech": need["tech"], "theatre": need["theatre"], "inserted": f"research_path[{pos}]",
                       "latest_start": need["latest_start"], "done_by": need["done_by"]})
    plan["_route_research_checks"] = checks
    plan["_route_invasion_waves"] = {th["id"]: th["waves"] for th in route.get("layout", []) if th.get("waves")}
    # underscore sections something reads (lint, FAIR guard, executor, owners, this tool); the rest are working
    # notes of earlier edits (fix labels, logs) that nothing reads: they leave the plan the stream shows
    read = {"_comment", "_coverage", "_fair", "_inert", "_meta", "_rules", "_validator", "_waiting_family"}
    read |= {"_layout", "_targets", "_weights"}
    plan["_route_meta_dropped_notes"] = sorted(k for k in plan if k.startswith("_") and k not in read
                                               and not k.startswith("_route"))
    for k in plan["_route_meta_dropped_notes"]:
        plan.pop(k, None)
    v = plan.setdefault("_validator", {})
    v["tag"], v["start_date"] = route["tag"], route["date"]     # the lint starts where the route started
    plan["_layout"] = route.get("layout", [])     # the allocator's prior: theatres, groups, holds, force targets
    # the route's later focuses extend the fallback list (bypassed focuses take no slot time, so the reference
    # list can run out before the horizon): appended after the reference's own, in the route's order
    listed = set(plan.get("focus_path") or []) | set(plan.get("focus_fallback") or [])
    more = []
    for x in route["path"]:
        if x.get("id") and x["id"] not in listed and not x.get("bypassed") and not set(x.get("exclusive") or []) & listed:
            more.append(x["id"])
            listed.add(x["id"])
    if more and isinstance(plan.get("focus_fallback"), list):
        plan["focus_fallback"] = plan["focus_fallback"] + more
    plan["_targets"] = route.get("targets", [])      # becomes `targets` / `weights` once the schema takes them
    plan["_weights"] = route.get("weights", {})
    plan["_route_decision_wars"] = route.get("decision_wars", [])
    sections = {}
    for k in plan:
        if k.startswith("_"):
            continue
        if k in ("diplomacy", "operations"):
            sections[k] = ("route+reference (route in _route_rows: condition, expected date, force, axes, assumptions, "
                           "claim ids; reference: the rows and formations)")
        elif k in ("invasions", "goals", "checkpoints", "focus_path"):
            sections[k] = "reference rows, route dates where matched (prior)"
        else:
            sections[k] = ("prior from the reference plan: the slot and pool owners value the game's options against "
                           "_targets/_weights; a row here only raises an option's value")
    plan["_route_decisions"] = {"levers": route.get("levers", []), "dated": route.get("dated", []),
                                "directives": route.get("directives", []),
                                "sea_windows": [w.get("window_choice") for w in route["wars"] if w.get("window_choice")]}
    plan["_route_meta"] = {"knowledge": (route.get("sources") or {}).get("knowledge"), "route_file": route.get("_file"), "frame": route.get("frame_source"),
                           "sources": route.get("sources"), "sections": sections, "match": report,
                           "judgement": {k: v.get("status", "default") if isinstance(v, dict) else v
                                         for k, v in (route.get("judgement") or {}).items()}}
    return plan


def _strip(rows, over):
    out = []
    for row in rows:
        row = dict(row)
        extra = {k: row.pop(k) for k in list(row) if k.startswith("_")}
        if extra:
            over[row.get("id")] = extra
        out.append(row)
    return out


def _dated(rows, route):
    """Declarations of a war a directive dated: the directive's date joins the row's gate (the route kept the war
    on that date; the FAIR timing rules read the date atom)."""
    dated = {d.get("focus"): d.get("set") for d in route.get("dated") or [] if d.get("set")}
    out = []
    for row in rows:
        row = dict(row)
        foc = next((a.split(":", 1)[1] for a in _atoms(row.get("when")) if a.startswith("focus_completed:")), None)
        if row.get("action") == "declare" and foc in dated:
            row["when"] = {"all": [f"date >= {dated[foc]}", row["when"]]}
        out.append(row)
    return out


def _atoms(w):
    if isinstance(w, str):
        return [w]
    if isinstance(w, dict):
        return [a for v in w.values() for a in _atoms(v)]
    if isinstance(w, list):
        return [a for v in w for a in _atoms(v)]
    return []


def skeleton(route):
    over = {}
    r = {k: _strip(v, over) if isinstance(v, list) else v for k, v in route["rows"].items()}
    plan = {"_validator": {"tag": route["tag"], "start_date": route["date"], "priors": "owner_decides",
                           "completed_focuses": route.get("done_at_start", [])},
            # bypassed focuses stay listed: taking one completes it at once (the game's bypass), and the lint's
            # focus model needs them done for what follows
            "focus_path": [x["id"] for x in route["path"] if x.get("id")],
            "manage": {},
            "diplomacy": _dated(r.get("diplomacy", []), route),

            "_layout": route.get("layout", []),
            "goals": r.get("goals", []),
            "checkpoints": [{"id": f"cp_{w['focus'] or w['targets'][0].lower()}", "by": w["expected"],
                             "must": [w["condition"]] if w["focus"] else [f"at_war_with:{w['targets'][0]}"],
                             "else": "revise", "why": f"route: {w['kind']}"} for w in route["wars"]],
            "_route_rows": over,
            "_targets": route.get("targets", []), "_weights": route.get("weights", {}),
            "_route_open_goals": route.get("after", []), "_route_decision_wars": route.get("decision_wars", []),
            "_route_meta": {"frame": route.get("frame_source"), "sources": route.get("sources"),
                            "directives": route.get("directives", []), "dated": route.get("dated", []),
                            "sections": {k: "route" for k in ROUTE_SECTIONS},
                            "operations": r.get("operations", []), "invasions": r.get("invasions", []),
                            "force_design_wars": r.get("force_design_wars", []),
                            "missing": "left out on purpose (plan as prior): the owners decide production, research, "
                                       "politics, construction, doctrines, decisions; operations are the unit lane's "
                                       "(their route rows lack formations, kept here with the invasions and force_design wars, which lack "
                                       "armies, ports and the land table); templates, training, designs, "
                                       "army layout, navy and trade have no owner yet (lint --skeleton lists them)"}}
    return plan


def readiness_timing(plan, game_dir, mods=()):
    """Every follow-on declaration (its condition waits for an earlier enemy's capitulation) goes when it is ready:
    the copied date floor becomes `latest`, a war-goal focus gate becomes the war goal, `expect` is the earlier war's
    planned end plus the preparation lead; every operation executes on its own enemies' war (AU9 F1, F7)."""
    sys.path.insert(0, os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__)))))
    from hoi4_live.planner import readiness
    follow = {d.get("target") for d in plan.get("diplomacy", []) if isinstance(d, dict) and d.get("action") == "declare"
              and "capitulated:" in json.dumps(d.get("when"))}
    plan, changes = readiness.apply(plan, game_dir, mods, targets=follow or {None})
    plan.setdefault("_route_meta", {})["readiness"] = changes
    return plan


def main(argv=None):
    ap = argparse.ArgumentParser()
    ap.add_argument("route")
    ap.add_argument("--reference")
    ap.add_argument("--out", required=True)
    ap.add_argument("--validator-from", help="copy the _validator facts (dlcs, mode, history file) of this plan")
    ap.add_argument("--game", help="game folder: declarations and operations get readiness timing "
                                   "(hoi4_live.planner.readiness: no copied date floor, the war goal as the gate)")
    ap.add_argument("--mod", action="append", default=[])
    a = ap.parse_args(argv)
    route = json.load(open(a.route))
    route["_file"] = a.route
    plan = with_reference(route, json.load(open(a.reference))) if a.reference else skeleton(route)
    if a.validator_from:
        # the start's own facts (dlcs, mode, history file, game version) from another plan of the same start
        v = json.load(open(a.validator_from)).get("_validator") or {}
        for k, x in v.items():
            plan["_validator"].setdefault(k, x)
    if a.game:
        plan = readiness_timing(plan, a.game, a.mod)
    json.dump(plan, open(a.out, "w"), indent=1, ensure_ascii=False)
    m = plan["_route_meta"]
    print(json.dumps({"out": a.out, "match": m.get("match"), "unplaced": [
        (w["focus"], w["targets"], w["expected"]) for w in plan.get("_route_unplaced_wars", [])]}, ensure_ascii=False))


if __name__ == "__main__":
    sys.exit(main())
