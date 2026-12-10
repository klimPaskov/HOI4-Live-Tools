"""The run monitor: the issue detector, lessons, escalations and gate packets over one run.

`Monitor(run_dir).poll()` reads what the run's logs gained since the last poll (live: `observe.py
watch RUN` beside the state recorder); `Monitor(run_dir, out_dir).replay()` runs the same code over a
finished run in time order and says what it would have caught and when. No model is called by the
monitor itself unless an answer command is configured for escalations (MONITOR_ANSWER_CMD).
"""
from __future__ import annotations

import json
import os
import sys
import time
from collections import deque

from ..analytics import war_value
from . import answer, budget, cleanliness, costs, gamerules
from . import issue_rules
from .escalation import ESCALATIONS_PER_YEAR, ONSET, Escalator, gate_kind, gate_packet, rank as esc_rank

ESCALATING = ("open", "overdue", "recurred", "stale", "worse", "acted_no_effect")


def esc_family(code):
    return issue_rules.family(code)
from .issues import Detector, _atomic
from .lessons import LESSON_EVENTS, RUN_LESSONS, LessonStore, lessons_from_issue, refusal_cause, store_dir
from .runlogs import RunLogs, body_date, now_snapshot


def _load(path, default=None):
    try:
        with open(path, encoding="utf-8") as f:
            return json.load(f)
    except (OSError, ValueError):
        return default


