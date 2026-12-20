"""The gate subset an update passes before it is applied (docs/dev/ROLLING_PLAN.md section 4).

    shape      only allowed operations; strategy keys only in an escalated update with a reason
    invariants ids kept, nothing done listed again, strategy keys unchanged unless escalated, nothing the
               ledger shows failed inside its cooldown
    validate   validate_plan.py --strict: no more errors than the plan in force has
    lint       lint_plan.py: for every rule, no more errors than the plan in force has (the lint is anchored at
               the scenario start; errors that come from the start are in both plans and cancel)
    anchored   from today's state: each queue a trigger named low is no longer low (when the menu had options),
               every short equipment family has a line, a new line or the first place in production_priority

validate and lint need the planning tools and the game files (facts.tools_dir); without them those two steps
are skipped and the result says `partial`.
"""

import concurrent.futures
import hashlib
import json
import os
import queue
import re
import subprocess
import sys
import tempfile
import threading
import time

from . import horizon as hz
from . import patch as pt

STRATEGY_PATHS = ("goal", "phases", "checkpoints", "horizons", "contingencies", "force_posture", "army_layout",
                  "army_group", "armies", "war_by_phase", "peace", "diplomacy", "faction", "invasions",
                  "war.enemies", "war.axes", "war.theatre", "war.guard_states")


def _at(plan, dotted):
    node = plan
    for p in dotted.split("."):
        if not isinstance(node, dict):
            return None
        node = node.get(p)
    return node


def _ids(items):
    return {x.get("id") for x in items or [] if isinstance(x, dict) and x.get("id")}


def invariants(incumbent, candidate, patch, snap, ledger=None):
    errors = []
    if not patch.get("escalated"):
        for path in STRATEGY_PATHS:
            if json.dumps(_at(incumbent, path), sort_keys=True) != json.dumps(_at(candidate, path), sort_keys=True):
                errors.append("%s changed without an escalated update" % path)
    removed = {op.get("id") for op in patch.get("ops") or [] if op.get("op") == "remove"}
    for key, value in incumbent.items():
        if isinstance(value, list):
            lost = _ids(value) - _ids(candidate.get(key)) - removed
            if lost and key not in ("research_path",):
                errors.append("%s lost item ids %s (the executor keys its memory on them)" % (key, sorted(lost)[:5]))
    # the approved plan's dated rows (adapt.approved: recorded at the planner's first update) keep their dates and
    # stay; a candidate that moves, shifts or removes one is refused, naming the row
    from . import adapt as ad
    base = ad.approved(incumbent)
    if base is not None:
        if ad.approved(candidate) != base:
            errors.append("_meta.%s changed: the approved rows are recorded once per run" % ad.APPROVED)
        was = set(ad.approved_changes(base, incumbent))
        for c in ad.approved_changes(base, candidate):
            if c not in was:
                errors.append("approved plan row changed: %s (the approved plan keeps its dates and rows; "
                              "answer lateness with directives)" % c)
    # a dated focus (war goal, claim, annexation, pact, declaration: from the game's focus effects) never starts
    # before the plan's time for it (dated.py)
    from . import dated as dt
    errors += dt.violations(incumbent, candidate, snap)
    errors += dt.order_violations(incumbent, candidate, snap, patch.get("misfits") or ())
    done_t = set(snap.get("research_done") or [])
    done_f = set(snap.get("focuses_done") or [])
    new_t = set(hz.planned_techs(candidate)) - set(hz.planned_techs(incumbent))
    new_f = set(hz.planned_focuses(candidate)) - set(hz.planned_focuses(incumbent))
    if new_t & done_t:
        errors.append("researched techs listed again: %s" % sorted(new_t & done_t)[:5])
    if new_f & done_f:
        errors.append("completed focuses listed again: %s" % sorted(new_f & done_f)[:5])
    if ledger:
        day = snap.get("day")
        new_eq = {e.get("equipment") for e in candidate.get("production") or [] if isinstance(e, dict)} - \
                 {e.get("equipment") for e in incumbent.get("production") or [] if isinstance(e, dict)}
        for key in sorted(new_t | new_f | {e for e in new_eq if e}):
            if ledger.failed(key, day):
                errors.append("%s failed recently (ledger); not re-proposed inside its cooldown" % key)
    return errors


