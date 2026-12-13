"""The run scan: one streaming pass over a run's records, the numbers a post-mortem needs, in minutes.

  python -m hoi4_live.observe postmortem RUN [--out OUT] [--builds FILE] [--full]

Reads (never edits) RUN/clock.jsonl, native.stderr, game-actions.jsonl, decisions.jsonl,
clock-actions.jsonl, supervisor.log, planner/journal.jsonl and the autosave's time; each file once,
line by line (native.stderr may be hundreds of MB: it is streamed, never loaded). calls.jsonl is not
read: everything here is in the smaller files.

Writes into OUT (default RUN.postmortem):

  scan.json         every number below, for machines (the battery's score table reads it)
  fundamentals.json one line per measurement (capture, reaction, orders, reliability, waits), also printed
  SCAN.md           the same for a person, one page
  FAULT-DRAFT.md    a draft fault table by class: count, first and last game date, the record range
                    (unix seconds) of each, so a regression scenario can be cut from it
  refusals.jsonl    one row per refused order with its epoch key: what the run's records show changed
                    since the same order was last refused (alerts raised or cleared, wars begun or ended,
                    a verified order of the same kind, game days passed). `unchanged: true` is a re-send
                    with an unchanged cause (F5).

The numbers:
  refusals          by tool and code (native.stderr `[action]` ok:false, process_absent excluded), with
                    first and last game date and unix
  orders            game-actions.jsonl final status by game year; verified orders per game day
  loops             the same order (kind and arguments) dispatched 3+ times inside 15 real minutes
  undone            order pairs that undo each other inside a game week (an add then a zero of the same
                    line, execute then clear of the same army plan, merge then split, a value set and set
                    back)
  steps             `[step]` milliseconds per runtime segment (median, p90, p95, share >= 2 s), the
                    segments cut where supervisor.log says the server came up (`ready`), or named by
                    --builds (lines `NAME UNIX`)
  reads             repeated read calls inside one step (the same read tool called again in a tick)
  pauses            paused spans of the game clock with who made them: the agent (an order route that
                    paused), the harness (a clock order), the game (its autosave), or nobody we know
  alerts            game alert spans (decisions alert_raised / alert_cleared), open ones to the run's end
  events            event answer latency in game days (event_opened to the executor's choice), by year;
                    answers left to the game's timeout
  planner           planner journal updates by outcome
  states            own states lost and regained by year, provinces lost
  end               how the run ended (the harness's cause) and the last game date

General for any country and mod: nothing here names a tag, a state or a date.
"""
from __future__ import annotations

import bisect
import json
import os
import re
import sys
import time
from collections import Counter, defaultdict

from .runlogs import game_days

FINAL = ("Verified", "NotApplied", "Diverged", "Failed", "Refused", "Rejected", "Error", "Unconfirmed")
LOOP_WINDOW_S = 15 * 60
LOOP_MIN = 3
UNDO_DAYS = 7.0
STEP_SLOW_MS = 2000
STEP_ORDER = re.compile(r"^(?P<subject>.+?): (?P<ok>true|false) (?P<code>[A-Za-z_]+)")
NOT_SENT = ("skipped", "held", "waiting")   # step texts of orders the executor did not send
TIMEOUT_CHOICE = "the game's own timeout choice"
EVENT_CHOICE = re.compile(r"^event (?P<event>\S+) option")


# ------------------------------------------------------------------------------------- helpers

def _jsonl(path):
    try:
        f = open(path, encoding="utf-8", errors="replace")
    except OSError:
        return
    with f:
        for line in f:
            line = line.strip()
            if not line:
                continue
            try:
                yield json.loads(line)
            except ValueError:
                continue


def pct(values, q):
    """The q-quantile (0..1) of a sorted list: the value at index int(q * n) (the upper median for
    q 0.5), None when empty. One convention for every run, so runs compare."""
    if not values:
        return None
    return values[min(len(values) - 1, max(0, int(q * len(values))))]


_MDAYS = [31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31]


def _date_of_hour(hour):
    """The game's raw hour (issue_outcomes `hour`) as Y.MM.DD.HH (no leap years; 1936.01.01.12 = 60759371)."""
    if not isinstance(hour, int) or hour <= 0:
        return None
    y, r = divmod(hour, 8760)
    doy, h = divmod(r, 24)
    m = 0
    while doy >= _MDAYS[m]:
        doy -= _MDAYS[m]
        m += 1
    return f"{y - 5000}.{m + 1:02d}.{doy + 1:02d}.{h + 1:02d}"


def _median(v):
    v = sorted(v)
    return pct(v, 0.5)


class Clock:
    """Wall time -> game date, from clock.jsonl samples (the last sample at or before the time)."""

    def __init__(self, rows):
        rows = [r for r in rows if r.get("unix") is not None and r.get("date")]
        rows.sort(key=lambda r: r["unix"])
        self.rows = rows
        self.unix = [r["unix"] for r in rows]

    def date(self, t):
        if not self.rows or t is None:
            return None
        i = bisect.bisect_right(self.unix, t) - 1
        return self.rows[max(i, 0)]["date"]

    def first(self):
        return self.rows[0] if self.rows else None

    def last(self):
        return self.rows[-1] if self.rows else None


def _year(date):
    return str(date or "?")[:4]


def _akey(action):
    return json.dumps(action or {}, sort_keys=True)


# ----------------------------------------------------------------------- inverse order pairs (F5)

# value fields: an order that sets one of these on a subject; set back inside a week = undone
SET_FIELDS = {
    "production_set": (("equipment",), "factories"),
    "army_motorization": (("army",), "level"),
    "fleet_mission": (("task_force",), "mission"),
    "fleet_assign": (("subject",), "to_fleet"),
    "army_exercise": (("armies",), "on"),
    "army_commander": (("army",), "general"),
    "air_mission": (("wings",), "mission"),
}
# explicit inverse kinds: (kind A, predicate A, kind B, predicate B, subject fields)
INVERSE = (
    ("production_add", lambda a: (a.get("factories") or 0) > 0, "production_set",
     lambda a: a.get("factories") == 0, ("equipment",)),
    ("army_plan", lambda a: bool(a.get("execute")), "army_plan", lambda a: bool(a.get("clear_orders")), ("army",)),
    ("army_plan", lambda a: bool(a.get("clear_orders")), "army_plan", lambda a: bool(a.get("execute")), ("army",)),
    ("fleet_merge", lambda a: True, "fleet_split", lambda a: True, ("task_forces", "subject")),
    ("army_merge", lambda a: True, "army_split", lambda a: True, ("target", "army")),
    ("army_split", lambda a: True, "army_merge", lambda a: True, ("army", "source")),
    ("air_mission", lambda a: True, "air_hold", lambda a: True, ("wings", "wing")),
)


