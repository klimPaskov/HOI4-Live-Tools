"""The issue detector (Tier 0): every finding of a run becomes a tracked ISSUE.

Sources, all read without input: the recorder's snapshots (with the sitrep findings and the
executor's omissions), the `now` block of the player's and the monitor's wake reads, the call log,
the executor's order ledger (game-actions.jsonl), the server's [action] lines, the harness's memory
lines and the plan. General for any country: nothing here names one.

An issue has an id, a class (technical, tool_use, duplicate, idling, gameplay), a severity, the
game dates it was first and last seen, its numbers, the executor lane or the tool that owns it, a
deadline (game date) with the reason for it, and a state:

  open       seen, nothing done about it yet
  acted      an order naming the issue's subject passed since it opened, and it is still there
  resolved   gone for a good cause (closure.py: defended, retaken, used, answered, passed ...)
  failed     gone because its subject was lost (the state fell, the army is gone, the battle lost)
  ended_unknown  gone and the snapshot cannot tell why (or the class declares no subject)
  recurring  back after it closed

An order is credited ("acted", "tried") only when it names the issue's subject (closure.matches);
echo rows (`issue:<key>`, a lane wait on one) fold into their parent issue.

Files (in the output directory, normally the run directory):
  issues.jsonl       append-only: one line per transition (open, acted, overdue, resolved, failed,
                     ended_unknown, recurred, escalated, lesson); a close carries its `cause`
  ISSUES.md          the short list: what is wrong now, worst first, one row per class or idle sink
  issues_open.json   the open issues for the executor (lanes to act on, rows for the player)
  issues_counts.json counters per game year and class
"""
from __future__ import annotations

import json
import re
import os
import time
from collections import defaultdict, deque

from . import closure
from . import relevance
from . import findings as findings_mod
from . import idle_days as idle_mod
from . import idle_rows as idle_rows_mod
from . import sinks as sinks_mod
from . import issue_rules as R
from .runlogs import date_of_days, game_days

SEV_ORDER = {"high": 0, "medium": 1, "low": 2}
CLOSED_ROWS = 200   # issues_open.json `closed`: the latest closes the executor judges its steps by
OPEN_ROWS = 60   # issues_open.json rows beyond the top severity class (that class is never cut)
NOW_ROWS = 12    # the short list a model or a person reads (issues_open.json `now`, ISSUES.md)
QUIET_DAYS = 14          # a log issue not seen again for two game weeks is taken as gone
DUP_WINDOW = 7           # identical verified orders within a game week are duplicates
FAIL_STREAK = 2          # failures of one (tool, code) before it is an issue
LIGHT_ORIGINS = ("omission",)
# "acted" is a remedy in flight: an issue still seen this many game days after the lane's last
# verified order is open again (the order did not fix it), and counts as a remedy that did not
# hold when it passes its deadline (owner, 27 Nov 2026: issues marked acted sat open for weeks)
ACT_EFFECT_DAYS = 3


# log issues whose second sighting is the same refusal of the same order again
REPEAT_CODES = ("refusal_retried_unchanged", "readback_no_change", "tool_failing", "invalid_arguments")


def _key_args(args):
    a = {k: v for k, v in (args or {}).items() if k not in ("request_id", "lease_token", "lease")}
    return json.dumps(a, sort_keys=True, ensure_ascii=False)[:200]


def _action_key(action):
    a = {k: v for k, v in (action or {}).items() if k not in ("request_id", "lease")}
    return json.dumps(a, sort_keys=True, ensure_ascii=False)[:200]


def _err_code(body):
    if not isinstance(body, dict):
        return None
    e = body.get("error")
    if isinstance(e, dict):
        return e.get("code") or "error"
    if e:
        return str(e)[:40]
    return None


def _receipt_status(body):
    if not isinstance(body, dict):
        return None
    r = body.get("receipt")
    if isinstance(r, dict):
        return r.get("status")
    return body.get("status") if isinstance(body.get("status"), str) else None