def anchored(candidate, snap, triggers, menus, costs):
    errors = []
    h = hz.estimate(candidate, snap, costs)
    for t in triggers:
        d = t.get("domain")
        if t["kind"] != "horizon_low" or d not in ("research", "focus"):
            continue
        if h[d]["low"] and (menus.get(d) or {}).get("options"):
            errors.append("%s is still low after the update: %s" % (d, h[d]["why"]))
    short = set((snap.get("shortages") or {}))
    if any(t.get("domain") == "production" for t in triggers):
        lines = set(snap.get("lines") or {})
        entries = {e.get("equipment") or "" for e in candidate.get("production") or [] if isinstance(e, dict)
                   and not e.get("remove")}
        first = (candidate.get("production_priority") or [None])[0]
        for fam in sorted(short):
            if not any(x.startswith(fam) for x in lines | entries) and first != fam:
                errors.append("%s is short and the update gives it no line" % fam)
    return errors


# _meta keys the plan store and the rollback write (store.py); the tools check the plan without them.
STORE_META = ("version", "parent", "updated", "update_summary", "proposer", "trigger", "gates", "rolled_back_from")


class ToolGates:
    """validate_plan --strict and lint_plan through the planning tools, with the incumbent's counts cached."""

    def __init__(self, tools_dir, game_dir=None, mods=(), runner=None, timeout=120, resident=None):
        self.tools, self.game, self.mods, self.timeout = tools_dir, game_dir, list(mods), timeout
        self.runner = runner or self._run
        self._cache = {}
        # the tools run in worker processes that stay up (scripts/plan_tools_server.py), so the game files are
        # parsed once per process and not once per plan (a lint of a recorded campaign plan took 20-30 s of which
        # 10 s was reading the game). Off with an injected runner (tests) or HOI4_LIVE_RESIDENT_TOOLS=0.
        if resident is None:
            resident = runner is None and os.environ.get("HOI4_LIVE_RESIDENT_TOOLS", "1") != "0"
        self._resident = {} if resident else None
        self._resident_lock = threading.Lock()
        self.runs = {"resident": 0, "process": 0}

    def _run(self, argv):
        tool = self._tool_of(argv)
        if tool and self._resident is not None:
            try:
                return self._run_resident(tool, argv)
            except subprocess.TimeoutExpired:
                raise
            except (OSError, ValueError, KeyError, RuntimeError):
                pass  # the worker is gone or answered badly: this run goes the command-line way
        self.runs["process"] += 1
        p = subprocess.run(argv, capture_output=True, text=True, timeout=self.timeout, encoding="utf-8",
                           errors="replace")
        return p.returncode, (p.stdout or "") + (p.stderr or "")

    def _tool_of(self, argv):
        """"lint" or "validate" for [python, -I, <tools>/hoi4facts/lint_plan.py | validate_plan.py, ...]."""
        if len(argv) < 3 or not os.path.abspath(argv[2]).startswith(os.path.abspath(self.tools) + os.sep):
            return None
        name = os.path.basename(argv[2])
        return {"lint_plan.py": "lint", "validate_plan.py": "validate"}.get(name)

    def _worker(self, tool):
        w = self._resident.get(tool)
        if w is None or w.poll() is not None:
            server = os.path.join(self.tools, "plan_tools_server.py")
            if not os.path.isfile(server):
                raise OSError("no plan_tools_server.py")
            w = subprocess.Popen([sys.executable, "-I", server], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                 stderr=subprocess.DEVNULL, text=True, encoding="utf-8", errors="replace", bufsize=1)
            w.lock, w.queue, w.seq = threading.Lock(), queue.Queue(), 0

            def pump():
                for line in w.stdout:
                    w.queue.put(line)
                w.queue.put(None)
            threading.Thread(target=pump, daemon=True).start()
            first = w.queue.get(timeout=60)
            if not first or not json.loads(first).get("ready"):
                w.kill()
                raise RuntimeError("plan_tools_server did not start")
            self._resident[tool] = w
        return w

    def _run_resident(self, tool, argv):
        with self._resident_lock:
            w = self._worker(tool)
        with w.lock:  # one request at a time per worker; lint and validate are two workers, so they overlap
            w.seq += 1
            try:
                w.stdin.write(json.dumps({"id": w.seq, "tool": tool, "argv": argv[3:]}) + "\n")
                w.stdin.flush()
                line = w.queue.get(timeout=self.timeout)
            except queue.Empty:
                w.kill()  # a run past its time is ended like the command line's (the next one starts a new worker)
                raise subprocess.TimeoutExpired(argv, self.timeout)
            except OSError:
                w.kill()
                raise
            if not line:
                raise RuntimeError("plan_tools_server ended")
            reply = json.loads(line)
            if reply.get("id") != w.seq:
                w.kill()
                raise RuntimeError("plan_tools_server answered another request")
        self.runs["resident"] += 1
        return reply["rc"], reply["out"]

    def close(self):
        for w in (self._resident or {}).values():
            try:
                w.stdin.close()
                w.wait(timeout=5)
            except Exception:  # noqa: BLE001
                w.kill()
            try:
                w.stdout.close()
            except Exception:  # noqa: BLE001
                pass
        if self._resident:
            self._resident.clear()

    def warm(self, plan):
        """Count the plan in force on a thread, so the workers have read the game files before the first update
        asks (the count is cached for the first update's incumbent)."""
        t = threading.Thread(target=lambda: self.counts(plan), daemon=True)
        t.start()
        return t

    def _args(self):
        out = ["--game", self.game] if self.game else []
        for m in self.mods:
            out += ["--mod", m]
        return out

    @staticmethod
    def checked(plan):
        """The plan as the tools check it: without the version bookkeeping the store writes into _meta, so an
        applied candidate and the next incumbent are the same plan to the tools."""
        if not isinstance(plan, dict) or not isinstance(plan.get("_meta"), dict):
            return plan
        out = dict(plan)
        out["_meta"] = {k: v for k, v in plan["_meta"].items() if k not in STORE_META}
        out["_meta"]["version"] = 1
        return out

    @classmethod
    def content_key(cls, plan):
        return hashlib.sha256(json.dumps(cls.checked(plan), sort_keys=True).encode("utf-8")).hexdigest()

    def counts(self, plan, key=None):
        """{"validate": n, "lint": {rule: n}} for a plan, cached by its content; both tools run at once."""
        key = self.content_key(plan)
        if key in self._cache:
            return self._cache[key]
        with tempfile.TemporaryDirectory() as d:
            path = os.path.join(d, "plan.json")
            with open(path, "w", encoding="utf-8") as f:
                json.dump(self.checked(plan), f)
            argvs = [[sys.executable, "-I", os.path.join(self.tools, "validate_plan.py"), path, "--strict"],
                     [sys.executable, "-I", os.path.join(self.tools, "hoi4facts", "lint_plan.py"), path, "--json"]]
            with concurrent.futures.ThreadPoolExecutor(2) as pool:
                (_, vout), (_, lout) = pool.map(lambda a: self.runner(a + self._args()), argvs)
        found = re.findall(r"(\d+) error\(s\)", vout)
        rules, lines = {}, []
        try:
            lint = json.loads(lout[lout.index("{"):])
            for f in lint.get("findings") or []:
                if f.get("severity") == "error":
                    rules[f["rule"]] = rules.get(f["rule"], 0) + 1
                    lines.append("lint %s: %s" % (f["rule"], str(f.get("message") or "")[:240]))
        except ValueError:
            rules = {"_unreadable": 1}
        lines = [ln[len("error: "):][:240] for ln in vout.splitlines() if ln.startswith("error: ")] + lines
        out = {"validate": int(found[-1]) if found else 0, "lint": rules, "lines": lines}
        if len(self._cache) > 32:
            self._cache.clear()
        self._cache[key] = out
        return out


