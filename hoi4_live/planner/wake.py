"""Whether an update needs the strong model: decisions wake it, the calendar almost never does.

A rehearsal record: 115 model calls, 79 answered with no ops; of the 40 fired only by the calendar (a checkpoint date
come, the schedule) 33 changed nothing and the 7 with ops were all refused. The executor already judges a checkpoint
on its date (met, or missed with the failed conditions), so a model call on the date alone repeats a computed answer.

The cheap tier is computed (no model): it classifies the update's triggers into decision events and decides.
  decision events (the strong model is asked):
    * an urgent fact (triggers.URGENT: a war changed, a state lost, a regime change, a refused plan key, a failing
      operation, a broken assumption, a person's directive) - always;
    * a plan checkpoint missed on a war condition (at war, capitulated, controls, surrender) - always;
    * any other event (a goal at risk, a contingency, a missed expectation, a deviation, a low horizon, blocked orders,
      a missed economic checkpoint family, an open standing gap) - when its signature is new or changed, or the last
      answer to it is older than REASK_DAYS and did not close it;
  not a decision (no call; the computed default is in force):
    * a checkpoint that only came due (the executor found nothing missed) or a malformed one (no id);
    * the schedule, unless the model has not been asked for IDLE_DAYS game days (the rare idle fallback).
An open standing gap (computed from the packet: political power idle above the cap with enabled decisions unplanned)
is a decision event of its own, re-asked on the same rule, so a calendar trigger beside it is not what wakes the
model.
"""

import re

from . import triggers as tg

REASK_DAYS = 60     # game days before an unanswered (not closed) event with the same signature is asked again
IDLE_DAYS = 180     # game days without any model call before the schedule asks once (the idle fallback)
WAR_ATOMS = ("at_war", "capitulated", "controls", "surrender", "war_with", "occupied", "front", "landed")
TIME_KINDS = ("schedule", "checkpoint_due")


def fresh_memory():
    return {"asked": {}, "last_call": None}


def _family(text):
    """A checkpoint family: the id without its numbers (quarterly rows of one target are one family)."""
    return re.sub(r"[\d_]+$", "", re.sub(r"\d+", "", str(text or ""))).strip("_") or str(text)


def _ckpt(t):
    ev = t.get("evidence") or {}
    cid = ev.get("checkpoint")
    if cid in (None, "None", ""):
        m = re.match(r"checkpoint (\S+)", str(t.get("why") or ""))
        cid = m.group(1) if m else None
    return None if cid in (None, "None") else cid


def classify(triggers, packet=None):
    """[(signature, reason, strength)] of the decision events in an update; strength "always" or "event"."""
    out = []
    for t in triggers or []:
        kind = t.get("kind") or str(t.get("id", "")).split(":")[0]
        why = str(t.get("why") or "")
        if kind in tg.URGENT:
            out.append(("%s:%s" % (kind, t.get("id")), "urgent: %s" % kind, "always"))
        elif kind == "checkpoint_due":
            cid = _ckpt(t)
            missed = "missed" in why or (t.get("evidence") or {}).get("failed")
            if not cid or not missed:
                continue
            failed = why.split("missed:", 1)[-1] + " " + str((t.get("evidence") or {}).get("failed") or "")
            if any(a in failed for a in WAR_ATOMS):
                out.append(("checkpoint:%s" % cid, "checkpoint %s missed on a war condition" % cid, "always"))
            elif "focus" not in failed.split(":")[0]:
                # a missed economic target: the computed adapt moves the dates with the measured drift; the model is
                # asked when the same family is missed again (the plan is not converging)
                out.append(("checkpoint:%s" % _family(cid), "target missed again: %s" % cid, "repeat"))
        elif kind == "schedule":
            continue
        else:
            base = str(t.get("id") or kind).split(" {")[0][:80]
            out.append((base, "%s: %s" % (kind, why[:80]), "event"))
    pol = (packet or {}).get("politics") or {}
    if pol.get("over_cap") and pol.get("decisions_unplanned"):
        out.append(("gap:politics_idle", "open gap: political power idle above the cap with %d decisions unplanned"
                    % len(pol["decisions_unplanned"]), "event"))
    return out


def decide(triggers, day, memory, packet=None):
    """(call, why, events): whether the strong model is asked for this update."""
    events = classify(triggers, packet)
    asked = memory.setdefault("asked", {})
    due = []
    misses = memory.setdefault("misses", {})
    for sig, reason, strength in events:
        last = asked.get(sig)
        if strength == "repeat":
            misses[sig] = misses.get(sig, 0) + 1
            if misses[sig] < 2:
                continue
        # a target the model already saw missed: asked again after IDLE_DAYS, doubling each time it was asked and
        # stayed open (an answer that does not close it loses value with every repeat)
        window = IDLE_DAYS * 2 ** max(0, (last or {}).get("times", 1) - 1) if strength == "repeat" else REASK_DAYS
        # an applied answer closed it: firing again is a new instance; an answer that changed nothing leaves it open
        if strength == "always" or last is None or last.get("closed") or day is None or day - last.get("day", -10 ** 9) >= window \
                or last.get("closed") is False and last.get("changed"):
            due.append((sig, reason))
    if due:
        return True, "decision: " + "; ".join(r for _s, r in due[:4]), [s for s, _r in due]
    kinds = {t.get("kind") or str(t.get("id", "")).split(":")[0] for t in triggers or []}
    last_call = memory.get("last_call")
    if "schedule" in kinds and (last_call is None or day is None or day - last_call >= IDLE_DAYS):
        return True, "idle fallback: no model call for %s game days" % (
            "ever" if last_call is None or day is None else day - last_call), ["schedule"]
    if events:
        return False, "no new decision: %s answered within %d days" % (
            ", ".join(s for s, _r, _x in events[:3]), REASK_DAYS), []
    return False, "no decision: %s only (computed)" % ", ".join(sorted(kinds) or ["nothing"]), []


def called(memory, day, events, closed=None):
    """Record a model call on these event signatures; closed=True when its answer was applied."""
    memory["last_call"] = day
    for sig in events:
        prev = memory.setdefault("asked", {}).get(sig) or {}
        memory["asked"][sig] = {"day": day, "closed": closed, "times": 1 if closed else prev.get("times", 0) + 1}


def time_only(triggers):
    kinds = {t.get("kind") or str(t.get("id", "")).split(":")[0] for t in triggers or []}
    return bool(kinds) and kinds <= set(TIME_KINDS)