def _subjects(action, fields):
    out = set()
    for f in fields:
        v = action.get(f)
        if isinstance(v, list):
            out.update(json.dumps(x, sort_keys=True) if isinstance(x, (dict, list)) else str(x) for x in v)
        elif v is not None:
            out.add(str(v))
    return out


class Undo:
    """Verified orders in time order; finds pairs that undo each other within UNDO_DAYS game days."""

    def __init__(self):
        self.values = defaultdict(list)     # (kind, subject) -> [(days, value, unix)]
        self.recent = defaultdict(list)     # (kind, subject) -> [(days, action, unix)]
        self.pairs = []

    def add(self, action, days, unix, date):
        if days is None:
            return
        kind = action.get("kind")
        spec = SET_FIELDS.get(kind)
        if spec:
            fields, vf = spec
            val = json.dumps(action.get(vf), sort_keys=True)
            for s in _subjects(action, fields):
                hist = self.values[(kind, s)]
                hist[:] = [h for h in hist if days - h[0] <= UNDO_DAYS]
                # v0 -> v1 -> v0: the last change is undone
                if len(hist) >= 2 and hist[-1][1] != val and any(h[1] == val for h in hist[:-1]):
                    self.pairs.append({"kind": f"{kind} set back", "subject": s, "first_unix": hist[-1][2],
                                       "unix": unix, "date": date, "days": round(days - hist[-1][0], 2)})
                if not hist or hist[-1][1] != val:
                    hist.append((days, val, unix))
        for ka, pa, kb, pb, fields in INVERSE:
            if kind == kb and pb(action):
                for s in _subjects(action, fields):
                    for d0, a0, u0 in reversed(self.recent.get((ka, s), [])):
                        if days - d0 <= UNDO_DAYS and pa(a0):
                            self.pairs.append({"kind": f"{ka} then {kb}", "subject": s, "first_unix": u0,
                                               "unix": unix, "date": date, "days": round(days - d0, 2)})
                            break
        for s in _subjects(action, tuple({f for _, _, _, _, fs in INVERSE for f in fs})):
            lst = self.recent[(kind, s)]
            lst.append((days, action, unix))
            if len(lst) > 8:
                del lst[0]


# ------------------------------------------------------------------------------------- the scan

