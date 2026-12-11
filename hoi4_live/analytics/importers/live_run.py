"""Import a recorded Live Tools run directory into the store (INCREMENT-1 section 5).

Reads ``session.json``, ``run_spec.json``, ``closed.json``, ``state/*.json`` snapshots, ``clock.jsonl``,
``calls.jsonl`` (complete ``hoi4_production_lines`` bodies only) and the event logs. The run directory is only
read. No absolute path and no ``exe`` field is stored.
"""

import bisect
import glob
import hashlib
import json
import math
import os
import re
import time
import zlib

from .. import gamehour, registry as registry_mod, store, war_value
from . import saves

IMPORTER = "live_run_v1"
TAG_RE = re.compile(r"^[A-Z][A-Z0-9]{2}$")
UUID_RE = re.compile(r"^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$")
MACHO_UUID_RE = UUID_RE
JOIN_MAX_S = 5.0
JOIN_NOTE_S = 1.0
PL_TOOL = "hoi4_production_lines"
SNAPSHOT_SOURCE = "state/"

# file, event kind builder, hour builder, utc builder
EVENT_LOGS = (
    ("decisions.jsonl", "decisions"),
    ("game-actions.jsonl", "game_actions"),
    ("issues.jsonl", "issues"),
    ("escalations.jsonl", "escalations"),
    ("issue_outcomes.jsonl", "issue_outcomes"),
    ("war_value.jsonl", "war_value"),
    ("planner/journal.jsonl", "planner"),   # the planner's and strategist's updates: triggers, models, summaries
    ("stage/journal.jsonl", "stage"),       # the stage writer: proposed, refused, handed in, applied
)


class ImportError_(RuntimeError):
    pass


# ---------------------------------------------------------------- small helpers

def _num(v):
    if isinstance(v, bool) or not isinstance(v, (int, float)):
        return None
    v = float(v)
    if math.isnan(v) or math.isinf(v):
        return None
    return v


def _get(doc, path):
    cur = doc
    for part in path.split("."):
        if not isinstance(cur, dict) or part not in cur:
            return None
        cur = cur[part]
    return cur


def _sha_file(path):
    h = hashlib.sha256()
    n = 0
    with open(path, "rb") as f:
        while True:
            b = f.read(1 << 20)
            if not b:
                break
            h.update(b)
            n += len(b)
    return h.hexdigest(), n


def _read_json(path):
    try:
        with open(path, "r", encoding="utf-8") as f:
            return json.load(f)
    except FileNotFoundError:
        return None


def strip_key(obj, name="exe"):
    """Copy of obj with every dict key ``name`` removed, at any depth."""
    if isinstance(obj, dict):
        return {k: strip_key(v, name) for k, v in obj.items() if k != name}
    if isinstance(obj, list):
        return [strip_key(v, name) for v in obj]
    return obj


def _jsonl(path):
    """(line_number, record or None) for each non-blank line."""
    with open(path, "r", encoding="utf-8") as f:
        for i, line in enumerate(f, 1):
            if not line.strip():
                continue
            try:
                yield i, json.loads(line)
            except ValueError:
                yield i, None


def _hour_or_none(date):
    try:
        return gamehour.hour(date)
    except ValueError:
        return None


# ---------------------------------------------------------------- snapshot extraction

def _entity_key(kind, key, player):
    if kind == "country" and key is None:
        return "country:%s" % player
    if kind in ("world", "run"):
        return kind
    return "%s:%s" % (kind, key)


