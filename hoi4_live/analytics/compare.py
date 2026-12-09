"""Compare one metric between two timelines, sessions or campaigns (DESIGN.md 6 hoi4_compare, M6).

Each side is resolved to one timeline. Both sides are bucketed (``step``: day, week or month; ``last`` sample in
the bucket) and aligned either by game hour (calendar) or by hours since the side's first sample
(``days_since_start``). The difference series (b - a) exists only where both sides have a sample in the bucket:
missing stays missing. The first divergence is the first common bucket where |b - a| exceeds both the absolute
and the relative tolerance."""

from . import gamehour
from .query import POINTS_MAX, STEPS, _aggregate, _round4

ALIGNS = ("calendar", "days_since_start")


class CompareError(ValueError):
    pass


def resolve_timeline(conn, side):
    """side: {"timeline": id} | {"session": id} | {"campaign": id} -> (timeline_id, session_id, player_tag).

    A session resolves to its timeline that reaches the latest game hour (the line that survived reloads); a
    campaign to its most recently imported session."""
    if not isinstance(side, dict) or len(side) != 1:
        raise CompareError("a side is one of {timeline: id}, {session: id}, {campaign: id}")
    (kind, ident), = side.items()
    if kind == "campaign":
        row = conn.execute("SELECT max(id) FROM session WHERE campaign_id=?", (ident,)).fetchone()
        if not row or row[0] is None:
            raise CompareError("campaign %s has no session" % ident)
        kind, ident = "session", row[0]
    if kind == "session":
        row = conn.execute("SELECT id FROM timeline WHERE session_id=? ORDER BY last_hour DESC, id DESC LIMIT 1",
                           (ident,)).fetchone()
        if not row:
            raise CompareError("session %s has no timeline" % ident)
        ident = row[0]
    elif kind != "timeline":
        raise CompareError("unknown side kind %r" % kind)
    row = conn.execute("SELECT t.id, t.session_id, c.player_tag FROM timeline t JOIN session s ON t.session_id=s.id "
                       "JOIN campaign c ON s.campaign_id=c.id WHERE t.id=?", (ident,)).fetchone()
    if not row:
        raise CompareError("timeline %s not found" % ident)
    return row


def _samples(conn, metric, timeline, entity):
    rows = conn.execute(
        "SELECT e.key, p.hour, p.value, p.quality FROM point p JOIN series s ON p.series_id=s.id "
        "JOIN metric m ON s.metric_id=m.id JOIN entity e ON s.entity_id=e.id "
        "WHERE m.key=? AND s.timeline_id=? ORDER BY e.key, p.hour", (metric, timeline)).fetchall()
    by_entity = {}
    for key, h, v, q in rows:
        by_entity.setdefault(key, []).append((h, v, q))
    if entity not in by_entity:
        return None
    return by_entity[entity]


def _pick_entity(conn, metric, timeline, entity, player):
    if entity:
        return entity
    keys = [r[0] for r in conn.execute(
        "SELECT DISTINCT e.key FROM series s JOIN metric m ON s.metric_id=m.id JOIN entity e ON s.entity_id=e.id "
        "WHERE m.key=? AND s.timeline_id=?", (metric, timeline))]
    for preferred in ("country:%s" % player, "world", "run"):
        if preferred in keys:
            return preferred
    if len(keys) == 1:
        return keys[0]
    raise CompareError("%s has %d entities on timeline %s: name one" % (metric, len(keys), timeline))


def _summary(samples):
    if not samples:
        return {"n": 0}
    vals = [v for _h, v, _q in samples]
    return {"n": len(vals), "first_hour": samples[0][0], "last_hour": samples[-1][0], "first": _round4(vals[0]),
            "last": _round4(vals[-1]), "min": _round4(min(vals)), "max": _round4(max(vals)),
            "mean": _round4(sum(vals) / len(vals))}


def compare(conn, metric, a, b, entity=None, step="week", align="calendar", abs_tol=0.0, rel_tol=0.01,
            max_rows=POINTS_MAX):
    if step not in STEPS or step == "raw":
        raise CompareError("step must be day, week or month")
    if align not in ALIGNS:
        raise CompareError("align must be calendar or days_since_start")
    max_rows = max(1, min(POINTS_MAX, int(max_rows)))
    sides = []
    for side in (a, b):
        tl, sess, player = resolve_timeline(conn, side)
        ent = _pick_entity(conn, metric, tl, entity, player)
        raw = _samples(conn, metric, tl, ent) or []
        sides.append({"timeline": tl, "session": sess, "entity": ent, "raw": raw})
    unit = conn.execute("SELECT unit FROM metric WHERE key=? ORDER BY version DESC LIMIT 1", (metric,)).fetchone()
    cur = STEPS.index(step)
    while True:
        keyed = []
        for s in sides:
            if align == "days_since_start" and s["raw"]:
                origin = s["raw"][0][0]
                shifted = [(h - origin, v, q) for h, v, q in s["raw"]]
                # day/week buckets over hours since start; a month is not defined there, use 30 days
                width = {"day": 24, "week": 168, "month": 720}[STEPS[cur]]
                buckets = {}
                for h, v, q in shifted:
                    buckets[h - h % width] = (v, q)
                keyed.append(buckets)
            else:
                keyed.append({h: (v, q) for h, v, q in _aggregate(s["raw"], STEPS[cur], "last")})
        common = sorted(set(keyed[0]) & set(keyed[1]))
        if len(common) <= max_rows or cur == len(STEPS) - 1:
            break
        cur += 1
    rows, first_div, worst = [], None, None
    for k in common:
        va, vb = keyed[0][k][0], keyed[1][k][0]
        d = vb - va
        rows.append({"key": k, "a": _round4(va), "b": _round4(vb), "diff": _round4(d)})
        if abs(d) > abs_tol and abs(d) > rel_tol * max(abs(va), abs(vb)) and first_div is None:
            first_div = k
        if worst is None or abs(d) > abs(worst[1]):
            worst = (k, d)
    truncated = len(rows) > max_rows
    rows = rows[:max_rows]
    for r in rows:
        if align == "calendar":
            r["date"] = gamehour.text(r["key"])
        else:
            r["days"] = round(r["key"] / 24.0, 3)
    out = {"metric": metric, "unit": unit[0] if unit else None, "align": align, "step": STEPS[cur],
           "a": {k: v for k, v in sides[0].items() if k != "raw"}, "b": {k: v for k, v in sides[1].items() if k != "raw"},
           "summary": {"a": _summary(sides[0]["raw"]), "b": _summary(sides[1]["raw"]), "common_buckets": len(common),
                       "first_divergence": None, "largest_diff": None,
                       "final_diff": rows[-1]["diff"] if rows else None,
                       "mean_diff": _round4(sum(r["diff"] for r in rows) / len(rows)) if rows else None},
           "diff": rows, "downsampled": STEPS[cur] != step, "truncated": truncated,
           "tolerance": {"abs": abs_tol, "rel": rel_tol}}
    if first_div is not None:
        out["summary"]["first_divergence"] = ({"hour": first_div, "date": gamehour.text(first_div)}
                                              if align == "calendar" else {"days": round(first_div / 24.0, 3)})
    if worst is not None:
        out["summary"]["largest_diff"] = {"key": worst[0], "diff": _round4(worst[1])}
    return out
