"""Campaign series: one compact time series per run, written live from reads a player can see, and its readers.

    python -m hoi4_live.analytics.series ingest BEDDIR [--tag TAG] [--run RUN] [--benchmarks FILE]
    python -m hoi4_live.analytics.series report BEDDIR [--benchmarks FILE]      summary, inefficiencies, lessons
    python -m hoi4_live.analytics.series compare A B                            two runs at the same game dates

Input rows are the daily read rows a sidecar writes beside a game (BEDDIR/campaign_daily.jsonl: date, wars,
casualties per war relation, battles, armies, air regions, pockets; weekly the economy: factories by kind and
on lines, civilian factories free, research slots, construction queue, manpower, fuel, stability, supply; the
stockpile per archetype and the convoys). A row becomes one point (flat names, numbers only) kept daily at war
and weekly in peace, appended to BEDDIR/series.jsonl and, when a store path is given, into the analytics store
(registry metric ids, so hoi4_metrics / hoi4_series answer from it during the game).

Readers, all from the same points:
  signals()        named rows (value, what it suggests, which decision reads it) for the deciding lanes during the
                   game: growth against the benchmark curve, idle capacity, projected shortfalls, loss exchange
                   trend per enemy, contested air, unassigned divisions, low supply. Written to signals.json in the
                   bed folder and RUN/analytics/signals.json (the planner packet reads it).
  measures()       benchmark measures (factories at dates, research idle share, divisions at a date, fill at war,
                   casualties, exchange ratio, air superiority share) for the scorecard and the campaign row.
  inefficiencies() the largest measured losses of capacity, ranked.
  lessons()        one structured row per inefficiency: measured value, the lane and plan key that own it, the
                   action code to take next time. No prose.
  summary()        the compact record kept in history (monthly curves, measures, inefficiencies, lessons).
  compare()        two summaries side by side at the same game dates, differences ranked.

Only own-country reads and what the game shows a player (the war overview, own battles, own air regions) are used.
Standard library only; nothing names a country, state or date."""

import json
import os
import sys
import time

from . import gamehour

FILE = "series.jsonl"
SIGNALS = "signals.json"
SUMMARY = "series_summary.json"
INEFF = "inefficiencies.json"
LESSONS = "lessons.jsonl"
SOURCE_ROWS = "campaign_daily.jsonl"
PEACE_STEP_DAYS = 7
TREND_DAYS = 14
HORIZON_DAYS = 30

# The thresholds the signals judge by are the plan's own keys (signal_rules, plan.schema.json), read by rules(); a
# plan that sets none gets these. Each key is read here and only here.
RULES_KEY = "signal_rules"
DEFAULT_RULES = {
    "idle_factories": 1,        # military factories off their lines before "add lines" is suggested
    "idle_divisions": 1,        # divisions idle at war before the army counts idle
    "fill_min": 0.9,            # equipment fill under which fielded equipment is prioritised
    "supply_min": 70.0,         # mean supply percent under which logistics is suggested
    "days_to_empty": 90,        # days of fuel / manpower left under which the stock suggests a remedy
    "flat_days": 30,            # window in which the division count must have grown, with manpower and equipment free
    "flat_growth": 1.0,         # divisions gained in that window under which the force counts flat
    "surrender_min": 0.05,      # own surrender progress (share) from which it is a signal
}
# the signal ids the planner turns into triggers (planner.triggers reads them), with the kind they ask
TRIGGER_IDS = ("army.idle_at_war", "force.flat_growth", "war.own_surrender")


def rules(plan):
    """The plan's signal_rules over DEFAULT_RULES."""
    given = (plan or {}).get(RULES_KEY) if isinstance(plan, dict) else None
    out = dict(DEFAULT_RULES)
    for k, v in (given or {}).items():
        if k in out and _num(v) is not None:
            out[k] = v
    return out


def load_rules(run_dir):
    """rules() of the run's own RUN/plan.json (defaults when there is none)."""
    if not run_dir:
        return rules(None)
    try:
        with open(os.path.join(run_dir, "plan.json"), encoding="utf-8") as f:
            return rules(json.load(f))
    except (OSError, ValueError):
        return rules(None)

# point key -> (registry metric id, entity kind) for the analytics store
STORE_MAP = {
    "fac.civ": ("ind.factories.civ", "country"), "fac.mil": ("ind.factories.mil", "country"),
    "fac.nav": ("ind.factories.nav", "country"), "lines.mil": ("ind.mil.on_lines", "country"),
    "lines.nav": ("ind.nav.on_lines", "country"), "civ.free": ("ind.civ.idle", "country"),
    "cq.lines": ("con.queue", "country"), "res.idle": ("rs.idle_slots", "country"),
    "mp": ("mp.available", "country"), "fuel": ("fuel.stock", "country"), "stab": ("pol.stability", "country"),
    "ws": ("pol.war_support", "country"), "supply": ("sup.mean", "country"), "divs": ("army.divisions", "country"),
    "executing": ("army.executing", "country"), "states.ctrl": ("war.states_controlled", "country"),
    "convoys": ("convoys.total", "country"), "convoys.used": ("convoys.in_use", "country"),
}
PER_KEY_MAP = {  # point dict key -> (metric id, entity prefix)
    "cas_own": ("war.casualties_own", "war"), "cas_enemy": ("war.casualties_enemy", "war"),
    "surrender": ("war.surrender", "war"), "air_sup": ("air.superiority", "region"),
    "eq_short": ("eq.fielded_short", "archetype"), "eq_made": ("eq.produced", "archetype"),
    "eq_stock": ("eq.stockpile", "archetype"),
}


def _num(v):
    return float(v) if isinstance(v, (int, float)) and not isinstance(v, bool) else None


