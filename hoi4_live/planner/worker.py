"""The planner worker: runs in the play supervisor beside the executor and keeps the plan filled and correct.

Each `tick()` (the supervisor calls it every few wall seconds; it reads at most every `read_every` seconds):
  1. reads the state through the runtime's read tools (no input lease, no input, never a pause) and the change
     feed since its last look;
  2. estimates each queue's horizon and evaluates the triggers;
  3. when triggers fire and no update is running, starts one update in a background thread (the executor keeps
     following the plan in force; the game keeps running);
  4. after an update, watches the executor for `ROLLBACK_DAYS` game days and rolls the update back when the
     failures in that time exceed the ones before it by `ROLLBACK_MARGIN`.
The update's version, summary and cost are passed to the player as a supervisor note; everything goes to
RUN/planner/journal.jsonl and RUN/planner/summary.json (read by the run report).
"""

import json
import os
import threading
import time

from . import assumptions as assume
from . import budget as bd
from . import horizon as hz
from . import ledger as ld
from . import store as st
from . import triggers as tg
from . import update as up
from .keys import refused as pk_refused
from .state import StateBuilder

READ_EVERY = 15
ROLLBACK_DAYS = 10
ROLLBACK_MARGIN = 3
FAILURE_KINDS = ("autopilot_step_failed",)
# Blocked small orders (a construction item, a trait pick, a production line given up) wait to go in one update
# with the next ones, at most this many game days, unless a weightier trigger fires first (J3b: 42 of 47 updates
# were single blocked orders, and they took the hour's model calls)
BLOCKED_BATCH_DAYS = 5
FAILURE_REASONS = ("refused", "order_given_up")


def read_series_signals(run_dir, date=None):
    """The campaign series' actionable rows the triggers act on (series.TRIGGER_IDS, RUN/analytics/signals.json); each
    read is a row in RUN/analytics/signals_read.jsonl (reader planner.triggers)."""
    from ..analytics import series
    d = os.path.join(run_dir, "analytics")
    try:
        with open(os.path.join(d, series.SIGNALS), encoding="utf-8") as f:
            doc = json.load(f)
    except (OSError, ValueError):
        return []
    rows = [r for r in doc.get("signals") or [] if isinstance(r, dict) and r.get("id") in series.TRIGGER_IDS
            and r.get("suggests") not in (None, "hold", "track")]
    try:
        with open(os.path.join(d, "signals_read.jsonl"), "a", encoding="utf-8") as f:
            f.write(json.dumps({"reader": "planner.triggers", "date": date, "series_date": doc.get("date"),
                                "ids": [r["id"] for r in rows]}) + "\n")
    except OSError:
        pass
    return rows


def _reads(plan, snap):
    enemies = sorted(set((plan.get("war") or {}).get("enemies") or []) | set(snap.get("wars") or []))
    # hoi4_wars: capitulations, surrender progress, fronts and contact states (warfacts.from_wars)
    out = [("hoi4_overview", {}), ("hoi4_economy", {}), ("hoi4_armies", {"threat": False}), ("hoi4_war_stats", {}),
           ("hoi4_wars", {}),
           ("hoi4_production_lines", {}), ("hoi4_technology_list", {"available": True, "limit": 100}),
           ("hoi4_research", {"limit": 100})]
    # the own country's states too: the next objective is picked from what borders them (adapt.next_objective)
    own = [snap["player"]] if snap.get("player") else []
    out += [("hoi4_states", {"query": tag}) for tag in own + enemies[:4]]
    keys = hz.planned_focuses(plan)[:32]
    if keys:
        out.append(("hoi4_focus_available", {"focuses": keys}))
    return out


