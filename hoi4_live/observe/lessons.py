"""Lessons: what a run learned from its own mistakes, kept as data beside the learned skills.

A lesson is one JSON file in `<learned store>/lessons/<id>.json` (the store of hoi4_skill_save:
`HOI4_LIVE_LEARNED`, else `learned/` beside the runs folder). It says, in general terms:

  situation   when it applies: an issue code, or a tool and its refusal cause, and when (war/peace)
  statement   what is true, in one sentence
  tried       what was done, and the outcome (worked, failed, rule)
  evidence    the lines that support it (run, date, numbers)
  scope       run:<name>, plan:<name>, country:<TAG> or any
  learned_on  game version and mod set (a patch retires it: it is not applied on another version
              until confirmed there)
  confidence  0..1, up with each confirmation, down with each contradiction
  executor    optional: how the executor treats a refusal that matches (transient: retry soon and
              never give up; permanent: do not resend unchanged and tell the player the advice; wait:
              rest the given game days)
  plan_lint   optional: a plan path and a value that the lesson warns against

Lessons never override a safety rule or the FAIR rules: they change only how soon an order is
retried, what a packet shows and what a lint warns about.
"""
from __future__ import annotations

import hashlib
import json
import os
import re
import time

MIN_EXECUTOR_CONFIDENCE = 0.5
TREATS = ("transient", "permanent", "wait")
# the detector events the lesson writer is offered (monitor.py): a close for a good cause, a close
# because the subject was lost, a recurrence, a passed deadline, a repeated refusal
LESSON_EVENTS = ("resolved", "failed", "recurred", "overdue", "repeated")


# a run's own repeat lessons (repeat_lesson) live in the run folder, never in the learned store: they restate the
# detector's finding for one order of one run (native plan_issues.rs RUN_LESSONS reads them beside the store's)
RUN_LESSONS = "run-learned"


def situation_code(situation):
    """The issue class a lesson is about (the class whose measured effect admits it, planner/lookback.py)."""
    return stored_code(situation).split(":", 1)[0]


def stored_code(situation):
    """The situation code a lesson is stored with: the issue key it is about (its subject kept).

    An echo row's code (`issue:<class>`) names the class it echoes; a lesson about a refused tool call (tool and
    cause, no code) is about the issue that refusal raises: a wrong call is `invalid_arguments`, a GUI or read-back
    fault `tool_failing`, any other typed refusal `refusal_retried_unchanged`."""
    s = situation or {}
    code = str(s.get("code") or "").strip()
    while code.startswith("issue:"):
        code = code[len("issue:"):]
    if code == "issue":
        code = ""
    if not code and s.get("tool"):
        from .issue_rules import error_kind
        cause = str(s.get("cause") or "")
        kind = error_kind(cause) if cause else "precondition"
        code = ("invalid_arguments" if kind == "tool_use" or cause == "invalid_arguments"
                else "tool_failing" if kind == "technical" else "refusal_retried_unchanged")
    return code


def store_dir(run_dir):
    """The learned store (the same rule as the server's skills store)."""
    env = os.environ.get("HOI4_LIVE_LEARNED")
    if env:
        return env
    parent = os.path.dirname(os.path.abspath(run_dir))
    if os.path.basename(parent) == "runs":
        return os.path.join(os.path.dirname(parent), "learned")
    return os.path.join(parent, "learned")


def slug(text):
    s = re.sub(r"[^a-z0-9]+", "_", str(text).lower()).strip("_")
    return s[:64] or "lesson"


def _confirm(c):
    return round(1 - (1 - c) * 0.7, 3)


def _contradict(c):
    return round(c * 0.6, 3)


