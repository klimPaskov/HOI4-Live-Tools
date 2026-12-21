"""The update format: a patch of operations on the plan, split into detail keys and strategy keys.

    {"summary": "one line", "reason": "why", "escalated": false,
     "ops": [{"op": "extend", "key": "research_path", "items": [{"year": 1936, "techs": [...], "why": "..."}]},
             {"op": "replace_tail", "key": "focus_path", "items": ["ITA_...", ...]},
             {"op": "set", "key": "politics_auto.order", "value": [...]},
             {"op": "add", "key": "production", "item": {"id": "u3_art", "equipment": "...", "factories": 3}},
             {"op": "remove", "key": "construction_plan", "id": "cp04"}]}

extend        append list items not already listed (strings by value, objects by id)
replace_tail  keep the list's items the state shows done (or running), replace the rest
set           set a key or a dotted sub-key to a value
add           append one object; in a list whose items carry ids (ID_KEYS) it gets one when it has none
remove        drop one not-yet-done object by id

Detail keys change freely. Strategy keys (the goal, phases, checkpoints, horizons, contingencies, the war's
enemies, axes and theatre, the army layout, peace, diplomacy, factions) change only in an escalated update
that states its reason. Any other key is refused, so an update can never touch the run's own settings.
"""

import copy

DETAIL_KEYS = {
    "research_path", "research_priority", "research_fallback", "research_fallback_prefixes",
    "research_fallback_categories", "research_fallback_exclude", "research_bonuses",
    "focus_path", "focus_fallback", "focus_when", "focus_harmless", "focus_slip",
    "politics", "politics_auto", "decisions", "decision_rules", "event_rules", "event_options",
    "production", "production_priority", "production_min_idle", "stockpile_targets", "auto_import",
    "training", "training_rules", "disband", "templates", "designs", "mio", "trade", "doctrines",
    "construction", "construction_plan", "construction_min_idle", "construction_queue_depth",
    "construction_fallback_any_own_state",
    "air_plan", "navy", "manage", "alarms", "occupation", "vp_targets", "hold_targets", "intelligence",
    "war",  # its sub-keys other than the strategy ones below
    "strategy",  # the model's strategic directives kept as priors (strategic.py)
}
STRATEGY_KEYS = {"goal", "goals", "operations", "phases", "checkpoints", "focus_deadlines", "horizons", "contingencies", "force_posture", "army_layout",
                 "army_group", "armies", "war_by_phase", "peace", "diplomacy", "faction", "invasions",
                 "war.enemies", "war.axes", "war.theatre", "war.guard_states", "constraints",
                 "units.allocation.reserve_share", "units.shapes.allowed", "war.posture", "war.reserve"}
OPS = ("extend", "replace_tail", "set", "add", "remove")
# Lists whose items carry an `id` in the schema (the executor keys its memory on it); an added item gets one.
ID_KEYS = {"construction_plan", "politics", "templates", "designs", "diplomacy", "army_group", "hold_targets",
           "invasions", "doctrines", "trade", "contingencies", "checkpoints", "phases", "horizons", "goals",
           "operations", "decision_rules", "volunteers", "defense_lines"}


class PatchError(ValueError):
    pass


def _root(key):
    return key.split(".")[0]


def is_strategy(key):
    return key in STRATEGY_KEYS or _root(key) in STRATEGY_KEYS


KEY_ALIASES = ("key", "path", "target", "field", "list")
OP_ALIASES = ("op", "action", "type", "kind")


