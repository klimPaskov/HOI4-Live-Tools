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
import re
import sys

sys.path.insert(0, os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
from hoi4facts import derive  # noqa: E402
from strategist import need as N  # noqa: E402

MONTHLY_LOSS_SHARE = 0.15   # the lint's politics.unneeded_conscription assumption (lint_plan.MONTHLY_LOSS_SHARE)
QUEUE_STEPS = (1.5, 2.0, 3.0)


def band_low():
    """The lower edge of the combat model's 80% band on the damage a side deals (native/src/sim/odds.rs:
    exp(-Z80 x sd_rate), about x0.37): a package is sized so that it still breaks in at that edge."""
    src = os.path.join(os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__)))),
                       "native", "src", "sim", "odds.rs")
    try:
        import re
        txt = open(src, encoding="utf-8").read()
        z = float(re.search(r"const Z80: f64 = ([0-9.]+);", txt).group(1))
        sd = float(re.search(r"sd_rate: ([0-9.]+),", txt).group(1))
        return math.exp(-z * sd)
    except (OSError, AttributeError, ValueError):
        return 0.37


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
    hold_line = widen = 0
    package = {}
    seg = {}
    if land and line:
        nseg = max(1, math.ceil(F_own / fp["frontage_default"]))
        fr = F_own / nseg
        hf = N.fighter(cls[line]["defence"], cls[line]["width"])
        e_seg = {k: E[k] * F_own / (F_own + (F_ally if k != "high" else F_ally_hi)) / nseg for k in E}
        h = {k: N.segment_hold_need(e_seg[k], fr, hf, r, fp) for k in e_seg}
        hold_line = h["est"] * nseg
        g = N.ground(planning=ctx.planning, air_share=_air_share(route, war), frontage=fp["frontage_default"],
                     entrenched=fp["entrenched"])
        foes = [N.fighter(fp["enemy_class"])] * max(0, int(round(e_seg["est"] * fp["frontage_default"] / fr)))
        low = band_low()
        conf = fp["attack_confidence"]

        def size(t):
            """(divisions of template t for one break-in at the band's lower edge, width room); None when the
            width cannot hold enough of them."""
            room = N.width_room(fp["frontage_default"], r, cls[t]["width"])
            one = N.fighter(cls[t]["attack"] * low, cls[t]["width"])
            n = N.attackers_needed(foes, one, g, r, conf, room)
            return (n if n <= room else None), room

        n_break, room = size(att_t) if att_t else (None, 0)
        n_line, room_line = size(line) if line else (None, 0)
        n_line = n_line or room_line          # the second echelon fills the width when infantry cannot break
        widen = _widened(mp, wt, set(enemy_tags), fp)
        af = N.fighter(cls[att_t]["attack"], cls[att_t]["width"]) if att_t else None
        if n_break:
            # two break-in arms, an exploitation force through the gap (as large as one arm, the same fast
            # template), and a second echelon of line divisions that takes over both break-in sectors
            package = {"arms": 2 * n_break, "exploitation": n_break, "second_echelon": 2 * n_line}
        seg = {"segments": nseg, "frontage": round(fr, 2), "enemy_per_segment": {k: round(v, 1) for k, v in e_seg.items()},
               "hold_per_segment": h, "hold_template": line, "attack_template": att_t,
               "break_in": {"divisions": n_break, "width_room": room, "confidence": conf, "band_low": round(low, 3),
                            "ground": {k: g[k] for k in ("planning", "air_share", "frontage", "entrenched")},
                            "p_at_lower_edge": round(N.closed_form([N.fighter(cls[att_t]["attack"] * low, cls[att_t]["width"])]
                                                                  * (n_break or room), foes, g, r)["p"], 3) if att_t else None,
                            "p_central": round(N.closed_form([af] * (n_break or room), foes, g, r)["p"], 3) if af else None}}
    out["line"] = seg
    landing = ((th.get("waves") or {}).get("first_wave") or {}).get("divisions") or 0
    pk_att = (package["arms"] + package["exploitation"]) if package else 0
    pk_line = package["second_echelon"] if package else 0
    out["need"] = {"hold_line": hold_line, "holds_other_borders": holds_other, "coast": coast,
                   "package": package or None, "widened_line": widen, "landing_first_wave": landing}
    n_att = round(army.get(att_t, 0)) if att_t else 0
    packages_at_once = (n_att // pk_att) if pk_att else 0
    holders = {t: n for t, n in army.items() if t != att_t}
    head = round(sum(holders.values()))
    power = round(sum(n * cls[t]["defence"] for t, n in holders.items()), 1)
    line_cls = cls[line]["defence"] if line else 1.0
    hold_heads = hold_line + holds_other + coast + widen + landing + pk_line
    spare_heads = head - hold_heads
    axes = len(th["groups"])
    total = round(sum(army.values()))
    out["fielded"] = {"divisions": total, "by_template": {t: round(n) for t, n in army.items()},
                      "attack_template_divisions": n_att, "holders": head,
                      "hold_power_line_equivalents": round(power / max(line_cls, 1e-6), 1),
                      "manpower_in_field": round(ctx.fc["rows"][ctx.idx(day)][2]) if ctx.fc["rows"] else None,
                      "limits": ctx.fc["limits"][ctx.idx(day)] if ctx.fc["limits"] else {}}
    out["manpower"] = _manpower(ctx, day, out["fielded"]["manpower_in_field"] or 0)
    short = []
    if land and not package:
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
    out["margin"] = {"holders_spare": spare_heads, "attack_spare": n_att - pk_att * min(axes, max(1, packages_at_once))}
    # the band (ruling 1): conservative = this morning's head count (the layout's attack groups at the route's
    # attack ratio + every hold + the landing); optimistic = the package rule above. The verdict is reachable only
    # against the conservative bound.
    cons = sum(gp.get("attack_divisions") or 0 for gp in th["groups"]) + holds_other + coast + landing
    opt = hold_heads + pk_att
    out["band"] = {
        "conservative": {"need": cons, "rule": "head count: the layout's attack groups (enemy divisions x the route's "
                                               "attack ratio) + border and coast holds + landing; every division equal"},
        "optimistic": {"need": opt, "rule": "package: hold need on the line by the unit lane's odds + one package "
                                            "(two break-in arms at the combat model's lower band edge, exploitation, "
                                            "second echelon) + holds; divisions by combat class",
                       "short": short},
        "fielded": total}
    out["verdict"] = _goal_text(total, cons, short)
    out["shortfall_conservative"] = max(0, cons - total)
    out["battery"] = {
        "theatre": th["id"], "war_day": th["execute"], "enemy": {"tags": enemy_tags, "template": ref_name,
                                                                "per_segment": seg.get("enemy_per_segment", {}).get("est")},
        "segment": {"frontage_provinces": fp["frontage_default"], "entrenched": fp["entrenched"], "terrain": 0.0},
        "package": ({"break_in_arms": {att_t: package["arms"]}, "exploitation": {att_t: package["exploitation"]},
                     "second_echelon": {line: package["second_echelon"]}} if package else None),
        "air_share": seg.get("break_in", {}).get("ground", {}).get("air_share"),
        "planning": ctx.planning, "confidence": conf, "band_low": seg.get("break_in", {}).get("band_low"),
        "assumes": "classes from divstats against the enemy template on the war day; no armour/piercing term; the "
                   "bed must set up exactly this package against at least this enemy and report win or loss"}
    return out


def _goal_text(fielded, cons, short):
    """The needs are goals the plan pulls toward, never gates (owner, 13 Dec): the war keeps its historical date;
    this says how far the forecast is from each goal."""
    if fielded >= cons and not short:
        return f"goal met: {fielded} fielded against the conservative goal {cons}"
    if not short:
        return (f"goal: {cons - fielded} short of the conservative goal {cons} ({fielded} fielded); the package "
                "goal is met, so the package model carries the war; the date stays")
    return (f"goal: {max(0, cons - fielded)} short of the conservative goal {cons} and short of the package goal "
            f"({', '.join(short)}); the date stays")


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
            r["band"]["optimistic"]["need"] += extra
            r["band"]["conservative"]["need"] += sum(x.get("route_estimate") or x["hold"] for x in run)
            if r["margin"]["holders_spare"] < 0 and "holds" not in r["band"]["optimistic"]["short"]:
                r["band"]["optimistic"]["short"].append("holds")
            sh = r["band"]["optimistic"]["short"]
            cons = r["band"]["conservative"]["need"]
            r["shortfall_conservative"] = max(0, cons - r["fielded"]["divisions"])
            r["verdict"] = _goal_text(r["fielded"]["divisions"], cons, sh)
        by_war[w.get("focus")] = r
        tot = max(1, r["fielded"]["divisions"])
        r["manpower_conservative"] = _manpower(ctx, derive.day(th["execute"]), (r["fielded"]["manpower_in_field"] or 0)
                                               * r["band"]["conservative"]["need"] / tot)
        # ruling 2: the levers run toward the conservative bound from the start, whatever the package model says
        if with_levers and r["shortfall_conservative"] > 0:
            r["levers"] = levers(plan, game, r, derive.day(th["execute"]), r["shortfall_conservative"],
                                 r["line"].get("hold_template") or max(r["fielded"]["by_template"], key=r["fielded"]["by_template"].get))
        res.append(r)
        th["feasibility"] = {k: r[k] for k in ("verdict", "band", "need", "axes", "margin", "battery")}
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
        if lv and not cl:
            last = (lv.get("trials") or [{}])[-1]
            tg.append({"id": base + "_training", "kind": "training.queue", "need": {"template": lv["template"],
                       "queue_factor": last.get("queue_factor"), "divisions_more": lv["need_more"]},
                       "expect": r["date"], "weight": w,
                       "source": f"feasibility R3: still {lv['need_more'] - (last.get('gain') or 0)} short of the "
                                 f"conservative bound at the largest queue tried (limit {last.get('limit')})"})
        mp_ = r.get("manpower_conservative") or r.get("manpower") or {}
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


INVITE_LEAD_DAYS = 120   # an invitation goes out this long before the war it is for (time to answer and deploy)


def write_ally_rows(plan, res, route, game=None):
    """R2 levers as rows: an invite_to_faction before the war and a call_to_arms once the war runs, for every ally
    on a shared front that no plan row invites or calls yet. Countries the route fights are never invited."""
    targets = {t for w in route.get("wars") or [] for t in w.get("targets") or []}
    dip = plan.setdefault("diplomacy", [])
    have = {(d.get("action"), d.get("target")) for d in dip}
    added = []
    for r in res["theatres"]:
        main = (r["enemy"]["tags"] or [None])[0]
        for a in r.get("allies") or []:
            t = a["tag"]
            if t in targets or t == plan.get("_validator", {}).get("tag"):
                continue
            when = derive.fmt(derive.date_of(derive.day(r["date"]) - INVITE_LEAD_DAYS))
            if ("invite_to_faction", t) not in have:
                inv_when = f"date >= {when}"
                anchor = _history_anchor(plan, game, t)
                if anchor:
                    # a historical member is invited at about its historical moment (owner, 13 Dec)
                    inv_when = {"all": [inv_when, f"focus_completed:{anchor}"]}
                dip.append({"id": f"dip_invite_{t.lower()}", "action": "invite_to_faction", "target": t,
                            "when": inv_when, "expect": when, "prior_source": "feasibility R2 (ally on the shared front)",
                            "why": f"{t} borders {', '.join(r['enemy']['tags'])} ({a['contact_provinces']} contact provinces, "
                                   f"{a['divisions']['est']} divisions est.): {a['how']}"})
                have.add(("invite_to_faction", t))
                added.append(f"invite {t}")
            if main and ("call_to_arms", t) not in have:
                dip.append({"id": f"dip_call_{t.lower()}", "action": "call_to_arms", "target": t,
                            "when": {"all": [f"at_war_with:{main}"]}, "expect": r["date"],
                            "prior_source": "feasibility R2 (ally on the shared front)",
                            "why": f"call {t} into the war with {main} once it runs (its front holds part of the line)"})
                have.add(("call_to_arms", t))
                added.append(f"call {t}")
    return added


def fair_filter(plan, game, ids):
    """Drop the rows among `ids` that the FAIR policy (lint_fair, the reviewed rules) refuses; [(id, why)]."""
    from hoi4facts import lint_plan as L, lint_fair
    lt = L.Lint(plan, game)
    lt.findings = []
    lint_fair.check(lt)
    dip = plan.get("diplomacy") or []
    bad = {}
    for f in lt.findings:
        m = re.match(r"diplomacy\[(\d+)\]", f.get("where") or "")
        if f["severity"] == "error" and f["rule"].startswith("fair.") and m and int(m.group(1)) < len(dip):
            rid = dip[int(m.group(1))].get("id")
            if rid in ids:
                bad[rid] = f["message"][:200]
    plan["diplomacy"] = [d for d in dip if d.get("id") not in bad]
    return sorted(bad.items())


def _history_anchor(plan, game, target):
    """The inviter's historical focus that turns to target (history_factions), when the plan lists it."""
    if game is None:
        return None
    from hoi4facts import history_factions as hf
    me = (plan.get("_validator") or {}).get("tag") or (plan.get("_meta") or {}).get("tag")
    rel = hf.members(game, me).get(target) if me else None
    a = (rel or {}).get("anchor")
    return a if a and a in (plan.get("focus_path") or []) + (plan.get("focus_fallback") or []) else None


def write_units_templates(plan, res):
    """The classes the need used, as the lane's TemplateBook rows (units.templates), from the decisive war (the
    theatre with the largest package need); every theatre keeps its own classes in _route_feasibility."""
    th = [r for r in res["theatres"] if r["need"].get("package")]
    if not th:
        return
    top = max(th, key=lambda r: r["need"]["hold_line"] + sum((r["need"]["package"] or {}).values()))
    u = plan.setdefault("units", {})
    u["templates"] = {t: {k: c[k] for k in ("attack", "defence", "breakthrough", "width", "fast")}
                      for t, c in sorted(top["classes"].items()) if "default" not in c}
    u["why"] = (f"feasibility.py classes against {top['enemy']['reference']} on {top['date']} "
                             "(combat model division stats; attack = sqrt(attack x breakthrough ratio))")


def table(res):
    lines = []
    for r in res["theatres"]:
        n, f, s, b = r["need"], r["fielded"], r["line"], r["band"]
        bi = s.get("break_in") or {}
        lines.append(f"{r['theatre']} {r['date']} | conservative {b['conservative']['need']} / optimistic "
                     f"{b['optimistic']['need']} / fielded {b['fielded']} | holds line {n['hold_line']} + borders "
                     f"{n['holds_other_borders']} + coast {n['coast']} + landing {n.get('landing_first_wave', 0)} + running "
                     f"{sum(x['hold'] for x in n.get('running_fronts') or [])} | package {n['package']} "
                     f"({s.get('attack_template')}; break-in {bi.get('divisions')}/{bi.get('width_room')}, p low {bi.get('p_at_lower_edge')} "
                     f"central {bi.get('p_central')}) | {r['axes']['sequence']} | allies "
                     f"{[(a['tag'], a['divisions']['est'], a['counted']) for a in r['allies']]} | {r['verdict']}"
                     + (f" | lever {json.dumps(r['levers'].get('close') or r['levers'].get('trials')[-1])}" if r.get("levers") else "")
                     + (f" | manpower(cons) {r['manpower_conservative']['law']} ok={r['manpower_conservative']['ok']}"
                        if r.get("manpower_conservative") else ""))
    return "\n".join(lines)



# ---------------------------------------------------------------- closing the conservative gaps (coordinator, 13 Dec)
CLOSE_QUEUE = (1.25, 1.5, 2.0, 3.0)
SWITCH_STEP = 182         # days between the switch dates tried
EQUIP_LINES = ("infantry_equipment", "artillery_equipment", "support_equipment")


def _observed_adjusted(plan, base_plan, game):
    """force_design.observed is a live run's army on its date (evidence the runtime fields less than the
    forecast). A changed plan keeps that evidence: its observation becomes observed + (forecast change at that
    date without the observation) x (observed / forecast without it), per template. Returns the evaluation copy."""
    fd = plan.get("force_design") or {}
    ob = fd.get("observed") if isinstance(fd, dict) else None
    if not isinstance(ob, dict) or not ob.get("divisions"):
        return plan

    def bare(p):
        q = copy.deepcopy(p)
        q["force_design"].pop("observed", None)
        c = Ctx(q, game)
        return c.fc["by_template"][c.idx(derive.day(ob["date"]))]

    b0, b1 = bare(base_plan), bare(plan)
    out = copy.deepcopy(plan)
    divs = out["force_design"]["observed"]["divisions"]
    for t in set(b0) | set(b1):
        d = (b1.get(t, 0) - b0.get(t, 0))
        if abs(d) < 0.5:
            continue
        ratio = min(1.5, divs.get(t, 0) / b0[t]) if b0.get(t) else 1.0
        divs[t] = max(0, int(round(divs.get(t, 0) + d * ratio)))
    return out


def _fielded(plan, base_plan, game, dates):
    c = Ctx(_observed_adjusted(plan, base_plan, game), game)
    out = {}
    for d in dates:
        i = c.idx(derive.day(d))
        out[d] = {"divisions": round(sum(c.fc["by_template"][i].values())), "limits": c.fc["limits"][i],
                  "manpower": round(c.fc["rows"][i][2]),
                  "attack": round(sum(c.fc["by_template"][i].get(t, 0) for t in ATT_T))}
    return out


def _scale_queue(plan, template, f, lo, hi):
    """The template's training stages that start in [lo, hi) raised by f (pauses at 0 stay paused)."""
    p = copy.deepcopy(plan)
    for row in p.get("training") or []:
        if row.get("template") != template:
            continue
        first = derive.day((row.get("when") or "").split(">=")[-1].strip()) if isinstance(row.get("when"), str) else None
        first = first or derive.day(p.get("start_date") or "1936.1.1") or 0
        if lo <= first < hi and row.get("queue"):
            row["queue"] = math.ceil(row["queue"] * f)
        for s in row.get("queue_from") or []:
            d = derive.day(s.get("from"))
            if d is not None and lo <= d < hi and s.get("queue"):
                s["queue"] = math.ceil(s["queue"] * f)
        if isinstance(row.get("cap"), int):
            row["cap"] = max(row["cap"], math.ceil(row["cap"] * f))
    return p


def _switch_rows(plan, game, sw_day):
    """The plan with its civilian-to-military switch moved to sw_day, and the military factories that move
    gains put on the line template's equipment lines (infantry, artillery, support by their IC per division)
    from each quarter; a loss is taken from the lines last in production_priority (the runtime's cut).
    Returns (plan, {quarter date: mil change}, displaced text) or None when the plan dates no switch."""
    from hoi4facts import economy as E
    p = copy.deepcopy(plan)
    ph = next((x for x in p.get("phases") or [] if isinstance(x, dict) and
               re.fullmatch(r"\s*date\s*>=\s*\S+\s*", str(x.get("enter") or "")) and
               "arms_factory" in {e.get("building") for e in (x.get("overrides") or {}).get("construction") or []}
               and "industrial_complex" not in {e.get("building") for e in (x.get("overrides") or {}).get("construction") or []}),
              None)
    if ph is None:
        return None
    c0 = Ctx(plan, game)
    e0 = E.forecast(c0.lt, c0.tl)
    was = ph["enter"]
    ph["enter"] = "date >= " + derive.fmt(derive.date_of(sw_day))
    if isinstance(ph.get("why"), str):
        ph["why"] = (f"feasibility close_gaps: the switch moved from '{was}' by payback against the theatre dates "
                     f"(_route_feasibility.close) | " + ph["why"])
    c1 = Ctx(p, game)
    e1 = E.forecast(c1.lt, c1.tl)
    start = c0.tl.start
    end = c0.tl.forecast_end()
    need = c0.tl.template_need(LINE_T[0]) if LINE_T else {}
    from hoi4facts import force as forcemod
    lines = {}
    for x in p.get("production") or []:
        eq = x.get("equipment")
        if isinstance(eq, str) and derive.equipment_family(game, eq) in EQUIP_LINES:
            lines.setdefault(derive.equipment_family(game, eq), eq)
    ic = {}
    for fam, eq in lines.items():
        ic[fam] = (need.get(fam) or 0) * (forcemod.unit_cost(c0.lt, eq)[0] or 0)
    tot = sum(ic.values()) or 1
    gains = {}
    day = start
    while day <= end:
        dm = E.at(e1["rows"], day)["mil"] - E.at(e0["rows"], day)["mil"]
        gains[day] = dm
        day += 91
    shares = {lines[f]: ic[f] / tot for f in lines}
    added = _place_gain(p, game, gains, shares, sw_day)
    losses = {derive.fmt(derive.date_of(q)): dm for q, dm in gains.items() if dm < 0}
    return p, {derive.fmt(derive.date_of(q)): dm for q, dm in gains.items() if dm}, added, losses


SOURCE = "[NONE: feasibility close_gaps toward the conservative bound (coordinator 10, ruling 2, 13 Dec)]"
BALANCE_MAX = 2.4         # a family stays under lint_economy FAR_ABOVE (2.5) of its need


def _lines_lint(p, game):
    """(room by date {day: military factories free}, production_need rows) by the lint's own production
    model (focus timeline first: the law and gate facts the economy reads)."""
    from hoi4facts import lint_plan as L, conditions as C, lint_economy as LE
    lt = L.Lint(p, game)
    lt.focus()
    lt.findings = []
    start = derive.day(lt.start)
    dates = sorted({start} | {derive.day(x["from"]) for x in lt.list_of("production") if derive.day(x.get("from")) is not None})
    room = {}
    for d in dates:
        if d == start:
            continue
        cap = lt.military_on(d)
        if cap is None:
            continue
        used = sum(lt.pool_lines(d)["military"].values())
        room[d] = int(cap) - used
    LE.need_balance(lt, C.Timeline(lt))
    return room, (lt.facts.get("production_need") or {}).get("rows") or [], lt


def _place_gain(p, game, gains, shares, sw_day):
    """Put the military factories a switch gains on the given lines (shares), quarter by quarter, never more
    than the lint's production model has free on any production date (production.factories), and never a
    family above BALANCE_MAX of its need (production.need_balance): the rest goes to the family furthest below
    its need. Rows: the line's existing dated rows raised, a new dated row where the gain changes."""
    prod = p.setdefault("production", [])
    quarters = sorted(gains)
    room, need_rows, lt = _lines_lint(p, game)
    days = sorted(set(room) | set(quarters))

    def gain_at(d):
        q = max((x for x in quarters if x <= d), default=None)
        return max(0, gains[q]) if q is not None else 0

    def free_at(d):
        r = max((x for x in room if x <= d), default=None)
        return room[r] if r is not None else 0

    shares = dict(shares)
    ratio = {r["family"]: r["ratio"] for r in need_rows}
    low = sorted((r for r in need_rows if r["ratio"] < 1.0), key=lambda r: r["ratio"])
    added = []
    for attempt in range(3):
        q2 = copy.deepcopy(prod)
        inc = {}
        for d in days:
            k = min(gain_at(d), max(0, free_at(d)))
            inc[d] = {eq: int(math.floor(k * sh)) for eq, sh in shares.items()}
        rows = q2
        out = []
        for eq in shares:
            prev = 0
            base_rows = {derive.day(x["from"]): x for x in rows if x.get("equipment") == eq and
                         isinstance(x.get("factories"), int) and derive.day(x.get("from")) is not None}
            for d in days:
                k = inc[d][eq]
                if d in base_rows:
                    if k:
                        base_rows[d]["factories"] += k
                        base_rows[d]["why"] = f"feasibility close_gaps +{k} | " + str(base_rows[d].get("why") or "")
                        if SOURCE not in base_rows[d]["why"]:
                            base_rows[d]["why"] += " " + SOURCE
                elif k != prev:
                    have = lt.active_lines(d).get(eq, 0)
                    rows.append({"equipment": eq, "factories": have + k, "from": derive.fmt(derive.date_of(d)),
                                 "why": f"feasibility close_gaps: +{k} military factories the switch on "
                                        f"{derive.fmt(derive.date_of(sw_day))} frees by this date, within the factories "
                                        f"the economy forecast has free {SOURCE}"})
                    out.append((derive.fmt(derive.date_of(d)), eq, k))
                prev = k
        p["production"] = q2
        _, rows_after, _ = _lines_lint(p, game)
        fams = {derive.equipment_family(game, eq) for eq in shares}
        over = [r for r in rows_after if r["ratio"] > BALANCE_MAX and r["family"] in fams]
        added = out
        if not over or not low:
            break
        # move the over family's share to the family furthest below its need (its line, if the plan has one)
        tgt = next((x for x in (lt.list_of("production")) if x.get("equipment") and
                    derive.equipment_family(game, x["equipment"]) == low[0]["family"]), None)
        for r in over:
            eq = next((e for e in shares if derive.equipment_family(game, e) == r["family"]), None)
            if eq is None:
                continue
            moved = shares[eq] * (1 - BALANCE_MAX / r["ratio"]) * 2
            shares[eq] = max(0.0, shares[eq] - moved)
            if tgt:
                shares[tgt["equipment"]] = shares.get(tgt["equipment"], 0.0) + moved
        p["production"] = prod
        prod = p["production"]
    return added


LINE_T = []
ATT_T = []


def close_gaps(plan, game, res):
    """Apply the R3 levers to the plan's own rows toward the conservative bound of every theatre, in date order:
    (1) the line template's training queue, stage by stage up to each theatre (factors CLOSE_QUEUE), (2) the
    civilian-to-military switch date chosen by payback against the theatre dates (every SWITCH_STEP days from
    the start to the first war; the gained factories go to the line equipment), (3) the law path is checked
    against the conservative force's manpower. Every candidate is scored by the plan's own forecast (with the
    live observation carried, _observed_adjusted). Returns the record and the changed plan."""
    th = sorted([r for r in res["theatres"] if r.get("band")], key=lambda r: derive.day(r["date"]))
    if not th:
        return {"applied": []}, plan
    line = next((r["line"].get("hold_template") for r in th if r["line"].get("hold_template")), None)
    LINE_T[:] = [line]
    ATT_T[:] = sorted({r["line"].get("attack_template") for r in th if r["line"].get("attack_template")})
    dates = [r["date"] for r in th]
    cons = {r["date"]: r["band"]["conservative"]["need"] for r in th}
    opt = {r["date"]: r["band"]["optimistic"]["need"] for r in th}
    base = plan
    before = _fielded(base, base, game, dates)

    def score(f):
        # the attack template never pays for the holds: a lever that fields fewer of it on any date is refused
        if any(f[d]["attack"] < before[d]["attack"] for d in dates):
            return (0, -10 ** 9, -10 ** 9)
        met = sum(1 for d in dates if f[d]["divisions"] >= cons[d])
        short = sum(max(0, cons[d] - f[d]["divisions"]) for d in dates)
        return (1, met, -short)

    cur, cur_f = base, before
    applied = []
    # (1) the training queue: for each theatre in date order, the stages from the start to its training day
    c0 = Ctx(base, game)
    train = 90

    def queue_pass(cur, cur_f, tag):
        for r in th:
            d = r["date"]
            lo, hi = c0.tl.start, derive.day(d) - train
            if cur_f[d]["divisions"] >= cons[d] or hi <= lo:
                continue
            best = None
            for f in CLOSE_QUEUE:
                p = _scale_queue(cur, line, f, lo, hi)
                fl = _fielded(p, base, game, dates)
                if best is None or score(fl) > score(best[1]):
                    best = (f, fl, p)
                if fl[d]["divisions"] >= cons[d]:
                    break
            if best and score(best[1]) > score(cur_f):
                cur, cur_f = best[2], best[1]
                applied.append({"lever": "training.queue", "pass": tag, "template": line, "factor": best[0],
                                "for": r["theatre"], "stages_from": derive.fmt(derive.date_of(lo)),
                                "stages_until": derive.fmt(derive.date_of(hi))})
        return cur, cur_f

    cur, cur_f = queue_pass(cur, cur_f, "first")
    # (2) the switch date by payback against the theatre dates
    from hoi4facts import economy as E
    sw0 = E.plan_switch(Ctx(cur, game).lt)
    tried = []
    if sw0 is not None:
        first_war = min(derive.day(x) for x in dates)
        best = None
        for sw in range(c0.tl.start, first_war, SWITCH_STEP):
            if abs(sw - sw0) < 30:
                continue
            got = _switch_rows(cur, game, sw)
            if not got:
                break
            p, gains, added, losses = got
            fl = _fielded(p, base, game, dates)
            tried.append({"switch": derive.fmt(derive.date_of(sw)),
                          "fielded": {d: fl[d]["divisions"] for d in dates}})
            if score(fl) > score(cur_f) and (best is None or score(fl) > score(best[1])):
                best = (sw, fl, p, gains, added, losses)
        if best:
            cur, cur_f = best[2], best[1]
            applied.append({"lever": "economy.switch", "from": derive.fmt(derive.date_of(sw0)),
                            "to": derive.fmt(derive.date_of(best[0])), "mil_change_by_quarter": best[3],
                            "lines_added": best[4],
                            "displaces": ("military factories lost later are cut from the lines last in production_priority "
                                          "(the runtime's cut): " + json.dumps(best[5])) if best[5] else "nothing later"})
    # the switch's equipment may let a larger queue pay off: one more queue pass
    cur, cur_f = queue_pass(cur, cur_f, "after the switch")
    # (3) the law path against the conservative force
    laws = []
    for r in th:
        d = r["date"]
        tot = max(1, cur_f[d]["divisions"])
        mp = _manpower(Ctx(cur, game), derive.day(d), cur_f[d]["manpower"] * cons[d] / tot)
        laws.append({"date": d, "law": (mp or {}).get("law"), "ok": (mp or {}).get("ok"),
                     "needs": round(cur_f[d]["manpower"] * cons[d] / tot)})
    rows = []
    for r in th:
        d = r["date"]
        a = cur_f[d]["divisions"]
        gap = max(0, cons[d] - a)
        row = {"theatre": r["theatre"], "date": d, "conservative": cons[d], "optimistic": opt[d],
               "fielded_before": before[d]["divisions"], "fielded_after": a, "gap_conservative": gap,
               "limit_after": cur_f[d]["limits"].get(line)}
        if gap:
            row["unit_lane"] = _fallback(r, gap)
        rows.append(row)
    return {"line_template": line, "applied": applied, "switch_tried": tried, "laws": laws, "theatres": rows,
            "method": "every lever scored by the plan's own forecast (conditions.Timeline), the live observation "
                      "force_design.observed carried by the realization ratio (_observed_adjusted)"}, cur


def _fallback(r, gap):
    """What the unit lane does when the conservative gap stays open: the package model carries the war, the axes
    go in sequence, and the holds thin in the order that risks least (coast, then quiet borders, then running
    fronts; never the line facing the enemy)."""
    n = r["need"]
    order, left = [], gap
    for name, k in (("coast", n.get("coast") or 0), ("borders", n.get("holds_other_borders") or 0),
                    ("running_fronts", sum(x["hold"] for x in n.get("running_fronts") or []))):
        take = min(k, left)
        if take:
            order.append({"hold": name, "thin_by": take, "of": k})
            left -= take
    return {"rely_on": "the package model (optimistic need %d)" % r["band"]["optimistic"]["need"],
            "axes": r["axes"]["sequence"], "thin_first": order, "still_short_after_thinning": left,
            "note": "the decisive package and the line facing the enemy are never thinned"}


def close_table(cl):
    out = ["", "levers applied to the plan's rows: " + "; ".join(
        (f"queue x{a['factor']} for {cl['line_template']} ({a['for']}, {a['pass']}) stages {a['stages_from']}..{a['stages_until']}"
         if a["lever"] == "training.queue" else f"switch {a['from']} -> {a['to']} (lines +{sum(k for _, _, k in a['lines_added'])} factory-steps; displaces: {a['displaces']})")
        for a in cl["applied"]) or "none improved the forecast"]
    out.append("switch dates tried: " + ", ".join(f"{t['switch']} {list(t['fielded'].values())}" for t in cl["switch_tried"]))
    out.append("laws (conservative manpower): " + ", ".join(f"{x['date']} {x['law']} ok={x['ok']}" for x in cl["laws"]))
    for r in cl["theatres"]:
        out.append(f"{r['theatre']} {r['date']}: conservative {r['conservative']} / optimistic {r['optimistic']} | fielded "
                   f"before {r['fielded_before']} -> after {r['fielded_after']} | goal gap (conservative) {r['gap_conservative']}"
                   f" (limit {r['limit_after']})" + (f" | unit lane: {json.dumps(r['unit_lane'])}" if r.get("unit_lane") else ""))
    return "\n".join(out)


def main(argv=None):
    ap = argparse.ArgumentParser()
    ap.add_argument("plan")
    ap.add_argument("--route", required=True)
    ap.add_argument("--game", required=True)
    ap.add_argument("--out")
    ap.add_argument("--no-levers", action="store_true")
    ap.add_argument("--no-close", action="store_true", help="name the levers as targets only; leave the plan's rows")
    ap.add_argument("--no-ally-rows", action="store_true", help="leave the R2 ally levers as targets only")
    a = ap.parse_args(argv)
    from hoi4facts.game import Game
    plan = json.load(open(a.plan, encoding="utf-8"))
    route = json.load(open(a.route, encoding="utf-8"))
    game = Game(a.game, [])
    res = check(plan, route, game, not a.no_levers)
    if not a.no_levers and not a.no_close:
        # the levers applied to the plan's own rows (a prior the route may change), then the theatres again
        res0 = res
        plan0 = plan
        close, plan = close_gaps(plan, game, res)
        ev = _observed_adjusted(plan, plan0, game)
        res = check(ev, route, game, True)
        plan["_layout"] = ev.get("_layout")
        res["close"] = close
        res["before_close"] = {r["theatre"]: {"verdict": r["verdict"], "fielded": r["fielded"]["divisions"]}
                               for r in res0["theatres"]}
    plan["_route_feasibility"] = res
    write_targets(plan, res)
    write_units_templates(plan, res)
    if not a.no_ally_rows:
        before = {d.get("id") for d in plan.get("diplomacy") or []}
        res["ally_rows_added"] = write_ally_rows(plan, res, route, game)
        new_ids = {d.get("id") for d in plan.get("diplomacy") or []} - before
        res["ally_rows_refused_by_fair"] = fair_filter(plan, game, new_ids) if new_ids else []
        # a country outside the faction cannot be called: a call row goes with its refused invite (coordinator 10)
        refused = {rid for rid, _ in res["ally_rows_refused_by_fair"]}
        tags = {rid.split("_")[-1].upper() for rid in refused}
        plan["diplomacy"] = [d for d in plan.get("diplomacy") or []
                             if not (d.get("id") in new_ids and d.get("action") == "call_to_arms" and d.get("target") in tags)]
        res["ally_rows_added"] = [x for x in res["ally_rows_added"] if x.split(" ", 1)[1] not in tags]
    with open(a.out or a.plan, "w", encoding="utf-8") as fh:
        json.dump(plan, fh, ensure_ascii=False, indent=1)
    print(table(res))
    if res.get("close"):
        print(close_table(res["close"]))
    return 0


if __name__ == "__main__":
    sys.exit(main())
