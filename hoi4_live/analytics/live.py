"""Live recording into the store (M3): the recorder calls ``record_snapshot`` after it writes a snapshot.

``record_snapshot(store, snapshot_doc, clock_row, run_dir=None, path=None)``

- ``store``: an open StoreConnection, a store path, or None (then ``HOI4_ANALYTICS_STORE``; unset = do nothing);
- ``snapshot_doc``: the snapshot dict as written to ``state/<date>.json``;
- ``clock_row``: ``{"unix": seconds, "date": "Y.MM.DD.HH"}`` of the read (the snapshot's own ``utc``/``date``
  when the recorder has no separate clock row).

It writes the same series the run importer (``live_run_v1``) writes from that snapshot, into the session of the
run (found by run name, game pid and start ticks from ``session.json``; created as ``incomplete`` with importer
``live_record_v1``), plus the per-line IC (``line.ic``, ``ind.ic.mil``, ``ind.ic.nav``,
``ind.ic.per_effective_factory``) when the snapshot's production lines carry ``ic_last_day`` and the list is
complete. A later full import of the run replaces this session. Timelines follow one monotone source: the calls
in order, each with its clock row's date; a drop of the clock date starts a timeline (reload). One transaction
per call; it never raises: errors come back as ``{"ok": False, "error": ...}`` so a broken store never stops
the recorder."""

import hashlib
import json
import os
import time
import zlib

from . import gamehour, registry as registry_mod, store
from .importers.live_run import MACHO_UUID_RE, body_values, extract_snapshot

IMPORTER = "live_record_v1"
STORE_ENV = "HOI4_ANALYTICS_STORE"
SNAPSHOT_SOURCE = "state/"
_REGISTRY = {}


def _registry():
    if "reg" not in _REGISTRY:
        reg = registry_mod.load()
        imap = registry_mod.importer_map(reg, "live_run_v1")
        _REGISTRY["reg"] = reg
        _REGISTRY["snap"] = {k: m for k, m in imap.items() if m["from"] == "snapshot"}
        _REGISTRY["calls"] = {k: m for k, m in imap.items() if m["from"] == "calls"}
    return _REGISTRY


def lines_body(doc):
    """The snapshot's production lines as a production-lines body (for body_values), or None when the list is
    partial or a line has no ``ic_last_day``."""
    prod = doc.get("production") if isinstance(doc.get("production"), dict) else {}
    lines = prod.get("lines")
    if not prod.get("lines_complete") or not isinstance(lines, list):
        return None
    out = []
    for ln in lines:
        if not isinstance(ln, dict) or "ic_last_day" not in ln:
            return None
        out.append({"line_kind": ln.get("kind"), "equipment_id": ln.get("equipment"),
                    "output": {"ic_last_day": ln.get("ic_last_day"), "efficiency": ln.get("efficiency")},
                    "factory_counters": {"active_factories_raw_signed": ln.get("factories")}})
    return {"lines": out}


def lines_missing_reason(doc):
    """Why this snapshot carries no per-line IC (None when it does): the series are named missing, never zero."""
    prod = doc.get("production") if isinstance(doc.get("production"), dict) else {}
    lines = prod.get("lines")
    if not isinstance(lines, list):
        return "no production lines in the snapshot"
    if not prod.get("lines_complete"):
        return "production line list partial (lines_complete false)"
    if any(not isinstance(ln, dict) or "ic_last_day" not in ln for ln in lines):
        return "a line has no ic_last_day (this build does not report it)"
    if any(ln.get("ic_last_day") is None for ln in lines):
        return "a line's ic_last_day read as null"
    return None


def ic_coverage(conn, session):
    """Per recorded game day of a session: whether the day has ind.ic.mil and ind.ic.nav (own country) and, when
    it has not, the reason the recorder wrote down. Returns {"days": {"YYYY.MM.DD": {"ic": bool, "reason": str}},
    "problems": [...]}; ``problems`` is empty only when every recorded day has its IC (a day counts as covered
    when any snapshot of it did)."""
    days = {}
    for (rep,) in conn.execute("SELECT report FROM import_log WHERE session_id=? ORDER BY id", (session,)):
        r = json.loads(rep)
        if "hour" not in r:
            continue
        day = gamehour.day_text(r["hour"])
        d = days.setdefault(day, {"ic": False, "reason": None})
        if r.get("line_ic"):
            d["ic"], d["reason"] = True, None
        elif not d["ic"]:
            d["reason"] = r.get("ic_missing") or "not recorded"
    problems = ["%s: no IC (%s)" % (k, v["reason"]) for k, v in sorted(days.items()) if not v["ic"]]
    if not days:
        problems.append("the session recorded no snapshot")
    return {"days": days, "problems": problems}


