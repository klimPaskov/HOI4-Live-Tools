"""The IC Graphs views in the offline report: every country's daily IC (``icg.ic.*``, omni partition).

Views (after IC Graphs, originally by zVSciy, MIT): nations (daily output smoothed over days and the running total,
largest producers), factions (Axis / Allies / other as in IC Graphs, summed, and their share of the world) and the
rankings on the last day. Unlike IC Graphs, a day without a sample is a gap, never a zero, and smoothing averages
the days present in its window."""

import html

from .importers import icgraphs

AXIS = ("GER", "ITA", "JAP", "ROM", "HUN", "SPR", "BUL", "YUG", "FIN", "MAN", "SIA")
ALLIES = ("SOV", "USA", "ENG", "FRA", "CAN", "UAC", "AST", "RAJ", "SAF", "MON", "NZL", "BRA", "MEX")
TOP = 8
SMOOTH_DAYS = 7
LABEL = {"MIL": "military", "NAV": "naval", "CIV": "civilian"}


def _esc(s):
    return html.escape("" if s is None else str(s))


def smooth(points, days=SMOOTH_DAYS):
    """[(hour, v)] sorted -> mean of the samples in the trailing ``days`` calendar days of each sample."""
    out, j = [], 0
    for i, (h, _v) in enumerate(points):
        while points[j][0] <= h - days * 24:
            j += 1
        win = [v for _h, v in points[j:i + 1]]
        out.append((h, sum(win) / len(win)))
    return out


def running(points):
    total, out = 0.0, []
    for h, v in points:
        total += v
        out.append((h, total))
    return out


def groups(tags):
    """{group: [tags]} with every tag in Axis, Allies or other."""
    g = {"Axis": [], "Allies": [], "Other": []}
    for t in tags:
        g["Axis" if t in AXIS else "Allies" if t in ALLIES else "Other"].append(t)
    return g


def group_sums(per_tag, members):
    acc = {}
    for t in members:
        for h, v in per_tag.get(t, {}).items():
            acc[h] = acc.get(h, 0.0) + v
    return sorted(acc.items())


def shares(series):
    """[(label, [(h, v)])] -> the same as % of the sum of all labels on each day present in every series."""
    common = set.intersection(*[set(h for h, _v in pts) for _l, pts in series]) if series else set()
    maps = [(l, dict(pts)) for l, pts in series]
    out = []
    for l, m in maps:
        pts = []
        for h in sorted(common):
            tot = sum(mm[h] for _l, mm in maps)
            if tot > 0:
                pts.append((h, 100.0 * m[h] / tot))
        out.append((l, pts))
    return out


def rankings(per_tag, window=SMOOTH_DAYS):
    """[(tag, last-window mean, share %, total)] on the last day of the data, largest first."""
    last = max((h for d in per_tag.values() for h in d), default=None)
    if last is None:
        return []
    rows = []
    for t, d in per_tag.items():
        win = [v for h, v in d.items() if last - window * 24 < h <= last]
        if win:
            rows.append([t, sum(win) / len(win), 0.0, sum(d.values())])
    world = sum(r[1] for r in rows)
    for r in rows:
        r[2] = 100.0 * r[1] / world if world > 0 else 0.0
    rows = [r for r in rows if r[1] > 0]
    return sorted(rows, key=lambda r: -r[1])


def section(conn, session, svg_chart, legend_colors, first, last):
    """HTML parts for the IC Graphs views, or [] when the session has no country output."""
    parts = []
    for typ in ("MIL", "NAV", "CIV"):
        per_tag, mid = icgraphs.daily_points(conn, session, typ)
        if not per_tag or not (mid or "").startswith("icg."):
            continue
        name = LABEL[typ]
        tops = sorted(per_tag, key=lambda t: -sum(per_tag[t].values()))[:TOP]
        nations = [(t, sorted(per_tag[t].items())) for t in tops]
        fac = [(g, group_sums(per_tag, m)) for g, m in groups(per_tag).items() if m]
        legend = "".join("<span><i class='sw' style='background:%s'></i>%s</span>"
                         % (legend_colors[i % len(legend_colors)], _esc(l)) for i, (l, _p) in enumerate(nations))
        flegend = "".join("<span><i class='sw' style='background:%s'></i>%s</span>"
                          % (legend_colors[i % len(legend_colors)], _esc(l)) for i, (l, _p) in enumerate(fac))
        if not parts:
            parts.append("<h2 id='icgraphs'>IC by country (IC Graphs views)</h2><p class='muted'>Every country's daily "
                         "output from the IC Graphs collector format: omniscient data. Smoothing averages the days "
                         "present in a %d-day window; a missing day is a gap. Factions as in IC Graphs (static "
                         "lists; after IC Graphs by zVSciy, MIT).</p>" % SMOOTH_DAYS)
        parts.append("<h3>%s IC</h3><div class='grid'>" % name)
        parts.append("<div class='card'><h3>nations: daily %s IC (%d-day mean, top %d of %d)</h3><div>%s</div>%s</div>"
                     % (name, SMOOTH_DAYS, len(tops), len(per_tag), legend,
                        svg_chart([(t, smooth(p)) for t, p in nations], first, last, "IC/day", name)))
        parts.append("<div class='card'><h3>nations: running total</h3><div>%s</div>%s</div>"
                     % (legend, svg_chart([(t, running(p)) for t, p in nations], first, last, "IC", name)))
        parts.append("<div class='card'><h3>factions: daily %s IC (%d-day mean)</h3><div>%s</div>%s</div>"
                     % (name, SMOOTH_DAYS, flegend,
                        svg_chart([(g, smooth(p)) for g, p in fac], first, last, "IC/day", name)))
        parts.append("<div class='card'><h3>factions: share of the world</h3><div>%s</div>%s</div>"
                     % (flegend, svg_chart(shares(fac), first, last, "%", name)))
        rows = rankings(per_tag)
        parts.append("<div class='card'><h3>rankings on the last day (%d-day mean)</h3><table><tr><th>#</th>"
                     "<th>country</th><th>IC/day</th><th>share</th><th>total</th></tr>%s</table></div></div>"
                     % (SMOOTH_DAYS, "".join("<tr><td>%d</td><td>%s</td><td>%.1f</td><td>%.1f%%</td><td>%.0f</td></tr>"
                                             % (i + 1, _esc(t), v, s, tot)
                                             for i, (t, v, s, tot) in enumerate(rows[:20]))))
    return parts