def extract_snapshot(doc, mapping, player, ctx=None):
    """One registry mapping applied to one snapshot -> (list of (entity_key, value), nulls). `ctx` carries what a
    derived value needs across snapshots in date order (op war_value: the plan and the last value per war)."""
    if "each" not in mapping:
        raw = _get(doc, mapping["path"])
        op = mapping.get("op", "value")
        if op == "war_value":
            ctx = ctx if ctx is not None else {}
            prev = ctx.setdefault("war_value_prev", {})
            out, nulls = [], 0
            for r in war_value.rows(doc, ctx.get("plan"), prev=prev):
                if r["value"] is None:
                    nulls += 1
                    continue
                prev[r["war"]] = r["value"]
                out.append(("war:%s" % r["war"], float(r["value"])))
            return out, nulls
        if op == "len":
            value = float(len(raw)) if isinstance(raw, (list, dict)) else None
        elif op == "sum_values":
            if isinstance(raw, dict):
                nums = [_num(v) for v in raw.values()]
                nums = [v for v in nums if v is not None]
                value = float(sum(nums)) if nums else None
            else:
                value = None
        else:
            value = _num(raw)
        ent = mapping.get("entity", "country")
        key = _entity_key(ent, None, player) if ent in ("country", "world", "run") else ent
        if value is None:
            return [], 1
        return [(key, value)], 0
    coll = _get(doc, mapping["each"])
    if isinstance(coll, dict):
        items = [(k, v) for k, v in coll.items() if isinstance(v, dict)]
    elif isinstance(coll, list):
        items = [(None, v) for v in coll if isinstance(v, dict)]
    else:
        return [], 1
    keyf, field, agg = mapping["key"], mapping["field"], mapping.get("agg", "one")
    weight = mapping.get("weight")
    groups = {}
    order = []
    for dkey, item in items:
        k = dkey if keyf == "@key" else item.get(keyf)
        if k is None or isinstance(k, (dict, list)):
            continue
        k = str(k)
        if k not in groups:
            groups[k] = []
            order.append(k)
        groups[k].append(item)
    out, nulls = [], 0
    for k in order:
        vals = [_num(it.get(field)) for it in groups[k]]
        present = [v for v in vals if v is not None]
        nulls += len(vals) - len(present)
        if not present:
            continue
        if agg == "sum":
            value = sum(present)
        elif agg == "max":
            value = max(present)
        elif agg == "wmean":
            pairs = [(_num(it.get(field)), _num(it.get(weight))) for it in groups[k]]
            pairs = [(v, w) for v, w in pairs if v is not None and w is not None]
            wsum = sum(w for _v, w in pairs)
            if wsum <= 0:
                continue
            value = sum(v * w for v, w in pairs) / wsum
        else:
            value = present[-1]
        out.append((_entity_key(mapping["entity"], k, player), float(value)))
    return out, nulls


# ---------------------------------------------------------------- production-line bodies

def body_complete(row):
    """Why a calls.jsonl row is not a usable complete production-lines body, or None when it is."""
    if row.get("isError"):
        return "is_error"
    body = row.get("body")
    if not isinstance(body, dict):
        return "no_body"
    if body.get("offset") != 0:
        return "not_first_page"
    if body.get("next_offset") is not None:
        return "more_pages"
    lines = body.get("lines")
    if not isinstance(lines, list) or len(lines) != body.get("known_line_count"):
        return "incomplete_lines"
    return None


def body_values(body):
    """{metric: value or {equipment: value}} from one complete body; None for a missing sample."""
    mil, nav = 0.0, 0.0
    mil_ok, nav_ok = True, True
    per_eq = {}
    denom = 0.0
    denom_ok = True
    for line in body["lines"]:
        kind = line.get("line_kind")
        out = line.get("output") if isinstance(line.get("output"), dict) else {}
        ic = _num(out.get("ic_last_day"))
        eq = line.get("equipment_id")
        if ic is not None and isinstance(eq, str) and eq:
            per_eq[eq] = per_eq.get(eq, 0.0) + ic
        if kind == "military":
            if ic is None:
                mil_ok = False
            else:
                mil += ic
            fc = line.get("factory_counters") if isinstance(line.get("factory_counters"), dict) else {}
            act = _num(fc.get("active_factories_raw_signed"))
            eff = _num(out.get("efficiency"))
            if act is None or eff is None:
                denom_ok = False
            else:
                denom += act * eff / 100.0
        elif kind == "naval":
            if ic is None:
                nav_ok = False
            else:
                nav += ic
    vals = {"ic_mil": mil if mil_ok else None, "ic_nav": nav if nav_ok else None, "line_ic": per_eq}
    vals["ic_per_effective_factory"] = (mil / denom) if (mil_ok and denom_ok and denom > 0) else None
    vals["_denominator"] = denom if denom_ok else None
    return vals


# ---------------------------------------------------------------- event logs

def _summary(rec):
    for cand in (rec.get("text"), (rec.get("detail") or {}).get("action") if isinstance(rec.get("detail"), dict)
                 else None, rec.get("action"), rec.get("why"), rec.get("reason")):
        if cand is None or cand == "":
            continue
        s = cand if isinstance(cand, str) else json.dumps(cand, separators=(",", ":"), ensure_ascii=False)
        return s[:200]
    return None


