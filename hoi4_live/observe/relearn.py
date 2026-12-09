"""Re-derive a run's lessons with the current issue pipeline, and audit the stored ones.

The lessons written before issue closes needed a cause (closure.py, class C4) took every
disappearance of an issue as a fix and credited any order of the owning lane: a state lost to the
enemy taught "<code>_worked". This command never edits or deletes the old store. It

  1. replays the monitor over each finished RUN (the same code as `observe.py monitor`: files only,
     no model, nothing on a key) into OUT/<run>/ with a fresh lesson store OUT/learned/;
  2. audits the old store: every "worked" lesson of the detector's state branch (outcome worked,
     source detector, no executor advice) with the runs in its evidence, and for each re-derived
     run whether the current code still teaches it ("kept") or not ("not_admitted");
  3. writes OUT/lesson_audit.json and prints the counts.

  python -m hoi4_live.observe.relearn --store OLD_STORE --out OUT RUN [RUN ...]

OLD_STORE is the folder that holds lessons/ (the store of the runs, normally `learned/` beside
them). OUT should be a new folder beside it.
"""
from __future__ import annotations

import argparse
import contextlib
import json
import os
import sys

from .lessons import LessonStore


def suspect_lessons(store):
    """The old store's worked lessons of the detector's state branch: id -> runs in its evidence."""
    out = {}
    for le in LessonStore(store).all():
        if le.get("outcome") != "worked" or le.get("source") != "detector" or le.get("executor"):
            continue
        runs = []
        for e in le.get("evidence") or []:
            e = str(e)
            if e.startswith("contradicted"):
                continue
            r = e.split(" ", 1)[0]
            if r and r not in runs:
                runs.append(r)
        out[le["id"]] = {"runs": runs, "confidence": le.get("confidence"), "status": le.get("status"),
                         "statement": le.get("statement")}
    return out


def rederive(run_dir, out_dir, new_store):
    """Replay the monitor over one finished run with the current code; returns its issue events."""
    from .monitor import Monitor
    name = os.path.basename(os.path.abspath(run_dir))
    out = os.path.join(out_dir, name)
    if os.path.exists(os.path.join(out, "issues.jsonl")):
        os.remove(os.path.join(out, "issues.jsonl"))
    mon = Monitor(run_dir, out, replay=True, store=new_store)
    with contextlib.redirect_stdout(sys.stderr):  # the monitor's judge lines; stdout is the summary
        return name, mon.replay()


def audit(old_store, out_dir, runs):
    new_store = os.path.join(out_dir, "learned")
    os.makedirs(out_dir, exist_ok=True)
    derived = {}
    for run in runs:
        name, events = rederive(run, out_dir, new_store)
        closes = {}
        for e in events:
            if e.get("event") in ("resolved", "failed", "ended_unknown"):
                closes[e["event"]] = closes.get(e["event"], 0) + 1
        worked = sorted({e["lesson"] for e in events if e.get("event") == "lesson" and e.get("outcome") == "worked"})
        derived[name] = {"closes": closes, "worked_lessons": worked}
    old = suspect_lessons(old_store)
    rows = {}
    for lid, row in sorted(old.items()):
        verdicts = {r: ("kept" if lid in derived[r]["worked_lessons"] else "not_admitted")
                    for r in row["runs"] if r in derived}
        rows[lid] = dict(row, rederived=verdicts)
    summary = {
        "old_store": os.path.abspath(old_store), "new_store": os.path.abspath(new_store),
        "suspect_worked_lessons": len(rows),
        "runs_rederived": {r: dict(d, worked_lessons=len(d["worked_lessons"])) for r, d in derived.items()},
        "per_run": {},
    }
    for r in derived:
        mine = [lid for lid, row in rows.items() if r in row["rederived"]]
        bad = [lid for lid in mine if rows[lid]["rederived"][r] == "not_admitted"]
        summary["per_run"][r] = {"worked_lessons_with_this_run_in_evidence": len(mine),
                                 "not_admitted_by_the_current_code": len(bad), "not_admitted": bad,
                                 "kept": [lid for lid in mine if lid not in bad]}
    only_unverified = [lid for lid, row in rows.items() if not row["rederived"]]
    summary["unverified_no_records_replayed"] = len(only_unverified)
    with open(os.path.join(out_dir, "lesson_audit.json"), "w", encoding="utf-8") as f:
        json.dump({"summary": summary, "lessons": rows}, f, ensure_ascii=False, indent=1)
    return summary


def main(argv=None):
    ap = argparse.ArgumentParser(prog="python -m hoi4_live.observe.relearn", description=__doc__.split("\n")[0])
    ap.add_argument("--store", required=True, help="the old lesson store (the folder holding lessons/)")
    ap.add_argument("--out", required=True, help="a new folder for the re-derived store and the audit")
    ap.add_argument("runs", nargs="+", help="finished run folders to replay")
    a = ap.parse_args(argv)
    if os.path.abspath(a.out) == os.path.abspath(a.store):
        ap.error("--out must not be the old store")
    s = audit(a.store, a.out, a.runs)
    out = {k: v for k, v in s.items() if k != "per_run"}
    out["per_run"] = {r: {k: v for k, v in d.items() if k not in ("not_admitted", "kept")}
                      for r, d in s["per_run"].items()}
    sys.stdout.write(json.dumps(out, indent=1) + "\n")
    return 0


if __name__ == "__main__":
    sys.exit(main())
