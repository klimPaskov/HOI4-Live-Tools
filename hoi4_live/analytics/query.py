"""The three bounded read queries (INCREMENT-1 section 6). The future MCP tools wrap these unchanged.

Every result is bounded: metric pages of at most 50, at most 16 series and 2,000 points per series call
(coarsened raw -> day -> week -> month before anything is cut), event pages of at most 100 rows without
``detail``. Missing samples stay missing: an empty bucket yields no point."""

from . import gamehour
from .store import VisibilityError

METRIC_PAGE_MAX = 50
SERIES_MAX = 16
POINTS_MAX = 2000
EVENTS_PAGE_MAX = 100
SUMMARY_MAX = 200
STEPS = ("raw", "day", "week", "month")
AGGS = ("last", "mean", "min", "max", "sum")
_NULL_HOUR_ORDER = 1 << 62


def _clamp(v, lo, hi, default):
    try:
        v = int(v)
    except (TypeError, ValueError):
        v = default
    return max(lo, min(hi, v))


def _round4(v):
    return float("%.4g" % v)


def _role(conn):
    return getattr(conn, "role", "analyst")


# ---------------------------------------------------------------- metrics

def list_metrics(conn, registry, domain=None, text=None, visibility=None, limit=50, offset=0, status=None):
    limit = _clamp(limit, 1, METRIC_PAGE_MAX, METRIC_PAGE_MAX)
    offset = max(0, _clamp(offset, 0, 1 << 31, 0))
    cov = {}
    for key, unit, kind, vis, nseries, npoints, first, last in conn.execute(
            "SELECT m.key, m.unit, m.kind, m.visibility, count(DISTINCT s.id), count(p.hour), min(p.hour), "
            "max(p.hour) FROM metric m LEFT JOIN series s ON s.metric_id=m.id "
            "LEFT JOIN point p ON p.series_id=s.id GROUP BY m.key ORDER BY m.key"):
        cov[key] = {"unit": unit, "kind": kind, "visibility": vis, "series": nseries, "points": npoints,
                    "first_hour": first, "last_hour": last}
    rows = []
    for mid in sorted(set(registry) | set(cov)):
        e = registry.get(mid)
        c = cov.get(mid, {})
        if e is not None:
            row = {"id": mid, "unit": e["unit"], "kind": e["kind"], "visibility": e["visibility"],
                   "status": e["status"], "evidence": e["evidence"], "domain": e.get("domain")}
        else:
            row = {"id": mid, "unit": c.get("unit"), "kind": c.get("kind"), "visibility": c.get("visibility"),
                   "status": "unregistered", "evidence": None, "domain": None}
        row.update({"points": c.get("points", 0), "series": c.get("series", 0),
                    "first_hour": c.get("first_hour"), "last_hour": c.get("last_hour")})
        if _role(conn) == "player" and row["visibility"] == "OMNI":
            continue
        if domain and row["domain"] != domain:
            continue
        if visibility and row["visibility"] != visibility:
            continue
        if status and row["status"] != status:
            continue
        if text:
            hay = (mid + " " + ((e or {}).get("definition") or "")).lower()
            if text.lower() not in hay:
                continue
        rows.append(row)
    page = rows[offset:offset + limit]
    nxt = offset + limit if offset + limit < len(rows) else None
    return {"metrics": page, "total": len(rows), "next_offset": nxt}


# ---------------------------------------------------------------- series

def _bucket(h, step):
    if step == "raw":
        return h
    if step == "day":
        return h - h % 24
    if step == "week":
        return h - h % 168
    y, m = gamehour.month_key(h)
    return gamehour.month_start(y, m)


def _aggregate(samples, step, agg):
    """samples: [(hour, value, quality)] sorted by hour -> [(bucket_hour, value, quality)]."""
    if step == "raw":
        return list(samples)
    out = []
    cur, vals, q = None, [], 0
    for h, v, qq in samples:
        b = _bucket(h, step)
        if b != cur and vals:
            out.append((cur, _agg(vals, agg), q))
            vals, q = [], 0
        cur = b
        vals.append(v)
        q |= qq
    if vals:
        out.append((cur, _agg(vals, agg), q))
    return out


def _agg(vals, agg):
    if agg == "last":
        return vals[-1]
    if agg == "mean":
        return sum(vals) / len(vals)
    if agg == "min":
        return min(vals)
    if agg == "max":
        return max(vals)
    return sum(vals)


def _session_for(conn, metric_ids, session):
    if session is not None:
        return int(session)
    marks = ",".join("?" * len(metric_ids))
    row = conn.execute("SELECT max(t.session_id) FROM series s JOIN timeline t ON s.timeline_id=t.id "
                       "WHERE s.metric_id IN (%s)" % marks, metric_ids).fetchone()
    return row[0] if row else None


