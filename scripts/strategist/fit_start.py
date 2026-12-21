"""Fit a plan assembled on a reference written for another start to the route's start (e.g. the game's 1939 start).

What the route derives replaces the reference: the focus path (the route's own schedule for this start, bypassed and
history-unlocked focuses included), the horizons (cut at the start), the declarations' dates (route wars, matched by
target). What the route cannot derive for this start stays a prior only while the start can still meet it: a prior
row the lint shows unreachable from this start (a law or adviser the start already holds or cannot afford, a
decision that never opens, a production removal of an item already done, an air or XP spend the start cannot pay)
is dropped and listed in `_route_meta.fit_start.dropped`, so the slot owners choose there instead. Route rows are
never dropped: their errors stay and are reported.

usage: python3 fit_start.py PLAN ROUTE --game GAME [--out OUT] [--rounds N]
"""
import argparse
import json
import os
import re
import sys

sys.path.insert(0, os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
from hoi4facts import derive  # noqa: E402

# sections whose rows are priors from the reference: a row the start cannot meet may go
PRUNABLE = {"politics", "politics_auto.order", "decision_rules", "decisions", "air_plan", "production",
            "xp_budget.army", "xp_budget.air", "xp_budget.navy", "research_path", "construction_plan", "event_options",
            "templates", "training", "designs", "doctrines"}
ROW = re.compile(r"^([a-z_]+(?:\.[a-z_]+)?)\[(\d+)\]")


def _get(plan, dotted):
    cur = plan
    for part in dotted.split("."):
        if not isinstance(cur, dict):
            return None
        cur = cur.get(part)
    return cur


def derive_from_route(plan, route, focus=True):
    out = {}
    start = route["date"]
    # focus path: the route's schedule for this start, in order (bypassed and unlocked ones are done already)
    # the reference's order is kept (the lint's focus model was tuned on it); what the start already holds goes:
    # history-completed or unlocked focuses (not in the route's schedule) and those the route found bypassed
    sched = {r["id"] for r in route["path"] if r.get("id") and not r.get("bypassed")}
    byp = {r["id"] for r in route["path"] if r.get("id") and r.get("bypassed")}
    fp = (plan.get("focus_path") or []) if focus else []
    keep = [f for f in fp if isinstance(f, str) and f in sched and f not in byp]
    gone = [f for f in fp if isinstance(f, str) and f not in keep]
    if fp:
        plan["focus_path"] = keep + [f for f in fp if not isinstance(f, str)]
        out["focus_path"] = {"kept": len(keep), "dropped_done_at_start": gone}
    # horizons cut at the start
    hz = []
    for h in plan.get("horizons") or []:
        if h.get("until") and derive.day(h["until"]) <= derive.day(start):
            continue
        h = dict(h)
        if derive.day(h.get("from") or start) < derive.day(start):
            h["from"] = start
        hz.append(h)
    if hz:
        plan["horizons"] = hz
        out["horizons"] = f"{len(hz)} kept, the first from {start}"
    # declarations dated by the route's wars (by target)
    when = {}
    for w in route["wars"]:
        if w["kind"].startswith("demand") or "sea" in w["kind"]:
            continue
        for t in w["targets"]:
            when.setdefault(t, w)
    moved = []
    for d in plan.get("diplomacy") or []:
        if d.get("action") != "declare" or d.get("target") not in when:
            continue
        w = when[d["target"]]
        cond = f"date >= {w['expected']}" if not w.get("focus") else {"all": [f"date >= {w['expected']}",
                                                                                f"focus_completed:{w['focus']}"]}
        d["when"], d["expect"] = cond, w["expected"]
        d["latest"] = derive.fmt(derive.date_of(derive.day(w["expected"]) + 60))
        d["prior_source"] = "route war for this start"
        moved.append(d["id"])
    out["declarations"] = moved
    return out


def lint_errors(plan, game):
    from hoi4facts import lint_plan as L
    r = L.lint(plan, game)
    return [f for f in r["findings"] if f["severity"] == "error"]


def prune(plan, game, rounds=6):
    dropped = []
    errs = lint_errors(plan, game)
    for _ in range(rounds):
        hits = {}
        for f in errs:
            m = ROW.match(f.get("where") or "")
            if m and m.group(1) in PRUNABLE:
                hits.setdefault(m.group(1), {})[int(m.group(2))] = f
        if not hits:
            break
        for sec, rows in hits.items():
            arr = _get(plan, sec)
            if not isinstance(arr, list):
                continue
            for i in sorted(rows, reverse=True):
                if i < len(arr):
                    row = arr.pop(i)
                    dropped.append({"section": sec, "id": row.get("id") or row.get("equipment") or row.get("decision")
                                    or row.get("idea") or str(row)[:60] if isinstance(row, dict) else str(row)[:60],
                                    "rule": rows[i]["rule"], "why": rows[i]["message"][:240]})
        errs = lint_errors(plan, game)
    return dropped, errs


def main(argv=None):
    ap = argparse.ArgumentParser()
    ap.add_argument("plan")
    ap.add_argument("route")
    ap.add_argument("--game", required=True)
    ap.add_argument("--out")
    ap.add_argument("--rounds", type=int, default=6)
    ap.add_argument("--keep-focus-path", action="store_true", help="leave the reference focus path as it is")
    a = ap.parse_args(argv)
    from hoi4facts.game import Game
    plan = json.load(open(a.plan, encoding="utf-8"))
    route = json.load(open(a.route, encoding="utf-8"))
    game = Game(a.game, [])
    derived = derive_from_route(plan, route, not a.keep_focus_path)
    dropped, errs = prune(plan, game, a.rounds)
    meta = plan.setdefault("_route_meta", {})
    meta["fit_start"] = {"start": route["date"], "derived": derived, "dropped": dropped,
                         "open_errors": [{"rule": f["rule"], "where": f["where"], "message": f["message"][:300]}
                                         for f in errs]}
    with open(a.out or a.plan, "w", encoding="utf-8") as fh:
        json.dump(plan, fh, ensure_ascii=False, indent=1)
    print(json.dumps({"derived": derived, "dropped": len(dropped), "errors": len(errs)}))
    return 0


if __name__ == "__main__":
    sys.exit(main())
