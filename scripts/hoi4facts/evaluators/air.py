"""Air side of force sizing: fighters and close air support a front needs, and what the plan builds by the war date.

Plane stats and the air plan belong to the air stream (designer.py, plan_air.rs's `air_situation`); this module only
sizes the counts for force planning, with the same inputs the executor uses.

FIGHTERS per front = enemy fighters x quality x fighter_ratio.
  enemy fighters        the live read when the situation has one (state `enemy_fighters` {tag: planes}, what we
                        see over the front's regions); otherwise the enemy's start OOB fighters plus, with a war
                        date, what their start fighter lines make by then [prior: start lines kept]
  quality               a region's superiority counts planes (every fighter airframe carries air_superiority 1 in
                        vanilla), so the stat alone never separates two fighters; the designs separate in the air
                        battle. The duel (designer.duel, from the NAir defines BIGGEST_AGILITY_FACTOR_DIFF,
                        BIGGEST_SPEED_FACTOR_DIFF, COMBAT_BETTER_AGILITY_DAMAGE_REDUCTION,
                        COMBAT_BETTER_SPEED_DAMAGE_INCREASE) gives E = the damage one of ours deals over the damage one
                        of theirs deals. Every plane in range shoots (COMBAT_MULTIPLANE_CAP lets up to that many of one
                        side fire at each plane of the other), so losses go with the other side's numbers: the
                        square law. Our count wins the exchange when ours / theirs >= 1 / sqrt(E) (above it
                        their numbers fall faster than ours), so quality = 1 / sqrt(E) x (their air_superiority per
                        plane / ours), never below 1 / COMBAT_MULTIPLANE_CAP of it (fewer leave some of their planes
                        unengaged, free to hold the air). Theirs: live designs
                        (state enemy_designs) or their best start variant; ours: the best fighter the designer builds
                        with our techs. Their best design on on-time research is shown beside it as the bound.
  fighter_ratio         the plan's `air_situation.fighter_ratio` (the executor flies wings until ours are that many
                        times theirs); when the plan gives none: parity (1.0), said in the answer
  day one               the count that out-numbers their superiority on the first day (enemy x their per-plane
                        superiority / ours x ratio) is given beside it: below it their superiority holds until the
                        exchange has thinned them.
CLOSE AIR SUPPORT (the most that can still join the battles) = LAND_AIR_COMBAT_MAX_PLANES_PER_ENEMY_WIDTH x the enemy
  width in the battles we fight at once. One battle holds the enemy width that stands in the province: their
  divisions per front province x their fielded template's width, at most the terrain battle width (common/terrain
  combat_width, one direction, weighted by the front's terrain mix); battles at once = the attack axes; never more
  than their whole army's width. More CAS than that does not enter the combat. CAS flies where the fighters win the
  air: none required while fighters fall short (the answer says so).
BUILD BY THE WAR DATE: the need less the wings of that kind in our start OOB, at the IC of our design; the military
  factories that make it from the history's date to the war date (evaluator 4's efficiency curve).
"""
import math

from .. import designer, force as fm, theatre
from . import design

DUEL_DEFINES = ("BIGGEST_AGILITY_FACTOR_DIFF", "BIGGEST_SPEED_FACTOR_DIFF", "COMBAT_BETTER_AGILITY_DAMAGE_REDUCTION",
                "COMBAT_BETTER_SPEED_DAMAGE_INCREASE")


def _first(v, default):
    if isinstance(v, list):
        return v[0] if v else default
    return default if v is None else v


def duel_defines(sit):
    """{define: value} for designer.duel, read from the game (absent keys keep designer's own fallback)."""
    out = {}
    for k in DUEL_DEFINES:
        v = _first(sit.define(k), None)
        if v is not None:
            try:
                out[k] = float(v)
            except (TypeError, ValueError):
                pass
    return out


def quality(sup_ratio, exchange, cap=0.0):
    """(quality, floored): our fighters needed per enemy fighter so ours win the exchange under the square law:
    sup_ratio / sqrt(exchange), at least sup_ratio / cap (COMBAT_MULTIPLANE_CAP) when the cap is read."""
    q = sup_ratio / math.sqrt(exchange) if exchange and exchange != float("inf") else 0.0
    if cap and q < sup_ratio / cap:
        return sup_ratio / cap, True
    return q, False