# Lint rules that simulate the factory pool from the scenario start. Mid-game the executor adds a new line once,
# from the factories idle at that moment (never from other lines), so a line added from today cannot
# over-allocate the live pool; the ratchet does not hold these rules against a patch whose production change is
# only such additions.
START_POOL_RULES = ("production.factories", "production.day0")


def _adds_lines_from_now(patch, snap):
    from .state import day_of
    today = snap.get("day")
    prod = [op for op in patch.get("ops") or [] if str(op.get("key", "")).split(".")[0] == "production"]
    if not prod or today is None:
        return False
    for op in prod:
        item = op.get("item") if isinstance(op.get("item"), dict) else None
        start = day_of(item.get("from")) if item else None
        if op.get("op") != "add" or start is None or start < today - 1:
            return False
    return True


def run(incumbent, candidate, patch, snap, triggers, menus, costs, ledger=None, tools=None, incumbent_key=None):
    """{"ok", "partial", "steps": [{"gate", "ok", "detail", "seconds"}]}; stops at the first failing step."""
    steps = []

    def step(name, fn):
        t0 = time.time()
        errors = fn()
        steps.append({"gate": name, "ok": not errors, "detail": errors[:8], "seconds": round(time.time() - t0, 2)})
        return not errors

    ok = step("shape", lambda: pt.shape_errors(patch)) and \
        step("invariants", lambda: invariants(incumbent, candidate, patch, snap, ledger))
    partial = tools is None
    if ok and tools is not None:
        before = tools.counts(incumbent, incumbent_key)
        after = tools.counts(candidate)

        def validate():
            return [] if after["validate"] <= before["validate"] else [
                "validate_plan --strict: %d errors, the plan in force has %d" % (after["validate"], before["validate"])
            ] + explain(before, after)

        exempt = START_POOL_RULES if _adds_lines_from_now(patch, snap) else ()

        def lint():
            return ["lint %s: %d errors, the plan in force has %d" % (r, n, before["lint"].get(r, 0))
                    for r, n in sorted(after["lint"].items()) if n > before["lint"].get(r, 0) and r not in exempt]
        ok = step("validate", validate) and step("lint", lint)
    if ok:
        ok = step("anchored", lambda: anchored(candidate, snap, triggers, menus, costs))
    return {"ok": ok, "partial": partial, "steps": steps}