class LessonStore:
    def __init__(self, store, game_version="", mod_set=""):
        self.root = store
        self.dir = os.path.join(store, "lessons")
        self.game_version = game_version
        self.mod_set = mod_set
        self._cache = None
        self._marks = None

    # --- files ---------------------------------------------------------------------------------

    def path(self, lid):
        return os.path.join(self.dir, f"{lid}.json")

    def all(self):
        if self._cache is not None:
            return self._cache
        out = []
        try:
            names = sorted(os.listdir(self.dir))
        except OSError:
            names = []
        for n in names:
            if not n.endswith(".json"):
                continue
            try:
                with open(os.path.join(self.dir, n), encoding="utf-8") as f:
                    v = json.load(f)
            except (OSError, ValueError):
                continue
            if isinstance(v, dict) and v.get("id"):
                out.append(v)
        self._cache = out
        return out

    def marked_unverified(self):
        """Lesson ids a quarantine sidecar (STORE/unverified-*.json, observe.quarantine) marks unverified."""
        out = set()
        try:
            names = sorted(n for n in os.listdir(self.root) if n.startswith("unverified") and n.endswith(".json"))
        except OSError:
            return out
        for n in names:
            try:
                with open(os.path.join(self.root, n), encoding="utf-8") as f:
                    out.update((json.load(f) or {}).get("lessons") or {})
            except (OSError, ValueError, AttributeError):
                continue
        return out

    def unverified(self, lesson):
        """Marked unverified and not yet confirmed by a replayable run (replay_confirmed)."""
        if self._marks is None:
            self._marks = self.marked_unverified()
        return lesson.get("id") in self._marks and not lesson.get("replay_confirmed")

    def served(self, lesson):
        """The lesson as a reader gets it: an unverified one is a labelled hypothesis (a copy; the
        file is never edited), never "worked" knowledge."""
        if not self.unverified(lesson):
            return lesson
        out = dict(lesson, hypothesis=True)
        out["statement"] = ("HYPOTHESIS (unverified: no replayable run confirms it): "
                            + str(lesson.get("statement") or ""))
        return out

    def save(self, lesson):
        os.makedirs(self.dir, exist_ok=True)
        lesson["updated_unix"] = int(time.time())
        tmp = self.path(lesson["id"]) + ".tmp"
        with open(tmp, "w", encoding="utf-8") as f:
            f.write(json.dumps(lesson, ensure_ascii=False, indent=2) + "\n")
        os.replace(tmp, self.path(lesson["id"]))
        self._cache = None
        return lesson

    def get(self, lid):
        return next((x for x in self.all() if x["id"] == lid), None)

    # --- matching ----------------------------------------------------------------------------------

    def usable(self, lesson, country=None, plan=None, run=None):
        if lesson.get("status", "active") != "active":
            return False
        scope = str(lesson.get("scope") or "any")
        kind, _, val = scope.partition(":")
        if kind == "country" and country and val != country:
            return False
        if kind == "plan" and plan and val != plan:
            return False
        if kind == "run" and run and val != run:
            return False
        lo = lesson.get("learned_on") or {}
        if self.game_version and lo.get("game_version") and lo["game_version"] != self.game_version \
                and not lesson.get("version_independent"):
            return False
        if self.mod_set and lo.get("mod_set") and lo["mod_set"] != self.mod_set \
                and not lesson.get("version_independent"):
            return False
        return True

    def match(self, code=None, tool=None, cause=None, at_war=None, country=None, plan=None, run=None,
              limit=5):
        rows = []
        for le in self.all():
            if not self.usable(le, country, plan, run):
                continue
            s = le.get("situation") or {}
            score = 0
            if code and s.get("code"):
                if s["code"] != code and not code.startswith(s["code"] + ":"):
                    continue
                score += 2
            if cause and s.get("cause"):
                if not str(cause).startswith(s["cause"]):
                    continue
                score += 2
            if tool and s.get("tool"):
                if s["tool"] not in ("*", tool):
                    continue
                score += 1
            if not score:
                continue
            when = s.get("when") or "any"
            if at_war is not None and when != "any" and (when == "war") != bool(at_war):
                continue
            rows.append((score, le.get("confidence", 0), le))
        rows.sort(key=lambda r: (-r[0], -r[1], bool(self.unverified(r[2]))))
        return [self.served(r[2]) for r in rows[:limit]]

    def executor_advice(self, tool, cause, threshold=MIN_EXECUTOR_CONFIDENCE):
        """What the executor does with a refusal (tool, cause): the Python mirror of the server's
        lookup (native plan_issues.rs), for tests and for the packet."""
        for le in self.match(tool=tool, cause=cause, limit=10):
            ex = le.get("executor") or {}
            if le.get("hypothesis"):
                continue   # the executor acts on verified knowledge only
            if ex.get("treat_as") in TREATS and le.get("confidence", 0) >= threshold:
                return le
        return None

    # --- learning ----------------------------------------------------------------------------------

    def learn(self, situation, statement, outcome, evidence, scope, tried=None, executor=None, source="detector",
              confidence=0.4, bed=None, replayable=False):
        """Write a lesson, or confirm the one with the same situation and statement; a lesson whose
        situation matches with the opposite outcome is contradicted. `bed`: the test bed the run was
        ({"name", "preconditions"} as the bed harness states them), kept on the lesson so that a
        lesson learned under a bed's preconditions is read with them."""
        sig = ""
        if situation.get("args") is not None:
            sig = "_" + hashlib.sha1(json.dumps(situation["args"], sort_keys=True).encode()).hexdigest()[:8]
        lid = slug(f"{situation.get('code') or ''}_{situation.get('tool') or ''}_{situation.get('cause') or ''}_"
                   f"{outcome}") + sig
        # the id stays the one of the situation as asked; the stored code is the class (situation_code)
        asked = situation
        situation = dict(situation, code=stored_code(situation) or None)
        if situation["code"] is None:
            situation.pop("code")
        same = self.get(lid)
        run = str(evidence).split(" ", 1)[0]
        opposite = "failed" if outcome == "worked" else "worked" if outcome == "failed" else None
        if opposite:
            oid = slug(f"{asked.get('code') or ''}_{asked.get('tool') or ''}_"
                       f"{asked.get('cause') or ''}_{opposite}")
            other = self.get(oid)
            if other and not any(str(e).startswith(f"contradicted: {run} ") for e in other.get("evidence") or []):
                other["contradictions"] = other.get("contradictions", 0) + 1
                other["confidence"] = _contradict(other.get("confidence", 0.4))
                other.setdefault("evidence", []).append(f"contradicted: {evidence}"[:300])
                if other["confidence"] < 0.15:
                    other["status"], other["status_reason"] = "retired", "contradicted by later runs"
                self.save(other)
        bed_row = {"run": run, "preconditions": (bed or {}).get("preconditions")} if bed else None
        if same and replayable and self.unverified(same):
            # a run with recorded snapshots (replayable) confirms a lesson the quarantine marked
            same.setdefault("replay_confirmed", []).append(run)
            self._marks = None
            if any(str(e).split(" ", 1)[0] == run for e in same.get("evidence") or []):
                return self.save(same)
        if same and any(str(e).split(" ", 1)[0] == run for e in same.get("evidence") or []):
            return same  # one run confirms a lesson once: a flickering issue is not more evidence
        if same:
            if bed_row and bed_row not in (same.get("beds") or []):
                same.setdefault("beds", []).append(bed_row)
            same["confirmations"] = same.get("confirmations", 0) + 1
            same["confidence"] = _confirm(same.get("confidence", confidence))
            ev = same.setdefault("evidence", [])
            if evidence not in ev:
                ev.append(str(evidence)[:300])
                del ev[:-12]
            if tried:
                same["tried"] = tried
            return self.save(same)
        lesson = {
            "id": lid, "statement": statement, "situation": situation, "tried": tried or "",
            "outcome": outcome, "evidence": [str(evidence)[:300]], "scope": scope,
            "learned_on": {"game_version": self.game_version, "mod_set": self.mod_set},
            "confidence": confidence, "confirmations": 0, "contradictions": 0, "status": "active",
            "source": source,
        }
        if executor:
            lesson["executor"] = executor
        if bed_row:
            lesson["beds"] = [bed_row]
        return self.save(lesson)

    def seed(self, seed_path, overwrite=False):
        """Install the seeded lessons (a JSON list) that the store does not have yet."""
        with open(seed_path, encoding="utf-8") as f:
            rows = json.load(f)
        n = 0
        for le in rows:
            have = self.get(le["id"]) if not overwrite else None
            if have:
                # a seeded lesson the store has: only its situation code is filled in (never its counts)
                sit = have.get("situation") or {}
                code = (le.get("situation") or {}).get("code") or stored_code(sit)
                if code and sit.get("code") != code:
                    have["situation"] = dict(sit, code=code)
                    self.save(have)
                continue
            le = dict(le)
            le.setdefault("learned_on", {"game_version": self.game_version, "mod_set": self.mod_set})
            le.setdefault("confirmations", 0)
            le.setdefault("contradictions", 0)
            le.setdefault("status", "active")
            le.setdefault("source", "seed")
            self.save(le)
            n += 1
        return n

    # --- the plan lint -----------------------------------------------------------------------------

    def lint_plan(self, plan, country=None, plan_name=None):
        """Warnings for plan rows a lesson of scope plan/country/any warns against."""
        out = []
        for le in self.all():
            pl = le.get("plan_lint")
            if not pl or not self.usable(le, country, plan_name):
                continue
            if str(le.get("scope", "any")).startswith("run:"):
                continue
            for where, value in walk(plan, pl.get("path", "")):
                if _matches(value, pl):
                    out.append({"lesson": le["id"], "where": where, "confidence": le.get("confidence"),
                                "text": pl.get("text") or le.get("statement")})
        return out


