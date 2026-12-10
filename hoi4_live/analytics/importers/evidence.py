"""Evidence beside a run: what the run directory itself does not hold, added to an imported session.

``import_evidence(conn, session_id, folder, postmortem=None, checks=None, column=None)`` reads, all optional:

- control reads: ``<folder>/control/*.json``, each ``{"date": {...raw...} | "Y.M.D.H", "wars": hoi4_wars answer}``;
  ``occupied_own_states`` gives the own states another country controls at that hour;
- driver lines: ``<folder>/driver.out`` lines ``PRE|DAY <d>|END {date dict} ... occupied [ids | (id, 'TAG')]``;
- the launcher record: ``<folder>/rlaunch.out`` lines ``reader bins/<name> (<sha16>)`` and ``save <file>``
  (a declared source: the name of the runtime binary before the launcher re-signed its copy);
- a post-mortem folder (``FINDINGS.json``, ``FAULTS.json``, ``LESSONS.json``): verdict, findings, fault classes;
- battles: ``<folder>/day/*battles*.json`` (``{"date", "body": hoi4_battles}``): one ``battle.reading`` per battle
  and reading (province, state, our side, winning, our engaged division ids);
- the checks' own evidence: ``<folder>/checks.json`` (``{name: {result, why, source}}``) as ``check.evidence``;
- a check table (markdown: one row per check, one column per run, cells yes / no / n-a / empty / NEVER):
  the column named ``column`` (its header's first word) becomes one ``check.result`` event per filled cell.

From the control reads and driver lines together (one sorted set of readings) every own state gets its own
``control.lost`` event (the first reading that shows it held by another country; ``detail.after`` is the reading
before, the bound of when it happened) and ``control.retaken`` (the first later reading that no longer shows it);
a state held at the first reading is ``held_at_start``. One transaction; importing the same folder twice for a
session replaces the earlier evidence rows (sources with kind ``evidence:*``). Stdlib only."""

import ast
import glob
import hashlib
import json
import os
import re

from .. import gamehour

DRIVER_LINE = re.compile(r"^(PRE|DAY [0-9.]+|END) (\{.*?\})\s.*?\boccupied (?:\d+ )?(\[.*?\])")
READER_LINE = re.compile(r"reader (?:\S+/)?(\S+) \(([0-9a-f]{8,64})\)")
SAVE_LINE = re.compile(r"\bsave (\S+\.hoi4)\b")
CELLS = {"yes": "yes", "no": "no", "n-a": "n-a", "never": "no"}


def _sha(path):
    h = hashlib.sha256()
    n = 0
    with open(path, "rb") as f:
        for c in iter(lambda: f.read(1 << 20), b""):
            h.update(c)
            n += len(c)
    return h.hexdigest(), n


def _hour(date):
    if isinstance(date, dict):
        raw = date.get("raw")
        if isinstance(raw, int) and not isinstance(raw, bool):
            return raw
        date = date.get("text")
    if isinstance(date, str):
        try:
            return gamehour.hour(date)
        except ValueError:
            return None
    return None


def _ids(items):
    out = set()
    for it in items or []:
        if isinstance(it, dict):
            it = it.get("state_id")
        elif isinstance(it, (list, tuple)) and it:
            it = it[0]
        if isinstance(it, int) and not isinstance(it, bool):
            out.add(it)
    return out


def control_readings(folder):
    """[(hour, set of held own state ids, source file)] from control reads and driver lines, sorted by hour; a
    later file wins at the same hour."""
    by_hour = {}
    for path in sorted(glob.glob(os.path.join(folder, "control", "*.json"))):
        try:
            with open(path, "r", encoding="utf-8") as f:
                doc = json.load(f)
        except (ValueError, OSError):
            continue
        wars = doc.get("wars") if isinstance(doc, dict) else None
        if not isinstance(wars, dict) or "occupied_own_states" not in wars:
            continue
        h = _hour(doc.get("date"))
        if h is not None:
            by_hour[h] = (_ids(wars["occupied_own_states"]), "control/" + os.path.basename(path))
    drv = os.path.join(folder, "driver.out")
    if os.path.isfile(drv):
        with open(drv, "r", encoding="utf-8", errors="replace") as f:
            for line in f:
                m = DRIVER_LINE.match(line)
                if not m:
                    continue
                try:
                    date, held = ast.literal_eval(m.group(2)), ast.literal_eval(m.group(3))
                except (ValueError, SyntaxError):
                    continue
                h = _hour(date)
                if h is not None and h not in by_hour:
                    by_hour[h] = (_ids(held), "driver.out")
    return [(h, s, src) for h, (s, src) in sorted(by_hour.items())]