def enemy_fighters(sit, tags, war_date=None):
    """({tag: fighters}, source). Without a live read: the start OOB wings, plus, with a war date, the fighters their
    start production lines make by then (each line's factories x the efficiency curve from the line's own history
    efficiency (the start factor when it sets none) over the days / the line's plane IC: the history's lines kept to
    the war date [prior: neither new factories nor a switch of lines])."""
    live = sit.state.get("enemy_fighters")
    if isinstance(live, dict) and any(t in live for t in tags):
        return {t: int(live.get(t) or 0) for t in tags}, "live read (state enemy_fighters)"
    out, grown = {}, {}
    for t in tags:
        out[t] = sum(int(a.get("amount") or 0) for a in sit.world.oob(t).get("air") or []
                     if fm.plane_kind(sit.game, a.get("type")) in ("fighter", "heavy_fighter"))
    if war_date:
        from ..world import day_number
        from . import production
        cat = designer.Catalog(sit.game)
        days = max(0, day_number(war_date) - day_number(sit.world.date))
        for t in tags:
            other = sit.other(t)
            eff = production.Efficiency(other)
            variants = {(v.get("name") or v.get("v")): v for v in other.world.country(t).get("variants") or []
                        if v.get("name") or v.get("v")}   # World keeps the variant name under "v"
            add = 0.0
            for ln in other.world.oob(t).get("production") or []:
                if fm.plane_kind(sit.game, ln["type"]) not in ("fighter", "heavy_fighter") or not ln.get("factories"):
                    continue
                v = variants.get(ln.get("version")) or {}
                mods = {k: m for k, m in (v.get("modules") or {}).items() if m and m != "empty"}
                try:
                    ic = float(designer.evaluate(cat, ln["type"], mods)["stats"].get("build_cost_ic") or 0.0)
                except Exception:  # noqa: BLE001 - not a designer airframe: the equipment's own cost
                    ic = float(design.Vehicles.of(sit.game).base_stats(ln["type"]).get("build_cost_ic") or 0.0)
                if ic > 0 and days:
                    e0 = ln.get("efficiency")   # the line's own history efficiency, else the start factor
                    e0 = min(eff.cap, float(e0)) if isinstance(e0, (int, float)) and e0 > 0 else None
                    made = ln["factories"] * eff.ic_per_factory(days, start=e0) / ic
                    add += min(made, float(ln["amount"])) if ln.get("amount") else made   # a finite order stops
            grown[t] = int(add)
            out[t] += grown[t]
        if any(grown.values()):
            return out, (f"start OOB wings + what their start fighter lines make by {war_date} ({days} days: "
                         + ", ".join(f"{t} +{n}" for t, n in grown.items()) + ") [prior: start lines kept]")
    return out, "start OOB wings [prior: not what they build by the war date]"


def _their_fighter(sit, cat, tags, ours=None, dd=None):
    """(stats, name) of the enemy's best fighter: live designs (state enemy_designs) when given, else its start
    variants (modules) on the airframes its fighter wings fly; the best is the one our design fares worst against
    (the lowest duel exchange; without a design of ours, attack x defence x agility x speed) [upper bound: every
    wing flown as the best variant]."""
    frames = set()
    for t in tags:
        for a in sit.world.oob(t).get("air") or []:
            if fm.plane_kind(sit.game, a.get("type")) == "fighter" and a.get("type") in cat.equip:
                frames.add(a["type"])
    cands = []
    live = sit.state.get("enemy_designs") or {}
    for t in tags:
        for v in live.get(t) or []:
            if v.get("type") in cat.equip and fm.plane_kind(sit.game, v["type"]) == "fighter":
                cands.append((t, v, "live"))
    if not cands:
        for t in tags:
            for v in sit.world.country(t).get("variants") or []:
                if v.get("type") in frames:
                    cands.append((t, v, "start variant"))
    best, score = (None, None), None
    for t, v, how in cands:
        mods = {k: m for k, m in (v.get("modules") or {}).items() if m and m != "empty"}
        st = designer.evaluate(cat, v["type"], mods)["stats"]
        if ours:
            e = designer.duel(ours, st, dd)
            s = -e if e != float("inf") else float("-inf")
        else:
            s = (st.get("air_attack", 0.0) or 0.0) * max(st.get("air_defence", 0.0) or 0.0, 1.0) \
                * max(st.get("air_agility", 0.0) or 0.0, 1.0) * max(st.get("maximum_speed", 0.0) or 0.0, 1.0)
        if score is None or s > score:
            best, score = (st, f"{t} {v.get('name') or v['type']} ({', '.join(sorted(mods.values()))}; {how})"), s
    if best[0] is None and frames:
        e = sorted(frames)[0]
        best = (designer.evaluate(cat, e, {})["stats"], f"{e} (no start variant: empty airframe)")
    return best