def normalize(patch):
    """A copy of the patch with the obvious near-misses of an op's field names put right (the live stream of 11 Dec,
    updates 82-83: `path` for `key`, `value` for add's `item`): an op name under action/type/kind; the key under
    path/target/field/list ("/a/b" -> "a.b"); add's object, extend's and replace_tail's list, set's value and
    remove's id under the neighbouring field names; null fields of an added object dropped. Anything else is left
    for shape_errors to refuse."""
    if not isinstance(patch, dict) or not isinstance(patch.get("ops"), list):
        return patch
    out = dict(patch, ops=[])
    for op in patch["ops"]:
        if not isinstance(op, dict):
            out["ops"].append(op)
            continue
        op = dict(op)
        if op.get("op") not in OPS:
            name = next((op[a] for a in OP_ALIASES[1:] if op.get(a) in OPS), None)
            if name:
                op["op"] = name
        if not isinstance(op.get("key"), str):
            key = next((op[a] for a in KEY_ALIASES[1:] if isinstance(op.get(a), str) and op[a].strip("/ ")), None)
            if key:
                op["key"] = key.strip("/ ").replace("/", ".")
        kind = op.get("op")
        if kind == "add" and not isinstance(op.get("item"), dict):
            if isinstance(op.get("value"), dict):
                op["item"] = op["value"]
            elif isinstance(op.get("items"), list) and len(op["items"]) == 1 and isinstance(op["items"][0], dict):
                op["item"] = op["items"][0]
        if kind == "add" and isinstance(op.get("item"), dict):
            op["item"] = {k: v for k, v in op["item"].items() if v is not None}
        if kind in ("extend", "replace_tail") and not isinstance(op.get("items"), list):
            if isinstance(op.get("value"), list):
                op["items"] = op["value"]
            elif isinstance(op.get("item"), (dict, str)):
                op["items"] = [op["item"]]
        if kind == "set" and "value" not in op:
            for a in ("item", "items"):
                if a in op:
                    op["value"] = op[a]
                    break
        if kind == "remove" and not op.get("id"):
            v = op.get("value") if op.get("value") is not None else op.get("item")
            if isinstance(v, str) and v:
                op["id"] = v
            elif isinstance(v, dict) and v.get("id"):
                op["id"] = v["id"]
        out["ops"].append(op)
    return out


def op_errors(op, i, escalated=False, reason="", allowed=None):
    """Why one (normalized) op is refused ([] when its shape is fine)."""
    if not isinstance(op, dict) or op.get("op") not in OPS or not isinstance(op.get("key"), str):
        return ["ops[%d]: needs op (%s) and key" % (i, "|".join(OPS))]
    out = []
    key = op["key"]
    reason = str(reason or "").strip()
    if key == "war" and op["op"] == "set":
        out.append("ops[%d]: war is changed by its sub-keys (war.supply_floor, ...), never as a whole" % i)
    elif allowed is not None and _root(key) not in allowed:
        out.append("ops[%d]: %s is not a key this update may change" % (i, key))
    elif allowed is not None:
        if not escalated or not reason:
            out.append("ops[%d]: %s: a stage is an escalated update with a reason" % (i, key))
    elif is_strategy(key):
        if not escalated or not reason:
            out.append("ops[%d]: %s is a strategy key: only an escalated update with a reason may change it"
                       % (i, key))
    elif _root(key) not in DETAIL_KEYS:
        out.append("ops[%d]: %s is not a key an update may change" % (i, key))
    if op["op"] in ("extend", "replace_tail") and not isinstance(op.get("items"), list):
        out.append("ops[%d]: %s needs items (a list)" % (i, op["op"]))
    if op["op"] == "add" and not isinstance(op.get("item"), dict):
        out.append("ops[%d]: add needs item (an object)" % i)
    if op["op"] == "remove" and not op.get("id"):
        out.append("ops[%d]: remove needs id" % i)
    if op["op"] == "set" and "value" not in op:
        out.append("ops[%d]: set needs value" % i)
    return out


def shape_errors(patch, allowed=None):
    """Why the patch's shape is refused ([] when it is fine). `allowed`: the top-level keys this kind of update
    may change in place of DETAIL_KEYS and STRATEGY_KEYS (a continuous-planning stage, stage.py). Near-misses of
    the field names are put right first (normalize)."""
    patch = normalize(patch)
    if not isinstance(patch, dict) or not isinstance(patch.get("ops"), list):
        return ["a patch is an object with an ops list"]
    out = []
    for i, op in enumerate(patch["ops"]):
        out += op_errors(op, i, bool(patch.get("escalated")), patch.get("reason"), allowed)
    return out