def control_changes(readings):
    """Per state: {"held_at_start", "lost": [(hour, after_hour)], "retaken": [(hour, after_hour)]}."""
    out = {}
    prev, prev_h = None, None
    for h, held, _src in readings:
        if prev is None:
            for s in held:
                out[s] = {"held_at_start": True, "lost": [], "retaken": []}
        else:
            for s in held - prev:
                out.setdefault(s, {"held_at_start": False, "lost": [], "retaken": []})["lost"].append((h, prev_h))
            for s in prev - held:
                out[s]["retaken"].append((h, prev_h))
        prev, prev_h = held, h
    return out


def read_check_table(path, column):
    """[(check, value)] of one run's column in a markdown check table (header cell's first word == column)."""
    with open(path, "r", encoding="utf-8") as f:
        lines = [ln.rstrip("\n") for ln in f]
    out = []
    head = None
    for ln in lines:
        if not ln.startswith("|"):
            head = None
            continue
        cells = [c.strip() for c in ln.strip().strip("|").split("|")]
        if head is None:
            head = cells
            continue
        if set("".join(cells)) <= set("-: "):
            continue
        idx = [i for i, c in enumerate(head) if c.split(" ")[0] == column]
        if len(idx) != 1 or len(cells) != len(head):
            continue
        v = cells[idx[0]].lower()
        if v in CELLS:
            out.append((cells[0], CELLS[v]))
    return out


