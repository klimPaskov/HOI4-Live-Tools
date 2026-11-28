"""17. Experience income by source: army, navy and air experience a day from each source the country can buy or run,
what each costs, and the date a price (a doctrine, a subdoctrine) is reached.

Inputs, all read:
  common/characters + common/country_leader   advisors with experience_gain_<branch> in their traits (the power sinks
                    of evaluators/focus.pp_sinks: open now, not held), their political power cost
  ideas, the country leader, techs, a live read   experience_gain_<branch> held (a daily gain) and
                    experience_gain_<branch>_factor (multiplies every daily gain of the branch [?: the game may apply the
                    factor to combat and training gains only])
  common/defines    NMilitary.TRAINING_MAX_DAILY_COUNTRY_EXP (army exercises, a daily cap reached by a few divisions
                    exercising); NNavy.TRAINING_DAILY_COUNTRY_EXP_FACTOR, _SHIP_RATIO_FACTOR, _MANPOWER_FACTOR,
                    _MANPOWER_RATIO_FACTOR, TRAINING_MAX_DAILY_COUNTRY_EXP (the define file's own formula for ships
                    on training); NAir.AIR_WING_COUNTRY_XP_FROM_TRAINING_FACTOR (per wing on training [?]),
                    AIR_WING_XP_TRAINING_MAX / AIR_WING_XP_TRAINING_MISSION_GAIN_DAILY (days until a wing's training
                    stops paying)
  ships             hull manpower (common/units/equipment, the hull chain) of the fleets: the live read's ship count
                    scales the history's fleets when given

Navy training a day = min(TRAINING_MAX_DAILY_COUNTRY_EXP, FACTOR x (SHIP_RATIO_FACTOR x training ships / ships +
MANPOWER_FACTOR x training manpower + MANPOWER_RATIO_FACTOR x training manpower / ships)).
Checked against the 1936 Germany studies (g115a, g126b, g129a): navy 0.424 computed (38 ships, 19,800 manpower) against
0.41 read; army 0.30 (Keitel) + 0.08 (exercises) against 0.31 (exercises failed) and 0.37-0.38 (exercises ran); air
0.042 (14 wings x 0.003) against 0.047. Training without fuel pays nothing (OUT_OF_FUEL_TRAINING_XP_GAIN_MULT; the
studies read 0.0013 air and 0.08 navy a day at fuel 0): every training source is conditional on the fuel ledger.
"""
from .. import calc

BRANCHES = ("army", "navy", "air")


def _f(v, d=0.0):
    if isinstance(v, (list, tuple)):
        v = v[0] if v else None
    try:
        return float(v)
    except (TypeError, ValueError):
        return d


def _define(sit, key, default):
    return _f(sit.define(key), default)


def _hull_manpower(sit):
    """{hull: manpower} through the hull chain (designer catalog)."""
    from .design import Vehicles
    v = Vehicles.of(sit.game)

    def mp(h):
        return _f(v.base_stats(h).get("manpower"), 0.0) if h in v.equip else 0.0
    return mp


def fleet(sit):
    """(ships, manpower, how): every ship of the history's fleets with its hull manpower; a live navy read's ship
    count replaces the count and scales the manpower."""
    mp = _hull_manpower(sit)
    ships = man = 0.0
    for f in sit.world.oob(sit.tag).get("fleets") or []:
        for u in f.get("units") or []:
            n = _f(u.get("n"), 1.0)
            ships += n
            man += n * mp(u.get("hull"))
    how = f"history fleets: {ships:g} ships, {man:g} manpower (hull manpower through the hull chain)"
    live = (sit.state.get("navy") or {}).get("ships")
    if isinstance(live, (int, float)) and live > 0 and ships > 0:
        man *= live / ships
        how += f"; live read {live:g} ships (manpower scaled)"
        ships = float(live)
    return ships, man, how


def navy_training(sit, training_ships=None, ships=None, manpower=None):
    """The navy's daily experience from ships on training (all ships unless training_ships is given)."""
    if ships is None or manpower is None:
        ships, manpower, how = fleet(sit)
    else:
        how = "given"
    if not ships:
        return {"xp_day": 0.0, "how": "no ships"}
    t = ships if training_ships is None else min(float(training_ships), ships)
    tm = manpower * t / ships
    fac = _define(sit, "NNavy.TRAINING_DAILY_COUNTRY_EXP_FACTOR", 0.0)
    sr = _define(sit, "NNavy.TRAINING_DAILY_COUNTRY_EXP_SHIP_RATIO_FACTOR", 0.0)
    mf = _define(sit, "NNavy.TRAINING_DAILY_COUNTRY_EXP_MANPOWER_FACTOR", 0.0)
    mr = _define(sit, "NNavy.TRAINING_DAILY_COUNTRY_EXP_MANPOWER_RATIO_FACTOR", 0.0)
    cap = _define(sit, "NNavy.TRAINING_MAX_DAILY_COUNTRY_EXP", 1.0)
    raw = fac * (sr * t / ships + mf * tm + mr * tm / ships)
    return {"xp_day": round(min(cap, raw), 4), "ships": ships, "training_ships": t, "manpower": round(tm),
            "cap": cap, "how": f"min({cap:g}, {fac:g} x ({sr:g} x {t:g}/{ships:g} + {mf:g} x {tm:.0f} + {mr:g} x "
                                f"{tm:.0f}/{ships:g})); {how}"}


