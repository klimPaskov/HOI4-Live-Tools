"""Model use per wall hour of play, spent by value and urgency, and the record the run report reads.

`decide(triggers, escalated)` says whether a model call runs now and why not (stream 2, 11 Dec: a flat ceiling of
6 calls an hour skipped 53 of 108 updates, war changes among them, and silenced the planner for an hour at a time):
  * an urgent fact (a war, a lost state, a changed government, a plan key the game refused, an idle slot, a failing
    operation, a goal that became impossible) always gets its call;
  * any other update is answered while the hour's use (the largest of calls, model seconds and tokens against the
    limits) is under the share its value earns: value 6+ up to 150% of the limits, 4-5 up to 100%, 3 up to 75%,
    lower up to 50%;
  * a skipped update says why in numbers and when that value is answered again; its triggers are carried into the
    next update (update.Updater), and the computed default has gone in already.
`allow(escalated, critical)` is the older call-ceiling check, kept for its callers. `record(...)` adds one finished
call. The window is a rolling hour of wall time.
"""

import time

DEFAULTS = {"max_calls": 30, "max_seconds": 2400, "max_tokens": 1500000, "max_escalations": 4, "window": 3600}
# The share of the hour's limits an update of a value may use (decide); urgent updates are never refused.
SHARES = ((6, 1.5), (4, 1.0), (3, 0.75), (0, 0.5))


class Budget:
    def __init__(self, clock=time.time, **limits):
        self.clock = clock
        self.limits = dict(DEFAULTS, **{k: v for k, v in limits.items() if v is not None})
        self.calls = []
        self.started = clock()

    def _window(self):
        since = self.clock() - self.limits["window"]
        return [c for c in self.calls if c["t"] >= since]

    def allow(self, escalated=False, critical=False):
        """(True, "") or (False, why). A critical update (a failing operation, a checkpoint, a war change) is
        never refused for the call ceiling while calls of the window went to cheaper updates (J3b: six calls on
        blocked orders and checkpoint notes in the first minutes held every war update of the leg): it may use
        the calls the cheaper ones took, once each."""
        w = self._window()
        if len(w) >= self.limits["max_calls"]:
            cheap = sum(1 for c in w if not c.get("critical"))
            dear = sum(1 for c in w if c.get("critical"))
            if not critical or dear >= cheap:
                return False, "%d model calls in the last hour (ceiling %d)" % (len(w), self.limits["max_calls"])
            return True, ""
        secs = sum(c["seconds"] for c in w)
        if secs >= self.limits["max_seconds"]:
            return False, "%.0f s of model time in the last hour (ceiling %d)" % (secs, self.limits["max_seconds"])
        tokens = sum(c["tokens"] for c in w)
        if tokens >= self.limits["max_tokens"]:
            return False, "%d tokens in the last hour (ceiling %d)" % (tokens, self.limits["max_tokens"])
        if escalated and sum(1 for c in w if c["escalated"]) >= self.limits["max_escalations"]:
            return False, "%d escalations in the last hour (ceiling %d)" % (
                self.limits["max_escalations"], self.limits["max_escalations"])
        return True, ""

    def usage(self):
        """(fraction, what): the hour's use against the limits, the largest of calls, seconds and tokens."""
        w = self._window()

        def frac(used, limit):
            return used / float(limit) if limit else (float("inf") if used or not limit else 0.0)
        parts = [(frac(len(w), self.limits["max_calls"]), "%d of %d calls" % (len(w), self.limits["max_calls"])),
                 (frac(sum(c["seconds"] for c in w), self.limits["max_seconds"]),
                  "%.0f of %d model seconds" % (sum(c["seconds"] for c in w), self.limits["max_seconds"])),
                 (frac(sum(c["tokens"] for c in w), self.limits["max_tokens"]),
                  "%d of %d tokens" % (sum(c["tokens"] for c in w), self.limits["max_tokens"]))]
        return max(parts, key=lambda p: p[0])

    def decide(self, triggers, escalated=False):
        """(allowed, why, info): whether this update's model call runs now, by the value and urgency of its
        triggers (triggers.value / triggers.urgent). info carries value, urgent, use and the share for the record."""
        from . import triggers as tg
        value = tg.value(triggers)
        urgent = tg.urgent_kinds(triggers)
        use, what = self.usage()
        share = next(s for v, s in SHARES if value >= v)
        info = {"value": value, "urgent": urgent, "use": round(use, 3), "use_what": what, "share": share}
        if urgent:
            return True, "urgent: %s" % ", ".join(urgent), info
        if use >= share:
            w = self._window()
            nxt = min(c["t"] for c in w) + self.limits["window"] if w else self.clock()
            info["next_at"] = round(nxt, 1)
            return False, ("value %d (%s): the hour's model use is %.0f%% (%s), this value is answered below %.0f%%; "
                           "the next answer for it in about %d min; the default went in, the triggers wait for the "
                           "next update" % (value, ", ".join(sorted({t.get("kind") or "?" for t in triggers or []})),
                                            use * 100, what, share * 100, max(0, (nxt - self.clock()) / 60.0))), info
        if escalated and value < 6:
            w = self._window()
            if sum(1 for c in w if c["escalated"]) >= self.limits["max_escalations"]:
                return False, "value %d: %d escalations in the last hour (limit %d for updates under value 6)" % (
                    value, self.limits["max_escalations"], self.limits["max_escalations"]), info
        return True, "value %d at %.0f%% of the hour (%s)" % (value, use * 100, what), info

    def record(self, seconds, tokens=0, escalated=False, role=None, ok=True, critical=False):
        self.calls.append({"t": self.clock(), "seconds": float(seconds or 0), "tokens": int(tokens or 0),
                           "escalated": bool(escalated), "role": role, "ok": ok, "critical": bool(critical)})

    def summary(self):
        hours = max((self.clock() - self.started) / 3600.0, 1e-9)
        secs = sum(c["seconds"] for c in self.calls)
        tokens = sum(c["tokens"] for c in self.calls)
        return {"model_calls": len(self.calls), "model_seconds": round(secs, 1), "tokens": tokens,
                "escalations": sum(1 for c in self.calls if c["escalated"]),
                "per_hour": {"calls": round(len(self.calls) / hours, 2), "seconds": round(secs / hours, 1),
                             "tokens": round(tokens / hours)},
                "limits": dict(self.limits)}


# A cached prompt read costs about a tenth of a fresh input token; the ceiling counts it that way, so a launcher
# that re-reads its own system prompt every turn does not use up the hour on three calls.
CACHE_READ_WEIGHT = 0.1


def tokens_of(usage):
    """Tokens of a launcher's usage record for the ceiling: input, output and cache writes in full, cache reads
    at CACHE_READ_WEIGHT; 0 when unknown."""
    if not isinstance(usage, dict):
        return 0
    total = 0.0
    for k, v in usage.items():
        if not isinstance(v, (int, float)) or not k.endswith("okens"):
            continue
        low = k.lower().replace("_", "")
        total += v * (CACHE_READ_WEIGHT if "cacheread" in low else 1.0)
    return int(round(total))