# ---------------------------------------------------------------------------------------------- per operation
# Stream 2: 23 DeepSeek patches and 6 Claude patches were thrown away whole at validate or lint for a
# few new errors. Now each op is judged on its own: shape and invariants per op (cheap), the planning tools on the
# whole candidate, and when they find new errors the ops behind them are found (by the errors' keys, then by
# groups of ops) and left out with the errors as their reason; the rest goes in.

LINT_ROOTS = {"production": ("production", "production_priority", "production_floors", "stockpile_targets"),
              "focus": ("focus_path", "focus_fallback", "focus_when", "focus_deadlines"),
              "fair": ("diplomacy", "decision_rules", "decisions"),
              "research": ("research_path", "research_priority", "research_fallback"),
              "construction": ("construction_plan", "construction"), "politics": ("politics", "politics_auto"),
              "decisions": ("decision_rules", "decisions"), "war": ("war", "operations", "army_group", "armies"),
              "training": ("training", "training_rules", "templates"), "designs": ("designs",),
              "army": ("army_layout", "armies", "army_group"), "navy": ("navy",), "air": ("air_plan", "air")}
MAX_TOOL_RUNS = 4


class _Expired(Exception):
    """The answer under judgement went stale between two planning-tool runs."""


def _norm(line):
    return re.sub(r"\d+", "#", line)


