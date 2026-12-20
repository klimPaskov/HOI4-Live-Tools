"""Continuous planning: the next stage of the plan, written while the game runs (docs/dev/ROLLING_PLAN.md section 8).

The executor (native/src/plan_stage.rs) judges the plan's goals[] rows; when the stage is finished (every judgeable
goal holds, the plan goal is reached, no goal is open) or the player asked (hoi4_plan request_revision), it writes
RUN/stage/request-<n>.json with the reason, the goal rows, the plan's sha256, the end goal and three reads. This
writer answers it:

    python -m hoi4_live.planner.stage RUN [--watch] [--provider P] [--timeout S]

  1. packet   RUN/stage/work-<n>/prompt.md: the end goal and the mode's rule, the run spec, the goal rows, the
              plan's strategy summary (goals, war, phases, operations, invasions, horizons, the stages so far) and
              the state reads, compacted. Nothing country specific: targets come from the reads.
  2. propose  the strategist role (scripts/strategist/run.py --role strategist --revision full: the configured
              provider's planning model, e.g. Sonnet at xhigh on the logged-in claude CLI; no API key) writes
              patch.json (the rolling planner's patch format, escalated) and brief.md.
  3. gates    shape (only stage keys, never a run setting), the patch applies, the rolling planner's invariants
              (no id lost, nothing done listed again), the stage checks (a new goal row with id, aim, a done
              predicate and a by date after today; no goal against the own country; tags the reads know) and,
              when the planning tools are present, validate_plan --strict and the lint ratchet (no rule worse
              than the plan in force). A failing proposal is sent back once with the errors; then refused.
  4. hand-in  RUN/plan.stage.json {seq, base_sha256, summary, keys, brief_changed}; the executor applies it at
              its next tick (or writes stale-<n>: the patch is applied again on the new plan, no model call).
              Refusal: RUN/stage/refused-<n>.json {why}. Applied: the brief section is appended to plan.brief.md.

Journal: RUN/stage/journal.jsonl. The game never waits on any of this.
"""

import argparse
import hashlib
import json
import os
import re
import sys
import time

from . import gates as gt
from . import patch as pt
from .update import ModelProposer, read_json, write_json

POLL_SECONDS = 5
MODEL_TIMEOUT = 300
STALE_TRIES = 3
READ_CHARS = 5000
# The whole prompt: the J2c request-1 prompt was 41 KB and the strategist read for 12 wall minutes (91 turns)
# against a 5-minute bound; a stage packet stays under this.
PACKET_CHARS = 24000
ROW_CHARS = 4000
# What a stage may change: the strategy and the means behind it. The run's own switches never.
STAGE_KEYS = {
    "goals", "goal", "war", "phases", "checkpoints", "contingencies", "horizons", "operations", "invasions",
    "formations", "army_layout", "army_group", "armies", "sea_transfer", "volunteers", "airborne", "air", "air_plan",
    "navy", "diplomacy", "peace", "faction", "vp_targets", "hold_targets", "occupation", "production",
    "production_priority", "production_floors", "stockpile_targets", "training", "training_rules", "templates",
    "designs", "construction", "construction_plan", "research_path", "research_priority", "focus_path",
    "focus_fallback", "decisions", "decision_rules", "politics", "politics_auto", "force_design", "logistics",
    "doctrines", "intelligence", "trade",
}
RUN_SETTINGS = {"active", "continuous", "stop_on_failure", "_meta", "speed"}
TAG_ATOMS = ("capitulated", "at_war_with", "at_war", "not_at_war", "exists", "not_exists", "wargoal_against",
             "vp_share", "surrender_progress")
TAG_RE = re.compile(r"\b(%s):([A-Z][A-Z0-9]{2})\b" % "|".join(TAG_ATOMS))
DATE_RE = re.compile(r"^(\d{3,4})\.(\d{1,2})\.(\d{1,2})")

RULES = {
    "fair": ("FAIR: history frames diplomacy and chronology while the historical objectives last (the open goal "
             "rows whose source is not 'stage'); military and economy are min-maxed; multiplayer rules hold (no "
             "exploits, no AI-baiting). Once no historical objective is open you choose freely: the strongest "
             "legitimate next war toward the end goal."),
    "meta": "META: every meta and exploit a human can do through the UI is allowed; no cheating.",
}
END_GOALS = {
    "world_conquest": ("world conquest: every country that is not the player's, its subject or its faction member "
                       "capitulated or annexed, one stage at a time"),
}


