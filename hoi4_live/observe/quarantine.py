"""Quarantine the stored "worked" lessons a lesson audit rejects, and mark the unverifiable ones.

The relearn audit (python -m hoi4_live.observe.relearn, OUT/lesson_audit.json) replays finished runs
with the cause-based issue closes and says, per stored worked lesson of the detector's state
branch, whether the current code still teaches it for each replayed run ("kept") or not
("not_admitted"); lessons whose evidence cites no replayed run cannot be checked.

This command, for one replayed RUN of the audit:

  1. moves every lesson the audit marks not_admitted for RUN from STORE/lessons/ into DEST/ (a new
     folder), unchanged, and writes DEST/MANIFEST.json (id, source and destination path, sha256,
     the runs in its evidence, its confidence and statement, why it was moved);
  2. writes a sidecar SIDECAR (JSON) that marks every lesson citing no replayed run as `unverified`,
     without touching the lesson files.

Dry run by default: it prints what it would do and writes nothing. `--apply` does it; a lesson
already in DEST, a missing lesson file or an existing manifest or sidecar stops it before anything
moves (nothing is overwritten or deleted).

  python -m hoi4_live.observe.quarantine --store STORE --audit AUDIT --run RUN \\
      --dest STORE/quarantine-<date> --sidecar STORE/unverified-<date>.json [--apply]
"""
from __future__ import annotations

import argparse
import datetime
import hashlib
import json
import os
import shutil
import sys


def _sha256(path):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for chunk in iter(lambda: f.read(65536), b""):
            h.update(chunk)
    return h.hexdigest()


def _evidence_runs(path):
    try:
        with open(path, encoding="utf-8") as f:
            le = json.load(f)
    except (OSError, ValueError):
        return None
    return sorted({str(e).split(" ", 1)[0] for e in le.get("evidence") or []
                   if not str(e).startswith("contradicted")})


def bed_rows(store, bed_run, since_path, dest):
    """Lessons a test bed wrote into the shared store (files changed at or after `since_path`, the bed's
    launch.json; a file system with a coarse clock, such as Windows', gives a lesson written in the launch's
    clock tick the same time): those whose whole evidence is the bed move; those it added to are listed as
    touched (their older evidence stays; the file is not edited)."""
    move, touched = [], []
    since = os.path.getmtime(since_path)
    name = os.path.basename(os.path.abspath(bed_run))
    lessons_dir = os.path.join(store, "lessons")
    for fn in sorted(os.listdir(lessons_dir)):
        src = os.path.join(lessons_dir, fn)
        if not fn.endswith(".json") or os.path.getmtime(src) < since:
            continue
        runs = _evidence_runs(src) or []
        row = {"id": fn[:-5], "sha256": _sha256(src), "runs": runs}
        if runs == [name]:
            move.append(dict(row, **{"from": src, "to": os.path.join(dest, fn), "other_runs": [],
                                     "why": f"written only by the test bed {name} (its hand calls and "
                                            f"unmatched closes)"}))
        else:
            touched.append(dict(row, path=src, why=f"evidence added by the test bed {name}; older evidence kept"))
    return move, touched


def plan(store, audit_path, run, dest, sidecar, bed=None):
    """What the command would do: {"move": [...], "unverified": [...], "problems": [...]}."""
    with open(audit_path, encoding="utf-8") as f:
        audit = json.load(f)
    rows = audit.get("lessons") or {}
    replayed = set(((audit.get("summary") or {}).get("runs_rederived") or {}))
    if run not in replayed:
        raise SystemExit(f"run {run!r} was not replayed by this audit (replayed: {sorted(replayed)})")
    lessons_dir = os.path.join(store, "lessons")
    move, unverified, problems = [], [], []
    for lid, row in sorted(rows.items()):
        verdicts = row.get("rederived") or {}
        src = os.path.join(lessons_dir, lid + ".json")
        if verdicts.get(run) == "not_admitted":
            dst = os.path.join(dest, lid + ".json")
            if not os.path.isfile(src):
                problems.append(f"missing lesson file {src}")
                continue
            if os.path.exists(dst):
                problems.append(f"already in the quarantine: {dst}")
                continue
            move.append({"id": lid, "from": src, "to": dst, "sha256": _sha256(src), "runs": row.get("runs") or [],
                         "other_runs": [r for r in row.get("runs") or [] if r != run],
                         "confidence": row.get("confidence"), "status": row.get("status"),
                         "statement": row.get("statement"),
                         "why": f"the cause-based issue closes, replayed over {run}, do not admit it "
                                f"(audit {os.path.abspath(audit_path)})"})
        elif not any(r in replayed for r in row.get("runs") or []):
            if not os.path.isfile(src):
                problems.append(f"missing lesson file {src}")
                continue
            unverified.append({"id": lid, "path": src, "sha256": _sha256(src), "runs": row.get("runs") or [],
                               "confidence": row.get("confidence"),
                               "why": "its evidence cites only runs whose records cannot be replayed"})
    if bed:
        bmove, btouched = bed_rows(store, bed, os.path.join(bed, "launch.json"), dest)
        have = {m["id"] for m in move}
        move += [m for m in bmove if m["id"] not in have]
        unverified += [t for t in btouched if t["id"] not in {u["id"] for u in unverified}]
    if os.path.exists(os.path.join(dest, "MANIFEST.json")):
        problems.append(f"a manifest already exists: {os.path.join(dest, 'MANIFEST.json')}")
    if os.path.exists(sidecar):
        problems.append(f"the sidecar already exists: {sidecar}")
    return {"move": move, "unverified": unverified, "problems": problems}