def new_errors(before, after):
    """The error lines of `after` that `before` does not have (numbers ignored, so a shifted index matches)."""
    have = {}
    for ln in before.get("lines") or []:
        have[_norm(ln)] = have.get(_norm(ln), 0) + 1
    out = []
    for ln in after.get("lines") or []:
        k = _norm(ln)
        if have.get(k):
            have[k] -= 1
        else:
            out.append(ln)
    return out


def explain(before, after, limit=6):
    """The new error lines themselves, so a refusal says what is wrong and not only how many (a run's 13 repeats of
    one refused patch came from a count with no detail): each as "error: <line>"."""
    return ["error: %s" % ln for ln in new_errors(before, after)[:limit]]


def _error_roots(line, keys):
    """The plan keys an error line names: the lint rule's family, the validate line's first key, any op key in it."""
    roots = set()
    m = re.match(r"lint ([a-z_]+)\.", line)
    if m:
        roots.update(LINT_ROOTS.get(m.group(1), (m.group(1),)))
    m = re.match(r"(?:schema: )?([a-z_]+)(?:\[|\.|:| )", line)
    if m and not line.startswith("lint "):
        roots.add(m.group(1))
    roots.update(k for k in keys if re.search(r"\b%s\b" % re.escape(k), line))
    return roots


def _judged(lines, game_judged):
    """The error lines the gates judge: a lint line of a game-judged family is left out."""
    return [ln for ln in lines if not any(ln.startswith("lint " + e) for e in game_judged)]


def _worse(before, after, exempt=()):
    out = []
    if after["validate"] > before["validate"]:
        out.append("validate_plan --strict: %d errors, the plan in force has %d" % (after["validate"],
                                                                                 before["validate"]))
        out += explain(before, after)
    out += ["lint %s: %d errors, the plan in force has %d" % (r, n, before["lint"].get(r, 0))
            for r, n in sorted(after["lint"].items()) if n > before["lint"].get(r, 0) and r not in exempt
            and not any(r.startswith(e) for e in exempt if e.endswith("."))]
    return out


# Lint families the game itself judges once its offers are read: the lint simulates the plan from the scenario
# start, so a focus the game offers now or a line moved off a design the game refuses cannot be judged by it
# mid-game (stream 2 replay: every focus of the new government's tree failed focus.condition "scheduled from 1939").
GAME_JUDGED = ("focus.", "production.")


# A WAR THE GAME ALREADY FIGHTS IS A FACT, NOT A PROPOSAL (CAMP39 389ab5cb, AU9 F4: every model proposal that
# named England in war.enemies after Poland fell was refused for four lint errors on war_eng, a war at its 1939.09.03
# start, about its air lines and timetable; no edit of the proposal could remove them and the repair round answered
# "no change" four times). A new lint line about a war whose every enemy the snapshot reads at war with us now is
# recorded on the gate step and does not refuse the op; the plan's own force design for that war is the owners'.
WAR_ID = re.compile(r"\b(war_[a-z]{3}(?:_[a-z]{3})*)\b")


def at_war_now(snap):
    wf = (snap or {}).get("war_facts") or {}
    cap = set(wf.get("capitulated") or []) | set((snap or {}).get("capitulated") or [])
    return (set((snap or {}).get("wars") or []) | set(wf.get("active_enemies") or [])) - cap


def fought(before, after, snap):
    """(after without the new lint lines on wars fought now, those lines)."""
    now = at_war_now(snap)
    if not now:
        return after, []
    out, lint = [], dict(after.get("lint") or {})
    for ln in new_errors(before, after):
        if not ln.startswith("lint "):
            continue
        ids = WAR_ID.findall(ln.split(":", 1)[1] if ":" in ln else ln)
        tags = {t.upper() for w in ids for t in w.split("_")[1:]}
        if ids and tags and tags <= now:
            rule = ln[len("lint "):].split(":", 1)[0]
            if lint.get(rule):
                lint[rule] -= 1
                out.append(ln)
    if not out:
        return after, []
    lines = list(after.get("lines") or [])
    for ln in out:
        if ln in lines:
            lines.remove(ln)
    return dict(after, lint=lint, lines=lines), out