def _session(conn, run_dir, doc):
    sess_json = {}
    if run_dir:
        try:
            with open(os.path.join(run_dir, "session.json"), "r", encoding="utf-8") as f:
                sess_json = json.load(f)
        except (OSError, ValueError):
            sess_json = {}
    game = sess_json.get("game") if isinstance(sess_json.get("game"), dict) else {}
    pid = game.get("pid") if isinstance(game.get("pid"), int) else None
    try:
        ticks = float(game.get("start_ticks")) if game.get("start_ticks") is not None else None
    except (TypeError, ValueError):
        ticks = None
    run_name = os.path.basename(os.path.abspath(run_dir).rstrip(os.sep)) if run_dir else (doc.get("run") or "live")
    row = conn.execute("SELECT id FROM session WHERE run_name=? AND game_pid IS ? AND game_start_ticks IS ?",
                       (run_name, pid, ticks)).fetchone()
    if row:
        return row[0], run_name
    build_id = sess_json.get("build_id")
    platform = "macos" if isinstance(build_id, str) and MACHO_UUID_RE.match(build_id) else "unknown"
    build = store.get_or_create_build(conn, platform, None, sess_json.get("sha256"), build_id)
    camp = store.get_or_create_campaign(conn, None, doc.get("player") or "UNKNOWN")
    sid = conn.execute(
        "INSERT INTO session(campaign_id, build_id, run_name, game_pid, game_start_ticks, origin_save_sha256, "
        "status, clean, first_hour, last_hour, imported_utc, importer) VALUES(?,?,?,?,?,?,?,?,?,?,?,?)",
        (camp, build, run_name, pid, ticks, None, "incomplete", 1, None, None, time.time(), IMPORTER)).lastrowid
    return sid, run_name


def _timeline(conn, session, order_hour):
    row = conn.execute("SELECT id, first_hour, last_hour, branch_hour FROM timeline WHERE session_id=? "
                       "ORDER BY id DESC LIMIT 1", (session,)).fetchone()
    last_seen = None
    if row:
        rep = conn.execute("SELECT report FROM import_log WHERE session_id=? ORDER BY id DESC LIMIT 1",
                           (session,)).fetchone()
        last_seen = json.loads(rep[0]).get("last_clock_hour") if rep else None
    if row is None:
        return conn.execute("INSERT INTO timeline(session_id, parent_id, branch_hour, reason, first_hour, last_hour) "
                            "VALUES(?,?,?,?,?,?)", (session, None, None, "start", None, None)).lastrowid
    if last_seen is not None and order_hour is not None and order_hour < last_seen:
        return conn.execute("INSERT INTO timeline(session_id, parent_id, branch_hour, reason, first_hour, last_hour) "
                            "VALUES(?,?,?,?,?,?)", (session, row[0], order_hour, "reload", None, None)).lastrowid
    return row[0]


def _source(conn, session, kind, path, sha, size):
    row = conn.execute("SELECT id FROM source WHERE session_id=? AND path=?", (session, path)).fetchone()
    if row:
        conn.execute("UPDATE source SET sha256=?, bytes=? WHERE id=?", (sha, size, row[0]))
        return row[0]
    return conn.execute("INSERT INTO source(session_id, kind, path, sha256, bytes) VALUES(?,?,?,?,?)",
                        (session, kind, path, sha, size)).lastrowid


def record_snapshot(store_or_path, snapshot_doc, clock_row=None, run_dir=None, path=None):
    """Record one snapshot. Returns {"ok", "session", "timeline", "hour", "points"} or {"ok": False, "error"}."""
    conn, own = store_or_path, False
    try:
        if conn is None:
            conn = os.environ.get(STORE_ENV) or None
            if conn is None:
                return {"ok": False, "skipped": "no store (%s unset)" % STORE_ENV}
        if isinstance(conn, (str, bytes, os.PathLike)):
            conn, own = store.open_store(conn, role="monitor"), True
        return _record(conn, snapshot_doc, clock_row or {}, run_dir, path)
    except Exception as exc:  # the recorder must keep running whatever the store does
        return {"ok": False, "error": "%s: %s" % (type(exc).__name__, exc)}
    finally:
        if own:
            conn.close()