# game days per duration unit of the top bar's fuel field (mirrors native exec_air.rs fuel_days); no other unit is guessed
_DURATION_DAYS = {"day": 1.0, "days": 1.0, "d": 1.0, "year": 365.0, "years": 365.0, "y": 365.0,
                  "month": 30.0, "months": 30.0, "hour": 1.0 / 24, "hours": 1.0 / 24, "h": 1.0 / 24}


def fuel_read(field):
    """(stock, days_left) from the sidecar's fuel field. A bare number is a stock. A field dict is the top bar's own
    read: its `value` is a DURATION in its `unit` (1.5 y = 547.5 days), never a stock; a `stock` key is a stock.
    A unit that is missing or not known gives no days (never a guessed number)."""
    if isinstance(field, dict):
        stock, days = _num(field.get("stock")), None
        v, unit = _num(field.get("value")), field.get("unit")
        per = _DURATION_DAYS.get(unit.strip().lower()) if isinstance(unit, str) else None
        if v is not None and per is not None:
            days = v * per
        return stock, days
    return _num(field), None


def day_of(date):
    """'YYYY.MM.DD[.HH]' -> game day number (hours // 24)."""
    return gamehour.hour(str(date)) // 24


# ------------------------------------------------------------------------------------------------- rows -> points
def point(row, tag):
    """One sidecar row -> one flat point, or None when the row has no date. Absent reads stay absent."""
    if not isinstance(row, dict) or not row.get("date"):
        return None
    p = {"date": str(row["date"])[:13], "war": 1 if row.get("enemies") else 0}
    if row.get("enemies"):
        p["enemies"] = sorted(e for e in row["enemies"] if isinstance(e, str))
    eco = row.get("eco") if isinstance(row.get("eco"), dict) else {}
    fac, act, ind = (eco.get(k) if isinstance(eco.get(k), dict) else {} for k in ("fac", "active", "ind"))
    for key, val in (("fac.civ", fac.get("civilian")), ("fac.mil", fac.get("military")), ("fac.nav", fac.get("naval")),
                     ("lines.mil", act.get("military")), ("lines.nav", act.get("naval")),
                     ("civ.free", ind.get("civilian_available_for_projects")), ("res.slots", eco.get("res_slots")),
                     ("res.idle", eco.get("res_idle")), ("mp", eco.get("manpower")),
                     ("stab", eco.get("stability")), ("ws", eco.get("war_support")), ("supply", eco.get("supply")),
                     ("states.own", eco.get("states_owned")), ("states.ctrl", eco.get("states_controlled"))):
        if _num(val) is not None:
            p[key] = _num(val)
    stock, days = fuel_read(eco["fuel_field"] if "fuel_field" in eco else eco.get("fuel"))
    if stock is not None:
        p["fuel"] = stock
    if days is not None:
        p["fuel.days"] = days
    cq = eco.get("cq") if isinstance(eco.get("cq"), dict) else {}
    if _num(cq.get("lines")) is not None:
        p["cq.lines"] = _num(cq["lines"])
    logi = row.get("logi") if isinstance(row.get("logi"), dict) else {}
    for key, src in (("eq_short", "short"), ("eq_made", "made"), ("eq_stock", "stock")):
        d = {k: _num(v) for k, v in (logi.get(src) or {}).items() if _num(v) is not None}
        if d:
            p[key] = d
    for key, src in (("eq.fill", "fill"), ("convoys", "convoys"), ("convoys.used", "convoys_used"),
                     ("convoys.need", "convoys_need")):
        if _num(logi.get(src)) is not None:
            p[key] = _num(logi[src])
    ar = row.get("ar") if isinstance(row.get("ar"), dict) else {}
    for key, src in (("divs", "divs"), ("fuel_divs", "fuel_divs"), ("armies", "armies"), ("executing", "executing"),
                     ("planning", "planning_w"), ("unassigned", "unassigned")):
        if _num(ar.get(src)) is not None:
            p[key] = _num(ar[src])
    ws = row.get("ws") if isinstance(row.get("ws"), dict) else {}
    own, theirs = {}, {}
    for rel in ws.get("rel") or []:
        if not isinstance(rel, list) or len(rel) != 4:
            continue
        a, ca, b, cb = rel
        if a == tag and _num(ca) is not None and _num(cb) is not None:
            own[b], theirs[b] = own.get(b, 0) + ca, theirs.get(b, 0) + cb
        elif b == tag and _num(ca) is not None and _num(cb) is not None:
            own[a], theirs[a] = own.get(a, 0) + cb, theirs.get(a, 0) + ca
    if own:
        p["cas_own"], p["cas_enemy"] = own, theirs
    sur = {k: _num(v) for k, v in (row.get("surrender") or {}).items() if k and _num(v) is not None}
    if sur:
        p["surrender"] = sur
    bt = row.get("bt") if isinstance(row.get("bt"), dict) else {}
    for key, src in (("bt.n", "n"), ("bt.att", "att"), ("bt.def", "def"), ("bt.win_att", "win_att"),
                     ("bt.plan_att", "plan_att")):
        if _num(bt.get(src)) is not None:
            p[key] = _num(bt[src])
    air = {}
    for r in row.get("air") or []:
        if isinstance(r, list) and len(r) >= 2 and r[0] is not None and _num(r[1]) is not None:
            air[str(r[0])] = _num(r[1])
    if air:
        p["air_sup"] = air
    for key, src in (("idle", "idle"), ("own_surrender", "own_surrender")):
        if _num(row.get(src)) is not None:
            p[key] = _num(row[src])
        elif _num((ar or {}).get(src)) is not None:
            p[key] = _num(ar[src])
    if isinstance(row.get("pk"), list):
        p["pockets"] = float(len(row["pk"]))
    return p


