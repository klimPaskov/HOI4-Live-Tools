"""The reading side of the store: own-country series against the plan's checkpoints and the AI baseline.

``behind(conn, plan=None, baseline=None, session=None)`` answers: where was the run behind, by how much, and
from when. Targets come from two places:

- the plan's checkpoints (``plan.json`` ``checkpoints[]``), for each ``must`` condition this module can measure:
  ``factories:TAG >= N`` (civilian + military + dockyards), ``civilian_factories``, ``military_factories``,
  ``dockyards`` and ``divisions`` (each optionally ``:TAG``), and ``stability`` / ``war_support >= x``;
- an AI baseline file (``skills/hoi4-campaign-playbook/baselines/<TAG>-<year>.json``): the stock AI's own
  numbers on its dates, a floor.

A target's reading is the last reading on or before its date, at most ``STALE_DAYS`` old; otherwise the row is
``no_reading`` (never a guess). "From when" is the first reading below the target line, where the line runs
straight between two targets of the same metric and source.

``packet(conn, session=None)`` gives the few own series the strategist needs (factories by kind, military IC per
day, divisions), one value per month, for the stage packet. Own country only: OWN-visibility metrics of the
player's entity; nothing from the omniscient partition. Stdlib only."""

import json
import os
import re

from . import gamehour

STALE_DAYS = 45
OWN = (("ind.factories.civ", "civilian factories"), ("ind.factories.mil", "military factories"),
       ("ind.factories.nav", "dockyards"), ("land.divisions", "divisions"), ("ind.ic.mil", "military IC/day"),
       ("pol.stability", "stability"), ("pol.war_support", "war support"))
LABEL = dict(OWN, **{"factories.total": "factories (all three kinds)"})
PACKET = ("ind.factories.civ", "ind.factories.mil", "ind.factories.nav", "ind.ic.mil", "land.divisions")
BASE_KEYS = {"civilian_factories": "ind.factories.civ", "military_factories": "ind.factories.mil",
             "naval_factories": "ind.factories.nav", "divisions": "land.divisions"}
MUST = re.compile(r"^\s*(factories|civilian_factories|military_factories|dockyards|divisions|stability|war_support)"
                  r"(?::([A-Z][A-Z0-9]{2}))?\s*>=\s*([0-9.]+)\s*$")
MUST_KEYS = {"factories": "factories.total", "civilian_factories": "ind.factories.civ",
             "military_factories": "ind.factories.mil", "dockyards": "ind.factories.nav", "divisions": "land.divisions",
             "stability": "pol.stability", "war_support": "pol.war_support"}
BASELINES = os.path.join(os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__)))), "skills",
                         "hoi4-campaign-playbook", "baselines")


def _hour(date):
    """A plan or baseline date ("1936.7.1", "1936.07.01", "1936.07.01.12") -> raw game hour."""
    p = str(date).split(".")
    return gamehour.hour("%d.%d.%d.%d" % (int(p[0]), int(p[1]), int(p[2]), int(p[3]) if len(p) > 3 else 1))


def latest_session(conn):
    row = conn.execute("SELECT id FROM session ORDER BY last_hour DESC, id DESC LIMIT 1").fetchone()
    return row[0] if row else None


def player_tag(conn, session):
    row = conn.execute("SELECT c.player_tag FROM session s JOIN campaign c ON s.campaign_id=c.id WHERE s.id=?",
                       (session,)).fetchone()
    return row[0] if row else None


def own_series(conn, session=None, keys=None):
    """{metric key: [(hour, value)]} of the player's own country in one session (the latest when None), all
    timelines in hour order; factories.total is derived where all three kinds are read at the same hour."""
    session = session if session is not None else latest_session(conn)
    tag = player_tag(conn, session)
    keys = list(keys or [k for k, _l in OWN])
    out = {}
    for key in keys:
        if key == "factories.total":
            continue
        rows = conn.execute(
            "SELECT p.hour, p.value FROM point p JOIN series s ON p.series_id=s.id JOIN metric m ON s.metric_id=m.id "
            "JOIN timeline t ON s.timeline_id=t.id JOIN entity e ON s.entity_id=e.id WHERE m.key=? AND "
            "t.session_id=? AND e.key=? ORDER BY p.hour", (key, session, "country:%s" % tag)).fetchall()
        out[key] = [(h, v) for h, v in rows if v is not None]
    kinds = [dict(out.get(k) or []) for k in ("ind.factories.civ", "ind.factories.mil", "ind.factories.nav")]
    if all(kinds):
        out["factories.total"] = sorted((h, kinds[0][h] + kinds[1][h] + kinds[2][h]) for h in kinds[0]
                                        if h in kinds[1] and h in kinds[2])
    return out


