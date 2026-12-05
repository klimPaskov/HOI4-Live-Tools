"""What wakes the campaign reviewer, and how often it may be woken.

Events only (feed kinds, see native/src/watch.rs and plan_judge.rs):
    operation_failing     state raised or updated (the operational judge's row is the core of the packet)
    checkpoint_missed     only when the checkpoint's own `else` is "revise" (a contingency answers the others)
    goal_at_risk          the plan's goal predicate is judged at risk
    war_started/war_ended a war begun or ended (with: the other side)
    revision_requested    from the player (`hoi4_plan op:request_revision`) or, later, the companion
plus one PERIODIC review in a long war: when no review was accepted for `periodic_days` game days of war. The
span comes from the plan: `reviewer.periodic_days`, else the mean gap between the plan's own "revise"
checkpoints (the cadence at which the plan itself asks to be judged); no span, no periodic review.

The BUDGET is model calls per game year: `reviewer.calls_per_year` in the plan, else the setting (DEFAULT_CALLS).
A trigger that finds the budget spent is journaled as `budget_spent` and kept waiting, never dropped.
"""

import datetime

KINDS = ("operation_failing", "checkpoint_missed", "goal_at_risk", "war_started", "war_ended",
         "revision_requested")
# The setting used when the plan names no budget: the audit's span is 6 to 20 calls a game year; the plan sets its
# own (`reviewer.calls_per_year`), so this is a default, not a rule.
DEFAULT_CALLS = 12
# Kinds that outrank others when several wait (an operation failing at war first; a periodic review last).
PRIORITY = {"operation_failing": 0, "revision_requested": 1, "checkpoint_missed": 2, "goal_at_risk": 2,
            "war_started": 3, "war_ended": 3, "periodic": 9}

DAY = 24


def detail_of(row):
    d = row.get("detail")
    return d if isinstance(d, dict) else row


def checkpoint_else(plan, cid):
    for c in plan.get("checkpoints") or []:
        if isinstance(c, dict) and c.get("id") == cid:
            return str(c.get("else") or "").strip()
    return ""


def classify(row, plan):
    """A trigger {kind, key, operation, row} for a feed row that wakes the reviewer, else None (with why)."""
    kind = row.get("kind")
    d = detail_of(row)
    if kind not in KINDS:
        return None, "kind %s does not wake the reviewer" % kind
    if kind == "operation_failing":
        if d.get("state") not in ("raised", "updated"):
            return None, "operation_failing %s is the rollback/success signal, not a trigger" % d.get("state")
        op = d.get("operation")
        return {"kind": kind, "key": "op:%s" % op, "operation": op, "row": d}, ""
    if kind == "checkpoint_missed":
        cid = d.get("checkpoint")
        otherwise = str(d.get("else") or checkpoint_else(plan, cid)).strip()
        if otherwise != "revise":
            return None, "checkpoint %s says %r: the plan answers it" % (cid, otherwise or "nothing")
        return {"kind": kind, "key": "cp:%s" % cid, "operation": None, "row": d}, ""
    if kind in ("war_started", "war_ended"):
        return {"kind": kind, "key": "%s:%s" % (kind, d.get("with")), "operation": None, "row": d}, ""
    if kind == "revision_requested":
        return {"kind": kind, "key": "rev:%s" % (d.get("reason") or "")[:60], "operation": d.get("operation"),
                "row": d}, ""
    return {"kind": kind, "key": kind, "operation": None, "row": d}, ""


def _date_hour(text):
    """A plan date ("1940.5.31", "1940.05.31.12") as a game hour on the judge's scale (no leap days)."""
    days = [31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31]
    p = [int(x) for x in str(text).replace("-", ".").split(".")[:4] if x.strip().isdigit()]
    if len(p) < 3:
        return None
    y, m, d = p[0], p[1], p[2]
    h = p[3] if len(p) > 3 else 0
    return ((y + 5000) * 365 + sum(days[: m - 1]) + d - 1) * DAY + h


def game_year(hour):
    return hour // (365 * DAY) - 5000


def hour_date(hour):
    """'YYYY.MM.DD.HH' of a game hour (judge scale)."""
    y = game_year(hour)
    rest = hour - (y + 5000) * 365 * DAY
    doy, h = divmod(rest, DAY)
    days = [31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31]
    m = 0
    while m < 11 and doy >= days[m]:
        doy -= days[m]
        m += 1
    return "%d.%02d.%02d.%02d" % (y, m + 1, doy + 1, h)


def periodic_days(plan):
    """The plan's own review span (game days) or None."""
    conf = plan.get("reviewer") if isinstance(plan.get("reviewer"), dict) else {}
    if isinstance(conf.get("periodic_days"), (int, float)) and conf["periodic_days"] > 0:
        return float(conf["periodic_days"])
    hours = sorted(h for h in (_date_hour(c.get("by")) for c in plan.get("checkpoints") or []
                               if isinstance(c, dict) and str(c.get("else") or "").strip() == "revise") if h)
    gaps = [b - a for a, b in zip(hours, hours[1:]) if b > a]
    return round(sum(gaps) / len(gaps) / DAY, 1) if gaps else None


def calls_per_year(plan, default=DEFAULT_CALLS):
    conf = plan.get("reviewer") if isinstance(plan.get("reviewer"), dict) else {}
    v = conf.get("calls_per_year")
    return int(v) if isinstance(v, (int, float)) and v > 0 else default


class YearBudget:
    """Model calls per game year; `spend` says whether a call may run now."""

    def __init__(self, calls=None):
        self.calls = calls
        self.used = {}

    def left(self, hour, plan):
        cap = self.calls or calls_per_year(plan)
        return cap - self.used.get(game_year(hour), 0)

    def spend(self, hour, plan):
        if self.left(hour, plan) <= 0:
            return False
        y = game_year(hour)
        self.used[y] = self.used.get(y, 0) + 1
        return True


def now_utc():
    return datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")