class Monitor:
    def __init__(self, run_dir, out_dir=None, replay=False, store=None, game_version=None, per_year=None,
                 history=None, bed=None):
        self.run = run_dir
        self.out = out_dir or run_dir
        os.makedirs(self.out, exist_ok=True)
        self.name = os.path.basename(os.path.abspath(run_dir))
        # a test bed's stated preconditions ({"name", "preconditions"}), given by the bed harness:
        # every lesson this run writes carries them
        self.bed = bed
        self.replaying = replay
        self.plan = _load(os.path.join(run_dir, "plan.json"), {}) or {}
        if not os.environ.get("HOI4_GAME_DIR") and not gamerules.DEFAULT_DIR:
            gamerules.DEFAULT_DIR = gamerules.game_dir_of_run(run_dir)
            gamerules.DEFAULT_MODS = gamerules.mods_of_run(run_dir)
        self.plan_name = ((self.plan.get("_meta") or {}).get("name") if isinstance(self.plan.get("_meta"), dict)
                          else None) or self.name
        self.store_path = store or store_dir(run_dir)
        hist = history if history is not None else _load(os.path.join(self.store_path, "tool_stats.json"), {})
        self.lessons = LessonStore(self.store_path, game_version or os.environ.get("HOI4_GAME_VERSION", ""))
        # the run's own repeat lessons (one order refused unchanged): in the run folder, read by the executor
        self.run_lessons = LessonStore(os.path.join(self.out, RUN_LESSONS),
                                       game_version or os.environ.get("HOI4_GAME_VERSION", ""))
        self.det = Detector(self.out, plan=self.plan, plan_state=self._plan_state(), history=hist)
        # the yearly count only stops a runaway; the money caps (budget.py) bound the spend (24 here
        # skipped 86 of 117 escalations in cmps1 and 102 of 127 in cmph1, 27 Nov 2026)
        self.esc = Escalator(self.out, per_year=per_year or ESCALATIONS_PER_YEAR, lessons=self.lessons,
                             run_name=self.name,
                             live=not replay)
        self.budget = budget.Budget()
        # escalate on news only (HOI4_MONITOR_STANDING=1 restores escalating standing conditions,
        # for the replay comparison)
        self.onset_only = os.environ.get("HOI4_MONITOR_STANDING") != "1"
        self.reviews = {}            # game year -> gate reviews asked
        self.last_sync = 0.0
        self.stop_written = False
        self.det.listeners.append(self._on_event)
        self.det.lessons = self.lessons
        self.logs = RunLogs(run_dir)
        self.prev = deque(maxlen=12)
        self.country = None
        self.last_gate_seq = 0
        self.last_snap_date = None
        self.last_gate_date = None   # game date of the last gate (or of the first snapshot): the 60-day gate
        self.poll_ms = []
        # one "are we winning" value per war per game day (hoi4_live/analytics/war_value.py), written beside the
        # issues: RUN/war_value.jsonl is what the judge, the stage writer and the post-mortem read
        self.war_value = war_value.Recorder(self.out, self.plan)
        self.esc.war_values = lambda: dict(self.war_value.rows)
        self.gates = []
        self.lesson_events = 0
        self._esc_queue = []         # (event, issue) raised since the last flush (flush_escalations)
        self.full_seen = False

    def _replayable(self):
        """The run records snapshots (RUN/state): a replay can check what it teaches."""
        if not getattr(self, "_has_state", False):
            try:
                self._has_state = any(n.endswith(".json") for n in os.listdir(os.path.join(self.run, "state")))
            except OSError:
                self._has_state = False
        return self._has_state

    def _plan_state(self):
        return _load(os.path.join(self.run, "plan_state.json"), {}) or {}

    # --- events -------------------------------------------------------------------------------

    def _on_event(self, event, issue):
        if event in ESCALATING and self.esc.trigger(event, issue) or event == "worse":
            # queued: the escalations raised at one read are sent together, own-soil loss first, then by
            # severity (escalation.rank); before, they went out in detection order and the own-soil packet came
            # 11th-12th (live round zr)
            self._esc_queue.append((event, issue))
        le = None
        if event in LESSON_EVENTS and not issue.get("hand"):
            le = lessons_from_issue(self.lessons, issue, event, self.name, self.plan_name, self.country,
                                    bed=self.bed, replayable=self._replayable(),
                                    run_store=getattr(self, "run_lessons", None))
        if event in ("resolved", "failed", "ended_unknown") and not le:
            # the post-mortem's refused lessons: each close that taught nothing, with its cause
            why = refusal_cause(issue, event) or "the store did not take it"
            try:
                with open(os.path.join(self.out, "lessons_refused.jsonl"), "a", encoding="utf-8") as f:
                    f.write(json.dumps({"date": self.det.date, "id": issue["id"], "key": issue["key"],
                                        "event": event, "cause": issue.get("cause"), "why": why},
                                       ensure_ascii=False) + "\n")
            except OSError:
                pass
        if event in LESSON_EVENTS and not issue.get("hand"):
            if le:
                self.lesson_events += 1
                self.det.pending.append({"t": round(time.time(), 1), "date": self.det.date, "event": "lesson",
                                         "id": issue["id"], "key": issue["key"], "lesson": le["id"],
                                         "confidence": le.get("confidence"), "outcome": le.get("outcome")})

    def flush_escalations(self):
        """Send the queued escalations in rank order (escalation.rank). Only news escalates: a standing condition
        is the obligations' (deadlines); an onset issue (escalation.ONSET) is news on onset and again only when
        its facts change (Escalator.consider, D19)."""
        queue, self._esc_queue = self._esc_queue, []
        seen = set()
        for event, issue in sorted(queue, key=lambda q: esc_rank(q[1])):
            if (event, issue["id"]) in seen:
                continue
            seen.add((event, issue["id"]))
            code = issue.get("code")
            open_same = sum(1 for i in self.det.issues.values() if i.get("code") == code
                            and i.get("state") in ("open", "acted", "recurring"))
            if esc_family(code) in ONSET:
                news = "onset" if event in ("open", "recurred") else "facts checked"
            else:
                news = self.esc.news(event, issue, open_same) if self.onset_only else "standing allowed"
            rec = self.esc.consider(event, issue, self.det.date, self.det.at_war, open_same=open_same) \
                if news else None
            if rec:
                self.det._emit("escalated", issue, tier=rec.get("tier", 1), why=rec.get("why"), news=news)

    # --- feeding ------------------------------------------------------------------------------

    def _stream(self, polled):
        rows = []
        for c in polled["calls"]:
            rows.append((float(c.get("utc") or 0), 1, "call", c))
        for a in polled["actions"]:
            rows.append(((a.get("unix_ms") or 0) / 1000.0, -1 if a.get("status") == "Dispatching" else 2, "action", a))
        for a in polled["server"]:
            rows.append(((a.get("unix_ms") or 0) / 1000.0, 0, "server", a))
        for s in polled["snapshots"]:
            rows.append((float(s.get("utc") or 0), 3, "snapshot", s))
        rows.sort(key=lambda r: (r[0], r[1]))
        return rows

    def _read_outcomes(self):
        path = os.path.join(self.run, "issue_outcomes.jsonl")
        out = []
        try:
            with open(path, encoding="utf-8") as f:
                for line in f:
                    try:
                        out.append(json.loads(line))
                    except ValueError:
                        continue
                self.outcome_pos = f.tell()
        except OSError:
            return []
        return sorted(out, key=lambda r: r.get("hour") or 0)

    def _drain_outcomes(self, days):
        """Replay: the outcomes whose game hour is at or before `days` (None: all that are left).
        The executor's hour counts from year -5000 (HOI4's own calendar origin)."""
        rows = getattr(self, "_replay_outcomes", None)
        while rows and (days is None or (rows[0].get("hour") or 0) / 24.0 - 1825000 <= days):
            self.det.outcome(rows.pop(0))

    def feed(self, rows):
        self.det.player_model = os.path.exists(os.path.join(self.run, "player.json"))
        for utc, _, kind, rec in rows:
            if self.replaying and getattr(self, "_replay_outcomes", None) and self.det.days is not None:
                self._drain_outcomes(self.det.days)
            if kind == "call":
                d = body_date(rec.get("body"))
                b = rec.get("body") if isinstance(rec.get("body"), dict) else {}
                now = b.get("now") if isinstance(b.get("now"), dict) else b
                if d:
                    self.det.clock(d, now.get("paused"), utc)
                if isinstance(b, dict) and b.get("player") and not self.country:
                    self.country = b.get("player")
                self.det.call(rec)
                self.esc.note(f"{rec.get('source')} {rec.get('tool')} "
                              f"{'ERR ' + str((b.get('error') or {}).get('code')) if b.get('error') else 'ok'}")
                light = now_snapshot(rec)
                if light and not self.full_seen:
                    self.det.snapshot(light)
            elif kind == "action":
                self.det.action(rec)
                if rec.get("status") == "Dispatching":
                    continue
                self.esc.note(f"executor {(rec.get('action') or {}).get('kind')} {rec.get('status')}")
            elif kind == "server":
                self.det.server_action(rec)
            elif kind == "snapshot":
                self._snapshot(rec)
            self.flush_escalations()

    def judge_rows(self, rows):
        """The operational judge's rows (mcp.stderr `[judge] {row}`) go to the watcher's output, one
        line each: `HH:MM:SS judge {row}` (the row whole, so readers parse from the first `{`), and
        to RUN/judge.jsonl. w215a: the raise reached mcp.stderr and the feed but not watch.out."""
        if not rows:
            return
        try:
            with open(os.path.join(self.out, "judge.jsonl"), "a", encoding="utf-8") as f:
                for r in rows:
                    f.write(json.dumps(r, sort_keys=True) + "\n")
        except OSError:
            pass
        for r in rows:
            print(time.strftime("%H:%M:%S"), "judge", json.dumps(r, sort_keys=True), flush=True)

    def _snapshot(self, snap):
        self.full_seen = True
        self.country = self.country or snap.get("player")
        if not self.replaying:
            self.det.plan_state = self._plan_state()
        self.det.clock(snap.get("date"), snap.get("paused"), snap.get("utc"))
        self.det.snapshot(snap, list(self.prev))
        self.det.executor_silent_check()
        try:
            self.war_value.snapshot(snap)
        except (OSError, ValueError, TypeError, KeyError) as exc:  # a malformed snapshot never stops the monitor
            print("war_value: %s" % exc, file=sys.stderr)
        self.flush_escalations()
        kind = gate_kind(self.last_snap_date, snap, last_gate=self.last_gate_date)
        self.last_snap_date = snap.get("date") or self.last_snap_date
        self.last_gate_date = self.last_gate_date or snap.get("date")
        self.prev.append(snap)
        if kind:
            self.gate(kind, snap)

    def _outcomes(self):
        """New lines of RUN/issue_outcomes.jsonl (the executor's typed answers to offered issues)."""
        path = os.path.join(self.run, "issue_outcomes.jsonl")
        try:
            with open(path, encoding="utf-8") as f:
                f.seek(getattr(self, "outcome_pos", 0))
                lines = f.readlines()
                self.outcome_pos = f.tell()
        except OSError:
            return
        for line in lines:
            try:
                self.det.outcome(json.loads(line))
            except ValueError:
                continue

    def poll(self):
        t0 = time.perf_counter()
        self._outcomes()
        polled = self.logs.poll()
        for r in polled["rss"]:
            self.det.rss(r)
        self.feed(self._stream(polled))
        self.judge_rows(polled.get("judge") or [])
        self.det.flush()
        self.poll_ms.append(round((time.perf_counter() - t0) * 1000, 2))
        del self.poll_ms[:-500]
        try:
            self.budget_poll()
        except Exception as ex:  # the ledger is a report and a guard; it never stops the watch
            print(time.strftime("%H:%M:%S"), "budget poll failed:", repr(ex)[:200], flush=True)
        self._stats()
        return polled

    def replay(self):
        """The whole finished run, in time order; returns the issue events."""
        t0 = time.perf_counter()
        polled = self.logs.poll()
        rows = self._stream(polled)
        self.judge_rows(polled.get("judge") or [])
        # the executor's typed outcomes (RUN/issue_outcomes.jsonl, game hours) go in at their game
        # time, between the rows: applied after the whole run they reached no open issue
        self._replay_outcomes = self._read_outcomes()
        for i in range(0, len(rows), 200):
            self.feed(rows[i:i + 200])
            self.det.flush()
        self._drain_outcomes(None)
        self._outcomes()
        # the executor's final plan_state (a replay has no earlier one): its open offers
        self.det.plan_state = self._plan_state()
        self.det.offers_check()
        for r in polled["rss"]:
            self.det.rss(r)
        self.det.flush()
        self.poll_ms.append(round((time.perf_counter() - t0) * 1000, 2))
        self.close(write_history=False)
        return _read_jsonl(os.path.join(self.out, "issues.jsonl"))

    # --- gates and the end ---------------------------------------------------------------------

    def gate(self, kind, snap):
        snaps_line = ""
        try:
            from .history import load_run
            snaps = load_run(self.run)
            snaps_line = cleanliness.render(self.run, snaps)
        except Exception:  # the gate is written whatever the cleanliness block does
            snaps_line = ""
        text = gate_packet(kind, snap, self.det, self.last_gate_seq, self._costs_line(), snaps_line,
                           budget_line=self.budget.line(self.name))
        os.makedirs(os.path.join(self.out, "gates"), exist_ok=True)
        name = f"{str(snap.get('date') or 'end').replace('.', '')}-{kind}.md"
        _atomic(os.path.join(self.out, "gates", name), text)
        _atomic(os.path.join(self.out, "GATE.md"), text)
        self.last_gate_seq = self.det.seq
        self.last_gate_date = snap.get("date") or self.last_gate_date
        self.gates.append({"kind": kind, "date": snap.get("date"), "chars": len(text)})
        if not self.replaying:
            self._review(kind, snap, text, name)
        if not self.replaying:
            try:
                _atomic(os.path.join(self.out, "COSTS.md"), costs.render_costs(self.run, self.out))
            except Exception as ex:  # costs are a report, never a reason to stop watching
                _atomic(os.path.join(self.out, "COSTS.md"), f"costs failed: {ex!r}\n")

    def _review(self, kind, snap, text, name):
        """Tier 2: a strong model reviews the gate packet (API key, budget checked, at most
        REVIEWS_PER_YEAR a game year; never in a replay). The review goes beside the packet."""
        if kind not in REVIEW_KINDS or answer.available() is not None:
            return
        year = str(snap.get("date") or "?")[:4]
        if self.reviews.get(year, 0) >= REVIEWS_PER_YEAR:
            return
        self.reviews[year] = self.reviews.get(year, 0) + 1
        out = answer.ask(text, tier=2, run=self.name, role="review")
        row = {"date": snap.get("date"), "kind": kind, "role": "review"}
        if "error" in out:
            row["error"] = out["error"]
        else:
            u = out["usage"]
            row.update({"model": out["model"], "input": u["input_tokens"], "output": u["output_tokens"],
                        "cache_read": u["cache_read_input_tokens"], "cache_write": u["cache_creation_input_tokens"],
                        "seconds": out["seconds"], "usd": out["usd"]})
            review = f"# Review of {name}\n\n{out['result']}\n"
            _atomic(os.path.join(self.out, "gates", name.replace(".md", "-review.md")), review)
            _atomic(os.path.join(self.out, "GATE.md"), text + "\n\n" + review)
        with open(os.path.join(self.out, "reviews.jsonl"), "a", encoding="utf-8") as f:
            f.write(json.dumps(row) + "\n")

    def budget_poll(self, force=False):
        """The player's spend from its own stream into the ledger (every 5 minutes), and the stop
        flag when the run, the day or the whole key is out of budget: RUN/budget_stop.json, which the
        launchers read (the run goes on executor-only; under the floor the player falls back to the
        subscription)."""
        if not self.budget.active or self.replaying:
            return None
        if not force and time.time() - self.last_sync < 300:
            return None
        self.last_sync = time.time()
        if budget.player_billed_to_key(self.run):
            self.budget.set_role(self.name, "player", budget.player_rows(self.run))
        code, why = self.budget.check(self.name, "player")
        path = os.path.join(self.run, "budget_stop.json")
        if code != budget.OK and not self.stop_written:
            _atomic(path, json.dumps({"code": code, "why": why, "floor": code == budget.FLOOR,
                                      "at": time.strftime("%Y-%m-%d %H:%M:%S"), "date": self.det.date}))
            self.stop_written = True
            return why
        return None

    def _costs_line(self):
        try:
            usage = costs.player_usage(self.run)
            usd = sum(r["usd_micro"] for r in usage.values()) / 1e6
            calls = sum(r["calls"] for r in usage.values())
        except Exception:
            usd, calls = 0.0, 0
        esc = [e for e in self.esc.log if not e.get("skipped") and not e.get("bundled_into")]
        by_tier = {t: [e for e in esc if e.get("tier", 1) == t] for t in (1, 2)}
        spent = lambda rows: sum(((e.get("tokens") or {}).get("cost_usd") or 0.0) for e in rows)
        line = (f"Costs so far: player {calls} model calls ${usd:.2f}; escalations Tier 1 {len(by_tier[1])} "
                f"${spent(by_tier[1]):.2f}, Tier 2 {len(by_tier[2])} ${spent(by_tier[2]):.2f}")
        line += "; " + budget.role_line(self.budget, self.name)
        return line + f"; monitor overhead mean {_mean(self.det.overhead_ms):.1f} ms a snapshot"

    def _stats(self):
        st = {"snapshots": len(self.det.overhead_ms), "ms_per_snapshot_mean": _mean(self.det.overhead_ms),
              "ms_per_snapshot_max": max(self.det.overhead_ms or [0]), "polls": len(self.poll_ms),
              "ms_per_poll_mean": _mean(self.poll_ms), "issues": len(self.det.issues),
              "escalations": len(self.esc.log), "lesson_events": self.lesson_events, "gates": self.gates[-20:]}
        _atomic(os.path.join(self.out, "monitor_stats.json"), json.dumps(st, indent=1))
        return st

    def close(self, write_history=True):
        if not self.replaying:
            try:
                self.budget_poll(force=True)
            except Exception:
                pass
        snap = self.prev[-1] if self.prev else {"date": self.det.date, "trigger": "end"}
        self.gate("run_end", dict(snap, trigger="end"))
        self.det.flush()
        self._stats()
        m = costs.measure(self.run, self.out)
        _atomic(os.path.join(self.out, "COSTS.md"), costs.render_costs(self.run, self.out, m))
        _atomic(os.path.join(self.out, "COVERAGE.md"), costs.coverage(self.run, m))
        if write_history:
            path = os.path.join(self.store_path, "tool_stats.json")
            hist = _load(path, {}) or {}
            for tool, (ok, fail) in self.det.tool_stats.items():
                h = hist.setdefault(tool, {"ok": 0, "fail": 0})
                h["ok"] += ok
                h["fail"] += fail
            os.makedirs(self.store_path, exist_ok=True)
            _atomic(path, json.dumps(hist, indent=1, sort_keys=True))