def _get(plan, dotted, create=False):
    """(container, last key) for a dotted key."""
    parts = dotted.split(".")
    node = plan
    for p in parts[:-1]:
        if not isinstance(node.get(p), dict):
            if not create:
                return None, parts[-1]
            node[p] = {}
        node = node[p]
    return node, parts[-1]


def _ident(item):
    if isinstance(item, dict):
        return item.get("id") or (tuple(item.get("techs") or ()) if "techs" in item else None)
    return item


def _done(item, done):
    if isinstance(item, str):
        return item in done
    if isinstance(item, dict):
        if item.get("id") in done:
            return True
        techs = item.get("techs")
        return isinstance(techs, list) and bool(techs) and all(t in done for t in techs)
    return False


def _apply_op(out, op, i, done, next_id):
    """Apply one op to `out` in place; raises PatchError with the reason it cannot."""
    node, last = _get(out, op["key"], create=op["op"] in ("set", "add", "extend"))
    if node is None:
        raise PatchError("ops[%d]: %s has no parent object in the plan" % (i, op["key"]))
    kind = op["op"]
    if kind == "set":
        value = copy.deepcopy(op["value"])
        carried = _carry_ids(node.get(last), value, op["key"])
        node[last] = carried + value if carried else value
        return [x["id"] for x in carried]
    current = node.get(last)
    if current is None:
        current = node[last] = []
    if not isinstance(current, list):
        raise PatchError("ops[%d]: %s is not a list" % (i, op["key"]))
    if kind == "extend":
        have = {_ident(x) for x in current}
        for item in op["items"]:
            if _ident(item) not in have or _ident(item) is None:
                current.append(copy.deepcopy(item))
                have.add(_ident(item))
    elif kind == "replace_tail":
        kept = [x for x in current if _done(x, done)]
        have = {_ident(x) for x in kept}
        node[last] = kept + [copy.deepcopy(x) for x in op["items"] if _ident(x) not in have]
    elif kind == "add":
        item = copy.deepcopy(op["item"])
        if op["key"] in ID_KEYS:
            item.setdefault("id", next_id(op["key"]))
        if item.get("id") and any(isinstance(x, dict) and x.get("id") == item["id"] for x in current):
            raise PatchError("ops[%d]: id %s is already in %s" % (i, item["id"], op["key"]))
        current.append(item)
    elif kind == "remove":
        hit = [x for x in current if isinstance(x, dict) and x.get("id") == op["id"]]
        if not hit:
            known = [x.get("id") for x in current if isinstance(x, dict) and x.get("id")]
            raise PatchError("ops[%d]: no %s item with id %s%s" % (
                i, op["key"], op["id"], " (ids there: %s)" % ", ".join(map(str, known[:12])) if known else
                " (its items carry no ids: use replace_tail or set)"))
        if _done(hit[0], done):
            raise PatchError("ops[%d]: %s is done; a done item stays in the plan" % (i, op["id"]))
        current.remove(hit[0])


# THE MERGE KEEPS ITEM IDS (CAMP39 389ab5cb, AU9 F4: three of four model proposals to aim the war at France were
# refused because a `set` of goals, operations or phases left out ids the executor keys its memory on; the model
# was asked to repeat every old item it did not mean to change). A `set` of a top-level list of id'd items carries
# the items whose ids the new list leaves out, in their order, ahead of the new ones; an item goes only by an
# explicit `remove` op. research_path is a plain order and is replaced whole.
CARRY_EXEMPT = ("research_path",)


def _carry_ids(current, value, key):
    if "." in key or key in CARRY_EXEMPT or not isinstance(current, list) or not isinstance(value, list):
        return []
    new_ids = {x.get("id") for x in value if isinstance(x, dict) and x.get("id")}
    return [copy.deepcopy(x) for x in current if isinstance(x, dict) and x.get("id") and x["id"] not in new_ids]


