"""The analytics store: SQLite schema v1 (INCREMENT-1 section 2) and the visibility partition (DESIGN.md 5).

Two files per library: the library itself (OWN, SEEN and OPS metrics) and ``omni.sqlite`` beside it for OMNI
(omniscient, test-only) data. Each file is stamped with a SQLite ``application_id`` naming its partition. The
role (``player``, ``monitor``, ``analyst``) is fixed when a connection is opened, normally from the launch
environment (``HOI4_ANALYTICS_ROLE``); a ``player`` connection can never open an omni partition, whatever the
file is called, and the check reads the file header before SQLite touches the file.
"""

import os
import sqlite3
import struct

STORE_SCHEMA = 1
ROLES = ("player", "monitor", "analyst")
ROLE_ENV = "HOI4_ANALYTICS_ROLE"
OMNI_FILENAME = "omni.sqlite"
APP_ID_LIBRARY = 0x484C4131  # "HLA1"
APP_ID_OMNI = 0x484C4F31  # "HLO1"
PARTITION_APP_ID = {"library": APP_ID_LIBRARY, "omni": APP_ID_OMNI}

DDL = """
CREATE TABLE build(
  id INTEGER PRIMARY KEY, platform TEXT NOT NULL, game_version TEXT, exe_sha256 TEXT, build_id TEXT,
  UNIQUE(platform, exe_sha256, build_id));
CREATE TABLE campaign(
  id INTEGER PRIMARY KEY, playthrough_id TEXT, player_tag TEXT NOT NULL, start_date TEXT, mode TEXT,
  difficulty TEXT, ai TEXT, dlcs TEXT, mods TEXT, goal TEXT, label TEXT,
  UNIQUE(playthrough_id, player_tag));
CREATE TABLE session(
  id INTEGER PRIMARY KEY, campaign_id INTEGER NOT NULL REFERENCES campaign(id), build_id INTEGER REFERENCES build(id),
  run_name TEXT NOT NULL, game_pid INTEGER, game_start_ticks REAL, origin_save_sha256 TEXT,
  status TEXT NOT NULL CHECK(status IN ('complete','incomplete')), clean INTEGER NOT NULL,
  first_hour INTEGER, last_hour INTEGER, imported_utc REAL NOT NULL, importer TEXT NOT NULL,
  UNIQUE(run_name, game_pid, game_start_ticks));
CREATE TABLE timeline(
  id INTEGER PRIMARY KEY, session_id INTEGER NOT NULL REFERENCES session(id), parent_id INTEGER REFERENCES timeline(id),
  branch_hour INTEGER, reason TEXT NOT NULL CHECK(reason IN ('start','reload','branch')),
  first_hour INTEGER, last_hour INTEGER);
CREATE TABLE source(
  id INTEGER PRIMARY KEY, session_id INTEGER NOT NULL REFERENCES session(id), kind TEXT NOT NULL,
  path TEXT NOT NULL, sha256 TEXT NOT NULL, bytes INTEGER NOT NULL, UNIQUE(session_id, path));
CREATE TABLE metric(
  id INTEGER PRIMARY KEY, key TEXT NOT NULL, version INTEGER NOT NULL, unit TEXT NOT NULL, kind TEXT NOT NULL,
  visibility TEXT NOT NULL, definition_sha256 TEXT NOT NULL, UNIQUE(key, version));
CREATE TABLE entity(id INTEGER PRIMARY KEY, kind TEXT NOT NULL, key TEXT NOT NULL, UNIQUE(kind, key));
CREATE TABLE series(
  id INTEGER PRIMARY KEY, metric_id INTEGER NOT NULL REFERENCES metric(id), entity_id INTEGER NOT NULL REFERENCES entity(id),
  timeline_id INTEGER NOT NULL REFERENCES timeline(id), source_id INTEGER NOT NULL REFERENCES source(id),
  UNIQUE(metric_id, entity_id, timeline_id, source_id));
CREATE TABLE point(
  series_id INTEGER NOT NULL, hour INTEGER NOT NULL, value REAL NOT NULL, quality INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY(series_id, hour)) WITHOUT ROWID;
CREATE TABLE event(
  id INTEGER PRIMARY KEY, timeline_id INTEGER REFERENCES timeline(id), source_id INTEGER NOT NULL REFERENCES source(id),
  hour INTEGER, utc REAL, kind TEXT NOT NULL, summary TEXT, detail TEXT NOT NULL);
CREATE INDEX event_by_time ON event(timeline_id, hour);
CREATE INDEX event_by_kind ON event(kind, hour);
CREATE TABLE raw_doc(
  source_id INTEGER NOT NULL REFERENCES source(id), hour INTEGER NOT NULL, encoding TEXT NOT NULL, data BLOB NOT NULL,
  PRIMARY KEY(source_id, hour));
CREATE TABLE import_log(id INTEGER PRIMARY KEY, session_id INTEGER, utc REAL NOT NULL, report TEXT NOT NULL);
PRAGMA user_version = 1;
"""

