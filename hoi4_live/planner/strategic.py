"""The model's strategic vocabulary: typed directives the runtime reads as priors and constraints, each acknowledged.

A skilled player decides which operation, in what shape, when it may start and when to stop it; where to
concentrate; what to keep back; whether an invasion goes or waits and for what; what production and templates should
move towards; the posture of each theatre; and how to answer a surprise. The planner's patch ops only move numbers in
detail keys, so these decisions are written as directives (patch["directives"]), validated here, translated onto the
plan keys the runtime already reads where such a key exists, and kept in the plan's `strategy.directives` as a prior
where no reader exists yet (the ack says which reader is missing).

Directives are priors: the runtime's evaluators may overrule them (odds, supply); that row reaches the model in the next
packet beside the ack. Every directive gets one ack: applied (a key the runtime reads changed), recorded (kept as a
prior, no reader yet), or refused (why, with the computed alternative when there is one).

The model also keeps a strategic memory (patch["memory"]: intents, priorities, lessons) that persists between
updates in RUN/planner/strategy/memory.json and is shown in every packet. Nothing here names a country, state or date.
"""

import copy
import json
import os
import re

TAG = re.compile(r"^[A-Z][A-Z0-9]{2}$")
DATE = re.compile(r"^\d{4}\.\d{1,2}\.\d{1,2}$")
ATOM = re.compile(r"^[a-z_]+(:[A-Za-z0-9_.]+)?(\s*(>=|<=|>|<|==|=)\s*[-\d.]+)?$")
SHAPES = ("broad", "spearhead", "encirclement", "hold")
POSTURES = ("attack", "hold", "withdraw")
TOWARD = ("armour", "motorized", "mechanized", "infantry", "artillery", "support", "anti_tank", "anti_air", "mountain",
          "marine", "paratrooper", "garrison")
DOMAINS = ("divisions", "air", "supply", "navy")

# kind -> (required fields, optional fields, the plan key a runtime reads or None, the reader needed when None)
# A directive is a prior the runtime reads: translate() writes it to strategy.directives and native/src/exec_units/
# directives.rs (Directives::from_plan) reads it each game hour and acks it. RUNTIME_READERS names, per kind, the Rust
# function that reads it; a kind not in OFFERED has no reader and is refused with REMOVED[kind], never offered.
KINDS = {
    "operation": (("enemy", "shape"), ("id", "objectives", "shapes_allowed", "not_before", "start", "stop", "front"),
                  "strategy.directives (read by exec_units/directives.rs Directives::operation)", None),
    "concentration": (("target",), ("of", "share"), "strategy.directives (read by directives.rs Steer::alloc)",
                      None),
    "reserve": ((), ("share", "commit", "armies"), "units.allocation.reserve_share / war.reserve", None),
    "invasion": (("target_state",), ("go", "wait_for"), "invasions[].execute_when", None),
    "production_shift": (("families",), ("intent", "by"), "production_priority", None),
    "posture": (("posture",), ("enemy", "front", "line", "army"), "war.posture; per enemy "
                "strategy.directives (read by directives.rs Directives::posture)", None),
    "intent": (("goal",), ("scope", "constraints", "families", "categories"),
               "production_priority / research_priority (only with families or categories)", None),
    "query": (("ask",), ("subject", "options"), "strategy.queries (answered by directives.rs answer_query)", None),
    "withdraw": (("target",), (), "strategy.directives", None),
    "research_emphasis": (("categories",), (), "research_priority", None),
}
# kinds the model is no longer offered: nothing in native/src or hoi4_live reads them (planfeed audit 17 Dec)
REMOVED = {
    "react": "has no runtime reader (request to the Rust owner: on strategy.directives[kind=react].threat holding, "
             "move its priority list first); say it as a concentration or posture directive with when:",
    "template_change": "has no runtime reader (request to the templates owner: read strategy.directives"
                       "[kind=template_change]); say it as a production_shift of the equipment family",
}
# what the runtime does with a directive that reached strategy.directives, said back on the ack (`reader`)
RUNTIME_READERS = {
    "operation": "exec_units/directives.rs Directives::operation: shape on the method, objectives order, not_before "
                 "holds Prepare, stop releases the operation (the approved plan rows stay as they are)",
    "concentration": "exec_units/directives.rs Steer::alloc: an enemy tag joins the allocation focus (divisions); an "
                     "army group, air, supply or navy target is acked cannot_express by the runtime",
    "posture": "exec_units/directives.rs Directives::posture: hold/attack per enemy against the front odds; withdraw "
               "waits in Prepare (no fall-back line reader)",
    "reserve": "exec_units/directives.rs Steer::alloc: reserve_share",
}
COMMON = ("kind", "id", "why", "intent", "rationale", "when", "unless", "until", "priority", "applied_on", "asked")