def sha256(data):
    return hashlib.sha256(data).hexdigest()


def journal(run, entry):
    entry = dict(entry, t=round(time.time(), 1))
    os.makedirs(os.path.join(run, "stage"), exist_ok=True)
    with open(os.path.join(run, "stage", "journal.jsonl"), "a", encoding="utf-8") as f:
        f.write(json.dumps(entry) + "\n")


def date_key(text):
    m = DATE_RE.match(str(text or "").strip())
    return (int(m.group(1)), int(m.group(2)), int(m.group(3))) if m else None


def _find(obj, keys):
    """The first value of any of `keys` anywhere in a read (depth first)."""
    if isinstance(obj, dict):
        for k in keys:
            if isinstance(obj.get(k), (str, int, float)):
                return obj[k]
        for v in obj.values():
            hit = _find(v, keys)
            if hit is not None:
                return hit
    elif isinstance(obj, list):
        for v in obj:
            hit = _find(v, keys)
            if hit is not None:
                return hit
    return None


def _tags(obj, out=None):
    """Every value of a `tag` key in a read: the countries the game knows now."""
    out = set() if out is None else out
    if isinstance(obj, dict):
        for k, v in obj.items():
            if k == "tag" and isinstance(v, str) and re.fullmatch(r"[A-Z][A-Z0-9]{2}", v):
                out.add(v)
            else:
                _tags(v, out)
    elif isinstance(obj, list):
        for v in obj:
            _tags(v, out)
    return out


def _war_tags(wars):
    """The tags hoi4_wars lists as plain strings (wars.enemies, wars.capitulated, hostile_tags, ...)."""
    out = set()
    stack = [wars]
    while stack:
        node = stack.pop()
        if isinstance(node, dict):
            stack.extend(node.values())
        elif isinstance(node, list):
            for v in node:
                if isinstance(v, str) and re.fullmatch(r"[A-Z][A-Z0-9]{2}", v):
                    out.add(v)
                else:
                    stack.append(v)
    return out


def facts_of(request):
    """Today's date, the player's tag and the countries the reads name."""
    reads = request.get("state") or {}
    overview = reads.get("hoi4_overview") or {}
    date = overview.get("date")
    if isinstance(date, dict):
        date = date.get("text") or ("%s.%s.%s" % (date["year"], date["month"], date["day"])
                                    if all(k in date for k in ("year", "month", "day")) else None)
    if date is None:
        date = _find(overview, ("game_date",))
    player = overview.get("player") if isinstance(overview.get("player"), str) else _find(overview, ("tag",))
    known = _tags(reads.get("hoi4_diplomacy_countries")) | _war_tags(reads.get("hoi4_wars"))
    return {"date": str(date) if date is not None else None,
            "player": player if isinstance(player, str) else None, "known": known}


def _compact(value, chars):
    text = json.dumps(value, separators=(",", ":"), sort_keys=True)
    return text if len(text) <= chars else text[:chars] + " ...(cut)"


def _rows(plan, key):
    out = []
    for row in plan.get(key) or []:
        if isinstance(row, dict):
            out.append({k: v for k, v in row.items() if k in ("id", "aim", "done", "by", "source", "enemies", "war",
                                                                "execute_on", "when", "execute_when", "target_state",
                                                                "success", "enter", "exit")})
    return out