Q_ESTIMATE = 1
Q_TIME_JOINED = 2
Q_ABANDONED = 4


class StoreError(RuntimeError):
    pass


class VisibilityError(PermissionError):
    """A role or partition rule refused the request (DESIGN.md 5)."""


class StoreConnection(sqlite3.Connection):
    role = "analyst"
    partition = "library"
    path = None


def role_from_env(default="analyst"):
    role = os.environ.get(ROLE_ENV, "").strip() or default
    if role not in ROLES:
        raise VisibilityError("unknown analytics role %r (allowed: %s)" % (role, ", ".join(ROLES)))
    return role


def omni_path(library_path):
    """The omni partition file that belongs to a library file."""
    return os.path.join(os.path.dirname(os.path.abspath(library_path)), OMNI_FILENAME)


def file_application_id(path):
    """The SQLite header's application_id (bytes 68..71), or None for a missing/short/non-SQLite file."""
    try:
        with open(path, "rb") as f:
            head = f.read(72)
    except (FileNotFoundError, IsADirectoryError):
        return None
    if len(head) < 72 or not head.startswith(b"SQLite format 3\x00"):
        return None
    return struct.unpack(">I", head[68:72])[0]


def _refuse_omni_for_player(path, role, partition):
    if role != "player":
        return
    if partition == "omni" or os.path.basename(path) == OMNI_FILENAME or file_application_id(path) == APP_ID_OMNI:
        raise VisibilityError("role player may not open the omniscient partition (%s)" % os.path.basename(path))


def open_store(path, role=None, partition="library"):
    """Open (creating if needed) a store file with schema v1.

    ``role`` defaults to the launch environment (``HOI4_ANALYTICS_ROLE``, else ``analyst``). A store with a
    newer ``user_version`` is refused, and so is a file whose partition stamp differs from ``partition``."""
    if role is None:
        role = role_from_env()
    if role not in ROLES:
        raise VisibilityError("unknown analytics role %r" % (role,))
    if partition not in PARTITION_APP_ID:
        raise StoreError("unknown partition %r" % (partition,))
    path = os.fspath(path)
    _refuse_omni_for_player(path, role, partition)
    conn = sqlite3.connect(path, factory=StoreConnection, isolation_level=None)
    conn.role = role
    conn.partition = partition
    conn.path = os.path.abspath(path)
    try:
        version = conn.execute("PRAGMA user_version").fetchone()[0]
        if version > STORE_SCHEMA:
            raise StoreError("store %s has schema %d, newer than this code (%d)"
                             % (os.path.basename(path), version, STORE_SCHEMA))
        app_id = conn.execute("PRAGMA application_id").fetchone()[0]
        if version == STORE_SCHEMA and app_id != PARTITION_APP_ID[partition]:
            raise StoreError("store %s is not a %s partition" % (os.path.basename(path), partition))
        conn.execute("PRAGMA journal_mode=WAL")
        conn.execute("PRAGMA synchronous=NORMAL")
        conn.execute("PRAGMA foreign_keys=ON")
        if version == 0:
            existing = conn.execute("SELECT count(*) FROM sqlite_master").fetchone()[0]
            if existing:
                raise StoreError("store %s has tables but no schema version" % os.path.basename(path))
            conn.executescript("BEGIN;\n" + DDL + "PRAGMA application_id = %d;\nCOMMIT;" % PARTITION_APP_ID[partition])
    except Exception:
        conn.close()
        raise
    return conn


def open_omni(library_path, role=None):
    """Open the omniscient partition beside a library. Refused for role ``player`` before any file access."""
    if role is None:
        role = role_from_env()
    if role == "player":
        raise VisibilityError("role player may not open the omniscient partition")
    return open_store(omni_path(library_path), role=role, partition="omni")


# ---- get-or-create helpers (callers hold the transaction)

def _one(conn, sql, args):
    row = conn.execute(sql, args).fetchone()
    return row[0] if row else None


def get_or_create_build(conn, platform, game_version, exe_sha256, build_id):
    found = _one(conn, "SELECT id FROM build WHERE platform IS ? AND exe_sha256 IS ? AND build_id IS ?",
                 (platform, exe_sha256, build_id))
    if found is not None:
        if game_version:
            conn.execute("UPDATE build SET game_version=? WHERE id=? AND game_version IS NULL", (game_version, found))
        return found
    return conn.execute("INSERT INTO build(platform, game_version, exe_sha256, build_id) VALUES(?,?,?,?)",
                        (platform, game_version, exe_sha256, build_id)).lastrowid


