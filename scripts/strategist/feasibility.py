"""Force targets against what the plan's own economy can field, by combat power where it decides.

Rulings (coordinator 10, 13 Dec): R1 need = the hold need on the whole line + ONE decisive package at a time sized
for local odds (plus the force that mans the widened line behind it), axes in sequence when the force does not
allow them at once; divisions counted by what the combat model gives each template. R2 allies on the shared front
and garrison templates on the coasts are counted. R3 the supply side is a lever: what holds each template back
(training queue, cap, an equipment line, manpower) is turned into a dated target for the owners. R4 only what is
still short after R1-R3 is traded, as sequence and timing under the fixed dates, never as lower odds.

The need function is the unit lane's (strategist/need.py restates native/src/exec_units/odds.rs and front.rs):
- a segment = frontage_default contact provinces; its hold need = max(per_province x frontage,
  defenders_needed(enemy on it, the hold template, entrenched, hold_confidence));
- a break-in = attackers_needed(enemy on the segment, the best attack template, planned and with the air share
  the route's air target asks, attack_confidence); a package = two break-ins (the two arms of an encirclement);
- the widened line = per_province x (contact provinces at the route's target line - at the start line), the
  line divisions that follow the package (the lane's floor need there).
Differences from the lane, stated: the lane spreads the enemy it reads; here the enemy estimate (route, with
band) is spread evenly over our and the allies' contact provinces. The lane's hold need uses Fighter::infantry;
here the hold fighter is the plan's main line template with its class (the lane's TemplateBook reads the same
classes from `units.templates`, written by this tool).

usage: python3 feasibility.py PLAN --route ROUTE --game GAME [--out OUT] [--no-levers]
"""
import argparse
import copy
import json
import math
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
from hoi4facts import derive  # noqa: E402
from strategist import need as N  # noqa: E402

MONTHLY_LOSS_SHARE = 0.15   # the lint's politics.unneeded_conscription assumption (lint_plan.MONTHLY_LOSS_SHARE)
QUEUE_STEPS = (1.5, 2.0, 3.0)


def record_bound(game_dir_hint=None):
    """The decisive confidence: the best one-sided 80% lower bound of the engine record (native/src/sim/odds.rs
    ENGINE_RECORD, the 'breaks' column; model API risk rule: decisive operations are sized at the record's best
    bound, the band counts against us). Read from the source next to this checkout; the API's 0.87 otherwise."""
    src = os.path.join(os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__)))),
                       "native", "src", "sim", "odds.rs")
    try:
        import re
        txt = open(src, encoding="utf-8").read()
        body = txt[txt.index("ENGINE_RECORD"):]
        return max(float(x) for x in re.findall(r"breaks: \(\d+, \d+, ([0-9.]+)\)", body[:2000]))
    except (OSError, ValueError):
        return 0.87


def _fmt(day):
    return derive.fmt(derive.date_of(day))