def event_fields(log, rec):
    """(kind, hour, utc) for one event-log record."""
    if log == "decisions":
        h = rec.get("game_hour")
        h = int(h) if isinstance(h, int) and not isinstance(h, bool) else _hour_or_none(rec.get("date"))
        return "decision.%s" % rec.get("kind"), h, _num(rec.get("poll_unix"))
    if log == "game_actions":
        ms = _num(rec.get("unix_ms"))
        return "action.%s" % rec.get("status"), None, (ms / 1000.0 if ms is not None else None)
    if log == "issues":
        return "issue.%s" % rec.get("event"), _hour_or_none(rec.get("date")), _num(rec.get("t"))
    if log == "escalations":
        return "escalation", _hour_or_none(rec.get("date")), None
    if log == "war_value":
        return "war_value.%s" % rec.get("war"), _hour_or_none(rec.get("date")), None
    if log == "planner":
        return ("planner.%s" % ("escalated" if rec.get("escalated") else "update"), _hour_or_none(rec.get("date")),
                None)
    if log == "stage":
        return "stage.%s" % rec.get("event"), None, _num(rec.get("t"))
    if log == "issue_outcomes":
        h = rec.get("hour")
        return ("issue_outcome.%s" % rec.get("outcome"),
                int(h) if isinstance(h, int) and not isinstance(h, bool) else None, None)
    raise ValueError(log)


# ---------------------------------------------------------------- the import

class _Timelines(object):
    """Timelines: a decrease of the game hour along one monotone source starts a new one (reason reload).

    The source is ``clock.jsonl`` in file order, each row's own date (the poll writes the row after reading the
    date, so file order is real-time order for that record). Without a clock it is the snapshot records in
    their own write order (``utc``), each with its own date. Snapshot write times are never interleaved with
    clock rows to find reloads: a snapshot's ``utc`` is taken after its date was read, so it can carry an hour
    older than a clock row read a second before it (live1206b: 8 such pairs, 1-9 hours apart, no reload).
    A snapshot goes to the clock segment its write time falls in, or to the segment before when its date is
    nearer that segment's game hour at that moment (read before a reload, written after it)."""

    def __init__(self):
        self.items = []  # [index, first_hour, last_hour, branch_hour, first_unix]

    def _hour_at(self, idx, u):
        """The game hour of timeline idx's last clock row at or before real time u (its first row otherwise)."""
        rows = self.rows[idx]
        k = bisect.bisect_right([r[0] for r in rows], u) - 1
        return rows[max(0, k)][1]

    def _walk(self, rows, assign, kind):
        prev = None
        self.rows = []
        for i, u, h in rows:
            if not self.items:
                self.items.append([0, h, h, None, u])
            elif h < prev:
                self.items.append([len(self.items), h, h, h, u])
            cur = self.items[-1]
            cur[1], cur[2] = min(cur[1], h), max(cur[2], h)
            if len(self.rows) < len(self.items):
                self.rows.append([])
            self.rows[-1].append((u, h))
            prev = h
            assign[(kind, i)] = cur[0]

    @classmethod
    def build(cls, clock, snapshots):
        """clock: [(unix, hour)] in file order; snapshots: [(utc or None, hour)] -> (timelines, assign).

        assign: {("clock", i) or ("snap", i): timeline index}."""
        tl = cls()
        assign = {}
        if clock:
            tl._walk([(i, u, h) for i, (u, h) in enumerate(clock)], assign, "clock")
        else:
            order = list(enumerate(snapshots))
            if all(u is not None for u, _h in snapshots):
                order.sort(key=lambda x: x[1][0])
            else:
                order.sort(key=lambda x: x[1][1])
            tl._walk([(i, u, h) for i, (u, h) in order], assign, "snap")
            return tl._finish(), assign
        starts = [item[4] for item in tl.items]
        for i, (u, h) in enumerate(snapshots):
            if len(tl.items) == 1:
                idx = 0
            elif u is not None:
                idx = max(0, bisect.bisect_right(starts, u) - 1)
                if idx > 0 and abs(h - tl._hour_at(idx, u)) > abs(h - tl._hour_at(idx - 1, u)):
                    idx -= 1
            else:
                idx = tl.containing(h)
                idx = len(tl.items) - 1 if idx is None else idx
            item = tl.items[idx]
            item[1], item[2] = min(item[1], h), max(item[2], h)
            assign[("snap", i)] = idx
        return tl._finish(), assign

    def _finish(self):
        if not self.items:
            self.items.append([0, None, None, None, None])
        return self

    def containing(self, h):
        if h is None:
            return None
        for item in reversed(self.items):
            if item[1] is not None and item[1] <= h <= item[2]:
                return item[0]
        return None