def _id_maker(new_id):
    counter = [0]

    def next_id(key):
        counter[0] += 1
        return new_id(key, counter[0]) if new_id else "%s_u%d" % (key.split(".")[-1], counter[0])
    return next_id


def apply(plan, patch, done=(), new_id=None, allowed=None):
    """A new plan with the patch's operations applied; raises PatchError with every reason it cannot."""
    patch = normalize(patch)
    errors = shape_errors(patch, allowed)
    if errors:
        raise PatchError("; ".join(errors))
    out = copy.deepcopy(plan)
    done = set(done)
    next_id = _id_maker(new_id)
    for i, op in enumerate(patch["ops"]):
        _apply_op(out, op, i, done, next_id)
    return out


def apply_each(plan, patch, done=(), new_id=None, allowed=None, check=None):
    """Per operation (stream 2: 23 whole patches died at the gates for a few bad fields): (new plan, results). Each
    op is applied on its own on top of the ops accepted before it; an op whose shape is wrong, that cannot apply, or
    that `check(plan_before, plan_after, op_patch)` refuses (a list of reasons) is left out with its reason, and the
    others go on. results: [{"i", "op", "key", "ok", "why"}] in the patch's order."""
    patch = normalize(patch)
    out = copy.deepcopy(plan)
    if not isinstance(patch, dict) or not isinstance(patch.get("ops"), list):
        return out, [{"i": None, "op": None, "key": None, "ok": False,
                      "why": "a patch is an object with an ops list"}]
    done = set(done)
    next_id = _id_maker(new_id)
    escalated, reason = bool(patch.get("escalated")), patch.get("reason")
    results = []
    for i, op in enumerate(patch["ops"]):
        row = {"i": i, "op": op.get("op") if isinstance(op, dict) else None,
               "key": op.get("key") if isinstance(op, dict) else None, "ok": False, "why": None}
        results.append(row)
        errs = op_errors(op, i, escalated, reason, allowed)
        if errs:
            row["why"] = "; ".join(errs)
            continue
        trial = dict(out)                        # only the op's top-level key is copied: plans run to 1 MB
        root = _root(op["key"])
        if root in trial:
            trial[root] = copy.deepcopy(trial[root])
        try:
            carried = _apply_op(trial, op, i, done, next_id)
        except PatchError as exc:
            row["why"] = str(exc)
            continue
        if carried:
            row["carried_ids"] = carried
        if check is not None:
            sub = {"ops": [op], "escalated": escalated, "reason": reason, "summary": patch.get("summary"),
                   "misfits": patch.get("misfits") or []}
            errs = check(out, trial, sub)
            if errs:
                row["why"] = "ops[%d]: %s" % (i, "; ".join(errs[:4]))
                continue
        row["ok"] = True
        out = trial
    return out, results


def accepted(patch, results):
    """The patch with only the ops `results` accepted (for the journal and applied.json)."""
    patch = normalize(patch)
    keep = {r["i"] for r in results if r.get("ok")}
    return dict(patch, ops=[op for i, op in enumerate(patch.get("ops") or []) if i in keep])


def touched(patch):
    """The top-level keys a patch changes."""
    return sorted({_root(op["key"]) for op in patch.get("ops") or [] if isinstance(op, dict) and op.get("key")})


def merge(patches, summary=None):
    """One patch from several (the triggers of one update), in order."""
    ops, reasons, escalated = [], [], False
    for p in patches:
        if p:
            ops += p.get("ops") or []
            if p.get("reason"):
                reasons.append(p["reason"])
            escalated = escalated or bool(p.get("escalated"))
    return {"ops": ops, "reason": "; ".join(reasons), "escalated": escalated,
            "summary": summary or "; ".join(p.get("summary", "") for p in patches if p and p.get("summary"))}
