"""The idle facts as first-class issue rows, each with its days idle, kept current every full snapshot.

Stream 2 (c9q-S1936): the idle table (idle_by_sink) read `days_open 0` for every sink in 1945 while the focus slot
had been empty for 1439 game days, 48 of 49 military factories on no line, five research slots empty and 2000
political power banked. The executor's idle watchdog (seat C) needs one row per idle fact with how long it has
been idle; these are those rows.

One row per fact (key `idle:<fact>[:<subject>]`), read from the snapshot only (no game file, no price from the
files), general for any country and mod:

  focus                 the game's no_national_focus mark
  research_slot:<n>     slot n researches nothing
  military_factories    military factories on no production line (amount: how many)
  dockyards             dockyards on no line
  civilian_factories    civilian factories idle with nothing to build
  political_power       power above the judged level: the pick being saved for (politics.saving_for) or the
                        plan's reserve (horizons[].targets.pp_reserve), plus PP_STEP, at least PP_STEP
  experience:<pool>     army / navy / air experience at or above the cheapest buy its doctrine folder shows
                        (else XP_STEP)
  officer_corps         the game's modify_officer_corps mark
  doctrine              the game's doctrines_available mark
  operatives            operatives idle, or the game's operative_recruitable mark
  deployment            the game's deployment_ready mark (trained divisions waiting)
  air_wings             wings with no mission (amount: how many)
  fleets                task forces on hold with no mission
  armies                armies with divisions and no order

A row reads `idle` true/false, or `unread` when its part of the snapshot is missing (an unread part never
starts, extends or ends a spell). `since` is the game date the current spell began; `days_idle` the game days
since. The detector raises each idle row as an issue (code `idle:<fact>`) and closes it only on a read that
shows the fact used.
"""
from __future__ import annotations

from .runlogs import date_of_days

PP_STEP = 150.0     # about one adviser or law: power beyond the planned need by this much is idle
PP_CAP = 2000.0     # the game's cap: power there is lost every day
XP_STEP = 100.0

# fact -> (lane, war deadline days, peace deadline days, why)
FACTS = {
    "focus": ("focus", 1, 1, "a day without a national focus is a day of the tree lost"),
    "research_slot": ("research", 1, 1, "an empty slot loses a day of research each day"),
    "military_factories": ("production", 2, 3, "a military factory on no line produces nothing"),
    "dockyards": ("dockyards", 7, 7, "a dockyard on no line builds nothing"),
    "civilian_factories": ("construction", 3, 3, "an idle civilian factory builds nothing"),
    "political_power": ("politics", 14, 30, "power above the next planned need buys nothing; at the cap it is lost"),
    "experience": ("officer_corps", 14, 30, "experience banked buys nothing until it is spent"),
    "officer_corps": ("officer_corps", 30, 30, "an officer corps pick left open gives nothing"),
    "doctrine": ("extras", 7, 14, "a doctrine affordable and not taken gives nothing"),
    "operatives": ("intelligence", 14, 30, "an operative at home or a slot unfilled builds no network"),
    "deployment": ("training", 7, 14, "trained divisions waiting to deploy fight nowhere"),
    "air_wings": ("air_plan", 2, 14, "planes on the ground with no mission do nothing"),
    "fleets": ("navy", 14, 30, "a task force on hold with no mission does nothing"),
    "armies": ("war", 1, 30, "an army with no order fights only where its divisions wander"),
}
CODE_PREFIX = "idle:"


def _g(d, *path):
    for p in path:
        d = d.get(p) if isinstance(d, dict) else None
    return d


def _alerts(snap):
    a = snap.get("alerts")
    if not isinstance(a, list):
        return None
    return {x.get("alert") for x in a if isinstance(x, dict) and x.get("alert")}


def _row(fact, idle, text, amount=None, subject=None, **extra):
    r = {"fact": fact, "subject": subject, "idle": idle, "amount": amount, "text": text}
    r.update(extra)
    return r


def pp_level(snap, plan=None):
    """The judged level of political power: the pick saved for, or the plan's reserve, plus PP_STEP."""
    saving = _g(snap, "politics", "saving_for") or {}
    need = saving.get("cost") if isinstance(saving, dict) else None
    reserve = None
    for h in (plan or {}).get("horizons") or []:
        r = _g(h, "targets", "pp_reserve")
        if isinstance(r, (int, float)):
            reserve = max(reserve or 0, r)
    base = max(need or 0, reserve or 0)
    return base + PP_STEP