def air_wings(sit):
    live = (sit.state.get("air") or {}).get("wings")
    if isinstance(live, list) and live:
        return len(live), "live read"
    wings = sit.world.oob(sit.tag).get("air") or []
    return len(wings), "history air OOB"


def air_training(sit, wings=None):
    per = _define(sit, "NAir.AIR_WING_COUNTRY_XP_FROM_TRAINING_FACTOR", 0.0)
    how = "given"
    if wings is None:
        wings, how = air_wings(sit)
    days = None
    mx = _define(sit, "NAir.AIR_WING_XP_TRAINING_MAX", 0.0)
    gain = _define(sit, "NAir.AIR_WING_XP_TRAINING_MISSION_GAIN_DAILY", 0.0)
    if mx and gain:
        days = round(mx / gain, 1)
    return {"xp_day": round(per * wings, 4), "wings": wings, "pays_days": days,
            "how": f"{per:g} a wing on training [?: per wing] x {wings} wings ({how}); a wing stops gaining after "
                   f"AIR_WING_XP_TRAINING_MAX / MISSION_GAIN_DAILY = {days} days"}


def evaluate(sit, target=None, branch="army", until=None):
    """{branch: {"held": [...], "buy": [...], "training": {...}, "income": xp a day held + training,
    "best_income": with every listed buy}, "target": {...}}."""
    from .focus import pp_sinks
    mods, rows = sit.modifiers()
    out = {}
    sinks = pp_sinks(sit)
    pp = calc.pp_rates(sit.world, *calc.pp_modifiers(sit.world, sit.tag),
                       stability=calc.start_stability(sit.world, sit.tag))
    for br in BRANCHES:
        key = f"experience_gain_{br}"
        factor = 1.0 + mods.get(key + "_factor", 0.0)
        held = [{"source": src, "xp_day": round(v * factor, 4)} for src, k, v in rows if k == key and v]
        buys = []
        for name, kind, cost, m in sinks:
            if m.get(key):
                g = m[key] * factor
                buys.append({"source": name, "slot": kind, "pp": cost, "xp_day": round(g, 4),
                             "xp_per_pp_year": round(g * 365 / cost, 3) if cost else None,
                             "pp_days": round(cost / pp["per_day_focus"], 1) if pp["per_day_focus"] > 0 else None})
        buys.sort(key=lambda r: -(r["xp_per_pp_year"] or 0))
        if br == "army":
            ex = _define(sit, "NMilitary.TRAINING_MAX_DAILY_COUNTRY_EXP", 0.0)
            training = {"xp_day": round(ex * factor, 4), "how": f"army exercises: NMilitary.TRAINING_MAX_DAILY_COUNTRY_EXP "
                                                              f"{ex:g} a day (a cap; a few divisions exercising reach it)"}
        elif br == "navy":
            training = navy_training(sit)
            training["xp_day"] = round(training["xp_day"] * factor, 4)
        else:
            training = air_training(sit)
            training["xp_day"] = round(training["xp_day"] * factor, 4)
        income = sum(h["xp_day"] for h in held) + training["xp_day"]
        best_slot = {}
        for b in buys:   # one advisor per slot (a slot holds one)
            if b["slot"] not in best_slot or b["xp_day"] > best_slot[b["slot"]]["xp_day"]:
                best_slot[b["slot"]] = b
        out[br] = {"factor": round(factor, 4), "held": held, "buy": buys, "training": training,
                   "income": round(income, 4),
                   "best_income": round(income + sum(b["xp_day"] for b in best_slot.values()), 4),
                   "best_buys": sorted(best_slot)}
    if target:
        br = out[branch]
        have = _f((sit.state.get("experience") or {}).get(branch), 0.0)
        need = max(0.0, float(target) - have)
        res = {"branch": branch, "target": float(target), "have": have}
        for label, inc in (("held_and_training", br["income"]), ("with_best_buys", br["best_income"])):
            res[label] = {"xp_day": inc, "days": round(need / inc, 1) if inc > 0 else None}
            if inc > 0:
                from ..world import add_days
                res[label]["date"] = add_days(sit.date, int(-(-need // inc)))
        out["target"] = res
    return out


def text(r, tag="", date=""):
    out = [f"EXPERIENCE INCOME for {tag} at {date}"]
    for br in BRANCHES:
        x = r[br]
        out.append(f"  {br}: {x['income']:g} a day held + training; {x['best_income']:g} with the best buy per slot "
                   f"({', '.join(x['best_buys']) or 'none'}); factor x{x['factor']:g}")
        for h in x["held"]:
            out.append(f"    held: {h['source']} {h['xp_day']:g} a day")
        out.append(f"    training: {x['training']['xp_day']:g} a day ({x['training']['how']})")
        for b in x["buy"][:6]:
            out.append(f"    buy: {b['source']} ({b['slot']}, {b['pp']:g} PP = {b['pp_days']} days of power) "
                       f"{b['xp_day']:g} a day, {b['xp_per_pp_year']:g} XP a year per PP")
    t = r.get("target")
    if t:
        out.append(f"  target {t['target']:g} {t['branch']} XP (have {t['have']:g}): "
                   f"{t['held_and_training'].get('date')} held + training, {t['with_best_buys'].get('date')} with "
                   f"the best buys")
    return out
