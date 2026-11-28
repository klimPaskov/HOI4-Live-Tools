"""7. Capitulation path: which enemy states to take, in what order, and where the army may stop, by province worth.

Inputs, all read:
  history/states         the enemy's owned states, their cores, provinces and victory points (World.states at the date)
  common/defines         NCountry.VICTORY_POINT_WORTH_FACTOR (province worth = 1 + factor x victory points),
                         BASE_SURRENDER_LIMIT, MIN_SURRENDER_LIMIT, SURRENDER_LIMIT_MULT_FOR_COUNTRIES_WITH_NO_CORES,
                         MAP_SCALE_PIXEL_TO_KM
  ideas, war support     the enemy's surrender limit (derive.surrender: base + its ideas' surrender_limit, low war
                         support, collaboration), or a given limit (a live read, the plan's surrender_limit)
  the map                provinces, centroids, terrain movement_cost (common/terrain), supply hubs
                         (map/supply_nodes.txt), state adjacency (mapgraph)
  live                   state controllers (a snapshot's wars.states_controlled) start the path from what we hold

Worth: each province of the enemy's own core land counts 1 + VICTORY_POINT_WORTH_FACTOR x its victory points; owned land
that is not its core counts 0 (the measure engineer 109's executor uses; the capitulation formula still waits for its
live read, C1). Needed = limit x the total worth (x SURRENDER_LIMIT_MULT_FOR_COUNTRIES_WITH_NO_CORES when it owns no
core). Path: from our start line (our provinces bordering the enemy), each step takes the enemy state bordering what we
hold with the most worth per cost, cost = the cheapest route from our line to the state's best province: centroid km x
the terrain's movement_cost per step [?: rivers and forts are the battle's, not counted]. Bounds: the path is cut after
each state that holds a supply hub (the army's next supply base); the bound in which the running worth reaches the
needed worth is where the army may stop; the states after it are not needed for the capitulation.
"""
import heapq
import math

from .. import derive


def _f(v, d=0.0):
    if isinstance(v, (list, tuple)):
        v = v[0] if v else None
    try:
        return float(v)
    except (TypeError, ValueError):
        return d


def worth(sit, enemy):
    """{state: {"worth", "provinces", "core", "vp", "name"}} of the enemy's owned states and the factor's source."""
    factor = _f(sit.define("VICTORY_POINT_WORTH_FACTOR"), 10.0)
    states = sit.world.states()
    out = {}
    for sid, st in states.items():
        if st.get("owner") != enemy:
            continue
        core = enemy in (st.get("cores") or [])
        vps = {int(p): _f(v) for p, v in (st.get("vps") or {}).items()}
        provs = [int(p) for p in st.get("provinces") or []]
        w = sum(1 + factor * vps.get(p, 0.0) for p in provs) if core else 0.0
        out[sid] = {"name": st.get("name"), "worth": round(w, 2), "provinces": provs, "core": core,
                    "vp": round(sum(vps.values()), 2)}
    return out, factor


def limit_of(sit, enemy, limit=None, war_support=None, collaboration=0.0, has_core=True):
    if limit is not None:
        lim, how = float(limit), "given"
    else:
        s = derive.surrender(sit.game, enemy, sit.world.ctx_for(enemy), sit.world.date, war_support=war_support,
                             collaboration=collaboration)
        row = (s["war_support"].get(s["war_support"].get("applies")) or {}) if s["war_support"].get("applies") != \
            "limit" else {}
        lim = row.get("limit", s["limit"])
        how = (f"derive.surrender: BASE_SURRENDER_LIMIT {s['base']:g} + ideas {s['modifiers'] or 'none'}"
               + (f", low war support {row.get('malus'):g}" if row.get("malus") else "")
               + (f", collaboration {collaboration:g}" if collaboration else ""))
    if not has_core:
        m = _f(sit.define("SURRENDER_LIMIT_MULT_FOR_COUNTRIES_WITH_NO_CORES"), 1.0)
        lim *= m
        how += f"; x SURRENDER_LIMIT_MULT_FOR_COUNTRIES_WITH_NO_CORES {m:g} (no core owned)"
    return lim, how


def _held_by_us(sit):
    live = (sit.state.get("wars") or {}).get("states_controlled")
    if isinstance(live, list) and live:
        return {int(x) for x in live if str(x).isdigit()}, "live: states we control"
    return set(sit.world.owned_states(sit.tag)), "our owned states at the date"


def _costs(g, sources, allowed, km_per_px):
    """Dijkstra over land provinces in `allowed`: cost = centroid km x the destination's terrain movement_cost."""
    provs, adj = g["provinces"], g["adj"]
    tc = g.get("terrain_costs") or {}
    dist = {s: 0.0 for s in sources}
    heap = [(0.0, s) for s in dist]
    heapq.heapify(heap)
    while heap:
        d, u = heapq.heappop(heap)
        if d > dist.get(u, math.inf):
            continue
        for v, e in adj.get(u, {}).items():
            if e.get("impassable") or v not in allowed or provs.get(v, {}).get("type") != "land":
                continue
            a, b = provs[u].get("xy") or [0, 0], provs[v].get("xy") or [0, 0]
            km = math.hypot(a[0] - b[0], a[1] - b[1]) * km_per_px
            nd = d + km * float(tc.get(provs[v].get("terrain"), 1.0) or 1.0)
            if nd < dist.get(v, math.inf):
                dist[v] = nd
                heapq.heappush(heap, (nd, v))
    return dist