class Ctx:
    def __init__(self, plan, game):
        from hoi4facts import lint_plan as L, conditions as C, lint_firepower as FP, divstats as ds
        self.L, self.C, self.FP, self.ds = L, C, FP, ds
        self.plan, self.game = plan, game
        self.lt = L.Lint(plan, game)
        self.tl = C.Timeline(self.lt)
        self.fc = self.tl.forecast()
        self.data = FP.data_of(self.lt)
        self.rules = N.rules_from(self.lt.define)
        self.front = N.front_params(plan)
        self.planning = self.lt.define("PLANNING_MAX", 0.3)

    def idx(self, day):
        bt = self.fc["by_template"]
        return max(0, min(len(bt) - 1, (day - self.tl.start) // 7))

    def army(self, day):
        return {k: v for k, v in self.fc["by_template"][self.idx(day)].items() if v > 0.5} if self.fc["by_template"] else {}

    def enemy_ref(self, tag, day):
        FP, ds = self.FP, self.ds
        yr = derive.date_of(day)[0]
        techs = set(FP.techs_on(self.lt, tag, day)) | {t for t, v in self.game.techs().items()
                                                        if isinstance(v.get("year"), int) and v["year"] <= yr}
        name, units = FP.enemy_main(self.lt, tag)
        if not units:
            return None, None
        s = FP.stats(self.data, units, FP.equipment_on(self.lt, self.data, tag, techs, day),
                     ds.factors(self.data, techs, FP.doctrines_of(self.lt, tag)))
        return name, s

    def classes(self, day, ref):
        """{template: classes} of the templates fielded on day against the enemy reference (None: lane default)."""
        FP, ds = self.FP, self.ds
        techs = FP.techs_on(self.lt, self.lt.tag, day)
        eq = FP.equipment_on(self.lt, self.data, self.lt.tag, techs, day)
        mods = ds.factors(self.data, techs, FP.doctrines_of(self.lt, self.lt.tag))
        out = {}
        for t in self.army(day):
            s = FP.stats(self.data, self.tl.template_units(t), eq, mods) if ref else None
            if s and s.get("width"):
                c = N.classes(s, ref)
                c["fast"] = (s.get("speed") or 0) > 5.0 or s.get("hardness", 0) > 0.3
                c["ic"] = None
                out[t] = c
            else:
                out[t] = {"attack": 1.0, "defence": 1.0, "breakthrough": 1.0, "width": 20.0, "fast": False,
                          "default": "no stats for this template: the lane's default facts"}
        return out


def _allies(route, world, mp, enemy_tags, war_day, plan):
    """Countries on the shared front: their divisions at the war day (route growth with band), their contact
    provinces with the enemy, and how they come in: a plan row (invite_to_faction / call_to_arms dated before the
    war), the route's faction records, or reachable (AI alliance intent toward us, the lever to write)."""
    from strategist import route as R
    me = route["tag"]
    owner = {s: r["owner"] for s, r in mp.states.items()}
    enemy = {s for s, o in owner.items() if o in enemy_tags}
    rows = {}
    for d in plan.get("diplomacy") or []:
        if d.get("action") in ("invite_to_faction", "call_to_arms") and isinstance(d.get("target"), str):
            rows.setdefault(d["target"], []).append(d["id"])
    members = {r["member"] for r in route.get("factions") or [] if derive.day(r["expected"]) <= war_day}
    intent = set(R.likely_allies(world, me))
    out = []
    near = sorted({owner[n] for s in enemy for n in mp.nb(s) if owner.get(n) not in enemy_tags and owner.get(n) != me})
    for t in near:
        theirs = {s for s, o in owner.items() if o == t}
        a, _ = mp.border_provinces(theirs, enemy)
        if not a:
            continue
        how = "member (route)" if t in members else ("plan row " + ", ".join(rows[t]) if t in rows else
                                                       ("reachable: AI alliance intent toward us" if t in intent else None))
        if how is None:
            continue
        g = R.divisions_at(world, t, war_day)
        out.append({"tag": t, "how": how, "contact_provinces": len(a), "divisions": g,
                    "counted": "est" if not how.startswith("reachable") else "high band only"})
    return out


def _manpower(ctx, day, fielded_mp):
    """Recruitable manpower by the highest conscription law the plan allows (manage.conscription_laws or its
    politics rows) on the start territory, against the forecast's manpower in the field plus two months' losses."""
    lt, w = ctx.lt, ctx.lt.world
    laws = w.laws(lt.tag)
    cat, ladder = None, []
    for c, row in laws.items():
        opts = sorted((w.modifier_value(o["id"], "conscription"), o["id"]) for o in row["options"]
                      if isinstance(w.modifier_value(o["id"], "conscription"), (int, float)))
        if len(opts) > len(ladder):
            cat, ladder = c, opts
    if not ladder:
        return None
    share = {k: v for v, k in ladder}
    named = [x.get("idea") for x in lt.list_of("politics")] + list((lt.plan.get("manage") or {}).get("conscription_laws") or [])
    allowed = [k for k in named if k in share] or [laws[cat]["current"]]
    best = max(allowed, key=lambda k: share[k])
    mods = derive.idea_modifiers(lt.game)
    ideas = [f["v"] for f in w.country(lt.tag)["ideas"]]
    other = sum(mods.get(i, {}).get("conscription", 0.0) for i in ideas if i != laws[cat]["current"])
    factor = sum(mods.get(i, {}).get("conscription_factor", 0.0) for i in ideas)
    noncore = lt.define("LOCAL_MANPOWER_ACCESSIBLE_NON_CORE_FACTOR", 0.02)
    pop = sum(r["manpower"] * (1.0 if lt.tag in r["cores"] else noncore) for r in w.states().values() if r["owner"] == lt.tag)
    rec = {k: pop * (other + v) * (1 + factor) for k, v in share.items()}
    need = fielded_mp * (1 + 2 * MONTHLY_LOSS_SHARE)
    nxt = next((k for v, k in ladder if rec[k] >= need), None)
    return {"law": best, "recruitable": round(rec[best]), "in_field_plus_two_months_losses": round(need),
            "ok": rec[best] >= need, "law_needed": nxt,
            "d": "start territory (conquests add 2% of non-core population): a floor"}


def theatre_need(ctx, th, war, route, world, mp):
    day = derive.day(th["execute"])
    wt = war.get("theatre") or {}
    enemy_tags = war["targets"]
    per = wt.get("per_enemy") or {}
    E = {k: sum((x.get("divisions") or {}).get(k, 0) for x in per.values()) for k in ("est", "low", "high")}
    main = max(per, key=lambda t: (per[t].get("divisions") or {}).get("est", 0)) if per else enemy_tags[0]
    ref_name, ref = ctx.enemy_ref(main, day)
    cls = ctx.classes(day, ref)
    army = ctx.army(day)
    fp, r = ctx.front, ctx.rules
    allies = _allies(route, world, mp, set(enemy_tags), day, ctx.plan)
    F_own = wt.get("own_border_provinces") or 0
    F_ally = sum(a["contact_provinces"] for a in allies if a["counted"] == "est")
    F_ally_hi = sum(a["contact_provinces"] for a in allies)
    out = {"theatre": th["id"], "date": th["execute"], "enemy": {"tags": enemy_tags, "divisions": E, "reference": ref_name},
           "allies": allies, "classes": cls}
    # hold template: the most numerous template (the line); attack template: the best attack class fielded
    line = max(army, key=lambda t: army[t]) if army else None
    att_t = max((t for t in army if cls[t].get("attack")), key=lambda t: (cls[t]["attack"], army[t]), default=None)
    holds_other = sum(h.get("need_divisions") or 0 for h in th["holds"] if h.get("kind") != "coast")
    coast = th.get("coast_hold_total") or 0
    land = bool(F_own)
    hold_line = package = widen = 0
    seg = {}
    if land and line:
        nseg = max(1, math.ceil(F_own / fp["frontage_default"]))
        fr = F_own / nseg
        hf = N.fighter(cls[line]["defence"], cls[line]["width"])
        e_seg = {k: E[k] * F_own / (F_own + (F_ally if k != "high" else F_ally_hi)) / nseg for k in E}
        h = {k: N.segment_hold_need(e_seg[k], fr, hf, r, fp) for k in e_seg}
        hold_line = h["est"] * nseg
        af = N.fighter(cls[att_t]["attack"], cls[att_t]["width"]) if att_t else None
        g = N.ground(planning=ctx.planning, air_share=_air_share(route, war), frontage=fp["frontage_default"],
                     entrenched=fp["entrenched"])
        foes = [N.fighter(fp["enemy_class"])] * max(0, int(round(e_seg["est"] * fp["frontage_default"] / fr)))
        room = N.width_room(fp["frontage_default"], r, cls[att_t]["width"]) if att_t else 0
        conf = max(fp["attack_confidence"], record_bound())
        n_break = N.attackers_needed(foes, af, g, r, conf, room) if af else None
        breaks = n_break is not None and n_break <= room
        package = 2 * n_break if breaks else None
        widen = _widened(mp, wt, set(enemy_tags), fp)
        seg = {"segments": nseg, "frontage": round(fr, 2), "enemy_per_segment": {k: round(v, 1) for k, v in e_seg.items()},
               "hold_per_segment": h, "hold_template": line, "attack_template": att_t,
               "break_in": {"divisions": n_break if breaks else None, "width_room": room, "breaks": breaks,
                            "confidence": conf,
                            "ground": {k: g[k] for k in ("planning", "air_share", "frontage", "entrenched")},
                            "odds_at_size": round(N.closed_form([af] * min(room, n_break), foes, g, r)["p"], 3) if af else None}}
    out["line"] = seg
    out["need"] = {"hold_line": hold_line, "holds_other_borders": holds_other, "coast": coast,
                   "package": package, "widened_line": widen}
    # supply side in combat terms: attack template divisions for packages, the rest for holds (cheapest on coasts)
    n_att = round(army.get(att_t, 0)) if att_t else 0
    packages_at_once = (n_att // package) if package else 0
    holders = {t: n for t, n in army.items() if t != att_t}
    head = round(sum(holders.values()))
    power = round(sum(n * cls[t]["defence"] for t, n in holders.items()), 1)
    line_cls = cls[line]["defence"] if line else 1.0
    # a sea theatre's landing waves are line divisions too (the route's invasion caps size the first wave)
    landing = ((th.get("waves") or {}).get("first_wave") or {}).get("divisions") or 0
    out["need"]["landing_first_wave"] = landing
    hold_heads = hold_line + holds_other + coast + widen + landing
    spare_heads = head - hold_heads
    axes = len(th["groups"])
    out["fielded"] = {"divisions": round(sum(army.values())), "by_template": {t: round(n) for t, n in army.items()},
                      "attack_template_divisions": n_att, "holders": head,
                      "hold_power_line_equivalents": round(power / max(line_cls, 1e-6), 1),
                      "manpower_in_field": round(ctx.fc["rows"][ctx.idx(day)][2]) if ctx.fc["rows"] else None,
                      "limits": ctx.fc["limits"][ctx.idx(day)] if ctx.fc["limits"] else {}}
    out["manpower"] = _manpower(ctx, day, out["fielded"]["manpower_in_field"] or 0)
    short = []
    if land and package is None:
        short.append("break_in")
    if land and package and packages_at_once < 1:
        short.append("package")
    if spare_heads < 0:
        short.append("holds")
    if out["manpower"] and not out["manpower"]["ok"]:
        short.append("manpower")
    out["axes"] = {"groups": axes, "packages_at_once": packages_at_once,
                   "sequence": (f"{min(axes, packages_at_once)} axes at once, {axes} in {math.ceil(axes / packages_at_once)} "
                                "waves" if packages_at_once else "no package")}
    out["margin"] = {"holders_spare": spare_heads, "attack_spare": n_att - (package or 0) * min(axes, max(1, packages_at_once))}
    out["verdict"] = "reachable" if not short else "short: " + ", ".join(short)
    return out


def _air_share(route, war):
    """The air superiority the route asks over the theatre (its force.air targets), else contested (None)."""
    vals = [t["need"].get("superiority") for t in route.get("targets") or []
            if t.get("kind") == "force.air" and t.get("war") == war.get("focus") and t["need"].get("superiority")]
    return max(vals) if vals else None


def _widened(mp, wt, enemy_tags, fp):
    """per_province x (contact provinces of the route's target line onward - of the start line)."""
    ring = set(wt.get("target_line") or [])
    front = set(wt.get("front_states") or [])
    if not ring or not front:
        return 0
    owner = {s: r["owner"] for s, r in mp.states.items()}
    enemy = {s for s, o in owner.items() if o in enemy_tags}
    dist = mp.bfs(front, enemy)
    depth = wt.get("line_depth") or 0
    deeper = {s for s, d in dist.items() if d > depth}
    a, _ = mp.border_provinces(ring, deeper)
    return max(0, math.ceil(fp["per_province"] * (len(a) - (wt.get("own_border_provinces") or 0))))


def levers(plan, game, th_out, short_day, need_more, template):
    """R3: the training queue of `template` raised from the start until the forecast fields `need_more` more by
    short_day; then what holds it (an equipment line: the military factories that close it; manpower: the law)."""
    base = Ctx(plan, game)
    i = base.idx(short_day)
    have = base.fc["by_template"][i].get(template, 0)
    trials = []
    for f in QUEUE_STEPS:
        p2 = copy.deepcopy(plan)
        for row in p2.get("training") or []:
            if row.get("template") != template:
                continue
            row["queue"] = math.ceil((row.get("queue") or 1) * f)
            for q in row.get("queue_from") or []:
                q["queue"] = math.ceil(q["queue"] * f) if q["queue"] else q["queue"]
            if isinstance(row.get("cap"), int):
                row["cap"] = max(row["cap"], math.ceil(row["cap"] * f))
        c = Ctx(p2, game)
        got = c.fc["by_template"][c.idx(short_day)].get(template, 0)
        lim = c.fc["limits"][c.idx(short_day)].get(template)
        trials.append({"queue_factor": f, "fielded": round(got), "gain": round(got - have), "limit": lim})
        if got - have >= need_more or lim not in ("queue", "cap"):
            break
    last = trials[-1]
    out = {"template": template, "need_more": need_more, "trials": trials}
    if last["gain"] >= need_more:
        out["close"] = {"queue_factor": last["queue_factor"]}
    elif last["limit"] not in ("queue", "cap", None):
        fam = last["limit"]
        per_div = base.tl.template_need(template).get(fam) or 0
        from hoi4facts import force as forcemod
        cost = forcemod.unit_cost(base.lt, fam)[0] or 0
        days = max(1, short_day - base.tl.start)
        ic_day = base.lt.factory_speed(short_day) * 0.5
        lack = (need_more - last["gain"]) * per_div * cost
        out["close"] = {"equipment": fam, "units": round((need_more - last["gain"]) * per_div),
                        "ic": round(lack), "military_factories_from_start": math.ceil(lack / (days * ic_day)),
                        "d": "IC of the missing equipment over the days to the war at half efficiency"}
    return out


def check(plan, route, game, with_levers=True):
    from strategist import route as R
    ctx = Ctx(plan, game)
    world = ctx.lt.world
    mp = R.Map(world)
    wars = {w["expected"]: w for w in route.get("wars") or []}
    res, by_war = [], {}
    for th in plan.get("_layout") or []:
        w = wars.get(th["execute"]) or next((x for x in route["wars"] if set(x["targets"]) & set(th.get("enemies") or [])), None)
        if not w:
            continue
        r = theatre_need(ctx, th, w, route, world, mp)
        # fronts still running on this date (the route's window choice): their line hold need under the same rule
        wc = w.get("window_choice") or {}
        run = []
        for c in wc.get("candidates") or []:
            if c.get("date") == wc.get("chosen"):
                for x in c.get("concurrent") or []:
                    prev = by_war.get(x.get("war"))
                    if prev:
                        run.append({"war": x["war"], "season": x.get("season"),
                                    "hold": prev["need"]["hold_line"] + prev["need"]["holds_other_borders"],
                                    "route_estimate": x.get("divisions")})
        if run:
            extra = sum(x["hold"] for x in run)
            r["need"]["running_fronts"] = run
            r["margin"]["holders_spare"] -= extra
            if r["margin"]["holders_spare"] < 0 and "holds" not in r["verdict"]:
                r["verdict"] = ("short: holds" if r["verdict"] == "reachable" else r["verdict"] + ", holds")
        by_war[w.get("focus")] = r
        if with_levers and "holds" in r["verdict"]:
            r["levers"] = levers(plan, game, r, derive.day(th["execute"]), -r["margin"]["holders_spare"],
                                 r["line"].get("hold_template") or max(r["fielded"]["by_template"], key=r["fielded"]["by_template"].get))
        res.append(r)
        th["feasibility"] = {k: r[k] for k in ("verdict", "need", "axes", "margin")}
    return {"method": "the unit lane's need (strategist/need.py = exec_units odds.rs/front.rs) on the plan's own forecast "
                      "(lint Timeline, weekly by template), template classes from the combat model (divstats) against "
                      "the enemy's main template; supply on the front is the route's supply.front target, not checked here",
            "theatres": res}


def write_targets(plan, res):
    """R3/R4: dated targets the owners pull toward (lever rows), weighted like the theatre's war."""
    tg = plan.setdefault("_targets", [])
    wt = plan.setdefault("_weights", {})
    tg[:] = [t for t in tg if not str(t.get("id", "")).startswith("t_feas_")]
    for r in res["theatres"]:
        base = f"t_feas_{r['theatre']}"
        w = max([x.get("weight", 0) for x in tg if x.get("expect") and x.get("expect") <= r["date"]] or [0.1])
        lv = r.get("levers") or {}
        cl = lv.get("close") or {}
        if cl.get("queue_factor"):
            tg.append({"id": base + "_training", "kind": "training.queue", "need": {"template": lv["template"],
                       "queue_factor": cl["queue_factor"]}, "expect": r["date"], "weight": w,
                       "source": "feasibility R3: the training queue that fields the hold need by the date"})
        if cl.get("military_factories_from_start"):
            tg.append({"id": base + "_factories", "kind": "production.equipment", "need": {"equipment": cl["equipment"],
                       "units": cl["units"], "military_factories": cl["military_factories_from_start"]},
                       "expect": r["date"], "weight": w,
                       "source": "feasibility R3: the equipment line that holds the training back"})
        mp_ = r.get("manpower") or {}
        if mp_ and not mp_.get("ok") and mp_.get("law_needed"):
            tg.append({"id": base + "_law", "kind": "politics.law", "need": {"idea": mp_["law_needed"]},
                       "expect": r["date"], "weight": w, "source": "feasibility R3: manpower by law"})
        for a in r.get("allies") or []:
            if a["how"].startswith("reachable"):
                tg.append({"id": f"{base}_ally_{a['tag']}", "kind": "diplomacy.invite", "need": {"target": a["tag"]},
                           "expect": r["date"], "weight": round(w / 2, 3),
                           "source": "feasibility R2: an ally on the shared front (AI intent toward us), the invitation lever"})
        air = (r["line"].get("break_in") or {}).get("ground", {}).get("air_share")
        if air:
            tg.append({"id": base + "_air_package", "kind": "force.air", "need": {"superiority": air,
                       "where": "over the decisive package's segment"}, "expect": r["date"], "weight": w,
                       "source": "feasibility R1: the break-in is sized with this air share"})
        wt[base] = w


def write_units_templates(plan, res):
    """The classes the need used, as the lane's TemplateBook rows (units.templates), from the decisive war (the
    theatre with the largest package need); every theatre keeps its own classes in _route_feasibility."""
    th = [r for r in res["theatres"] if r["need"].get("package")]
    if not th:
        return
    top = max(th, key=lambda r: r["need"]["hold_line"] + (r["need"]["package"] or 0))
    u = plan.setdefault("units", {})
    u["templates"] = {t: {k: c[k] for k in ("attack", "defence", "breakthrough", "width", "fast")}
                      for t, c in sorted(top["classes"].items()) if "default" not in c}
    u["templates_source"] = (f"feasibility.py classes against {top['enemy']['reference']} on {top['date']} "
                             "(combat model division stats; attack = sqrt(attack x breakthrough ratio))")


def table(res):
    lines = []
    for r in res["theatres"]:
        n, f, s = r["need"], r["fielded"], r["line"]
        lines.append(f"{r['theatre']} {r['date']} | holds line {n['hold_line']} + borders {n['holds_other_borders']} + coast "
                     f"{n['coast']} + widened {n['widened_line']} + landing {n.get('landing_first_wave', 0)} + running {sum(x['hold'] for x in n.get('running_fronts') or [])} | package {n['package']} ({s.get('attack_template')}, "
                     f"break-in {(s.get('break_in') or {}).get('divisions')}/{(s.get('break_in') or {}).get('width_room')} "
                     f"p {(s.get('break_in') or {}).get('odds_at_size')}) | fielded {f['divisions']} (holders {f['holders']}, "
                     f"attack {f['attack_template_divisions']}) | allies {[(a['tag'], a['divisions']['est'], a['counted']) for a in r['allies']]}"
                     f" | {r['axes']['sequence']} | {r['verdict']} | spare holders {r['margin']['holders_spare']}"
                     + (f" | manpower {r['manpower']['law']} ok={r['manpower']['ok']}" if r.get("manpower") else "")
                     + (f" | lever {json.dumps(r['levers'].get('close'))}" if r.get("levers") else ""))
    return "\n".join(lines)


def main(argv=None):
    ap = argparse.ArgumentParser()
    ap.add_argument("plan")
    ap.add_argument("--route", required=True)
    ap.add_argument("--game", required=True)
    ap.add_argument("--out")
    ap.add_argument("--no-levers", action="store_true")
    a = ap.parse_args(argv)
    from hoi4facts.game import Game
    plan = json.load(open(a.plan, encoding="utf-8"))
    route = json.load(open(a.route, encoding="utf-8"))
    res = check(plan, route, Game(a.game, []), not a.no_levers)
    plan["_route_feasibility"] = res
    write_targets(plan, res)
    write_units_templates(plan, res)
    with open(a.out or a.plan, "w", encoding="utf-8") as fh:
        json.dump(plan, fh, ensure_ascii=False, indent=1)
    print(table(res))
    return 0


if __name__ == "__main__":
    sys.exit(main())