def _their_on_time(sit, cat, tags):
    """(stats, name) of the best fighter the designer builds with the enemy's techs on time at the date [bound: the
    enemy researches every year's technology on time, which a small research base does not]."""
    best = (None, None)
    for t in tags:
        other = sit.other(t)
        bases, mods = designer.available(cat, set(other.techs()))
        d = (designer.best(cat, "fighter", bases, mods, top=1).get("designs") or [None])[0]
        if d and (best[0] is None or d.get("value", 0) > best[0].get("_value", 0)):
            st = dict(d["stats"])
            st["_value"] = d.get("value", 0)
            best = (st, f"{t} {d['base']} ({', '.join(sorted(d['modules'].values()))}; on-time techs)")
    return best


def battle_width(sit, tags):
    """(terrain width one battle holds, why)."""
    terr = sit.world.terrains()
    shares = None
    try:
        fp = set()
        for t in tags:
            fp |= set(theatre.front_provinces(sit.world, sit.tag, t) or ())
        tw = theatre.terrain_width(sit.world, sorted(fp)) if fp else None
        shares = (tw or {}).get("mix", {}).get("shares")
    except Exception:  # noqa: BLE001 - no map graph: plains below
        shares = None
    rows = {t: theatre.battle_widths(terr[t]).get(1) for t in (shares or {}) if t in terr}
    rows = {t: w for t, w in rows.items() if w}
    if rows:
        tot = sum(shares[t] for t in rows)
        w = sum(shares[t] * rows[t] for t in rows) / tot
        return w, f"terrain mix against {', '.join(tags)}: " + ", ".join(
            f"{t} {shares[t]:.0%} x {rows[t]:g}" for t in rows)
    w = theatre.battle_widths(terr.get("plains") or {}).get(1)
    return (w or 0.0), "no map graph: one plains battle"


def enemy_width(sit, tags, war_date=None, front=None):
    """{per_province, total, front_provinces, why}: the enemy width that stands in one front province and in their
    whole army (divisions x their fielded template's width), from force sizing's `front` when given."""
    from . import force, template
    if front and front.get("their_width_per_province") is not None:
        e = front.get("enemy") or {}
        tot = None
        if front.get("enemy_division_width") is not None:
            tot = float(front["enemy_division_width"]) * float(e.get("divisions") or 0)
        return {"per_province": float(front["their_width_per_province"]), "total": tot,
                "front_provinces": front.get("front_provinces"),
                "why": f"force sizing: {front['their_width_per_province']:g} width a front province"
                       + (f", {e.get('divisions')} divisions" if e.get("divisions") else "")}
    divs, prov, width, names = 0, set(), None, []
    try:
        b = template.Builder(sit, None, list(tags), designs=False)
        est, ewhy = template.enemy_division(b)
        width = float((est or {}).get("width") or 0.0) or None
        names.append(ewhy)
    except Exception:  # noqa: BLE001 - no enemy template: width unknown
        width = None
    for t in tags:
        divs += force.enemy_army(sit, t, war_date)["divisions"]
        try:
            prov |= set(theatre.front_provinces(sit.world, sit.tag, t) or ())
        except Exception:  # noqa: BLE001 - no map graph
            pass
    if not width or not prov:
        return {"per_province": None, "total": (divs * width) if width else None, "front_provinces": len(prov),
                "why": "no enemy template or no land front: the terrain width stands"}
    return {"per_province": divs * width / len(prov), "total": divs * width, "front_provinces": len(prov),
            "why": f"{divs} divisions x {width:g} width ({names[0]}) over {len(prov)} front provinces"}