def _keep(p, last_day):
    if last_day is None or p.get("war"):
        return True
    return day_of(p["date"]) - last_day >= PEACE_STEP_DAYS


def load(path):
    """Points of a series file (or a folder holding one)."""
    if os.path.isdir(path):
        path = os.path.join(path, FILE)
    out = []
    try:
        with open(path, encoding="utf-8") as f:
            for line in f:
                try:
                    out.append(json.loads(line))
                except ValueError:
                    continue
    except OSError:
        pass
    return out


def _write_json(path, doc):
    tmp = path + ".tmp"
    with open(tmp, "w", encoding="utf-8") as f:
        json.dump(doc, f, ensure_ascii=False, separators=(",", ":"))
    os.replace(tmp, path)


class Writer:
    """Appends points live; after each kept point it rewrites the signals for the deciders."""

    def __init__(self, bed_dir, tag, run_dir=None, store_path=None, benchmarks=None):
        self.bed_dir, self.tag, self.run_dir, self.store_path = bed_dir, tag, run_dir, store_path
        self.bench = load_benchmarks(benchmarks)
        self.points = load(bed_dir)
        self.last_day = day_of(self.points[-1]["date"]) if self.points else None
        self.store_errors = 0
        self.pending = {}

    def add(self, row):
        p = point(row, self.tag)
        if p is None:
            return None
        if not _keep(p, self.last_day):
            self.pending.update(p)                       # a skipped peace day's reads ride on the next kept point
            return None
        p, self.pending = dict(self.pending, **p), {}
        if self.points and day_of(p["date"]) < day_of(self.points[-1]["date"]):
            p["timeline_break"] = True                                           # a reload: the clock went back
        self.points.append(p)
        self.last_day = day_of(p["date"])
        with open(os.path.join(self.bed_dir, FILE), "a", encoding="utf-8") as f:
            f.write(json.dumps(p, separators=(",", ":"), sort_keys=True) + "\n")
        if self.store_path:
            res = to_store(self.store_path, os.path.basename(os.path.normpath(self.run_dir or self.bed_dir)), self.tag, p)
            self.store_errors += 0 if res.get("ok") else 1
        self.publish()
        return p

    def publish(self):
        doc = {"t": time.time(), "date": self.points[-1]["date"] if self.points else None, "points": len(self.points),
               "signals": signals(self.points, self.bench, load_rules(self.run_dir))}
        _write_json(os.path.join(self.bed_dir, SIGNALS), doc)
        if self.run_dir:
            d = os.path.join(self.run_dir, "analytics")
            os.makedirs(d, exist_ok=True)
            _write_json(os.path.join(d, SIGNALS), doc)
        return doc


# ------------------------------------------------------------------------------------------------------ the store
def to_store(store_path, run_name, tag, p):
    """Write one point into the analytics store (registry metric ids). Never raises."""
    from . import live, registry as registry_mod, store
    try:
        conn = store.open_store(store_path, role="monitor")
    except Exception as exc:  # noqa: BLE001 - a broken store never stops the writer
        return {"ok": False, "error": "%s: %s" % (type(exc).__name__, exc)}
    try:
        reg = live._registry()["reg"]
        h = gamehour.hour(p["date"])
        conn.execute("BEGIN IMMEDIATE")
        try:
            sid, _ = live._session(conn, None, {"player": tag, "run": run_name})
            tl = live._timeline(conn, sid, h)
            src = live._source(conn, sid, "series", FILE, "", 0)
            cache, n = {}, 0

            def emit(mid, ent, value):
                e = reg[mid]
                metric = store.get_or_create_metric(conn, e, registry_mod.definition_sha256(e))
                ser = store.get_or_create_series(conn, metric, store.get_or_create_entity(conn, ent, cache), tl, src)
                store.put_points(conn, ser, [(h, value, store.Q_ESTIMATE if e["status"] != "active" else 0)])

            for key, (mid, _kind) in STORE_MAP.items():
                if key in p and mid in reg:
                    emit(mid, "country:%s" % tag, p[key])
                    n += 1
            for key, (mid, prefix) in PER_KEY_MAP.items():
                for ent, v in sorted((p.get(key) or {}).items()):
                    if mid in reg:
                        emit(mid, "%s:%s" % (prefix, ent), v)
                        n += 1
            conn.execute("UPDATE timeline SET first_hour=min(coalesce(first_hour, ?), ?), "
                         "last_hour=max(coalesce(last_hour, ?), ?) WHERE id=?", (h, h, h, h, tl))
            conn.execute("UPDATE session SET first_hour=min(coalesce(first_hour, ?), ?), "
                         "last_hour=max(coalesce(last_hour, ?), ?) WHERE id=?", (h, h, h, h, sid))
            conn.execute("INSERT INTO import_log(session_id, utc, report) VALUES(?,?,?)",
                         (sid, time.time(), json.dumps({"importer": "series_v1", "hour": h, "points": n,
                                                        "last_clock_hour": h})))
            conn.execute("COMMIT")
        except BaseException:
            conn.execute("ROLLBACK")
            raise
        return {"ok": True, "points": n}
    except Exception as exc:  # noqa: BLE001
        return {"ok": False, "error": "%s: %s" % (type(exc).__name__, exc)}
    finally:
        conn.close()


# ------------------------------------------------------------------------------------------------- benchmarks
def load_benchmarks(path):
    """{measure: spec} of a benchmarks file (phases -> measures), or {}."""
    if not path:
        return {}
    try:
        with open(path, encoding="utf-8") as f:
            doc = json.load(f)
    except (OSError, ValueError):
        return {}
    out = {}
    for ph, spec in (doc.get("phases") or {}).items():
        for m, ms in (spec.get("measures") or {}).items():
            out.setdefault(m, dict(ms, phase=ph))
    return out


