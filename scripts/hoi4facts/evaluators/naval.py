"""11 + 20. Sea control and invasion capacity: our naval dominance against the enemy's, the regions we can hold, and
what one naval invasion carries and how long it takes to prepare.

Inputs, all read:
  common/units/equipment   hull naval_dominance_factor (through the hull chain), naval_speed, naval_range of the fleets'
                           hulls (designer catalog)
  history/units            our fleets and the enemy's (World.oob), or a live navy read for our ship count
  common/defines           NNavy.MISSION_DOMINANCE_RATIOS (by mission, names from the define's comment lines),
                           DOMINANCE_CONTROLLED_THRESHOLD_RATIO, AIR_BASE_DOMINANCE_FACTOR, RADAR_DOMINANCE_FACTOR,
                           NAVAL_DOMINANCE_STRIKE_FORCE_MULTIREGION_DECAY; NNavy.BASE_NAVAL_INVASION_DIVISION_CAP,
                           NAVAL_INVASION_PLAN_CAP, NAVAL_INVASION_PREPARE_DAYS; NAI.ESTIMATED_CONVOYS_PER_DIVISION
                           (the AI's own estimate, shown beside the computed weight)
  modifiers                naval_invasion_division_cap, naval_invasion_plan_cap, naval_invasion_prep_days,
                           naval_invasion_prep_speed, invasion_preparation, naval_invasion_capacity (ideas, techs, the
                           leader, live); the technologies not yet held that add them, with their research days
  common/units             sub-unit weight (the convoys a division needs to cross [?: one convoy per weight point])

Sea control: a side's dominance in a region = the sum of its ships' naval_dominance_factor x the mission's ratio (patrol
and strike force 1, raiding and escort 0.5, training 0) [?: the range, speed, carrier and heavy-gun bonuses of
DOMINANCE_PER_SHIP_PER_* are not applied: their scaling is engine-side]; a region is controlled when our side holds
DOMINANCE_CONTROLLED_THRESHOLD_RATIO of the dominance there, i.e. ours >= t / (1 - t) x theirs. Against an enemy that
concentrates, the regions we can control at once = floor(ours / (t / (1 - t) x theirs)).
Invasion: divisions per invasion = BASE_NAVAL_INVASION_DIVISION_CAP + naval_invasion_division_cap; plans =
NAVAL_INVASION_PLAN_CAP + naval_invasion_plan_cap; preparation days = (NAVAL_INVASION_PREPARE_DAYS +
naval_invasion_prep_days) x (1 + invasion_preparation) / (1 + naval_invasion_prep_speed) [?: the order of the terms].
"""
import math

from ..script import parse_file


def _f(v, d=0.0):
    if isinstance(v, (list, tuple)):
        v = v[0] if v else None
    try:
        return float(v)
    except (TypeError, ValueError):
        return d


def mission_ratios(sit, key="NNavy.MISSION_DOMINANCE_RATIOS"):
    """{mission name: ratio} from the define table and its comment lines (the names), mods included."""
    import re
    vals = sit.define(key)
    vals = vals if isinstance(vals, (list, tuple)) else []
    names = []
    for p in sit.game.files("common/defines", ext=(".lua",)):
        try:
            with open(p, encoding="utf-8", errors="replace") as fh:
                text = fh.read()
        except OSError:
            continue
        m = re.search(key.split(".")[-1] + r"\s*=\s*\{(.*?)\}", text, re.S)
        if m:
            names = re.findall(r"--\s*([A-Z_ ]+?)\s*(?:\(|$)", m.group(1), re.M)
    out = {}
    for i, v in enumerate(vals):
        name = names[i].strip().replace(" ", "_") if i < len(names) else f"mission_{i}"
        out[name] = _f(v)
    return out


def dominance(sit, tag, mission="PATROL"):
    """(dominance, ships, rows): the fleets' hulls x naval_dominance_factor x the mission's ratio."""
    from .design import Vehicles
    v = Vehicles.of(sit.game)
    ratio = mission_ratios(sit).get(mission, 1.0)
    rows, total, ships = {}, 0.0, 0
    for fl in sit.world.oob(tag).get("fleets") or []:
        for u in fl.get("units") or []:
            h, n = u.get("hull"), int(_f(u.get("n"), 1))
            f = _f(v.base_stats(h).get("naval_dominance_factor"), 0.0) if h in v.equip else 0.0
            r = rows.setdefault(h, {"hull": h, "n": 0, "factor": f})
            r["n"] += n
            ships += n
            total += n * f * ratio
    return round(total, 1), ships, sorted(rows.values(), key=lambda r: -r["n"] * r["factor"])