def value_at(points, hour, stale_days=STALE_DAYS):
    """(hour, value) of the last reading on or before `hour`, at most stale_days old, else None."""
    best = None
    for h, v in points:
        if h > hour:
            break
        best = (h, v)
    if best is None or hour - best[0] > stale_days * 24:
        return None
    return best


def plan_targets(plan, tag=None):
    """[{date, metric, want, source, id}] from plan.json checkpoints (the conditions this module can measure)."""
    out = []
    for cp in (plan or {}).get("checkpoints") or []:
        if not isinstance(cp, dict) or not cp.get("by"):
            continue
        for cond in cp.get("must") or []:
            m = MUST.match(str(cond))
            if not m or (m.group(2) and tag and m.group(2) != tag):
                continue
            out.append({"date": cp["by"], "metric": MUST_KEYS[m.group(1)], "want": float(m.group(3)),
                        "source": "plan", "id": cp.get("id")})
    return out


def baseline_path(tag, start_year):
    path = os.path.join(BASELINES, "%s-%s.json" % (tag, start_year))
    return path if os.path.exists(path) else None


def baseline_targets(doc):
    """[{date, metric, want, source, id}] from an AI baseline file (its rows: date and counts)."""
    out = []
    name = "ai_baseline:%s-%s" % (doc.get("tag"), str(doc.get("start_date", "")).split(".")[0])
    for row in doc.get("rows") or []:
        vals = {}
        for k, metric in BASE_KEYS.items():
            if isinstance(row.get(k), (int, float)):
                vals[metric] = float(row[k])
                out.append({"date": row["date"], "metric": metric, "want": float(row[k]), "source": name,
                            "id": row["date"]})
        if all(m in vals for m in ("ind.factories.civ", "ind.factories.mil", "ind.factories.nav")):
            out.append({"date": row["date"], "metric": "factories.total", "source": name, "id": row["date"],
                        "want": vals["ind.factories.civ"] + vals["ind.factories.mil"] + vals["ind.factories.nav"]})
    return out


def _first_below(points, targets):
    """The first reading under the straight line between consecutive targets (same metric and source)."""
    ts = sorted((_hour(t["date"]), t["want"]) for t in targets)
    for (h0, w0), (h1, w1) in zip(ts, ts[1:]):
        for h, v in points:
            if h0 <= h <= h1 and v < w0 + (w1 - w0) * (h - h0) / float(h1 - h0 or 1):
                return h
    for h, v in points:
        if ts and h >= ts[-1][0] and v < ts[-1][1]:
            return h
    return None


def behind(conn, plan=None, baseline=None, session=None):
    """{"session", "tag", "first", "last", "rows": [...], "behind": [...], "from": {(metric, source): date}}.
    Each row: date, metric, label, source, id, want, have, at (reading date), gap (have - want), status
    (met | behind | no_reading | after_run)."""
    session = session if session is not None else latest_session(conn)
    tag = player_tag(conn, session)
    span = conn.execute("SELECT first_hour, last_hour FROM session WHERE id=?", (session,)).fetchone() or (None, None)
    series = own_series(conn, session, [k for k, _l in OWN])
    if baseline is None and span[0] is not None and tag:
        path = baseline_path(tag, gamehour.text(span[0]).split(".")[0])
        if path is None:   # a later start compares with the baseline of the same campaign start, if one exists
            path = next((os.path.join(BASELINES, f) for f in sorted(os.listdir(BASELINES)) if f.startswith(tag + "-")),
                        None) if os.path.isdir(BASELINES) else None
        if path:
            with open(path, encoding="utf-8") as fh:
                baseline = json.load(fh)
    targets = plan_targets(plan, tag) + (baseline_targets(baseline) if baseline else [])
    rows = []
    for t in targets:
        h = _hour(t["date"])
        pts = series.get(t["metric"]) or []
        r = dict(t, label=LABEL.get(t["metric"], t["metric"]), have=None, at=None, gap=None)
        if span[0] is not None and h < span[0]:
            continue                      # before this run started: not its target
        if span[1] is not None and h > span[1]:
            r["status"] = "after_run"     # the run never reached the date
        else:
            got = value_at(pts, h)
            if got is None:
                r["status"] = "no_reading"
            else:
                r.update(have=got[1], at=gamehour.text(got[0])[:10], gap=round(got[1] - t["want"], 3),
                         status="met" if got[1] >= t["want"] else "behind")
        rows.append(r)
    rows.sort(key=lambda r: (_hour(r["date"]), r["metric"], r["source"]))
    since = {}
    groups = {}
    for t in targets:
        groups.setdefault((t["metric"], t["source"]), []).append(t)
    for key, ts in groups.items():
        h = _first_below(series.get(key[0]) or [], ts)
        if h is not None:
            since["%s|%s" % key] = gamehour.text(h)[:10]
    return {"session": session, "tag": tag,
            "first": gamehour.text(span[0])[:10] if span[0] is not None else None,
            "last": gamehour.text(span[1])[:10] if span[1] is not None else None,
            "rows": rows, "behind": [r for r in rows if r["status"] == "behind"], "from": since,
            "series_read": sum(1 for v in series.values() if v)}


