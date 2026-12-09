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

import bisect
import re

from . import gamehour
from .query import _round4

MAX_TOP = 100
# event kinds (substrings) that change stocks and counts by themselves: a jump across one is explained
KNOWN_EVENT_KINDS = ("war_started", "war_ended", "capitulated", "own_state_lost", "peace", "focus_finished",
                     "event_opened", "annex", "puppet")
XP_ACTIONS = re.compile(r"(?i)doctrine|template|design|variant|spirit|experience|\bxp\b|division_|ship_|plane_")
LINE_ACTIONS = re.compile(r"(?i)production|line|factor")
CAUSES = ("sample_gap", "recording_gap", "experience_spent", "lines_reassigned", "known_event", "zero_throughout",
          "unexplained")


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


class Causes(object):
    """Likely ordinary causes of a flag, where the store itself shows them (DESIGN.md 9; round 3):

    - sample_gap: a jump across an interval longer than 3x the series' median interval (the change built up
      unseen);
    - recording_gap: a gap no other series of the same source has a sample in (the recorder wrote nothing);
    - experience_spent: an experience metric (xp.*) that fell (spending is the only way down); evidence: the
      events of the window that name doctrines, templates or designs;
    - lines_reassigned: a production metric (line.*, ind.ic.*) whose jump coincides with another equipment's
      line IC changing by more than 1% in the same window; evidence: those equipments and production events;
    - known_event: a jump whose window holds an event that moves stocks by itself (war start or end,
      capitulation, state lost, peace, focus finished, game event); evidence: those events;
    - zero_throughout: a flat flow at 0 (nothing produced or spent: inactive, not stuck);
    - unexplained: none of these."""

    def __init__(self, conn, session):
        self.conn = conn
        self.events = conn.execute(
            "SELECT ev.hour, ev.id, ev.kind, coalesce(ev.summary, '') FROM event ev JOIN source so ON "
            "ev.source_id=so.id WHERE so.session_id=? AND ev.hour IS NOT NULL ORDER BY ev.hour, ev.id",
            (session,)).fetchall()
        self.ev_hours = [e[0] for e in self.events]
        self.lines = {}
        for ekey, h, v in conn.execute(
                "SELECT e.key, p.hour, p.value FROM point p JOIN series s ON p.series_id=s.id JOIN metric m ON "
                "s.metric_id=m.id JOIN entity e ON s.entity_id=e.id JOIN timeline t ON s.timeline_id=t.id "
                "WHERE m.key='line.ic' AND t.session_id=? ORDER BY e.key, p.hour", (session,)):
            self.lines.setdefault(ekey, ([], []))
            self.lines[ekey][0].append(h)
            self.lines[ekey][1].append(v)
        self.source_hours = {}

    def _window(self, h0, h1):
        a, b = bisect.bisect_left(self.ev_hours, h0), bisect.bisect_right(self.ev_hours, h1)
        return self.events[a:b]

    def _line_at(self, ekey, h):
        hs, vs = self.lines[ekey]
        k = bisect.bisect_right(hs, h) - 1
        return vs[k] if k >= 0 else None

    def _source_hours(self, src):
        if src not in self.source_hours:
            self.source_hours[src] = sorted({r[0] for r in self.conn.execute(
                "SELECT DISTINCT p.hour FROM point p JOIN series s ON p.series_id=s.id WHERE s.source_id=?",
                (src,))})
        return self.source_hours[src]

    def classify(self, flag, mkey, ekey, src, hours, detail, med_gap):
        h0, h1 = hours[0], hours[-1]
        if flag == "gap":
            sh = self._source_hours(src)
            inside = bisect.bisect_left(sh, h1) - bisect.bisect_right(sh, h0)
            return ("recording_gap", {"source_samples_inside": 0}) if inside == 0 else ("unexplained", {})
        if flag == "flat":
            return ("zero_throughout", {}) if detail.get("value") == 0 else ("unexplained", {})
        if med_gap and h1 - h0 > 3 * med_gap:
            return "sample_gap", {"interval_days": round((h1 - h0) / 24.0, 2),
                                  "median_interval_days": round(med_gap / 24.0, 2)}
        window = self._window(h0, h1)
        if mkey.startswith("xp.") and detail.get("robust_z", 0) < 0:
            ev = [e for e in window if XP_ACTIONS.search(e[3])]
            return "experience_spent", {"events": [{"id": e[1], "kind": e[2], "summary": e[3][:120]}
                                                   for e in ev[:5]]}
        if mkey.startswith("line.") or mkey.startswith("ind.ic."):
            moved = []
            for other in self.lines:
                if other == ekey:
                    continue
                a, b = self._line_at(other, h0), self._line_at(other, h1)
                if a is None and b is None:
                    continue
                a, b = a or 0.0, b or 0.0
                if abs(b - a) > 0.01 * max(abs(a), abs(b), 1e-9):
                    moved.append(other.split(":", 1)[-1])
            if moved:
                ev = [e for e in window if LINE_ACTIONS.search(e[3])]
                return "lines_reassigned", {"other_lines_changed": moved[:8], "count": len(moved),
                                            "events": [{"id": e[1], "kind": e[2]} for e in ev[:5]]}
        known = [e for e in window if any(k in e[2] for k in KNOWN_EVENT_KINDS)]
        if known:
            return "known_event", {"events": [{"id": e[1], "kind": e[2], "summary": e[3][:120]} for e in known[:5]],
                                   "count": len(known)}
        return "unexplained", {}


def _median_gap(points):
    return _median([b[0] - a[0] for a, b in zip(points, points[1:])]) if len(points) > 1 else None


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


def scan(conn, session=None, metrics=None, entity_prefix=None, top=20, classify=True, only=None, **thresholds):
    """Flags over the series of one session (default: the latest), strongest first, at most ``top``.

    Each flag carries its likely ordinary cause (Causes) unless ``classify`` is false; ``only`` keeps the
    flags of the named cause classes (e.g. ("unexplained",)). ``counts`` and ``causes`` cover every flag."""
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
    causes = Causes(conn, session) if classify else None
    for sid, src, mkey, kind, ekey in conn.execute(sql + " ORDER BY m.key, e.key", args).fetchall():
        pts = conn.execute("SELECT hour, value FROM point WHERE series_id=? ORDER BY hour", (sid,)).fetchall()
        scanned += 1
        med = _median_gap(pts)
        for flag, score, hours, detail in series_flags(pts, kind, **thresholds):
            cause = causes.classify(flag, mkey, ekey, src, hours, detail, med) if causes else None
            flags.append((score, flag, mkey, ekey, sid, src, hours, detail, cause))
    flags.sort(key=lambda f: (-f[0], f[2], f[3], f[6][0]))
    counts, by_cause = {}, {}
    for f in flags:
        counts[f[1]] = counts.get(f[1], 0) + 1
        if f[8] is not None:
            by_cause[f[8][0]] = by_cause.get(f[8][0], 0) + 1
    if only:
        flags = [f for f in flags if f[8] is not None and f[8][0] in only]

    def item(f):
        score, flag, mkey, ekey, sid, src, hours, detail, cause = f
        it = {"flag": flag, "metric": mkey, "entity": ekey, "score": _round4(score), "detail": detail,
              "evidence": _evidence(conn, sid, src, hours)}
        if cause is not None:
            it["cause"] = {"class": cause[0], "evidence": cause[1]}
        return it

    return {"session": session, "series_scanned": scanned, "counts": counts, "causes": by_cause,
            "items": [item(f) for f in flags[:top]], "truncated": len(flags) > top}