def import_evidence(conn, session_id, folder=None, postmortem=None, checks=None, column=None):
    if conn.execute("SELECT 1 FROM session WHERE id=?", (session_id,)).fetchone() is None:
        raise KeyError("session %s not found" % session_id)
    report = {"readings": 0, "states": {}, "binary": None, "bed": None, "postmortem": None, "checks": 0,
              "battles": 0, "check_evidence": 0}
    conn.execute("BEGIN IMMEDIATE")
    try:
        old = [r[0] for r in conn.execute("SELECT id FROM source WHERE session_id=? AND kind LIKE 'evidence:%'",
                                          (session_id,))]
        for sid in old:
            conn.execute("DELETE FROM event WHERE source_id=?", (sid,))
            conn.execute("DELETE FROM source WHERE id=?", (sid,))

        def source(kind, rel, path):
            sha, n = _sha(path)
            return conn.execute("INSERT INTO source(session_id, kind, path, sha256, bytes) VALUES(?,?,?,?,?)",
                                (session_id, "evidence:" + kind, rel, sha, n)).lastrowid

        def event(src, hour, kind, summary, detail):
            conn.execute("INSERT INTO event(timeline_id, source_id, hour, utc, kind, summary, detail) "
                         "VALUES(NULL,?,?,NULL,?,?,?)",
                         (src, hour, kind, summary, json.dumps(detail, separators=(",", ":"), sort_keys=True)))

        if folder:
            readings = control_readings(folder)
            report["readings"] = len(readings)
            if readings:
                files = sorted({src for _h, _s, src in readings})
                digest = hashlib.sha256()
                for rel in files:
                    digest.update(_sha(os.path.join(folder, rel))[0].encode("ascii"))
                src = conn.execute("INSERT INTO source(session_id, kind, path, sha256, bytes) VALUES(?,?,?,?,?)",
                                   (session_id, "evidence:control", "control/+driver.out", digest.hexdigest(),
                                    len(readings))).lastrowid
                first = readings[0][0]
                for h, held, rel in readings:
                    event(src, h, "control.reading", "held %s" % (sorted(held) or "-"),
                          {"held": sorted(held), "file": rel})
                for s, ch in sorted(control_changes(readings).items()):
                    if ch["held_at_start"]:
                        event(src, first, "control.held_at_start", "state %d" % s, {"state": s})
                    for h, after in ch["lost"]:
                        event(src, h, "control.lost", "state %d" % s, {"state": s, "after": after})
                    for h, after in ch["retaken"]:
                        event(src, h, "control.retaken", "state %d" % s, {"state": s, "after": after})
                    report["states"][s] = {
                        "held_at_start": ch["held_at_start"],
                        "lost": [gamehour.text(h) for h, _a in ch["lost"]],
                        "retaken": [gamehour.text(h) for h, _a in ch["retaken"]]}
            # battles read once per game day (day/d*_battles.json: {"date", "body": hoi4_battles answer})
            bfiles = sorted(glob.glob(os.path.join(folder, "day", "*battles*.json")))
            nb = 0
            for path in bfiles:
                try:
                    with open(path, "r", encoding="utf-8") as f:
                        doc = json.load(f)
                except (ValueError, OSError):
                    continue
                body = doc.get("body") if isinstance(doc, dict) else None
                h = _hour(doc.get("date")) if isinstance(doc, dict) else None
                if not isinstance(body, dict) or h is None:
                    continue
                src = source("battles", "day/" + os.path.basename(path), path)
                for b in body.get("list") or []:
                    if not isinstance(b, dict):
                        continue
                    side = b.get("our_side")
                    ours = b.get(side) if side in ("attacker", "defender") else None
                    theirs = b.get("defender" if side == "attacker" else "attacker") if ours else None
                    det = {"battle": b.get("id"), "province": b.get("province"), "state": b.get("state"),
                           "our_side": side, "winning": b.get("winning"), "hours": b.get("hours"),
                           "our_ids": (ours or {}).get("engaged_ids") or [],
                           "our_divisions": (ours or {}).get("divisions"),
                           "their_divisions": (theirs or {}).get("divisions"),
                           "file": "day/" + os.path.basename(path)}
                    won = None if side is None or b.get("winning") is None else (b.get("winning") == side)
                    event(src, h, "battle.reading", "%s %s %s" % (b.get("province"), side,
                                                                 {True: "winning", False: "losing"}.get(won, "?")),
                          det)
                    nb += 1
            report["battles"] = nb
            # the checks' own evidence (checks.json: {name: {result, why, source}})
            cj = os.path.join(folder, "checks.json")
            if os.path.isfile(cj):
                try:
                    with open(cj, "r", encoding="utf-8") as f:
                        doc = json.load(f)
                except ValueError:
                    doc = None
                if isinstance(doc, dict):
                    src = source("check_evidence", "checks.json", cj)
                    for name, v in sorted(doc.items()):
                        if isinstance(v, dict):
                            event(src, None, "check.evidence", "%s %s" % (v.get("result"), name),
                                  {"check": name, "result": v.get("result"), "why": v.get("why"),
                                   "source": v.get("source")})
                    report["check_evidence"] = len(doc)
            rl = os.path.join(folder, "rlaunch.out")
            if os.path.isfile(rl):
                with open(rl, "r", encoding="utf-8", errors="replace") as f:
                    text = f.read()
                src = source("launcher", "rlaunch.out", rl)
                m = READER_LINE.search(text)
                if m:
                    report["binary"] = {"name": m.group(1), "sha256_prefix": m.group(2)}
                    event(src, None, "launch.binary", m.group(1), report["binary"])
                m = SAVE_LINE.search(text)
                if m:
                    report["bed"] = m.group(1)
                    event(src, None, "launch.save", m.group(1), {"save": m.group(1)})

        if postmortem:
            fnd = os.path.join(postmortem, "FINDINGS.json")
            if os.path.isfile(fnd):
                with open(fnd, "r", encoding="utf-8") as f:
                    doc = json.load(f)
                src = source("postmortem", "FINDINGS.json", fnd)
                end = doc.get("end") if isinstance(doc.get("end"), dict) else {}
                event(src, None, "postmortem.end", "%s %s" % (end.get("cause"), end.get("class")), end)
                for x in doc.get("findings") or []:
                    if isinstance(x, dict):
                        event(src, None, "postmortem.finding", "%s %s" % (x.get("severity"), x.get("kind")), x)
                report["postmortem"] = {"end": end.get("cause"), "class": end.get("class"),
                                        "findings": len(doc.get("findings") or [])}
            flt = os.path.join(postmortem, "FAULTS.json")
            if os.path.isfile(flt):
                with open(flt, "r", encoding="utf-8") as f:
                    doc = json.load(f)
                src = source("postmortem", "FAULTS.json", flt)
                counts = doc.get("counts") if isinstance(doc.get("counts"), dict) else {}
                for cls, n in sorted(counts.items()):
                    if isinstance(n, int) and n:
                        event(src, None, "postmortem.fault_class", cls, {"class": cls, "count": n})
                for x in doc.get("rows") or []:
                    if isinstance(x, dict):
                        event(src, _hour(x.get("date")), "postmortem.fault", "%s %s" % (x.get("class"), x.get("what")),
                              x)
                if report["postmortem"] is not None:
                    report["postmortem"]["fault_classes"] = {k: v for k, v in counts.items() if v}
            les = os.path.join(postmortem, "LESSONS.json")
            if os.path.isfile(les):
                with open(les, "r", encoding="utf-8") as f:
                    doc = json.load(f)
                src = source("postmortem", "LESSONS.json", les)
                for x in doc.get("admitted") or []:
                    if isinstance(x, dict):
                        event(src, _hour(x.get("date")), "postmortem.lesson", str(x.get("lesson")), x)

        if checks and column:
            rows = read_check_table(checks, column)
            if rows:
                src = source("checks", os.path.basename(checks) + "#" + column, checks)
                for name, value in rows:
                    event(src, None, "check.result", "%s %s" % (value, name), {"check": name, "value": value})
            report["checks"] = len(rows)
        conn.execute("COMMIT")
    except BaseException:
        conn.execute("ROLLBACK")
        raise
    return report
