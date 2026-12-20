"""One "are we winning" value per war, from what the player can see (vision review C2/F12, CivBench's progress signal).

    python -m hoi4_live.analytics.war_value RUN [--out RUN/war_value.jsonl]

A war here is the player against one enemy country (the war relation the snapshot lists in wars.per_enemy). Its
value is a number in [-1, 1]: above 0 we are winning, below 0 losing. It is the mean of the components that can
be read on that day, each in [-1, 1], with the inputs of each stated in the row:

  ground     enemy states we control over the states the enemy owns, minus own states the enemy controls over
             the own states (wars.per_enemy[].states_we_control / states_owned; wars.own_states_lost by
             controller; own total = wars.states_controlled + lost)
  surrender  the enemy's surrender progress (0..1: the game's surrender formula over the victory points we hold,
             hoi4_wars; never negative)
  force      (ours - theirs) / (ours + theirs) over the divisions in the player's own battles against that enemy
             (the combat view shows both sides), or over the divisions the map shows next to own land when a
             hoi4_wars enemy count is passed in (`seen`)
  battles    (won - lost) / all of the player's own battles against that enemy, by the battle's `winning` side
  losses     (enemy casualties - own) / (enemy + own), from the war overview (wars.per_enemy casualties)
  supply     the mean supply of the own armies standing in the border states facing that enemy, weighted by their
             divisions there: full supply is 0 and 50 % or less is -1 ((supply / 100 - 1) x 2); it only drags the
             value down, because supply is a condition of winning, not a sign of it (the game's supply penalties
             start below full supply)
  time       the surrender progress against the share of time used toward the plan's date for that enemy's
             defeat (a goals row whose done names capitulated:TAG and has `by`), x 2

Equal weights: no component is known to matter more than another across wars, and each one is the player's own
reading of a separate question (land, the enemy's collapse, the field, the fight, the cost, the supply, the clock).
A component that cannot be read is left out and named in `missing`; the value is None when ground, surrender and
losses are all missing, and while the war has no contact (no state taken or lost, no casualty, no battle, no
surrender progress: an overseas enemy far from the player's land), named "no contact yet". Nothing here reads what the fog hides: every input
is a field the player's interface shows or the player's own country.

Rows: {"date", "day", "war", "value", "trend", "components", "inputs", "missing", "method"}. The monitor writes one
row per war per game day to RUN/war_value.jsonl (the executor, the judge, the stage writer and the post-mortem read
that file); the analytics importer stores it as metric war.value, entity war:TAG.
"""

import argparse
import glob
import json
import math
import os
import re

from . import gamehour

METHOD = "mean of the components read that day, each in [-1, 1], equal weights (module docstring)"
FILE = "war_value.jsonl"
_CAP = re.compile(r"capitulated:([A-Z][A-Z0-9]{2})")


def _num(v):
    if isinstance(v, bool) or not isinstance(v, (int, float)):
        return None
    return float(v)


def _clamp(v):
    return max(-1.0, min(1.0, v))


def _hour(text):
    """'1939.05.19.22', '1939.5.19' or '1939-05-09 03:00' -> raw game hour, else None."""
    if not isinstance(text, str):
        return None
    t = text.strip()
    m = re.match(r"^(\d{3,4})-(\d{1,2})-(\d{1,2})(?:[ T](\d{1,2}):\d{2})?$", t)
    if m:
        hh = int(m.group(4) or 1) or 24
        t = "%s.%s.%s.%d" % (m.group(1), m.group(2), m.group(3), hh)
    try:
        return gamehour.hour(t)
    except ValueError:
        return None


def deadlines(plan):
    """{enemy tag: (by date text, goal id)} from the plan's goals rows whose `done` names capitulated:TAG."""
    out = {}
    for g in (plan or {}).get("goals") or []:
        if not isinstance(g, dict) or not g.get("by"):
            continue
        for tag in _CAP.findall(json.dumps(g.get("done"))):
            out.setdefault(tag, (str(g["by"]), g.get("id")))
    return out


def _front_supply(snap, states):
    """(mean supply %, divisions) of the own armies' divisions standing in `states` (each army's supply_mean
    weighted by its divisions there)."""
    armies = ((snap.get("land") or {}).get("armies") or []) if isinstance(snap.get("land"), dict) else []
    want = {str(s) for s in states}
    pairs = []
    for a in armies:
        if not isinstance(a, dict) or _num(a.get("supply_mean")) is None:
            continue
        there = sum(_num(n) or 0 for st, n in (a.get("states") or {}).items() if str(st) in want)
        if there:
            pairs.append((_num(a["supply_mean"]), there))
    total = sum(d for _s, d in pairs)
    return (sum(s * d for s, d in pairs) / total, int(total)) if total else (None, 0)


