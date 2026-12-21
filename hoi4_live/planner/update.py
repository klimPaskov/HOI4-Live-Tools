"""One plan update: menus, a proposal, the gates, the atomic apply, the journal line.

    Updater(run_dir, store, ...).run(triggers, snap, h, plan_state) -> journal entry

The proposal comes from one of three proposers, tried in this order, each only when it may run:
  model    a planning model through scripts/strategist/run.py (any configured launcher; role `planner`, or
           `strategist` for an escalated update), inside the budget, with a wall timeout
  agent    the user's agent: the request is written to RUN/planner/update-<n>/request.md and the answer is the
           patch it submits (the supervisor writes it to patch.json) before the deadline
  default  the menus' default picks (always available, never waits)
A proposal that fails the gates is recorded in the ledger and the next one is tried; the default pick is the
last. Nothing here waits for the game or pauses it.
"""

import json
import os
import subprocess
import sys
import time

from . import gates as gt
from . import menus as mn
from . import packet as pk
from . import patch as pt
from . import principles as pr
from .state import date_text
from .budget import tokens_of
from .store import Conflict

MODEL_TIMEOUT = 180
AGENT_TIMEOUT = 120


def write_json(path, obj):
    tmp = path + ".tmp"
    with open(tmp, "w", encoding="utf-8") as f:
        json.dump(obj, f, indent=1, ensure_ascii=False, default=sorted)
        f.write("\n")
    os.replace(tmp, path)


def read_json(path):
    try:
        with open(path, encoding="utf-8") as f:
            return json.load(f)
    except (OSError, ValueError):
        return None


def done_set(snap, plan_state):
    out = set(snap.get("research_done") or []) | set(snap.get("focuses_done") or [])
    out |= {t for t in snap.get("researching") or [] if t}
    if snap.get("focus"):
        out.add(snap["focus"])
    for key in ((plan_state or {}).get("plan_built") or {}):
        out.add(key.split(":", 1)[1] if key.startswith("id:") else key)
    return out


class ModelProposer:
    """A planning model through the strategist launcher (provider-neutral: run.py picks the adapter)."""

    name = "model"

    def __init__(self, tools_dir, provider=None, timeout=MODEL_TIMEOUT, runner=None, fallback=None):
        self.tools, self.provider, self.timeout = tools_dir, provider, timeout
        self.runner = runner or self._run
        self.fallback = fallback  # a fallback.Fallback, made per run on the first call when None
        self.stop_requested = None  # why a test run must stop (usage out); the worker passes it to the supervisor
        self.planner_calls = 0      # the planner role's calls in this run: its tier alternates by this count

    def ensure_fallback(self, run_dir):
        from . import fallback as fb
        if self.fallback is None:
            self.fallback = fb.Fallback(run_dir)
        return self.fallback

    def _run(self, argv, timeout):
        try:
            return subprocess.run(argv, capture_output=True, text=True, timeout=timeout + 30).returncode
        except subprocess.TimeoutExpired:
            return 124

    def propose(self, folder, escalated):
        """The role's answer from Claude. When Claude usage ran out (fallback.py): in a run marked as a stream, from
        DeepSeek, Claude tried again every 30 minutes; in a test run, nothing: RUN/planner/usage_stop.json stops the
        run cleanly and resumably (owner, 13 Dec: no DeepSeek in tests) and `stop_requested` says why."""
        from . import fallback as fb
        role = "strategist" if escalated else "planner"
        run_dir = os.path.dirname(os.path.dirname(os.path.abspath(folder)))
        if self.fallback is None:
            self.fallback = fb.Fallback(run_dir)
        f = self.fallback
        stream = fb.is_stream(f.run_dir)
        if self.stop_requested:
            return {"patch": None, "role": role, "provider": "claude", "seconds": 0.0,
                    "note": "usage out: the test run is stopping (%s)" % self.stop_requested}
        if stream and not f.claude_due():
            return f.propose(folder, role, self.timeout)
        got = self._claude(folder, escalated, tier=self.tier_for(escalated, stream))
        text = ""
        try:
            with open(got.pop("_output_file", "") or "", encoding="utf-8", errors="replace") as fh:
                text = fh.read()[-20000:]
        except OSError:
            pass
        if f.exhausted(got.get("exit") or 0, text, timed_out=got.get("exit") == 124):
            reason = "Claude usage ran out (the %s call failed: %s)" % (
                role, "usage limit" if fb.LIMIT.search(text) else "%d failures in a row" % fb.FAILURES)
            if not stream:
                f.stop_test_run(reason, role)
                self.stop_requested = reason
                got.update(patch=None, provider="claude",
                           note="usage out: test run stops, no fallback outside a stream (%s)" % reason)
                return got
            f.last_claude = f.clock()
            f.switch("deepseek", reason, role)
            return f.propose(folder, role, self.timeout)
        if f.provider == "deepseek" and got.get("exit") == 0:
            f.switch("claude", "Claude answers again", role)
        got["provider"] = "claude"
        return got

    def tier_for(self, escalated, stream):
        """The model tier of this call, by role (config agents: tiers, a role's `tier` and `alternate`): the
        strategist keeps its configured tier (the stronger one); the planner alternates its `alternate` tiers call by
        call in a test campaign and keeps its own tier (the faster one) on stream. None: the role's configured tier."""
        if escalated:
            return None
        try:
            from hoi4_live import config as cfg
            role = cfg.load_agents()["roles"].get("planner") or {}
        except Exception:  # no readable config: the launcher's own resolution
            return None
        alt = [t for t in role.get("alternate") or [] if isinstance(t, str)]
        if stream or not alt:
            return None
        self.planner_calls += 1
        return alt[(self.planner_calls - 1) % len(alt)]

    def _claude(self, folder, escalated, tier=None):
        role = "strategist" if escalated else "planner"
        argv = [sys.executable, os.path.join(self.tools, "strategist", "run.py"), "--role", role, "--run", folder,
                "--prompt", os.path.join(folder, "prompt.md"), "--timeout", str(self.timeout)]
        if tier:
            argv += ["--tier", tier]
        if escalated:
            # sized to the call's bound like stage.StageProposer: the full revision (the strategist's configured
            # effort, xhigh) only when the bound allows it. CAMP39 18b95510: 4 of 5 escalated calls ran full at xhigh
            # under the 180 s cap and timed out (exit 124); the one that answered took 149.7 s, 12 turns, 19.7k
            # output tokens, on a packet of ~8-11k tokens (the packet was not the cause)
            from .stage import FULL_MINUTES, QUICK_EFFORT
            if self.timeout >= FULL_MINUTES * 60:
                argv += ["--revision", "full"]
            else:
                argv += ["--revision", "quick", "--effort", QUICK_EFFORT]
        if self.provider:
            argv += ["--provider", self.provider]
        t0 = time.time()
        code = self.runner(argv, self.timeout)
        secs = time.time() - t0
        manifest = read_json(os.path.join(folder, "agents-manifest.json")) or {}
        entry = (manifest.get("roles") or {}).get(role) or {}
        usage = entry.get("usage") or {}
        return {"patch": read_json(os.path.join(folder, "patch.json")), "seconds": round(secs, 1), "exit": code,
                "role": role, "model": entry.get("resolved_model") or entry.get("model_alias"), "tier": entry.get("tier"),
                "tokens": tokens_of(usage), "usage": usage, "cost_usd": entry.get("cost_usd"),
                "_output_file": entry.get("output_file")}