def _pred_ok(p):
    if isinstance(p, dict):
        return bool(p)
    if isinstance(p, str):
        p = p.strip()
        return bool(DATE.match(p.replace("date >= ", "").replace("date>=", ""))) or bool(ATOM.match(p)) or \
            p.startswith("not_") or p.startswith("date")
    return False


def _pred_errors(p):
    try:
        from . import assumptions as asm
        return list(asm.syntax_errors(p) or [])
    except Exception:  # the grammar's table is absent: a plain shape check
        return [] if _pred_ok(p) else ["not a predicate (atom, {all/any/not}, or date >= Y.M.D)"]


def condition_now(d, snap):
    """(active, why) for a directive's when / unless / until over the snapshot; None parts cannot be decided and
    leave the directive active."""
    try:
        from . import assumptions as asm
    except Exception:
        return True, ""
    if d.get("until") is not None and asm.holds(d["until"], snap) is True:
        return False, "until holds: ended"
    if d.get("when") is not None and asm.holds(d["when"], snap) is False:
        return False, "waits for when"
    if d.get("unless") is not None and asm.holds(d["unless"], snap) is True:
        return False, "unless holds"
    return True, ""


def validate(d, schema_has=()):
    """Why a directive is malformed ([] when fine)."""
    if not isinstance(d, dict):
        return ["a directive is an object"]
    kind = d.get("kind")
    if kind in REMOVED:
        return ["%s %s" % (kind, REMOVED[kind])]
    if kind not in KINDS:
        return ["kind must be one of %s" % ", ".join(KINDS)]
    req, opt, _key, _reader = KINDS[kind]
    out = ["%s needs %s" % (kind, f) for f in req if d.get(f) in (None, "", [])]
    extra = [k for k in d if k not in req + opt + COMMON]
    if extra:
        out.append("%s does not take %s" % (kind, ", ".join(sorted(extra))))
    if not str(d.get("why") or d.get("rationale") or "").strip():
        out.append("%s needs why (the reason, with its numbers)" % kind)
    if d.get("enemy") is not None and not TAG.match(str(d["enemy"])):
        out.append("enemy must be a country tag")
    if kind == "operation":
        if d.get("shape") not in SHAPES:
            out.append("shape must be one of %s" % ", ".join(SHAPES))
        for s in d.get("shapes_allowed") or []:
            if s not in SHAPES:
                out.append("shapes_allowed: %s is not a shape" % s)
        if d.get("objectives") is not None and not (isinstance(d["objectives"], list) and
                                                    all(isinstance(x, int) for x in d["objectives"])):
            out.append("objectives must be state ids in priority order")
    for f in ("not_before", "start", "stop", "wait_for", "threat", "when", "unless", "until"):
        if d.get(f) is not None:
            errs = _pred_errors(d[f])
            if errs:
                out.append("%s: %s" % (f, "; ".join(errs[:2])))
    if kind == "reserve":
        if d.get("share") is None and not d.get("commit") and not d.get("armies"):
            out.append("reserve needs share, commit or armies")
        if d.get("share") is not None and not (isinstance(d["share"], (int, float)) and 0 <= d["share"] <= 0.6):
            out.append("reserve share must be 0..0.6")
    if kind == "invasion":
        if not isinstance(d.get("target_state"), int):
            out.append("target_state must be a state id")
        if not d.get("go") and d.get("wait_for") is None:
            out.append("invasion needs go: true or wait_for: <predicate>")
    if kind == "production_shift" and not (isinstance(d.get("families"), list) and d["families"] and
                                           all(isinstance(x, str) for x in d["families"])):
        out.append("families must be equipment keys, first the one that should move first")
    if kind == "intent" and not (d.get("families") or d.get("categories")):
        out.append("an intent without families or categories has no runtime reader: say it as an operation, "
                   "concentration, posture or reserve directive, or keep it in patch memory.intents")
    if kind == "posture" and d.get("posture") not in POSTURES:
        out.append("posture must be one of %s" % ", ".join(POSTURES))
    if kind == "concentration" and d.get("of") is not None and any(x not in DOMAINS for x in d["of"] or []):
        out.append("of takes %s" % ", ".join(DOMAINS))
    return out


