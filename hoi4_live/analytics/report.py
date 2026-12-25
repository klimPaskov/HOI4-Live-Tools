"""Offline campaign report (M6): one self-contained HTML file with inline SVG charts, plus the CSV export.

No network, no CDN, no script: standard library only. Charts show the session's own-country series (and the
world-tension and per-resource / per-equipment groups); a missing sample is a break in the line, never a zero.
Each point carries its exact date and value as an SVG <title>, and every chart has a table of its values.
Anomaly flags (anomalies.scan) are marked on the charts and listed with their evidence."""

import html
import json
import os

from . import anomalies, gamehour, registry as registry_mod, report_icg, report_mod
from .export import export_csv, number

W, H = 640, 190
ML, MR, MT, MB = 64, 16, 14, 30
PALETTE = ("#2563eb", "#d97706", "#059669", "#db2777", "#7c3aed", "#0891b2", "#65a30d", "#dc2626")
GROUPS = (("res.balance", "resource:", 8), ("line.ic", "equipment:", 8), ("war.casualties_own", "country:", 8))
CSS = """
:root{--bg:#fff;--fg:#1f2937;--muted:#6b7280;--grid:#e5e7eb;--card:#f9fafb;--flag:#dc2626}
@media (prefers-color-scheme:dark){:root{--bg:#111827;--fg:#e5e7eb;--muted:#9ca3af;--grid:#374151;--card:#1f2937}}
body{background:var(--bg);color:var(--fg);font:14px/1.45 -apple-system,Segoe UI,Helvetica,Arial,sans-serif;
margin:0 auto;max-width:1400px;padding:24px}
h1{font-size:22px;margin:0 0 4px} h2{font-size:17px;margin:28px 0 8px;border-bottom:1px solid var(--grid)}
h3{font-size:14px;margin:0 0 2px} .muted{color:var(--muted)}
.grid{display:grid;grid-template-columns:repeat(auto-fill,minmax(640px,1fr));gap:14px}
.card{background:var(--card);border:1px solid var(--grid);border-radius:6px;padding:10px 12px}
svg{display:block;max-width:100%;height:auto} svg text{fill:var(--muted);font-size:11px}
.axis{stroke:var(--grid)} .flag{fill:none;stroke:var(--flag);stroke-width:2}
table{border-collapse:collapse;font-size:12px} td,th{padding:2px 8px;border-bottom:1px solid var(--grid);text-align:right}
th:first-child,td:first-child{text-align:left} details{margin-top:4px} summary{cursor:pointer;color:var(--muted)}
.legend span{display:inline-block;margin-right:12px;font-size:12px} .sw{display:inline-block;width:10px;height:10px;
border-radius:2px;margin-right:4px;vertical-align:-1px}
"""


def _esc(s):
    return html.escape("" if s is None else str(s))


def _fmt(v):
    if v is None:
        return ""
    a = abs(v)
    if a >= 1e6:
        return "%.3gM" % (v / 1e6)
    if a >= 1e4:
        return "%.3gk" % (v / 1e3)
    return number(round(v, 3))