RUNTIME_BINARY = "hoi4-live-native"
CLOCK_JOIN_S = 120.0
RUNTIME_RECORD = "runtime.json"


def _origin_save(run_dir):
    """The save the run started from: the launch record (runtime.json "origin_save", written by the launcher
    before the game starts; review 1210 finding 5), else userdata/continue_game.json read after the run, which
    names the LAST save once the game has saved ("from" says which). file, sha256, bytes, edited, from. None
    when neither names a save."""
    try:
        rec = _read_json(os.path.join(run_dir, RUNTIME_RECORD))
    except (ValueError, OSError):
        rec = None
    o = rec.get("origin_save") if isinstance(rec, dict) else None
    if isinstance(o, dict) and isinstance(o.get("file"), str) and isinstance(o.get("sha256"), str):
        name = o["file"]
        edited = bool(o.get("edited")) or name.startswith(saves.EDIT_PREFIX)
        return {"file": name, "sha256": o["sha256"], "bytes": o.get("bytes"), "edited": edited,
                "from": "runtime.json"}
    try:
        cont = _read_json(os.path.join(run_dir, "userdata", "continue_game.json"))
    except (ValueError, OSError):
        return None
    name = cont.get("filename") if isinstance(cont, dict) else None
    if not isinstance(name, str) or not name or "/" in name or "\\" in name:
        return None
    path = os.path.join(run_dir, "userdata", "save games", name)
    if not os.path.isfile(path):
        return None
    sha, size = _sha_file(path)
    return {"file": name, "sha256": sha, "bytes": size, "edited": saves.edit_mark(path) is not None,
            "from": "continue_game.json after the run"}


def _player_tag(spec, snapshots, run_dir=None):
    """The player's tag: run_spec.json, else the snapshots, else the broker's input.json (a run driven without the
    watcher has no snapshots and no run_spec)."""
    tag = spec.get("tag") if isinstance(spec, dict) else None
    if isinstance(tag, str) and tag:
        return tag
    for _p, doc, _b in snapshots:
        if isinstance(doc.get("player"), str):
            return doc["player"]
    if run_dir:
        inp = _read_json(os.path.join(run_dir, "input.json")) or {}
        if isinstance(inp.get("player"), str) and TAG_RE.match(inp["player"]):
            return inp["player"]
    raise ImportError_("no player tag in run_spec.json, the snapshots or input.json")


def _playthrough(run_dir):
    path = os.path.join(run_dir, "game-actions.jsonl")
    if not os.path.exists(path):
        return None
    with open(path, "r", encoding="utf-8") as f:
        for line in f:
            if not line.strip():
                continue
            try:
                rec = json.loads(line)
            except ValueError:
                return None
            camp = (rec.get("epoch") or {}).get("campaign")
            if isinstance(camp, str) and ":" in camp:
                tail = camp.split(":", 1)[1]
                if len(tail) == 36 and UUID_RE.match(tail):
                    return tail
            return None
    return None


