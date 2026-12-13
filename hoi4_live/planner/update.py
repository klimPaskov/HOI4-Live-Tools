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
        got = self._claude(folder, escalated)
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

    def _claude(self, folder, escalated):
        role = "strategist" if escalated else "planner"
        argv = [sys.executable, os.path.join(self.tools, "strategist", "run.py"), "--role", role, "--run", folder,
                "--prompt", os.path.join(folder, "prompt.md"), "--timeout", str(self.timeout)]
        if escalated:
            argv += ["--revision", "full"]
        if self.provider:
            argv += ["--provider", self.provider]
        t0 = time.time()
        code = self.runner(argv, self.timeout)
        secs = time.time() - t0
        manifest = read_json(os.path.join(folder, "agents-manifest.json")) or {}
        entry = (manifest.get("roles") or {}).get(role) or {}
        usage = entry.get("usage") or {}
        return {"patch": read_json(os.path.join(folder, "patch.json")), "seconds": round(secs, 1), "exit": code,
                "role": role, "model": entry.get("resolved_model") or entry.get("model_alias"),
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

    def _retry_refused(self, folder, plan, patch, escalated, dear, done):
        """None when the model's patch applies; else (why the retry did not run or "", the retry's answer or None,
        the refusal): ONE immediate retry in the same update, its prompt carrying the refusal, counted in the
        budget (the live stream of 11 Dec: answers refused for their format reached nothing)."""
        if not patch.get("ops") or self.proposer.name != "model":
            return None
        try:
            pt.apply(plan, patch, done=done)
            return None
        except pt.PatchError as exc:
            why = str(exc)
        allowed, skip = self.budget.allow(escalated, dear)
        if not allowed:
            return skip, None, why
        path = os.path.join(folder, "prompt.md")
        with open(path, encoding="utf-8") as f:
            text = f.read()
        if os.path.exists(os.path.join(folder, "patch.json")):
            os.replace(os.path.join(folder, "patch.json"), os.path.join(folder, "patch.refused.json"))
        with open(path, "w", encoding="utf-8") as f:
            f.write(text + "\nYour previous patch (patch.refused.json) was refused: %s\nWrite a corrected patch: "
                    "the same decision in the exact op shapes above.\n" % why)
        again = self.proposer.propose(folder, escalated)
        self.budget.record(again.get("seconds"), again.get("tokens"), escalated, again.get("role"),
                           ok=again.get("patch") is not None, critical=dear)
        return "", again, why

    def run(self, triggers, snap, h, plan_state=None):
        t0 = self.clock()
        self.count += 1
        folder = os.path.join(self.dir, "update-%d" % self.count)
        os.makedirs(folder, exist_ok=True)
        plan, sha = self.store.read()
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
        # the owner's principles reach every planning packet, the packet's own domains first (J2c, 10 Dec 2026: 20
        # admitted principles in the lookback digest, none in any packet)
        from .lookback import store_for
        packet["principles"] = pr.for_packet(store_for(self.run_dir), list(menus))
        write_json(os.path.join(folder, "packet.json"), packet)
        with open(os.path.join(folder, "prompt.md"), "w", encoding="utf-8") as f:
            f.write(pk.prompt(os.path.join(folder, "packet.json"), os.path.join(folder, "patch.json"), escalated))
        entry = {"update": self.count, "date": snap.get("date"), "day": snap.get("day"),
                 "triggers": [t["id"] for t in triggers], "escalated": escalated, "proposals": [],
                 "principles": [p["id"] for p in packet["principles"]]}
        proposals = []
        if self.proposer is not None:
            from .triggers import critical as is_critical
            dear = is_critical(triggers)
            allowed, why = (True, "") if self.proposer.name == "agent" else self.budget.allow(escalated, dear)
            if allowed:
                got = self.proposer.propose(folder, escalated)
                if self.proposer.name == "model":
                    self.budget.record(got["seconds"], got.get("tokens"), escalated, got.get("role"),
                                       ok=got.get("patch") is not None, critical=dear)
                info = {k: got.get(k) for k in ("role", "provider", "model", "seconds", "tokens", "usage", "cost_usd", "exit", "note")
                        if got.get(k) is not None}
                if isinstance(got.get("patch"), dict):
                    retry = self._retry_refused(folder, plan, got["patch"], escalated, dear, done_set(snap, plan_state))
                    if retry is not None:
                        # the refused answer stays in the journal; the retry is the model's proposal
                        refused, again, why = retry
                        entry["proposals"].append(dict(info, proposer=self.proposer.name,
                                                       summary=got["patch"].get("summary"),
                                                       ops=len(got["patch"].get("ops") or []),
                                                       result="refused: %s" % why))
                        self.ledger.add(snap.get("day"), "update", "update-%d:%s" % (self.count, self.proposer.name),
                                        "rejected", why)
                        if again is not None and isinstance(again.get("patch"), dict):
                            info = dict({k: again.get(k) for k in ("role", "provider", "model", "seconds", "tokens",
                                                                    "usage", "cost_usd", "exit", "note") if again.get(k) is not None},
                                        retry=1)
                            proposals.append((self.proposer.name, again["patch"], info))
                        elif again is not None:
                            entry["proposals"].append({"proposer": self.proposer.name, "retry": 1,
                                                       "result": "no patch"})
                        else:
                            entry["proposals"].append({"proposer": self.proposer.name, "retry": 1,
                                                       "result": "skipped: " + refused})
                    else:
                        proposals.append((self.proposer.name, got["patch"], info))
                else:
                    entry["proposals"].append(dict(info, proposer=self.proposer.name, result="no patch"))
            else:
                entry["proposals"].append({"proposer": self.proposer.name, "result": "skipped: " + why})
        if default["ops"]:
            proposals.append(("default", default, {}))
        done = done_set(snap, plan_state)
        for name, proposal, info in proposals:
            record = dict(info, proposer=name, summary=proposal.get("summary"), ops=len(proposal.get("ops") or []))
            entry["proposals"].append(record)
            if not proposal.get("ops"):
                record["result"] = "no change"
                continue
            try:
                candidate = pt.apply(plan, proposal, done=done)
            except pt.PatchError as exc:
                record["result"] = "refused: %s" % exc
                self.ledger.add(snap.get("day"), "update", "update-%d:%s" % (self.count, name), "rejected", exc)
                continue
            result = gt.run(plan, candidate, proposal, snap, triggers, menus, self.costs or _flat(), self.ledger,
                            self.tools, incumbent_key=sha)
            record["gates"] = result
            if not result["ok"] and name == "default":
                # one domain's pick must not hold back the others: keep each domain's pick that passes with the
                # ones kept before it, and withhold the failing ones for a while
                proposal, candidate, result, dropped = self._split_default(plan, menus, snap, triggers, sha, done)
                record.update(gates=result, dropped=dropped, summary=proposal.get("summary"),
                              ops=len(proposal.get("ops") or []))
            if not result["ok"]:
                failed = [s for s in result["steps"] if not s["ok"]][-1]
                record["result"] = "gates: %s" % failed["gate"]
                self.ledger.add(snap.get("day"), "update", "update-%d:%s" % (self.count, name), "rejected",
                                "%s: %s" % (failed["gate"], "; ".join(failed["detail"])))
                continue
            write_json(os.path.join(folder, "applied.json"), proposal)
            try:
                version = self.store.apply(candidate, sha, proposal.get("summary") or name, proposer=name,
                                           trigger=",".join(entry["triggers"])[:300], gates="partial" if result["partial"] else "full")
            except Conflict as exc:
                record["result"] = "conflict: %s" % exc
                break
            record["result"] = "applied v%d" % version
            entry["version"] = version
            entry["applied"] = name
            entry["summary"] = proposal.get("summary")
            for op in proposal.get("ops") or []:
                self.ledger.add(snap.get("day"), "patch", "%s:%s" % (op.get("op"), op.get("key")), "applied",
                                proposal.get("summary"))
            break
        entry["seconds"] = round(self.clock() - t0, 2)
        self._journal(entry)
        return entry


def _split(menus):
    return [(d, m["default"]) for d, m in menus.items() if m.get("default")]


def _flat():
    from .horizon import Costs
    return Costs()
