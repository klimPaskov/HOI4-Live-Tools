"""The "mod metrics" section of the offline report, for sessions imported from game.log (importer game_log_v1).

Charts and tables come from the surviving history (the last timeline, and of each earlier one what precedes the
reloads after it); earlier timelines are listed per entity. Files written beside report.html:
``mod_series.csv`` (long format, every timeline), ``entity_<kind>_<name>.csv`` (one wide timeline per entity:
date, hour, timeline, surviving, one column per metric), ``milestones.csv``."""

import csv
import html
import os
import re

from . import gamehour
from .export import export_csv, number
from .importers import game_log

STATUS_COLOR = {"met": "#059669", "missing": "#dc2626", "outside_window": "#d97706", "too_early": "#d97706",
                "diverged": "#d97706", "skipped": "#dc2626", "pending": "#2563eb",
                "not_applicable": "#6b7280", "not_recorded": "#6b7280"}


def _esc(s):
    return html.escape("" if s is None else str(s))


def _timelines(conn, session):
    return conn.execute("SELECT id, branch_hour, first_hour, last_hour FROM timeline WHERE session_id=? ORDER BY id",
                        (session,)).fetchall()


def surviving_points(conn, session, metric, entity, tls=None):
    """[(hour, value)] of the surviving history of one metric and entity."""
    tls = tls or _timelines(conn, session)
    out, cut = {}, None
    for tid, branch, _f, _l in reversed(tls):
        for h, v in conn.execute(
                "SELECT p.hour, p.value FROM point p JOIN series s ON p.series_id=s.id JOIN metric m ON "
                "s.metric_id=m.id JOIN entity e ON s.entity_id=e.id WHERE m.key=? AND e.key=? AND s.timeline_id=?",
                (metric, entity, tid)):
            if cut is None or h < cut:
                out.setdefault(h, v)
        if branch is not None:
            cut = branch if cut is None else min(cut, branch)
    return sorted(out.items())