def _segments(points):
    """Split at gaps longer than 3x the median interval: a missing stretch is drawn as a break."""
    if len(points) < 3:
        return [points]
    gaps = sorted(b[0] - a[0] for a, b in zip(points, points[1:]))
    med = gaps[len(gaps) // 2] or 1
    segs, cur = [], [points[0]]
    for a, b in zip(points, points[1:]):
        if b[0] - a[0] > 3 * med and b[0] - a[0] >= 72:
            segs.append(cur)
            cur = []
        cur.append(b)
    segs.append(cur)
    return segs


def svg_chart(series, x0, x1, unit, title, flags=()):
    """series: [(label, [(hour, value)])]; flags: hours to ring. Returns an <svg> string."""
    vals = [v for _l, pts in series for _h, v in pts]
    if not vals:
        return "<p class='muted'>no samples</p>"
    dlo, dhi = min(vals), max(vals)
    lo, hi = (dlo - 1, dhi + 1) if dlo == dhi else (dlo, dhi)
    pad = (hi - lo) * 0.06
    lo, hi = lo - pad, hi + pad
    if x1 <= x0:
        x1 = x0 + 24
    pw, ph = W - ML - MR, H - MT - MB

    def X(h):
        return ML + (h - x0) * pw / float(x1 - x0)

    def Y(v):
        return MT + (hi - v) * ph / float(hi - lo)

    out = ["<svg viewBox='0 0 %d %d' role='img'><title>%s</title>" % (W, H, _esc(title))]
    for v in sorted({dlo, (dlo + dhi) / 2.0, dhi}):     # gridlines at the data's own min, middle and max
        y = Y(v)
        out.append("<line class='axis' x1='%d' x2='%d' y1='%.1f' y2='%.1f'/>" % (ML, W - MR, y, y))
        out.append("<text x='%d' y='%.1f' text-anchor='end'>%s</text>" % (ML - 6, y + 4, _esc(_fmt(v))))
    y0, _m0, _d0, _h0 = gamehour.parts(x0)
    y1 = gamehour.parts(x1)[0]
    ticks = [(gamehour.hour("%d.01.01.01" % y), str(y)) for y in range(y0 + 1, y1 + 1)]
    ticks = [(x0, gamehour.text(x0)[:10])] + ticks + [(x1, gamehour.text(x1)[:10])]
    for i, (h, label) in enumerate(ticks):
        anchor = "start" if i == 0 else "end" if i == len(ticks) - 1 else "middle"
        out.append("<line class='axis' x1='%.1f' x2='%.1f' y1='%d' y2='%d'/>" % (X(h), X(h), MT, H - MB))
        out.append("<text x='%.1f' y='%d' text-anchor='%s'>%s</text>" % (X(h), H - MB + 16, anchor, _esc(label)))
    for i, (label, pts) in enumerate(series):
        color = PALETTE[i % len(PALETTE)]
        for seg in _segments(pts):
            if len(seg) > 1:
                d = " ".join("%.1f,%.1f" % (X(h), Y(v)) for h, v in seg)
                out.append("<polyline fill='none' stroke='%s' stroke-width='1.6' points='%s'/>" % (color, d))
        for h, v in pts:
            out.append("<circle cx='%.1f' cy='%.1f' r='%s' fill='%s'><title>%s %s: %s %s</title></circle>"
                       % (X(h), Y(v), "2" if len(pts) < 150 else "1.2", color, _esc(label), gamehour.text(h),
                          _esc(number(v)), _esc(unit)))
    by_hour = {h: v for _l, pts in series[:1] for h, v in pts}
    for h in flags:
        if h in by_hour:
            out.append("<circle class='flag' cx='%.1f' cy='%.1f' r='5'/>" % (X(h), Y(by_hour[h])))
    out.append("</svg>")
    return "".join(out)


def _values_table(series, unit):
    hours = sorted({h for _l, pts in series for h, _v in pts})
    cols = [dict(pts) for _l, pts in series]
    head = "<tr><th>date</th>" + "".join("<th>%s</th>" % _esc(l) for l, _p in series) + "</tr>"
    rows = ["<tr><td>%s</td>%s</tr>" % (gamehour.text(h), "".join(
        "<td>%s</td>" % (_esc(number(c[h])) if h in c else "") for c in cols)) for h in hours]
    return ("<details><summary>%d values (%s)</summary><table>%s%s</table></details>"
            % (len(hours), _esc(unit), head, "".join(rows)))


def _points(conn, metric, entity, session):
    return conn.execute(
        "SELECT p.hour, p.value FROM point p JOIN series s ON p.series_id=s.id JOIN metric m ON s.metric_id=m.id "
        "JOIN entity e ON s.entity_id=e.id JOIN timeline t ON s.timeline_id=t.id "
        "WHERE m.key=? AND e.key=? AND t.session_id=? ORDER BY p.hour", (metric, entity, session)).fetchall()


def build(conn, out_dir, session=None, registry=None, top_flags=40):
    """Write <out_dir>/report.html and <out_dir>/series.csv for one session (default: the latest)."""
    reg = registry if registry is not None else registry_mod.load()
    if session is None:
        session = conn.execute("SELECT max(id) FROM session").fetchone()[0]
        if session is None:
            raise KeyError("the store has no session")
    s = conn.execute(
        "SELECT s.run_name, s.status, s.clean, s.first_hour, s.last_hour, s.importer, c.player_tag, c.mode, "
        "c.difficulty, c.ai, c.start_date, c.playthrough_id, b.platform, b.build_id, b.exe_sha256, c.goal "
        "FROM session s JOIN campaign c ON s.campaign_id=c.id LEFT JOIN build b ON s.build_id=b.id WHERE s.id=?",
        (session,)).fetchone()
    if not s:
        raise KeyError("session %s not found" % session)
    (run, status, clean, first, last, importer, tag, mode, diff, ai, start, ptid, platform, build_id, exe_sha,
     goal) = s
    os.makedirs(out_dir, exist_ok=True)
    player = "country:%s" % tag
    have = conn.execute(
        "SELECT DISTINCT m.key, e.key FROM series s JOIN metric m ON s.metric_id=m.id JOIN entity e ON "
        "s.entity_id=e.id JOIN timeline t ON s.timeline_id=t.id WHERE t.session_id=?", (session,)).fetchall()
    gl = report_mod.report_for(conn, session)
    scalar = sorted({m for m, e in have if e in (player, "world") and not m.startswith("mod.")},
                    key=lambda m: (reg.get(m, {}).get("domain", "~"), m))
    # flags of the charted own-country and world series (per-division/entity flags: anomalies.scan directly);
    # each carries its likely ordinary cause: the main list holds the unexplained ones, the rest are folded
    scans = [anomalies.scan(conn, session=session, top=anomalies.MAX_TOP, entity_prefix=pre)
             for pre in (player, "world")]
    every = sorted([it for sc in scans for it in sc["items"]], key=lambda it: -it["score"])
    counts, causes = {}, {}
    for sc in scans:
        for k, v in sc["counts"].items():
            counts[k] = counts.get(k, 0) + v
        for k, v in sc["causes"].items():
            causes[k] = causes.get(k, 0) + v
    flags = {"items": [it for it in every if it["cause"]["class"] == "unexplained"][:top_flags],
             "explained": [it for it in every if it["cause"]["class"] != "unexplained"],
             "counts": counts, "causes": causes, "series_scanned": sum(sc["series_scanned"] for sc in scans),
             "truncated": any(sc["truncated"] for sc in scans)}
    flag_hours = {}
    for it in flags["items"]:
        flag_hours.setdefault((it["metric"], it["entity"]), []).extend(it["evidence"]["hours"])

    parts = ["<!DOCTYPE html><html lang='en'><head><meta charset='utf-8'>",
             "<meta name='viewport' content='width=device-width,initial-scale=1'>",
             "<title>Campaign report: %s %s</title><style>%s</style></head><body>" % (_esc(tag), _esc(run), CSS),
             "<h1>%s campaign report: %s</h1>" % (_esc(tag), _esc(run)),
             "<p class='muted'>%s to %s &middot; %s &middot; session %s, %s, %s%s</p>"
             % (gamehour.text(first) if first else "?", gamehour.text(last) if last else "?",
                _esc(", ".join(x for x in (mode, diff, ("AI %s" % ai) if ai else None) if x)), session,
                _esc(status), "clean" if clean else "NOT clean evidence",
                (" &middot; build %s %s" % (_esc(platform), _esc(build_id))) if platform else ""),
             "<p class='muted'>Offline report from the analytics store (%s). %s A gap in a line is a missing "
             "sample, never a zero. Hover a point for its exact value; open a chart's values for the table. Red "
             "rings mark anomaly flags.</p>"
             % (_esc(importer), "Observer/test data from the omniscient partition: never shown to a player."
                if getattr(conn, "partition", "library") == "omni" else
                "Own-country data as the player's UI shows it (visibility OWN/SEEN/OPS); no omniscient data.")]
    if goal:
        parts.append("<details><summary>goal</summary><p>%s</p></details>" % _esc(goal))
    mod_files = []
    if gl:
        mod_parts, mod_files, _mod_metrics = report_mod.section(conn, session, gl, out_dir, svg_chart,
                                                                 _values_table, PALETTE)
        parts += mod_parts
    if getattr(conn, "partition", "library") == "omni":
        parts += report_icg.section(conn, session, svg_chart, PALETTE, first, last)
    charted = []
    current = None
    for m in scalar:
        e = reg.get(m, {})
        dom = e.get("domain", "other")
        if dom != current:
            if current is not None:
                parts.append("</div>")
            parts.append("<h2 id='%s'>%s</h2><div class='grid'>" % (_esc(dom), _esc(dom)))
            current = dom
        ent = "world" if (m, "world") in have and (m, player) not in have else player
        pts = _points(conn, m, ent, session)
        unit = e.get("unit", "")
        title = "%s (%s, %s, %s)" % (m, unit, e.get("kind", "?"), e.get("visibility", "?"))
        parts.append("<div class='card'><h3>%s</h3><div class='muted'>%s</div>%s%s</div>"
                     % (_esc(title), _esc(e.get("definition", "")),
                        svg_chart([(m, pts)], first, last, unit, title, flag_hours.get((m, ent), ())),
                        _values_table([(m, pts)], unit)))
        charted.append(m)
    if current is not None:
        parts.append("</div>")
    group_parts = []
    for metric, prefix, limit in GROUPS:
        ents = sorted({e for m, e in have if m == metric and e.startswith(prefix)})
        series = [(e.split(":", 1)[1], _points(conn, metric, e, session)) for e in ents]
        series.sort(key=lambda x: -max([abs(v) for _h, v in x[1]] or [0]))
        series = series[:limit]
        if not series:
            continue
        e = reg.get(metric, {})
        title = "%s by %s (top %d of %d)" % (metric, prefix.rstrip(":"), len(series), len(ents))
        legend = "".join("<span><i class='sw' style='background:%s'></i>%s</span>" % (PALETTE[i % 8], _esc(l))
                         for i, (l, _p) in enumerate(series))
        group_parts.append("<div class='card'><h3>%s</h3><div class='legend'>%s</div>%s%s</div>"
                           % (_esc(title), legend, svg_chart(series, first, last, e.get("unit", ""), title),
                              _values_table(series, e.get("unit", ""))))
    if group_parts:
        parts += ["<h2 id='groups'>groups</h2><div class='grid'>"] + group_parts + ["</div>"]
    total = sum(flags["counts"].values())
    parts.append("<h2 id='flags'>anomaly flags</h2><p class='muted'>%d series scanned; %d flags (%s); %d "
                 "unexplained, %d with a likely ordinary cause the store shows (%s)%s. Red rings mark the "
                 "unexplained ones.</p>"
                 % (flags["series_scanned"], total, ", ".join("%s %d" % kv for kv in sorted(flags["counts"].items()))
                    or "none", flags["causes"].get("unexplained", 0), total - flags["causes"].get("unexplained", 0),
                    ", ".join("%s %d" % kv for kv in sorted(flags["causes"].items()) if kv[0] != "unexplained")
                    or "none", "; only the strongest %d of each partition were classified" % anomalies.MAX_TOP
                    if flags["truncated"] else ""))

    def flag_rows(items, with_cause):
        out = ["<table><tr><th>flag</th><th>metric</th><th>entity</th><th>dates</th><th>score</th><th>detail</th>"
               + ("<th>cause</th><th>cause evidence</th>" if with_cause else "") + "<th>evidence</th></tr>"]
        for it in items:
            ev = it["evidence"]
            docs = ", ".join(d["path"] for d in ev.get("raw_docs", [])) or (ev["source"] or {}).get("path", "")
            cause = ""
            if with_cause:
                ce = it["cause"]["evidence"]
                bits = ["%s %s" % (e.get("kind"), e.get("summary", "")[:60]) for e in ce.get("events", [])]
                if ce.get("other_lines_changed"):
                    bits.insert(0, "lines: " + ", ".join(ce["other_lines_changed"]))
                if ce.get("interval_days"):
                    bits.append("interval %s d, median %s d" % (ce["interval_days"], ce["median_interval_days"]))
                cause = "<td>%s</td><td>%s</td>" % (_esc(it["cause"]["class"]), _esc("; ".join(bits)))
            out.append("<tr><td>%s</td><td>%s</td><td>%s</td><td>%s</td><td>%s</td><td>%s</td>%s<td>%s</td></tr>"
                       % (_esc(it["flag"]), _esc(it["metric"]), _esc(it["entity"]), _esc(" .. ".join(ev["dates"])),
                          _esc(it["score"]), _esc(json.dumps(it["detail"])), cause, _esc(docs)))
        out.append("</table>")
        return out

    if flags["items"]:
        parts += flag_rows(flags["items"], False)
    if flags["explained"]:
        parts.append("<details><summary>%d flags with a likely ordinary cause</summary>" % len(flags["explained"]))
        parts += flag_rows(flags["explained"], True)
        parts.append("</details>")
    ev_rows = conn.execute("SELECT ev.kind, count(*) FROM event ev JOIN source so ON ev.source_id=so.id "
                           "WHERE so.session_id=? GROUP BY ev.kind ORDER BY count(*) DESC", (session,)).fetchall()
    parts.append("<h2>events</h2><table><tr><th>kind</th><th>count</th></tr>%s</table>"
                 % "".join("<tr><td>%s</td><td>%d</td></tr>" % (_esc(k), n) for k, n in ev_rows))
    srcs = conn.execute("SELECT kind, count(*), sum(bytes) FROM source WHERE session_id=? GROUP BY kind",
                        (session,)).fetchall()
    parts.append("<h2>provenance</h2><table><tr><th>source kind</th><th>files</th><th>bytes</th></tr>%s</table>"
                 % "".join("<tr><td>%s</td><td>%d</td><td>%d</td></tr>" % (_esc(k), n, b or 0) for k, n, b in srcs))
    parts.append("<p class='muted'>campaign %s &middot; executable sha256 %s &middot; series.csv beside this file "
                 "holds every charted own-country value (long format).</p></body></html>"
                 % (_esc(ptid), _esc(exe_sha)))
    html_path = os.path.join(out_dir, "report.html")
    with open(html_path, "w", encoding="utf-8") as f:
        f.write("".join(parts))
    csv_path = os.path.join(out_dir, "series.csv")
    csv_out = export_csv(conn, csv_path, charted, entity_keys=[player, "world"], session=session)
    return {"html": html_path, "csv": csv_path, "charts": len(charted) + len(GROUPS), "csv_rows": csv_out["rows"],
            "flags": flags["counts"], "flag_causes": flags["causes"], "html_bytes": os.path.getsize(html_path), "mod_files": mod_files}