class Detector:
    def __init__(self, out_dir, plan=None, plan_state=None, history=None, rss_limit_gb=None, write=True):
        self.out = out_dir
        os.makedirs(out_dir, exist_ok=True)
        self.plan = plan or {}
        self.plan_state = plan_state or {}
        self.history = history or {}          # tool -> {"ok": n, "fail": n} from earlier runs
        self.rss_limit = rss_limit_gb or float(os.environ.get("MONITOR_RSS_LIMIT_GB", "9.5"))
        self.write = write
        self.issues = {}
        self.seq = 0
        self.date = None
        self.days = None
        self.at_war = False
        self.listeners = []                   # fn(event, issue)
        self.lessons = None                   # a LessonStore: each issue carries its best lesson
        self.recent_closed = deque(maxlen=CLOSED_ROWS)  # issues_open.json `closed`: the latest closes
        self.counts = defaultdict(lambda: defaultdict(lambda: defaultdict(float)))
        self.pending = []
        # log state
        self.req_action = {}                  # request id -> action (executor)
        self.req_code = {}                    # request id -> the server's error code
        self.counted = set()                  # request ids whose refusal is counted
        self.refusals = {}                    # (actor, key) -> [code, count, first_days]
        self.verified = defaultdict(deque)    # (actor, key) -> days of verified sends
        self.tool_stats = defaultdict(lambda: [0, 0])
        self.fail_streak = defaultdict(int)   # (actor, tool, code) -> failures in a row
        self.last_refusal = {}                # (actor, tool) -> (code, days)
        self.exec_last_days = None
        self.exec_last_army_days = None
        self.exec_acts = 0
        self.reorg = {}                       # unit name -> game days of our verified merge/rename/disband
        # no player model in the run (RUN/player.json absent): calls marked "player" are an engineer's
        # hand calls (a bed's tool tests); their issues are kept but teach no lesson (a test bed's hand calls)
        self.player_model = True
        self._hand = False
        self.unpaused_since = None            # (date, utc) the clock was last seen moving
        self.ops_executing = False
        self.overhead_ms = []                 # per snapshot
        self.idle = idle_mod.IdleDays()       # idle game days per sink (the gate packet's table)
        # own states the game read as ours again (state -> date): their own_state_enemy_held issue and
        # the executor's duty row for it are a condition gone, whatever the duty list still says
        self.ours_again = {}
        # the regime (country name, at war) of the last full snapshot; keys closed as moot under it are not
        # raised again while it lasts (relevance.py)
        self.regime = None
        self.moot = {}
        self.idle_rows = idle_rows_mod.IdleRows()   # the idle facts with their days (idle_rows.json)

    # --- issue lifecycle ---------------------------------------------------------------------

    def _emit(self, event, issue, **extra):
        rec = {"t": round(time.time(), 1), "date": self.date, "event": event, "id": issue["id"],
               "key": issue["key"], "class": issue["class"], "severity": issue["severity"]}
        if event in ("open", "recurred", "overdue"):
            rec["text"] = issue["text"][:300]
            rec["lane"] = issue.get("lane")
            rec["numbers"] = issue.get("numbers")
        rec.update(extra)
        self.pending.append(rec)
        year = (self.date or "?")[:4]
        self.counts[year][issue["class"]][event] += 1
        for fn in self.listeners:
            fn(event, issue)

    def raise_issue(self, key, code, text, severity="medium", numbers=None, lane=None, tool=None,
                    origin="snapshot", subject=None, escalate=True):
        cls = R.class_of(code)
        lane = lane or R.lane_of(code, tool)
        it = self.issues.get(key)
        if it is None:
            self.seq += 1
            days, why = R.deadline_days(code, self.at_war)
            it = {"id": f"I{self.seq:04d}", "key": key, "code": code, "class": cls, "severity": severity,
                  "subject": subject, "text": text, "numbers": numbers or {}, "lane": lane, "tool": tool,
                  "origin": origin, "first_seen": self.date, "last_seen": self.date, "seen": 1,
                  "deadline": date_of_days(self.days + days) if self.days is not None else None,
                  "deadline_reason": f"{days} game day(s): {why}", "deadline_days": days, "state": "open",
                  "acts": 0,
                  "tried": [], "recurrences": 0, "overdue": False, "escalate": escalate,
                  "first_days": self.days, "exec_acts_at_open": self.exec_acts}
            if self._hand:
                it["hand"] = True
            self.issues[key] = it
            self._lesson(it)
            self._emit("open", it)
            return it
        it["last_seen"], it["text"], it["numbers"] = self.date, text, numbers or it["numbers"]
        if it["state"] == "acted" and self.days is not None and it.get("acted_days") is not None and \
                self.days - it["acted_days"] > ACT_EFFECT_DAYS:
            # the lane's verified order did not make it go: the remedy did not hold
            it["state"] = "open"
            it["no_effect"] = it.get("no_effect", 0) + 1
            self._emit("acted_no_effect", it, days_since_act=round(self.days - it["acted_days"], 1),
                       tried=it["tried"][-3:])
        it["severity"] = severity if SEV_ORDER.get(severity, 3) < SEV_ORDER.get(it["severity"], 3) else it["severity"]
        it["seen"] += 1
        if closure.is_closed(it):
            it["state"], it["recurrences"], it["overdue"] = "recurring", it["recurrences"] + 1, False
            it["cause"] = None
            days, why = R.deadline_days(code, self.at_war)
            it["first_days"], it["exec_acts_at_open"], it["stale"] = self.days, self.exec_acts, False
            it["deadline"] = date_of_days(self.days + days) if self.days is not None else None
            it["deadline_days"] = days
            self._lesson(it)
            self._emit("recurred", it, recurrences=it["recurrences"])
        return it

    def _lesson(self, it):
        """The best lesson for this issue (read from the store's cache: no file read per issue): the
        executor's advice for a refused order, else the lesson for the issue's code."""
        if self.lessons is None:
            return
        try:
            cause = (it.get("numbers") or {}).get("code")
            le = self.lessons.executor_advice(it.get("tool"), cause) if cause and it.get("tool") else None
            if le is None:
                rows = self.lessons.match(code=it["code"], tool=it.get("tool"), cause=cause, at_war=self.at_war,
                                          limit=1)
                le = rows[0] if rows else None
        except Exception:  # a broken store never stops detection
            le = None
        if le:
            ex = le.get("executor") or {}
            it["lesson"] = {"id": le["id"], "confidence": round(le.get("confidence", 0), 2),
                            "treat_as": ex.get("treat_as"), "advice": ex.get("advice") or le.get("statement", "")[:240]}
            if le.get("hypothesis"):
                it["lesson"].update(hypothesis=True, treat_as=None,
                                    advice=("HYPOTHESIS (unverified): " + str(ex["advice"])[:220]) if ex.get("advice")
                                    else str(le.get("statement", ""))[:260])

    def resolve(self, it, why, cause="answered"):
        """Close an issue for a cause the caller knows (an order passed, a save was written)."""
        self.close(it, closure.outcome_of(cause), cause, why)

    def close(self, it, outcome, cause, why):
        """Close an issue with its outcome (resolved / failed / ended_unknown) and cause; the event
        is named after the outcome."""
        if closure.is_closed(it):
            return
        it["state"], it["cause"], it["resolved_at"] = outcome, cause, self.date
        self.recent_closed.append({"id": it["id"], "key": it["key"], "outcome": outcome, "cause": cause,
                                   "date": self.date})
        self._emit(outcome, it, why=why, cause=cause, acted=it["acts"] > 0, tried=it["tried"][-3:])

    def _set_date(self, date):
        d = game_days(date)
        if d is None or (self.days is not None and d < self.days - 1):
            return
        if self.days is not None and d > self.days:
            step = d - self.days
            year = (self.date or "?")[:4]
            for it in self.issues.values():
                if not closure.is_closed(it):
                    self.counts[year][it["class"]]["open_days"] += step
            self.date, self.days = date, d
            self.idle.step(self.issues.values(), step)
            self._deadlines()
        elif self.days is None:
            self.date, self.days = date, d

    def _deadlines(self):
        for it in list(self.issues.values()):
            if closure.is_closed(it):
                continue
            if it["origin"] == "log" and it.get("last_days", it["first_days"]) is not None and \
                    self.days - (it.get("last_days") or it["first_days"] or self.days) > QUIET_DAYS:
                # quiet is not a cause: the tool may have stopped failing or stopped being called
                self.close(it, closure.ENDED_UNKNOWN, "quiet", f"not seen for {QUIET_DAYS} game days")
                continue
            dl = game_days(it["deadline"]) if it.get("deadline") else None
            if dl is not None and self.days > dl and not it["overdue"]:
                it["overdue"] = it["was_overdue"] = True
                self._emit("overdue", it, acted=it["acts"] > 0,
                           executor_acts_since=self.exec_acts - it["exec_acts_at_open"])
            if dl is not None and it.get("first_days") is not None and not it.get("stale") and \
                    self.days > dl + max(dl - it["first_days"], 3):
                it["stale"] = True
                self._emit("stale", it, acted=it["acts"] > 0)

    def _acted(self, action, key, ok):
        """Credit an order to the open issues it is about: its kind belongs to the issue's lane and
        it names the issue's subject (a pool issue names none: the lane's kind is the match). An
        unrelated order of the same lane during the issue's life is not credit (in a live run an
        air rebase to another state was counted as acting on a threatened state)."""
        action = action if isinstance(action, dict) else {"kind": action}
        kind = str(action.get("kind") or "")
        for it in self.issues.values():
            if closure.is_closed(it) or not it.get("lane"):
                continue
            kinds = R.LANE_KINDS.get(it["lane"], ())
            if not closure.matches(it, action, any(kind.startswith(k) for k in kinds if k)):
                continue
            it["acts"] += 1
            if ok and kind not in it.setdefault("fix_kinds", []):
                it["fix_kinds"].append(kind)
            if len(it["tried"]) < 8:
                it["tried"].append(f"{'ok' if ok else 'refused'} {key[:120]}")
            # "acted" means an order about it passed, not that the lane had a turn
            if ok:
                it["acted_days"] = self.days
            if ok and it["state"] == "open":
                it["state"] = "acted"
                self._emit("acted", it, action=key[:160])

    # --- snapshots ------------------------------------------------------------------------

    def snapshot(self, snap, prev=()):
        t0 = time.perf_counter()
        if snap.get("date"):
            self._set_date(snap["date"])
        light = bool(snap.get("light"))
        wars = snap.get("wars") or {}
        self.at_war = bool(wars.get("at_war"))
        ops = ((snap.get("executor") or {}).get("operations") or {})
        if not light:
            self.ops_executing = any((o or {}).get("phase") == "executing" for o in ops.values())
        fs = snap.get("findings")
        if fs is None:
            fs = findings_mod.findings(snap, list(prev))
        self._wars_read(*closure.wars_occupancy(snap))
        reg_changed = False
        if not light:
            reg = relevance.regime(snap)
            if reg is not None and self.regime is not None and reg != self.regime:
                reg_changed = True
                self.moot = {}
                self.pending.append({"t": round(time.time(), 1), "date": self.date, "event": "regime_changed",
                                     "from": list(self.regime), "to": list(reg)})
            if reg is not None:
                self.regime = reg
            self._recheck(snap, reg_changed)
        stale = []
        if not light:
            # the sinks and slots (sinks.py): computed here too, so a replay of a run recorded
            # before them shows what they would have caught
            seen_codes = {(f.get("code"), f.get("subject")) for f in fs}
            fs = list(fs) + [f for f in sinks_mod.findings(snap, list(prev))
                             if (f["code"], f.get("subject")) not in seen_codes]
        present = set()
        for f in fs:
            code = str(f.get("code") or "finding")
            origin = "omission" if f.get("owner") in ("server omissions",) else "snapshot"
            if light and origin != "omission":
                continue
            parent = closure.echo_parent(code, f.get("subject"))
            if parent is not None:
                # the executor's wake row for an open issue (or a lane wait on it) coming back: the
                # parent seen again, never a fault of its own; an echo of an issue this detector
                # does not hold open is dropped
                p = self.issues.get(parent)
                if p is not None and not closure.is_closed(p):
                    p["echoes"] = p.get("echoes", 0) + 1
                continue
            key = f"{code}:{f.get('subject')}" if f.get("subject") else code
            if held_state(key) in self.ours_again:
                continue  # the executor's duty row (or a stale finding) for a state the game reads as ours
            why = self.moot.get(key)
            if why is None and not light:
                why = relevance.moot(code, f.get("subject"), snap, self.at_war, reg_changed)
                if why in ("war_ended", "regime_changed", "country_gone"):
                    self.moot[key] = why  # not raised again while this regime lasts
            if why is not None:
                # the subject is gone: not raised (a row still arriving is counted as stale); an open issue
                # is left to the disappearance below, where its class's reader names the cause
                stale.append((key, why, origin))
                continue
            sev = f.get("severity") or "medium"
            esc = True
            if code.startswith("frame_") or code.startswith("game_alert"):
                # a game alert a lane owns escalates once its deadline passes acted-but-open (the
                # lane acted and the flag stayed); an alert no lane owns stays a quiet row
                sev, esc = "low", R.lane_of(code) not in (None, "alerts")
            if code in ("executor_repeated_refusal", "plan_item_blocked"):
                esc = False  # the executor's ledger: answered by lessons, reported at the gate
            lane = R.executor_owner_lane(f.get("numbers") or {})
            if lane is None and code in ("lane_wait_outlived", "lane_silent"):
                lane = R.lane_of(f.get("subject") or "")
            subject = f.get("subject")
            if subject is None and code.startswith("duty:"):
                subject = relevance.split(code)[1]  # the duty row's subject, for the closure reader
            it = self.raise_issue(key, code, f.get("text") or code, sev, f.get("numbers"), origin=origin,
                                  subject=subject, escalate=esc, lane=lane)
            note = (f.get("numbers") or {}).get("owner_note") or (f.get("numbers") or {}).get("note")
            if note:
                # the owning rule's own stated reason: what the lane answered when it had its turn
                it["lane_reason"] = str(note)[:300]
            present.add(key)
        if light:
            for key in self._plan_rules(snap):  # dated checkpoints need no full snapshot
                present.add(key)
        else:
            for key in self._trends(snap, prev):
                present.add(key)
            self._stale_rows(stale, present)
            self._idle_rows(snap, present)
            for k, v in (snap.get("read_errors") or {}).items():
                key = f"read_errors:{k}"
                self.raise_issue(key, "read_errors", f"the snapshot's {k} read failed: {str(v)[:120]}",
                                 "medium", origin="snapshot", subject=k)
                present.add(key)
        lit = {a.get("alert") for a in snap.get("alerts") or [] if a.get("alert")} if not light else set()
        for it in list(self.issues.values()):
            if closure.is_closed(it) or it["key"] in present:
                continue
            if held_state(it["key"]) in self.ours_again:
                continue  # closed by _wars_read with the date the game read the state back
            if f"game_alert:{it['code']}" in present or f"duty:{it['key']}" in present or it["code"] in lit:
                # test beds: the condition still seen under another name (the same alert filed as
                # game_alert:<name>, a condition as its duty, an alert still lit) is not gone
                continue
            if it["origin"] == "omission" or (not light and it["origin"] == "snapshot"):
                self._mark_reorganised(it)
                if it["code"] == "checkpoint_missed":
                    it["met"] = self._checkpoint_met(str(it.get("subject")))
                # gone from the read: the class's subject reader says why (closure.judge)
                outcome, cause = closure.judge(it, snap, list(prev))
                self.close(it, outcome, cause, "no longer in the " + ("wake read" if light else "snapshot"))
        if not light:
            self.overhead_ms.append(round((time.perf_counter() - t0) * 1000, 2))

    def _recheck(self, snap, reg_changed):
        """When the regime changes (country name or war state) or the country is gone, every open issue is
        re-judged: the old regime's dated checkpoints close as regime_changed, everything as country_gone,
        whatever its origin. War-only classes and gone subjects stop being raised in the loop below and close
        by the disappearance rule, whose reader names the cause (relevance.py)."""
        if not reg_changed and not relevance.country_gone(snap):
            return
        for it in list(self.issues.values()):
            if closure.is_closed(it):
                continue
            why = relevance.moot(it.get("code"), it.get("subject"), snap, self.at_war, reg_changed)
            if why in ("regime_changed", "country_gone"):
                self.moot[it["key"]] = why
                self.close(it, closure.ENDED_UNKNOWN, why, "its subject is gone: " + why)

    IDLE_HIGH = ("focus", "research_slot", "military_factories")

    def _idle_rows(self, snap, present):
        """Each idle fact of the snapshot as an issue row with its days idle (idle_rows.py); a fact the
        snapshot did not read keeps its issue as it is (never closed by a missing read)."""
        for r in self.idle_rows.step(snap, self.days, self.plan):
            k = r["key"]
            if r["idle"] is True:
                sev = "high" if r["fact"] in self.IDLE_HIGH or r.get("at_cap") else "medium"
                nums = {x: r.get(x) for x in ("amount", "level", "since", "days_idle", "at_cap") if r.get(x) is not None}
                self.raise_issue(k, f"idle:{r['fact']}", f"{r['text']}; idle {r['days_idle']:g} game days "
                                 f"since {r['since']}", sev, nums, lane=r["lane"], origin="snapshot",
                                 subject=r.get("subject"))
                present.add(k)
            elif r["idle"] is None and k in self.issues:
                present.add(k)

    def _stale_rows(self, stale, present):
        """One technical issue for the rows that keep arriving after their subject is gone (the executor's
        omission list carrying a finished war): their count and a few keys, never one row each."""
        rows = [k for k, why, origin in stale if origin == "omission"]
        if not rows:
            return
        whys = {}
        for k, why, origin in stale:
            if origin == "omission":
                whys[why] = whys.get(why, 0) + 1
        self.raise_issue("stale_rows", "stale_rows",
                         f"the executor still lists {len(rows)} row(s) whose subject is gone "
                         f"({', '.join(f'{w} {n}' for w, n in sorted(whys.items()))}), e.g. {', '.join(rows[:3])}",
                         "medium", {"rows": len(rows), "by_cause": whys, "keys": rows[:12]},
                         lane="executor", origin="snapshot")
        present.add("stale_rows")

    def _note_reorg(self, kind, action):
        """A verified order of ours that merges, renames or disbands units, whoever sent it (the
        executor's ledger, a player tool's call): the names it may make vanish."""
        if not closure.is_reorg(kind):
            return
        for name in closure.reorg_names(action):
            self.reorg[name.strip()] = self.days

    def _mark_reorganised(self, it):
        """An issue about a unit our own recorded order reorganised during the issue's life."""
        since = it.get("first_days")
        for name in closure.members(it):
            d = self.reorg.get(name.strip(), "none")
            if d != "none" and (since is None or d is None or d >= since - 1):
                it["reorganised"] = True
                return

    def _trends(self, snap, prev):
        """Gameplay rules beyond the sitrep's findings; returns the keys raised."""
        out = []
        trig = str(snap.get("trigger") or "")
        land = snap.get("land") or {}
        # the planning bonus at a declaration
        if "war_declared" in trig:
            low = []
            for a in land.get("armies") or []:
                pl = (a.get("planning") or {}).get("mean")
                # only an attacking army plans for the war's first blow: a hold (area defence, a
                # front with no offensive) builds no planning to spend (s7n: the Westwall armies
                # were counted as attackers with 0 planning)
                attacking = any(o.get("offensives") or o.get("kind") in ("offensive", "spearhead")
                                for o in a.get("orders") or [])
                if attacking and pl is not None and pl < 0.1 and (a.get("divisions") or 0) > 0:
                    low.append((a.get("army"), pl))
            if low:
                key = "planning_low_at_declaration:" + trig
                names = ", ".join(f"{n} {p:.2f}" for n, p in low[:4])
                self.raise_issue(key, "planning_low_at_declaration",
                                 f"war declared ({trig}) with {len(low)} attacking army(ies) near zero planning "
                                 f"({names}): the front was drawn too late or redrawn", "high",
                                 {"armies": len(low)})
                out.append(key)
        # supply collapsing while an operation executes
        st = snap.get("stacking") or {}
        mean = st.get("supply_mean")
        if self.ops_executing and mean is not None and prev:
            back = findings_mod.lookback(snap, list(prev), 14)
            was = ((back or {}).get("stacking") or {}).get("supply_mean")
            if was is not None and was - mean >= 15 and mean < 60:
                key = "supply_collapsing"
                self.raise_issue(key, "supply_collapsing",
                                 f"mean division supply fell from {was:.0f}% to {mean:.0f}% in 14 days while an "
                                 f"operation executes", "high", {"was": was, "now": mean})
                out.append(key)
        key = self._war_silence()
        if key:
            out.append(key)
        out += self._plan_rules(snap)
        return out

    def _war_silence(self):
        """An executing operation and no army order for three game days (checked at every dated read,
        not only at snapshots: a week between snapshots hides a silent first week of war)."""
        if self.ops_executing and self.at_war and self.exec_last_army_days is not None and \
                self.days is not None and self.days - self.exec_last_army_days >= 3:
            key = "war_orders_silent"
            self.raise_issue(key, "war_orders_silent",
                             f"an operation executes and the executor sent no army order for "
                             f"{self.days - self.exec_last_army_days:.0f} game days", "high",
                             {"days": round(self.days - self.exec_last_army_days, 1)}, origin="clock")
            return key
        return None

    def _doctrine_done_not_held(self, snap):
        """A doctrine entry the executor counts done (plan_state done doc:id:<id>, or <id>:grand) whose
        grand doctrine or subdoctrine the game's doctrine read does not hold: the plan says adopted, the
        game says not (build-up 1, 29 Nov 2026: Grand Battleplan counted done from 1936.12 while every
        snapshot read Mobile Warfare, and the war legs inherited the mark)."""
        out = []
        folders = (snap.get("doctrines") or {}).get("folders") or []
        if not folders:
            return out
        done = self.plan_state.get("done") or {}
        grands = {f.get("grand_doctrine") for f in folders if f.get("grand_doctrine")}
        subs = {t.get("subdoctrine") for f in folders for t in f.get("tracks") or [] if t.get("subdoctrine")}
        for e in self.plan.get("doctrines") or []:
            if not isinstance(e, dict) or not e.get("id"):
                continue
            k = f"doc:id:{e['id']}"
            grand = e.get("grand_doctrine") or None
            sub = e.get("subdoctrine") or e.get("doctrine") or None
            missing = []
            if grand and (f"{k}:grand" in done or (not sub and k in done)) and grand not in grands:
                missing.append(grand)
            if sub and k in done and sub not in subs and sub not in grands:
                missing.append(sub)
            if not missing:
                continue
            key = f"doctrine_done_not_held:{e['id']}"
            self.raise_issue(key, "doctrine_done_not_held",
                             f"plan says adopted, game says not: doctrine entry {e['id']} counts done but the "
                             f"game holds {', '.join(sorted(grands)) or 'no grand doctrine'} and not "
                             f"{', '.join(missing)}", "high", {"missing": missing}, subject=e["id"],
                             tool="hoi4_doctrine_adopt")
            out.append(key)
        return out

    def _checkpoint_numbers(self, cp):
        """The executor's gauge of a missed checkpoint: its rows not holding at the last judgement
        (plan_state strategy.checkpoint_unmet: [not holding, rows]); the executor's measure of a
        checkpoint_missed step reads `unmet` (plan_oblige.rs GAUGES): fewer is better."""
        musts = cp.get("must") or []
        row = ((self.plan_state.get("strategy") or {}).get("checkpoint_unmet") or {}).get(cp["id"])
        if isinstance(row, list) and len(row) > 1 and all(isinstance(x, int) for x in row[:2]):
            return {"unmet": row[0], "conditions": row[1]}
        return {"conditions": len(musts) if isinstance(musts, list) else 1}

    def _checkpoint_met(self, cp_id, hour=None):
        """The executor settled the checkpoint met (plan_state strategy.checkpoints: [hour, true])."""
        done = ((self.plan_state.get("strategy") or {}).get("checkpoints") or {})
        settled = done.get(cp_id)
        return isinstance(settled, list) and len(settled) > 1 and settled[1] is True and \
            (hour is None or settled[0] <= hour)

    def offers_check(self):
        """The war lane's open offers (plan_state oblige.last, "own soil N: k options offered,
        default ARMY at hour H") naming one army the default for several states. An army holds one
        commitment (oblige.committed), so all but one of those defaults cannot be carried out."""
        last = ((self.plan_state or {}).get("oblige") or {}).get("last") or {}
        by = {}
        for row in last.values():
            m = re.search(r"(?:own soil|threatened) (\d+): \d+ options? offered, default (.+?) at hour",
                          str((row or {}).get("outcome") or ""))
            if m:
                by.setdefault(m.group(2), set()).add(int(m.group(1)))
        out = []
        for army, states in sorted(by.items()):
            if len(states) < 2:
                continue
            key = f"default_overcommitted:{army}"
            st = sorted(states)
            self.raise_issue(key, "default_overcommitted",
                             f"{army} is the default answer for {len(st)} states at once "
                             f"({', '.join(map(str, st[:12]))}): it can carry out one; give the others their own "
                             f"formation or a fallback order", "high", {"states": st, "count": len(st)},
                             origin="snapshot", subject=army, lane="war")
            out.append(key)
        return out

    def _plan_rules(self, snap):
        out = []
        hour = (snap.get("executor") or {}).get("game_hour")
        for cp in self.plan.get("checkpoints") or []:
            if not isinstance(cp, dict) or not cp.get("id") or not cp.get("by"):
                continue
            by = game_days(cp["by"])
            if by is None or self.days is None or self.days <= by:
                continue
            if not self._checkpoint_met(cp["id"], hour):
                key = f"checkpoint_missed:{cp['id']}"
                self.raise_issue(key, "checkpoint_missed",
                                 f"checkpoint {cp['id']} (by {cp['by']}: {', '.join(map(str, cp.get('must') or []))[:120]}) "
                                 f"is past and not met; the plan says: {cp.get('else') or 'nothing'}", "high",
                                 self._checkpoint_numbers(cp),
                                 subject=cp["id"], lane=R.checkpoint_lane(cp.get("must")))
                out.append(key)
        out.extend(self._doctrine_done_not_held(snap))
        out.extend(self.offers_check())
        fielded = (snap.get("land") or {}).get("division_count")
        rows = (self.plan.get("force_design") or {}).get("land") if isinstance(self.plan.get("force_design"), dict) else None
        if fielded and isinstance(rows, list) and self.days is not None:
            due = sum(int(r.get("count") or 0) for r in rows if isinstance(r, dict) and r.get("ready")
                      and (game_days(r["ready"]) or 1e9) <= self.days)
            if due and fielded < 0.9 * due:
                key = "force_behind_plan"
                self.raise_issue(key, "force_behind_plan",
                                 f"{fielded} divisions fielded where the plan's force design has {due} ready by "
                                 f"now ({100 * fielded / due:.0f}%): the operations were sized on the forecast",
                                 "medium", {"fielded": fielded, "planned": due})
                out.append(key)
        return out

    # --- logs ------------------------------------------------------------------------------

    def call(self, c):
        """One calls.jsonl record (a call through the run's broker)."""
        actor = c.get("source") or "player"
        self._hand = actor == "player" and not self.player_model
        try:
            self._call(c, actor)
        finally:
            self._hand = False

    def _call(self, c, actor):
        tool, args, body = c.get("tool") or "", c.get("args") or {}, c.get("body")
        code = _err_code(body) if c.get("isError") or _err_code(body) else None
        st = self.tool_stats[tool]
        if code:
            st[1] += 1
        else:
            st[0] += 1
        is_act = isinstance(args, dict) and bool(args.get("request_id"))
        self._tool_result(actor, tool, _key_args(args), code, c.get("ms"), is_act)
        if not code and is_act and _receipt_status(body) in ("NotApplied", "Diverged"):
            self._readback(actor, tool, _key_args(args))
        if not code and is_act and _receipt_status(body) == "Verified":
            self._verified(actor, tool, _key_args(args))
            self._note_reorg(tool[5:] if tool.startswith("hoi4_") else tool, args)
        self._below_history(tool)
        if not code and tool == "hoi4_wars":
            self._wars_read(*closure.wars_answer_occupancy(body), whole=True)

    def _wars_read(self, occupied, ours, whole=False):
        """A read of which own states the enemy holds (occupied) and which we control (ours), as state-id
        strings, either None when the read does not say. A state read as ours (in `ours`, or missing from a
        `whole` occupied list: the hoi4_wars answer) closes its own_state_enemy_held issue and the duty row for
        it as retaken, at the read's date; a state read as occupied again is open to them again. A light read
        (no control list) only ever reopens."""
        for sid in occupied or ():
            self.ours_again.pop(sid, None)
        for it in list(self.issues.values()):
            sid = held_state(it["key"])
            if sid is None or closure.is_closed(it):
                continue
            back = (ours is not None and sid in ours) or (whole and occupied is not None and sid not in occupied)
            if back and sid not in (occupied or ()):
                self.ours_again[sid] = self.date
                self.close(it, closure.RESOLVED, "retaken", f"the game's wars read at {self.date}: the state is ours")

    def server_action(self, a):
        """One [action] line of the server (the executor's own calls are marked executor:true)."""
        health = a.get("input_health")
        if isinstance(health, dict) and health.get("code"):
            # the game clock stood still after one of our keys (macOS menu tracking: one Escape
            # was sent), whoever sent the key
            code = health["code"]
            self.raise_issue(code, code, health.get("detail") or code, severity="high",
                             numbers={k: health.get(k) for k in ("stalled_ms", "menu_tracking",
                                                                 "escape_sent", "clock_moved")},
                             tool=a.get("tool"), origin="server")
        if not a.get("executor"):
            return
        tool = a.get("tool") or ""
        rid = a.get("request_id")
        action = self.req_action.get(rid)
        key = _action_key(action) if action else ""
        code = None if a.get("ok") else (a.get("error") or "error")
        if not rid and not code:
            return  # the executor's reads: only their failures matter
        st = self.tool_stats[tool]
        st[0 if not code else 1] += 1
        self._tool_result("executor", tool, key or tool, code, a.get("ms"), False)
        if rid and code:
            if rid in self.counted:
                r = self.refusals.get(("executor", key))
                if r and r[0] == "not_applied":
                    r[0] = code
            else:
                self.counted.add(rid)
                self.req_code[rid] = code
                self._refused("executor", tool, key or f"{tool} (refused before input)", code)

    def action(self, a, utc=None):
        """One final game-actions.jsonl record (the executor's order and its read-back)."""
        action = a.get("action") or {}
        if a.get("id"):
            self.req_action[a["id"]] = action
            if len(self.req_action) > 5000:
                for k in list(self.req_action)[:1000]:
                    del self.req_action[k]
        kind = str(action.get("kind") or "")
        key = _action_key(action)
        status = a.get("status")
        if status == "Dispatching":
            return  # the order is known by its request id before the server's line about it
        self.exec_acts += 1
        self.exec_last_days = self.days
        if kind.startswith("army"):
            self.exec_last_army_days = self.days
            ws = self.issues.get("war_orders_silent")
            if ws and not closure.is_closed(ws) and status == "Verified":
                self.resolve(ws, "an army order went out")
        self._acted(action, key, status == "Verified")
        if status == "Verified":
            self._note_reorg(kind, action)
            self._verified("executor", "hoi4_" + kind, key)
            self._clear_refusal("executor", key)
        elif status == "Diverged":
            self._readback("executor", "hoi4_" + kind, key)
        elif status == "NotApplied" and a.get("id") not in self.counted:
            self.counted.add(a.get("id"))
            self._refused("executor", "hoi4_" + kind, key, self.req_code.get(a.get("id"), "not_applied"))

    def outcome(self, rec):
        """One line of RUN/issue_outcomes.jsonl: what the executor lane did with an issue it was
        offered (acted / refused / waiting / cannot, with the lane's own reason)."""
        for it in self.issues.values():
            if it["id"] == rec.get("id") and not closure.is_closed(it):
                it["lane_outcome"] = {k: rec.get(k) for k in ("outcome", "reason", "lane", "hour")}
                if rec.get("outcome") == "worse":
                    self._emit("worse", it, reason=str(rec.get("reason") or "")[:200])
                if rec.get("reason"):
                    it["lane_reason"] = str(rec["reason"])[:300]
                self.idle.answer(it, rec.get("outcome"), rec.get("reason"))
                if rec.get("outcome") in ("waiting", "cannot"):
                    self._emit("lane_answer", it, outcome=rec.get("outcome"), reason=str(rec.get("reason"))[:200])
                return it
        return None

    def rss(self, r):
        gb = r.get("gb")
        key = "memory_growth"
        if gb is None:
            return
        if gb >= 0.85 * self.rss_limit:
            self.raise_issue(key, "memory_growth",
                             f"game memory {gb:.1f} GB of the {self.rss_limit:.1f} GB the run allows: save and "
                             f"restart at a segment boundary before it slows or crashes", "high", {"gb": gb},
                             origin="memory")
        elif key in self.issues:
            self.resolve(self.issues[key], f"memory {gb:.1f} GB")

    def clock(self, date, paused, utc):
        """A dated read: the game not advancing while unpaused."""
        if not date:
            return
        self._set_date(date)
        self._war_silence()
        key = "game_not_advancing"
        if paused:
            self.unpaused_since = None
            return
        if self.unpaused_since is None or self.unpaused_since[0] != date:
            self.unpaused_since = (date, utc)
            if key in self.issues and not closure.is_closed(self.issues[key]):
                self.resolve(self.issues[key], "the date moves again")
            return
        if utc is not None and self.unpaused_since[1] is not None and utc - self.unpaused_since[1] >= 180:
            self.raise_issue(key, "game_not_advancing",
                             f"the game reads unpaused at {date} for {utc - self.unpaused_since[1]:.0f} s and its "
                             f"date does not move (hung, a modal window, or the speed lost)", "high",
                             {"seconds": round(utc - self.unpaused_since[1])}, origin="clock")

    # --- log rules ---------------------------------------------------------------------------

    def _log_issue(self, key, code, text, severity, numbers, tool, lane=None, actor=None):
        # the executor's own refusals are answered by its ledger and the lessons (Tier 0), never by
        # a model: they go to the gate packet; the player's are escalated to the player itself
        it = self.raise_issue(key, code, text, severity, numbers, tool=tool, lane=lane, origin="log",
                              subject=tool, escalate=actor != "executor")
        it["actor"] = actor
        it["last_days"] = self.days
        n = (numbers or {}).get("times") or (numbers or {}).get("in_row") or 0
        if n >= 2 and not it.get("repeat_emitted") and code in REPEAT_CODES:
            # the same refusal twice: the lesson writer turns it into a rule for the next try
            it["repeat_emitted"] = True
            self._emit("repeated", it, times=n)
        return it

    def _tool_result(self, actor, tool, key, code, ms, is_act):
        if ms is not None and ms >= 60000 and not tool.startswith("hoi4_wait") and tool != "hoi4_save":
            self._log_issue(f"tool_timeout:{tool}", "tool_timeout",
                            f"{tool} took {ms / 1000:.0f} s ({actor}): a call that long holds the input lane",
                            "medium", {"ms": ms}, tool, actor=actor)
        if tool == "hoi4_save":
            self._save(code)
        if not code:
            for k in [k for k in self.fail_streak if k[0] == actor and k[1] == tool]:
                del self.fail_streak[k]
            fk = f"tool_failing:{tool}"
            if fk in self.issues and not closure.is_closed(self.issues[fk]):
                self.resolve(self.issues[fk], f"{tool} succeeded")
            return
        kind = R.error_kind(code)
        if kind == "noop":
            self._log_issue(f"noop_call:{tool}", "noop_call",
                            f"{tool} ({actor}) answered {code}: the order asked for what already holds "
                            f"(last {key[:100]})", "low", {"code": code}, tool, actor=actor)
            return
        streak_key = (actor, tool, code)
        self.fail_streak[streak_key] += 1
        n = self.fail_streak[streak_key]
        if kind == "tool_use" and (actor != "executor" or n >= FAIL_STREAK):
            self._log_issue(f"invalid_arguments:{tool}:{code}", "invalid_arguments",
                            f"{tool} refused {code} ({actor}, {n} in a row; last args {key[:100]}): the call is "
                            f"wrong, not the game", "medium", {"in_row": n, "code": code}, tool, actor=actor)
        elif kind == "technical" and n >= FAIL_STREAK and tool != "hoi4_save":
            self._log_issue(f"tool_failing:{tool}", "tool_failing",
                            f"{tool} failed {n} times in a row with {code} ({actor})", "high" if n >= 4 else "medium",
                            {"in_row": n, "code": code}, tool, actor=actor)
        last = self.last_refusal.get((actor, tool))
        if kind == "precondition" and last and last[0] == code and self.days is not None and \
                last[1] is not None and self.days - last[1] <= 1:
            self._log_issue(f"precondition_unmet:{tool}:{code}", "precondition_unmet",
                            f"{tool} refused {code} again within a game day ({actor}): it was called while the "
                            f"cause of its last refusal still held", "medium", {"code": code}, tool, actor=actor)
        self.last_refusal[(actor, tool)] = (code, self.days)
        if is_act or actor != "executor":
            self._refused(actor, tool, key, code)

    def _refused(self, actor, tool, key, code):
        r = self.refusals.get((actor, key))
        if r and (r[0] == code or code == "not_applied" or r[0] == "not_applied"):
            r[1] += 1
            if code != "not_applied":
                r[0] = code
            if r[1] >= 2:
                self._log_issue(f"refusal_retried_unchanged:{actor}:{key}", "refusal_retried_unchanged",
                                f"{actor} sent `{tool} {key[:140]}` {r[1]} times and it was refused each time "
                                f"({r[0]})", "high" if r[1] >= 4 else "medium", {"times": r[1], "code": r[0]},
                                tool, actor=actor)
        else:
            self.refusals[(actor, key)] = [code, 1, self.days]

    def _clear_refusal(self, actor, key):
        r = self.refusals.pop((actor, key), None)
        k = f"refusal_retried_unchanged:{actor}:{key}"
        if r and k in self.issues and not closure.is_closed(self.issues[k]):
            self.issues[k]["passed_after"] = r[1]
            self.resolve(self.issues[k], f"the order passed after {r[1]} refusals ({r[0]})", cause="passed")

    def _readback(self, actor, tool, key):
        k = f"readback_no_change:{tool}"
        it = self.issues.get(k)
        n = (it["numbers"].get("times", 0) if it and not closure.is_closed(it) else 0) + 1
        self._log_issue(k, "readback_no_change",
                        f"{tool} ({actor}) read back without the change asked ({n} time(s); last {key[:120]})",
                        "medium", {"times": n}, tool, actor=actor)

    def _verified(self, actor, tool, key):
        q = self.verified[(actor, key)]
        now = self.days if self.days is not None else 0
        while q and now - q[0] > DUP_WINDOW:
            q.popleft()
        q.append(now)
        if len(q) >= 2:
            self._log_issue(f"duplicate_action:{actor}:{key}", "duplicate_action",
                            f"{actor} sent the verified order `{tool} {key[:140]}` {len(q)} times within "
                            f"{DUP_WINDOW} game days", "low" if len(q) == 2 else "medium", {"times": len(q)},
                            tool, actor=actor)

    def _save(self, code):
        key = "save_failing"
        st = self.tool_stats["hoi4_save"]
        if code:
            self.fail_streak[("any", "hoi4_save", "")] += 1
            n = self.fail_streak[("any", "hoi4_save", "")]
            self._log_issue(key, "save_failing",
                            f"hoi4_save failed ({code}); {n} in a row, {st[1]} of {st[0] + st[1]} saves failed in "
                            f"this run", "high" if n >= 2 else "medium", {"in_row": n, "failed": st[1],
                                                                          "calls": st[0] + st[1]},
                            "hoi4_save", lane="saves")
        else:
            self.fail_streak[("any", "hoi4_save", "")] = 0
            if key in self.issues and not closure.is_closed(self.issues[key]):
                self.resolve(self.issues[key], "a save was written")

    def _below_history(self, tool):
        h = self.history.get(tool)
        ok, fail = self.tool_stats[tool]
        if not h or ok + fail < 6 or (h.get("ok", 0) + h.get("fail", 0)) < 10:
            return
        hist = h["ok"] / (h["ok"] + h["fail"])
        now = ok / (ok + fail)
        key = f"tool_below_history:{tool}"
        if now < hist - 0.25:
            self._log_issue(key, "tool_below_history",
                            f"{tool} succeeds {100 * now:.0f}% in this run ({ok}/{ok + fail}) against "
                            f"{100 * hist:.0f}% in earlier runs", "medium", {"now": now, "history": hist}, tool)
        elif key in self.issues and not closure.is_closed(self.issues[key]) and now >= hist - 0.1:
            self.resolve(self.issues[key], "back to its usual rate")

    def executor_silent_check(self):
        if self.days is None or self.exec_last_days is None:
            return
        open_idle = [i for i in self.issues.values() if not closure.is_closed(i) and i["class"] == "idling"]
        key = "executor_silent"
        if self.days - self.exec_last_days >= 30 and open_idle:
            self.raise_issue(key, "executor_silent",
                             f"the executor's last order was {self.days - self.exec_last_days:.0f} game days ago "
                             f"while {len(open_idle)} idling issue(s) stay open", "high", origin="clock")
        elif key in self.issues and not closure.is_closed(self.issues[key]) and self.days - self.exec_last_days < 1:
            self.resolve(self.issues[key], "the executor acts again")

    # --- outputs ---------------------------------------------------------------------------------

    def open_issues(self):
        rows = [i for i in self.issues.values() if not closure.is_closed(i)]
        rows.sort(key=lambda i: (not i["overdue"], SEV_ORDER.get(i["severity"], 3), i["first_seen"] or ""))
        return rows

    def open_rows(self, limit=OPEN_ROWS):
        """The rows of issues_open.json and what was cut per severity. The old cut (first 60,
        overdue first) dropped all 19 enemy-held own states on the 1940 save. Ordered by severity then
        age; every row of the top severity present is kept whatever the limit; the rest fill up to it."""
        rows = [i for i in self.issues.values() if not closure.is_closed(i)]
        rows.sort(key=lambda i: (SEV_ORDER.get(i["severity"], 3), i["first_seen"] or "", i["id"]))
        if not rows:
            return [], {}
        top = SEV_ORDER.get(rows[0]["severity"], 3)
        keep = [i for i in rows if SEV_ORDER.get(i["severity"], 3) == top]
        keep += [i for i in rows if SEV_ORDER.get(i["severity"], 3) != top][:max(0, limit - len(keep))]
        kept = {i["id"] for i in keep}
        cut = {}
        for i in rows:
            if i["id"] not in kept:
                cut[i["severity"]] = cut.get(i["severity"], 0) + 1
        return keep, cut

    def flush(self):
        if not self.write:
            self.pending.clear()
            return
        if self.pending:
            with open(os.path.join(self.out, "issues.jsonl"), "a", encoding="utf-8") as f:
                for rec in self.pending:
                    f.write(json.dumps(rec, ensure_ascii=False, separators=(",", ":")) + "\n")
            self.pending.clear()
        rows, cut = self.open_rows()
        _atomic(os.path.join(self.out, "issues_open.json"), json.dumps({
            "date": self.date, "at_war": self.at_war, "partial": bool(cut), "cut": cut,
            "issues": [dict({k: i.get(k) for k in ("id", "key", "code", "class", "severity", "lane", "tool", "actor",
                                                    "first_seen", "deadline", "deadline_days", "deadline_reason",
                                                    "overdue", "state",
                                                    "text", "lesson", "packet", "answer", "no_effect",
                                                    "numbers")},
                            cause=(i.get("numbers") or {}).get("code"))
                       for i in rows],
            # the executor judges a step whose issue left the open rows by the monitor's word (plan_oblige.rs
            # closes); without `numbers` above its gauges read nothing (every Source::Issue measure was unknown)
            "closed": list(self.recent_closed),
            # the short list (worst first, one row per class or idle sink): what a model or a person reads
            "now": self.now_rows()[0],
            # every idle fact with its days idle (the executor's idle watchdog reads these)
            "idle": [r for r in self.idle_rows.rows if r["idle"] is not False]}, ensure_ascii=False, indent=1))
        _atomic(os.path.join(self.out, "idle_rows.json"), json.dumps(
            {"date": self.date, "rows": self.idle_rows.rows}, ensure_ascii=False, indent=1))
        _atomic(os.path.join(self.out, "issues_counts.json"), json.dumps(self.count_table(), indent=1))
        _atomic(os.path.join(self.out, "ISSUES.md"), self.render())

    def count_table(self):
        return {y: {c: {k: round(v, 1) for k, v in d.items()} for c, d in cl.items()}
                for y, cl in sorted(self.counts.items())}

    def now_rows(self, limit=NOW_ROWS):
        """The short list of what matters now, worst first: one row per class of problem (a finding and the
        executor's duty row for it, and all its subjects, are one row; the issues of one idle sink are one
        row), ordered by severity, overdue, then days open. Each row says how many open issues it stands for."""
        groups = {}
        for i in self.issues.values():
            if closure.is_closed(i):
                continue
            sink = idle_mod.sink_of(i)
            name, sub = relevance.split(i.get("code"), i.get("subject"))
            # one row per idle sink, else per class (its subjects are counted in stands_for)
            g = ("sink", sink) if sink else ("class", name)
            groups.setdefault(g, []).append(i)

        def rank(i):
            days = (self.days - i["first_days"]) if self.days is not None and i.get("first_days") is not None else 0
            return (SEV_ORDER.get(i["severity"], 3), not i["overdue"], -days, i["id"])
        out = []
        for g, members in groups.items():
            members.sort(key=rank)
            i = members[0]
            days = (self.days - i["first_days"]) if self.days is not None and i.get("first_days") is not None else None
            out.append({"id": i["id"], "key": i["key"], "class": i["class"], "severity": i["severity"],
                        "overdue": i["overdue"], "days_open": round(days, 1) if days is not None else None,
                        "lane": i.get("lane"), "sink": g[1] if g[0] == "sink" else None,
                        "text": str(i.get("text") or "")[:220], "stands_for": len(members)})
        out.sort(key=lambda r: (SEV_ORDER.get(r["severity"], 3), not r["overdue"], -(r["days_open"] or 0), r["id"]))
        return out[:limit], len(out)

    def render(self, limit=NOW_ROWS):
        rows = self.open_issues()
        by = defaultdict(int)
        for i in rows:
            by[i["class"]] += 1
        head = ", ".join(f"{c} {by[c]}" for c in R.CLASSES if by[c]) or "none"
        now, groups = self.now_rows(limit)
        lines = [f"# Now at {self.date}: {len(now)} of {groups} things wrong ({len(rows)} open issues: {head})", "",
                 "worst first (severity, overdue, days open); one row per class or idle sink; the full list is "
                 "issues_open.json", ""]
        by_id = {i["id"]: i for i in rows}
        for r in now:
            i = by_id[r["id"]]
            mark = "OVERDUE " if r["overdue"] else ""
            st = "" if i["state"] == "open" else f" [{i['state']}]"
            if i.get("no_effect") and i["state"] == "open":
                st = f" [acted {i['no_effect']}x, no effect]"
            more = f" (+{r['stands_for'] - 1} more of it)" if r["stands_for"] > 1 else ""
            lines.append(f"- {mark}{r['severity']} {r['days_open']:g} d {r['id']} {r.get('lane') or i.get('tool') or '-'}"
                         f"{st}: {r['text'][:180]}{more}" if r["days_open"] is not None else
                         f"- {mark}{r['severity']} {r['id']} {r.get('lane') or '-'}{st}: {r['text'][:180]}{more}")
        if groups > len(now):
            lines.append(f"- ... {groups - len(now)} more classes in issues_open.json")
        return "\n".join(lines) + "\n"


HELD = "own_state_enemy_held:"


def held_state(key):
    """The state an own_state_enemy_held issue or its duty row (duty:own_state_enemy_held:<state>) is about."""
    key = str(key or "")
    if key.startswith("duty:"):
        key = key[5:]
    return key[len(HELD):] or None if key.startswith(HELD) else None


def _atomic(path, text):
    tmp = path + ".tmp"
    with open(tmp, "w", encoding="utf-8") as f:
        f.write(text)
    os.replace(tmp, path)