def curve(bench, prefix, level="skilled"):
    """[(day, value)] of the dated measures PREFIX_YYYY_MM (e.g. mil_1939_09) at one level."""
    pts = []
    for m, ms in bench.items():
        parts = m.split("_")
        if len(parts) == 3 and parts[0] == prefix and parts[1].isdigit() and parts[2].isdigit():
            v = _num(ms.get(level))
            if v is not None:
                pts.append((day_of("%s.%s.01" % (parts[1], parts[2])), v))
    return sorted(pts)


def curve_at(pts, d):
    if not pts or d < pts[0][0] or d > pts[-1][0]:
        return None
    for (d0, v0), (d1, v1) in zip(pts, pts[1:]):
        if d0 <= d <= d1:
            return v0 + (v1 - v0) * (d - d0) / float(d1 - d0) if d1 > d0 else v1
    return pts[-1][1]


# ----------------------------------------------------------------------------------------------------- signals
def _with(points, key):
    return [(day_of(p["date"]), p[key]) for p in points if key in p]


def _slope(pairs, days=TREND_DAYS):
    """Per-day slope over the last `days` (first and last reading in the window), or None."""
    if len(pairs) < 2:
        return None
    end = pairs[-1][0]
    win = [x for x in pairs if x[0] >= end - days] or pairs[-2:]
    if len(win) < 2:
        win = pairs[-2:]
    (d0, v0), (d1, v1) = win[0], win[-1]
    return (v1 - v0) / float(d1 - d0) if d1 > d0 else None


def _run_days(points, pred):
    """Game days (step-weighted) on which pred(point) holds, over the points that carry its keys."""
    total = 0.0
    for a, b in zip(points, points[1:] + [None]):
        try:
            hit = pred(a)
        except (KeyError, TypeError):
            continue
        if hit:
            total += (day_of(b["date"]) - day_of(a["date"])) if b else 1
    return total


def _row(sid, value, suggests, reader, basis, unit=None):
    r = {"id": sid, "value": None if value is None else round(value, 3), "suggests": suggests, "reader": reader,
         "basis": basis}
    if unit:
        r["unit"] = unit
    return r


def _last(points, key):
    for p in reversed(points):
        if key in p:
            return p[key], day_of(p["date"])
    return None, None


def signals(points, bench=None, rule=None):
    """Named decision rows from the series (newest state); a row whose inputs are absent is left out."""
    bench = bench or {}
    rule = rule or DEFAULT_RULES
    out = []
    if not points:
        return out
    now = day_of(points[-1]["date"])
    for kind, prefix, lane in (("mil", "mil", "economy.production"), ("civ", "civ", "economy.construction")):
        have, d = _last(points, "fac." + kind)
        target = curve_at(curve(bench, prefix), d) if d is not None else None
        if have is not None and target is not None:
            gap = have - target
            out.append(_row("industry.%s_vs_skilled" % kind, gap,
                            "build_%s_factories" % kind if gap < 0 else "hold", lane,
                            {"have": have, "skilled_at_date": round(target, 1)}, "factories"))
        slope = _slope(_with(points, "fac." + kind), 60)
        if slope is not None:
            out.append(_row("industry.%s_growth_per_30d" % kind, slope * 30, "track", lane, {"window_days": 60},
                            "factories/30d"))
    fm, _ = _last(points, "fac.mil")
    lm, _ = _last(points, "lines.mil")
    if fm is not None and lm is not None:
        idle = max(0.0, fm - lm)
        out.append(_row("industry.idle_military_factories", idle, "add_production_lines" if idle >= rule["idle_factories"] else "hold",
                        "economy.production", {"factories": fm, "on_lines": lm}, "factories"))
    d30 = [p for p in points if day_of(p["date"]) >= now - 30]
    days = _run_days(d30, lambda p: p["civ.free"] > 0 and p["cq.lines"] == 0)
    if any("cq.lines" in p for p in d30):
        out.append(_row("construction.idle_civ_days_30", days, "queue_construction" if days > 0 else "hold",
                        "economy.construction", {"rule": "civilian factories free and an empty queue"}, "days"))
    rs = [p for p in d30 if "res.idle" in p]
    if rs:
        slot_days = _run_days(rs, lambda p: p["res.idle"] > 0 and p.get("res.idle"))
        out.append(_row("research.idle_slot_days_30", slot_days, "fill_research_slots" if slot_days else "hold",
                        "economy.research", {"idle_now": rs[-1]["res.idle"]}, "days"))
    fd, _ = _last(points, "fuel.days")
    if fd is not None:   # the game's own duration, read from the top bar with its unit
        out.append(_row("fuel.days_to_empty", fd, "build_refineries_or_trade_oil" if fd < rule["days_to_empty"] else "hold",
                        "economy", {"source": "game_duration", "days": round(fd, 1)}, "days"))
    for key, sid, act in (("fuel", "fuel.days_to_empty", "build_refineries_or_trade_oil"),
                          ("mp", "manpower.days_to_empty", "raise_conscription_law")):
        if sid == "fuel.days_to_empty" and fd is not None:
            continue
        v, _ = _last(points, key)
        s = _slope(_with(points, key), 30)
        if v is not None and s is not None and s < 0:
            dte = v / -s
            out.append(_row(sid, dte, act if dte < rule["days_to_empty"] else "hold", "economy",
                            {"now": v, "per_day": round(s, 2), "source": "stock_over_slope"}, "days"))
    short, d = _last(points, "eq_short")
    made, _ = _last(points, "eq_made")
    if short:
        proj = {k: v - (made or {}).get(k, 0.0) * HORIZON_DAYS for k, v in short.items()}
        worst = max(proj.items(), key=lambda kv: kv[1])
        out.append(_row("equipment.projected_short_%dd" % HORIZON_DAYS, max(0.0, worst[1]),
                        "add_lines:%s" % worst[0] if worst[1] > 0 else "hold", "economy.production",
                        {"archetype": worst[0], "short_now": short.get(worst[0]),
                         "made_per_day": (made or {}).get(worst[0])}, "pieces"))
    fill, _ = _last(points, "eq.fill")
    if fill is not None:
        out.append(_row("equipment.fill", fill, "prioritise_fielded_equipment" if fill < rule["fill_min"] else "hold",
                        "economy.production", {}, "share"))
    for enemy in (points[-1].get("enemies") or []):
        own = [(day_of(p["date"]), (p.get("cas_own") or {}).get(enemy)) for p in points]
        en = [(day_of(p["date"]), (p.get("cas_enemy") or {}).get(enemy)) for p in points]
        own = [x for x in own if x[1] is not None]
        en = [x for x in en if x[1] is not None]
        if len(own) >= 2:
            so, se = _slope(own, 7), _slope(en, 7)
            if so is not None and se is not None:
                ratio = se / so if so > 0 else None
                out.append(_row("war.exchange_7d:%s" % enemy, ratio,
                                "reinforce_or_break_off" if ratio is not None and ratio < 1 else "press",
                                "planner.military", {"own_per_day": round(so), "enemy_per_day": round(se)}, "ratio"))
    air, _ = _last(points, "air_sup")
    if air:
        low = sorted(r for r, v in air.items() if v < 50)
        out.append(_row("air.contested_regions", float(len(low)), "assign_fighters:%s" % ",".join(low[:6]) if low
                        else "hold", "force.air", {"regions": len(air)}, "regions"))
    un, _ = _last(points, "unassigned")
    if un is not None:
        out.append(_row("army.unassigned_divisions", un, "assign_to_army" if un > 0 else "hold", "force.army", {},
                        "divisions"))
    sup, _ = _last(points, "supply")
    if sup is not None:
        out.append(_row("supply.mean", sup, "railways_or_hubs_behind_front" if sup < rule["supply_min"] else "hold", "force.supply",
                        {}, "percent"))
    cv, _ = _last(points, "convoys")
    cn, _ = _last(points, "convoys.need")
    if cv is not None and cn is not None:
        out.append(_row("convoys.margin", cv - cn, "produce_convoys" if cv < cn else "hold", "economy.production",
                        {"have": cv, "need": cn}, "convoys"))
    out.extend(_war_signals(points, rule))
    return out