class Scan:
    def __init__(self, run, builds=None):
        self.run = run
        self.builds = builds  # [(unix, name)] or None
        self.notes = []

    def p(self, name):
        return os.path.join(self.run, name)

    # --- sources ---------------------------------------------------------------------------
    def load_clock(self):
        self.clock = Clock(list(_jsonl(self.p("clock.jsonl"))))
        rows = self.clock.rows
        self.samples = len(rows)
        self.paused_samples = sum(1 for r in rows if r.get("paused"))
        if not rows:
            self.notes.append("clock.jsonl missing or empty: game dates of the stderr rows are unknown")

    def segments(self):
        """Runtime segments: --builds, else supervisor.log `ready` events."""
        if self.builds:
            return sorted(self.builds)
        seg = []
        for r in _jsonl(self.p("supervisor.log")):
            if r.get("event") == "ready" and r.get("t"):
                seg.append((float(r["t"]), f"up {r.get('date') or len(seg) + 1}"))
        return sorted(seg) or [(0.0, "whole run")]

    def segment_of(self, t, seg_t):
        i = bisect.bisect_right(seg_t, t) - 1
        return max(i, 0)

    def scan_decisions(self):
        alerts_open = {}
        spans = defaultdict(list)
        lost, regained = Counter(), Counter()
        prov_lost = 0
        changes = []          # (unix, what) epoch changes: alerts, wars
        events_open = {}
        latency = []
        timeout = []
        wars = []
        last_date = None
        for r in _jsonl(self.p("decisions.jsonl")):
            k, d, det = r.get("kind"), r.get("date"), r.get("detail") or {}
            t = r.get("poll_unix")
            last_date = d or last_date
            if k in ("alert_raised", "alert_cleared"):
                a = det.get("alert")
                if t is not None:
                    changes.append((t, f"{k}:{a}"))
                if k == "alert_raised" and a not in alerts_open:
                    alerts_open[a] = d
                elif k == "alert_cleared" and a in alerts_open:
                    spans[a].append((alerts_open.pop(a), d))
            elif k in ("war_started", "war_ended"):
                if t is not None:
                    changes.append((t, f"{k}:{det.get('with')}"))
                wars.append((d, k, det.get("with")))
            elif k == "own_state_lost":
                lost[_year(d)] += 1
            elif k == "own_state_regained":
                regained[_year(d)] += 1
            elif k == "own_province_lost":
                prov_lost += 1
            elif k == "event_opened":
                events_open[det.get("event")] = d
            elif k == "event_closed":
                # answered (by us or by the game's timeout): the open-to-close time in game days
                opened = events_open.pop(det.get("event"), None)
                a, b = game_days(opened), game_days(d)
                if a is not None and b is not None:
                    latency.append((d, det.get("event"), round(b - a, 2), t))
            elif k == "autopilot_action":
                text = str(det.get("action") or "")
                m = EVENT_CHOICE.match(text)
                if m and TIMEOUT_CHOICE in text:
                    timeout.append((d, m.group("event")))
        end_date = (self.clock.last() or {}).get("date") or last_date
        for a, since in alerts_open.items():
            spans[a].append((since, None))
        alert_rows = []
        for a, sp in spans.items():
            ends = [(s, e, (game_days(e or end_date) or 0) - (game_days(s) or 0)) for s, e in sp]
            total = sum(x[2] for x in ends)
            longest = sorted(ends, key=lambda x: -x[2])[:4]
            alert_rows.append({"alert": a, "days": round(total, 1), "spans": len(sp),
                               "open_at_end": any(e is None for _, e in sp),
                               "longest": [{"from": s, "to": e or "END(open)", "days": round(x, 1)}
                                           for s, e, x in longest]})
        alert_rows.sort(key=lambda r: -r["days"])
        by_year = defaultdict(list)
        by_seg = defaultdict(list)
        seg = self.segments()
        seg_t = [x[0] for x in seg]
        for d, ev, lat, t in latency:
            by_year[_year(d)].append(lat)
            if t is not None:
                by_seg[seg[self.segment_of(t, seg_t)][1]].append(lat)

        def lat_row(v):
            v = sorted(v)
            return {"n": len(v), "median_days": pct(v, 0.5), "max_days": v[-1] if v else None,
                    "same_day_share": round(sum(1 for x in v if x < 1) / len(v), 2) if v else None}
        self.out["alerts"] = alert_rows
        self.out["events"] = {"all": lat_row([x[2] for x in latency]),
                              "by_year": {y: lat_row(v) for y, v in sorted(by_year.items())},
                              "by_segment": {k: lat_row(v) for k, v in by_seg.items()},
                              "timeout_answers": len(timeout),
                              "timeout_last": timeout[-1][0] if timeout else None,
                              "never_answered": sorted(events_open)[:20]}
        self.out["states"] = {"lost": sum(lost.values()), "regained": sum(regained.values()),
                              "lost_by_year": dict(sorted(lost.items())),
                              "regained_by_year": dict(sorted(regained.items())),
                              "provinces_lost": prov_lost}
        self.out["wars"] = [{"date": d, "kind": k, "with": w} for d, k, w in wars][:60]
        changes.sort()
        self.changes = changes
        self.change_t = [c[0] for c in changes]

    def scan_actions(self):
        """game-actions.jsonl: final statuses, verified per game day, loops, undo pairs, re-sends."""
        by_year = defaultdict(Counter)
        dispatch = defaultdict(list)       # action key -> [unix]
        kind_of = {}
        undo = Undo()
        last_verified = None
        verified_kinds = defaultdict(list)  # kind -> [unix] of verified orders
        refused = []                       # (unix, key, kind, status, detail code)
        for r in _jsonl(self.p("game-actions.jsonl")):
            st = r.get("status")
            a = r.get("action") or {}
            t = (r.get("unix_ms") or 0) / 1000.0
            key = _akey(a)
            if st == "Dispatching":
                dispatch[key].append(t)
                kind_of[key] = a.get("kind")
                continue
            if st not in FINAL:
                continue
            date = self.clock.date(t)
            by_year[_year(date)][st] += 1
            if st == "Verified":
                last_verified = (t, date, a.get("kind"))
                verified_kinds[a.get("kind")].append(t)
                undo.add(a, game_days(date) if date else None, t, date)
            else:
                det = r.get("detail")
                code = det.get("error") or det.get("code") if isinstance(det, dict) else None
                refused.append((t, key, a.get("kind"), st, str(code or st)))
        # loops: dispatches of one key, 3+ inside 15 min
        loops = Counter()        # dispatches inside a run of 3+ in 15 min
        looping = Counter()      # every dispatch of an order that ever went 3+ times in 15 min
        loop_rows = []
        for key, ts in dispatch.items():
            ts.sort()
            in_loop = set()
            j = 0
            for i in range(len(ts)):
                while ts[i] - ts[j] > LOOP_WINDOW_S:
                    j += 1
                if i - j + 1 >= LOOP_MIN:
                    in_loop.update(range(j, i + 1))
            if in_loop:
                loops[kind_of.get(key)] += len(in_loop)
                looping[kind_of.get(key)] += len(ts)
                idx = sorted(in_loop)
                loop_rows.append({"kind": kind_of.get(key), "action": key[:200], "dispatches": len(in_loop),
                                  "first_unix": round(ts[idx[0]], 1), "last_unix": round(ts[idx[-1]], 1),
                                  "first_date": self.clock.date(ts[idx[0]]),
                                  "last_date": self.clock.date(ts[idx[-1]])})
        loop_rows.sort(key=lambda r: -r["dispatches"])
        # verified per game day by year (days covered by the clock in that year)
        span = {}
        for r in self.clock.rows:
            y, dd = _year(r["date"]), game_days(r["date"])
            if dd is None:
                continue
            lo, hi = span.get(y, (dd, dd))
            span[y] = (min(lo, dd), max(hi, dd))
        per_day = {}
        for y, c in by_year.items():
            lo, hi = span.get(y, (0, 0))
            days = max(hi - lo, 1.0)
            per_day[y] = round(c.get("Verified", 0) / days, 2)
        total_v = sum(c.get("Verified", 0) for c in by_year.values())
        first, last = self.clock.first(), self.clock.last()
        run_days = (game_days(last["date"]) - game_days(first["date"])) if first and last else None
        self.out["orders"] = {"by_year": {y: dict(c) for y, c in sorted(by_year.items())},
                              "verified": total_v,
                              "verified_per_game_day": round(total_v / run_days, 2) if run_days else None,
                              "verified_per_game_day_by_year": dict(sorted(per_day.items())),
                              "last_verified": {"unix": last_verified[0], "date": last_verified[1],
                                                "kind": last_verified[2]} if last_verified else None}
        self.out["loops"] = {"by_kind": dict(looping.most_common()), "rows": loop_rows[:40],
                             "dispatches_of_looping_orders": sum(looping.values()),
                             "in_loops_by_kind": dict(loops.most_common()),
                             "dispatches_in_loops": sum(loops.values())}
        pk = Counter(p["kind"] for p in undo.pairs)
        self.out["undone"] = {"pairs": len(undo.pairs), "by_kind": dict(pk.most_common()),
                              "rows": sorted(undo.pairs, key=lambda p: p["unix"])[:60]}
        self.order_refusals = refused
        self.verified_kinds = {k: sorted(v) for k, v in verified_kinds.items()}

    def _epoch(self, t0, t1, kind):
        """What the records show changed between two sends (unix t0 < t1)."""
        i, j = bisect.bisect_right(self.change_t, t0), bisect.bisect_right(self.change_t, t1)
        changed = [c[1] for c in self.changes[i:j]]
        vk = self.verified_kinds.get(kind) or []
        same = bisect.bisect_right(vk, t1) - bisect.bisect_right(vk, t0)
        d0, d1 = game_days(self.clock.date(t0)), game_days(self.clock.date(t1))
        days = round(d1 - d0, 2) if d0 is not None and d1 is not None else None
        key = {"alerts": [c for c in changed if c.startswith("alert_")][:6],
               "alert_changes": sum(1 for c in changed if c.startswith("alert_")),
               "wars": [c for c in changed if c.startswith("war_")][:6],
               "same_kind_verified": same, "game_days": days}
        key["unchanged"] = not changed and not same and not days
        return key

    def scan_stderr(self, out_dir):
        """native.stderr in one pass: refusals by tool:code, steps per segment, repeated reads per
        step, self pauses, step-text refusals with their epoch key (refusals.jsonl)."""
        seg = self.segments()
        seg_t = [s[0] for s in seg]
        steps = defaultdict(list)
        carried = Counter()
        refus = {}
        selfp = []
        order_tools = set()
        reads_per_step = []
        repeat_tools = Counter()
        cur = Counter()
        actions_all = []   # (unix, paused_before, paused_after, self_pause, tool)
        last_ref = {}      # (subject, code) -> unix
        last_tool_ref = {}  # (tool, error) -> unix of its last refusal
        tool_resend = Counter()
        resend = Counter()
        resend_rows = []
        ref_path = os.path.join(out_dir, "refusals.jsonl")
        n_ref = 0
        try:
            f = open(self.p("native.stderr"), encoding="utf-8", errors="replace")
        except OSError:
            self.notes.append("native.stderr missing: no steps, refusals or pauses by order")
            f = None
        with open(ref_path, "w", encoding="utf-8") as rf:
            if f is not None:
                with f:
                    for line in f:
                        if line.startswith("[action] "):
                            try:
                                d = json.loads(line[9:])
                            except ValueError:
                                continue
                            t = (d.get("unix_ms") or 0) / 1000.0
                            tool = d.get("tool")
                            actions_all.append((t, d.get("paused_before"), d.get("paused_after"),
                                                bool(d.get("self_pause")), tool))
                            if d.get("self_pause"):
                                selfp.append({"unix": round(t, 3), "ms": d.get("ms") or 0, "tool": tool, "ok": d.get("ok"),
                                              "error": d.get("error"), "date": self.clock.date(t)})
                            if d.get("ok") is False and d.get("error") != "process_absent":
                                k = f"{tool}:{d.get('error')}"
                                row = refus.get(k)
                                if row is None:
                                    refus[k] = row = {"count": 0, "first_unix": t, "first_date": self.clock.date(t)}
                                row["count"] += 1
                                row["last_unix"] = t
                                row["last_date"] = None  # filled below (one date lookup per class)
                                pk = (tool, d.get("error"))
                                prev_t = last_tool_ref.get(pk)
                                last_tool_ref[pk] = t
                                if prev_t is not None and self._epoch(prev_t, t, str(tool or "")[5:])["unchanged"]:
                                    tool_resend[f"{tool}:{d.get('error')}"] += 1
                            if d.get("executor"):
                                cur[tool] += 1
                        elif line.startswith("[order] "):
                            m = re.search(r'"tool":"([^"]+)"', line)
                            if m:
                                order_tools.add(m.group(1))
                        elif line.startswith("[step] "):
                            try:
                                d = json.loads(line[7:])
                            except ValueError:
                                continue
                            t = (d.get("unix_ms") or 0) / 1000.0
                            si = self.segment_of(t, seg_t)
                            steps[si].append(d.get("ms") or 0)
                            reads_per_step.append(cur)
                            cur = Counter()
                            for a in d.get("actions") or []:
                                a = str(a)
                                if "carried to the next tick" in a:
                                    carried[si] += 1
                                m = STEP_ORDER.match(a)
                                if not m or m.group("ok") != "false":
                                    continue
                                subj, code = m.group("subject"), m.group("code")
                                prev = last_ref.get((subj, code))
                                kind = subj.split(" ", 1)[0]
                                ep = self._epoch(prev, t, kind) if prev is not None else None
                                last_ref[(subj, code)] = t
                                row = {"unix": round(t, 1), "date": self.clock.date(t), "subject": subj[:160],
                                       "code": code, "repeat": prev is not None}
                                if ep is not None:
                                    row["since_last"] = ep
                                    row["unchanged"] = ep["unchanged"]
                                    if ep["unchanged"] and code not in NOT_SENT:
                                        resend[(subj[:80], code)] += 1
                                rf.write(json.dumps(row) + "\n")
                                n_ref += 1
        for k, row in refus.items():
            row["last_date"] = self.clock.date(row["last_unix"])
            row["first_unix"] = round(row["first_unix"], 1)
            row["last_unix"] = round(row["last_unix"], 1)
        rows = sorted(({"class": k, **v} for k, v in refus.items()), key=lambda r: -r["count"])
        self.out["refusals"] = {"classes": len(rows), "total": sum(r["count"] for r in rows), "rows": rows}
        # steps per segment
        srows = []
        for i, (t0, name) in enumerate(seg):
            v = sorted(steps.get(i, []))
            if not v:
                continue
            srows.append({"segment": name, "from_unix": round(t0, 1), "from_date": self.clock.date(t0) if t0 else None,
                          "n": len(v), "median_ms": pct(v, 0.5), "p90_ms": pct(v, 0.9), "p95_ms": pct(v, 0.95),
                          "slow_share": round(sum(1 for x in v if x >= STEP_SLOW_MS) / len(v), 3),
                          "carried": carried.get(i, 0)})
        allv = sorted(x for v in steps.values() for x in v)
        self.out["steps"] = {"segments": srows, "n": len(allv), "median_ms": pct(allv, 0.5),
                             "p95_ms": pct(allv, 0.95)}
        # repeated reads: a tool that is not an order route, called more than once inside one step
        reps = []
        for c in reads_per_step:
            r = 0
            for tool, n in c.items():
                if tool in order_tools or n <= 1:
                    continue
                r += n - 1
                repeat_tools[tool] += n - 1
            reps.append(r)
        reps.sort()
        self.out["reads"] = {"steps": len(reps), "repeated_per_step_median": pct(reps, 0.5),
                             "repeated_per_step_p95": pct(reps, 0.95),
                             "steps_with_repeats_share": round(sum(1 for x in reps if x) / len(reps), 3) if reps else None,
                             "top_tools": dict(repeat_tools.most_common(12)),
                             "note": "the same read tool called again inside one step; the log carries no "
                                     "arguments, so reads of different subjects by one tool count as repeats"}
        self.out["self_pauses"] = {"n": len(selfp), "by_tool": dict(Counter(s["tool"] for s in selfp).most_common()),
                                   "rows": selfp[:40]}
        self.out["resent_unchanged"] = {
            "n": sum(resend.values()), "refusals_logged": n_ref,
            "top": [{"order": k[0], "code": k[1], "n": v} for k, v in resend.most_common(15)],
            "note": "an order refused again with the same code while the records show no alert raised or "
                    "cleared, no war begun or ended, no verified order of the same kind and no game day passed "
                    "since its last refusal (refusals.jsonl since_last is the epoch key of each)"}
        # game-actions refusals re-sent unchanged too (orders without a step text)
        ga = Counter()
        last = {}
        for t, key, kind, st, code in self.order_refusals:
            p = last.get((key, code))
            last[(key, code)] = t
            if p is not None and self._epoch(p, t, kind)["unchanged"]:
                ga[(kind, code)] += 1
        self.out["resent_unchanged"]["tool_calls"] = {
            "n": sum(tool_resend.values()), "by_class": dict(tool_resend.most_common(15)),
            "note": "refused tool calls (native.stderr [action]) of the same tool and code with nothing changed "
                    "since the previous one; the log carries no arguments"}
        self.out["resent_unchanged"]["game_actions"] = {f"{k}:{c}": n for (k, c), n in ga.most_common(15)}
        self.actions_all = actions_all
        self.selfp = selfp

    def scan_pauses(self):
        """Paused spans with who made them. The `[action]` lines carry paused_before/paused_after at
        millisecond resolution: a span starts where a call reads paused after one that read running
        (nobody in the call: harness, game or unknown) or where a call itself paused (an order
        route: the agent); it ends at the first call that reads running. Without `[action]` lines the
        clock samples (about a minute apart) give the spans."""
        acts = self.actions_all
        raw = []
        if acts:
            cur = None
            prev_after = None
            for t, pb, pa, sp, tool in acts:
                if cur is None:
                    if pb is False and pa is True:
                        cur = {"from": t, "maker": ("agent:" if sp else "unknown:during ") + str(tool)}
                    elif pb is True and prev_after is False:
                        cur = {"from": t, "maker": None, "after": prev_t}
                    elif pb is True and prev_after is None:
                        cur = {"from": t, "maker": "start:loaded paused"}
                if cur is not None and (pa is False):
                    cur["to"] = t
                    raw.append(cur)
                    cur = None
                prev_after, prev_t = pa, t
            if cur is not None:
                cur["to"], cur["open"] = acts[-1][0], True
                raw.append(cur)
        else:
            rows = self.clock.rows
            cur = None
            for i, r in enumerate(rows):
                if r.get("paused") and cur is None:
                    cur = {"from": r["unix"], "maker": "start:loaded paused" if i == 0 else None,
                           "after": rows[i - 1]["unix"] if i else None}
                elif not r.get("paused") and cur is not None:
                    cur["to"] = r["unix"]
                    raw.append(cur)
                    cur = None
            if cur is not None:
                cur["to"], cur["open"] = rows[-1]["unix"], True
                raw.append(cur)
        clock_acts = []
        for r in _jsonl(self.p("clock-actions.jsonl")):
            a = r.get("action") or {}
            t = r.get("unix_ms")
            if a.get("kind") == "SetPaused" and r.get("status") in ("Verified", "Dispatching") and t:
                clock_acts.append((t / 1000.0, bool(a.get("value")), str(r.get("id") or "")))
        autosaves = []
        sg = self.p(os.path.join("userdata", "save games"))
        try:
            for name in os.listdir(sg):
                if name.startswith("autosave"):
                    autosaves.append(os.path.getmtime(os.path.join(sg, name)))
        except OSError:
            pass
        out = []
        for s in raw:
            maker = s.get("maker")
            lo = s.get("after") if s.get("after") is not None else s["from"] - 60
            if maker is None:
                # an order route that paused: its [action] line is written when it ends (unix_ms) and
                # carries its milliseconds, so the pause began inside [unix - ms, unix]
                for sp in self.selfp:
                    if sp["unix"] - sp["ms"] / 1000.0 - 0.5 <= s["from"] <= sp["unix"] + 0.5:
                        maker = "agent:" + str(sp["tool"])
                        break
            if maker is None:
                for t, val, rid in clock_acts:
                    if val and lo - 2 <= t <= s["from"] + 2:
                        maker = "harness:" + rid.split("-")[0]
                        break
            if maker is None and any(lo - 3 <= m <= s["from"] + 3 for m in autosaves):
                maker = "game:autosave"
            if maker is None:
                maker = "unknown:not ours"
            resumed = None
            for t, val, rid in clock_acts:
                if not val and s["from"] - 2 <= t <= s["to"] + 2:
                    resumed = "harness:" + rid.split("-")[0]
            out.append({"from_date": self.clock.date(s["from"]), "to_date": self.clock.date(s["to"]),
                        "from_unix": round(s["from"], 3), "to_unix": round(s["to"], 3),
                        "seconds": round(s["to"] - s["from"], 3), "maker": maker,
                        "resumed_by": resumed, "open_at_end": bool(s.get("open"))})
        by = defaultdict(lambda: {"n": 0, "seconds": 0.0})
        for r in out:
            m = r["maker"].split(":")[0]
            by[m]["n"] += 1
            by[m]["seconds"] = round(by[m]["seconds"] + r["seconds"], 1)
        long_ = [r for r in out if r["seconds"] >= 60]
        self.out["pauses"] = {"samples": self.samples, "paused_samples": self.paused_samples,
                              "spans_total": len(out), "spans": long_ + [r for r in out if r["seconds"] < 60][:40],
                              "by_maker": dict(by)}

    def scan_planner(self):
        """planner/journal.jsonl: every proposal by its result (digits folded), by proposer and model."""
        res = Counter()
        models = Counter()
        applied = Counter()
        n = errors = 0
        for r in _jsonl(self.p(os.path.join("planner", "journal.jsonl"))):
            if "error" in r and "proposals" not in r:
                errors += 1
                continue
            n += 1
            for p in r.get("proposals") or []:
                if p.get("model"):
                    models[p["model"]] += 1
                text = str(p.get("result") or p.get("summary") or "?")
                head = text if text.startswith("skipped") else text.split(":")[0]
                head = re.sub(r"\d+", "N", head)[:60]
                res[f"{p.get('proposer') or '?'}: {head}"] += 1
                if text.startswith("applied"):
                    applied[p.get("proposer") or "?"] += 1
        self.out["planner"] = {"updates": n, "error_rows": errors, "applied_by_proposer": dict(applied),
                               "by_outcome": dict(res.most_common(20)), "by_model": dict(models.most_common())}

    def scan_responders(self):
        """issue_outcomes.jsonl `measured` rows: per responder and per issue class, how many issue x responder
        pairs were measured and how many ever improved, so a responder that never helps is seen."""
        last, ever, cls, first_bad = {}, {}, {}, {}
        for r in _jsonl(self.p("issue_outcomes.jsonl")):
            if r.get("outcome") != "measured" or "effect" not in r:
                continue
            k = (r.get("id"), r.get("responder") or "?")
            e = r.get("effect")
            e = e if e in ("improved", "not_improved", "unknown") else "other"
            if e == "not_improved" and k[1] not in first_bad:
                # the first issue this responder answered without effect: where its scenario is cut
                first_bad[k[1]] = {"issue": k[0], "class": r.get("class"),
                                   "date": _date_of_hour(r.get("ran_at") or r.get("hour"))}
            last[k] = e
            ever[k] = ever.get(k, False) or e == "improved"
            cls[k] = r.get("class") or "?"

        def table(keyf):
            t = defaultdict(lambda: {"pairs": 0, "ever_improved": 0, "improved_last": 0, "not_improved_last": 0,
                                     "unknown_last": 0, "other_last": 0})
            for k, e in last.items():
                row = t[keyf(k)]
                row["pairs"] += 1
                row["ever_improved"] += ever[k]
                row[f"{e}_last"] += 1
            return dict(sorted(t.items(), key=lambda kv: -kv[1]["pairs"]))

        by_resp = table(lambda k: k[1])
        by_cls = table(lambda k: f"{cls[k]} / {k[1]}")
        never = [r for r, v in by_resp.items() if v["pairs"] >= 5 and v["ever_improved"] == 0]
        self.out["responders"] = {"first_not_improved": first_bad, "pairs": len(last), "ever_improved": sum(ever.values()),
                                  "improved_last": sum(1 for e in last.values() if e == "improved"),
                                  "by_responder": by_resp, "by_class": by_cls, "never_helped": never}

    def scan_end(self):
        try:
            from .postmortem import end_cause
            end = end_cause(self.run)
        except Exception as e:  # the cause is a harness record; its absence is not a stop
            end = {"cause": "UNKNOWN", "text": str(e)[:200]}
        last = self.clock.last() or {}
        end["last_date"] = last.get("date")
        end["paused_at_end"] = bool(last.get("paused"))
        self.out["end"] = end

    # --- the whole scan --------------------------------------------------------------------
    def run_scan(self, out_dir):
        t0 = time.time()
        self.out = {"run": os.path.basename(os.path.abspath(self.run)), "notes": self.notes}
        os.makedirs(out_dir, exist_ok=True)
        self.load_clock()
        self.out["first_date"] = (self.clock.first() or {}).get("date")
        self.scan_decisions()
        self.scan_actions()
        self.scan_stderr(out_dir)
        self.scan_pauses()
        self.scan_planner()
        self.scan_responders()
        self.scan_end()
        self.out["seconds"] = round(time.time() - t0, 1)
        self.out["fundamentals"] = fundamentals(self.out)
        self.out["faults"] = fault_draft(self.out)
        return self.out