# every gate is reviewed by the strong model (owner, 27 Nov 2026: use the API where it buys reliability);
# the money caps bound it, this count stops a runaway
REVIEW_KINDS = ("war_declared", "capitulated", "war_ended", "new_year", "days_60", "failure", "run_end")
REVIEWS_PER_YEAR = 40


def _mean(v):
    return sum(v) / len(v) if v else 0.0


def _read_jsonl(path):
    out = []
    try:
        with open(path, encoding="utf-8") as f:
            for line in f:
                try:
                    out.append(json.loads(line))
                except ValueError:
                    pass
    except OSError:
        pass
    return out


def summarize(events, limit=60):
    """What the replay caught and when: first sighting per issue key, by class."""
    first = {}
    for e in events:
        if e.get("event") == "open" and e["key"] not in first:
            first[e["key"]] = e
    by = {}
    for e in first.values():
        by.setdefault(e["class"], []).append(e)
    lines = []
    for cls in ("technical", "tool_use", "duplicate", "idling", "gameplay"):
        rows = sorted(by.get(cls, []), key=lambda e: e.get("date") or "")
        lines.append(f"{cls}: {len(rows)} issue(s)")
        for e in rows[:limit]:
            lines.append(f"  {e.get('date')} {e['id']} {e['severity']} {e['key'][:70]}: {(e.get('text') or '')[:140]}")
    over = sum(1 for e in events if e.get("event") == "overdue")
    esc = sum(1 for e in events if e.get("event") == "escalated")
    les = sum(1 for e in events if e.get("event") == "lesson")
    lines.append(f"overdue {over}, escalated {esc}, lesson events {les}")
    return "\n".join(lines) + "\n"


def watch(run_dir, poll=10.0, gone=300.0):
    """Run the monitor for the life of a run (stops at closed.json or when the run's socket is gone)."""
    mon = Monitor(run_dir)
    sock = os.path.join(run_dir, "play.sock")
    gone_since = None
    while True:
        try:
            mon.poll()
        except Exception as ex:  # keep watching through a bad line
            print(time.strftime("%H:%M:%S"), "poll failed:", repr(ex)[:300], flush=True)
        if os.path.exists(os.path.join(run_dir, "closed.json")):
            break
        if not os.path.exists(sock):
            gone_since = gone_since or time.time()
            if time.time() - gone_since > gone:
                break
        else:
            gone_since = None
        time.sleep(poll)
    mon.poll()
    mon.close()
    return mon