def apply(p, store, audit_path, run, dest, sidecar):
    if p["problems"]:
        raise SystemExit("not applied:\n  " + "\n  ".join(p["problems"]))
    now = datetime.datetime.now().isoformat(timespec="seconds")
    os.makedirs(dest, exist_ok=True)
    manifest = {"made": now, "store": os.path.abspath(store), "audit": os.path.abspath(audit_path), "run": run,
                "moved": []}
    try:
        for m in p["move"]:
            shutil.move(m["from"], m["to"])
            if _sha256(m["to"]) != m["sha256"]:
                raise RuntimeError(f"checksum changed while moving {m['id']}")
            manifest["moved"].append(m)
    finally:  # whatever moved is listed, so a stop part-way can be undone from the manifest
        with open(os.path.join(dest, "MANIFEST.json"), "w", encoding="utf-8") as f:
            json.dump(manifest, f, ensure_ascii=False, indent=1)
    side = {"made": now, "store": os.path.abspath(store), "audit": os.path.abspath(audit_path),
            "status": "unverified", "lessons": {u["id"]: {k: v for k, v in u.items() if k != "id"}
                                                for u in p["unverified"]}}
    with open(sidecar, "w", encoding="utf-8") as f:
        json.dump(side, f, ensure_ascii=False, indent=1)


def main(argv=None):
    ap = argparse.ArgumentParser(prog="python -m hoi4_live.observe.quarantine", description=__doc__.split("\n")[0])
    ap.add_argument("--store", required=True, help="the lesson store (the folder holding lessons/)")
    ap.add_argument("--audit", required=True, help="lesson_audit.json written by observe.relearn")
    ap.add_argument("--run", required=True, help="the replayed run whose not_admitted lessons move")
    ap.add_argument("--dest", required=True, help="the quarantine folder (new)")
    ap.add_argument("--sidecar", required=True, help="the JSON file marking the unverifiable lessons")
    ap.add_argument("--bed", help="a test bed's run folder that wrote into the store (changes after its launch.json)")
    ap.add_argument("--apply", action="store_true", help="do it (default: dry run, nothing written)")
    a = ap.parse_args(argv)
    if os.path.abspath(a.dest) == os.path.abspath(os.path.join(a.store, "lessons")):
        ap.error("--dest must not be the lessons folder")
    p = plan(a.store, a.audit, a.run, a.dest, a.sidecar, bed=a.bed)
    report = {"mode": "apply" if a.apply else "dry_run", "run": a.run, "would_move" if not a.apply else "moved":
              len(p["move"]), "unverified": len(p["unverified"]), "dest": os.path.abspath(a.dest),
              "sidecar": os.path.abspath(a.sidecar), "problems": p["problems"],
              "move_ids": [m["id"] for m in p["move"]],
              "move_with_evidence_from_other_runs": sum(1 for m in p["move"] if m["other_runs"]),
              "unverified_ids": [u["id"] for u in p["unverified"]],
              "bed_moved_ids": [m["id"] for m in p["move"] if "test bed" in m["why"]],
              "bed_touched_ids": [u["id"] for u in p["unverified"] if "test bed" in u["why"]]}
    if a.apply:
        apply(p, a.store, a.audit, a.run, a.dest, a.sidecar)
    sys.stdout.write(json.dumps(report, ensure_ascii=False, indent=1) + "\n")
    return 1 if p["problems"] else 0


if __name__ == "__main__":
    sys.exit(main())