# --------------------------------------------------------------------------- the one-line marks

def fundamentals(o):
    """One line per measurement of the run's performance that its records carry; no pass
    marks. CAPTURE (change -> held), SCALE and COST TO THE GAME are not in a run's records: the battery's
    live beds measure them; their lines say so."""
    st = o.get("steps") or {}
    segs = "; ".join(f"{s['segment']} median {s['median_ms']} p95 {s['p95_ms']} ms (n {s['n']})"
                     for s in st.get("segments") or []) or "no steps"
    pz = (o.get("pauses") or {}).get("by_maker") or {}
    pauses = ", ".join(f"{m} {v['n']} ({v['seconds']:.0f} s)" for m, v in sorted(pz.items())) or "none"
    rd = o.get("reads") or {}
    od = o.get("orders") or {}
    by = od.get("verified_per_game_day_by_year") or {}
    best = max(by.items(), key=lambda kv: kv[1]) if by else None
    worst = min(by.items(), key=lambda kv: kv[1]) if by else None
    ru = o.get("resent_unchanged") or {}
    un = o.get("undone") or {}
    rp = o.get("responders") or {}
    top = lambda d: ", ".join(f"{k} {v}" for k, v in list(d.items())[:3])  # noqa: E731
    resp = ", ".join(f"{k} {v['ever_improved']}/{v['pairs']}" for k, v in list((rp.get("by_responder") or {}).items())[:6])
    return [
        {"f": "CAPTURE", "name": "repeated reads per step", "value": rd.get("repeated_per_step_p95"),
         "line": f"CAPTURE repeated reads per step: median {rd.get('repeated_per_step_median')}, p95 "
                 f"{rd.get('repeated_per_step_p95')} over {rd.get('steps')} steps (top: {top(rd.get('top_tools') or {})}); "
                 "change-to-held ms is not in the run's records"},
        {"f": "REACTION", "name": "step time per build", "value": st.get("p95_ms"),
         "line": f"REACTION step time per build: {segs}"},
        {"f": "ORDERS", "name": "verified orders per game day", "value": od.get("verified_per_game_day"),
         "line": f"ORDERS verified per game day: {od.get('verified_per_game_day')} over the run "
                 f"({od.get('verified')} verified); best year {best}, worst {worst}"},
        {"f": "RELIABILITY", "name": "orders re-sent with an unchanged cause", "value": ru.get("n"),
         "line": f"RELIABILITY re-sent with an unchanged cause: {ru.get('n')} (top: "
                 + ", ".join(f"{r['order'][:50]} {r['code']} {r['n']}" for r in (ru.get('top') or [])[:3]) + ")"},
        {"f": "RELIABILITY", "name": "order pairs undone inside a game week", "value": un.get("pairs"),
         "line": f"RELIABILITY pairs undone inside a game week: {un.get('pairs')} (top: {top(un.get('by_kind') or {})})"},
        {"f": "RELIABILITY", "name": "responders that improved their issue", "value": rp.get("ever_improved"),
         "line": f"RELIABILITY responders: {rp.get('ever_improved')} of {rp.get('pairs')} issue x responder pairs "
                 f"ever improved ({resp}); never helped: {', '.join(rp.get('never_helped') or []) or 'none'}"},
        {"f": "WAITS", "name": "pauses by maker", "value": sum(v["n"] for m, v in pz.items() if m != "start"),
         "line": f"WAITS pauses by maker: {pauses}"},
        {"f": "TOOL", "name": "post-mortem seconds", "value": o.get("seconds"),
         "line": f"TOOL post-mortem: {o.get('seconds')} s"},
    ]