def _ours(sit, kind):
    return sum(int(a.get("amount") or 0) for a in sit.world.oob(sit.tag).get("air") or []
               if fm.plane_kind(sit.game, a.get("type")) in kind)


def build_by(sit, need, have, design_stats):
    """{to_build, ic_each, days, factories, why}: planes still to make by the situation's date (the war date) from the
    history's date, and the military factories that make them over those days (evaluator 4's efficiency curve)."""
    from ..world import day_number
    from . import production
    days = max(0, day_number(sit.date) - day_number(sit.world.date))
    ic = float((design_stats or {}).get("build_cost_ic") or 0.0)
    to_build = max(0, int(need) - int(have))
    per_factory = production.Efficiency(sit).ic_per_factory(days) if days else 0.0
    factories = math.ceil(to_build * ic / per_factory) if (to_build and ic and per_factory) else 0
    return {"need": int(need), "have": int(have), "to_build": to_build, "ic_each": round(ic, 2), "days": days,
            "ic_per_factory": round(per_factory, 1), "factories": factories,
            "why": (f"{need} - {have} in the start OOB = {to_build} x {ic:g} IC / {per_factory:,.0f} IC one factory "
                    f"makes in {days} days = {factories} factories from {sit.world.date}" if days else
                    "no days to the war date: nothing to schedule")}