def packet(run, request, plan, run_spec, errors=None, budget_minutes=5):
    """The prompt for the stage writer: at most PACKET_CHARS (the lookback and the reads are cut first)."""
    facts = facts_of(request)
    mode = str((run_spec or {}).get("mode") or (plan.get("_meta") or {}).get("mode") or "fair").lower()
    end_goal = request.get("end_goal") or "world_conquest"
    holds = {g.get("id") for g in request.get("goals") or [] if g.get("holds") == "true"}
    open_history = [r["id"] for r in plan.get("goals") or [] if isinstance(r, dict) and r.get("id")
                    and r.get("source") != "stage" and r["id"] not in holds]
    summary = {
        "goals": _rows(plan, "goals"), "war": {k: (plan.get("war") or {}).get(k) for k in ("enemies", "theatre")},
        "phases": _rows(plan, "phases"), "operations": _rows(plan, "operations"), "invasions": _rows(plan, "invasions"),
        "horizons": [{k: h.get(k) for k in ("id", "from", "until", "intent")} for h in plan.get("horizons") or []
                     if isinstance(h, dict)],
        "stages_so_far": (plan.get("_meta") or {}).get("stages") or [],
    }
    examples = {}
    for key in ("operations", "invasions", "phases"):
        rows = [r for r in plan.get(key) or [] if isinstance(r, dict)]
        if rows:
            examples[key] = _compact(rows[-1], ROW_CHARS)
    reads = {k: _compact(v, READ_CHARS) for k, v in (request.get("state") or {}).items()}
    spec = {k: (run_spec or {}).get(k) for k in ("tag", "goal", "mode", "end_goal", "horizon")}
    lines = [
        "# Next stage of a running HOI4 campaign (request %s)" % request.get("seq"),
        "",
        "The game is running and will not pause. The stage in force is finished: %s." % request.get("reason"),
        "Write the NEXT STAGE as a patch to the plan, toward the standing end goal.",
        "Answer within %s wall minutes (the executor's own rules act meanwhile): everything needed is in this"
        % budget_minutes,
        "packet; read no other file and write the two files at once.",
        "",
        "## End goal and rules",
        "- End goal: %s" % END_GOALS.get(end_goal, end_goal),
        "- Mode: %s" % RULES.get(mode, mode),
        "- Historical objectives still open: %s" % (", ".join(open_history) or "none: you choose freely"),
        "- Today: %s. Player: %s." % (facts["date"] or "see hoi4_overview", facts["player"] or "see hoi4_overview"),
        "",
        "## What to write",
        "Write two files in this folder and nothing else:",
        "1. `patch.json`: {\"summary\": one line, \"reason\": why this stage now, \"escalated\": true, \"ops\": [...]}",
        "   ops: {op: extend|replace_tail|set|add|remove, key, items|item|value|id}. `extend` appends list rows by id;",
        "   `add` appends one row; `set` sets a key or dotted sub-key (war.enemies, never war as a whole). Never",
        "   remove or rename an existing id. Keys allowed: %s." % ", ".join(sorted(STAGE_KEYS)),
        "   The stage must add at least one `goals` row {\"id\", \"aim\", \"done\": predicate, \"by\": \"YYYY.M.D\" after",
        "   today, \"source\": \"stage\", \"why\"}: the predicate says when this stage is finished (atoms such as",
        "   capitulated:TAG, at_war_with:TAG, controls_state:ID, owner:ID==TAG, vp_share:TAG <= 0.3, date, combined",
        "   with {all|any|not}). Then the means: the enemies (war.enemies), operations and landings (follow the row",
        "   format of the examples below exactly, new ids), phases with enter/exit predicates, production and",
        "   training shifts, construction and dates. Compute targets from the state below (who is at war, who is",
        "   left, who borders whom, relative strength); never a goal against the player's own country.",
        "2. `brief.md`: at most 20 lines for the player: the stage, its goals with dates, what the executor now does,",
        "   what the player watches.",
        "",
        "## The plan in force (summary)",
        "```json", _compact(summary, 9000), "```",
        "",
        "## Row format examples from this plan",
    ]
    for key, text in examples.items():
        lines += ["%s:" % key, "```json", text, "```"]
    lines += ["", "## Goal rows judged by the executor", "```json", _compact(request.get("goals"), 6000), "```",
              "", "## Run spec", "```json", _compact(spec, 6000), "```", "", "## State reads (compacted)"]
    for name, text in sorted(reads.items()):
        lines += ["%s:" % name, "```json", text, "```"]
    tail = []
    if errors:
        tail += ["", "## Your previous patch was refused; fix exactly these and write both files again"]
        tail += ["- %s" % e for e in errors]
    # the owner's principles are never cut with the lookback: they come before it (J2c: none reached a packet)
    from .lookback import store_for
    from . import principles as pr
    rules = pr.for_packet(store_for(run), ("strategy", "land", "diplomacy"))
    if rules:
        lines += ["", "## The owner's principles (admitted; follow them)"]
        lines += ["- [%s] %s Why: %s (%s)" % (p["domain"], p["principle"], p["why"], p["id"]) for p in rules]
    # the war as the rolling planner last read it (warfacts.view, RUN/planner/war.json): capitulations, surrender,
    # fronts, idle divisions, operations due; never cut (CAMP39: a stage plan named a beaten enemy)
    try:
        with open(os.path.join(run, "planner", "war.json"), encoding="utf-8") as f:
            war = json.load(f)
        if war:
            lines += ["", "## The war now (read %s; a capitulated enemy is beaten)" % war.get("read"),
                      json.dumps(war, ensure_ascii=False, sort_keys=True)[:READ_CHARS * 2]]
    except (OSError, ValueError):
        pass
    lookback = lookback_lines(run, spec.get("tag") or facts.get("player"), facts)
    head = "\n".join(lines) + "\n"
    end = "\n".join(tail) + "\n" if tail else ""
    room = PACKET_CHARS - len(head) - len(end)
    back = "\n".join(lookback) + "\n" if lookback else ""
    if len(back) > room:
        back = back[:max(room - 12, 0)] + " ...(cut)\n"
    out = head + back + end
    if len(out) > PACKET_CHARS:
        cut = PACKET_CHARS - len(end) - 12
        out = out[:max(cut, 0)] + " ...(cut)\n" + end
    return out