def walk(obj, path):
    """(dotted location, value) for a path with `[*]` wildcards ("operations[*].assault_guard")."""
    parts = [p for p in re.split(r"\.", path) if p]
    found = [("", obj)]
    for p in parts:
        nxt = []
        m = re.fullmatch(r"([^\[]*)(\[\*\])?", p)
        name, star = m.group(1), m.group(2)
        for where, v in found:
            if name:
                if not isinstance(v, dict) or name not in v:
                    continue
                v, where = v[name], f"{where}.{name}" if where else name
            if star:
                items = v.items() if isinstance(v, dict) else enumerate(v) if isinstance(v, list) else []
                for k, x in items:
                    nxt.append((f"{where}[{k}]", x))
            else:
                nxt.append((where, v))
        found = nxt
    return found


def _matches(value, pl):
    if "equals" in pl:
        return value == pl["equals"]
    if "longer_than" in pl:
        return isinstance(value, list) and len(value) > pl["longer_than"]
    if "shorter_than" in pl:
        return isinstance(value, list) and len(value) < pl["shorter_than"]
    if "contains" in pl:
        return isinstance(value, (list, str)) and pl["contains"] in value
    return value is not None


def lessons_from_issue(store, issue, event, run_name, plan_name=None, country=None, bed=None, replayable=False,
                       run_store=None):
    """The detector's lesson writer.

    - A state issue (idling, gameplay) that went past its deadline and then closed `resolved` for a
      fix cause (closure.FIX_CAUSES: defended, retaken, used, answered ...) after an order naming
      its subject passed: what was done worked (scope run; confirmed by later runs it rises). A
      close for a good cause nobody fixed (the threat moved away, the enemy was beaten) and an
      `ended_unknown` close teach nothing.
    - A state issue closed `failed` (its subject was lost): what was tried did not save it; the
      failure contradicts a "worked" lesson of the same situation.
    - A state issue back a second time after it was cleared: the remedy tried does not hold.
    - An order refused with a typed cause (not a GUI or read-back failure) that later passed
      unchanged: that cause is transient for that tool (executor: retry soon, never give up).
    - An order refused four or more times with the same typed cause and never passed: it does not
      pass unchanged (executor: do not resend it unchanged; tell the player).
    Generic tool-use and duplicate issues write no lesson: the seeded ones cover the known forms.
    """
    from .closure import FIX_CAUSES, fix_matches
    from .issue_rules import error_kind
    code = issue.get("code") or ""
    tried = "; ".join(issue.get("tried") or [])[:300]
    if event == "repeated":
        # a restatement of the detector's finding for one order of this run: the run's own store only
        # (coordinator 9, 10 Dec: 799 of them filled the learned store as lessons that teach nothing)
        return repeat_lesson(run_store, issue, run_name) if run_store is not None else None
    if issue["class"] in ("idling", "gameplay") and not code.startswith(("frame_", "game_alert")) \
            and issue.get("origin") != "log":
        if event == "resolved" and issue.get("cause") in FIX_CAUSES and issue.get("acts") and \
                fix_matches(issue) and (issue.get("overdue") or issue.get("recurrences")):
            ev = (f"{run_name} {issue.get('first_seen')}..{issue.get('resolved_at')}: {issue['text'][:160]}; "
                  f"{issue.get('cause')} after {issue['acts']} order(s) naming it, lane {issue.get('lane')}")
            return store.learn({"code": code, "when": "any"},
                               f"{code}: {issue.get('cause')} after the {issue.get('lane')} lane's orders on "
                               f"it (see tried)", "worked", ev, f"run:{run_name}", tried=tried, bed=bed,
                               replayable=replayable)
        if event == "failed":
            ev = (f"{run_name} {issue.get('first_seen')}..{issue.get('resolved_at')}: {issue['text'][:160]}; "
                  f"subject {issue.get('subject')} {issue.get('cause')} after {issue.get('acts') or 0} order(s) "
                  f"naming it")
            return store.learn({"code": code, "when": "any"},
                               f"{code}: the subject was {issue.get('cause')} with this response "
                               f"({tried[:120] or 'no order named it'}): do not prefer it again",
                               "failed", ev, f"run:{run_name}", tried=tried or "no order named the subject",
                               bed=bed)
        if event == "recurred" and issue.get("recurrences", 0) >= 2:
            ev = f"{run_name} {issue.get('last_seen')}: {code} back {issue['recurrences']} times: {issue['text'][:160]}"
            return store.learn({"code": code, "when": "any"},
                               f"{code} keeps coming back after it is cleared: the remedy tried does not hold "
                               f"({tried[:120] or 'nothing logged'})", "failed", ev, f"run:{run_name}", tried=tried,
                               bed=bed)
        return None
    if code != "refusal_retried_unchanged":
        return None
    cause = (issue.get("numbers") or {}).get("code")
    tool = issue.get("tool")
    if not cause or not tool or cause == "not_applied" or error_kind(cause) == "technical":
        return None
    if event == "resolved" and issue.get("passed_after"):
        ev = f"{run_name} {issue.get('resolved_at')}: {tool} passed after {issue['passed_after']} refusals ({cause})"
        return store.learn({"tool": tool, "cause": cause},
                           f"{tool} refused with {cause} passes later unchanged: the cause is transient",
                           "worked", ev, "any", confidence=0.5,
                           executor={"treat_as": "transient",
                                     "advice": f"retry {tool} soon after {cause}; do not give it up"})
    if event == "overdue" and (issue.get("numbers") or {}).get("times", 0) >= 4:
        times = issue["numbers"]["times"]
        ev = f"{run_name} {issue.get('last_seen')}: {tool} refused {times} times with {cause}, never passed"
        return store.learn({"tool": tool, "cause": cause},
                           f"{tool} refused with {cause} does not pass when sent again unchanged",
                           "failed", ev, "any", confidence=0.5,
                           executor={"treat_as": "permanent",
                                     "advice": f"change the order: {tool} with {cause} does not pass unchanged"})
    return None


