#!/usr/bin/env python3
"""Refresh the plan fixtures the pool owners' replays run on (native/src/owner_fixtures).

Usage: python3 scripts/refresh_owner_plan_fixtures.py FULL_PLAN.json SKELETON_PLAN.json

The two plans are the battery's: a full campaign plan and a targets-only skeleton. Free text
(why, note, comment, description, reason) and the strategist's bookkeeping keys are dropped: the executor never reads it, and the
fixtures carry data only. The output is stable (sorted keys) so a refresh diffs cleanly.
"""
import json
import pathlib
import re
import sys

TEXT = {"why", "note", "notes", "comment", "_comment", "description", "reason"}
# the underscore keys the executor reads; every other one (coverage, route provenance) is the
# strategist's bookkeeping and stays out
KEEP = {"_targets", "_layout", "_weights", "_meta", "_validator", "_rules", "_formations", "_fair",
        "_waiting_family", "_run_spec"}
OUT = pathlib.Path(__file__).resolve().parent.parent / "native" / "src" / "owner_fixtures"


# keys whose strings the executor judges as predicates: kept, unless they carry a working note
PRED = {"when", "must", "all", "any", "not", "until", "switch_when", "by_condition", "if", "unless",
        "resume_when", "only_if"}
NOTE = re.compile(r"\b(e\d{3}|g\d{2}[a-z]|s\d{3}[a-z]|bu\d+|seat|bed|live|builder|engineer|NOTES|owner)\b|/", re.I)


def prose(x):
    return isinstance(x, str) and " " in x and len(x) > 30


def strip(v, key=None):
    if isinstance(v, dict):
        out = {}
        for k, x in v.items():
            if isinstance(x, str) and (k in TEXT or k.endswith("_why") or (k not in PRED and (prose(x) or NOTE.search(x)))):
                continue
            out[k] = strip(x, k)
        return out
    if isinstance(v, list):
        return [x for x in (strip(x, key) for x in v)
                if not (key not in PRED and isinstance(x, str) and (prose(x) or NOTE.search(x)))]
    if isinstance(v, str) and key in PRED and NOTE.search(v):
        # a note where a predicate stands stays unreadable, never true
        return "unread:note"
    return v


def main(argv):
    if len(argv) != 3:
        print(__doc__, file=sys.stderr)
        return 2
    OUT.mkdir(parents=True, exist_ok=True)
    for src, name in ((argv[1], "plan_full.json"), (argv[2], "plan_skeleton.json")):
        raw = json.loads(pathlib.Path(src).read_text())
        plan = strip({k: v for k, v in raw.items() if not k.startswith("_") or k in KEEP})
        (OUT / name).write_text(json.dumps(plan, sort_keys=True, ensure_ascii=False, separators=(",", ":")) + "\n")
        print(f"{name}: {(OUT / name).stat().st_size} bytes")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