def rows(snap, plan=None, seen=None, prev=None):
    """The value of every war the snapshot lists, one row per enemy. `seen` {TAG: enemy divisions the map shows
    next to own land} (hoi4_wars) adds the force component where no battle gives it; `prev` {TAG: last value}
    gives the trend."""
    wars = snap.get("wars") if isinstance(snap.get("wars"), dict) else {}
    per = wars.get("per_enemy") if isinstance(wars.get("per_enemy"), dict) else {}
    date = snap.get("date")
    now = _hour(date)
    if not per or now is None:
        return []
    lost = [x for x in wars.get("own_states_lost") or [] if isinstance(x, dict)]
    own_total = len(wars.get("states_controlled") or []) + len(lost)
    battles = [b for b in ((snap.get("battles") or {}).get("list") or []) if isinstance(b, dict)]
    due = deadlines(plan)
    out = []
    for tag in sorted(per):
        e = per[tag] if isinstance(per[tag], dict) else {}
        if e.get("at_war") is False:
            continue
        comp, inputs, missing = {}, {}, []
        owned, taken = _num(e.get("states_owned")), _num(e.get("states_we_control"))
        lost_to = sum(1 for x in lost if x.get("controller") == tag)
        if owned or own_total:
            g = (taken / owned if owned and taken is not None else 0.0) - (lost_to / own_total if own_total else 0.0)
            comp["ground"] = _clamp(g)
            inputs["ground"] = {"enemy_states_owned": owned, "enemy_states_we_control": taken,
                                "own_states": own_total, "own_states_they_control": lost_to}
        else:
            missing.append("ground")
        sp = _num(e.get("surrender_progress"))
        if sp is not None:
            comp["surrender"] = _clamp(sp)
            inputs["surrender"] = {"enemy_surrender_progress": sp}
        else:
            missing.append("surrender")
        mine = [b for b in battles if tag in (b.get("enemy") or [])]
        ours = sum((_num(b.get("our_engaged")) or 0) + (_num(b.get("our_reserve")) or 0) for b in mine)
        theirs = sum((_num(b.get("their_engaged")) or 0) + (_num(b.get("their_reserve")) or 0) for b in mine)
        border = [b for b in wars.get("borders") or [] if isinstance(b, dict) and b.get("tag") == tag]
        if ours + theirs > 0:
            comp["force"] = _clamp((ours - theirs) / (ours + theirs))
            inputs["force"] = {"source": "own battles (combat view)", "ours": ours, "theirs": theirs}
        elif seen and isinstance(seen.get(tag), (int, float)) and border:
            own_b = sum(_num(b.get("divisions")) or 0 for b in border)
            if own_b + seen[tag] > 0:
                comp["force"] = _clamp((own_b - seen[tag]) / (own_b + seen[tag]))
                inputs["force"] = {"source": "hoi4_wars enemy divisions seen next to own land; own in the border "
                                             "states", "ours": own_b, "theirs": seen[tag]}
        if "force" not in comp:
            missing.append("force")
        if mine:
            won = sum(1 for b in mine if b.get("winning") and b.get("winning") == b.get("we"))
            lost_b = sum(1 for b in mine if b.get("winning") and b.get("winning") != b.get("we"))
            comp["battles"] = _clamp((won - lost_b) / len(mine))
            inputs["battles"] = {"battles": len(mine), "winning": won, "losing": lost_b}
        else:
            missing.append("battles")
        co, ce = _num(e.get("casualties_own")), _num(e.get("casualties_enemy"))
        if co is not None and ce is not None and co + ce > 0:
            comp["losses"] = _clamp((ce - co) / (ce + co))
            inputs["losses"] = {"casualties_own": co, "casualties_enemy": ce}
        else:
            missing.append("losses")
        supply, supply_divs = _front_supply(snap, [st for b in border for st in b.get("own_states") or []])
        if supply is not None:
            comp["supply"] = _clamp(min(0.0, (supply / 100.0 - 1.0) * 2.0))
            inputs["supply"] = {"front_supply_mean_pct": round(supply, 1), "divisions": supply_divs}
        else:
            missing.append("supply")
        started = _hour(e.get("started") or e.get("since"))
        if tag in due and started is not None and sp is not None:
            by = _hour(due[tag][0])
            if by is not None and by > started:
                used = max(0.0, min(1.0, (now - started) / float(by - started)))
                comp["time"] = _clamp((sp - used) * 2.0)
                inputs["time"] = {"goal": due[tag][1], "by": due[tag][0], "war_started": e.get("started") or
                                  e.get("since"), "share_of_time_used": round(used, 3), "surrender_progress": sp}
        if "time" not in comp:
            missing.append("time")
        core = [k for k in ("ground", "surrender", "losses") if k in comp]
        contact = bool(taken or lost_to or mine or (co or 0) + (ce or 0) > 0 or (sp or 0) > 0)
        if not contact:
            missing.append("no contact yet")
        value = round(sum(comp.values()) / len(comp), 3) if core and contact else None
        last = (prev or {}).get(tag)
        trend = None if value is None or last is None else round(value - last, 3)
        out.append({"date": date, "day": gamehour.day_text(now), "war": tag, "value": value, "trend": trend,
                    "components": {k: round(v, 3) for k, v in sorted(comp.items())}, "inputs": inputs,
                    "missing": missing, "method": METHOD})
    return out