def refusal_cause(issue, event):
    """Why a close (resolved / failed / ended_unknown) of an issue teaches no lesson, or None when
    lessons_from_issue's gates admit it: the mirror of those gates, for the post-mortem."""
    from .closure import CAUSE_ORDERS, FIX_CAUSES, fix_matches
    code = issue.get("code") or ""
    if issue.get("hand"):
        return "hand calls in a run without a player model: nobody's play to learn from"
    if issue.get("class") not in ("idling", "gameplay") or code.startswith(("frame_", "game_alert")) \
            or issue.get("origin") == "log":
        return f"class {issue.get('class')} ({code.split(':')[0]}) writes no state lesson"
    if event == "failed":
        return None
    if event == "ended_unknown":
        return f"ended_unknown ({issue.get('cause')}): the subject's end was not read"
    if event != "resolved":
        return f"{event} is not a close"
    if issue.get("cause") not in FIX_CAUSES:
        return f"closed {issue.get('cause')}: nobody's fix"
    if not issue.get("acts"):
        return "no order named it"
    if not fix_matches(issue):
        need = CAUSE_ORDERS.get(issue.get("cause")) or ("an order of its lane",)
        return (f"the verified orders ({', '.join(issue.get('fix_kinds') or []) or 'none'}) are not a fix for "
                f"{issue.get('cause')} (needs {', '.join(need)})")
    if not (issue.get("overdue") or issue.get("recurrences")):
        return "cleared within its deadline: ordinary work, not a lesson"
    return None