def _idle_divisions(p):
    """(idle divisions, basis) of one point: the sidecar's own `idle` count when it wrote one, else the divisions
    outside the executing armies (divisions * (armies - executing) / armies), labelled as the estimate it is."""
    if "idle" in p:
        return p["idle"], "read"
    divs, armies, ex = p.get("divs"), p.get("armies"), p.get("executing")
    if divs and armies and ex is not None:
        return divs * max(0.0, armies - ex) / armies, "estimate: divisions x non-executing armies / armies"
    return None, None


def _war_signals(points, rule):
    """The army idle at war, the force that stays flat while manpower and equipment are there, own surrender."""
    out = []
    last = points[-1]
    now = day_of(last["date"])
    if last.get("war") and last.get("divs"):
        idle, how = _idle_divisions(last)
        if idle is not None:
            run = 0.0                                   # game days the army has stood idle, newest back
            for a, b in zip(reversed(points[:-1]), reversed(points)):
                v, _ = _idle_divisions(a)
                if not a.get("war") or v is None or v < rule["idle_divisions"]:
                    break
                run += day_of(b["date"]) - day_of(a["date"])
            out.append(_row("army.idle_at_war", idle, "assign_idle_divisions_to_fronts" if idle >= rule["idle_divisions"]
                            else "hold", "planner.military",
                            {"divisions": last["divs"], "idle_for_days": round(run, 1), "idle_basis": how},
                            "divisions"))
    war = [p for p in points if p.get("war") and "divs" in p and p["divs"] > 0
           and day_of(p["date"]) >= now - rule["flat_days"]]
    mp, _ = _last(points, "mp")
    stock, _ = _last(points, "eq_stock")
    if last.get("war") and len(war) >= 2 and day_of(war[-1]["date"]) - day_of(war[0]["date"]) >= rule["flat_days"] * 0.8:
        gain = war[-1]["divs"] - war[0]["divs"]
        have_mp = mp is not None and mp > 0
        have_eq = (sum(stock.values()) > 0) if stock else (last.get("eq.fill") or 0) > 0
        flat = gain < rule["flat_growth"] and have_mp and have_eq
        out.append(_row("force.flat_growth", gain, "raise_divisions_from_free_manpower_and_equipment" if flat
                        else "hold", "economy.production",
                        {"window_days": rule["flat_days"], "manpower": mp,
                         "equipment_in_stock": round(sum(stock.values())) if stock else None,
                         "fill": last.get("eq.fill")}, "divisions"))
    own, _ = _last(points, "own_surrender")
    if own is not None:
        out.append(_row("war.own_surrender", own, "defend_or_sue_for_peace" if own >= rule["surrender_min"] else "hold",
                        "planner.military", {"min": rule["surrender_min"]}, "share"))
    return out