class AgentProposer:
    """The user's agent answers the request through the supervisor (hoi4_run plan_patch)."""

    name = "agent"

    def __init__(self, notify, timeout=AGENT_TIMEOUT, clock=time.time, sleep=time.sleep):
        self.notify, self.timeout, self.clock, self.sleep = notify, timeout, clock, sleep

    def propose(self, folder, escalated):
        t0 = self.clock()
        self.notify(folder)
        answer = os.path.join(folder, "patch.json")
        while self.clock() - t0 < self.timeout and not os.path.exists(answer):
            self.sleep(1.0)
        return {"patch": read_json(answer), "seconds": round(self.clock() - t0, 1), "role": "agent", "tokens": 0}


class Updater:
    def __init__(self, run_dir, store, ledger, budget, facts=None, tools=None, proposer=None, clock=time.time):
        self.run_dir, self.store, self.ledger, self.budget = run_dir, store, ledger, budget
        self.facts, self.tools, self.proposer, self.clock = facts, tools, proposer, clock
        self.costs = facts.costs() if facts else None
        self.dir = os.path.join(run_dir, "planner")
        os.makedirs(self.dir, exist_ok=True)
        self.journal = os.path.join(self.dir, "journal.jsonl")
        self.count = sum(1 for n in os.listdir(self.dir) if n.startswith("update-"))
        self.deferred = []      # triggers of updates the budget skipped: they go with the next model update
        self.offers = None      # what the game offers now (offers.read), set by the worker for urgent updates
        self.trim_level = 0     # packet trim after a timed-out call (packet.trim), reset by an answer
        self.retries = {}       # trigger id -> model answers it went without (no patch), retried up to MAX_RETRIES
        self.health = read_json(os.path.join(self.dir, "health.json")) or {}
        self.now = None         # the game state as read now (the worker's StateBuilder.snapshot): the stale guard
        self.reask = []         # triggers whose model answer came back stale: the worker asks the model again
        self.inflight_urgent = False   # the update in flight carries an urgent trigger (triggers.URGENT)
        self.overtake = []      # urgent model-lane triggers that arrived while a routine update was in flight
        import threading
        self._count_lock = threading.Lock()

    MAX_RETRIES = 2

    @staticmethod
    def _failure_class(got):
        note = str(got.get("note") or "").lower()
        if "usage" in note:
            return "usage"
        if got.get("exit") == 124 or "timeout" in note or "timed out" in note:
            return "timeout"
        if any(w in note for w in ("not json", "cut at", "empty answer", "not an object", "not a patch",
                                    "canary")):
            return "format"
        return "error"

    def _count(self, entry):
        """RUN/planner/health.json: every model call by outcome (applied, refused, no patch by class, skipped,
        retried), so a failing planner or strategist is visible while the run goes on (the post-mortem and the panel
        read it)."""
        h = self.health
        for p in entry["proposals"]:
            who = p.get("proposer")
            if who not in ("model", "agent"):
                continue
            r = str(p.get("result") or "")
            key = ("applied" if r.startswith("applied") else "skipped" if r.startswith("skipped") else
                   "refused" if r.startswith("refused") else "no_patch:" + self._failure_class(p)
                   if r == "no patch" else "other")
            h[key] = h.get(key, 0) + 1
            if key != "skipped":
                h["calls"] = h.get("calls", 0) + 1
        if entry.get("retried"):
            h["retried"] = h.get("retried", 0) + len(entry["retried"])
        h["last_update"] = entry.get("update")
        try:
            write_json(os.path.join(self.dir, "health.json"), h)
        except OSError:
            pass

    def _journal(self, entry):
        with open(self.journal, "a", encoding="utf-8") as f:
            f.write(json.dumps(entry, ensure_ascii=False, default=sorted) + "\n")

    def _split_default(self, plan, menus, snap, triggers, sha, done):
        """(patch, candidate, gates, dropped domains): the domain defaults added one at a time, each kept only
        when the plan with it and the ones kept before it passes the gates."""
        kept, dropped = [], []
        best = (None, None, {"ok": False, "partial": self.tools is None, "steps": [
            {"gate": "split", "ok": False, "detail": ["no domain's pick passes on its own"], "seconds": 0}]})
        tried = set()
        for domain, pick in _split(menus):
            tried.add(domain)
            # the anchored gate asks only the domains tried so far to be filled
            scope = [t for t in triggers if t.get("domain") in tried or t["kind"] != "horizon_low"]
            trial = pt.merge(kept + [pick])
            try:
                candidate = pt.apply(plan, trial, done=done)
            except pt.PatchError as exc:
                dropped.append(domain)
                self.ledger.add(snap.get("day"), "update", "default:" + domain, "rejected", exc)
                continue
            result = gt.run(plan, candidate, trial, snap, scope, menus, self.costs or _flat(), self.ledger,
                            self.tools, incumbent_key=sha)
            if result["ok"]:
                kept.append(pick)
                best = (trial, candidate, result)
            else:
                dropped.append(domain)
                failed = [s for s in result["steps"] if not s["ok"]][-1]
                self.ledger.add(snap.get("day"), "update", "default:" + domain, "rejected",
                                "%s: %s" % (failed["gate"], "; ".join(failed["detail"])))
        trial, candidate, result = best
        if trial is None:
            return {"ops": []}, None, result, dropped
        trial["summary"] = "default: " + "; ".join(p["summary"] for p in kept)
        return trial, candidate, result, dropped

    # ------------------------------------------------------------------ the computed default
    def _apply_default(self, entry, default, menus, snap, triggers, done):
        """The menus' computed picks go in first, before any model call (F4, 13 Dec: nothing waits for the planner's
        model; its answer goes in on top when it arrives). Returns the journal record."""
        t0 = self.clock()
        plan, sha = self.store.read()
        record = {"proposer": "default", "summary": default.get("summary"), "ops": len(default.get("ops") or [])}
        entry["proposals"].append(record)
        try:
            candidate = pt.apply(plan, default, done=done)
        except pt.PatchError as exc:
            candidate, result = None, {"ok": False, "steps": [{"gate": "apply", "ok": False, "detail": [str(exc)]}]}
        else:
            result = gt.run(plan, candidate, default, snap, triggers, menus, self.costs or _flat(), self.ledger,
                            self.tools, incumbent_key=sha)
        proposal = default
        if not result["ok"]:
            # one domain's pick must not hold back the others: keep each domain's pick that passes with the
            # ones kept before it, and withhold the failing ones for a while
            proposal, candidate, result, dropped = self._split_default(plan, menus, snap, triggers, sha, done)
            record.update(dropped=dropped, summary=proposal.get("summary"), ops=len(proposal.get("ops") or []))
        record["gates"] = result
        if not result["ok"] or candidate is None:
            failed = [s for s in result["steps"] if not s["ok"]][-1]
            record["result"] = "gates: %s" % failed["gate"]
            self.ledger.add(snap.get("day"), "update", "%s:default" % entry["folder"], "rejected",
                            "%s: %s" % (failed["gate"], "; ".join(failed["detail"])))
        else:
            self._store(entry, record, "default", proposal, candidate, sha, result.get("partial"), snap)
        entry["latency"]["default_s"] = round(self.clock() - t0, 2)
        return record

    def _store(self, entry, record, name, proposal, candidate, sha, partial, snap):
        """Apply a candidate to the store; True when it went in. A conflict is recorded (the caller may re-apply)."""
        write_json(os.path.join(self.dir, entry["folder"], "applied.json" if name == "default"
                                else "applied-%s.json" % name), proposal)
        try:
            version = self.store.apply(candidate, sha, proposal.get("summary") or name, proposer=name,
                                       trigger=",".join(entry["triggers"])[:300], gates="partial" if partial else "full")
        except Conflict as exc:
            record["result"] = "conflict: %s" % exc
            return False
        record["result"] = "applied v%d" % version + (record.pop("_suffix", "") or "")
        entry["version"] = version
        entry["applied"] = name
        entry.setdefault("applied_by", []).append(name)
        entry["summary"] = proposal.get("summary")
        for op in proposal.get("ops") or []:
            self.ledger.add(snap.get("day"), "patch", "%s:%s" % (op.get("op"), op.get("key")), "applied",
                            proposal.get("summary"))
        return True

    # ------------------------------------------------------------------ the model's answer, per operation
    def _judge(self, plan, sha, patch, snap, triggers, menus, done, stop=None):
        offers = self._offers_now(snap)
        return gt.run_each(plan, patch, snap, triggers, menus, self.costs or _flat(), self.ledger, self.tools,
                           incumbent_key=sha, done=done, offers=offers, stop=stop,
                           game_judged=("focus.",) if offers and offers.get("focus") is not None else ())

    def _expired(self, snap, patch):
        """True when the answer built on `snap` no longer fits the state read now (warfacts.premises, the same test the
        stale-answer guard applies at apply). Asked between the slow steps of a model answer's way in (each planning-tool
        run is about a minute of wall time with the game running on; CAMP39 c5cd11ea 1618/1823: answers that needed
        lint took 170-500 s, 50-138 game days, and 7 of 8 were stale at the end and dropped), so a doomed answer
        frees the model lane at once and its triggers go to a fresh packet instead of after the whole chain."""
        from . import warfacts as wf
        from .triggers import SCHEDULE
        if self.overtaken():
            return True
        try:
            plan, _sha = self.store.read()
            cur = self._now(snap)
            rule = wf.rules(plan)["stale_answer_days"]
            max_days = rule if isinstance(rule, (int, float)) else SCHEDULE["war" if snap.get("wars") else "peace"]
            return bool(wf.premises(snap, cur, patch, max_days))
        except Exception:  # noqa: BLE001 - a failed check never stops an answer; the guard at apply still runs
            return False

    def overtaken(self):
        """An urgent question (war, capitulation, a failing operation, an idle army) arrived while this routine update
        was in flight: its remaining planning-tool runs stop and its triggers are asked again after the urgent one, so
        the model lane is free for it (the urgent update does not wait out a routine answer's gate)."""
        return bool(self.overtake) and not self.inflight_urgent

    def _offers_now(self, snap):
        """The offers the worker read for this game day (offers.read), else None."""
        got = self.offers
        if isinstance(got, dict) and got.get("read_at") and snap.get("date") and \
                str(got["read_at"])[:10] == str(snap["date"])[:10]:
            return got
        return None

    def _strategic(self, entry, record, patch, snap, triggers, menus, done, retry=False):
        """The model's strategic directives and memory (strategic.py): translated onto the keys the runtime reads,
        judged by the same gates as an escalated patch, each acknowledged (applied / recorded / refused, why)."""
        from . import strategic as sg
        if patch.get("memory"):
            sg.write_memory(self.run_dir, patch["memory"], snap.get("day"))
            record["memory"] = True
        dirs = patch.get("directives") or []
        if not isinstance(dirs, list) or not dirs:
            return
        # the plan may change under the answer (the executor, the stage, another update): the answer is rebased on the
        # newest plan and translated and judged again, and only what then conflicts is refused
        for attempt in range(3):
            plan, sha = self.store.read()
            schema_has = ("units.shapes",) if "shapes" in str((plan.get("units") or {}).keys()) else ()
            ops, acks = sg.translate(plan, dirs, snap, schema_has, update=entry.get("update"))
            if not ops:
                break
            why = "; ".join(str(d.get("why") or "")[:160] for d in dirs if isinstance(d, dict))
            dpatch = {"summary": "strategic directives: %s" % ", ".join(a["id"] for a in acks), "escalated": True,
                      "reason": why or "strategic directives", "ops": ops}
            candidate, results, report = self._judge(plan, sha, dpatch, snap, triggers, menus, done)
            acks = sg.finish(acks, results, ops, plan)
            accepted = pt.accepted(dpatch, results)
            if not accepted.get("ops"):
                break
            drec = {"proposer": "strategic", "summary": dpatch["summary"], "ops": len(ops)}
            if self._store(entry, drec, "strategic", accepted, candidate, sha, report["partial"], snap):
                if attempt:
                    record["rebased"] = attempt
                break
            if attempt == 2:
                # A TRANSIENT REFUSAL IS NEVER A LOSS (9de596bb: 7 directives refused "plan changed under the update"
                # and never applied): the first time they go to the next update, applied there on the plan in force
                live = [a for a in acks if a["status"] not in ("refused", "superseded")]
                if live and not retry:
                    keep = {a["id"] for a in live}
                    sg.write_deferred(self.run_dir, [d for d in dirs if isinstance(d, dict) and sg.identity(d) in keep],
                                      entry.get("update"), "the plan changed under the update 3 times in a row")
                    for a in live:
                        a.update(status="deferred", why="the plan changed under the update 3 times in a row; applied "
                                 "on the plan in force at the next update (no need to say it again)")
                else:
                    for a in live:
                        a.update(status="refused", why="the plan changed under it on two updates in a row (another "
                                 "plan change kept winning); say it again if it still holds")
        record["directives"] = acks
        from . import feed
        feed.write_marks(self.run_dir, snap, entry.get("update"), [a["id"] for a in acks])
        sg.record_acks(self.run_dir, acks, entry.get("update"), snap.get("day"))

    def _retire(self, entry, snap, triggers, menus, done):
        """Standing directives whose target is gone leave the plan (strategic.retire), each answered retired."""
        from . import strategic as sg
        plan, sha = self.store.read()
        ops, acks = sg.retire(plan, snap, done)
        if not ops:
            return
        rec = {"proposer": "strategic", "summary": "retired: %s" % ", ".join(a["id"] for a in acks)}
        entry["proposals"].append(rec)
        dpatch = {"summary": rec["summary"], "escalated": True, "reason": "standing directives retired", "ops": ops}
        candidate, results, report = self._judge(plan, sha, dpatch, snap, triggers, menus, done)
        if any(r.get("ok") for r in results) and self._store(entry, rec, "strategic", pt.accepted(dpatch, results),
                                                            candidate, sha, report["partial"], snap):
            rec["directives"] = acks
            sg.record_acks(self.run_dir, acks, entry.get("update"), snap.get("day"))

    on_directive = None   # callback(id, result, version): the directive desk reports what it changed

    def _directive(self, entry, ev, snap, triggers, menus, done):
        plan, sha = self.store.read()
        patch = ev["patch"]
        record = {"proposer": "directive", "id": ev.get("id"), "summary": patch.get("summary"),
                  "ops": len(patch["ops"])}
        entry["proposals"].append(record)
        candidate, results, report = gt.run_each(plan, patch, snap, triggers, menus, self.costs or _flat(),
                                                 self.ledger, None, incumbent_key=sha, done=done,
                                                 game_judged=gt.GAME_JUDGED)
        record["op_results"] = results
        ok = [r for r in results if r["ok"]]
        if ok:
            record["_suffix"] = " (%d of %d ops)" % (len(ok), len(results))
            self._store(entry, record, "directive-%s" % ev.get("id"), pt.accepted(patch, results), candidate, sha,
                        report["partial"], snap)
        else:
            record["result"] = "refused: every op (%s)" % "; ".join(str(r["why"]) for r in results)[:400]
        record.pop("_suffix", None)
        if self.on_directive is not None:
            try:
                self.on_directive(ev.get("id"), record.get("result"))
            except Exception:  # the desk's record never stops an update
                pass
        return record

    def _adapt(self, entry, snap, triggers, menus, plan_state, done):
        """The deterministic adaptation (adapt.py) goes in before the default and the model: refused keys re-planned
        from the offers, dates moved by the drift, next goals when the old ones are met or impossible."""
        from . import adapt as ad
        from .keys import refused as refused_keys
        t0 = self.clock()
        plan, sha = self.store.read()
        seen = self._expectations(plan, snap)
        refused = refused_keys(plan, plan_state, done=done)
        offers = self._offers_now(snap)
        tree = None
        if self.facts is not None:
            from .horizon import planned_focuses
            tree = self.facts.focus_tree(planned_focuses(plan) + sorted(snap.get("focuses_done") or []))
        broken = [t.get("evidence") or {} for t in triggers if t.get("kind") == "assumption_broken"]
        # the drift counts only what fell due while this run played and after the last shift answered it
        since = max([d for d in (seen.get("_first_day"), seen.get("_drift_answered")) if isinstance(d, int)],
                    default=None)
        report = []
        patch, notes = ad.adapt(plan, snap, offers, refused, plan_state, {t.get("kind") for t in triggers}, tree,
                                broken, self.facts, since=since, report=report)
        if report:
            # checkpoints whose unmet atoms cannot be measured: reported, never lateness (RUN/planner/date_moves.jsonl)
            entry["unmeasurable"] = [r.get("checkpoint") for r in report if r.get("kind") == "checkpoint_unmeasurable"]
            self._date_moves(report, entry)
        if patch and (any("dates moved" in str(n) for n in notes) or patch.get("war_shifts")) \
                and snap.get("day") is not None:
            self._expectations(plan, snap, drift_answered=snap["day"], war_shifts=patch.get("war_shifts"))
        entry["adapt"] = {"notes": notes, "refused_keys": [r["domain"] + ":" + r["key"] for r in refused][:20],
                          "offers": bool(offers), "defeated": ad.defeated(snap)}
        if not patch:
            return None
        record = {"proposer": "adapt", "summary": patch.get("summary"), "ops": len(patch["ops"])}
        if patch.get("war_shifts") or patch.get("war_held"):
            # a war moved by the drift is a measured decision: days per declaration, and those held at latest
            record.update(war_shifts=patch.get("war_shifts") or {}, war_held=patch.get("war_held") or [])
        if patch.get("reasons"):
            # every moved declaration with its reason row: which checkpoint or focus ran late, required vs measured
            # (RUN/planner/date_moves.jsonl; adapt.shift moves none without one)
            record["declaration_moves"] = patch["reasons"]
            self._date_moves(patch["reasons"], entry)
        entry["proposals"].append(record)
        # the re-plan comes from what the game offers or refuses now: the game judges it (offers, refusals), with the
        # shape and the invariants; not the planning tools, whose simulation from the scenario start cannot judge a
        # mid-game re-plan and whose runs cost 85 s each (stream 2 replay: 4 runs, 342 s, the focus path and its
        # windows judged apart and both refused). Its ops go in together.
        candidate, results, report = gt.run_each(plan, patch, snap, triggers, menus, self.costs or _flat(),
                                                 self.ledger, None, incumbent_key=sha, done=done,
                                                 game_judged=gt.GAME_JUDGED)
        record["op_results"] = results
        record["gates"] = {k: report[k] for k in ("ok", "partial", "steps")}
        ok = [r for r in results if r["ok"]]
        if ok:
            record["_suffix"] = " (%d of %d ops)" % (len(ok), len(results))
            self._store(entry, record, "adapt", pt.accepted(patch, results), candidate, sha, report["partial"], snap)
        else:
            record["result"] = "refused: every op (%s)" % "; ".join(str(r["why"]) for r in results)[:400]
        record.pop("_suffix", None)
        entry["latency"]["adapt_s"] = round(self.clock() - t0, 2)
        return record

    def _approved(self):
        """(plan, sha): the plan with its approved rows recorded (adapt.approved_rows), once per run, at the planner's
        first update; a conflict leaves it for the next update. The record carries over a restart and a --continue
        in plan.json's _meta."""
        from . import adapt as ad
        plan, sha = self.store.read()
        if not isinstance(plan, dict):
            return plan, sha
        if ad.approved(plan) is None:
            try:
                self.store.note(ad.APPROVED, ad.approved_rows(plan), sha)
            except Conflict:
                return plan, sha
            plan, sha = self.store.read()
        # which of the plan's focuses are dated (their game effects: war goal, claim, annexation, pact, declaration),
        # recorded once with the approved rows; the gates keep each from starting before the plan's time (dated.py)
        from . import dated as dt
        if self.facts is not None and dt.recorded(plan) is None:
            from .horizon import planned_focuses
            try:
                tree = self.facts.focus_tree(planned_focuses(plan) + [k for k, _ in dt.schedule(plan)])
                self.store.note(dt.DATED, dt.classify(plan, tree), sha)
                plan, sha = self.store.read()
            except Conflict:
                pass
        return plan, sha

    def _lateness(self, plan, snap, plan_state):
        from . import adapt as ad
        seen = self._expectations(plan)
        since = max([d for d in (seen.get("_first_day"), seen.get("_drift_answered")) if isinstance(d, int)],
                    default=None)
        try:
            return ad.lateness(plan, snap, plan_state, since)
        except (TypeError, ValueError, KeyError):
            return None

    def _date_moves(self, rows, entry):
        try:
            with open(os.path.join(self.dir, "date_moves.jsonl"), "a", encoding="utf-8") as f:
                for r in rows:
                    f.write(json.dumps(dict(r, update=entry.get("update")), ensure_ascii=False) + "\n")
        except OSError:
            pass

    # game hours the campaign layer has to answer a new-goals request before the computed default stands for good
    NEW_GOALS_DEADLINE_H = 48

    def _request(self, triggers, snap):
        """A new-goals request when a trigger says the plan's ground changed (a broken assumption, a regime change,
        goals met or impossible, an unplanned war): the campaign layer answers with a new goal and operation set by
        the deadline; meanwhile the computed default (adapt: recovery or next goals, broken rows marked) is in force
        and the executor's owners keep the country running. The planner is never on the path."""
        from .triggers import NEW_GOALS
        why = [t for t in triggers if t.get("kind") in NEW_GOALS]
        if not why:
            return None
        day = snap.get("day") or 0
        return {"type": "new_goals", "because": [t["id"] for t in why][:8],
                "why": "; ".join(str(t.get("why")) for t in why)[:400],
                "deadline_game_hours": self.NEW_GOALS_DEADLINE_H,
                "deadline_date": date_text(day + self.NEW_GOALS_DEADLINE_H // 24) if day else None,
                "default": "the computed default stands (adapt: recovery or next goals, broken rows marked); the "
                           "executor's owners keep every slot filled"}

    # knowledge sources for the packet: [(name, callable(packet, snap) -> JSON-able, max_chars)]; None loads them
    # from HOI4_KNOWLEDGE_DIR (knowledge.py: the packet_sources.py)
    knowledge_sources = None

    def _knowledge(self, packet, snap):
        """Parts from the claims register, the 1.20 re-check list, the combat model and past runs, each capped, a
        failing source left out with its reason; {"absent": why} without sources."""
        from . import knowledge as kn
        s = dict(snap, run_dir=self.run_dir, date=snap.get("date"))
        return kn.parts(packet, s, None if self.knowledge_sources is None else list(self.knowledge_sources))

    def _expectations(self, plan, snap=None, drift_answered=None, war_shifts=None):
        """RUN/planner/expectations.json: the researched date of every dated row, written once (first seen) and
        added to, never overwritten, so a moved date keeps its expectation. `_first_day`: the first game day this
        run's planner saw; `_drift_answered`: the day of the last date shift; `_war_date_shift_days`: days moved per
        declaration. Returns the file's content."""
        from . import adapt as ad
        path = os.path.join(self.dir, "expectations.json")
        have = read_json(path) or {}
        new = dict(have)
        if snap is not None and isinstance(snap.get("day"), int):
            new.setdefault("_first_day", snap["day"])
        if drift_answered is not None:
            new["_drift_answered"] = drift_answered
        if war_shifts:
            # `_war_date_shift_days`: the days each declaration has been moved by the drift in this run (a board
            # measure); the sum is the run's war_date_shift_days
            acc = dict(new.get("_war_date_shift_days") or {})
            for k, v in war_shifts.items():
                acc[k] = acc.get(k, 0) + int(v)
            new["_war_date_shift_days"] = acc
        for key, fields in list(ad.DATED_LISTS.items()) + list(ad.COND_LISTS.items()):
            for r in plan.get(key) or []:
                if isinstance(r, dict) and r.get("id"):
                    date = ad._expected(r, fields)
                    if date:
                        new.setdefault("%s:%s" % (key, r["id"]), date)
        for k, v in (plan.get("focus_deadlines") or {}).items():
            new.setdefault("focus_deadlines:%s" % k, v)
        if new != have:
            write_json(path, new)
        return new

    def _repair_prompt(self, results, report, patch):
        norm = pt.normalize(patch)
        lines = ["", "## Your patch, per operation", ""]
        for r in results:
            op = norm["ops"][r["i"]] if r.get("i") is not None and r["i"] < len(norm.get("ops") or []) else {}
            lines.append("- ops[%s] %s %s: %s" % (r.get("i"), r.get("op"), r.get("key"),
                                                   "APPLIED" if r["ok"] else "REFUSED: %s" % r["why"]))
            if not r["ok"] and op:
                lines.append("    the op was: %s" % json.dumps(op, ensure_ascii=False)[:600])
        if report.get("advice"):
            lines += ["", "Still open after the applied ops: %s" % "; ".join(report["advice"][:6])]
        lines += ["", "The applied ops are in the plan now. Answer with a patch that holds ONLY corrected versions of "
                  "the refused ops (or other ops that reach the same aim with keys the packet's menus and offers "
                  "name), in the exact op shapes above, or {\"ops\": []} to drop them. This is the only repair "
                  "round.", ""]
        return "\n".join(lines)

    def _fault(self, entry, record, results, snap):
        """A refused model proposal is a fault row (AU9 F4: four refusals of the strategist's war aim lived only in the
        journal): RUN/planner/faults.jsonl {kind proposal_refused, update, date, summary, refused ops with the gates'
        exact lines, repaired}; the journal entry names it."""
        bad = [{"i": r.get("i"), "op": r.get("op"), "key": r.get("key"), "why": r.get("why"),
                "repair": bool(r.get("repair"))} for r in results if not r.get("ok")]
        row = {"kind": "proposal_refused", "update": entry.get("update"), "date": snap.get("date"),
               "day": snap.get("day"), "proposer": record.get("proposer"), "summary": record.get("summary"),
               "ops": len(results), "refused": bad, "applied": sum(1 for r in results if r.get("ok")),
               "repair": (record.get("repair") or {}).get("result") if isinstance(record.get("repair"), dict)
               else record.get("repair")}
        entry.setdefault("faults", []).append({"kind": row["kind"], "refused": len(bad)})
        try:
            with open(os.path.join(self.dir, "faults.jsonl"), "a", encoding="utf-8") as f:
                f.write(json.dumps(row, ensure_ascii=False) + "\n")
        except OSError:
            pass

    def _now(self, snap):
        """The state as read now; the packet's own snapshot when no live reader is bound (a replay, a test)."""
        if self.now is None:
            return snap
        try:
            cur = self.now()
        except Exception:  # noqa: BLE001 - a read in progress: judge against the packet's state
            return snap
        return cur if isinstance(cur, dict) and cur.get("day") is not None else snap

    def _stale(self, entry, record, snap, patch, triggers, at):
        """The stale-answer guard (CAMP39: an answer built on 1939.09.03 went in about 150 game days later and wrote
        "finish Poland" after Poland capitulated). The answer's premises are checked against the state read now; an
        answer that no longer fits is not applied: its reasons go in the record and its triggers go back to the model
        (the worker asks again at once). The game never waits for this. True when stale."""
        from . import warfacts as wf
        from .triggers import SCHEDULE
        plan, _sha = self.store.read()
        cur = self._now(snap)
        lat = entry.setdefault("latency", {})
        if isinstance(cur.get("day"), int) and isinstance(snap.get("day"), int):
            lat["packet_to_%s_days" % at] = cur["day"] - snap["day"]
            lat["game_days"] = cur["day"] - snap["day"]
        rule = wf.rules(plan)["stale_answer_days"]
        max_days = rule if isinstance(rule, (int, float)) else SCHEDULE["war" if snap.get("wars") else "peace"]
        why = wf.premises(snap, cur, patch, max_days)
        if self.overtaken():
            why = [{"premise": "overtaken", "by": list(self.overtake)[:6],
                    "why": "an urgent question (%s) came while this routine answer was checked; it is asked again after "
                           "it, on the fresh state" % ", ".join(self.overtake[:3])}] + why
        if not why:
            return False
        self._ack_unanswered(entry, record, patch, snap, why)
        record["result"] = "stale: %s" % "; ".join(w["why"] for w in why)[:400]
        record["stale"] = dict(at=at, packet_date=snap.get("date"), now_date=cur.get("date"), max_days=max_days,
                               premises=why)
        entry["stale"] = record["stale"]
        self.ledger.add(snap.get("day"), "update", "%s:%s" % (entry["folder"], record.get("proposer")), "stale",
                        record["result"][:900])
        known = {t["id"] for t in self.reask}
        self.reask += [dict(t, why="%s (asked again: %s)" % (t.get("why"), why[0]["premise"]))
                       for t in triggers if t["id"] not in known]
        return True

    def _ack_unanswered(self, entry, record, patch, snap, why):
        """A stale or overtaken answer's directives that no ack covers get a refused row with the reason, in acks.jsonl,
        so the next question's feedback names why (CAMP39 7a4fc8a7: 12 directives, none with a row)."""
        from . import strategic as sg
        dirs = [d for d in (patch.get("directives") or []) if isinstance(d, dict)]
        have = {a.get("id") for a in record.get("directives") or []}
        reason = "; ".join(w["why"] for w in why)[:300]
        rows = [{"id": sg.identity(d), "label": d.get("id"), "kind": d.get("kind"), "status": "refused",
                 "why": "stale: " + reason + " (the answer was not applied; ask again on the fresh state)",
                 "alternative": None}
                for d in dirs if sg.identity(d) not in have]
        if rows:
            record["directives"] = (record.get("directives") or []) + rows
            sg.record_acks(self.run_dir, rows, entry.get("update"), snap.get("day"))

    def _model(self, entry, folder, got, escalated, snap, triggers, menus, done, dear):
        """Apply the model's answer op by op on the plan in force now, one repair round for the refused ops, a
        re-apply without a model call when the plan changed under it."""
        t0 = self.clock()
        info = {k: got.get(k) for k in ("role", "provider", "model", "tier", "seconds", "tokens", "usage", "cost_usd", "exit",
                                       "note", "attempts") if got.get(k) is not None}
        patch = got["patch"]
        record = dict(info, proposer=self.proposer.name, summary=patch.get("summary"),
                      ops=len(patch.get("ops") or []))
        entry["proposals"].append(record)
        if self._stale(entry, record, snap, patch, triggers, "answer"):
            return
        if patch.get("directives") or patch.get("memory"):
            self._strategic(entry, record, patch, snap, triggers, menus, done)
        if not patch.get("ops"):
            record["result"] = "no change" if not record.get("directives") else "directives only"
            return
        plan, sha = self.store.read()
        candidate, results, report = self._judge(plan, sha, patch, snap, triggers, menus, done,
                                                 stop=lambda: self._expired(snap, patch))
        record["gates"] = {k: report[k] for k in ("ok", "partial", "steps")}
        record["op_results"] = results
        if report.get("expired") or (any(not r["ok"] for r in results) and self._expired(snap, patch)):
            # stale before the repair round: no second model call and no second lint on an answer that cannot land
            entry["latency"]["stopped_stale"] = True
            if self._stale(entry, record, snap, patch, triggers, "gate"):
                entry["latency"]["model_apply_s"] = round(self.clock() - t0, 2)
                return
        accepted = pt.accepted(patch, results)
        refused = [r for r in results if not r["ok"]]
        if refused:
            self.ledger.add(snap.get("day"), "update", "%s:%s" % (entry["folder"], self.proposer.name), "rejected",
                            "; ".join(str(r["why"]) for r in refused)[:900])
        if refused and self.proposer.name == "model":
            allowed, why, _info = self.budget.decide(triggers, escalated)
            if not allowed and not dear:
                record["repair"] = "skipped: " + why
            else:
                path = os.path.join(folder, "prompt.md")
                with open(path, encoding="utf-8") as f:
                    text = f.read()
                if os.path.exists(os.path.join(folder, "patch.json")):
                    os.replace(os.path.join(folder, "patch.json"), os.path.join(folder, "patch.first.json"))
                with open(path, "w", encoding="utf-8") as f:
                    f.write(text + self._repair_prompt(results, report, patch))
                again = self.proposer.propose(folder, escalated)
                self.budget.record(again.get("seconds"), again.get("tokens"), escalated, again.get("role"),
                                   ok=again.get("patch") is not None, critical=dear)
                rep = {k: again.get(k) for k in ("seconds", "tokens", "provider", "model", "note")
                       if again.get(k) is not None}
                fix = again.get("patch")
                if isinstance(fix, dict) and (fix.get("directives") or fix.get("memory")):
                    # A SECOND ANSWER'S DIRECTIVES COUNT LIKE THE FIRST'S (9de596bb: 6 directives of repair answers
                    # were never processed, only the repaired ops were read)
                    rrec = {}
                    self._strategic(entry, rrec, fix, snap, triggers, menus, done)
                    rep["directives"] = [a.get("id") for a in rrec.get("directives") or []]
                    record["directives"] = (record.get("directives") or []) + (rrec.get("directives") or [])
                if isinstance(fix, dict) and fix.get("ops"):
                    fix = dict(fix, escalated=bool(fix.get("escalated") or patch.get("escalated")),
                               reason=fix.get("reason") or patch.get("reason"))
                    candidate2, results2, report2 = self._judge(candidate, None, fix, snap, triggers, menus, done,
                                                                stop=lambda: self._expired(snap, fix))
                    rep.update(ops=len(fix["ops"]), op_results=results2)
                    if any(r["ok"] for r in results2):
                        candidate = candidate2
                        accepted = pt.merge([accepted, pt.accepted(fix, results2)], summary=patch.get("summary"))
                        accepted["escalated"] = bool(patch.get("escalated") or fix.get("escalated"))
                        results = results + [dict(r, repair=1) for r in results2]
                elif not (isinstance(fix, dict) and fix.get("directives")):
                    rep["result"] = "no change" if isinstance(fix, dict) else "no patch"
                record["repair"] = rep
        n_ok = sum(1 for r in results if r["ok"])
        record["ops_applied"] = n_ok
        record["ops_refused"] = sum(1 for r in results if not r["ok"])
        if record["ops_refused"]:
            self._fault(entry, record, results, snap)
        if not n_ok:
            record["result"] = "refused: every op (%s)" % "; ".join(str(r["why"]) for r in results)[:600]
        else:
            record["_suffix"] = " (%d of %d ops%s)" % (n_ok, len(results),
                                                       ", %d after repair" % sum(1 for r in results if r.get("repair")
                                                                                 and r["ok"])
                                                       if any(r.get("repair") for r in results) else "")
            accepted["summary"] = accepted.get("summary") or patch.get("summary")
            if self._stale(entry, record, snap, patch, triggers, "apply"):
                record.pop("_suffix", None)
                entry["latency"]["model_apply_s"] = round(self.clock() - t0, 2)
                return
            if not self._store(entry, record, self.proposer.name, accepted, candidate, sha, report["partial"], snap):
                # the plan changed under the answer (the executor, the stage, another update): the accepted ops again on
                # the plan in force, no model call; a change elsewhere in the plan refuses nothing (each op is judged on
                # the rows it names), and only a change to an op's own rows refuses that op, with the reason
                for attempt in range(3):
                    plan, sha = self.store.read()
                    candidate, results3, report3 = self._judge(plan, sha, accepted, snap, triggers, menus, done)
                    if not any(r["ok"] for r in results3):
                        record["rebase_refused"] = [str(r["why"])[:160] for r in results3 if not r["ok"]][:4]
                        record["result"] = "refused after a conflict: " + "; ".join(record["rebase_refused"])[:400]
                        break
                    accepted = pt.accepted(accepted, results3)
                    record["_suffix"] = " (re-applied after a conflict, %d ops%s)" % (
                        sum(r["ok"] for r in results3), ", attempt %d" % (attempt + 1) if attempt else "")
                    if self._store(entry, record, self.proposer.name, accepted, candidate, sha, report3["partial"], snap):
                        break
        record.pop("_suffix", None)
        entry["latency"]["model_apply_s"] = round(self.clock() - t0, 2)

    def run(self, triggers, snap, h, plan_state=None, model=True):
        t0 = self.clock()
        with self._count_lock:     # a default-only update may run beside a model update (worker fast lane)
            self.count += 1
            number = self.count
        folder = os.path.join(self.dir, "update-%d" % number)
        os.makedirs(folder, exist_ok=True)
        carried = [t for t in self.deferred if t["id"] not in {x["id"] for x in triggers}]
        if model and carried:
            from .triggers import ranked
            triggers = ranked(list(triggers) + carried)
            self.deferred = []
        from .triggers import URGENT as _URGENT
        self.inflight_urgent = any(t.get("kind") in _URGENT for t in triggers)
        if model and not self.inflight_urgent:
            self.overtake = []
        plan, sha = self._approved()
        escalated = any(t["class"] == "strategy" for t in triggers)
        menus = mn.build(plan, snap, h, triggers, self.facts, self.ledger)
        default = pt.merge([m["default"] for m in menus.values() if m.get("default")],
                           summary="default: " + "; ".join(m["default"]["summary"] for m in menus.values()
                                                           if m.get("default")))
        try:
            from .facts import game_dir as _game_dir
            gdir = _game_dir(run=self.run_dir)
        except Exception:  # the packet is built without the game's decision texts
            gdir = None
        packet = pk.build(plan, snap, h, triggers, menus, self.ledger, escalated, game_dir=gdir)
        # the owner's principles reach every planning packet, the packet's own domains first (20
        # admitted principles in the lookback digest, none in any packet)
        from .lookback import store_for
        packet["principles"] = pr.for_packet(store_for(self.run_dir), list(menus))
        offers = self._offers_now(snap)
        if offers:
            # choose from these: the game offers them now (a key the game refuses is never kept)
            packet["offers"] = {k: (v[:60] if isinstance(v, list) else v) for k, v in offers.items()
                                if k != "focus_unavailable"}
        request = self._request(triggers, snap)
        if request:
            packet["request"] = request
        knowledge = self._knowledge(packet, snap)
        if knowledge:
            packet["knowledge"] = knowledge
        # the military picture and the model's own strategic layer (memory, acks of its directives, standing
        # directives, open queries and their answers), then the delta against the last packet a model answered
        from . import strategic as sg
        mil = pk.military_view(snap, self.run_dir)
        if mil:
            packet["military"] = mil
        # the war as it is now: capitulations with their date, own and enemy surrender, fronts, idle divisions at war,
        # the plan's operations with their phase and due state (warfacts.view)
        from . import warfacts as wf
        if getattr(self, "_phases", None) is None:
            self._phases = wf.PhaseReader()
        war = wf.view(plan, snap, self._phases.read(pk.record_path(self.run_dir)))
        if war:
            packet["war"] = war
            write_json(os.path.join(self.dir, "war.json"), war)    # the strategist's stage packet reads it
        fr = pk.fronts_view(snap, self.run_dir)
        if fr:
            packet["fronts"] = fr
        packet["strategic"] = sg.view(self.run_dir, plan)
        ws = sg.war_signals(snap)
        if ws:
            packet["strategic"]["war_signals"] = ws
        from . import feed
        fb = feed.view(self.run_dir, snap)
        if fb:
            packet["feedback"] = fb
        packet["ages"] = feed.ages(packet, snap)
        late = self._lateness(plan, snap, plan_state)
        if late:
            packet["lateness"] = late     # the approved plan keeps its dates: lateness is a reading (adapt.lateness)
        write_json(os.path.join(folder, "packet.full.json"), packet)
        self._full_packet = packet
        last = read_json(os.path.join(sg.strategy_dir(self.run_dir), "last_answered.json"))
        shown = pk.compact(packet, last)
        if self.trim_level:
            shown = pk.trim(shown, self.trim_level)
        write_json(os.path.join(folder, "packet.json"), shown)
        with open(os.path.join(folder, "prompt.md"), "w", encoding="utf-8") as f:
            f.write(pk.prompt(os.path.join(folder, "packet.json"), os.path.join(folder, "patch.json"), escalated,
                              request))
        entry = {"update": number, "folder": os.path.basename(folder), "date": snap.get("date"), "day": snap.get("day"),
                 "packet": {"tokens": pk.tokens(shown), "trim": self.trim_level},
                 "model": bool(model and self.proposer is not None),
                 "triggers": [t["id"] for t in triggers], "escalated": escalated, "proposals": [],
                 "principles": [p["id"] for p in packet["principles"]], "latency": {},
                 "carried": [t["id"] for t in carried] if model else []}
        if request:
            entry["request"] = dict(request, answered=False)
        seen = [t.get("seen_at") for t in triggers if isinstance(t.get("seen_at"), (int, float))]
        if seen:
            entry["latency"]["waited_s"] = round(t0 - min(seen), 2)
        done = done_set(snap, plan_state)
        # 0. a person's directives go in first (typed and assessed by directives.py), then the plan adapts to the
        # game as it is (refused keys, dates, goals), no model
        for t in triggers:
            if t.get("kind") == "directive" and (t.get("evidence") or {}).get("patch"):
                self._directive(entry, t["evidence"], snap, triggers, menus, done)
        self._adapt(entry, snap, triggers, menus, plan_state, done)
        # 0b. the model's standing conditional directives whose condition holds now (strategic.pending), the
        # directives a race deferred from an earlier update, and the standing ones whose target is gone retire
        from . import strategic as sg
        self._retire(entry, snap, triggers, menus, done)
        for row in sg.take_deferred(self.run_dir):
            rec = {"proposer": "strategic", "summary": "deferred directives of update %s" % row.get("update")}
            entry["proposals"].append(rec)
            self._strategic(entry, rec, {"directives": row.get("directives") or []}, snap, triggers, menus, done,
                            retry=True)
        due = sg.pending(self.store.read()[0], snap)
        if due:
            rec = {"proposer": "strategic", "summary": "conditional directives due: %s" % ", ".join(
                str(d.get("id")) for d in due)}
            entry["proposals"].append(rec)
            self._strategic(entry, rec, {"directives": due}, snap, triggers, menus, done)
        # 1. the computed default goes in now; nothing waits for a model
        if default["ops"]:
            self._apply_default(entry, default, menus, snap, triggers, done)
        # 2. the model's answer, when the hour's use allows it by value and urgency (budget.decide)
        if self.proposer is not None and model:
            from .triggers import critical as is_critical
            dear = is_critical(triggers)
            from . import wake as wk
            wpath = os.path.join(sg.strategy_dir(self.run_dir), "wake.json")
            wmem = read_json(wpath) or wk.fresh_memory()
            woke, wwhy, wevents = wk.decide(triggers, snap.get("day"), wmem, getattr(self, "_full_packet", None))
            entry["wake"] = wwhy
            if self.proposer.name == "agent":
                allowed, why, binfo = True, "the user's agent", {}
            elif not woke:
                allowed, why, binfo = False, wwhy, {"wake": False}
            else:
                allowed, why, binfo = self.budget.decide(triggers, escalated)
            entry["budget"] = dict(binfo, decision=why)
            if allowed:
                tm = self.clock()
                got = self.proposer.propose(folder, escalated)
                if isinstance(got.get("patch"), dict) and getattr(self, "_full_packet", None) is not None:
                    write_json(os.path.join(sg.strategy_dir(self.run_dir), "last_answered.json"), self._full_packet)
                entry["latency"]["model_s"] = round(self.clock() - tm, 2)
                if self.proposer.name == "model":
                    self.budget.record(got["seconds"], got.get("tokens"), escalated, got.get("role"),
                                       ok=got.get("patch") is not None, critical=dear)
                if isinstance(got.get("patch"), dict):
                    self.trim_level = 0
                    self._model(entry, folder, got, escalated, snap, triggers, menus, done, dear)
                    # the events are answered (a failed answer is not: its triggers are retried; a stale one is
                    # asked again, so it does not count as asked)
                    if not entry.get("stale"):
                        wk.called(wmem, snap.get("day"), wevents, closed=any(
                            str(p.get("result", "")).startswith("applied") for p in entry["proposals"]
                            if p.get("proposer") == self.proposer.name) or None)
                        write_json(wpath, wmem)
                    if entry.get("request"):
                        entry["request"]["answered"] = any(str(p.get("result", "")).startswith("applied")
                                                           for p in entry["proposals"] if p.get("proposer") ==
                                                           self.proposer.name)
                else:
                    info = {k: got.get(k) for k in ("role", "provider", "model", "tier", "seconds", "tokens", "usage",
                                                   "cost_usd", "exit", "note", "attempts") if got.get(k) is not None}
                    entry["proposals"].append(dict(info, proposer=self.proposer.name, result="no patch",
                                                   failure=self._failure_class(got)))
                    if self._failure_class(got) == "timeout":
                        self.trim_level = min(self.trim_level + 1, 2)      # the retry reads a trimmed packet
                    # the answer failed (out of format, timed out, an error): its triggers go with the next model
                    # update, each at most MAX_RETRIES times (the default is in force meanwhile)
                    again = []
                    for t in triggers:
                        n = self.retries.get(t["id"], 0)
                        if n < self.MAX_RETRIES and not self.proposer_stopping():
                            self.retries[t["id"]] = n + 1
                            again.append(t)
                    known = {t["id"] for t in self.deferred}
                    self.deferred += [t for t in again if t["id"] not in known]
                    entry["retried"] = [t["id"] for t in again]
            else:
                entry["proposals"].append({"proposer": self.proposer.name, "result": "skipped: " + why,
                                           "skip": binfo})
                if binfo.get("wake") is not False:  # not a decision: nothing to carry
                    known = {t["id"] for t in self.deferred}
                    self.deferred += [t for t in triggers if t["id"] not in known]
                    self.deferred = self.deferred[-40:]
        entry["seconds"] = round(self.clock() - t0, 2)
        entry["latency"]["total_s"] = entry["seconds"]
        for p in entry["proposals"]:
            if p.get("proposer") == getattr(self.proposer, "name", None) and str(p.get("result", "")).startswith(
                    "applied"):
                for t in triggers:
                    self.retries.pop(t["id"], None)
        self._count(entry)
        self._journal(entry)
        return entry

    def proposer_stopping(self):
        return bool(getattr(self.proposer, "stop_requested", None))


def _split(menus):
    return [(d, m["default"]) for d, m in menus.items() if m.get("default")]


def _flat():
    from .horizon import Costs
    return Costs()