LOOKBACK_CHARS = 6000


def lookback_lines(run, tag, facts):
    """The stage writer's lookback: the war value per war (RUN/war_value.jsonl, the number the judge, the wakes and
    the post-mortem read) and the lookback ledger for the country, rebuilt for this stage (at war: the wars first)."""
    from ..analytics import war_value
    from . import lookback
    out = []
    vals = {}
    for path in (os.path.join(run, war_value.FILE), os.path.join(run, "monitor", war_value.FILE)):
        if os.path.exists(path):
            vals = war_value.latest(path)
            break
    if vals:
        out += ["", "## Are we winning (war value per war, -1 losing .. +1 winning, from player-visible reads)"]
        for war, r in sorted(vals.items()):
            comp = ", ".join("%s %s" % (k, v) for k, v in sorted((r.get("components") or {}).items()))
            out.append("- %s on %s: %s (trend %s; %s)%s" % (
                war, r.get("date"), r.get("value"), r.get("trend"), comp or "no component read",
                "; not read: " + ", ".join(r.get("missing") or []) if r.get("missing") else ""))
    out += series_lines(run)
    try:
        from . import knowledge as kn
        out += kn.lines({"date": (facts or {}).get("date"), "state": {"player": tag, "wars": sorted(vals)},
                         "triggers": [{"kind": "stage", "class": "strategy"}], "menus": {}},
                        {"run_dir": run, "player": tag, "wars": sorted(vals)})
    except Exception as exc:  # the packet goes out without the knowledge part
        print("stage: knowledge not read: %r" % exc, file=sys.stderr)
    if not tag:
        return out
    try:
        led = lookback.write_for_run(run, tag, at_war=bool(vals) or None, enemies=sorted(vals), limit=LOOKBACK_CHARS)
    except (OSError, ValueError, KeyError, TypeError) as exc:
        print("stage: lookback not built: %r" % exc, file=sys.stderr)
        return out
    return out + ["", "## Lookback: earlier runs of %s (measured; plan the failed items differently)" % tag, "",
                  led["text"].split("\n", 1)[1].strip() if "\n" in led["text"] else led["text"]]


def series_lines(run):
    """The own series the strategist needs (factories by kind, military IC per day, divisions; one value per month)
    and where this run is behind its checkpoints and the AI baseline so far, from the run's analytics store
    (RUN/analytics.sqlite or HOI4_ANALYTICS_STORE; else the run's snapshots imported into a temporary store).
    Own country only. Each read is counted in RUN/analytics_reads.jsonl."""
    try:
        from ..analytics import checkpoints
        store = os.environ.get("HOI4_ANALYTICS_STORE") or os.path.join(run, "analytics.sqlite")
        rep, pk = checkpoints.run_report(run, store if os.path.exists(store) else None)
    except Exception as exc:  # the packet goes out without the series
        print("stage: analytics series not read: %r" % exc, file=sys.stderr)
        return []
    checkpoints.note_read(run, "stage", rep)
    out = []
    if pk:
        out += ["", "## Own series (analytics store; the last reading of each month)"] + checkpoints.packet_lines(pk)
    beh = checkpoints.lines(rep, 4)
    if beh:
        out += ["", "## Behind the plan's checkpoints and the AI baseline so far (largest shortfall first)"] + beh
    return out