# --------------------------------------------------------------------------------------- after the game: measures
def _at(points, key, date, stale=20):
    d = day_of(date)
    best = None
    for p in points:
        if key in p and day_of(p["date"]) <= d:
            best = p
    return best[key] if best is not None and d - day_of(best["date"]) <= stale else None


def measures(points, bench=None):
    """Benchmark measure values the series carries: dated factory counts, divisions at a date, research idle share,
    fill at war, casualties and exchange over the whole run, air superiority share. Only measures with a reading."""
    bench = bench or {}
    out = {}
    if not points:
        return out
    for m in bench:
        parts = m.split("_")
        if len(parts) == 3 and parts[1].isdigit() and parts[2].isdigit():
            key = {"civ": "fac.civ", "mil": "fac.mil", "divisions": "divs", "convoys": "convoys"}.get(parts[0])
            if key:
                v = _at(points, key, "%s.%s.01" % (parts[1], parts[2]))
                if v is not None:
                    out[m] = v
    rs = [p for p in points if p.get("res.slots")]
    if rs:
        out["research_idle_share"] = round(sum(p["res.idle"] / p["res.slots"] for p in rs if "res.idle" in p) / len(rs), 3)
    war = [p for p in points if p.get("war")]
    fills = [p["eq.fill"] for p in war if "eq.fill" in p]
    if fills:
        out["equipment_fill_at_war"] = fills[0]
    last = {}
    for p in points:
        for e, v in (p.get("cas_own") or {}).items():
            last.setdefault(e, [0, 0])[0] = v
        for e, v in (p.get("cas_enemy") or {}).items():
            last.setdefault(e, [0, 0])[1] = v
    own = sum(v[0] for v in last.values())
    if last:
        out["own_casualties_k"] = round(own / 1000.0, 1)
        if own:
            out["loss_ratio_enemy_per_own"] = round(sum(v[1] for v in last.values()) / own, 2)
    airs = [v for p in war for v in (p.get("air_sup") or {}).values()]
    if airs:
        out["air_superiority_share"] = round(sum(1 for v in airs if v >= 50) / float(len(airs)), 3)
    return out


def window_measures(points, start, end=None, enemies=()):
    """measures() over one phase's window (war start to its end), casualties only against its enemies."""
    d0, d1 = day_of(start), day_of(end) if end else 10 ** 9
    sel = [dict(p) for p in points if d0 <= day_of(p["date"]) <= d1]
    if enemies:
        for p in sel:
            for k in ("cas_own", "cas_enemy"):
                if k in p:
                    p[k] = {e: v for e, v in p[k].items() if e in enemies}
    base = {}
    for p in points:                                   # casualties are war totals: subtract what was before the phase
        if day_of(p["date"]) < d0:
            for k in ("cas_own", "cas_enemy"):
                for e, v in (p.get(k) or {}).items():
                    base[(k, e)] = v
    for p in sel:
        for k in ("cas_own", "cas_enemy"):
            if k in p:
                p[k] = {e: v - base.get((k, e), 0) for e, v in p[k].items()}
    m = measures(sel)
    return {k: v for k, v in m.items() if k in ("own_casualties_k", "loss_ratio_enemy_per_own", "air_superiority_share",
                                                 "equipment_fill_at_war")}


# ------------------------------------------------------------------------------------------- inefficiencies, lessons
LANES = {
    "idle_military_factory_days": ("economy.production", "production.lines", "add_lines_when_factories_idle"),
    "idle_civilian_days": ("economy.construction", "construction.queue", "queue_construction_when_civ_free"),
    "idle_research_slot_days": ("economy.research", "research.queue", "queue_research_ahead"),
    "unassigned_division_days": ("force.army", "units.armies", "assign_new_divisions_to_armies"),
    "fuel_empty_days": ("economy.resources", "economy.fuel", "secure_fuel_before_war"),
    "low_supply_days": ("force.supply", "logistics.supply", "build_supply_behind_front"),
    "contested_air_region_days": ("force.air", "air.missions", "assign_fighters_to_fighting_regions"),
    "losing_exchange_days": ("planner.military", "units.front", "break_off_or_reinforce_losing_front"),
    "equipment_short_days": ("economy.production", "production.lines", "produce_for_fielded_shortfall"),
    "attacks_lost": ("planner.military", "units.front", "attack_with_planning_and_support"),
}


def inefficiencies(points, top=10):
    """The largest measured losses, ranked by game days (or pieces) lost; each with its magnitude."""
    if not points:
        return []
    rows = []

    def add(kind, value, unit):
        if value and value > 0:
            rows.append({"kind": kind, "value": round(value, 1), "unit": unit})

    eco = [p for p in points if "fac.mil" in p and "lines.mil" in p]
    add("idle_military_factory_days",
        sum(max(0.0, a["fac.mil"] - a["lines.mil"]) * (day_of(b["date"]) - day_of(a["date"])) for a, b in zip(eco, eco[1:])),
        "factory-days")
    add("idle_civilian_days", _run_days([p for p in points if "cq.lines" in p and "civ.free" in p],
                                        lambda p: p["civ.free"] > 0 and p["cq.lines"] == 0), "game days")
    rs = [p for p in points if "res.idle" in p]
    add("idle_research_slot_days",
        sum(a["res.idle"] * (day_of(b["date"]) - day_of(a["date"])) for a, b in zip(rs, rs[1:])), "slot-days")
    ar = [p for p in points if "unassigned" in p]
    add("unassigned_division_days",
        sum(a["unassigned"] * (day_of(b["date"]) - day_of(a["date"])) for a, b in zip(ar, ar[1:])), "division-days")
    fuel = [p for p in points if "fuel" in p]
    fuel_max = max([p["fuel"] for p in fuel] or [0])
    add("fuel_empty_days", _run_days(fuel, lambda p: p["fuel"] < 0.1 * fuel_max), "game days")
    add("low_supply_days", _run_days([p for p in points if "supply" in p], lambda p: p["supply"] < 70), "game days")
    add("contested_air_region_days", sum(sum(1 for v in (p.get("air_sup") or {}).values() if v < 50)
                                         for p in points if p.get("war")), "region-days")
    lose = 0
    prev = {}
    for p in points:
        for e, v in (p.get("cas_own") or {}).items():
            en = (p.get("cas_enemy") or {}).get(e)
            if e in prev and en is not None:
                do, de = v - prev[e][0], en - prev[e][1]
                if do > 0 and de < do:
                    lose += 1
            if en is not None:
                prev[e] = (v, en)
    add("losing_exchange_days", lose, "war days")
    add("equipment_short_days", sum(1 for p in points if p.get("war") and any(v > 0 for v in (p.get("eq_short") or {}).values())),
        "war days")
    add("attacks_lost", sum(max(0.0, p.get("bt.att", 0) - p.get("bt.win_att", 0)) for p in points), "battle-days")
    rows.sort(key=lambda r: -r["value"])
    return rows[:top]