# tools whose orders are war orders: a technical refusal of one rests days, not weeks
WAR_TOOL_PREFIXES = ("hoi4_army_", "hoi4_air_", "hoi4_fleet_", "hoi4_naval_")


def repeat_lesson(store, issue, run_name):
    """The same order refused twice for the same reason (refusal_retried_unchanged, a read-back
    without the change, a tool failing in a row, a wrong call): a lesson of this run with the
    order's signature, what was tried, the refusal and what to do instead, which the executor
    consults before the next try (native plan_issues.rs: run-scope lessons of the current run,
    matched on tool, cause and the order's arguments)."""
    from .issue_rules import error_kind
    tool = issue.get("tool")
    if not tool:
        return None
    nums = issue.get("numbers") or {}
    code = issue.get("code") or ""
    cause = nums.get("code") or ("" if code == "readback_no_change" else code)
    key = issue.get("key") or ""
    args = None
    brace = key.find("{")
    if brace >= 0:
        try:
            args = json.loads(key[brace:])
            args = {k: v for k, v in args.items() if k not in ("kind", "lease", "request_id")}
        except ValueError:
            args = None
    kind = "technical" if code == "readback_no_change" else ("tool_use" if code == "invalid_arguments"
                                                             else error_kind(cause))
    war = tool.startswith(WAR_TOOL_PREFIXES)
    if kind == "noop":
        treat = {"treat_as": "permanent", "advice": f"{tool} asks for what already holds: do not send it again"}
    elif kind == "tool_use":
        treat = {"treat_as": "permanent",
                 "advice": f"the call is wrong ({cause}): change its arguments or use the tool the refusal names"}
    elif kind == "precondition":
        treat = {"treat_as": "wait", "days": 7,
                 "advice": f"stop until the cause changes ({cause}); the lane says what it waits for"}
    else:
        treat = {"treat_as": "wait", "days": 2 if war else 14,
                 "advice": (f"the order does not take or cannot be read back ({cause or 'no change read'}): stop "
                            f"until the tool or the read that verifies it is fixed (live); do not resend unchanged")}
    n = nums.get("times") or nums.get("in_row") or 2
    ev = f"{run_name} {issue.get('last_seen')}: {tool} refused {n} times with {cause or code}"
    if args is None and treat["treat_as"] == "wait":
        # a GUI or precondition failure of the whole tool (not of one order) is evidence for review,
        # never a rest on every order of the tool: one stuck order must not hold the others
        return store.learn({"tool": tool, "cause": cause, "code": code},
                           f"{tool} failed {n} times in a row with {cause or code}", "failed", ev,
                           f"run:{run_name}", tried="; ".join(issue.get("tried") or [])[:300],
                           source="detector-repeat", confidence=0.4)
    return store.learn({"tool": tool, "cause": cause, "args": args, "code": code},
                       f"{tool} {json.dumps(args, ensure_ascii=False)[:120] if args else ''} refused {n} times with "
                       f"{cause or code}: {treat['advice']}", "failed", ev, f"run:{run_name}",
                       tried="; ".join(issue.get("tried") or [])[:300] or key[:200], executor=treat,
                       source="detector-repeat", confidence=0.5)