def run_each(incumbent, patch, snap, triggers, menus, costs, ledger=None, tools=None, incumbent_key=None, done=(),
             allowed=None, offers=None, game_judged=(), stop=None):
    """(candidate, results, report): the patch applied op by op. `stop` (optional) says the answer went stale while the
    planning tools ran (update.Updater._expired): no further lint run is started (each is ~a minute of wall time while
    the game runs on; CAMP39 c5cd11ea 1618/1823: 7 of 8 model answers that needed lint were stale when they landed). results as patch.apply_each (each refused op with
    its reason); report {"ok": any op went in, "partial", "steps", "advice"}: advice lists what the anchored gate
    still finds (a low queue, a short family) for the repair round; it refuses no op."""
    steps = []
    report_expired = False
    t0 = time.time()

    def check(before, after, sub):
        return not_offered(before, sub, offers) + invariants(before, after, sub, snap, ledger)

    candidate, results = pt.apply_each(incumbent, patch, done, allowed=allowed, check=check)
    steps.append({"gate": "shape+invariants", "ok": all(r["ok"] for r in results),
                  "detail": [r["why"] for r in results if not r["ok"]][:8], "seconds": round(time.time() - t0, 2)})
    norm = pt.normalize(patch)
    if tools is not None and any(r["ok"] for r in results):
        try:
            tools.counts(incumbent, incumbent_key)
        except Exception as exc:  # noqa: BLE001 - stream 2: 5 updates died whole on a lint timeout
            steps.append({"gate": "validate+lint", "ok": True, "seconds": 0, "detail": [
                "the planning tools failed (%s): the ops went in on shape and invariants only" % type(exc).__name__]})
            tools = None
    if tools is not None and any(r["ok"] for r in results):
        before = tools.counts(incumbent, incumbent_key)
        runs = [0]
        run_s = []      # wall seconds of each planning-tool judgement: the journal shows where a gate's time went
        facts = []

        def judge(plan, sub):
            if runs[0] and stop is not None and stop():
                raise _Expired()
            runs[0] += 1
            t_run = time.time()
            exempt = (START_POOL_RULES if _adds_lines_from_now(sub, snap) else ()) + tuple(game_judged)
            after, war_lines = fought(before, tools.counts(plan), snap)
            facts[:] = war_lines
            run_s.append(round(time.time() - t_run, 2))
            return _worse(before, after, exempt), after

        def rebuild(keep):
            sub = dict(norm, ops=[op for i, op in enumerate(norm["ops"]) if i in keep])
            plan, rows = pt.apply_each(incumbent, sub, done, allowed=allowed, check=check)
            index = sorted(keep)
            for r in rows:   # rows of the sub-patch, back to the patch's own op numbers
                r["i"] = index[r["i"]] if r["i"] is not None else None
            return plan, rows, sub

        t1 = time.time()
        keep = {r["i"] for r in results if r["ok"]}
        worse, after = judge(candidate, pt.accepted(norm, results))
        refused = {}
        expired = False
        if worse:
            try:
                new = _judged(new_errors(before, after), game_judged) or worse
                keys = {pt._root(norm["ops"][i]["key"]) for i in keep}
                blamed = {}
                for line in new:
                    for root in _error_roots(line, keys) & keys:
                        blamed.setdefault(root, []).append(line)
                suspects = {i for i in keep if pt._root(norm["ops"][i]["key"]) in blamed}
                if suspects and suspects != keep:
                    trial_keep = keep - suspects
                    plan, rows, sub = rebuild(trial_keep)
                    w2, _ = judge(plan, sub)
                    if not w2:
                        for i in suspects:
                            refused[i] = blamed[pt._root(norm["ops"][i]["key"])]
                        keep = trial_keep
                        worse = []
                if worse:
                    # by groups of ops on one top-level key, in order, each kept when the plan with it stays no worse
                    groups = []
                    for i in sorted(keep):
                        root = pt._root(norm["ops"][i]["key"])
                        if groups and groups[-1][0] == root:
                            groups[-1][1].append(i)
                        else:
                            groups.append((root, [i]))
                    kept = set()
                    for root, idx in groups:
                        if runs[0] >= MAX_TOOL_RUNS + 1:
                            for i in idx:
                                refused[i] = ["not checked: the planning tools' budget for this update is spent "
                                              "(%d runs); send it again" % MAX_TOOL_RUNS]
                            continue
                        plan, rows, sub = rebuild(kept | set(idx))
                        w3, a3 = judge(plan, sub)
                        if w3:
                            lines = _judged(new_errors(before, a3), game_judged) or w3
                            for i in idx:
                                refused[i] = lines[:4]
                        else:
                            kept |= set(idx)
                    keep = kept
            except _Expired:
                expired = True
                for i in sorted(keep):
                    refused.setdefault(i, ["not checked: the answer went stale while the planning tools ran; asked again on a fresh packet"])
        if refused:
            candidate, rows, _ = rebuild(keep)
            by_i = {r["i"]: r for r in results}
            for i, lines in refused.items():
                by_i[i].update(ok=False, why="ops[%d]: the planning tools find new errors with it: %s"
                               % (i, " | ".join(lines[:4])))
            for r in rows:   # an op that leant on a refused one
                if not r["ok"] and r["i"] not in refused:
                    by_i[r["i"]].update(ok=False, why=r["why"])
        if expired:
            report_expired = True
        steps.append({"gate": "validate+lint", "ok": not refused, "runs": runs[0], "run_seconds": run_s, **({"expired": True} if expired else {}),
                      "detail": sorted({ln for v in refused.values() for ln in v})[:8],
                      "seconds": round(time.time() - t1, 2)})
        if facts:
            steps[-1]["wars_fought_now"] = facts[:8]
    advice = anchored(candidate, snap, triggers, menus, costs) if any(r["ok"] for r in results) else []
    steps.append({"gate": "anchored", "ok": not advice, "detail": advice[:8], "seconds": 0, "advisory": True})
    return candidate, results, {"ok": any(r["ok"] for r in results), "partial": tools is None, "steps": steps,
                                "advice": advice, "expired": report_expired}