def lessons(ineff, run=None):
    """One structured lesson per inefficiency: measured, the owning lane and plan key, the action code."""
    out = []
    for r in ineff:
        lane, key, act = LANES.get(r["kind"], ("unknown", None, None))
        out.append({"id": r["kind"], "measured": {"value": r["value"], "unit": r["unit"]},
                    "cause": {"lane": lane, "plan_key": key}, "do": act, "run": run})
    return out


# ------------------------------------------------------------------------------------------- summary and compare
CURVE_KEYS = ("fac.civ", "fac.mil", "fac.nav", "lines.mil", "civ.free", "res.idle", "mp", "fuel", "divs", "supply",
              "states.ctrl", "eq.fill", "convoys")


def summary(points, bench=None, run=None):
    """The compact record of a run: monthly curves (the last reading of each month), measures, inefficiencies,
    lessons and the final signals."""
    months = {}
    for p in points:
        months.setdefault(p["date"][:7], {}).update({k: p[k] for k in CURVE_KEYS if k in p})
        own = sum((p.get("cas_own") or {}).values())
        if p.get("cas_own"):
            months[p["date"][:7]]["cas_own"] = own
            months[p["date"][:7]]["cas_enemy"] = sum((p.get("cas_enemy") or {}).values())
    ineff = inefficiencies(points)
    return {"run": run, "points": len(points), "dates": [points[0]["date"], points[-1]["date"]] if points else None,
            "curves": months, "measures": measures(points, bench), "inefficiencies": ineff,
            "lessons": lessons(ineff, run), "signals": signals(points, bench)}


def compare(a, b):
    """Two summaries -> rows at the same game months (b - a) and the measure differences, the largest first."""
    rows = []
    for month in sorted(set(a.get("curves") or {}) & set(b.get("curves") or {})):
        ca, cb = a["curves"][month], b["curves"][month]
        for k in sorted(set(ca) & set(cb)):
            if ca[k] is None or cb[k] is None:
                continue
            base = max(abs(ca[k]), abs(cb[k]), 1e-9)
            rows.append({"month": month, "key": k, "a": ca[k], "b": cb[k], "diff": round(cb[k] - ca[k], 3),
                         "rel": round((cb[k] - ca[k]) / base, 3)})
    ma, mb = a.get("measures") or {}, b.get("measures") or {}
    meas = [{"measure": k, "a": ma[k], "b": mb[k], "diff": round(mb[k] - ma[k], 3)} for k in sorted(set(ma) & set(mb))]
    ia = {r["kind"]: r["value"] for r in a.get("inefficiencies") or []}
    ib = {r["kind"]: r["value"] for r in b.get("inefficiencies") or []}
    ineff = [{"kind": k, "a": ia.get(k, 0), "b": ib.get(k, 0), "diff": round(ib.get(k, 0) - ia.get(k, 0), 1)}
             for k in sorted(set(ia) | set(ib))]
    rows.sort(key=lambda r: -abs(r["rel"]))
    ineff.sort(key=lambda r: -abs(r["diff"]))
    return {"a": a.get("run"), "b": b.get("run"), "curves": rows, "measures": meas, "inefficiencies": ineff}


def report(bed_dir, bench=None, tag=None):
    """Write series_summary.json, inefficiencies.json and lessons.jsonl beside the series (built from the sidecar
    rows when the series file is absent). Returns the summary."""
    points = load(bed_dir)
    if not points:
        points = rebuild(bed_dir, tag)
    run = os.path.basename(os.path.dirname(os.path.normpath(bed_dir))) or os.path.basename(bed_dir)
    s = summary(points, bench, run)
    _write_json(os.path.join(bed_dir, SUMMARY), s)
    _write_json(os.path.join(bed_dir, INEFF), s["inefficiencies"])
    with open(os.path.join(bed_dir, LESSONS), "w", encoding="utf-8") as f:
        for le in s["lessons"]:
            f.write(json.dumps(le, sort_keys=True) + "\n")
    return s


def rebuild(bed_dir, tag=None, store_path=None, run_dir=None, bench=None):
    """Points from BEDDIR/campaign_daily.jsonl (after the fact, or to replay what the live writer did)."""
    rows = []
    try:
        with open(os.path.join(bed_dir, SOURCE_ROWS), encoding="utf-8") as f:
            for line in f:
                try:
                    rows.append(json.loads(line))
                except ValueError:
                    continue
    except OSError:
        return []
    tag = tag or _tag(bed_dir)
    path = os.path.join(bed_dir, FILE)
    if os.path.exists(path):
        os.remove(path)
    w = Writer(bed_dir, tag, run_dir=run_dir, store_path=store_path, benchmarks=bench)
    for r in rows:
        w.add(r)
    return w.points