def stage_checks(incumbent, candidate, facts):
    """Errors that refuse a stage ([] when it may go in)."""
    errors = []
    known = {g.get("id") for g in incumbent.get("goals") or [] if isinstance(g, dict)}
    new = [g for g in candidate.get("goals") or [] if isinstance(g, dict) and g.get("id") not in known]
    judged = [g for g in new if g.get("id") and g.get("done") not in (None, "", True, False)]
    if not judged:
        errors.append("the stage adds no goal row with an id and a done predicate")
    today = date_key(facts.get("date"))
    for g in judged:
        by = date_key(g.get("by"))
        if by is None:
            errors.append("goal %s has no by date (YYYY.M.D)" % g["id"])
        elif today and by <= today:
            errors.append("goal %s: by %s is not after today %s" % (g["id"], g.get("by"), facts["date"]))
    player, live = facts.get("player"), facts.get("known") or set()
    for g in new:
        for _, tag in TAG_RE.findall(json.dumps(g.get("done"))):
            if player and tag == player:
                errors.append("goal %s targets the player's own country %s" % (g.get("id"), tag))
            elif live and tag not in live:
                errors.append("goal %s names %s, a country the reads do not know" % (g.get("id"), tag))
    for key, rows in incumbent.items():
        if isinstance(rows, list):
            lost = gt._ids(rows) - gt._ids(candidate.get(key))
            if lost:
                errors.append("%s: a stage keeps every row; removed %s" % (key, sorted(lost)[:5]))
    for key in RUN_SETTINGS:
        if json.dumps(incumbent.get(key), sort_keys=True) != json.dumps(candidate.get(key), sort_keys=True):
            errors.append("%s is a run setting: a stage never changes it" % key)
    return errors


def evaluate(incumbent, patch, facts, tools=None):
    """(candidate, errors): the patch applied to the plan in force and every gate's errors."""
    if not isinstance(patch, dict):
        return None, ["no patch.json (or not an object)"]
    patch = dict(patch, escalated=True)
    if not str(patch.get("reason") or "").strip():
        patch["reason"] = patch.get("summary") or "next stage"
    try:
        candidate = pt.apply(incumbent, patch, allowed=STAGE_KEYS)
    except pt.PatchError as e:
        return None, str(e).split("; ")
    errors = gt.invariants(incumbent, candidate, patch, {}) + stage_checks(incumbent, candidate, facts)
    if not errors and tools is not None:
        before, after = tools.counts(incumbent), tools.counts(candidate)
        if after["validate"] > before["validate"]:
            errors.append("validate_plan --strict: %d errors, the plan in force has %d"
                          % (after["validate"], before["validate"]))
        errors += ["lint %s: %d errors, the plan in force has %d" % (r, n, before["lint"].get(r, 0))
                   for r, n in sorted(after["lint"].items()) if n > before["lint"].get(r, 0)]
    return candidate, errors


def hand_in(run, seq, plan_bytes, candidate, patch):
    keys = {k: candidate.get(k) for k in pt.touched(patch)}
    write_json(os.path.join(run, "plan.stage.json"),
               {"seq": seq, "base_sha256": sha256(plan_bytes), "summary": str(patch.get("summary") or "")[:300],
                "keys": keys, "brief_changed": True})
    return sorted(keys)


class FileProposer:
    """A written patch (and brief) in place of a model: for beds and offline checks (`--patch FILE`)."""

    def __init__(self, path, brief=None):
        self.path, self.brief = path, brief

    def propose(self, folder, escalated):
        patch = read_json(self.path)
        if self.brief:
            with open(os.path.join(folder, "brief.md"), "w", encoding="utf-8") as f:
                f.write(self.brief)
        return {"patch": patch, "seconds": 0.0, "model": "file:%s" % os.path.basename(self.path)}