def growth(sit, tag, war_date):
    """(dominance added, ships added, rows): what the tag's start naval lines finish by war_date: each line's
    dockyards x NProduction.BASE_FACTORY_SPEED_NAV x (1 + its industrial_capacity_dockyard) x days / the ship's IC
    + the history's progress, capped at the order's amount
    (the variant's modules when the designer reads them, else the hull's own cost) [prior: the history's lines kept,
    no new dockyards]."""
    from ..world import day_number
    from .. import designer
    from .design import Vehicles
    days = max(0, day_number(war_date) - day_number(sit.world.date))
    if not days:
        return 0.0, 0.0, []
    other = sit.other(tag) if tag != sit.tag else sit
    v = Vehicles.of(sit.game)
    cat = designer.Catalog(sit.game)
    speed = _f(sit.define("NProduction.BASE_FACTORY_SPEED_NAV"), 2.0) * (1 + other.modifier("industrial_capacity_dockyard"))
    variants = {(x.get("name") or x.get("v")): x for x in other.world.country(tag).get("variants") or []
                if x.get("name") or x.get("v")}   # World keeps the variant name under "v"
    dom = n = 0.0
    rows = []
    for ln in other.world.oob(tag).get("production") or []:
        h = ln.get("type")
        if h not in v.equip or not _f(v.base_stats(h).get("naval_dominance_factor")) or not ln.get("factories"):
            continue
        var = variants.get(ln.get("version")) or {}
        mods = {k: m for k, m in (var.get("modules") or {}).items() if m and m != "empty"}
        try:
            ic = float(designer.evaluate(cat, h, mods)["stats"].get("build_cost_ic") or 0.0)
        except Exception:  # noqa: BLE001 - not a designer hull: the equipment's own cost
            ic = _f(v.base_stats(h).get("build_cost_ic"))
        if ic <= 0:
            continue
        made = ln["factories"] * speed * days / ic + _f(ln.get("progress"))
        if ln.get("amount"):    # a finite order (amount ships, the first already progress done) stops there
            made = min(made, _f(ln["amount"]))
        dom += made * _f(v.base_stats(h).get("naval_dominance_factor"))
        n += made
        rows.append({"hull": h, "version": ln.get("version"), "ships": round(made, 2), "ic": round(ic, 1)})
    return round(dom, 1), round(n, 1), rows