def history_lessons(history_root, limit=200):
    """Lessons across past campaigns: every series_summary.json under HISTORY_ROOT (newest `limit`), each lesson's
    value per game day of its run (share), merged by id: runs, mean share, the newest action code."""
    found = []
    for root, _dirs, files in os.walk(history_root):
        if SUMMARY in files:
            path = os.path.join(root, SUMMARY)
            found.append((os.path.getmtime(path), path))
    merged = {}
    for _t, path in sorted(found)[-limit:]:
        try:
            with open(path, encoding="utf-8") as f:
                s = json.load(f)
        except (OSError, ValueError):
            continue
        d = s.get("dates") or [None, None]
        try:
            days = max(1, day_of(d[1]) - day_of(d[0]))
        except (TypeError, ValueError):
            continue
        for le in s.get("lessons") or []:
            m = merged.setdefault(le["id"], {"id": le["id"], "cause": le.get("cause"), "do": le.get("do"), "runs": 0,
                                             "share_sum": 0.0, "unit": (le.get("measured") or {}).get("unit")})
            m["runs"] += 1
            m["share_sum"] += float((le.get("measured") or {}).get("value") or 0) / days
            m["do"], m["last_run"] = le.get("do"), s.get("run")
    out = []
    for m in merged.values():
        out.append({"id": m["id"], "measured": {"share": round(m["share_sum"] / m["runs"], 3),
                                                "unit": "%s per game day" % m["unit"]},
                    "cause": m["cause"], "do": m["do"], "runs": m["runs"], "last_run": m.get("last_run")})
    out.sort(key=lambda r: -r["measured"]["share"])
    return out


def write_lessons(history_root, out_path):
    rows = history_lessons(history_root)
    tmp = out_path + ".tmp"
    with open(tmp, "w", encoding="utf-8") as f:
        for r in rows:
            f.write(json.dumps(r, sort_keys=True) + "\n")
    os.replace(tmp, out_path)
    return rows


def _tag(bed_dir):
    try:
        with open(os.path.join(bed_dir, "bed.json"), encoding="utf-8") as f:
            b = json.load(f)
        return (b.get("bed") or {}).get("tag") or b.get("tag") or "UNKNOWN"
    except (OSError, ValueError, AttributeError):
        return "UNKNOWN"


def _summary_of(path):
    if os.path.isdir(path):
        for name in (SUMMARY,):
            if os.path.exists(os.path.join(path, name)):
                path = os.path.join(path, name)
                break
        else:
            return summary(load(path), run=os.path.basename(os.path.normpath(path)))
    with open(path, encoding="utf-8") as f:
        return json.load(f)


def main(argv=None):
    import argparse
    ap = argparse.ArgumentParser(prog="python -m hoi4_live.analytics.series")
    sub = ap.add_subparsers(dest="cmd", required=True)
    g = sub.add_parser("ingest", help="rebuild BEDDIR/series.jsonl (+ store, signals) from the sidecar rows")
    g.add_argument("bed")
    g.add_argument("--tag")
    g.add_argument("--run", help="run folder: signals also go to RUN/analytics/signals.json")
    g.add_argument("--store", help="analytics store path (default RUN/analytics.sqlite when --run is given)")
    g.add_argument("--benchmarks")
    r = sub.add_parser("report", help="summary, inefficiencies and lessons beside the series")
    r.add_argument("bed")
    r.add_argument("--benchmarks")
    r.add_argument("--tag")
    c = sub.add_parser("compare", help="two runs (bed folders or series_summary.json) at the same game dates")
    c.add_argument("a")
    c.add_argument("b")
    c.add_argument("--top", type=int, default=25)
    le = sub.add_parser("lessons", help="merge the lessons of past runs (history) into one file a run reads")
    le.add_argument("history")
    le.add_argument("--out", required=True)
    a = ap.parse_args(argv)
    if a.cmd == "lessons":
        rows = write_lessons(a.history, a.out)
        print(json.dumps({"lessons": len(rows), "out": a.out}))
        return 0
    if a.cmd == "ingest":
        store_path = a.store or (os.path.join(a.run, "analytics.sqlite") if a.run else None)
        pts = rebuild(a.bed, a.tag, store_path, a.run, a.benchmarks)
        print(json.dumps({"points": len(pts), "series": os.path.join(a.bed, FILE), "store": store_path}))
    elif a.cmd == "report":
        s = report(a.bed, load_benchmarks(a.benchmarks), a.tag)
        print(json.dumps({"points": s["points"], "measures": s["measures"], "inefficiencies": s["inefficiencies"]}))
    else:
        out = compare(_summary_of(a.a), _summary_of(a.b))
        print("compare %s (a) -> %s (b)" % (out["a"], out["b"]))
        print("measures (b - a):")
        for m in out["measures"]:
            print("  %-34s %10s %10s %+10.3f" % (m["measure"], m["a"], m["b"], m["diff"]))
        print("inefficiencies (b - a):")
        for m in out["inefficiencies"]:
            print("  %-34s %10s %10s %+10.1f" % (m["kind"], m["a"], m["b"], m["diff"]))
        print("curves at the same month, largest relative differences:")
        for m in out["curves"][:a.top]:
            print("  %s %-12s %12s %12s %+12.3f (%+.0f%%)" % (m["month"], m["key"], m["a"], m["b"], m["diff"],
                                                               m["rel"] * 100))
    return 0


if __name__ == "__main__":
    sys.exit(main())
