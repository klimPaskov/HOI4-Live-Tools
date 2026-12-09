"""Simple anomaly flags per series (DESIGN.md 9, M6): gaps, jumps beyond a robust threshold, flat flows.

- gap: two consecutive samples further apart than ``gap_factor`` x the series' median interval (and at least
  ``gap_min_hours``); the missing span is reported, never filled.
- jump: a change between consecutive samples whose robust z-score exceeds ``jump_z``: centre the median change,
  scale 1.4826 x the larger of the changes' MAD and the median size of the non-zero changes (a step series,
  mostly unchanged, is scaled by its typical step, not by 0) and at least ``range_floor`` x the series' range.
  A series that never changes is not scored.
- flat: a ``flow`` metric whose value stays identical over at least ``flat_min_samples`` samples spanning at
  least ``flat_min_days`` game days (a flow is expected to move).

Every flag cites its evidence: the series id, the hours of the points, and the stored raw document or tool-log
source each point came from (``source`` rows; ``raw_doc`` for snapshots). Results are bounded (``top``)."""

from . import gamehour
from .query import _round4

MAX_TOP = 100


def _median(xs):
    s = sorted(xs)
    n = len(s)
    if not n:
        return None
    return s[n // 2] if n % 2 else (s[n // 2 - 1] + s[n // 2]) / 2.0


def series_flags(points, kind, gap_factor=3.0, gap_min_hours=72, jump_z=6.0, flat_min_samples=5,
                 flat_min_days=30, range_floor=0.02):
    """points: [(hour, value)] sorted -> [(flag, score, [hours], detail)]."""
    out = []
    if len(points) < 2:
        return out
    hours = [h for h, _v in points]
    gaps = [b - a for a, b in zip(hours, hours[1:])]
    med_gap = _median(gaps)
    for i, g in enumerate(gaps):
        if med_gap and g > gap_factor * med_gap and g >= gap_min_hours:
            out.append(("gap", g / float(med_gap), [hours[i], hours[i + 1]],
                        {"missing_days": round(g / 24.0, 2), "median_interval_days": round(med_gap / 24.0, 2)}))
    deltas = [b[1] - a[1] for a, b in zip(points, points[1:])]
    if len(deltas) >= 4:
        med = _median(deltas)
        mad = _median([abs(d - med) for d in deltas]) * 1.4826
        # a step series (most changes 0) has MAD 0 or tiny: scale by its typical non-zero change instead
        moving = [abs(d - med) for d in deltas if d != med]
        if moving:
            mad = max(mad, 1.4826 * _median(moving))
        vals = [v for _h, v in points]
        mad = max(mad, range_floor * (max(vals) - min(vals)))  # tiny wobbles never set the scale
        if mad > 0:
            for i, d in enumerate(deltas):
                z = (d - med) / mad
                if abs(z) > jump_z:
                    out.append(("jump", abs(z), [hours[i], hours[i + 1]],
                                {"from": _round4(points[i][1]), "to": _round4(points[i + 1][1]),
                                 "robust_z": _round4(z)}))
    if kind == "flow":
        start = 0
        for i in range(1, len(points) + 1):
            if i == len(points) or points[i][1] != points[start][1]:
                n = i - start
                span = points[i - 1][0] - points[start][0]
                if n >= flat_min_samples and span >= flat_min_days * 24:
                    out.append(("flat", span / 24.0, [points[start][0], points[i - 1][0]],
                                {"value": _round4(points[start][1]), "samples": n, "days": round(span / 24.0, 2)}))
                start = i
    return out


def _evidence(conn, series_id, source_id, hours):
    src = conn.execute("SELECT kind, path FROM source WHERE id=?", (source_id,)).fetchone()
    ev = {"series": series_id, "hours": hours, "dates": [gamehour.text(h) for h in hours],
          "source": {"id": source_id, "kind": src[0], "path": src[1]} if src else None}
    if src and src[0] == "snapshot_set":
        session = conn.execute("SELECT session_id FROM source WHERE id=?", (source_id,)).fetchone()[0]
        docs = []
        for h in hours:
            row = conn.execute("SELECT s.id, s.path FROM raw_doc r JOIN source s ON r.source_id=s.id "
                               "WHERE s.session_id=? AND r.hour=?", (session, h)).fetchone()
            if row:
                docs.append({"source": row[0], "path": row[1]})
        ev["raw_docs"] = docs
    return ev


def scan(conn, session=None, metrics=None, entity_prefix=None, top=20, **thresholds):
    """Flags over the series of one session (default: the latest), strongest first, at most ``top``."""
    top = max(1, min(MAX_TOP, int(top)))
    if session is None:
        row = conn.execute("SELECT max(id) FROM session").fetchone()
        session = row[0] if row else None
    sql = ("SELECT s.id, s.source_id, m.key, m.kind, e.key FROM series s JOIN metric m ON s.metric_id=m.id "
           "JOIN entity e ON s.entity_id=e.id JOIN timeline t ON s.timeline_id=t.id WHERE t.session_id=?")
    args = [session]
    if metrics:
        sql += " AND m.key IN (%s)" % ",".join("?" * len(metrics))
        args += list(metrics)
    if entity_prefix:
        sql += " AND substr(e.key, 1, ?) = ?"
        args += [len(entity_prefix), entity_prefix]
    flags = []
    scanned = 0
    for sid, src, mkey, kind, ekey in conn.execute(sql + " ORDER BY m.key, e.key", args).fetchall():
        pts = conn.execute("SELECT hour, value FROM point WHERE series_id=? ORDER BY hour", (sid,)).fetchall()
        scanned += 1
        for flag, score, hours, detail in series_flags(pts, kind, **thresholds):
            flags.append((score, flag, mkey, ekey, sid, src, hours, detail))
    flags.sort(key=lambda f: (-f[0], f[2], f[3], f[6][0]))
    counts = {}
    for f in flags:
        counts[f[1]] = counts.get(f[1], 0) + 1
    items = [{"flag": flag, "metric": mkey, "entity": ekey, "score": _round4(score), "detail": detail,
              "evidence": _evidence(conn, sid, src, hours)}
             for score, flag, mkey, ekey, sid, src, hours, detail in flags[:top]]
    return {"session": session, "series_scanned": scanned, "counts": counts, "items": items,
            "truncated": len(flags) > top}
