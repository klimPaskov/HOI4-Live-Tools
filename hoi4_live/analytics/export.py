"""CSV export in upstream's long format plus provenance columns (INCREMENT-1 section 7).

Header ``date,series,metric,daily,cumulative,hour,unit,quality,session``; the first five columns follow
Hoi4_IC_Graphs ``src/export/csv.rs`` (MIT, zVSciy): one row per date, series and metric, numbers with six
decimals and no trailing zeros. ``cumulative`` is filled only for ``flow`` metrics whose series is sampled
every day (consecutive points exactly 24 hours apart); sparser samples cannot be summed into a total."""

import csv

from . import gamehour
from .store import VisibilityError

HEADER = ("date", "series", "metric", "daily", "cumulative", "hour", "unit", "quality", "session")


def number(value):
    """Six decimals without float noise or trailing zeros (upstream ``csv.rs`` ``number``)."""
    text = "%.6f" % value
    if "." in text:
        text = text.rstrip("0").rstrip(".")
    return text


def _is_daily(points):
    if len(points) < 2:
        return False
    return all(b[0] - a[0] == 24 for a, b in zip(points, points[1:]))


def export_csv(conn, out_path, metric_ids, entity_keys=None, session=None):
    """Write the points of ``metric_ids`` (optionally only ``entity_keys``; optionally one session) to
    ``out_path``. Returns {"rows": n, "series": n}."""
    rows = 0
    nseries = 0
    with open(out_path, "w", encoding="utf-8", newline="") as f:
        w = csv.writer(f, lineterminator="\n")
        w.writerow(HEADER)
        for mid in metric_ids:
            mrows = conn.execute("SELECT id, unit, kind, visibility FROM metric WHERE key=? ORDER BY version",
                                 (mid,)).fetchall()
            if not mrows:
                raise KeyError("metric %r has no data in this store" % (mid,))
            if any(r[3] == "OMNI" for r in mrows) and getattr(conn, "role", "analyst") == "player":
                raise VisibilityError("metric %s is OMNI; role player may not export it" % mid)
            for metric_row, unit, kind, _vis in mrows:
                sql = ("SELECT s.id, e.key, t.session_id FROM series s JOIN entity e ON s.entity_id=e.id "
                       "JOIN timeline t ON s.timeline_id=t.id WHERE s.metric_id=?")
                args = [metric_row]
                if session is not None:
                    sql += " AND t.session_id=?"
                    args.append(int(session))
                if entity_keys:
                    sql += " AND e.key IN (%s)" % ",".join("?" * len(entity_keys))
                    args += list(entity_keys)
                for sid, ekey, sess in conn.execute(sql + " ORDER BY t.session_id, s.timeline_id, e.key, s.id",
                                                    args).fetchall():
                    pts = conn.execute("SELECT hour, value, quality FROM point WHERE series_id=? ORDER BY hour",
                                       (sid,)).fetchall()
                    nseries += 1
                    cumulate = kind == "flow" and _is_daily(pts)
                    total = 0.0
                    for h, v, q in pts:
                        total += v
                        w.writerow((gamehour.day_text(h), ekey, mid, number(v), number(total) if cumulate else "",
                                    h, unit, q, sess))
                        rows += 1
    return {"rows": rows, "series": nseries}
