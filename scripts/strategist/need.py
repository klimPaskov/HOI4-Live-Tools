"""The unit lane's need function, restated for the planner: one definition of need for both.

Source of truth: native/src/exec_units/odds.rs (GroundRules, Fighter, Ground, attack_mult, engaged, p_of_ratio,
closed_form, defence, defenders_needed, attackers_needed) and front.rs (FrontParams defaults, the segment need
= max(per_province x frontage, defenders_needed(enemy on the segment, the hold fighter, entrenched, hold
confidence, 96))). Every function here is the same arithmetic; tests/test_strategist_need.py holds the Rust
tests' cases. Rules come from the defines where the lane reads them (GroundRules::from_defines); the modelling
parameters (width per province and per extra direction, sharpness, entrenchment) are the lane's own defaults,
and the FrontParams can be overridden by the plan's `units.front` exactly as FrontParams::from_plan reads them.

Template classes (Fighter.class, relative to a line infantry division) come from the combat model's division
stats (hoi4facts.divstats, the parity oracle of hoi4_sim op=division) against the enemy's main template on the
date: attack class = sqrt(attack ratio x breakthrough ratio), defence class = sqrt(attack ratio x defence ratio),
where attack = soft x (1 - target hardness) + hard x target hardness. They are written to the plan's
`units.templates` (attack, defence, breakthrough, width, fast), the rows the lane's TemplateBook reads.
"""
import math

# GroundRules::vanilla (odds.rs); the define-backed ones are replaced by rules_from(define)
VANILLA = {"fort_penalty": -0.15, "river_small": -0.3, "river_large": -0.6, "air_full": -0.35,
           "width_per_province": 70.0, "width_extra_direction": 35.0, "sharpness": 2.0, "entrench": 0.1}
# FrontParams::default (front.rs)
FRONT = {"hold_confidence": 0.6, "per_province": 1.0, "frontage_default": 2.0, "enemy_class": 1.0,
         "attack_confidence": 0.65, "entrenched": True}
MAX_N = 96   # front.rs: defenders_needed(.., 96)


def rules_from(define):
    """GroundRules::from_defines; define(name, default) -> number."""
    r = dict(VANILLA)
    r["fort_penalty"] = define("BASE_FORT_PENALTY", r["fort_penalty"])
    r["river_small"] = define("RIVER_CROSSING_PENALTY", r["river_small"])
    r["river_large"] = define("RIVER_CROSSING_PENALTY_LARGE", r["river_large"])
    r["air_full"] = -abs(define("ENEMY_AIR_SUPERIORITY_DEFENSE", -r["air_full"]))
    return r


def front_params(plan):
    """FrontParams::from_plan."""
    p = dict(FRONT)
    f = ((plan or {}).get("units") or {}).get("front") or {}
    for k in ("hold_confidence", "per_province", "frontage_default", "enemy_class", "attack_confidence"):
        if isinstance(f.get(k), (int, float)):
            p[k] = float(f[k])
    return p


def fighter(cls=1.0, width=20.0, strength=1.0, org=1.0, supply=1.0):
    return {"class": cls, "strength": strength, "org": org, "supply": supply, "width": width}


def value(f):
    return (max(f["class"], 0.0) * min(max(f["strength"], 0.0), 1.5) * (0.25 + 0.75 * min(max(f["org"], 0.0), 1.0))
            * (0.5 + 0.5 * min(max(f["supply"], 0.0), 1.0)))


def ground(terrain=0.0, river=0.0, forts=0.0, planning=0.0, air_share=None, weather=0.0, frontage=2.0,
           entrenched=False):
    return {"terrain": terrain, "river": river, "forts": forts, "planning": planning, "air_share": air_share,
            "weather": weather, "frontage": frontage, "entrenched": entrenched}


