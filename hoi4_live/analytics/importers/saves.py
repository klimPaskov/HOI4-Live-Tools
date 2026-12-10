"""Save copies as evidence (no save parser): each file's game date from its header, size and SHA-256.

For a folder of monthly save copies, every ``*.hoi4`` file becomes one ``source`` row of the session
(kind ``save``, path ``<prefix><file name>``, sha256, bytes) and one ``save.copy`` event at the header's game
date (detail: path, sha256, bytes, format). Only the first ``HEAD_BYTES`` of a plain-text save are read, for
its ``date=`` line; nothing else of the game state is read. A binary or compressed save is recorded with its
hash and size and no date (``format`` binary / zip). Re-recording a folder is idempotent; a file whose content
changed under the same name is replaced and counted.

An edited copy (``hoi4_save_edit``, LT-3: name ``EDITED_*``, a ``# hoi4_live save_edit v1 {..}`` comment at its end, a
``<file>.edit.json`` sidecar) is recorded with ``edited`` in its detail and listed in the report's ``edited``; the
session is then never clean (``session.clean`` set to 0): an edited save is never clean campaign evidence."""

import hashlib
import json
import os
import re

from .. import gamehour

HEAD_BYTES = 4096
TAIL_BYTES = 8192
# the marks written by the runtime's hoi4_save_edit (native/src/save_edit.rs)
EDIT_PREFIX = "EDITED_"
EDIT_TAIL = b"# hoi4_live save_edit v1 "
EDIT_SIDECAR = ".edit.json"
EDIT_RUN_TOOL = "hoi4_save_edit"
DATE_RE = re.compile(rb'^\s*date\s*=\s*"?(\d{1,4}\.\d{1,2}\.\d{1,2}(?:\.\d{1,2})?)"?', re.M)


def save_header(path):
    """-> (format, hour or None) from the head of one save file."""
    with open(path, "rb") as f:
        head = f.read(HEAD_BYTES)
    if head.startswith(b"PK"):
        return "zip", None
    if head.startswith(b"HOI4bin"):
        return "binary", None
    fmt = "text" if head.startswith(b"HOI4txt") else "unknown"
    m = DATE_RE.search(head)
    if not m:
        return fmt, None
    try:
        return fmt, gamehour.hour(m.group(1).decode("ascii"))
    except ValueError:
        return fmt, None


def edit_mark(path):
    """-> the mark of an edited copy ({"found_by": [...], "mark": tail JSON or None}) or None."""
    found = []
    if os.path.basename(path).startswith(EDIT_PREFIX):
        found.append("name")
    if os.path.isfile(path + EDIT_SIDECAR):
        found.append("sidecar")
    tail = None
    try:
        with open(path, "rb") as f:
            f.seek(0, os.SEEK_END)
            f.seek(max(0, f.tell() - TAIL_BYTES))
            for line in reversed(f.read().splitlines()):
                if line.startswith(EDIT_TAIL):
                    try:
                        tail = json.loads(line[len(EDIT_TAIL):].decode("utf-8"))
                    except ValueError:
                        tail = {"unreadable": True}
                    found.append("tail")
                    break
    except OSError:
        pass
    return {"found_by": found, "mark": tail} if found else None


def edited_marks(run_dir):
    """Edited saves a run loaded, from its run marks (test_marks.jsonl lines of hoi4_save_edit)."""
    out = []
    try:
        with open(os.path.join(run_dir, "test_marks.jsonl"), encoding="utf-8") as f:
            for line in f:
                try:
                    m = json.loads(line)
                except ValueError:
                    continue
                if isinstance(m, dict) and m.get("tool") == EDIT_RUN_TOOL:
                    out.append(str((m.get("request") or {}).get("loaded_edited_save") or "?"))
    except OSError:
        pass
    return out


def run_marks(run_dir):
    """Every run mark of a run directory (test_marks.jsonl), counted by tool: {} for a run with none."""
    out = {}
    try:
        with open(os.path.join(run_dir, "test_marks.jsonl"), encoding="utf-8") as f:
            for line in f:
                try:
                    m = json.loads(line)
                except ValueError:
                    out["unreadable"] = out.get("unreadable", 0) + 1
                    continue
                tool = str(m.get("tool") or "?") if isinstance(m, dict) else "?"
                out[tool] = out.get(tool, 0) + 1
    except OSError:
        pass
    return out


def _sha(path):
    h = hashlib.sha256()
    n = 0
    with open(path, "rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
            n += len(chunk)
    return h.hexdigest(), n


def record_saves(conn, session_id, folder, prefix="saves/"):
    """Record every *.hoi4 file of ``folder`` for one session. One transaction -> report dict."""
    if conn.execute("SELECT 1 FROM session WHERE id=?", (session_id,)).fetchone() is None:
        raise KeyError("session %s not found" % session_id)
    names = sorted(n for n in os.listdir(folder) if n.lower().endswith(".hoi4")
                   and os.path.isfile(os.path.join(folder, n)))
    report = {"files": 0, "new": 0, "unchanged": 0, "replaced": 0, "undated": [], "dates": {}, "edited": []}
    conn.execute("BEGIN IMMEDIATE")
    try:
        for name in names:
            path = os.path.join(folder, name)
            rel = prefix + name
            sha, size = _sha(path)
            fmt, h = save_header(path)
            mark = edit_mark(path)
            report["files"] += 1
            if mark:
                report["edited"].append(name)
            old = conn.execute("SELECT id, sha256 FROM source WHERE session_id=? AND path=?",
                               (session_id, rel)).fetchone()
            if old and old[1] == sha:
                report["unchanged"] += 1
                continue
            if old:
                conn.execute("DELETE FROM event WHERE source_id=?", (old[0],))
                conn.execute("DELETE FROM source WHERE id=?", (old[0],))
                report["replaced"] += 1
            else:
                report["new"] += 1
            src = conn.execute("INSERT INTO source(session_id, kind, path, sha256, bytes) VALUES(?,?,?,?,?)",
                               (session_id, "save", rel, sha, size)).lastrowid
            tl = None
            if h is not None:
                row = conn.execute("SELECT id FROM timeline WHERE session_id=? AND first_hour<=? AND last_hour>=? "
                                   "ORDER BY id DESC LIMIT 1", (session_id, h, h)).fetchone()
                tl = row[0] if row else None
                report["dates"][name] = gamehour.text(h)
            else:
                report["undated"].append(name)
            conn.execute("INSERT INTO event(timeline_id, source_id, hour, utc, kind, summary, detail) "
                         "VALUES(?,?,?,?,?,?,?)",
                         (tl, src, h, os.path.getmtime(path), "save.copy", rel,
                          json.dumps(dict({"path": rel, "sha256": sha, "bytes": size, "format": fmt},
                                          **({"edited": mark} if mark else {})),
                                     separators=(",", ":"))))
        if report["edited"]:
            conn.execute("UPDATE session SET clean=0 WHERE id=?", (session_id,))
        conn.execute("COMMIT")
    except BaseException:
        conn.execute("ROLLBACK")
        raise
    return report