def lines(rep, limit=8):
    """Short text lines: the largest shortfalls first, each with the date it began."""
    out = []
    worst = sorted(rep["behind"], key=lambda r: (r["gap"] / (r["want"] or 1), r["date"]))
    for r in worst[:limit]:
        since = rep["from"].get("%s|%s" % (r["metric"], r["source"]))
        out.append("- %s by %s (%s): %s, wanted %s, behind by %s (%d%%)%s" % (
            r["label"], r["date"], r["source"] if r["source"] == "plan" else "the AI baseline",
            _num(r["have"]), _num(r["want"]), _num(-r["gap"]), round(-100.0 * r["gap"] / (r["want"] or 1)),
            "; below the line since %s" % since if since else ""))
    met = sum(1 for r in rep["rows"] if r["status"] == "met")
    none_ = sum(1 for r in rep["rows"] if r["status"] == "no_reading")
    due = sum(1 for r in rep["rows"] if r["status"] != "after_run")
    if due:
        out.append("- %d of %d targets due in the run met, %d behind, %d with no reading" % (
            met, due, len(rep["behind"]), none_))
    return out


def _num(v):
    return ("%.2f" % v).rstrip("0").rstrip(".") if isinstance(v, float) and v != int(v) else "%d" % v


def packet(conn, session=None, months=6):
    """{metric: [(YYYY.MM, value)]}: the last reading of each of the last `months` months, own country."""
    series = own_series(conn, session, PACKET)
    out = {}
    for key in PACKET:
        by_month = {}
        for h, v in series.get(key) or []:
            by_month[gamehour.text(h)[:7]] = v
        if by_month:
            out[key] = sorted(by_month.items())[-months:]
    return out


def packet_lines(pk):
    return ["- %s: %s" % (LABEL.get(k, k), ", ".join("%s %s" % (m, _num(v)) for m, v in vals))
            for k, vals in pk.items()]


def run_report(run_dir, store_path=None, plan=None):
    """Open the run's store (or import the run into a temporary one) and return (behind report, packet)."""
    import tempfile
    from . import import_run, open_store
    tmp = None
    if store_path is None or not os.path.exists(store_path):
        tmp = tempfile.mkdtemp(prefix="hoi4-analytics-")
        store_path = os.path.join(tmp, "run.sqlite")
        conn = open_store(store_path, role="analyst")
        import_run(conn, run_dir)
    else:
        conn = open_store(store_path, role="analyst")
    try:
        if plan is None:
            try:
                with open(os.path.join(run_dir, "plan.json"), encoding="utf-8") as fh:
                    plan = json.load(fh)
            except (OSError, ValueError):
                plan = None
        session = conn.execute("SELECT id FROM session WHERE run_name=? ORDER BY id DESC LIMIT 1",
                               (os.path.basename(os.path.abspath(run_dir)),)).fetchone()
        session = session[0] if session else latest_session(conn)
        return behind(conn, plan, session=session), packet(conn, session)
    finally:
        conn.close()
        if tmp:
            import shutil
            shutil.rmtree(tmp, ignore_errors=True)


READS = "analytics_reads.jsonl"


def note_read(run_dir, by, rep):
    """One line in RUN/analytics_reads.jsonl per reader (the "systems in use" count)."""
    try:
        with open(os.path.join(run_dir, READS), "a", encoding="utf-8") as fh:
            fh.write(json.dumps({"by": by, "series": rep.get("series_read", 0), "targets": len(rep.get("rows") or []),
                                 "behind": len(rep.get("behind") or []), "last": rep.get("last")}) + "\n")
    except OSError:
        pass