def facts(snap, plan=None):
    """Every idle fact of one snapshot (rows as above, without days)."""
    out = []
    alerts = _alerts(snap)

    def mark(fact, alert, what):
        if alerts is None:
            out.append(_row(fact, None, f"{what}: the alerts were not read"))
        else:
            on = alert in alerts
            out.append(_row(fact, on, f"{what}: the game marks {alert}" if on else f"{what}: no mark"))

    mark("focus", "no_national_focus", "focus slot")
    mark("officer_corps", "modify_officer_corps", "officer corps")
    mark("doctrine", "doctrines_available", "doctrine")
    mark("deployment", "deployment_ready", "deployment queue")

    slots = _g(snap, "research", "slots")
    if isinstance(slots, list):
        for s in slots:
            if not isinstance(s, dict):
                continue
            n = s.get("slot")
            busy = bool(s.get("researching"))
            out.append(_row("research_slot", not busy, f"research slot {n} " + ("researches " + str(s["researching"])
                            if busy else "researches nothing"), subject=str(n)))
    else:
        out.append(_row("research_slot", None, "research slots unread"))

    eco, prod = snap.get("economy") or {}, snap.get("production") or {}
    fac = eco.get("factories") or {}
    lines_read = isinstance(prod.get("lines"), list) and prod.get("lines_complete", True) is not False
    for fact, total, assigned, what in (("military_factories", fac.get("military"), prod.get("military_assigned"),
                                         "military factories"),
                                        ("dockyards", fac.get("naval"), prod.get("naval_assigned"), "dockyards")):
        if total is None or not lines_read:
            out.append(_row(fact, None, f"{what} unread"))
            continue
        free = max(0, (total or 0) - (assigned or 0))
        out.append(_row(fact, free > 0, f"{free} of {total} {what} on no production line", amount=free))
    civ = eco.get("civilian_idle")
    out.append(_row("civilian_factories", None if civ is None else civ > 0,
                    "civilian factories unread" if civ is None else f"{civ} civilian factories idle", amount=civ))

    pp = _g(snap, "politics", "political_power")
    if pp is None:
        out.append(_row("political_power", None, "political power unread"))
    else:
        level = pp_level(snap, plan)
        at_cap = pp >= PP_CAP - 1
        out.append(_row("political_power", pp >= level,
                        f"political power {pp:.0f} " + ("at the cap: power is lost every day" if at_cap else
                                                        f"against a judged level of {level:.0f}"),
                        amount=round(pp, 1), level=round(level, 1), at_cap=at_cap))

    xp = _g(snap, "doctrines", "experience")
    if isinstance(xp, dict):
        cheapest = {}
        for f in _g(snap, "doctrines", "folders") or []:
            if not isinstance(f, dict) or not f.get("xp_type"):
                continue
            costs = [t.get("xp_cost") for t in f.get("tracks") or [] if isinstance(t, dict) and t.get("xp_cost")]
            if f.get("grand_xp_cost"):
                costs.append(f["grand_xp_cost"])
            if costs:
                cheapest[f["xp_type"]] = min(costs)
        for pool, v in sorted(xp.items()):
            if v is None:
                continue
            level = cheapest.get(pool, XP_STEP)
            out.append(_row("experience", v >= level, f"{pool} experience {v:.0f} (cheapest buy {level:.0f})",
                            amount=round(v, 1), subject=pool, level=level))
    else:
        out.append(_row("experience", None, "experience unread"))

    ops = _g(snap, "intelligence", "operatives")
    if isinstance(ops, dict) or alerts is not None:
        idle_ops = (ops or {}).get("idle") if isinstance(ops, dict) else None
        recruit = alerts is not None and "operative_recruitable" in alerts
        idle = bool(idle_ops) or recruit
        out.append(_row("operatives", idle, f"{idle_ops or 0} operative(s) idle"
                        + ("; a slot can be recruited (the game's mark)" if recruit else ""), amount=idle_ops))
    else:
        out.append(_row("operatives", None, "operatives unread"))

    wings = _g(snap, "air", "wings")
    if isinstance(wings, list):
        none = [w.get("wing") for w in wings if isinstance(w, dict) and not w.get("missions")]
        out.append(_row("air_wings", bool(none), f"{len(none)} of {len(wings)} air wings without a mission"
                        + (f" ({', '.join(str(x) for x in none[:3])})" if none else ""), amount=len(none)))
    else:
        out.append(_row("air_wings", None, "air wings unread"))

    fleets = _g(snap, "navy", "fleets")
    if isinstance(fleets, list):
        tfs = [t for f in fleets if isinstance(f, dict) for t in f.get("task_forces") or [] if isinstance(t, dict)]
        hold = [t.get("name") for t in tfs if (t.get("mission") or "hold") == "hold"]
        out.append(_row("fleets", bool(hold), f"{len(hold)} of {len(tfs)} task forces on hold with no mission"
                        + (f" ({', '.join(str(x) for x in hold[:3])})" if hold else ""), amount=len(hold)))
    else:
        out.append(_row("fleets", None, "fleets unread"))

    armies = _g(snap, "land", "armies")
    if isinstance(armies, list) and _g(snap, "land", "division_count") is not None:
        bare = [a.get("army") for a in armies if isinstance(a, dict) and (a.get("divisions") or 0) > 0
                and not a.get("orders")]
        out.append(_row("armies", bool(bare), f"{len(bare)} of {len(armies)} armies without an order"
                        + (f" ({', '.join(str(x) for x in bare[:3])})" if bare else ""), amount=len(bare)))
    else:
        out.append(_row("armies", None, "armies unread"))
    return out


def key_of(row):
    k = CODE_PREFIX + row["fact"]
    return f"{k}:{row['subject']}" if row.get("subject") is not None else k


class IdleRows:
    """The rows with their spells: `step(snap, days, plan)` after each full snapshot."""

    def __init__(self):
        self.since = {}       # key -> game days the current idle spell began
        self.rows = []

    def step(self, snap, days, plan=None):
        rows = []
        for r in facts(snap, plan):
            k = key_of(r)
            r["key"] = k
            r["lane"] = FACTS[r["fact"]][0]
            if r["idle"] is True:
                if k not in self.since and days is not None:
                    self.since[k] = days
            elif r["idle"] is False:
                self.since.pop(k, None)
            s = self.since.get(k)
            r["since"] = date_of_days(s) if s is not None else None
            r["days_idle"] = round(days - s, 1) if s is not None and days is not None else (0.0 if r["idle"] else None)
            r["read"] = "unread" if r["idle"] is None else "ok"
            rows.append(r)
        rows.sort(key=lambda r: (r["idle"] is not True, -(r["days_idle"] or 0), r["key"]))
        self.rows = rows
        return rows
