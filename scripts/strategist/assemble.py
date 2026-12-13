#!/usr/bin/env python3
"""Assemble a campaign plan from the route's derivation (route.py) in the format the lint accepts today.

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
import sys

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


def with_reference(route, ref):
    plan = copy.deepcopy(ref)
    wt = _wars_by_target(route)
    covered, report, over = set(), [], {}
    for d in plan.get("diplomacy", []):
        if d.get("action") != "declare":
            continue
        w = wt.get(d.get("target"))
        if not w:
            report.append({"row": d.get("id"), "match": "none", "note": "reference declaration the route does not derive"})
            continue
        over[d.get("id")] = {"expect": w["expected"], "condition": w["condition"], "kind": w["kind"],
                             "joiners": w["joiners"], "claims": _claims_for(route, "diplomacy", d.get("target"))}
        covered.add(id(w))
        report.append({"row": d.get("id"), "match": w["focus"], "expect": w["expected"]})
    for op in plan.get("operations", []):
        ws = [wt[e] for e in op.get("enemies", []) if e in wt]
        if not ws:
            report.append({"row": op.get("id"), "match": "none", "note": "reference operation the route does not derive"})
            continue
        w = ws[0]
        over[op.get("id")] = dict(_route_note(w), claims=_claims_for(route, "operations", w["targets"][0]))
        covered.add(id(w))
        report.append({"row": op.get("id"), "match": w["focus"] or w["kind"], "expect": w["expected"]})
    # today's schema takes no extra keys on rows: the overlay sits beside them, keyed by row id (FORMAT-NEEDS F1)
    plan["_route_rows"] = over
    unplaced = [_route_note(w) for w in route["wars"] if id(w) not in covered]
    plan["_route_unplaced_wars"] = unplaced
    plan["_route_focus_schedule"] = [r for r in route["path"] if r.get("id")][:200]
    plan["_route_open_goals"] = route.get("after", [])
    plan["_route_decision_wars"] = route.get("decision_wars", [])
    sections = {}
    for k in plan:
        if k.startswith("_"):
            continue
        if k in ("diplomacy", "operations"):
            sections[k] = ("route+reference (route in _route_rows: condition, expected date, force, axes, assumptions, "
                           "claim ids; reference: the rows and formations)")
        else:
            sections[k] = "reference (carried)"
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


def skeleton(route):
    over = {}
    r = {k: _strip(v, over) if isinstance(v, list) else v for k, v in route["rows"].items()}
    plan = {"tag": route["tag"], "start": route["date"],
            "focus_path": [x["id"] for x in route["path"] if x.get("id")],
            "diplomacy": r.get("diplomacy", []), "operations": r.get("operations", []),
            "invasions": r.get("invasions", []), "goals": r.get("goals", []),
            "checkpoints": [{"id": f"cp_{w['focus'] or w['targets'][0].lower()}", "by": w["expected"],
                             "must": [w["condition"]] if w["focus"] else [f"at_war_with:{w['targets'][0]}"],
                             "else": "revise", "why": f"route: {w['kind']}"} for w in route["wars"]],
            "_route_rows": over,
            "_route_open_goals": route.get("after", []), "_route_decision_wars": route.get("decision_wars", []),
            "_route_meta": {"frame": route.get("frame_source"), "sources": route.get("sources"),
                            "sections": {k: "route" for k in ROUTE_SECTIONS},
                            "missing": "economy, research, production, templates, army layout, commanders, air, navy: "
                                       "the route does not derive them yet"}}
    return plan


def main(argv=None):
    ap = argparse.ArgumentParser()
    ap.add_argument("route")
    ap.add_argument("--reference")
    ap.add_argument("--out", required=True)
    a = ap.parse_args(argv)
    route = json.load(open(a.route))
    route["_file"] = a.route
    plan = with_reference(route, json.load(open(a.reference))) if a.reference else skeleton(route)
    json.dump(plan, open(a.out, "w"), indent=1, ensure_ascii=False)
    m = plan["_route_meta"]
    print(json.dumps({"out": a.out, "match": m.get("match"), "unplaced": [
        (w["focus"], w["targets"], w["expected"]) for w in plan.get("_route_unplaced_wars", [])]}, ensure_ascii=False))


if __name__ == "__main__":
    sys.exit(main())
