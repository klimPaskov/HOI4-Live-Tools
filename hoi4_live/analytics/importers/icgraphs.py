"""The IC Graphs data formats: import its daily IC output files, export the store in them (importer ``icgraphs_v1``).

IC Graphs (HOI4 IC Analyzer, originally by zVSciy, MIT licence; adopted into Live Tools) charts the daily industrial
output of every country from a text file the in-game collector writes. One record per line::

    [ws]["DLL: "]H:MM, D <Month>, YYYY <TAG> <TYPE> <units> <int>.<frac>[anything]

``TYPE`` is MIL, NAV or CIV (daily military, naval and civilian IC); several lines of one country, type and day add
up; ``units`` is read and unused; the value always has a fraction (``623.700000``). Months are English, full or
three letters; the year has four digits. Lines that do not match are counted and skipped.

This module reads such files with the same grammar, with two differences that keep data apart instead of
merging it. (1) A date that goes back (a reload) starts a new timeline; IC Graphs would add the replayed days to
the old ones. (2) Tags with digits (dynamic and released countries such as ``D01``) are accepted; IC Graphs rejects
them. Every country's output is omniscient data: it is stored in the omni partition (metrics ``icg.ic.mil``,
``icg.ic.nav``, ``icg.ic.civ``, entity ``country:TAG``, one point per game day at hour 1).

The exporters write the store back in the formats IC Graphs reads: the output text file, and its CSV export
(``date,series,metric,daily,cumulative``, six decimals without trailing zeros). Only the collector's output file
and the CSV are covered; the ``.hoi4game`` library export (zstd) and the collector libraries themselves are not
read or written (the libraries are never loaded).
"""

import hashlib
import json
import os
import re
import time

from .. import gamehour, registry as registry_mod, store
from ..store import VisibilityError

IMPORTER = "icgraphs_v1"
MONTHS = ("january", "february", "march", "april", "may", "june", "july", "august", "september", "october",
          "november", "december")
ABBR = tuple(m[:3].capitalize() for m in MONTHS)
LINE = re.compile(r"^\s*(?:DLL: \s*)?(\d+):(\d+),\s+(\d+)\s+([A-Za-z]+),\s+(\d+)\s+([A-Z0-9]{1,8})\s+([A-Z]+)\s+"
                  r"(\d+)\s+(\d+)\.(\d+)")
TYPES = {"MIL": "icg.ic.mil", "NAV": "icg.ic.nav", "CIV": "icg.ic.civ"}
METRICS = {
    mid: {"id": mid, "version": 1, "unit": "IC/day", "kind": "flow", "visibility": "OMNI", "entity": "country",
          "definition": "daily %s IC of each country, as the IC Graphs collector logs it (%s lines; several lines of "
                        "one country and day add up)" % (label, t)}
    for t, mid, label in (("MIL", "icg.ic.mil", "military"), ("NAV", "icg.ic.nav", "naval"),
                          ("CIV", "icg.ic.civ", "civilian"))}
RELOAD_DAYS = 1     # a date more than this many days before the latest one starts a timeline


def _month(name):
    n = name.lower()
    if len(n) < 3:
        return None
    for i, full in enumerate(MONTHS):
        if full == n or full[:3] == n:
            return i + 1
    return None


def parse_line(text):
    """One output line -> {"day": game hour of the day, "tag", "type", "value", "strict"} or None.

    ``strict`` is False when IC Graphs itself would reject the line (a tag with digits)."""
    m = LINE.match(text)
    if not m:
        return None
    mo = _month(m.group(4))
    if mo is None or len(m.group(5)) != 4:
        return None
    try:
        day = gamehour.hour("%d.%d.%d.1" % (int(m.group(5)), mo, int(m.group(3))))
    except ValueError:
        return None
    return {"day": day, "tag": m.group(6), "type": m.group(7), "value": float("%s.%s" % (m.group(9), m.group(10))),
            "strict": m.group(6).isalpha()}