class Recorder:
    """Appends one row per war per game day to RUN/war_value.jsonl (the latest snapshot of the day wins in readers:
    `latest` and `series` keep the last row of each day)."""

    def __init__(self, out_dir, plan=None, path=None):
        self.path = path or os.path.join(out_dir, FILE)
        self.plan = plan or {}
        self.last = {}
        self.days = {}
        self.rows = {}   # war -> its last row (what the wakes carry)
        for r in read(self.path):
            self.last[r["war"]] = r.get("value")
            self.days[r["war"]] = r.get("day")
            self.rows[r["war"]] = r

    def snapshot(self, snap, seen=None):
        new = rows(snap, self.plan, seen=seen, prev=self.last)
        written = []
        with open(self.path, "a", encoding="utf-8") as fh:
            for r in new:
                if r["value"] is None and self.days.get(r["war"]) == r["day"]:
                    continue
                fh.write(json.dumps(r, sort_keys=True) + "\n")
                written.append(r)
                self.rows[r["war"]] = r
                if r["value"] is not None:
                    self.last[r["war"]] = r["value"]
                self.days[r["war"]] = r["day"]
        return written


def read(path):
    out = []
    try:
        with open(path, encoding="utf-8") as fh:
            for line in fh:
                try:
                    r = json.loads(line)
                except ValueError:
                    continue
                if isinstance(r, dict) and r.get("war"):
                    out.append(r)
    except OSError:
        pass
    return out


def series(path):
    """{war: [(day, value)]}, the last row of each day."""
    by = {}
    for r in read(path):
        by.setdefault(r["war"], {})[r.get("day")] = r.get("value")
    return {w: sorted(d.items()) for w, d in sorted(by.items())}


def latest(path):
    """{war: the last row}."""
    out = {}
    for r in read(path):
        out[r["war"]] = r
    return out


def from_run(run_dir, out=None):
    """Rebuild RUN/war_value.jsonl from the run's snapshots (RUN/state/*.json), in date order."""
    plan = {}
    try:
        with open(os.path.join(run_dir, "plan.json"), encoding="utf-8") as fh:
            plan = json.load(fh)
    except (OSError, ValueError):
        pass
    path = out or os.path.join(run_dir, FILE)
    if os.path.exists(path):
        os.remove(path)
    rec = Recorder(os.path.dirname(path) or ".", plan, path=path)
    snaps = []
    for f in glob.glob(os.path.join(run_dir, "state", "*.json")):
        try:
            with open(f, encoding="utf-8") as fh:
                s = json.load(fh)
        except (OSError, ValueError):
            continue
        h = _hour(s.get("date"))
        if h is not None:
            snaps.append((h, f, s))
    n = 0
    for _h, _f, s in sorted(snaps, key=lambda x: (x[0], x[1])):
        n += len(rec.snapshot(s))
    return path, n


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("run")
    ap.add_argument("--out", default=None)
    a = ap.parse_args(argv)
    path, n = from_run(a.run, a.out)
    print(json.dumps({"out": path, "rows": n, "latest": {w: r.get("value") for w, r in latest(path).items()}}))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())


LOSING_STEP = 0.1   # the value is told in steps of 0.1: a wake repeats when the step changes (D19), not daily noise


def losing(row):
    """(step, text) when a war value row says the war is being lost (value below 0), else None. The step is the
    value rounded down to LOSING_STEP; the text holds only the step, so a repeat means the standing changed."""
    v = row.get("value") if isinstance(row, dict) else None
    if not isinstance(v, (int, float)) or v >= 0:
        return None
    step = round(math.floor(v / LOSING_STEP) * LOSING_STEP, 1)
    top = round(step + LOSING_STEP, 1)
    below = "0" if top == 0 else f"{top:+.1f}"
    return step, (f"the war with {row['war']} is being lost: its value is below {below} "
                  f"(-1 losing .. +1 winning, from what the player sees)")