def fault_draft(o):
    """A draft fault table by class, each row with its record range (unix seconds and game dates)."""
    rows = []
    for r in (o.get("refusals") or {}).get("rows", [])[:20]:
        rows.append({"class": "refused orders", "what": r["class"], "count": r["count"],
                     "first_date": r["first_date"], "last_date": r["last_date"],
                     "unix": [r["first_unix"], r["last_unix"]]})
    for r in (o.get("loops") or {}).get("rows", [])[:12]:
        rows.append({"class": "duplicate dispatches", "what": r["action"][:120], "count": r["dispatches"],
                     "first_date": r["first_date"], "last_date": r["last_date"],
                     "unix": [r["first_unix"], r["last_unix"]]})
    by = defaultdict(list)
    for p in (o.get("undone") or {}).get("rows", []):
        by[p["kind"]].append(p)
    for k, ps in by.items():
        rows.append({"class": "orders undone", "what": k, "count": len(ps), "first_date": ps[0]["date"],
                     "last_date": ps[-1]["date"], "unix": [ps[0]["first_unix"], ps[-1]["unix"]]})
    for p in (o.get("pauses") or {}).get("spans", []):
        if p["maker"].startswith(("unknown", "game", "agent")) and (p["seconds"] >= 60 or
                                                                             p["maker"].startswith("agent")):
            rows.append({"class": "pauses", "what": f"paused by {p['maker']}" + (" (open at the end)" if p["open_at_end"] else ""),
                         "count": 1, "first_date": p["from_date"], "last_date": p["to_date"],
                         "unix": [p["from_unix"], p["to_unix"]], "seconds": p["seconds"]})
    for a in (o.get("alerts") or [])[:15]:
        if a["days"] >= 30:
            lg = a["longest"][0]
            rows.append({"class": "idle alerts", "what": a["alert"], "count": a["spans"],
                         "first_date": lg["from"], "last_date": lg["to"], "days": a["days"], "unix": None})
    ev = (o.get("events") or {}).get("by_year") or {}
    late = {y: v for y, v in ev.items() if (v.get("median_days") or 0) >= 1}
    if late:
        rows.append({"class": "events answered late", "what": "median answer at least a game day in "
                     + ", ".join(sorted(late)), "count": sum(v["n"] for v in late.values()),
                     "first_date": min(late), "last_date": max(late), "unix": None})
    stt = o.get("states") or {}
    if stt.get("lost"):
        rows.append({"class": "own states lost", "what": f"{stt['lost']} lost, {stt['regained']} regained, "
                     f"{stt['provinces_lost']} provinces", "count": stt["lost"],
                     "first_date": min(stt["lost_by_year"]), "last_date": max(stt["lost_by_year"]), "unix": None})
    for r, v in ((o.get("responders") or {}).get("by_responder") or {}).items():
        if r in (o.get("responders") or {}).get("never_helped", []):
            fb = (o.get("responders") or {}).get("first_not_improved", {}).get(r) or {}
            rows.append({"class": "responder never helps", "what": r, "count": v["pairs"],
                         "first_date": fb.get("date"), "last_date": fb.get("date"), "unix": None,
                         "first_issue": fb.get("issue")})
    for s in (o.get("steps") or {}).get("segments", []):
        if (s.get("p95_ms") or 0) > 1000:
            rows.append({"class": "slow steps", "what": f"{s['segment']}: median {s['median_ms']} ms, p95 {s['p95_ms']} ms",
                         "count": s["n"], "first_date": s["from_date"] or o.get("first_date"), "last_date": None,
                         "unix": [s["from_unix"], None]})
    return rows