class Writer:
    def __init__(self, run, proposer=None, tools=None, plan_name="plan.json"):
        self.run, self.tools = run, tools
        self.plan_path = os.path.join(run, plan_name)
        self.dir = os.path.join(run, "stage")
        self.proposer = proposer
        self.pending = {}   # seq -> {"patch", "tries", "brief"}

    def _file(self, kind, n):
        return os.path.join(self.dir, "%s-%d.json" % (kind, n))

    def open_request(self):
        """The newest request nobody has answered, or None."""
        if not os.path.isdir(self.dir):
            return None
        seqs = [int(m.group(1)) for m in (re.fullmatch(r"request-(\d+)\.json", f) for f in os.listdir(self.dir)) if m]
        if not seqs:
            return None
        n = max(seqs)
        if os.path.exists(self._file("applied", n)) or os.path.exists(self._file("refused", n)):
            return None
        return n

    def refuse(self, n, why):
        write_json(self._file("refused", n), {"seq": n, "why": why[:20], "by": "writer"})
        journal(self.run, {"seq": n, "event": "refused", "why": why[:20]})

    def answer(self, n):
        """Write the stage for request n (a model call, gates, one retry); True when a candidate was handed in."""
        request = read_json(self._file("request", n)) or {}
        facts = facts_of(request)
        run_spec = read_json(os.path.join(self.run, "run_spec.json")) or {}
        work = os.path.join(self.dir, "work-%d" % n)
        os.makedirs(work, exist_ok=True)
        errors = None
        for attempt in (1, 2):
            with open(self.plan_path, "rb") as f:
                plan_bytes = f.read()
            incumbent = json.loads(plan_bytes)
            with open(os.path.join(work, "prompt.md"), "w", encoding="utf-8") as f:
                f.write(packet(self.run, request, incumbent, run_spec, errors,
                               max(1, answer_seconds(self.run, os.path.basename(self.plan_path)) // 60)))
            for name in ("patch.json", "brief.md"):
                if os.path.exists(os.path.join(work, name)):
                    os.remove(os.path.join(work, name))
            result = self.proposer.propose(work, True) if self.proposer else {"patch": None}
            patch = result.get("patch")
            candidate, errors = evaluate(incumbent, patch, facts, self.tools)
            journal(self.run, {"seq": n, "event": "proposed", "attempt": attempt, "seconds": result.get("seconds"),
                               "model": result.get("model"), "tokens": result.get("tokens"), "errors": errors[:8]})
            if not errors:
                brief = ""
                if os.path.exists(os.path.join(work, "brief.md")):
                    with open(os.path.join(work, "brief.md"), encoding="utf-8") as f:
                        brief = f.read()[:4000]
                keys = hand_in(self.run, n, plan_bytes, candidate, patch)
                self.pending[n] = {"patch": patch, "tries": 0, "brief": brief}
                journal(self.run, {"seq": n, "event": "handed_in", "keys": keys, "summary": patch.get("summary")})
                return True
        self.refuse(n, errors)
        return False

    def follow(self, n):
        """After a hand-in: the brief on applied, the patch again on a stale base (no model call)."""
        entry = self.pending.get(n)
        if entry is None:
            return
        if os.path.exists(self._file("applied", n)):
            if entry["brief"]:
                with open(os.path.join(self.run, "plan.brief.md"), "a", encoding="utf-8") as f:
                    f.write("\n\n## Stage %d (continuous planning)\n\n%s\n" % (n, entry["brief"].strip()))
            journal(self.run, {"seq": n, "event": "applied"})
            del self.pending[n]
        elif os.path.exists(self._file("refused", n)):
            del self.pending[n]
        elif os.path.exists(self._file("stale", n)) and not os.path.exists(os.path.join(self.run, "plan.stage.json")):
            os.remove(self._file("stale", n))
            entry["tries"] += 1
            if entry["tries"] > STALE_TRIES:
                self.refuse(n, ["the plan kept changing under the stage (%d stale bases)" % STALE_TRIES])
                del self.pending[n]
                return
            with open(self.plan_path, "rb") as f:
                plan_bytes = f.read()
            request = read_json(self._file("request", n)) or {}
            candidate, errors = evaluate(json.loads(plan_bytes), entry["patch"], facts_of(request), self.tools)
            if errors:
                self.refuse(n, errors)
                del self.pending[n]
            else:
                hand_in(self.run, n, plan_bytes, candidate, entry["patch"])
                journal(self.run, {"seq": n, "event": "handed_in_again", "try": entry["tries"]})

    def once(self):
        for n in list(self.pending):
            self.follow(n)
        n = self.open_request()
        if n is not None and n not in self.pending:
            self.answer(n)
            return n
        return None


def answer_seconds(run, plan_name="plan.json"):
    """The model call's bound: the plan's continuous.answer_minutes (the executor's answer bound,
    native/src/plan_stage.rs), else MODEL_TIMEOUT."""
    plan = read_json(os.path.join(run, plan_name)) or {}
    minutes = ((plan.get("continuous") or {}) if isinstance(plan, dict) else {}).get("answer_minutes")
    if isinstance(minutes, (int, float)) and minutes > 0:
        return int(minutes * 60)
    return MODEL_TIMEOUT


# The model call fits the bound: a quick revision at this effort below FULL_MINUTES, the full revision (the
# strategist's configured effort) at or above it (J2c: full revision at xhigh took 12.3 wall minutes).
QUICK_EFFORT = "medium"
FULL_MINUTES = 20


class StageProposer(ModelProposer):
    """The strategist through the launcher, sized to the answer's bound (see QUICK_EFFORT, FULL_MINUTES)."""

    def __init__(self, tools_dir, provider=None, timeout=MODEL_TIMEOUT, runner=None):
        super().__init__(tools_dir, provider, timeout, runner)

    def argv(self, folder):
        argv = [sys.executable, os.path.join(self.tools, "strategist", "run.py"), "--role", "strategist", "--run",
                folder, "--prompt", os.path.join(folder, "prompt.md"), "--timeout", str(self.timeout)]
        if self.timeout >= FULL_MINUTES * 60:
            argv += ["--revision", "full"]
        else:
            argv += ["--revision", "quick", "--effort", QUICK_EFFORT]
        if self.provider:
            argv += ["--provider", self.provider]
        return argv

    def _claude(self, folder, escalated):
        """The strategist through the launcher; ModelProposer.propose wraps it with the usage fallback (stream 2:
        the stage writer called Claude only, so after the usage ran out every stage request ended "no patch.json"
        or "unanswered" from 1940.10 to the end)."""
        t0 = time.time()
        code = self.runner(self.argv(folder), self.timeout)
        secs = time.time() - t0
        manifest = read_json(os.path.join(folder, "agents-manifest.json")) or {}
        entry = (manifest.get("roles") or {}).get("strategist") or {}
        return {"patch": read_json(os.path.join(folder, "patch.json")), "seconds": round(secs, 1), "exit": code,
                "role": "strategist", "model": entry.get("resolved_model") or entry.get("model_alias"),
                "effort": entry.get("effort_applied"), "cost_usd": entry.get("cost_usd"),
                "_output_file": entry.get("output_file")}

    def propose(self, folder, escalated):
        return super().propose(folder, True)


WRITER_FILE = "writer.json"  # the runtime's readiness check (native/src/plan_stage.rs WRITER_FILE) reads its age


def beat(run):
    """The watching writer's heartbeat: RUN/stage/writer.json rewritten every POLL_SECONDS from a daemon
    thread, so a model call in progress still shows the writer alive; it stops when the process ends."""
    import threading

    def loop():
        path = os.path.join(run, "stage", WRITER_FILE)
        while os.path.isdir(run):
            try:
                os.makedirs(os.path.dirname(path), exist_ok=True)
                with open(path + ".tmp", "w", encoding="utf-8") as f:
                    json.dump({"pid": os.getpid(), "at": time.time()}, f)
                os.replace(path + ".tmp", path)
            except OSError:
                pass
            time.sleep(POLL_SECONDS)

    threading.Thread(target=loop, daemon=True).start()


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("run")
    ap.add_argument("--watch", action="store_true", help="keep answering requests until the run folder goes away")
    ap.add_argument("--provider")
    ap.add_argument("--timeout", type=int, default=None,
                    help="seconds for the model call (default: the plan's continuous.answer_minutes, else %d)"
                    % MODEL_TIMEOUT)
    ap.add_argument("--no-tool-gates", action="store_true", help="skip validate_plan and lint (shape/invariants only)")
    ap.add_argument("--patch", help="answer with this written patch instead of a model call (beds, offline checks)")
    args = ap.parse_args(argv)
    from . import facts as pf
    tools_dir = pf.tools_dir()
    if not tools_dir:
        sys.exit("stage: the planning tools (scripts/strategist, scripts/hoi4facts) are not found")
    tools = None if args.no_tool_gates else gt.ToolGates(tools_dir, pf.game_dir(run=args.run))
    if args.timeout is None:
        args.timeout = answer_seconds(args.run)
    proposer = FileProposer(args.patch, "Stage from %s.\n" % os.path.basename(args.patch)) if args.patch \
        else StageProposer(tools_dir, args.provider, args.timeout)
    writer = Writer(args.run, proposer, tools)
    if args.watch:
        beat(args.run)
    while True:
        writer.once()
        if not args.watch or not os.path.isdir(args.run):
            return 0
        time.sleep(POLL_SECONDS)


if __name__ == "__main__":
    sys.exit(main())