def import_run(conn, run_dir, label=None, registry=None):
    """Import one run directory into an open store connection; returns the report dict.

    One transaction: on any exception nothing is written. A session with the same (run name, game pid, game
    start ticks) is replaced."""
    t0 = time.time()
    run_dir = os.path.abspath(run_dir)
    if not os.path.isdir(run_dir):
        raise ImportError_("run directory not found: %s" % os.path.basename(run_dir))
    reg = registry if registry is not None else registry_mod.load()
    imap = registry_mod.importer_map(reg, IMPORTER)
    snap_maps = {k: m for k, m in imap.items() if m["from"] == "snapshot"}
    call_maps = {k: m for k, m in imap.items() if m["from"] == "calls"}

    sess_json = _read_json(os.path.join(run_dir, "session.json")) or {}
    spec = _read_json(os.path.join(run_dir, "run_spec.json")) or {}
    closed = os.path.exists(os.path.join(run_dir, "closed.json"))
    game = sess_json.get("game") if isinstance(sess_json.get("game"), dict) else {}
    pid = game.get("pid") if isinstance(game.get("pid"), int) else None
    try:
        start_ticks = float(game.get("start_ticks")) if game.get("start_ticks") is not None else None
    except (TypeError, ValueError):
        start_ticks = None
    build_id = sess_json.get("build_id")
    exe_sha = sess_json.get("sha256")
    platform = "macos" if isinstance(build_id, str) and MACHO_UUID_RE.match(build_id) else "unknown"
    run_name = os.path.basename(run_dir.rstrip(os.sep))

    # snapshots, ordered by their own date
    snapshots = []
    bad_snapshots = []
    for path in glob.glob(os.path.join(run_dir, "state", "*.json")):
        with open(path, "rb") as f:
            data = f.read()
        try:
            doc = json.loads(data.decode("utf-8"))
            h = gamehour.hour(doc["date"])
        except (ValueError, KeyError, TypeError):
            bad_snapshots.append(os.path.basename(path))
            continue
        snapshots.append((path, doc, data, h))
    snapshots.sort(key=lambda s: (s[3], os.path.basename(s[0])))
    player = _player_tag(spec, [(p, d, b) for p, d, b, _h in snapshots], run_dir)
    # LT-3: a run that loaded an edited save (hoi4_save_edit) is never clean, whatever a snapshot says
    edited = sorted({d.get("edited_save") for _p, d, _b, _h in snapshots if d.get("edited_save")}
                    | set(saves.edited_marks(run_dir)))
    origin = _origin_save(run_dir)
    if origin and origin.get("edited"):
        edited = sorted(set(edited) | {origin["file"]})
    # review 1210 findings 1, 2: any run mark (a test tool in a campaign, time in testing, an edit) is unclean
    run_marks = saves.run_marks(run_dir)
    clean = bool(snapshots) and not edited and not run_marks and all(d.get("clean_run") is True and d.get("test_marks") == 0
                                                   for _p, d, _b, _h in snapshots)

    # clock
    clock_path = os.path.join(run_dir, "clock.jsonl")
    clock = []  # (unix, hour, line)
    if os.path.exists(clock_path):
        for ln, rec in _jsonl(clock_path):
            if not isinstance(rec, dict):
                continue
            u, h = _num(rec.get("unix")), _hour_or_none(rec.get("date"))
            if u is not None and h is not None:
                clock.append((u, h, ln))

    timelines, assign = _Timelines.build([(u, h) for u, h, _ln in clock],
                                         [(_num(d.get("utc")), h) for _p, d, _b, h in snapshots])

    report = {"importer": IMPORTER, "run_name": run_name, "player": player, "metrics": {}, "series": 0,
              "points": 0, "events": {}, "events_total": 0, "event_lines_unparsed": 0,
              "bodies": {"used": 0, "skipped": {}}, "hour_replacements": 0, "join_over_1s": [],
              "timelines": len(timelines.items), "snapshots": len(snapshots), "bad_snapshots": bad_snapshots,
              "clean": clean, "edited_saves": edited, "run_marks": run_marks, "call_errors": {}, "status": "complete" if closed else "incomplete"}
    mstats = report["metrics"]

    def stat(mid):
        return mstats.setdefault(mid, {"points": 0, "nulls": 0})

    conn.execute("BEGIN IMMEDIATE")
    try:
        old = conn.execute("SELECT id FROM session WHERE run_name=? AND game_pid IS ? AND game_start_ticks IS ?",
                           (run_name, pid, start_ticks)).fetchone()
        if old:
            store.delete_session(conn, old[0])
            report["replaced_session"] = True
        build_row = store.get_or_create_build(conn, platform, spec.get("game_version"), exe_sha, build_id)
        camp_row = store.get_or_create_campaign(
            conn, _playthrough(run_dir), player,
            start_date=spec.get("start_date"), mode=spec.get("mode"), difficulty=spec.get("difficulty"),
            ai=spec.get("ai"), dlcs=_text(spec.get("dlcs")), mods=_text(spec.get("mods")), goal=spec.get("goal"),
            label=label)
        sess_row = conn.execute(
            "INSERT INTO session(campaign_id, build_id, run_name, game_pid, game_start_ticks, origin_save_sha256, "
            "status, clean, first_hour, last_hour, imported_utc, importer) VALUES(?,?,?,?,?,?,?,?,?,?,?,?)",
            (camp_row, build_row, run_name, pid, start_ticks, origin["sha256"] if origin else None,
             report["status"], 1 if clean else 0,
             None, None, time.time(), IMPORTER)).lastrowid

        tl_ids = []
        for idx, first, last, branch, _u in timelines.items:
            parent = tl_ids[-1] if tl_ids else None
            tl_ids.append(conn.execute(
                "INSERT INTO timeline(session_id, parent_id, branch_hour, reason, first_hour, last_hour) "
                "VALUES(?,?,?,?,?,?)",
                (sess_row, parent, branch, "start" if parent is None else "reload", first, last)).lastrowid)

        def add_source(kind, rel, sha, size):
            return conn.execute("INSERT INTO source(session_id, kind, path, sha256, bytes) VALUES(?,?,?,?,?)",
                                (sess_row, kind, rel, sha, size)).lastrowid

        # what the run started from and what ran it: the loaded save and the runtime binary
        if origin:
            add_source("origin_save", "origin:" + origin["file"], origin["sha256"], origin["bytes"])
            report["origin_save"] = {k: origin[k] for k in ("file", "sha256", "bytes", "edited", "from")}
        runtime = os.path.join(run_dir, RUNTIME_BINARY)
        if os.path.isfile(runtime):
            rsha, rsize = _sha_file(runtime)
            add_source("runtime", RUNTIME_BINARY, rsha, rsize)
            report["runtime_sha256"] = rsha
        # the launcher's record of the binary BEFORE it re-signed its copy: {"name", "sha256"} in runtime.json
        rec = None
        try:
            rec = _read_json(os.path.join(run_dir, RUNTIME_RECORD))
        except (ValueError, OSError):
            rec = None
        if isinstance(rec, dict) and isinstance(rec.get("name"), str) and isinstance(rec.get("sha256"), str) \
                and re.match(r"^[0-9a-f]{64}$", rec["sha256"]):
            add_source("runtime_unsigned", "bins/" + os.path.basename(rec["name"]), rec["sha256"],
                       int(rec["bytes"]) if isinstance(rec.get("bytes"), int) else 0)
            report["runtime_name"] = os.path.basename(rec["name"])

        metric_ids = {}

        def metric_id(mid):
            if mid not in metric_ids:
                e = reg[mid]
                metric_ids[mid] = store.get_or_create_metric(conn, e, registry_mod.definition_sha256(e))
            return metric_ids[mid]

        ent_cache = {}
        series_cache = {}
        buffers = {}

        def emit(mid, ent_key, tl_index, src_id, h, value, quality):
            sk = (mid, ent_key, tl_index, src_id)
            sid = series_cache.get(sk)
            if sid is None:
                sid = store.get_or_create_series(conn, metric_id(mid), store.get_or_create_entity(conn, ent_key,
                                                 ent_cache), tl_ids[tl_index], src_id)
                series_cache[sk] = sid
                buffers[sid] = {}
            buffers[sid][h] = (h, value, quality)

        # snapshots: one source per file plus the snapshot set the series cite
        snap_hashes = []
        snap_src = {}
        for i, (path, doc, data, h) in enumerate(snapshots):
            sha = hashlib.sha256(data).hexdigest()
            snap_hashes.append(sha)
            rel = os.path.relpath(path, run_dir).replace(os.sep, "/")
            snap_src[i] = add_source("snapshot", rel, sha, len(data))
        set_sha = hashlib.sha256("\n".join(snap_hashes).encode("ascii")).hexdigest()
        set_src = add_source("snapshot_set", SNAPSHOT_SOURCE, set_sha, sum(len(s[2]) for s in snapshots))
        snap_ctx = {"plan": _read_json(os.path.join(run_dir, "plan.json")) or {}}
        for i, (path, doc, data, h) in enumerate(snapshots):
            tl_index = assign[("snap", i)]
            for mid, mapping in snap_maps.items():
                q = store.Q_ESTIMATE if reg[mid]["status"] == "estimated" else 0
                vals, nulls = extract_snapshot(doc, mapping, player, snap_ctx)
                st = stat(mid)
                st["nulls"] += nulls
                for ent_key, value in vals:
                    emit(mid, ent_key, tl_index, set_src, h, value, q)
            conn.execute("INSERT INTO raw_doc(source_id, hour, encoding, data) VALUES(?,?,?,?)",
                         (snap_src[i], h, "zlib+json", zlib.compress(data, 6)))

        # clock
        clock_src = None
        if os.path.exists(clock_path):
            clock_src = add_source("clock", "clock.jsonl", *_sha_file(clock_path))

        # production-line bodies from calls.jsonl
        calls_path = os.path.join(run_dir, "calls.jsonl")
        if os.path.exists(calls_path) and call_maps:
            calls_src = add_source("tool_log", "calls.jsonl", *_sha_file(calls_path))
            clock_sorted = sorted(clock)
            clock_unix = [c[0] for c in clock_sorted]
            clock_tl = {c[2]: assign[("clock", i)] for i, c in enumerate(clock)}
            by_hour = {}  # hour -> (utc, line, values, tl_index)
            skipped = report["bodies"]["skipped"]
            with open(calls_path, "r", encoding="utf-8") as f:
                for ln, line in enumerate(f, 1):
                    if PL_TOOL not in line:
                        continue
                    try:
                        row = json.loads(line)
                    except ValueError:
                        skipped["unparsed"] = skipped.get("unparsed", 0) + 1
                        continue
                    if row.get("tool") != PL_TOOL:
                        continue
                    why = body_complete(row)
                    utc = _num(row.get("utc"))
                    if why is None and utc is None:
                        why = "no_utc"
                    if why is None and not clock_sorted:
                        why = "no_clock"
                    if why is None:
                        j = bisect.bisect_left(clock_unix, utc)
                        cands = [k for k in (j - 1, j) if 0 <= k < len(clock_sorted)]
                        k = min(cands, key=lambda k: abs(clock_unix[k] - utc))
                        dist = abs(clock_unix[k] - utc)
                        if dist > JOIN_MAX_S:
                            why = "join_over_5s"
                    if why is not None:
                        skipped[why] = skipped.get(why, 0) + 1
                        continue
                    if dist > JOIN_NOTE_S:
                        report["join_over_1s"].append({"line": ln, "seconds": round(dist, 3)})
                    h = clock_sorted[k][1]
                    report["bodies"]["used"] += 1
                    vals = body_values(row["body"])
                    prev = by_hour.get(h)
                    if prev is not None:
                        report["hour_replacements"] += 1
                        if prev[0] > utc:
                            continue
                    by_hour[h] = (utc, ln, vals, clock_tl[clock_sorted[k][2]])
            for h in sorted(by_hour):
                utc, ln, vals, tl_index = by_hour[h]
                for mid, mapping in call_maps.items():
                    q = store.Q_TIME_JOINED | (store.Q_ESTIMATE if reg[mid]["status"] == "estimated" else 0)
                    v = vals.get(mapping["derive"])
                    st = stat(mid)
                    if isinstance(v, dict):
                        for eq, val in sorted(v.items()):
                            emit(mid, "equipment:%s" % eq, tl_index, calls_src, h, val, q)
                    elif v is None:
                        st["nulls"] += 1
                    else:
                        emit(mid, "country:%s" % player, tl_index, calls_src, h, v, q)

        # write points
        sid_metric = {sid: sk[0] for sk, sid in series_cache.items()}
        for sid, rows in buffers.items():
            store.put_points(conn, sid, rows.values())
            stat(sid_metric[sid])["points"] += len(rows)
        report["series"] = len(series_cache)
        report["points"] = sum(len(r) for r in buffers.values())
        for mid, st in mstats.items():
            st["series"] = sum(1 for sk in series_cache if sk[0] == mid)

        # events
        for fname, log in EVENT_LOGS:
            path = os.path.join(run_dir, fname)
            if not os.path.exists(path):
                continue
            src = add_source("event_log", fname, *_sha_file(path))
            rows = []
            for ln, rec in _jsonl(path):
                if not isinstance(rec, dict):
                    report["event_lines_unparsed"] += 1
                    continue
                kind, h, utc = event_fields(log, rec)
                tl_index = timelines.containing(h)
                rows.append((tl_ids[tl_index] if tl_index is not None else None, src, h, utc, kind, _summary(rec),
                             json.dumps(strip_key(rec), separators=(",", ":"), ensure_ascii=False)))
                report["events"][kind] = report["events"].get(kind, 0) + 1
            conn.executemany("INSERT INTO event(timeline_id, source_id, hour, utc, kind, summary, detail) "
                             "VALUES(?,?,?,?,?,?,?)", rows)
            report["events_total"] += len(rows)
            report.setdefault("event_logs", {})[fname] = len(rows)

        # the clock from the calls themselves (runs without clock.jsonl): every answer that carries the game date
        # (date.raw) is a clock.sample (hour, utc, paused, speed); every hoi4_time call with "paused" is a
        # clock.pause_set (utc, value). Then each action event without an hour takes the hour of the last sample
        # at or before it (within CLOCK_JOIN_S), marked hour_from "clock.sample".
        samples = []
        if os.path.exists(calls_path):
            src = None
            rows = []
            for ln, rec in _jsonl(calls_path):
                if not isinstance(rec, dict) or rec.get("isError") is True:
                    continue
                utc = _num(rec.get("utc"))
                if utc is None:
                    continue
                args = rec.get("args") if isinstance(rec.get("args"), dict) else {}
                body = rec.get("body") if isinstance(rec.get("body"), dict) else {}
                dt = body.get("date")
                raw = dt.get("raw") if isinstance(dt, dict) else None
                if isinstance(raw, int) and not isinstance(raw, bool):
                    samples.append((utc, raw))
                    detail = {"tool": rec.get("tool"), "paused": body.get("paused"), "speed": body.get("speed"),
                              "line": ln}
                    rows.append((raw, utc, "clock.sample", "%s %s" % (rec.get("tool"), raw), detail))
                if rec.get("tool") == "hoi4_time" and isinstance(args.get("paused"), bool):
                    rows.append((None, utc, "clock.pause_set", "paused" if args["paused"] else "running",
                                 {"paused": args["paused"], "source": rec.get("source"), "line": ln}))
            if rows:
                src = add_source("tool_log_clock", "calls.jsonl#clock", *_sha_file(calls_path))
                conn.executemany(
                    "INSERT INTO event(timeline_id, source_id, hour, utc, kind, summary, detail) VALUES(?,?,?,?,?,?,?)",
                    [(None, src, h, u, k, sm, json.dumps(d, separators=(",", ":"))) for h, u, k, sm, d in rows])
                report["events_total"] += len(rows)
                report["clock_samples"] = len(samples)
        if samples:
            samples.sort()
            su = [u for u, _h in samples]
            todo = conn.execute(
                "SELECT e.id, e.utc FROM event e JOIN source s ON s.id=e.source_id WHERE s.session_id=? AND "
                "e.hour IS NULL AND e.utc IS NOT NULL AND e.kind LIKE 'action.%'", (sess_row,)).fetchall()
            joined = 0
            for eid, utc in todo:
                j = bisect.bisect_right(su, utc) - 1
                if j >= 0 and utc - su[j] <= CLOCK_JOIN_S:
                    conn.execute("UPDATE event SET hour=?, detail=json_set(detail, '$.hour_from', 'clock.sample') "
                                 "WHERE id=?", (samples[j][1], eid))
                    joined += 1
            report["action_hours_from_clock"] = joined

        # refused or failed tool calls (calls.jsonl isError rows): kind call.error, summary "tool code"
        if os.path.exists(calls_path):
            src = None
            rows = []
            for ln, rec in _jsonl(calls_path):
                if not isinstance(rec, dict) or rec.get("isError") is not True:
                    continue
                body = rec.get("body")
                err = body.get("error") if isinstance(body, dict) else None
                code = err.get("code") if isinstance(err, dict) else None
                code = code if isinstance(code, str) and code else "unknown"
                if src is None:
                    src = add_source("tool_log_errors", "calls.jsonl#errors", *_sha_file(calls_path))
                utc = _num(rec.get("utc"))
                rows.append((None, src, None, utc, "call.error", "%s %s" % (rec.get("tool"), code),
                             json.dumps({"tool": rec.get("tool"), "code": code, "source": rec.get("source"),
                                         "line": ln}, separators=(",", ":"))))
                report["call_errors"][code] = report["call_errors"].get(code, 0) + 1
            conn.executemany("INSERT INTO event(timeline_id, source_id, hour, utc, kind, summary, detail) "
                             "VALUES(?,?,?,?,?,?,?)", rows)
            report["events_total"] += len(rows)

        all_hours = [h for rows in buffers.values() for h in rows]
        first = min(all_hours) if all_hours else None
        last = max(all_hours) if all_hours else None
        conn.execute("UPDATE session SET first_hour=?, last_hour=? WHERE id=?", (first, last, sess_row))
        report["first_hour"], report["last_hour"] = first, last
        report["first_date"] = gamehour.text(first) if first is not None else None
        report["last_date"] = gamehour.text(last) if last is not None else None
        report["session_id"] = sess_row
        page = conn.execute("PRAGMA page_size").fetchone()[0]
        pages = conn.execute("PRAGMA page_count").fetchone()[0]
        report["store_bytes"] = page * pages
        report["seconds"] = round(time.time() - t0, 3)
        conn.execute("INSERT INTO import_log(session_id, utc, report) VALUES(?,?,?)",
                     (sess_row, time.time(), json.dumps(report, sort_keys=True)))
        conn.execute("COMMIT")
    except BaseException:
        conn.execute("ROLLBACK")
        raise
    return report


def _text(v):
    if v is None or isinstance(v, str):
        return v
    return json.dumps(v, sort_keys=True)