def sea_control(sit, enemies, mission="PATROL", war_date=None):
    t = _f(sit.define("NNavy.DOMINANCE_CONTROLLED_THRESHOLD_RATIO"), 0.6)
    need = t / (1 - t) if t < 1 else math.inf
    ours, our_ships, our_rows = dominance(sit, sit.tag, mission)
    our_grown = None
    if war_date:    # our own start naval lines, kept to the war date, on the same mission
        gd, gn, grows = growth(sit, sit.tag, war_date)
        ratio = mission_ratios(sit).get(mission, 1.0)
        ours, our_ships = round(ours + gd * ratio, 1), round(our_ships + gn, 1)
        our_grown = {"dominance": round(gd * ratio, 1), "ships": gn, "lines": grows}
    theirs = 0.0
    enemy_rows = {}
    for e in enemies:
        d, n, rows = dominance(sit, e, "PATROL")
        if war_date:
            gd, gn, grows = growth(sit, e, war_date)
            d, n = round(d + gd, 1), n + gn
            enemy_rows[e] = {"dominance": d, "ships": round(n, 1), "hulls": rows, "grown": grows,
                             "grown_dominance": gd}
        else:
            enemy_rows[e] = {"dominance": d, "ships": n, "hulls": rows}
        theirs += d
    regions = int(ours // (need * theirs)) if theirs > 0 else None
    return {"mission": mission, "threshold": t, "ratio_needed": round(need, 3), "ours": ours, "our_ships": our_ships,
            "our_hulls": our_rows, "our_grown": our_grown, "theirs": round(theirs, 1), "enemies": enemy_rows,
            "control_one_region": theirs == 0 or ours >= need * theirs,
            "regions_against_concentration": regions,
            "short_by": round(max(0.0, need * theirs - ours), 1),
            "air_and_radar": {k: _f(sit.define("NNavy." + k)) for k in ("AIR_BASE_DOMINANCE_FACTOR",
                                                                         "RADAR_DOMINANCE_FACTOR")}}


INVASION_KEYS = ("naval_invasion_division_cap", "naval_invasion_plan_cap", "naval_invasion_prep_days",
                 "naval_invasion_prep_speed", "invasion_preparation", "naval_invasion_capacity")


def _tech_rows(sit):
    """[(tech, {invasion key: value})] of every technology that carries an invasion key at its top level."""
    out = []
    for p in sit.game.files("common/technologies"):
        for k, v in parse_file(p):
            if k != "technologies" or not isinstance(v, list):
                continue
            for name, body in v:
                if not name or not isinstance(body, list):
                    continue
                m = {a: _f(b) for a, b in body if a in INVASION_KEYS and _f(b, None) is not None}
                if m:
                    out.append((name, m))
    return out


def invasion(sit, template=None):
    mods = sit.modifiers()[0]
    d = lambda k, dv: _f(sit.define("NNavy." + k), dv)  # noqa: E731
    base_div, base_plans, base_days = (d("BASE_NAVAL_INVASION_DIVISION_CAP", 4), d("NAVAL_INVASION_PLAN_CAP", 1),
                                       d("NAVAL_INVASION_PREPARE_DAYS", 60))
    held = set(sit.techs())
    from .research import Model
    model = Model(sit)

    def calc(m):
        divs = base_div + m.get("naval_invasion_division_cap", 0.0)
        plans = base_plans + m.get("naval_invasion_plan_cap", 0.0)
        days = (base_days + m.get("naval_invasion_prep_days", 0.0)) * (1 + m.get("invasion_preparation", 0.0)) \
            / max(0.1, 1 + m.get("naval_invasion_prep_speed", 0.0))
        return {"divisions": divs, "plans": plans, "prep_days": round(max(0.0, days), 1),
                "capacity": m.get("naval_invasion_capacity", 0.0)}
    now = calc(mods)
    techs = []
    for name, m in _tech_rows(sit):
        if name in held:
            continue
        add = dict(mods)
        for k, v in m.items():
            add[k] = add.get(k, 0.0) + v
        try:
            days = round(model.days(name, 0), 1)
        except (KeyError, TypeError):
            continue   # not in this game's research tree (the other DLC branch of a duplicated technology)
        techs.append({"tech": name, "adds": m, "then": calc(add), "research_days": days})
    techs.sort(key=lambda r: r["research_days"])
    out = {"now": now, "terms": {k: mods.get(k, 0.0) for k in INVASION_KEYS},
           "defines": {"BASE_NAVAL_INVASION_DIVISION_CAP": base_div, "NAVAL_INVASION_PLAN_CAP": base_plans,
                       "NAVAL_INVASION_PREPARE_DAYS": base_days}, "techs": techs}
    if template:
        su = sit.world.sub_units()
        w = sum(_f(((su.get(u) or {}).get("stats") or {}).get("weight")) * n
                for u, n in (template.get("regiments") or {}).items())
        w += sum(_f(((su.get(u) or {}).get("stats") or {}).get("weight")) for u in template.get("support") or [])
        out["template"] = {"name": template.get("name"), "weight": round(w, 2),
                           "convoys_per_division": math.ceil(w) if w else None,
                           "ai_estimate": _f(sit.define("NAI.ESTIMATED_CONVOYS_PER_DIVISION"), None),
                           "convoys_per_wave": math.ceil(w * now["divisions"]) if w else None}
    return out


def text_sea(r, tag="", date=""):
    out = [f"SEA CONTROL for {tag} at {date} ({r['mission']}): our dominance {r['ours']:g} ({r['our_ships']} ships) "
           f"against {r['theirs']:g}; a region needs {r['ratio_needed']:g} x theirs (threshold {r['threshold']:g})"]
    out.append(f"  control one region against their whole fleet: {r['control_one_region']}; short by {r['short_by']:g}; "
               f"regions at once against a concentrated enemy: {r['regions_against_concentration']}")
    if r.get("our_grown"):
        out.append(f"  ours includes +{r['our_grown']['dominance']:g} ({r['our_grown']['ships']:g} ships) from our start "
                   f"naval lines by the war date [prior: lines kept, no new dockyards]")
    for e, x in r["enemies"].items():
        top = ", ".join(f"{h['n']} x {h['hull']} ({h['factor']:g})" for h in x["hulls"][:4])
        out.append(f"  {e}: {x['dominance']:g} from {x['ships']} ships: {top}"
                   + (f"; +{x['grown_dominance']:g} from its start lines by the war date" if x.get("grown") else ""))
    return out


def text_invasion(r, tag="", date=""):
    n = r["now"]
    out = [f"INVASION for {tag} at {date}: {n['divisions']:g} divisions an invasion, {n['plans']:g} plans at once, "
           f"{n['prep_days']:g} days to prepare (terms {r['terms']})"]
    for t in r["techs"][:6]:
        out.append(f"  + {t['tech']} ({t['research_days']} days): {t['adds']} -> {t['then']['divisions']:g} divisions, "
                   f"{t['then']['plans']:g} plans, {t['then']['prep_days']:g} days")
    if r.get("template"):
        t = r["template"]
        out.append(f"  {t['name']}: weight {t['weight']:g} -> {t['convoys_per_division']} convoys a division "
                   f"(AI estimate {t['ai_estimate']}), {t['convoys_per_wave']} a full wave")
    return out
