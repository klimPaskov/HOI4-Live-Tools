#!/usr/bin/env python3
"""List the prose numbers of a plan that its rows contradict, or render its [rows ...] blocks from the rows.

Usage:
    plan_prose.py PLAN.json [--game-dir DIR] [--write OUT.json]

A plan's why/intent/note text quotes numbers the rows own (a template's width and battalions, a production
line's factories on a date, an air wing's size). The rows are the one source of truth: prose that needs such a
number carries a block [rows KEY: ...] (KEY = template:<name>, line:<equipment family>@<date>, wings), and
--write renders every block from the rows. Without --write the script lists every mismatch (rule
plan.prose_numbers, scripts/hoi4facts/prose_numbers.py) and exits 1 when there is one. Widths come from the game's
common/units (--game-dir, else HOI4_DIR); without game files the widths are not checked.
Stdlib only, Python 3.9+.
"""
import argparse
import json
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

from hoi4facts import prose_numbers  # noqa: E402


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("plan")
    ap.add_argument("--game-dir", default=os.environ.get("HOI4_DIR"))
    ap.add_argument("--write", metavar="OUT", help="write the plan with every [rows ...] block rendered")
    args = ap.parse_args(argv)
    with open(args.plan, encoding="utf-8") as fh:
        plan = json.load(fh)
    widths = None
    if args.game_dir and os.path.isdir(args.game_dir):
        from hoi4facts.game import Game
        widths = prose_numbers.unit_widths_of(Game(args.game_dir))
    else:
        print("note: no game files: template widths are not checked", file=sys.stderr)
    if args.write:
        n = prose_numbers.regenerate(plan, widths)
        with open(args.write, "w", encoding="utf-8") as fh:
            json.dump(plan, fh, ensure_ascii=False, indent=1)
        print(f"{n} block(s) rendered -> {args.write}")
    found = prose_numbers.findings(plan, widths)
    for where, msg in found:
        print(f"mismatch {where}: {msg}")
    print(f"{len(found)} prose/row mismatch(es)")
    return 1 if found else 0


if __name__ == "__main__":
    sys.exit(main())
