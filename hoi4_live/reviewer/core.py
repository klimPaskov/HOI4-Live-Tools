"""The campaign reviewer: events in, one review at a time while the game runs, gated patches out as plan versions,
and the watch that rolls a patch back when its promised result does not appear.

The host calls `feed(row, hour)` for every feed row (and `reading(op, verdict, evidence, hour)` for the operational
judge's readings when it has them) and `step(hour, snap)` on its poll. Nothing here pauses the game: a review runs
in a background thread (or, in a replay, lands `latency_days` of game time later), the plan in force and the
executor keep acting, and the answer is re-gated against the plan and the state at the moment it lands.

Files (RUN/reviewer/): journal.jsonl (every trigger, budget refusal, review, gate result, apply, drop, rollback,
keep), lessons.jsonl (each rolled-back patch with the situation it failed in), reviews/<n>/ (packet, prompt,
answer). Plan versions: hoi4_live.planner.store.PlanStore (compare-and-swap on the file's hash, RUN/plans/).
"""

import json
import os
import threading

from ..planner import store as st
from . import gates as gt
from . import packet as pk
from . import rows as rw
from . import triggers as tg

DAY = tg.DAY
SEVERITY = {"info": 0, "high": 1, "critical": 2}


class Reviewer:
    def __init__(self, run_dir, reviewer, tools=None, preflight=None, budget=None, latency_days=None,
                 background=False, lessons=(), max_chars=pk.MAX_CHARS, clock=tg.now_utc):
        self.run = run_dir
        self.store = st.PlanStore(run_dir)
        self.dir = os.path.join(run_dir, "reviewer")
        os.makedirs(self.dir, exist_ok=True)
        self.reviewer, self.tools, self.preflight = reviewer, tools, preflight
        self.budget = budget or tg.YearBudget()
        self.latency = latency_days
        self.background = background
        self.extra_lessons = list(lessons)
        self.max_chars = max_chars
        self.clock = clock
        self.waiting = []          # triggers not yet reviewed (budget spent or one in flight)
        self.inflight = None       # the review running now
        self.watches = []          # applied patches under watch
        self.open = {}             # operation -> latest operation_failing row (raised/updated)
        self.readings = {}         # operation -> (hour, verdict, evidence)
        self.last_review_hour = None
        self.war_since = None
        self.n = 0

    # ------------------------------------------------------------------ journal
    def log(self, what, hour, **kw):
        row = dict({"at": self.clock(), "game_hour": hour, "game_date": tg.hour_date(hour) if hour else None,
                    "event": what}, **kw)
        with open(os.path.join(self.dir, "journal.jsonl"), "a", encoding="utf-8") as f:
            f.write(json.dumps(row, ensure_ascii=False) + "\n")
        return row

    def journal(self):
        path = os.path.join(self.dir, "journal.jsonl")
        if not os.path.exists(path):
            return []
        with open(path, encoding="utf-8") as f:
            return [json.loads(x) for x in f if x.strip()]

    def lessons(self, trigger):
        path = os.path.join(self.dir, "lessons.jsonl")
        out = []
        if os.path.exists(path):
            with open(path, encoding="utf-8") as f:
                out = [json.loads(x) for x in f if x.strip()]
        op = trigger.get("operation")
        mine = [x for x in out if not op or x.get("operation") == op]
        return mine[-4:] + self.extra_lessons[:2]

    # ------------------------------------------------------------------ inputs
    def feed(self, row, hour, plan=None):
        plan = plan if plan is not None else self.store.read()[0]
        d = tg.detail_of(row)
        kind = row.get("kind")
        if kind == "operation_failing":
            op = d.get("operation")
            if d.get("state") == "cleared":
                self.open.pop(op, None)
            else:
                before = self.open.get(op)
                self.open[op] = d
                self._worse(op, before, d, hour)
        if kind == "war_started" and self.war_since is None:
            self.war_since = hour
        trig, why = tg.classify(row, plan)
        if not trig:
            return None
        trig["hour"] = hour
        if self.inflight and self.inflight["trigger"]["key"] == trig["key"]:
            self.inflight["newer"] = trig
            self.log("folded", hour, trigger=trig["key"], why="a review of the same case is running")
            return trig
        if any(w["operation"] == trig["operation"] and trig["operation"] for w in self.watches) \
                and trig["kind"] == "operation_failing" and d.get("state") == "updated":
            # the watch decides about a patch already applied for this operation
            self.log("folded", hour, trigger=trig["key"], why="a patch for this operation is under watch")
            return trig
        self.waiting = [w for w in self.waiting if w["key"] != trig["key"]] + [trig]
        self.log("trigger", hour, trigger=trig["key"], kind=trig["kind"], summary=d.get("summary") or d.get("reason"))
        return trig

    def reading(self, op, verdict, evidence, hour):
        self.readings[op] = (hour, verdict, evidence)

    # ------------------------------------------------------------------ the poll
    def step(self, hour, snap=None, snap_path=None):
        plan, _ = self.store.read()
        self._periodic(hour, plan, snap)
        self._watch(hour, snap)
        if self.inflight and self._landed(hour):
            self._land(hour, snap, snap_path)
        if not self.inflight and self.waiting:
            self._start(hour, plan, snap)

    def _periodic(self, hour, plan, snap):
        at_war = bool(((snap or {}).get("wars") or {}).get("at_war")) if snap else self.war_since is not None
        if not at_war:
            return
        if self.war_since is None:
            self.war_since = hour
        span = tg.periodic_days(plan)
        if not span:
            return
        since = max(self.last_review_hour or self.war_since, self.war_since)
        if hour - since >= span * DAY and not any(w["kind"] == "periodic" for w in self.waiting) \
                and not (self.inflight and self.inflight["trigger"]["kind"] == "periodic"):
            trig = {"kind": "periodic", "key": "periodic:%d" % tg.game_year(hour), "operation": None,
                    "row": {"summary": "no accepted review for %.0f game days of war (span %.0f)" % (
                        (hour - since) / DAY, span)}, "hour": hour}
            self.waiting.append(trig)
            self.log("trigger", hour, trigger=trig["key"], kind="periodic", summary=trig["row"]["summary"])

    def _start(self, hour, plan, snap, refusal=None, trig=None):
        if trig is None:
            self.waiting.sort(key=lambda t: (tg.PRIORITY.get(t["kind"], 5), t["hour"]))
            trig = self.waiting[0]
        if not self.budget.spend(hour, plan):
            if not trig.get("budget_logged"):
                trig["budget_logged"] = True
                self.log("budget_spent", hour, trigger=trig["key"], left=self.budget.left(hour, plan),
                         note="kept waiting, not dropped")
            return False
        if trig in self.waiting:
            self.waiting.remove(trig)
        base, sha = self.store.read()
        version = st.version_of(base)
        history = [{"version": e.get("version"), "event": e["event"], "rows": e.get("rows"),
                    "outcome": e.get("why") or e.get("summary")}
                   for e in self.journal() if e.get("operation") == trig.get("operation")
                   and e["event"] in ("applied", "rolled_back", "kept", "dropped", "refused")]
        packet = pk.build(trig, base, snap, history, self.lessons(trig), self.max_chars, version)
        self.n += 1
        folder = os.path.join(self.dir, "reviews", "%03d-%s" % (self.n, trig["key"].replace(":", "_").replace("/", "_")[:40]))
        self.last_review_hour = hour
        self.inflight = {"trigger": trig, "base": base, "sha": sha, "version": version, "hour": hour,
                         "folder": folder, "packet": packet, "refusal": refusal, "result": None}
        self.log("review_started", hour, trigger=trig["key"], version=version, packet_chars=packet["size"]["chars"],
                 packet_tokens_estimate=packet["size"]["tokens_estimate"], retry=bool(refusal),
                 calls_left=self.budget.left(hour, plan))

        def run():
            self.inflight["result"] = self.reviewer.review(folder, packet, refusal)

        if self.background:
            t = threading.Thread(target=run, daemon=True)
            self.inflight["thread"] = t
            t.start()
        else:
            run()
        return True

    def _landed(self, hour):
        f = self.inflight
        if self.background and f.get("thread") and f["thread"].is_alive():
            return False
        if self.latency is not None and hour - f["hour"] < self.latency * DAY:
            return False
        return f["result"] is not None

    def _land(self, hour, snap, snap_path):
        f, self.inflight = self.inflight, None
        trig, res = f["trigger"], f["result"] or {}
        patch = res.get("patch")
        took = round((hour - f["hour"]) / DAY, 2)
        if not isinstance(patch, dict):
            self.log("no_answer", hour, trigger=trig["key"], exit=res.get("exit"), game_days=took)
            return
        if patch.get("no_change"):
            self.log("no_change", hour, trigger=trig["key"], reasoning=patch.get("reasoning"), game_days=took)
            return
        patch.setdefault("operation", trig.get("operation"))
        current, sha = self.store.read()
        op = patch.get("operation")
        still = (trig["kind"] != "operation_failing") or (op in self.open)
        late = gt.landing(f["base"], current, patch, snap, still_open=still)
        if late:
            self.log("dropped", hour, trigger=trig["key"], operation=op, why="; ".join(late), game_days=took,
                     rows=patch.get("rows"))
            return
        candidate, refusals, notes = gt.static(current, patch, self.tools, self.preflight, snap_path)
        if refusals:
            self.log("refused", hour, trigger=trig["key"], operation=op, why="; ".join(refusals), retry=not f["refusal"])
            if not f["refusal"]:
                self._start(hour, current, snap, refusal=refusals, trig=trig)
            return
        try:
            version = self.store.apply(candidate, sha, "reviewer: %s" % " / ".join(patch["reasoning"]),
                                       source="reviewer", trigger=trig["key"], operation=op)
        except st.Conflict as e:
            self.log("dropped", hour, trigger=trig["key"], operation=op, why=str(e))
            return
        exp = patch["expect"]
        row = self.open.get(op) or {}
        ev = row.get("evidence") or {}
        self.watches.append({"version": version, "operation": op, "expect": exp, "trigger": trig["key"],
                             "due": hour + int(round(float(exp["by_days"]) * DAY)),
                             "inverse": rw.inverse(current, patch), "rows": patch["rows"],
                             "severity": SEVERITY.get(row.get("severity"), 0), "applied": hour,
                             "situation": {"summary": row.get("summary") or trig["row"].get("summary"),
                                           "day": row.get("day"), "progress": ev.get("progress"),
                                           "need": ev.get("need"), "lag_days": ev.get("lag_days"),
                                           "reasons": ev.get("reasons")}})
        self.log("applied", hour, trigger=trig["key"], operation=op, version=version, base_version=f["version"],
                 reasoning=patch["reasoning"], expect=exp, rows=patch["rows"], notes=notes, game_days=took,
                 model=res.get("model"))

    # ------------------------------------------------------------------ the watch and the rollback
    def _worse(self, op, before, now, hour):
        for w in list(self.watches):
            if w["operation"] == op and SEVERITY.get(now.get("severity"), 0) > w["severity"]:
                self._rollback(w, hour, "the judge marked the operation worse (%s) after the patch" % now.get("severity"))

    def _met(self, w):
        op, exp = w["operation"], w["expect"]
        if op and op not in self.open and self.readings.get(op, (0,))[0] < w["applied"]:
            return True, "the judge cleared the operation"
        hour, verdict, ev = self.readings.get(op) or (None, None, None)
        if hour is None or hour < w["applied"]:
            row = self.open.get(op) or {}
            verdict, ev = row.get("verdict"), row.get("evidence") or {}
        if op not in self.open and verdict is None:
            verdict = "on_track"
        ok = []
        if "progress_at_least" in exp:
            ok.append((ev or {}).get("progress") is not None and ev["progress"] >= exp["progress_at_least"])
        if "lag_days_at_most" in exp:
            ok.append((ev or {}).get("lag_days") is not None and ev["lag_days"] <= exp["lag_days_at_most"])
        if "verdict_not" in exp:
            ok.append(verdict is not None and verdict != exp["verdict_not"])
        return all(ok) and bool(ok), "verdict %s, progress %s, lag %s" % (
            verdict, (ev or {}).get("progress"), (ev or {}).get("lag_days"))

    def _watch(self, hour, snap):
        for w in list(self.watches):
            if hour < w["due"]:
                continue
            met, seen = self._met(w)
            self.watches.remove(w)
            if met:
                self.log("kept", hour, operation=w["operation"], version=w["version"], why=seen, expect=w["expect"])
            else:
                self._rollback(w, hour, "expected %s by %s, saw %s" % (
                    json.dumps(w["expect"]), tg.hour_date(w["due"]), seen), remove=False)

    def _rollback(self, w, hour, why, remove=True):
        if remove and w in self.watches:
            self.watches.remove(w)
        current, sha = self.store.read()
        candidate = rw.apply_inverse(current, w["inverse"])
        try:
            version = self.store.apply(candidate, sha, "rollback of v%d: %s" % (w["version"], why),
                                       source="reviewer-rollback", rolled_back=w["version"])
        except st.Conflict as e:
            self.log("rollback_failed", hour, operation=w["operation"], version=w["version"], why=str(e))
            return
        lesson = {"operation": w["operation"], "patch_version": w["version"], "rolled_back_by": version,
                  "situation": w["situation"], "rows": w["rows"], "expect": w["expect"], "outcome": why,
                  "game_date": tg.hour_date(hour)}
        with open(os.path.join(self.dir, "lessons.jsonl"), "a", encoding="utf-8") as f:
            f.write(json.dumps(lesson, ensure_ascii=False) + "\n")
        self.log("rolled_back", hour, operation=w["operation"], version=version, rolled_back=w["version"], why=why)