def need(sit, enemies=None, axes=1, fighter_ratio=None, war_date=None, front=None):
    """{fighters, cas, build, terms, why} for one front against `enemies` with `axes` attack axes (enemy fighters grown
    to war_date by their start lines when given; `front` = force sizing's answer, which carries the enemy width)."""
    tags, _ = sit.enemies(enemies)
    cat = designer.Catalog(sit.game)
    fighters, src = enemy_fighters(sit, tags, war_date)
    total = sum(fighters.values())
    bases, mods = designer.available(cat, set(sit.techs()))
    ours = (designer.best(cat, "fighter", bases, mods, top=1).get("designs") or [None])[0]
    dd = duel_defines(sit)
    cap = float(_first(sit.define("COMBAT_MULTIPLANE_CAP"), 0) or 0)
    floored = False
    theirs, their_e = _their_fighter(sit, cat, tags, ours["stats"] if ours else None, dd)
    q = q_sup = exch = None
    if ours and theirs:
        a_us = ours["stats"].get("air_superiority") or 0.0
        a_them = theirs.get("air_superiority") or 0.0
        q_sup = (a_them / a_us) if a_us > 0 else None
        exch = designer.duel(ours["stats"], theirs, dd)
        if q_sup is not None:
            q, floored = quality(q_sup, exch, cap)
    bound = None
    try:
        on_time, on_time_e = _their_on_time(sit, cat, tags)
        if ours and on_time:
            e2 = designer.duel(ours["stats"], on_time, dd)
            q2, _ = quality(q_sup or 1.0, e2, cap)
            bound = {"their_design": on_time_e, "exchange": e2, "quality": round(q2, 3),
                     "fighters": math.ceil(round(total * q2 * (fighter_ratio or 1.0), 6))}
    except Exception:  # noqa: BLE001 - the bound is a side line; never blocks the answer
        bound = None
    ratio = fighter_ratio if fighter_ratio is not None else 1.0
    ratio_src = "plan air_situation.fighter_ratio" if fighter_ratio is not None else \
        "parity (the plan gives no air_situation.fighter_ratio)"
    want_f = math.ceil(round(total * (q if q is not None else 1.0) * ratio, 6)) if total else 0
    day_one = math.ceil(round(total * (q_sup if q_sup is not None else 1.0) * ratio, 6)) if total else 0
    per_width = float(_first(sit.define("LAND_AIR_COMBAT_MAX_PLANES_PER_ENEMY_WIDTH"), 0) or 0)
    width, wwhy = battle_width(sit, tags)
    ew = enemy_width(sit, tags, war_date, front)
    per_battle = min(width, ew["per_province"]) if ew.get("per_province") else width
    n_axes = max(1, int(axes))
    engaged = per_battle * n_axes
    capped_by_army = ew.get("total") is not None and ew["total"] < engaged
    if capped_by_army:
        engaged = ew["total"]
    cas = int(per_width * engaged)
    have_cas = any(fm.plane_kind(sit.game, b) == "cas" for b in bases)
    cas_design = None
    if have_cas:
        cas_design = (designer.best(cat, "cas", bases, mods, top=1).get("designs") or [None])[0]
    build = {"fighters": build_by(sit, want_f, _ours(sit, ("fighter", "heavy_fighter")),
                                  ours["stats"] if ours else None),
             "cas": build_by(sit, cas if have_cas else 0, _ours(sit, ("cas",)),
                             cas_design["stats"] if cas_design else None)}
    terms = {"enemy_fighters": fighters, "enemy_fighters_from": src, "their_airframe": their_e,
             "their_air_superiority": theirs.get("air_superiority") if theirs else None,
             "our_design": ({"base": ours["base"], "modules": ours["modules"]} if ours else None),
             "our_air_superiority": ours["stats"].get("air_superiority") if ours else None,
             "superiority_ratio": round(q_sup, 3) if q_sup is not None else None,
             "quality_ratio": round(q, 3) if q is not None else None, "exchange": exch,
             "duel_defines": dd, "multiplane_cap": cap, "quality_floored": floored, "on_time_bound": bound,
             "fighter_ratio": ratio, "fighter_ratio_from": ratio_src, "fighters_day_one": day_one,
             "planes_per_enemy_width": per_width, "battle_width": round(width, 1), "battle_width_from": wwhy,
             "enemy_width": {k: (round(v, 1) if isinstance(v, float) else v) for k, v in ew.items()},
             "width_per_battle": round(per_battle, 1), "capped_by_army": capped_by_army,
             "axes": n_axes, "src": sit.define_src("LAND_AIR_COMBAT_MAX_PLANES_PER_ENEMY_WIDTH")}
    if q is not None:
        why_f = (f"{total} enemy fighters ({src}) x quality {q:.3f} (= superiority per plane {q_sup:g} (their "
                 f"{their_e} {terms['their_air_superiority']:g} / our best {terms['our_air_superiority']:g}) / "
                 f"sqrt(exchange {exch:g} kills per loss)"
                 + (f", floored at 1 / COMBAT_MULTIPLANE_CAP {cap:g}: fewer leave some of theirs unengaged" if floored
                    else "") + f") x {ratio:g} ({ratio_src}); out-numbering their "
                 f"superiority from the first day takes {day_one}")
        if bound:
            why_f += (f"; bound: against their on-time design {bound['their_design']} the exchange is "
                      f"{bound['exchange']:g} and the need {bound['fighters']}")
    else:
        why_f = f"{total} enemy fighters ({src}) x {ratio:g} ({ratio_src}); no fighter of ours or theirs to compare"
    why_c = (f"{per_width:g} planes per enemy width x {per_battle:.0f} enemy width a battle (terrain {width:.0f}: {wwhy};"
             f" enemy {ew['why']}) x {n_axes} battles at once (attack axes)"
             + (f", capped by their whole army's width {ew['total']:.0f}" if capped_by_army else "")
             + ("" if have_cas else "; we have no close-air-support airframe yet"))
    return {"enemies": tags, "fighters": want_f, "cas": cas if have_cas else 0, "cas_cap": cas,
            "cas_per_axis": int(per_width * per_battle),
            "cas_requires": "the fighters win the air over the axes first", "build": build, "terms": terms,
            "why": {"fighters": why_f, "cas": why_c}}