def attack_mult(g, r):
    air = 0.0 if g["air_share"] is None else (min(max(g["air_share"], 0.0), 1.0) - 0.5) * 2.0 * -r["air_full"]
    return max(0.05, (1 + g["terrain"]) * (1 + g["river"]) * (1 + r["fort_penalty"] * g["forts"]) * (1 + g["planning"])
               * (1 + air) * (1 + g["weather"]))


def engaged(side, frontage, r):
    if not side:
        return 0.0
    cap = max(frontage, 1.0) * (r["width_per_province"] + r["width_extra_direction"])
    used = total = 0.0
    for val, w in sorted(((value(f), max(f["width"], 1.0)) for f in side), key=lambda x: -x[0]):
        if used >= cap:
            break
        used += w
        total += val
    return total


def p_of_ratio(ratio, k):
    if ratio <= 0:
        return 0.0
    x = ratio ** k
    return x / (1 + x)


def closed_form(att, dfn, g, r):
    a = engaged(att, g["frontage"], r) * attack_mult(g, r)
    d = engaged(dfn, g["frontage"], r) * ((1 + r["entrench"]) if g["entrenched"] else 1.0)
    if a <= 0:
        return {"p": 0.0, "ratio": 0.0}
    if d <= 0:
        return {"p": 1.0, "ratio": math.inf}
    return {"p": p_of_ratio(a / d, r["sharpness"]), "ratio": a / d}


def defence(att, dfn, g, r):
    o = closed_form(att, dfn, g, r)
    if not att or o["ratio"] == 0.0 and o["p"] == 0.0:
        return {"p": 1.0, "ratio": 0.0}
    return {"p": 1.0 - o["p"], "ratio": o["ratio"]}


def defenders_needed(att, one, g, r, confidence, mx=MAX_N):
    if not att:
        return 0
    dfn, prev = [], 0.0
    for n in range(1, mx + 1):
        dfn.append(one)
        p = defence(att, dfn, g, r)["p"]
        if p >= confidence:
            return n
        if n > 1 and p - prev < 1e-3:
            return n - 1
        prev = p
    return mx


def attackers_needed(dfn, one, g, r, confidence, mx):
    att = []
    for n in range(1, mx + 1):
        att.append(one)
        if closed_form(att, dfn, g, r)["p"] >= confidence:
            return n
    return mx + 1


def segment_hold_need(enemy_n, frontage, hold, r, p, own_terrain=0.0, river=0.0, own_forts=0.0, air_share=None,
                      weather=0.0):
    """front.rs: the need of one segment at war (floor per contact province, else the odds)."""
    foes = [fighter(p["enemy_class"])] * max(0, int(round(enemy_n)))
    g = ground(own_terrain, river, own_forts, 0.0, None if air_share is None else 1 - air_share, weather, frontage, True)
    floor = math.ceil(p["per_province"] * frontage)
    return max(floor, defenders_needed(foes, hold, g, r, p["hold_confidence"], MAX_N))


def width_room(frontage, r, width):
    """How many divisions of `width` the frontage engages (the lane's width cap)."""
    cap = max(frontage, 1.0) * (r["width_per_province"] + r["width_extra_direction"])
    return max(1, math.ceil(cap / max(width, 1.0)))


# ---------------------------------------------------------------- template classes from the combat model
def _att(s, hardness):
    return s["soft_attack"] * (1 - hardness) + s["hard_attack"] * hardness


def classes(ours, ref):
    """{attack, defence, breakthrough, width} of a division's stats `ours` against the reference (the enemy's main
    template), both as hoi4facts.divstats.division rows."""
    a = _att(ours, ref.get("hardness", 0.0)) / max(1e-6, _att(ref, ours.get("hardness", 0.0)))
    bt = ours["breakthrough"] / max(1e-6, ref["breakthrough"])
    de = ours["defense"] / max(1e-6, ref["defense"])
    return {"attack": round(math.sqrt(max(a, 0) * max(bt, 0)), 3), "defence": round(math.sqrt(max(a, 0) * max(de, 0)), 3),
            "breakthrough": round(bt, 3), "width": ours.get("width") or 20.0}