def path(sit, enemy, limit=None, war_support=None, collaboration=0.0):
    g = sit.world.graph()
    states, factor = worth(sit, enemy)
    total = sum(s["worth"] for s in states.values())
    has_core = any(s["core"] for s in states.values())
    if not has_core:   # no core owned: worth falls back to every owned province (the limit is cut instead)
        for s in states.values():
            s["worth"] = round(len(s["provinces"]) + factor * s["vp"], 2)
        total = sum(s["worth"] for s in states.values())
    lim, lim_how = limit_of(sit, enemy, limit, war_support, collaboration, has_core)
    need = lim * total
    out = {"enemy": enemy, "factor": factor, "total_worth": round(total, 1), "limit": round(lim, 4),
           "limit_from": lim_how, "needed": round(need, 1), "states": [], "bounds": []}
    if not g:
        out["error"] = "no map graph: the path cannot be ordered"
        return out
    km = _f(sit.define("MAP_SCALE_PIXEL_TO_KM"), 1.0)
    hubs = g.get("supply_hubs") or {}
    held, held_how = _held_by_us(sit)
    out["start_from"] = held_how
    pstate = {p: r.get("state") for p, r in g["provinces"].items()}
    ours = {p for p, s in pstate.items() if s in held}
    enemy_provs = {p for s in states.values() for p in s["provinces"]}
    allowed = ours | enemy_provs
    taken, run, order = set(), 0.0, []
    front = {p for p in ours if any(v in enemy_provs for v in g["adj"].get(p, {}))}
    if not front:
        out["error"] = f"no border between our land and {enemy}'s (sea or a third country between)"
        return out
    while len(taken) < len(states):
        dist = _costs(g, front, allowed, km)
        best = None
        for sid, s in states.items():
            if sid in taken:
                continue
            reach = [dist[p] for p in s["provinces"] if p in dist]
            if not reach:
                continue
            cost = max(min(reach), 1.0)
            score = s["worth"] / cost
            if best is None or score > best[0] or (score == best[0] and s["worth"] > states[best[1]]["worth"]):
                best = (score, sid, cost)
        if best is None:
            break
        _, sid, cost = best
        s = states[sid]
        taken.add(sid)
        run += s["worth"]
        hub = max((hubs.get(p, 0) for p in s["provinces"]), default=0)
        order.append({"state": sid, "name": s["name"], "worth": s["worth"], "core": s["core"], "vp": s["vp"],
                      "cost": round(cost, 1), "worth_per_cost": round(s["worth"] / cost, 4),
                      "running": round(run, 1), "share": round(run / total, 4) if total else None,
                      "supply_hub": hub or None})
        front |= set(s["provinces"])
    out["states"] = order
    bound, bounds = [], []
    for row in order:
        bound.append(row)
        if row["supply_hub"] or row is order[-1]:
            bounds.append({"states": [r["state"] for r in bound], "names": [r["name"] for r in bound],
                           "ends_at_hub": bool(row["supply_hub"]), "worth": round(sum(r["worth"] for r in bound), 1),
                           "running": row["running"], "share": row["share"]})
            bound = []
    stop = next((i for i, b in enumerate(bounds) if b["running"] >= need - 1e-6), None)
    for i, b in enumerate(bounds):
        b["capitulates"] = (i == stop)
        b["needed"] = stop is None or i <= stop
    out["bounds"] = bounds
    out["stop_bound"] = stop
    cap_state = next((r for r in order if r["running"] >= need - 1e-6), None)
    out["capitulates_after"] = cap_state["state"] if cap_state else None
    out["not_needed"] = [r["state"] for r in order[order.index(cap_state) + 1:]] if cap_state else []
    return out


def text(r, tag="", date=""):
    out = [f"CAPITULATION PATH {tag} against {r['enemy']} at {date}: total worth {r['total_worth']:g} "
           f"(1 + {r['factor']:g} x VP a core province), limit {r['limit']:g} ({r['limit_from']}), "
           f"needed {r['needed']:g}"]
    if r.get("error"):
        return out + [f"  {r['error']}"]
    out.append(f"  start: {r.get('start_from')}; capitulates after state {r['capitulates_after']}; "
               f"{len(r['not_needed'])} states not needed")
    for i, b in enumerate(r["bounds"]):
        tagb = " <- CAPITULATION" if b["capitulates"] else ("" if b["needed"] else " (not needed)")
        out.append(f"  bound {i + 1}: {', '.join(str(n) for n in b['names'])} -> worth {b['worth']:g}, running "
                   f"{b['running']:g} ({b['share']:.0%}){' ends at a supply hub' if b['ends_at_hub'] else ''}{tagb}")
    return out
