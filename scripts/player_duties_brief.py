#!/usr/bin/env python3
"""The player brief's duties section, written from the executor's responder table.

The executor writes RUN/responders.json (plan_oblige.rs `responder_table`): for each class of
real problem the steps it runs and when, who runs each step, what happens at the end if nobody
acts, and how the effect is measured. This script turns that table into the brief section
"Your duties and what the executor does without you", so the player brief never drifts from
what the executor really does.

Usage:
  python3 scripts/player_duties_brief.py RUN/responders.json            # section to stdout
  python3 scripts/player_duties_brief.py RUN/responders.json --append BRIEF   # append to BRIEF

Pure: reads one JSON file, writes text. No game, no model, no network.
"""
import argparse
import json
import sys

TITLE = "## Your duties and what the executor does without you"

DUE = {
    "at_first_sight": "at once, when the monitor first sees it",
    "one_deadline_after_previous": "one deadline after the previous step",
    "one_deadline_after_first_sight": "one deadline after it is first seen",
}


def _due(word):
    return DUE.get(word, word.replace("_", " ") if word else "")


def _who(runs):
    return {"executor": "the executor", "player": "you", "planner": "the planner"}.get(runs, runs or "")


def _measure(m):
    if not isinstance(m, dict):
        return "not measured"
    if m.get("measured") == "none":
        return "not measured: " + str(m.get("why", "no number the game state shows"))
    parts = []
    if m.get("by"):
        parts.append(str(m["by"]))
    if m.get("better"):
        parts.append(str(m["better"]) + " is better")
    if m.get("read"):
        parts.append("read from " + str(m["read"]))
    return ", ".join(parts) if parts else "measured"


def _steps(steps):
    out = []
    for s in steps or []:
        out.append(
            "   {}. {} ({}; {})".format(
                int(s.get("step", len(out))) + 1,
                s.get("does", ""),
                _who(s.get("runs")),
                _due(s.get("due")),
            )
        )
    return out


def section(table):
    """The brief section (a string) for a responder table (a dict as responders.json holds)."""
    lines = [TITLE, ""]
    if table.get("obliged_off"):
        lines.append(
            "Obliged duties are off in this plan (obliged.off): every real problem waits for you."
        )
        return "\n".join(lines) + "\n"
    days = table.get("deadline_days") or {}
    lines.append(
        "A real problem the monitor raises is a duty. If you do nothing, the executor runs the "
        "steps below on its own; each later step comes one deadline after the one before "
        "(high: {} days, medium: {} days, unless the monitor's row names its own). You may act "
        "first: a step you made unnecessary is not run.".format(days.get("high", "?"), days.get("medium", "?"))
    )
    lines.append("")
    for c in table.get("classes") or []:
        name = c.get("class", "?")
        lines.append("- **{}** (first step {})".format(name, _due(c.get("first_step"))))
        lines.extend(_steps(c.get("steps")))
        end = c.get("end_default") or {}
        if end:
            lines.append(
                "   Without you, at the end: {} ({}){}.".format(
                    end.get("does", ""),
                    _who(end.get("runs")),
                    ", repeated while the problem stays" if c.get("repeats_last") else "",
                )
            )
        lines.append("   Effect: " + _measure(c.get("measured")) + ".")
    other = table.get("other")
    if isinstance(other, dict) and other.get("steps"):
        lines.append("- **any other real problem** (first step {})".format(_due(other.get("first_step"))))
        lines.extend(_steps(other.get("steps")))
        end = other.get("end_default") or {}
        if end:
            lines.append("   Without you, at the end: {} ({}).".format(end.get("does", ""), _who(end.get("runs"))))
    if table.get("idle"):
        lines.append("- Idle capacity: " + str(table["idle"]) + ".")
    if table.get("low"):
        lines.append("- Low severity: " + str(table["low"]) + ".")
    return "\n".join(lines) + "\n"


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("responders", help="RUN/responders.json")
    ap.add_argument("--append", metavar="BRIEF", help="append the section to this brief file")
    args = ap.parse_args(argv)
    with open(args.responders, encoding="utf-8") as f:
        text = section(json.load(f))
    if args.append:
        with open(args.append, "a", encoding="utf-8") as f:
            f.write("\n" + text)
    else:
        sys.stdout.write(text)
    return 0


if __name__ == "__main__":
    sys.exit(main())