def _did(d, i):
    return str(d.get("id") or "%s_%d" % (d.get("kind"), i))


def _get(plan, dotted):
    node = plan
    for p in dotted.split("."):
        if not isinstance(node, dict):
            return None
        node = node.get(p)
    return node


def _put(plan, dotted, value):
    parts = dotted.split(".")
    node = plan
    for p in parts[:-1]:
        if not isinstance(node.get(p), dict):
            node[p] = {}
        node = node[p]
    node[parts[-1]] = value


def _prior(plan, d, did):
    """The op keeping the directive in plan.strategy.directives (replacing one with the same id)."""
    have = [x for x in ((plan.get("strategy") or {}).get("directives") or []) if x.get("id") != did]
    return {"op": "set", "key": "strategy.directives", "value": have + [dict(d, id=did)]}


def translate(plan, directives, snap, schema_has=()):
    """([op], [ack]) for the model's directives. Each op carries "directive": id so the gate result is told back on
    its ack (finish). Statuses: applied (a key the runtime reads changed), adapted (applied in another form, or kept
    until its condition holds: how), cannot_express (kept as a prior; `lacks` names the reader or key missing; the
    gap is logged), refused (malformed or a gate refused it: why, and the computed alternative), withdrawn.
    `schema_has`: dotted keys the plan schema knows (units.shapes is set only where present). Nothing is dropped or
    reinterpreted silently: every directive gets exactly one ack."""
    ops, acks = [], []
    staged = copy.deepcopy(plan)
    for i, d in enumerate(directives or []):
        did = _did(d, i) if isinstance(d, dict) else "directive_%d" % i
        errs = validate(d, schema_has)
        if errs:
            acks.append({"id": did, "kind": (d or {}).get("kind") if isinstance(d, dict) else None,
                         "status": "refused", "why": "; ".join(errs), "alternative": None})
            continue
        kind = d["kind"]
        _req, _opt, key, reader = KINDS[kind]
        mine, status, note, alt, lacks = [], "applied", "", None, None
        active, cwhy = condition_now(d, snap)
        if kind == "withdraw":
            have = (staged.get("strategy") or {}).get("directives") or []
            if not any(x.get("id") == d["target"] for x in have):
                status, note = "refused", "no standing directive %s" % d["target"]
                alt = {"standing": [x.get("id") for x in have][:12]}
            else:
                mine.append({"op": "set", "key": "strategy.directives",
                             "value": [x for x in have if x.get("id") != d["target"]]})
                status, note = "withdrawn", "the prior is gone; keys it changed stay until another directive moves them"
        elif not active:
            mine.append(_prior(staged, d, did))
            status, note = "adapted", "kept, not in force now (%s); applied when its condition holds" % cwhy
        elif kind == "reserve":
            share = 0.0 if d.get("commit") else d.get("share")
            if share is not None:
                mine.append({"op": "set", "key": "units.allocation.reserve_share", "value": share})
            if d.get("armies") is not None:
                mine.append({"op": "set", "key": "war.reserve", "value": list(d.get("armies") or [])})
            mine.append(_prior(staged, d, did))
        elif kind in ("production_shift", "research_emphasis") or (kind == "intent" and (
                d.get("families") or d.get("categories"))):
            pk, first = ("production_priority", d.get("families")) if d.get("families") else \
                ("research_priority", d.get("categories"))
            cur = [x for x in (staged.get(pk) or []) if x not in first]
            mine.append({"op": "set", "key": pk, "value": list(first) + cur})
            note = "%s: these move first; the runtime computes the numbers" % pk
            if kind == "intent":
                status = "adapted"
                mine.append(_prior(staged, d, did))
        elif kind == "invasion":
            rows = staged.get("invasions") or []
            hit = [r for r in rows if isinstance(r, dict) and r.get("target_state") == d["target_state"]]
            if not hit:
                status, lacks = "cannot_express", "an invasion row for state %s (from_state, armies)" % d["target_state"]
                alt = {"invasion_rows": [r.get("target_state") for r in rows if isinstance(r, dict)][:8]}
                mine.append(_prior(staged, d, did))
            else:
                new = copy.deepcopy(rows)
                for r in new:
                    if isinstance(r, dict) and r.get("target_state") == d["target_state"]:
                        r["execute_when"] = "date >= %s" % snap.get("date") if d.get("go") else d["wait_for"]
                mine.append({"op": "set", "key": "invasions", "value": new})
        elif kind == "operation":
            # the approved operation rows are never edited (the guard refuses it, and re-aiming execute_on was the
            # nine refused answers of 9de596bb): the intent is a prior the runtime reads beside them
            if "units.shapes" in schema_has:
                allowed = [d["shape"]] + [x for x in (d.get("shapes_allowed") or []) if x != d["shape"]]
                mine.append({"op": "set", "key": "units.shapes.allowed", "value": allowed})
            mine.append(_prior(staged, d, did))
            rows = staged.get("operations") or []
            if not any(isinstance(r, dict) and (r.get("war") == d["enemy"] or d["enemy"] in (r.get("enemies") or []))
                       for r in rows):
                note = "no plan row against %s: the runtime applies it when an operation on that enemy exists" % d["enemy"]
        elif kind in ("concentration", "posture"):
            if kind == "posture" and not d.get("enemy") and not d.get("front") and d["posture"] in ("attack", "hold"):
                mine.append({"op": "set", "key": "war.posture",
                             "value": "attack" if d["posture"] == "attack" else "defend"})
            else:
                mine.append(_prior(staged, d, did))
        elif kind == "query":
            q = dict(d, id=did, asked=snap.get("date"))
            have = [x for x in ((staged.get("strategy") or {}).get("queries") or []) if x.get("id") != did]
            mine.append({"op": "set", "key": "strategy.queries", "value": (have + [q])[-12:]})
            status, note, lacks = "adapted", "asked; answered in a later packet (\"strategy\".answers)", reader
        else:
            mine.append(_prior(staged, d, did))
            status, lacks = "cannot_express", reader
        changed = []
        have_prior = {x.get("id"): x for x in ((staged.get("strategy") or {}).get("directives") or [])
                      if isinstance(x, dict)}
        handed = kind in RUNTIME_READERS and any(o["key"] == "strategy.directives" for o in mine)
        for o in mine:
            o["directive"] = did
            if not o["key"].startswith("strategy.") and _get(staged, o["key"]) != o.get("value"):
                changed.append(o["key"])
            elif handed and o["key"] == "strategy.directives" and have_prior.get(did) != dict(d, id=did):
                changed.append(o["key"])    # a new or revised prior the runtime reads
            _put(staged, o["key"], o.get("value"))
        # AN ACK SAYS WHAT CHANGED (CAMP39 389ab5cb, AU9 F4: directives to attack France were acked "adapted" while
        # every key they set already held the value, so nothing the runtime reads moved): applied or adapted only
        # when a key outside the strategy prior changes; else no_effect, with the keys that already held it
        if handed and changed and status == "applied":
            note = (note + "; " if note else "") + "handed to the runtime's reader, which acks it in a later packet " \
                "(applied, adapted or overruled with its numbers)"
        if status in ("applied", "adapted") and not changed:
            keys = [o["key"] for o in mine if not o["key"].startswith("strategy.")]
            status = "no_effect"
            note = "no key the runtime reads changes%s; kept as a prior only%s" % (
                (": %s already hold%s this" % (", ".join(keys), "" if len(keys) > 1 else "s")) if keys else "",
                ("; " + note) if note else "")
            lacks = lacks or reader
        ops += mine
        ack = {"id": did, "kind": kind, "status": status, "why": note, "alternative": alt,
               "keys": sorted({o["key"] for o in mine})}
        if lacks:
            ack["lacks"] = lacks
        if handed:
            ack["reader"] = RUNTIME_READERS[kind]
        if d.get("intent"):
            ack["intent"] = str(d["intent"])[:200]
        acks.append(ack)
    return ops, acks