def section(conn, session, gl, out_dir, svg_chart, values_table, palette):
    """-> (html parts, files written, metric ids)."""
    tls = _timelines(conn, session)
    have = conn.execute(
        "SELECT DISTINCT m.key, e.key, m.unit FROM series s JOIN metric m ON s.metric_id=m.id JOIN entity e ON "
        "s.entity_id=e.id JOIN timeline t ON s.timeline_id=t.id JOIN source so ON s.source_id=so.id "
        "WHERE t.session_id=? AND so.kind='game_log' ORDER BY m.key, e.key", (session,)).fetchall()
    metrics = sorted({m for m, _e, _u in have})
    units = {m: u for m, _e, u in have}
    ents = {}
    for m, e, _u in have:
        ents.setdefault(m, []).append(e)
    first = min((t[2] for t in tls if t[2] is not None), default=None)
    last = max((t[3] for t in tls if t[3] is not None), default=None)
    s = gl["summary"]
    rep_cfg = gl.get("report") or {}
    compare = [m for m in rep_cfg.get("compare") or [m for m in metrics if len(ents[m]) > 1] if m in ents]
    score = [m for m in rep_cfg.get("score") or [m for m in metrics if len(ents[m]) == 1] if m in ents]
    parts = ["<h2 id='mod'>mod metrics: %s</h2>" % _esc(gl["map"]),
             "<p class='muted'>From game.log through the map %s (sha256 %s). Game dates as the engine wrote them; "
             "charts show the surviving history (after reloads); a gap is a missing month, never a zero.</p>"
             % (_esc(gl["map"]), _esc(gl.get("map_sha256", "")[:16]))]
    rows = [("first date", s["first_date"]), ("last date", s["last_date"]), ("latest date", s["max_date"]),
            ("end", s["end"] + (" at %s" % s["end_date"] if s.get("end_date") else "")),
            ("cause (harness record)", s.get("cause") or ("-" if s.get("terminal") else "none")),
            ("harness end", " / ".join(x for x in (s.get("harness_cause"), s.get("cause_class")) if x) or "none"),
            ("harness findings", "; ".join(s.get("harness_findings") or []) or "none"),
            ("classification", s["classification"]),
            ("game days per real hour", s["game_days_per_real_hour"]),
            ("real time", "%.2f h" % (s["real_seconds"] / 3600.0) if s["real_seconds"] else None),
            ("midnight wraps", s["midnight_wraps"]), ("timelines", s["timelines"]),
            ("reloads to", ", ".join(s["reloads"]) or "none"),
            ("crash marker lines", ", ".join(str(x) for x in s["crash_lines"]) or "none"),
            ("truncated last line", s["truncated_line"] or "no"),
            ("lines read / matched", "%s / %s" % (s["lines"], sum(s["matched"].values()))),
            ("unknown fields", ", ".join("%s %d" % kv for kv in sorted(gl["unknown_fields"].items())) or "none"),
            ("unknown kinds", ", ".join("%s %d" % kv for kv in sorted(gl["unknown_kinds"].items())) or "none"),
            ("undated / unparsed lines", "%d / %d" % (gl["undated"], sum(n for k, n in gl["events"].items()
                                                                          if k.endswith(".unparsed"))))]
    if s.get("problem"):
        parts.append("<p><b>no values read: %s</b></p>" % _esc(s["problem"]))
    parts.append("<h3>run</h3><table>%s</table>" % "".join(
        "<tr><td>%s</td><td>%s</td></tr>" % (_esc(k), _esc(v)) for k, v in rows))
    if gl.get("tests"):
        parts.append("<h3>tests</h3><table><tr><th>test</th><th>result</th><th>untested</th></tr>%s</table>"
                     % "".join("<tr><td>%s</td><td>%s</td><td>%s</td></tr>"
                               % (_esc(t["name"]), ("pass" if t["passed"] else "FAIL")
                                  + ("" if t.get("settled", True) else " (pending)"),
                                  _esc("; ".join(t.get("untested") or []))) for t in gl["tests"]))
    ms = gl.get("milestones") or []
    if ms:
        counts = {}
        for r in ms:
            counts[r["status"]] = counts.get(r["status"], 0) + 1
        parts.append("<h3>milestones</h3><p>%s</p><table><tr><th>milestone</th><th>class</th><th>status</th>"
                     "<th>date</th><th>window</th><th>findings / notes</th><th>untested</th></tr>"
                     % _esc(", ".join("%s %d" % kv for kv in sorted(counts.items()))))
        for r in ms:
            st = r["status"] + (" (%s)" % r["reason"] if r.get("reason") else "")
            fn = ["FINDING: " + x for x in r.get("findings") or []] + ["note: " + x for x in r.get("notes") or []]
            parts.append("<tr><td>%s</td><td>%s</td><td style='color:%s'>%s</td><td>%s</td><td>%s</td><td>%s</td>"
                         "<td>%s</td></tr>" % (_esc(r["label"]), _esc(r["class"]),
                                               STATUS_COLOR.get(r["status"], "inherit"), _esc(st),
                                               _esc(r["date"] or ""),
                                               _esc(" .. ".join(x or "" for x in r["window"]) if r["window"] else ""),
                                               _esc("; ".join(fn)), _esc("; ".join(r.get("untested") or []))))
        parts.append("</table>")
    parts.append("<div class='grid'>")
    for m in compare:
        series = [(e.split(":", 1)[-1], surviving_points(conn, session, m, e, tls)) for e in ents[m]]
        series = [x for x in series if x[1]][:8]
        legend = "".join("<span><i class='sw' style='background:%s'></i>%s</span>" % (palette[i % 8], _esc(l))
                         for i, (l, _p) in enumerate(series))
        title = "%s by entity (%s)" % (m, units[m])
        parts.append("<div class='card'><h3>%s</h3><div class='legend'>%s</div>%s%s</div>"
                     % (_esc(title), legend, svg_chart(series, first, last, units[m], title),
                        values_table(series, units[m])))
    for m in score:
        if m in compare:
            continue
        e = ents[m][0]
        pts = surviving_points(conn, session, m, e, tls)
        title = "%s (%s)" % (m, units[m])
        parts.append("<div class='card'><h3>%s</h3>%s%s</div>"
                     % (_esc(title), svg_chart([(m, pts)], first, last, units[m], title),
                        values_table([(m, pts)], units[m])))
    parts.append("</div>")
    # timelines per entity
    seg = conn.execute(
        "SELECT e.key, t.id, min(p.hour), max(p.hour), count(*) FROM point p JOIN series s ON p.series_id=s.id "
        "JOIN entity e ON s.entity_id=e.id JOIN timeline t ON s.timeline_id=t.id JOIN source so ON "
        "s.source_id=so.id WHERE t.session_id=? AND so.kind='game_log' GROUP BY e.key, t.id ORDER BY e.key, t.id",
        (session,)).fetchall()
    parts.append("<h3>timelines per entity</h3><table><tr><th>entity</th><th>timeline</th><th>first</th>"
                 "<th>last</th><th>points</th></tr>%s</table>" % "".join(
                     "<tr><td>%s</td><td>%s</td><td>%s</td><td>%s</td><td>%d</td></tr>"
                     % (_esc(e), t, gamehour.text(a), gamehour.text(b), n) for e, t, a, b, n in seg))
    files = []
    if metrics:
        path = os.path.join(out_dir, "mod_series.csv")
        export_csv(conn, path, metrics, session=session)
        files.append(path)
    tl_index = {tid: k for k, (tid, _b, _f, _l) in enumerate(tls)}
    for ent in sorted({e for _m, e, _u in have}):
        cols = [m for m in metrics if ent in ents[m]]
        alive = {m: dict(surviving_points(conn, session, m, ent, tls)) for m in cols}
        table = {}
        for m in cols:
            for tid, h, v in conn.execute(
                    "SELECT s.timeline_id, p.hour, p.value FROM point p JOIN series s ON p.series_id=s.id JOIN metric "
                    "mm ON s.metric_id=mm.id JOIN entity e ON s.entity_id=e.id JOIN timeline t ON s.timeline_id=t.id "
                    "WHERE mm.key=? AND e.key=? AND t.session_id=?", (m, ent, session)):
                table.setdefault((tl_index[tid], h), {})[m] = v
        path = os.path.join(out_dir, "entity_%s.csv" % re.sub(r"[^A-Za-z0-9_.-]", "_", ent.replace(":", "_")))
        with open(path, "w", encoding="utf-8", newline="") as f:
            w = csv.writer(f, lineterminator="\n")
            w.writerow(["date", "hour", "timeline", "surviving"] + cols)
            for (tl, h), vals in sorted(table.items()):
                surv = all(alive[m].get(h) == vals[m] for m in vals) and any(h in alive[m] for m in vals)
                w.writerow([gamehour.text(h), h, tl, 1 if surv else 0] +
                           [number(vals[m]) if m in vals else "" for m in cols])
        files.append(path)
    if ms:
        path = os.path.join(out_dir, "milestones.csv")
        with open(path, "w", encoding="utf-8", newline="") as f:
            w = csv.writer(f, lineterminator="\n")
            w.writerow(["milestone", "label", "class", "applicable", "status", "reason", "resolved", "date", "hour",
                        "window_from", "window_to", "value", "findings", "notes", "evidence", "untested"])
            for r in ms:
                win = r["window"] or [None, None]
                app = r["applicable"] if r["applicable"] == "pending" else int(bool(r["applicable"]))
                w.writerow([r["name"], r["label"], r["class"], app, r["status"], r.get("reason") or "",
                            r.get("resolved") or "", r["date"] or "", "" if r["hour"] is None else r["hour"],
                            win[0] or "", win[1] or "", "" if r.get("value") is None else r["value"],
                            "; ".join(r.get("findings") or []), "; ".join(r.get("notes") or []),
                            "; ".join("%s %s" % (e["label"], e["date"]) for e in r.get("evidence") or []),
                            "; ".join(r.get("untested") or [])])
        files.append(path)
    return parts, files, metrics


def report_for(conn, session):
    return game_log.import_report(conn, session)
