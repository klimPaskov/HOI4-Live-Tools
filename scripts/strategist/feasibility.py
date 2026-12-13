"""Force targets against what the plan's own economy can field (the lint's forecast: training lines, manpower by
law and territory, equipment output for the templates the plan names, week by week).

For every theatre of the plan's `_layout` on its execute day: the need (attack groups + border holds + coast holds,
plus the running front's demand that day when the route scored one) against the divisions the forecast fields that
day. The result goes into the plan (`_route_feasibility`, and each theatre's `feasibility`): reachable with its
margin, or the shortfall and what the route trades for it: the first day the forecast reaches the need, the attack
groups the fielded force carries after the holds, and the attack ratio that force gives. The groups of a theatre the
economy cannot reach get `attack_divisions_reachable`, so the owners are never handed a target as if achievable.

usage: python3 feasibility.py PLAN --route ROUTE --game GAME [--out OUT]
"""
import argparse
import json
import math
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
from hoi4facts import derive  # noqa: E402


def _fmt(day):
    return derive.fmt(derive.date_of(day))


def check(plan, route, game):
    from hoi4facts import lint_plan as L, conditions as C
    lt = L.Lint(plan, game)
    tl = C.Timeline(lt)
    fc = tl.forecast()
    bt, rows = fc["by_template"], fc["rows"]

    def idx(day):
        return max(0, min(len(bt) - 1, (day - tl.start) // 7))

    def fielded(day):
        return round(sum(bt[idx(day)].values())) if bt else 0

    conc = {}
    for w in route.get("wars", []):
        wc = w.get("window_choice") or {}
        for c in wc.get("candidates") or []:
            if c.get("date") == wc.get("chosen"):
                conc[w["expected"]] = sum(x.get("divisions") or 0 for x in c.get("concurrent") or [])
    out = []
    for th in plan.get("_layout") or []:
        day = derive.day(th["execute"])
        attack = sum(g.get("attack_divisions") or 0 for g in th["groups"])
        # border holds add up; coast holds against several enemies share their states (the layout's per-state max)
        holds = sum(h.get("need_divisions") or 0 for h in th["holds"] if h.get("kind") != "coast") + \
            (th.get("coast_hold_total") or 0)
        running = conc.get(th["execute"], 0)
        need = attack + holds + running
        have = fielded(day)
        i = idx(day)
        r = {"theatre": th["id"], "date": th["execute"], "need": need,
             "need_parts": {"attack": attack, "holds": holds, "running_front": running},
             "fielded": have, "manpower_in_field": round(rows[i][2]) if rows else None,
             "limits": fc["limits"][i] if i < len(fc["limits"]) else None,
             "by_template": {k: round(v) for k, v in bt[i].items() if v > 0.5} if bt else {}}
        if have >= need:
            r["verdict"] = "reachable"
            r["margin"] = have - need
        else:
            r["verdict"] = "short"
            r["shortfall"] = need - have
            first = next((tl.start + k * 7 for k in range(i, len(bt)) if sum(bt[k].values()) >= need), None)
            free = max(0, have - holds - running)
            per = (attack / len(th["groups"])) if th["groups"] else 0
            enemy = attack  # the layout sized the attack by odds on the enemy; the ratio scales with it
            r["trades"] = {
                "date": (f"the forecast fields {need} on {_fmt(first)}" if first else
                         "the forecast never fields the need within the plan's horizon"),
                "fewer_axes": {"groups_carried": int(free // per) if per else 0, "of": len(th["groups"]),
                               "attack_divisions_carried": free},
                "lower_odds": {"attack_ratio": round(free / enemy, 2) if enemy else None,
                               "d": "the fielded force after the holds against the odds the layout asked (1.0)"},
                "template": "the limiting line per template is in `limits` (queue = training lines, cap = the "
                            "template cap, an equipment name = that equipment's output): raising it is the trade "
                            "for the production owner"}
            for g in th["groups"]:
                g["attack_divisions_reachable"] = int(math.floor(free / len(th["groups"])))
                g["reachable"] = False
        th["feasibility"] = {k: r[k] for k in r if k not in ("by_template",)}
        out.append(r)
    return {"method": "the lint's Timeline forecast of the plan (weekly fielded divisions by template; limits name "
                      "what holds each template back); supply carried on the front is not projected here",
            "theatres": out}


def main(argv=None):
    ap = argparse.ArgumentParser()
    ap.add_argument("plan")
    ap.add_argument("--route", required=True)
    ap.add_argument("--game", required=True)
    ap.add_argument("--out")
    a = ap.parse_args(argv)
    from hoi4facts.game import Game
    plan = json.load(open(a.plan, encoding="utf-8"))
    route = json.load(open(a.route, encoding="utf-8"))
    res = check(plan, route, Game(a.game, []))
    plan["_route_feasibility"] = res
    with open(a.out or a.plan, "w", encoding="utf-8") as fh:
        json.dump(plan, fh, ensure_ascii=False, indent=1)
    for r in res["theatres"]:
        print(r["theatre"], r["date"], "need", r["need"], r["need_parts"], "fielded", r["fielded"], r["verdict"],
              r.get("margin", ""), json.dumps(r.get("trades", ""))[:300])
    return 0


if __name__ == "__main__":
    sys.exit(main())