def get_series(conn, metric, entity=None, session=None, from_hour=None, to_hour=None, step="raw", agg="last",
               max_points=POINTS_MAX):
    if step not in STEPS:
        raise ValueError("step must be one of %s" % ", ".join(STEPS))
    if agg not in AGGS:
        raise ValueError("agg must be one of %s" % ", ".join(AGGS))
    max_points = _clamp(max_points, 1, POINTS_MAX, POINTS_MAX)
    mrows = conn.execute("SELECT id, unit, visibility, version FROM metric WHERE key=? ORDER BY version",
                         (metric,)).fetchall()
    if not mrows:
        raise KeyError("metric %r has no data in this store" % (metric,))
    unit, vis = mrows[-1][1], mrows[-1][2]
    if vis == "OMNI" and _role(conn) == "player":
        raise VisibilityError("metric %s is OMNI; role player may not read it" % metric)
    metric_ids = [r[0] for r in mrows]
    sess = _session_for(conn, metric_ids, session)
    sql = ("SELECT s.id, e.key, s.timeline_id, s.source_id FROM series s JOIN entity e ON s.entity_id=e.id "
           "JOIN timeline t ON s.timeline_id=t.id WHERE s.metric_id IN (%s) AND t.session_id=?"
           % ",".join("?" * len(metric_ids)))
    args = list(metric_ids) + [sess]
    if entity:
        if entity.endswith(":"):
            sql += " AND e.key >= ? AND e.key < ?"
            args += [entity, entity[:-1] + chr(ord(":") + 1)]
        else:
            sql += " AND e.key = ?"
            args.append(entity)
    sql += " ORDER BY e.key, s.timeline_id, s.source_id LIMIT ?"
    args.append(SERIES_MAX + 1)
    srows = conn.execute(sql, args).fetchall()
    truncated = len(srows) > SERIES_MAX
    srows = srows[:SERIES_MAX]

    raw = []
    for sid, ekey, tl, src in srows:
        q = "SELECT hour, value, quality FROM point WHERE series_id=?"
        a = [sid]
        if from_hour is not None:
            q += " AND hour >= ?"
            a.append(int(from_hour))
        if to_hour is not None:
            q += " AND hour <= ?"
            a.append(int(to_hour))
        raw.append((ekey, tl, src, conn.execute(q + " ORDER BY hour", a).fetchall()))

    downsampled = False
    cur = STEPS.index(step)
    while True:
        built = [(ekey, tl, src, _aggregate(pts, STEPS[cur], agg)) for ekey, tl, src, pts in raw]
        total = sum(len(b[3]) for b in built)
        if total <= max_points or cur == len(STEPS) - 1:
            break
        cur += 1
        downsampled = True
    if total > max_points:
        truncated = True
        left = max_points
        cut = []
        for ekey, tl, src, pts in built:
            cut.append((ekey, tl, src, pts[:left]))
            left -= len(cut[-1][3])
        built = cut
    series = [{"entity": ekey, "timeline": tl,
               "points": [[h, gamehour.text(h), _round4(v), q] for h, v, q in pts]}
              for ekey, tl, src, pts in built]
    build = conn.execute("SELECT b.build_id FROM session s LEFT JOIN build b ON s.build_id=b.id WHERE s.id=?",
                         (sess,)).fetchone()
    return {"metric": metric, "unit": unit, "visibility": vis, "step": STEPS[cur], "agg": agg, "series": series,
            "downsampled": downsampled, "truncated": truncated,
            "provenance": {"sources": len({r[2] for r in srows}), "session": sess,
                           "build_id": build[0] if build else None}}


# ---------------------------------------------------------------- events

def _like_escape(s):
    return s.replace("\\", "\\\\").replace("%", "\\%").replace("_", "\\_")


def query_events(conn, kind_prefix=None, from_hour=None, to_hour=None, text=None, limit=100, cursor=None,
                 session=None):
    limit = _clamp(limit, 1, EVENTS_PAGE_MAX, EVENTS_PAGE_MAX)
    order = "COALESCE(ev.hour, %d)" % _NULL_HOUR_ORDER
    sql = "SELECT ev.id, ev.hour, ev.kind, ev.summary, %s FROM event ev" % order
    where, args = [], []
    if session is not None:
        sql += " JOIN source so ON ev.source_id=so.id"
        where.append("so.session_id=?")
        args.append(int(session))
    if kind_prefix:
        where.append("ev.kind LIKE ? ESCAPE '\\'")
        args.append(_like_escape(kind_prefix) + "%")
    if from_hour is not None:
        where.append("ev.hour >= ?")
        args.append(int(from_hour))
    if to_hour is not None:
        where.append("ev.hour <= ?")
        args.append(int(to_hour))
    if text:
        where.append("ev.summary LIKE ? ESCAPE '\\'")
        args.append("%" + _like_escape(text) + "%")
    if cursor:
        try:
            ck, cid = (int(x) for x in str(cursor).split(":", 1))
        except ValueError:
            raise ValueError("bad cursor %r" % (cursor,))
        where.append("(%s > ? OR (%s = ? AND ev.id > ?))" % (order, order))
        args += [ck, ck, cid]
    if where:
        sql += " WHERE " + " AND ".join(where)
    sql += " ORDER BY %s, ev.id LIMIT ?" % order
    args.append(limit + 1)
    rows = conn.execute(sql, args).fetchall()
    more = len(rows) > limit
    rows = rows[:limit]
    events = [{"id": i, "hour": h, "date": gamehour.text(h) if h is not None else None, "kind": k,
               "summary": (s or "")[:SUMMARY_MAX] if s is not None else None} for i, h, k, s, _o in rows]
    nxt = "%d:%d" % (rows[-1][4], rows[-1][0]) if more and rows else None
    return {"events": events, "next_cursor": nxt}