def pending(plan, snap):
    """The standing conditional directives whose condition holds now and that are not yet applied: re-translated by
    the update (the planner is the reader of when / unless / until)."""
    out = []
    for d in ((plan.get("strategy") or {}).get("directives") or []):
        if isinstance(d, dict) and (d.get("when") is not None or d.get("unless") is not None) and \
                not d.get("applied_on") and condition_now(d, snap)[0]:
            out.append(dict(d, applied_on=snap.get("date")))
    return out


def finish(acks, results, ops):
    """Fold the gate results of the translated ops into the acks: a refused op refuses its directive with the gate's
    reason (the validator's error lines)."""
    by = {}
    for r in results or []:
        i = r.get("i")
        if i is not None and i < len(ops):
            by.setdefault(ops[i].get("directive"), []).append(r)
    for a in acks:
        bad = [r for r in by.get(a["id"], []) if not r.get("ok")]
        if bad and a["status"] != "refused":
            a["status"] = "refused"
            a["why"] = "; ".join(str(r.get("why")) for r in bad)[:900]
    return acks


# ------------------------------------------------------------------------------------------------ memory and acks
MEMORY_CAPS = {"intents": 8, "priorities": 8, "lessons": 12}


def strategy_dir(run_dir):
    d = os.path.join(run_dir, "planner", "strategy")
    os.makedirs(d, exist_ok=True)
    return d