# ------------------------------------------------------------------------------------- writing

def render(o):
    L = [f"# Run scan {o['run']} ({o.get('seconds')} s)", ""]
    end = o.get("end") or {}
    L.append(f"End: {end.get('cause')} - {end.get('text')}; last game date {end.get('last_date')}"
             f"{' (paused)' if end.get('paused_at_end') else ''}")
    L += ["", "## Fundamentals", ""] + [f"- {f['line']}" for f in o["fundamentals"]]
    od = o["orders"]
    L += ["", "## Orders (final status by game year; verified per game day)", ""]
    for y, c in od["by_year"].items():
        L.append(f"- {y} {c} verified/day {od['verified_per_game_day_by_year'].get(y)}")
    L.append(f"- last verified: {od.get('last_verified')}")
    L += ["", "## Refusals by tool:code (count, first - last game date, unix)", ""]
    for r in o["refusals"]["rows"][:40]:
        L.append(f"- {r['count']} {r['class']} {r['first_date']} - {r['last_date']} ({r['first_unix']:.0f}-{r['last_unix']:.0f})")
    L += ["", f"## Re-sent with an unchanged cause: {o['resent_unchanged']['n']}", ""]
    for r in o["resent_unchanged"]["top"]:
        L.append(f"- {r['n']} {r['order']} {r['code']}")
    L += ["", f"## Duplicate dispatches: {o['loops']['dispatches_of_looping_orders']} dispatches of orders sent "
          f"{LOOP_MIN}+ times inside 15 min ({o['loops']['dispatches_in_loops']} inside those runs)", ""]
    L.append("- by kind: " + ", ".join(f"{k} {v}" for k, v in o["loops"]["by_kind"].items()))
    for r in o["loops"]["rows"][:12]:
        L.append(f"- {r['dispatches']} {r['action'][:140]} {r['first_date']} - {r['last_date']}")
    L += ["", f"## Orders undone inside a game week: {o['undone']['pairs']}", ""]
    L.append("- by kind: " + ", ".join(f"{k} {v}" for k, v in o["undone"]["by_kind"].items()))
    L += ["", "## Steps per runtime segment", ""]
    for s in o["steps"]["segments"]:
        L.append(f"- {s['segment']} from {s['from_date']}: n {s['n']}, median {s['median_ms']}, p90 {s['p90_ms']}, "
                 f"p95 {s['p95_ms']} ms, >= 2 s {s['slow_share']}, carried {s['carried']}")
    pz = o["pauses"]
    L += ["", f"## Pauses ({pz['paused_samples']} of {pz['samples']} clock samples paused)", ""]
    for p in pz["spans"]:
        L.append(f"- {p['from_date']} - {p['to_date']} {p['seconds']:.0f} s by {p['maker']}"
                 f"{' OPEN AT END' if p['open_at_end'] else ''}{' resumed by ' + p['resumed_by'] if p['resumed_by'] else ''}")
    L.append(f"- self pauses of order routes: {o['self_pauses']['by_tool']}")
    L += ["", "## Alert spans (game days)", ""]
    for a in o["alerts"][:20]:
        L.append(f"- {a['alert']}: {a['days']} over {a['spans']} spans; longest {a['longest'][:2]}")
    ev = o["events"]
    L += ["", "## Events", "", f"- all {ev['all']}; answered by the game's timeout {ev['timeout_answers']} "
          f"(last {ev['timeout_last']})"]
    for y, v in ev["by_year"].items():
        L.append(f"- {y} {v}")
    rp = o.get("responders") or {}
    L += ["", f"## Responders: {rp.get('ever_improved')} of {rp.get('pairs')} issue x responder pairs ever improved "
          f"({rp.get('improved_last')} at their last measure)", "",
          "| responder | pairs | ever improved | last: improved / not / unknown |", "|---|---|---|---|"]
    for k, v in (rp.get("by_responder") or {}).items():
        L.append(f"| {k} | {v['pairs']} | {v['ever_improved']} | {v['improved_last']} / {v['not_improved_last']} / "
                 f"{v['unknown_last']} |")
    L += ["", "By issue class (top 25 by pairs):", ""]
    for k, v in list((rp.get("by_class") or {}).items())[:25]:
        L.append(f"- {k}: {v['ever_improved']} of {v['pairs']}")
    if rp.get("never_helped"):
        L.append(f"- never helped (5+ pairs, none improved): {', '.join(rp['never_helped'])}")
    L += ["", "## Planner", "", f"- {o['planner']['updates']} updates; {o['planner']['by_outcome']}",
          f"- models {o['planner']['by_model']}"]
    s = o["states"]
    L += ["", "## States", "", f"- lost {s['lost']} {s['lost_by_year']}, regained {s['regained']} "
          f"{s['regained_by_year']}, provinces lost {s['provinces_lost']}"]
    if o.get("notes"):
        L += ["", "## Notes", ""] + [f"- {n}" for n in o["notes"]]
    return "\n".join(L) + "\n"


