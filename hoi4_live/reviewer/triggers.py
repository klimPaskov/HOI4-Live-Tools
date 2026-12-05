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

The BUDGET is model calls per game year: `reviewer.calls_per_year` in the plan, else COMPUTED from the plan for that
game year (`computed_calls`): one call per distinct family of the plan's own "revise" checkpoints due that year (the
quarterly cp_x_1936_4_1, cp_x_1936_7_1 are one family), one per operation (each may fail once), one for the player's
requests. A trigger that finds the budget spent is journaled as `budget_spent` and kept waiting, never dropped.

SUBJECTS (builder 264): every trigger carries the set of plan-vocabulary tokens it is about (`subject_tokens`: snake
identifiers with their dated or numbered tail cut, issue ids, province/state numbers), so repeated requests about one
thing are MERGED (`same_subject`), whatever their wording: pr193a's four "cp_b2_q_... missed" requests are one subject,
pr193b's two "province_overstacked 3545" requests another.
"""

import datetime
import re

KINDS = ("operation_failing", "checkpoint_missed", "goal_at_risk", "war_started", "war_ended",
         "revision_requested")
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
        subj = subject_tokens(d.get("reason"))
        key = "rev:%s" % ("+".join(sorted(subj))[:80] if subj else (d.get("reason") or "")[:60])
        return {"kind": kind, "key": key, "operation": d.get("operation"), "row": d, "subject": subj}, ""
    return {"kind": kind, "key": kind, "operation": None, "row": d}, ""


# Words of the protocol, not of the plan: a feed kind or a tool name names how a request arrived, not what it is about.
_PROTOCOL = {"wake_player", "plan_revised", "revision_requested", "checkpoint_missed", "revision_outcome"}
_SNAKE = re.compile(r"\b[A-Za-z][A-Za-z0-9]*(?:_[A-Za-z0-9]+)+\b")
_ISSUE = re.compile(r"\bI\d{3,}\b")
_PLACE = re.compile(r"\b(province|state)[ _:]+(\d+)\b", re.I)
_TAIL = re.compile(r"(?:_\d+)+$")


def subject_tokens(text):
    """The plan-vocabulary tokens a free-text request names (a frozenset; empty when it names none)."""
    text = str(text or "")
    out = set()
    for w in _SNAKE.findall(text):
        w = _TAIL.sub("", w)
        if "_" in w and not w.startswith("hoi4_") and w not in _PROTOCOL:
            out.add(w)
    out |= set(_ISSUE.findall(text))
    out |= {"%s:%s" % (k.lower(), n) for k, n in _PLACE.findall(text)}
    return frozenset(out)


def trigger_subject(trig):
    """The subject of any trigger: its own tokens, else its operation / checkpoint family / key."""
    if trig.get("subject"):
        return frozenset(trig["subject"])
    row = trig.get("row") or {}
    out = set()
    if trig.get("operation"):
        out.add(trig["operation"])
    if row.get("checkpoint"):
        out.add(_TAIL.sub("", str(row["checkpoint"])))
    for f in row.get("failed") or []:
        out |= subject_tokens(f)
    return frozenset(out or {trig.get("key")})


def mentions(text, tokens):
    """Whether a text names one of the subject tokens (a place token by its number as a whole word)."""
    text = str(text or "")
    for t in tokens or ():
        if not t:
            continue
        if ":" in t:
            if re.search(r"(?<![0-9])%s(?![0-9])" % re.escape(t.split(":", 1)[1]), text):
                return True
        elif t in text:
            return True
    return False


def same_subject(a, b):
    """Two subjects are one when they share at least half of the smaller one's tokens."""
    a, b = frozenset(a or ()), frozenset(b or ())
    if not a or not b:
        return False
    return len(a & b) * 2 >= min(len(a), len(b))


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


def computed_calls(plan, year):
    """The plan's own count of things that may ask for a revision in a game year: the distinct families of its
    "revise" checkpoints due that year, its operations, and one for the player's requests."""
    fams = set()
    for c in plan.get("checkpoints") or []:
        if not isinstance(c, dict) or str(c.get("else") or "").strip() != "revise":
            continue
        h = _date_hour(c.get("by"))
        if h is not None and game_year(h) == year:
            fams.add(_TAIL.sub("", str(c.get("id") or "")))
    ops = [o for o in plan.get("operations") or [] if isinstance(o, dict)]
    return len(fams) + len(ops) + 1


def calls_per_year(plan, year=None):
    """(calls, source): the plan's `reviewer.calls_per_year`, else computed from the plan for `year`."""
    conf = plan.get("reviewer") if isinstance(plan.get("reviewer"), dict) else {}
    v = conf.get("calls_per_year")
    if isinstance(v, (int, float)) and v > 0:
        return int(v), "plan reviewer.calls_per_year"
    return computed_calls(plan, year), "computed: revise-checkpoint families + operations + 1"


class YearBudget:
    """Model calls per game year; `spend` says whether a call may run now. `calls` (a command-line override)
    wins over the plan."""

    def __init__(self, calls=None):
        self.calls = calls
        self.used = {}

    def cap(self, hour, plan):
        if self.calls:
            return self.calls, "setting"
        return calls_per_year(plan, game_year(hour))

    def left(self, hour, plan):
        return self.cap(hour, plan)[0] - self.used.get(game_year(hour), 0)

    def spend(self, hour, plan):
        if self.left(hour, plan) <= 0:
            return False
        y = game_year(hour)
        self.used[y] = self.used.get(y, 0) + 1
        return True


def now_utc():
    return datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")