class PlannerWorker:
    def __init__(self, run_dir, call, lock=None, facts=None, tools=None, proposer=None, note=None,
                 clock=time.time, read_every=READ_EVERY, limits=None, background=True):
        self.run_dir, self.call, self.note = run_dir, call, note or (lambda text: None)
        self.lock = lock or threading.RLock()
        self.clock, self.read_every, self.background = clock, read_every, background
        self.dir = os.path.join(run_dir, "planner")
        os.makedirs(self.dir, exist_ok=True)
        self.store = st.PlanStore(run_dir, self.lock)
        self.ledger = ld.Ledger(os.path.join(self.dir, "ledger.jsonl"))
        self.budget = bd.Budget(clock=clock, **(limits or {}))
        self.state = StateBuilder()
        self.memory_path = os.path.join(self.dir, "triggers.json")
        self.triggers = tg.Triggers(up.read_json(self.memory_path))
        self.updater = up.Updater(run_dir, self.store, self.ledger, self.budget, facts, tools, proposer, clock)
        self.costs = facts.costs() if facts else hz.Costs()
        self.seq = 0
        self.last_read = None
        self.thread = None
        self.fast = None        # the default-only lane beside a model update in flight
        self.watch = None
        self.events_log = []
        self.counts = {"ticks": 0, "updates": 0, "applied": 0, "rejected": 0, "no_change": 0, "rollbacks": 0, "triggers": {},
                       "batched": 0}
        self.held = []          # blocked small-order triggers waiting for their batch
        self.model_queue = []   # triggers that need the model (tg.MODEL_LANE) seen while its lane was busy
        self.updater.now = self.state.snapshot     # the stale-answer guard judges an answer by the state read now
        self.hour = None

    def attach(self, facts, tools=None):
        """Bind the game files' numbers and the planning tools once they are loaded (a background thread)."""
        self.costs = facts.costs()
        self.updater.facts, self.updater.costs, self.updater.tools = facts, self.costs, tools

    # ------------------------------------------------------------------ reads
    def read(self):
        plan, _ = self.store.read()
        snap = self.state.snapshot()
        for name, args in _reads(plan, snap):
            err, body = self.call(name, args)
            if not err:
                self.state.feed(name, body, args)
        err, feed = self.call("hoi4_observe", {"since": self.seq})
        if not err and isinstance(feed, dict):
            self.seq = feed.get("seq", self.seq)
            self.state.feed("hoi4_observe", feed)
        self.state.series_signals = read_series_signals(self.run_dir, snap.get("date"))

    def plan_state(self):
        return up.read_json(os.path.join(self.run_dir, "plan_state.json"))

    # ------------------------------------------------------------------ tick
    canary_thread = None
    pushed = []

    def push_event(self, ev):
        """An event from the supervisor (goals met, a goal deadline passed): taken with the next step."""
        ev = dict(ev)
        ev.setdefault("day", None)
        self.pushed = self.pushed + [ev]
    _desk = None

    def directive_desk(self):
        if self._desk is None:
            from .directives import Directives
            prop = self.updater.proposer
            model = None
            if prop is not None and getattr(prop, "name", None) == "model":
                def model(folder):
                    return prop.propose(folder, False).get("patch")
            self._desk = Directives(self.run_dir, model=model, note=self.note, background=self.background)
            self.updater.on_directive = lambda did, result: self._desk.applied(did, result)
        return self._desk

    def start_canary(self):
        """Once per run, in a stream run with a model proposer: the fallback's format check (fallback.canary) in a
        background thread, so a fallback that cannot hold the answer shape is known in the first minutes."""
        if self.canary_thread is not None:
            return
        prop = self.updater.proposer
        if prop is None or getattr(prop, "name", None) != "model" or not hasattr(prop, "ensure_fallback"):
            self.canary_thread = False
            return
        from . import fallback as fb
        if not fb.is_stream(self.run_dir):
            self.canary_thread = False
            return
        f = prop.ensure_fallback(self.run_dir)

        def run():
            doc = f.canary()
            if not doc.get("ok"):
                self.note("planner: the fallback model failed its canary at run start (%s)" % doc.get("why"))
        self.canary_thread = threading.Thread(target=run, daemon=True)
        self.canary_thread.start()

    def busy(self):
        return self.thread is not None and self.thread.is_alive()

    def tick(self):
        now = self.clock()
        if self.last_read is not None and now - self.last_read < self.read_every:
            return None
        self.last_read = now
        self.counts["ticks"] += 1
        self.start_canary()
        self.read()
        return self.step()

    def step(self, wait=False):
        """Evaluate the triggers on the state read so far and start an update when one fires. The update runs in the
        background (the game and the executor never wait for it); while a model update is in flight, an urgent
        trigger gets its computed default at once in a second, default-only lane and goes to the model with the
        next update (F4, 13 Dec: nothing in the run waits for the planner)."""
        snap = self.state.snapshot()
        events = self.state.take_events() + self.pushed
        self.pushed = []
        if snap.get("day") is None:
            keep = [e for e in events if e.get("day") is None and e.get("kind") in ("goals_met", "goal_impossible")]
            self.pushed = keep + self.pushed   # pushed events wait for a dated picture
            self.events_log = (self.events_log + events)[-400:]
            return None
        for e in events:
            if e.get("day") is None:
                e["day"] = snap["day"]
        pstate = self.plan_state()
        if pstate and isinstance(pstate.get("game_hour"), int):
            self.ledger.from_executor(pstate, ld.hour_to_day_from(pstate["game_hour"], snap["day"]))
        plan, _ = self.store.read()
        # the plan's keys the game refuses (the executor's memory): urgent, the planner must re-plan them
        events = events + [{"kind": "plan_key_refused", "day": snap["day"], "detail": k}
                           for k in pk_refused(plan, pstate, done=up.done_set(snap, pstate))]
        # a person's directives (inbox and the runtime's request_revision "direct: ..."), typed and assessed
        events = events + self.directive_desk().step(plan, snap, events)
        # the plan's own assumptions, re-checked from every picture (goals met, a ground that no longer holds)
        events = events + assume.watch(plan, snap, self.triggers.m.setdefault("assume", assume.fresh_memory()))
        self.events_log = (self.events_log + events)[-400:]
        self.check_rollback(snap)
        plan, _ = self.store.read()
        h = hz.estimate(plan, snap, self.costs, pstate)
        fired = self.triggers.evaluate(plan, snap, h, events)
        self._save_memory()
        now = self.clock()
        for t in fired:
            t.setdefault("seen_at", now)
        self.read_offers(plan, snap, fired)
        if self.busy():
            # a capitulation or an idle army needs the model, not only the computed default: queued for the model
            # lane, asked the moment the update in flight ends (the fast lane still gives its default now)
            need = [t for t in fired if t["kind"] in tg.MODEL_LANE]
            known = {t["id"] for t in self.model_queue}
            self.model_queue += [t for t in need if t["id"] not in known]
            self.model_queue = tg.ranked(self.model_queue)      # urgent first, whatever order they arrived in
            if need and not self.updater.inflight_urgent:
                # a routine update is in flight: its gate stops (update.overtaken) and the lane is free for these
                self.updater.overtake = sorted({t["kind"] for t in need})
            urgent = [t for t in fired if t["kind"] in tg.URGENT]
            if urgent and not self.fast_busy():
                self.triggers.fired(urgent, snap["day"])
                self._save_memory()
                self.updater.deferred += [t for t in urgent if t["id"] not in {d["id"] for d in self.updater.deferred}]
                self.counts["fast"] = self.counts.get("fast", 0) + 1
                if self.background and not wait:
                    self.fast = threading.Thread(target=self._update, args=(urgent, snap, h, pstate, False),
                                                 daemon=True)
                    self.fast.start()
                    return urgent
                return self._update(urgent, snap, h, pstate, False)
            return None
        # answers that came back stale and triggers queued while the model lane was busy are asked now
        queued, self.model_queue = self.model_queue + list(self.updater.reask), []
        self.updater.reask = []
        if queued:
            have = {t["id"] for t in fired}
            fired = fired + [dict(t, queued=True) for t in queued if t["id"] not in have and not have.add(t["id"])]
            self.counts["requeued"] = self.counts.get("requeued", 0) + len(queued)
        if fired:
            self.triggers.fired(fired, snap["day"])
            for t in fired:
                self.counts["triggers"][t["kind"]] = self.counts["triggers"].get(t["kind"], 0) + 1
            self._save_memory()
        # blocked small orders are held and go together: with the next weightier trigger, or when the oldest
        # has waited BLOCKED_BATCH_DAYS
        small = [t for t in fired if t["kind"] in tg.SMALL]
        if small:
            for t in small:
                t.setdefault("held_day", snap["day"])
            known = {t["id"] for t in self.held}
            self.held += [t for t in small if t["id"] not in known]
            self.counts["batched"] += len(small)
        weighty = [t for t in fired if t["kind"] not in tg.SMALL]
        due = self.held and snap["day"] - min(t["held_day"] for t in self.held) >= BLOCKED_BATCH_DAYS
        if not (weighty or due or self.updater.deferred and fired):
            return None
        fired, self.held = tg.ranked(weighty + self.held), []
        if self.background and not wait:
            self.thread = threading.Thread(target=self._update, args=(fired, snap, h, pstate), daemon=True)
            self.thread.start()
            return fired
        return self._update(fired, snap, h, pstate)

    OFFER_KINDS = ("regime_changed", "key_refused", "slot_idle", "goal_impossible", "goals_met", "state_lost",
                   "assumption_broken")

    def read_offers(self, plan, snap, fired):
        """What the game offers now, read once a game day when an update must re-plan keys (offers.py); read-only
        tools only, no input, never a pause."""
        if not any(t.get("kind") in self.OFFER_KINDS for t in fired):
            return None
        got = self.updater.offers
        if isinstance(got, dict) and str(got.get("read_at"))[:10] == str(snap.get("date"))[:10]:
            return got
        from . import offers as of
        try:
            self.updater.offers = of.read(self.call, plan, snap, self.updater.facts)
        except Exception as exc:  # noqa: BLE001 - without offers the re-plan uses the refusals alone
            self.updater.offers = {"read_at": snap.get("date"), "why": {"all": str(exc)[:200]}}
        return self.updater.offers

    def fast_busy(self):
        return self.fast is not None and self.fast.is_alive()

    def _update(self, fired, snap, h, pstate, model=True):
        try:
            entry = self.updater.run(fired, snap, h, pstate, model=model)
        except Exception as exc:  # noqa: BLE001 - a failed update leaves the plan in force untouched
            entry = {"error": str(exc)[:300], "triggers": [t["id"] for t in fired], "date": snap.get("date")}
            with open(os.path.join(self.dir, "journal.jsonl"), "a", encoding="utf-8") as f:
                f.write(json.dumps(entry) + "\n")
        self.counts["updates"] += 1
        if model:
            self.triggers.updated(snap["day"])          # the schedule counts from the last update, applied or not
        if entry.get("version"):
            self.counts["applied"] += 1
            self.watch = {"version": entry["version"], "day": snap["day"],
                          "before": self.failures(snap["day"] - ROLLBACK_DAYS, snap["day"])}
            self.note("plan updated to v%d (%s, %s): %s" % (entry["version"], ", ".join(entry["triggers"])[:120],
                                                          entry.get("applied"), entry.get("summary") or ""))
        elif any(str(p.get("result", "")).startswith(("refused", "gates", "conflict")) for p in entry.get("proposals") or []):
            self.counts["rejected"] += 1
        else:
            self.counts["no_change"] += 1
        self._save_memory()
        self.write_summary()
        return entry

    # ------------------------------------------------------------------ rollback
    def failures(self, start, end):
        n = 0
        for e in self.events_log:
            d = e.get("day")
            if d is None or not start <= d < end:
                continue
            reason = str((e.get("detail") or {}).get("reason") or "").split(":")[0]
            if e.get("kind") in FAILURE_KINDS or (e.get("kind") == "wake_player" and reason in FAILURE_REASONS):
                n += 1
        return n

    def check_rollback(self, snap):
        w = self.watch
        if not w or snap["day"] < w["day"] + ROLLBACK_DAYS:
            return None
        self.watch = None
        after = self.failures(w["day"], w["day"] + ROLLBACK_DAYS)
        if after <= w["before"] + ROLLBACK_MARGIN:
            return None
        plan, _ = self.store.read()
        if (plan.get("_meta") or {}).get("version") != w["version"]:
            return None
        why = "%d executor failures in the %d game days after v%d, %d before" % (after, ROLLBACK_DAYS, w["version"],
                                                                                w["before"])
        done = self.store.rollback(why)
        if done:
            self.counts["rollbacks"] += 1
            self.ledger.add(snap["day"], "update", "v%d" % w["version"], "rolled_back", why)
            self.note("plan rolled back to v%s as v%d: %s" % (done[1], done[0], why))
        return done

    def stop_requested(self):
        """Why the run must stop (a test run whose model usage ran out: fallback.STOP_FILE), or None."""
        prop = self.updater.proposer
        return getattr(prop, "stop_requested", None) if prop is not None else None

    # ------------------------------------------------------------------ records
    def _save_memory(self):
        up.write_json(self.memory_path, self.triggers.m)

    def summary(self):
        return dict(self.counts, budget=self.budget.summary(), state_date=self.state.date)

    def write_summary(self):
        up.write_json(os.path.join(self.dir, "summary.json"), self.summary())

    def submit(self, number, patch):
        """The user's agent answers update `number` (hoi4_run plan_patch)."""
        folder = os.path.join(self.dir, "update-%d" % int(number))
        if not os.path.isdir(folder) or not isinstance(patch, dict):
            return False, "no update %s is waiting, or the patch is not an object" % number
        up.write_json(os.path.join(folder, "patch.json"), patch)
        return True, "received; it is checked by the gates and applied when it passes"


def proposer_for(settings_loader=None, tools_dir=None, notify=None):
    """The model proposer when a planner model and the launcher are configured, else the user's agent."""
    try:
        from .. import config
        settings = (settings_loader or config.load_agents)()
        model = ((settings.get("roles") or {}).get("planner") or {}).get("model")
    except Exception:  # noqa: BLE001 - no agents section: the user's agent answers
        model = None
    if model and tools_dir and os.environ.get("HOI4_LIVE_PLANNER", "model") != "agent":
        return up.ModelProposer(tools_dir)
    return up.AgentProposer(notify) if notify else None