def render_faults(o):
    L = [f"# Draft fault table {o['run']} (by class; record range for cutting a scenario)", "",
         "| class | what | count | first - last game date | unix range |", "|---|---|---|---|---|"]
    for r in o["faults"]:
        u = r.get("unix")
        ur = f"{u[0]:.0f}-{u[1]:.0f}" if u and u[0] and u[1] else (f"{u[0]:.0f}-" if u and u[0] else "-")
        L.append(f"| {r['class']} | {str(r['what']).replace('|', '/')} | {r['count']} | "
                 f"{r['first_date']} - {r['last_date']} | {ur} |")
    return "\n".join(L) + "\n"


def read_builds(path):
    out = []
    with open(path, encoding="utf-8") as f:
        for line in f:
            parts = line.split()
            if len(parts) >= 2:
                try:
                    out.append((float(parts[1]), parts[0]))
                except ValueError:
                    continue
    return out


def _baseline_paths(run, out, baseline):
    """(the previous post-mortem's drafts/INDEX.json, the previous run folder) from --baseline (a run folder or
    a post-mortem folder), else the newest other post-mortem found beside this run (D.find_baseline)."""
    from . import drafts as D
    idx = prev_run = None
    if baseline:
        b = os.path.abspath(baseline)
        for cand in (os.path.join(b, "drafts", "INDEX.json"), os.path.join(b + ".postmortem", "drafts", "INDEX.json")):
            if os.path.exists(cand):
                idx = cand
                break
        prev_run = b[:-len(".postmortem")] if b.endswith(".postmortem") else b
    else:
        idx = D.find_baseline(run, out)
        if idx:
            try:
                with open(idx, encoding="utf-8") as f:
                    name = json.load(f).get("run")
                cand = os.path.join(os.path.dirname(os.path.abspath(run)), name or "")
                prev_run = cand if name and os.path.isdir(cand) and os.path.realpath(cand) != os.path.realpath(run) else None
            except (OSError, ValueError):
                pass
    return idx, prev_run