def read_memory(run_dir):
    try:
        with open(os.path.join(strategy_dir(run_dir), "memory.json"), encoding="utf-8") as f:
            m = json.load(f)
        return m if isinstance(m, dict) else {}
    except (OSError, ValueError):
        return {}


def write_memory(run_dir, update, day=None):
    """Merge the model's memory update ({intents, priorities, lessons}: lists of short strings; a list replaces
    intents and priorities, lessons are appended) and keep the caps. Returns the memory."""
    m = read_memory(run_dir)
    if isinstance(update, dict):
        for k, cap in MEMORY_CAPS.items():
            v = update.get(k)
            if not isinstance(v, list):
                continue
            v = [str(x)[:240] for x in v if str(x).strip()]
            if k == "lessons":
                have = m.get(k) or []
                v = have + [x for x in v if x not in have]
            m[k] = v[-cap:]
        m["day"] = day
        with open(os.path.join(strategy_dir(run_dir), "memory.json"), "w", encoding="utf-8") as f:
            json.dump(m, f, indent=1, ensure_ascii=False)
    return m


def record_acks(run_dir, acks, update=None, day=None):
    """Every ack to RUN/planner/strategy/acks.jsonl; a cannot_express one also to vocabulary_gaps.jsonl there (and
    to the file HOI4_VOCABULARY_GAPS names, when set) so the vocabulary grows from real demand."""
    with open(os.path.join(strategy_dir(run_dir), "acks.jsonl"), "a", encoding="utf-8") as f:
        for a in acks:
            f.write(json.dumps(dict(a, update=update, day=day), ensure_ascii=False) + "\n")
    gaps = [dict(a, update=update, day=day, run=os.path.basename(os.path.abspath(run_dir))) for a in acks
            if a.get("status") == "cannot_express" or a.get("lacks")]
    for path in [os.path.join(strategy_dir(run_dir), "vocabulary_gaps.jsonl"), os.environ.get("HOI4_VOCABULARY_GAPS")]:
        if path and gaps:
            try:
                with open(path, "a", encoding="utf-8") as f:
                    for g in gaps:
                        f.write(json.dumps(g, ensure_ascii=False) + "\n")
            except OSError:
                pass


def recent_acks(run_dir, since_day=None, limit=12):
    try:
        with open(os.path.join(strategy_dir(run_dir), "acks.jsonl"), encoding="utf-8") as f:
            rows = [json.loads(line) for line in f if line.strip()]
    except (OSError, ValueError):
        return []
    if since_day is not None:
        rows = [r for r in rows if (r.get("day") or 0) >= since_day]
    return rows[-limit:]


PROMPT = """
Strategic directives (patch "directives": [...]): decide like a player; the runtime evaluates your intent, computes the
numbers and tells you the outcome. Every directive may carry "intent" and "rationale" (free text) and "when" / "unless" / "until"
(predicates over the state); they compose. Each kind below has a runtime reader. A directive never edits an approved
plan row (operations, dates, declarations): the runtime reads yours beside them. To pursue an enemy, say a
concentration on its tag; to change how an operation is fought, an operation directive; where to hold, a posture.
  {"kind": "intent", "goal": "<text>", "families": ["<equipment>"] | "categories": ["<research>"]}: moves the
    production or research priority; any other aim is said as one of the kinds below (an intent without families or
    categories is refused: nothing reads it); free thoughts go to patch memory
  {"kind": "operation", "enemy": "<TAG>", "shape": "broad|spearhead|encirclement|hold", "objectives": [<state ids,
    first first>], "not_before": "<predicate>", "stop": "<predicate>"}
  {"kind": "concentration", "target": "<army group id or enemy TAG>", "of": ["divisions", "air", "supply", "navy"]}
  {"kind": "reserve", "share": 0.2 | "commit": true | "armies": ["<army>"]}
  {"kind": "invasion", "target_state": <id>, "go": true | "wait_for": "<predicate>"}
  {"kind": "production_shift", "families": ["<equipment>", ...]}   {"kind": "research_emphasis", "categories": [..]}
  {"kind": "posture", "posture": "attack|hold|withdraw", "enemy": "<TAG>", "line": [<state ids>]}
  {"kind": "query", "ask": "compare_shapes|landing_needs|switch_cost|odds|<free>", "subject": "..."}: the
    evaluators answer in a later packet ("strategy".answers); reason with their numbers instead of guessing
  {"kind": "withdraw", "target": "<directive id>"}
Each gets one answer in the next packet ("strategy".acks): applied, adapted (how), no_effect (every key it would set
already holds that value: nothing the runtime reads changed; say it with an edit that changes something), overruled (by an evaluator, with
its numbers and the alternative it chose), cannot_express (what is lacking), refused (why). Revise or withdraw any
directive at any update. Keep your standing intents, priorities and lessons of this campaign and their outcomes in
patch "memory": {"intents": [...], "priorities": [...], "lessons": [...]} (intents and priorities replace, lessons
add); it is shown back every time ("strategy".memory).
"""