def import_output(conn, path, run_name=None, label=None):
    """Import one collector output file into an omni-partition connection. One transaction; a re-import of the same
    run name replaces the earlier session."""
    t0 = time.time()
    if getattr(conn, "partition", "library") != "omni":
        raise VisibilityError("every country's output is OMNI data: open the omni partition (store.open_omni)")
    with open(path, "rb") as f:
        data = f.read()
    text = data.decode("utf-8", errors="replace")
    run_name = run_name or os.path.splitext(os.path.basename(path))[0]
    rep = {"importer": IMPORTER, "run_name": run_name, "lines": 0, "valid": 0, "errors": 0, "error_lines": [],
           "other_types": {}, "digit_tags": [], "timelines": 0, "reloads": [], "points": 0, "series": 0}
    cells = []            # (timeline index, day, tag, type) -> value, in file order
    tl, latest, first_line = 0, None, []
    sums = [{}]
    digit = set()
    for ln, raw in enumerate(text.splitlines(), 1):
        if not raw.strip():
            continue
        rep["lines"] += 1
        r = parse_line(raw)
        if r is None:
            rep["errors"] += 1
            if len(rep["error_lines"]) < 20:
                rep["error_lines"].append(ln)
            continue
        rep["valid"] += 1
        if latest is not None and r["day"] < latest - 24 * RELOAD_DAYS:
            tl += 1
            sums.append({})
            rep["reloads"].append(gamehour.text(r["day"]))
            latest = r["day"]
        latest = r["day"] if latest is None else max(latest, r["day"])
        if not r["strict"]:
            digit.add(r["tag"])
        if r["type"] not in TYPES:
            rep["other_types"][r["type"]] = rep["other_types"].get(r["type"], 0) + 1
            continue
        key = (r["day"], r["tag"], r["type"])
        sums[tl][key] = sums[tl].get(key, 0.0) + r["value"]
    rep["digit_tags"] = sorted(digit)
    rep["timelines"] = len(sums)
    days = [d for s in sums for (d, _t, _y) in s]
    conn.execute("BEGIN IMMEDIATE")
    try:
        old = conn.execute("SELECT id FROM session WHERE run_name=? AND importer=?", (run_name, IMPORTER)).fetchone()
        if old:
            store.delete_session(conn, old[0])
            rep["replaced_session"] = True
        camp = store.get_or_create_campaign(conn, "icgraphs:%s" % run_name, "OBSERVER", mode="observer", label=label)
        sess = conn.execute(
            "INSERT INTO session(campaign_id, build_id, run_name, game_pid, game_start_ticks, origin_save_sha256, "
            "status, clean, first_hour, last_hour, imported_utc, importer) VALUES(?,?,?,?,?,?,?,?,?,?,?,?)",
            (camp, None, run_name, None, None, None, "incomplete", 0, min(days) if days else None,
             max(days) if days else None, time.time(), IMPORTER)).lastrowid
        src = conn.execute("INSERT INTO source(session_id, kind, path, sha256, bytes) VALUES(?,?,?,?,?)",
                           (sess, "icgraphs_output", os.path.basename(path), hashlib.sha256(data).hexdigest(),
                            len(data))).lastrowid
        mids = {mid: store.get_or_create_metric(conn, e, registry_mod.definition_sha256(e)) for mid, e in
                METRICS.items()}
        ents, series, parent = {}, {}, None
        for k, cell in enumerate(sums):
            ds = [d for (d, _t, _y) in cell]
            tid = conn.execute(
                "INSERT INTO timeline(session_id, parent_id, branch_hour, reason, first_hour, last_hour) "
                "VALUES(?,?,?,?,?,?)", (sess, parent, min(ds) if parent and ds else None,
                                        "start" if parent is None else "reload", min(ds) if ds else None,
                                        max(ds) if ds else None)).lastrowid
            parent = tid
            rows = {}
            for (d, tag, typ), v in cell.items():
                rows.setdefault((TYPES[typ], "country:%s" % tag), []).append((d, v, 0))
            for (mid, ent), pts in rows.items():
                sid = store.get_or_create_series(conn, mids[mid], store.get_or_create_entity(conn, ent, ents), tid, src)
                series[(mid, ent, k)] = sid
                store.put_points(conn, sid, pts)
                rep["points"] += len(pts)
        rep["series"] = len(series)
        rep["session_id"] = sess
        rep["seconds"] = round(time.time() - t0, 3)
        conn.execute("INSERT INTO import_log(session_id, utc, report) VALUES(?,?,?)",
                     (sess, time.time(), json.dumps(rep, sort_keys=True)))
        conn.execute("COMMIT")
    except BaseException:
        conn.execute("ROLLBACK")
        raise
    return rep