def scan_run(run, out=None, builds=None, drafts=True, do_cut=False, capabilities=False, baseline=None,
             register=None):
    out = out or os.path.abspath(run).rstrip(os.sep) + ".postmortem"
    s = Scan(run, builds)
    o = s.run_scan(out)
    if capabilities or drafts:
        from . import drafts as D
        base_idx, prev_run = _baseline_paths(run, out, baseline)
        caps, md = {}, None
        if capabilities:
            md, caps = D.capability_rows(run, prev_run, out)
            groups = re.findall(r"^## (.+?) \((\d+)\)", md or "", re.M)
            o["fundamentals"].append({"f": "UNUSED", "name": "built, not used in this run", "value": None,
                                      "line": "UNUSED built, not used in this run: " + (
                                          "; ".join(f"{g} {n}" for g, n in groups) + " (NOT-USED.md)" if md else "the register did not answer")})
        if drafts:
            ref = list(_jsonl(os.path.join(out, "refusals.jsonl")))
            ds = D.draft(run, o, out, ref, do_cut=do_cut, caps=caps, baseline=base_idx or "", register=register)
            o["drafts"] = ds
            c = ds["comparison"]
            if c["returned"]:
                # the loudest line: a class closed before is back
                o["fundamentals"].insert(0, {
                    "f": "RETURNED", "name": "fault classes closed before and back now", "value": c["returned"],
                    "line": f"RETURNED {c['returned']} fault class(es) closed before are back: "
                            + "; ".join(k.replace("|", ": ")[:80] for k in c["returned_keys"][:6])})
            o["fundamentals"].append({
                "f": "CLASSES", "name": "fault classes against the previous run and the register", "value": c["new"],
                "line": f"CLASSES new {c['new']}, returned {c['returned']} (closed before, back now), still open "
                        f"{c['still_open']}, gone {c['gone']} (baseline {c['baseline'] or 'none found'}; "
                        f"register rows {c['register_rows']})"})
            o["fundamentals"].append({
                "f": "DRAFTS", "name": "fault classes with a drafted change", "value": ds["classes"],
                "line": f"DRAFTS {ds['classes']} fault classes: scenario {ds['scenario']} (cut {ds['cut']}), "
                        f"typed edits {ds['edits']}, method faults {ds['method_faults']}, route faults "
                        f"{ds['route_faults']}, knowledge {ds['knowledge']}; judged without a person "
                        f"{ds['judged']} of {ds['classes']}"})
            o["fundamentals"].append({
                "f": "DECISIONS", "name": "fault classes explained by decision records", "value": ds["explained"],
                "line": f"DECISIONS {ds['decision_records']} decision records (schema v 1); "
                        f"{ds['explained']} of {ds['classes']} fault classes explained by them"})
    with open(os.path.join(out, "scan.json"), "w", encoding="utf-8") as f:
        json.dump(o, f, indent=1, default=str)
    with open(os.path.join(out, "fundamentals.json"), "w", encoding="utf-8") as f:
        json.dump({"run": o["run"], "seconds": o["seconds"], "lines": o["fundamentals"]}, f, indent=1)
    with open(os.path.join(out, "SCAN.md"), "w", encoding="utf-8") as f:
        f.write(render(o))
    with open(os.path.join(out, "FAULT-DRAFT.md"), "w", encoding="utf-8") as f:
        f.write(render_faults(o))
    return o, out


def main(argv=None):
    import argparse
    ap = argparse.ArgumentParser(prog="python -m hoi4_live.observe postmortem",
                                 description="One streaming pass over a run's records: the post-mortem numbers.")
    ap.add_argument("run", help="the run folder (read only)")
    ap.add_argument("--out", help="output folder (default RUN.postmortem)")
    ap.add_argument("--builds", help="file of lines `NAME UNIX`: runtime builds by start time "
                                     "(default: the server's ready events in supervisor.log)")
    ap.add_argument("--full", action="store_true",
                    help="also replay the monitor over the run (hoi4_live.observe.postmortem; slower)")
    ap.add_argument("--cut", action="store_true", help="also cut a replay scenario per fault class (the battery's cut.py)")
    ap.add_argument("--no-capabilities", action="store_true",
                    help="skip the capability register (built, not used in this run)")
    ap.add_argument("--baseline", help="the previous run (or its post-mortem folder): classes new / returned / "
                                       "still open / gone, and capabilities used there and 0 here (default: the "
                                       "newest other post-mortem beside this run)")
    ap.add_argument("--register", action="append", help="a fault register markdown file (repeatable; default "
                                                        "the HOI4_FAULT_REGISTER paths)")
    a = ap.parse_args(argv)
    builds = read_builds(a.builds) if a.builds else None
    o, out = scan_run(a.run, a.out, builds, drafts=True, do_cut=a.cut, capabilities=not a.no_capabilities,
                      baseline=a.baseline, register=a.register)
    for f in o["fundamentals"]:
        print(f["line"])
    print(f"written: {out}/scan.json SCAN.md FAULT-DRAFT.md refusals.jsonl fundamentals.json drafts/", file=sys.stderr)
    if a.full:
        from .postmortem import run_postmortem
        run_postmortem(a.run, out)
    return 0