CAMPAIGN_FIELDS = ("start_date", "mode", "difficulty", "ai", "dlcs", "mods", "goal", "label")


def get_or_create_campaign(conn, playthrough_id, player_tag, **fields):
    found = _one(conn, "SELECT id FROM campaign WHERE playthrough_id IS ? AND player_tag = ?",
                 (playthrough_id, player_tag))
    vals = [fields.get(k) for k in CAMPAIGN_FIELDS]
    if found is not None:
        sets = ", ".join("%s=COALESCE(?, %s)" % (k, k) for k in CAMPAIGN_FIELDS)
        conn.execute("UPDATE campaign SET %s WHERE id=?" % sets, vals + [found])
        return found
    return conn.execute(
        "INSERT INTO campaign(playthrough_id, player_tag, %s) VALUES(?,?,%s)"
        % (", ".join(CAMPAIGN_FIELDS), ",".join("?" * len(CAMPAIGN_FIELDS))),
        [playthrough_id, player_tag] + vals).lastrowid


def get_or_create_metric(conn, entry, definition_sha256):
    """Metric row for a registry entry; OMNI metrics are refused outside the omni partition and vice versa."""
    vis = entry["visibility"]
    partition = getattr(conn, "partition", "library")
    if vis == "OMNI" and partition != "omni":
        raise VisibilityError("OMNI metric %s cannot be stored in the library partition" % entry["id"])
    if vis != "OMNI" and partition == "omni":
        raise VisibilityError("%s metric %s belongs in the library, not the omni partition" % (vis, entry["id"]))
    row = conn.execute("SELECT id, definition_sha256 FROM metric WHERE key=? AND version=?",
                       (entry["id"], entry["version"])).fetchone()
    if row is not None:
        if row[1] != definition_sha256:
            raise StoreError("metric %s v%d changed its definition without a new version"
                             % (entry["id"], entry["version"]))
        return row[0]
    return conn.execute(
        "INSERT INTO metric(key, version, unit, kind, visibility, definition_sha256) VALUES(?,?,?,?,?,?)",
        (entry["id"], entry["version"], entry["unit"], entry["kind"], vis, definition_sha256)).lastrowid


def entity_kind(key):
    return key.split(":", 1)[0]


def get_or_create_entity(conn, key, cache=None):
    if cache is not None and key in cache:
        return cache[key]
    kind = entity_kind(key)
    found = _one(conn, "SELECT id FROM entity WHERE kind=? AND key=?", (kind, key))
    if found is None:
        found = conn.execute("INSERT INTO entity(kind, key) VALUES(?,?)", (kind, key)).lastrowid
    if cache is not None:
        cache[key] = found
    return found


def get_or_create_series(conn, metric_id, entity_id, timeline_id, source_id):
    found = _one(conn, "SELECT id FROM series WHERE metric_id=? AND entity_id=? AND timeline_id=? AND source_id=?",
                 (metric_id, entity_id, timeline_id, source_id))
    if found is not None:
        return found
    return conn.execute("INSERT INTO series(metric_id, entity_id, timeline_id, source_id) VALUES(?,?,?,?)",
                        (metric_id, entity_id, timeline_id, source_id)).lastrowid


def put_points(conn, series_id, rows):
    """rows: iterable of (hour, value, quality). Upsert on (series_id, hour)."""
    conn.executemany(
        "INSERT INTO point(series_id, hour, value, quality) VALUES(?,?,?,?) "
        "ON CONFLICT(series_id, hour) DO UPDATE SET value=excluded.value, quality=excluded.quality",
        ((series_id, int(h), float(v), int(q)) for h, v, q in rows))


def delete_session(conn, session_id):
    """Remove one session and everything hanging from it (caller holds the transaction)."""
    conn.execute("DELETE FROM point WHERE series_id IN (SELECT s.id FROM series s "
                 "JOIN timeline t ON s.timeline_id=t.id WHERE t.session_id=?)", (session_id,))
    conn.execute("DELETE FROM series WHERE timeline_id IN (SELECT id FROM timeline WHERE session_id=?)", (session_id,))
    conn.execute("DELETE FROM event WHERE source_id IN (SELECT id FROM source WHERE session_id=?)", (session_id,))
    conn.execute("DELETE FROM raw_doc WHERE source_id IN (SELECT id FROM source WHERE session_id=?)", (session_id,))
    conn.execute("UPDATE timeline SET parent_id=NULL WHERE session_id=?", (session_id,))
    conn.execute("DELETE FROM timeline WHERE session_id=?", (session_id,))
    conn.execute("DELETE FROM source WHERE session_id=?", (session_id,))
    conn.execute("DELETE FROM import_log WHERE session_id=?", (session_id,))
    conn.execute("DELETE FROM session WHERE id=?", (session_id,))