def read_answers(run_dir, limit=8):
    try:
        with open(os.path.join(strategy_dir(run_dir), "answers.jsonl"), encoding="utf-8") as f:
            return [json.loads(line) for line in f if line.strip()][-limit:]
    except (OSError, ValueError):
        return []


def run_lessons(run_dir, limit=10):
    """The campaign's own lessons (RUN/run-learned/lessons/*.json: statement, outcome), newest first, compact, so a
    lesson written by the runtime is read at the model's next decision."""
    d = os.path.join(run_dir, "run-learned", "lessons")
    try:
        names = sorted(os.listdir(d), key=lambda n: os.path.getmtime(os.path.join(d, n)), reverse=True)
    except OSError:
        return []
    out = []
    for n in names[:limit]:
        try:
            with open(os.path.join(d, n), encoding="utf-8") as f:
                x = json.load(f)
            out.append("%s (%s)" % (str(x.get("statement") or x.get("id"))[:160], x.get("outcome") or "?"))
        except (OSError, ValueError):
            continue
    return out


def rule_outcomes(run_dir, limit=6):
    """Rule outcomes (a loop file RUN/rule_outcomes.jsonl: rule, better, worse), the worst first, when present."""
    try:
        with open(os.path.join(run_dir, "rule_outcomes.jsonl"), encoding="utf-8") as f:
            rows = [json.loads(line) for line in f if line.strip()]
    except (OSError, ValueError):
        return []
    rows.sort(key=lambda r: (r.get("better") or 0) - (r.get("worse") or 0))
    return [{k: r.get(k) for k in ("rule", "kind", "better", "worse", "flips") if r.get(k) is not None}
            for r in rows[:limit]]


def campaign_lessons(run_dir, limit=8):
    """Lessons measured in earlier campaigns (RUN/campaign_lessons.jsonl, placed before the run from the history of
    past runs by hoi4_live.analytics.series): measured inefficiency, the lane and plan key that own it, the action
    code. Structured, never prose; the largest first."""
    try:
        with open(os.path.join(run_dir, "campaign_lessons.jsonl"), encoding="utf-8") as f:
            rows = [json.loads(line) for line in f if line.strip()]
    except (OSError, ValueError):
        return []
    rows = [r for r in rows if isinstance(r, dict) and r.get("do")]
    rows.sort(key=lambda r: -float((r.get("measured") or {}).get("share") or 0))
    return [{k: r.get(k) for k in ("id", "measured", "cause", "do", "runs") if r.get(k) is not None}
            for r in rows[:limit]]


def view(run_dir, plan):
    """The packet's "strategic" part: the model's memory, the answers to its last directives, the directives
    standing in the plan, its open queries and the evaluators' answers."""
    st = plan.get("strategy") if isinstance(plan.get("strategy"), dict) else {}
    out = {"memory": read_memory(run_dir), "acks": recent_acks(run_dir),
           "standing": [{k: d.get(k) for k in ("id", "kind", "intent", "goal", "enemy", "shape", "posture", "when",
                                               "until", "applied_on") if d.get(k) is not None}
                        for d in (st.get("directives") or []) if isinstance(d, dict)],
           "queries": st.get("queries") or [], "answers": read_answers(run_dir),
           "run_lessons": run_lessons(run_dir), "rule_outcomes": rule_outcomes(run_dir),
           "campaign_lessons": campaign_lessons(run_dir)}
    return {k: v for k, v in out.items() if v}