# ---------------------------------------------------------------- export

DEFAULT_SOURCES = {"MIL": ("icg.ic.mil", "ind.ic.mil"), "NAV": ("icg.ic.nav", "ind.ic.nav"), "CIV": ("icg.ic.civ",)}


def daily_points(conn, session, typ, timeline=None):
    """{tag: {day hour: value}} of one type in a session (the first metric of DEFAULT_SOURCES that has data; the
    last timeline wins where timelines overlap unless ``timeline`` names one)."""
    for mid in DEFAULT_SOURCES[typ]:
        sql = ("SELECT e.key, p.hour, p.value, t.id FROM point p JOIN series s ON p.series_id=s.id JOIN metric m ON "
               "s.metric_id=m.id JOIN entity e ON s.entity_id=e.id JOIN timeline t ON s.timeline_id=t.id "
               "WHERE m.key=? AND t.session_id=? AND e.key LIKE 'country:%'")
        args = [mid, session]
        if timeline is not None:
            sql += " AND t.id=?"
            args.append(timeline)
        rows = conn.execute(sql + " ORDER BY t.id, p.hour", args).fetchall()
        if rows:
            out = {}
            for ent, h, v, _t in rows:
                out.setdefault(ent.split(":", 1)[1], {})[_day_hour(h)] = v
            return out, mid
    return {}, None


def _day_hour(h):
    """The game hour of the first hour of h's day."""
    t = gamehour.text(h)
    return gamehour.hour(t.rsplit(".", 1)[0] + ".1")


def _ymd(h):
    y, mo, d = (int(x) for x in gamehour.text(h).split(".")[:3])
    return y, mo, d


def number(v):
    """Six decimals without trailing zeros (IC Graphs' CSV number format)."""
    t = "%.6f" % v
    t = t.rstrip("0").rstrip(".") if "." in t else t
    return "0" if t in ("-0", "") else t


def export_output(conn, out_path, session, timeline=None, strict=True):
    """Write a collector output file IC Graphs reads. strict: skip what IC Graphs would reject (tags with digits,
    years not of four digits) and count it."""
    rep = {"lines": 0, "skipped_tags": [], "skipped_years": 0, "sources": {}}
    lines = []
    skipped = set()
    for typ in ("MIL", "NAV", "CIV"):
        pts, mid = daily_points(conn, session, typ, timeline)
        if mid:
            rep["sources"][typ] = mid
        for tag, days in pts.items():
            if strict and not tag.isalpha():
                skipped.add(tag)
                continue
            for h, v in days.items():
                y, mo, d = _ymd(h)
                if strict and not 1000 <= y <= 9999:
                    rep["skipped_years"] += 1
                    continue
                lines.append((h, tag, typ, " 1:00, %d %s, %04d %s %s 1 %.6f" % (d, ABBR[mo - 1], y, tag, typ, v)))
    lines.sort(key=lambda x: (x[0], x[1], x[2]))
    with open(out_path, "w", encoding="utf-8", newline="\n") as f:
        for _h, _t, _y, text in lines:
            f.write(text + "\n")
    rep["lines"] = len(lines)
    rep["skipped_tags"] = sorted(skipped)
    return rep


def export_csv(conn, out_path, session, types=("MIL", "NAV", "CIV"), tags=None, timeline=None):
    """IC Graphs' CSV export: ``date,series,metric,daily,cumulative`` per country, one row per day present
    (cumulative = running sum over the days present; a missing day is no row, never a zero)."""
    rows = 0
    with open(out_path, "w", encoding="utf-8", newline="\n") as f:
        f.write("date,series,metric,daily,cumulative\n")
        for typ in types:
            pts, _mid = daily_points(conn, session, typ, timeline)
            for tag in sorted(pts):
                if tags and tag not in tags:
                    continue
                total = 0.0
                for h in sorted(pts[tag]):
                    total += pts[tag][h]
                    y, mo, d = _ymd(h)
                    f.write("%04d-%02d-%02d,%s,%s,%s,%s\n" % (y, mo, d, tag, typ, number(pts[tag][h]), number(total)))
                    rows += 1
    return {"rows": rows}
