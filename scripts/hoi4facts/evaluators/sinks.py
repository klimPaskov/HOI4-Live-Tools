"""Idle sinks (owner, 29 Nov 2026): what each resource that piles up buys when the plan has no row due for it, as the
evaluators rank it, for the plan's `idle_sinks` key (read by the executor: the doctrine fill, the politics lane).

  army_experience   force.subdoctrines: every open land subdoctrine with a positive value (the summed relative battle
                    ratio gain over our line, attacker and armour templates), best first; the executor puts the best
                    one the game offers on an empty track
  political_power   valued at run time from the seats' own options (the executor's pick_value, the value model of
                    value.py): no list here
  every other pool  held, with the reason: no evaluator ranks what it buys yet (nothing is invented)

A dated saving (`saving_for: {what, until}`) is the plan engineer's: `merge` keeps it from the plan it updates.
"""

HELD = {
    "navy_experience": "no evaluator ranks the naval doctrines or naval designs yet",
    "air_experience": "no evaluator ranks the air doctrines yet (evaluators/air.py sizes the wings, it ranks no doctrine)",
    "command_power": "no evaluator ranks general traits or command-power abilities yet",
    "mio_points": "no evaluator ranks MIO traits yet",
    "operatives": "no evaluator ranks intelligence operations or networks yet",
    "scientists": "no evaluator ranks special projects yet",
    "breakthrough_points": "no evaluator ranks special projects yet",
    "civilian_factories": "spent by the plan's construction rows and the construction lane's own fill "
                          "(evaluators/construction.py builds the rows); no separate ranking",
    "military_factories": "spent by the plan's production rows and the production lane's need "
                          "(evaluators/production.py builds the rows); no separate ranking",
}


def land_ranking(sub):
    """[{id, track, value, why}] from force.subdoctrines' result: open candidates with a positive value, best first."""
    rows = []
    for t in sub.get("tracks") or []:
        for c in t.get("candidates") or []:
            if c.get("gate") is not None or not (c.get("value") or 0) > 0:
                continue
            rows.append({"id": c["subdoctrine"], "track": t["track"], "value": round(float(c["value"]), 4),
                         "why": f"battle ratio {float(c['value']):+.4f} summed over line, attacker and armour"
                                + (f"; not valued: {', '.join(c['not_valued'][:4])}" if c.get("not_valued") else "")})
    rows.sort(key=lambda r: -r["value"])
    return rows


def build(sit, enemies=None, planning_days=14, war_date=None):
    """The `idle_sinks` plan value for the country of `sit`."""
    from . import force
    out = {}
    try:
        sub = force.subdoctrines(sit, enemies, planning_days=planning_days, war_date=war_date)
        rows = land_ranking(sub)
        out["army_experience"] = ({"evaluator": "force.subdoctrines", "rank": {"land": rows}} if rows else
                                  {"held": "force.subdoctrines values no open land subdoctrine above zero"})
    except Exception as e:  # an evaluator that cannot run leaves the pool held with its reason
        out["army_experience"] = {"held": f"force.subdoctrines could not run: {e}"[:300]}
    out["political_power"] = {"evaluator": "pick_value at run time (each seat's options against its holder; "
                                           "politics_auto.by_value)"}
    for pool, why in HELD.items():
        out[pool] = {"held": why}
    return out


def merge(plan_sinks, built):
    """`built` with each pool's `saving_for` kept from the plan's current `idle_sinks` (the plan engineer's)."""
    out = {k: dict(v) for k, v in built.items()}
    for pool, cur in (plan_sinks or {}).items():
        if isinstance(cur, dict) and cur.get("saving_for"):
            out.setdefault(pool, {})["saving_for"] = cur["saving_for"]
    return out


def text(r, tag, date):
    out = [f"IDLE SINKS for {tag} at {date}"]
    for pool, v in r.items():
        if v.get("rank"):
            for folder, rows in v["rank"].items():
                out.append(f"  {pool} ({v.get('evaluator')}), {folder}: " + ", ".join(
                    f"{x['id']} [{x.get('track')}] {x['value']:+.4f}" for x in rows[:8]))
        elif v.get("held"):
            out.append(f"  {pool}: held: {v['held']}")
        else:
            out.append(f"  {pool}: {v.get('evaluator')}")
    return out