def _record(conn, doc, clock_row, run_dir, path):
    reg = _registry()
    h = gamehour.hour(doc["date"])
    try:
        order_hour = gamehour.hour(clock_row["date"]) if clock_row.get("date") else h
    except ValueError:
        order_hour = h
    data = json.dumps(doc, ensure_ascii=False, separators=(",", ":")).encode("utf-8")
    rel = "state/%s" % os.path.basename(path) if path else "state/%s.json" % doc["date"]
    if run_dir and path:
        try:
            inside = os.path.relpath(os.path.abspath(path), os.path.abspath(run_dir))
        except ValueError:                         # Windows: another drive is outside the run
            inside = ".."
        if not inside.startswith(".."):
            rel = inside.replace(os.sep, "/")      # never a path outside the run (no personal paths)
    player = doc.get("player") or "UNKNOWN"
    points = 0
    conn.execute("BEGIN IMMEDIATE")
    try:
        session, _run = _session(conn, run_dir, doc)
        tl = _timeline(conn, session, order_hour)
        snap_src = _source(conn, session, "snapshot", rel, hashlib.sha256(data).hexdigest(), len(data))
        prev = conn.execute("SELECT sha256, bytes FROM source WHERE session_id=? AND path=?",
                            (session, SNAPSHOT_SOURCE)).fetchone()
        set_sha = hashlib.sha256(((prev[0] if prev else "") + hashlib.sha256(data).hexdigest()).encode()).hexdigest()
        set_src = _source(conn, session, "snapshot_set", SNAPSHOT_SOURCE, set_sha, (prev[1] if prev else 0) + len(data))
        cache = {}

        def emit(mid, ent, value, q):
            e = reg["reg"][mid]
            metric = store.get_or_create_metric(conn, e, registry_mod.definition_sha256(e))
            sid = store.get_or_create_series(conn, metric, store.get_or_create_entity(conn, ent, cache), tl, set_src)
            store.put_points(conn, sid, [(h, value, q)])

        for mid, mapping in reg["snap"].items():
            q = store.Q_ESTIMATE if reg["reg"][mid]["status"] == "estimated" else 0
            vals, _nulls = extract_snapshot(doc, mapping, player)
            for ent, value in vals:
                emit(mid, ent, value, q)
                points += 1
        body = lines_body(doc)
        if body is not None:
            vals = body_values(body)
            for mid, mapping in reg["calls"].items():
                q = store.Q_ESTIMATE if reg["reg"][mid]["status"] == "estimated" else 0
                v = vals.get(mapping["derive"])
                if isinstance(v, dict):
                    for eq, val in sorted(v.items()):
                        emit(mid, "equipment:%s" % eq, val, q)
                        points += 1
                elif v is not None:
                    emit(mid, "country:%s" % player, v, q)
                    points += 1
        conn.execute("INSERT OR REPLACE INTO raw_doc(source_id, hour, encoding, data) VALUES(?,?,?,?)",
                     (snap_src, h, "zlib+json", zlib.compress(data, 6)))
        conn.execute("UPDATE timeline SET first_hour=min(coalesce(first_hour, ?), ?), "
                     "last_hour=max(coalesce(last_hour, ?), ?) WHERE id=?", (h, h, h, h, tl))
        conn.execute("UPDATE session SET first_hour=min(coalesce(first_hour, ?), ?), "
                     "last_hour=max(coalesce(last_hour, ?), ?), clean=clean AND ? WHERE id=?",
                     (h, h, h, h, 1 if doc.get("clean_run") is True and doc.get("test_marks") == 0 else 0, session))
        out = {"ok": True, "session": session, "timeline": tl, "hour": h, "points": points,
               "line_ic": body is not None, "ic_missing": lines_missing_reason(doc),
               "last_clock_hour": order_hour, "importer": IMPORTER}
        conn.execute("INSERT INTO import_log(session_id, utc, report) VALUES(?,?,?)",
                     (session, time.time(), json.dumps(out, sort_keys=True)))
        conn.execute("COMMIT")
    except BaseException:
        conn.execute("ROLLBACK")
        raise
    return out