def not_offered(plan, sub, offers):
    """When the game's offers were read for this update, a new focus key or production line must be one the game
    offers now (stream 2: patches kept naming focuses of a tree branch the new government had closed)."""
    if not offers:
        return []
    from .offers import family
    errs = []
    for op in sub.get("ops") or []:
        root = pt._root(str(op.get("key") or ""))
        items = op.get("items") if isinstance(op.get("items"), list) else []
        if root in ("focus_path", "focus_fallback") and offers.get("focus") is not None:
            ok = set(offers.get("focus") or []) | set(offers.get("focus_unknown") or []) | \
                {k for k in plan.get(root) or [] if isinstance(k, str)}
            bad = [k for k in items if isinstance(k, str) and k not in ok]
            if bad:
                errs.append("%s not offered by the game now (offers.focus: %s)" % (
                    ", ".join(bad[:5]), ", ".join((offers.get("focus") or [])[:12]) or "none"))
        if root == "production" and offers.get("production") is not None:
            item = op.get("item") if isinstance(op.get("item"), dict) else {}
            eq = item.get("equipment")
            fams = {family(e) for e in offers["production"]}
            if isinstance(eq, str) and eq not in offers["production"] and family(eq) not in fams:
                errs.append("%s: no producible design of it (offers.production: %s)" % (
                    eq, ", ".join(offers["production"][:12])))
    return errs
