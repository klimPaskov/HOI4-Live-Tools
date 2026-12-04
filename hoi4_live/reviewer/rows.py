"""The reviewer's patch: rows of the plan's id-keyed lists, changed, added or removed by id.

    {"base_version": 2,
     "operation": "op_france",                       # the operation the patch answers (or null)
     "reasoning": ["first line", "second line"],     # exactly two short lines
     "expect": {"by_days": 12,                       # game days after it lands
                "operation": "op_france",
                "progress_at_least": 0.15,           # any of: progress_at_least, lag_days_at_most,
                "verdict_not": "failing"},           #         verdict_not (the operational judge's readings)
     "rows": [{"list": "operations", "op": "change", "id": "op_france",
               "set": {"offensive.target_line": [16, 29], "stall_days": 10}},   # dotted keys inside the row
              {"list": "contingencies", "op": "add", "row": {"id": "C_new", ...}},
              {"list": "checkpoints", "op": "remove", "id": "cp_x"}]}

Ids stay stable (as `hoi4_plan op:set` requires): a change never sets `id`, an added row has a new id, a removed
row must exist. The inverse of an applied patch restores each touched row exactly (`inverse`), so a rollback
undoes this patch only, whatever else changed in the plan since.
"""

import copy

# The plan's lists whose rows carry an `id` the executor keys its memory on, and which a campaign review may touch.
ROW_LISTS = ("operations", "checkpoints", "contingencies", "phases", "horizons", "invasions", "hold_targets",
             "objectives")
OPS = ("change", "add", "remove")
EXPECT_KEYS = ("progress_at_least", "lag_days_at_most", "verdict_not")


class RowError(ValueError):
    pass


def shape_errors(patch):
    """Why the patch's shape is refused ([] when it is fine)."""
    if not isinstance(patch, dict):
        return ["a patch is a JSON object"]
    out = []
    reasoning = patch.get("reasoning")
    if not (isinstance(reasoning, list) and len(reasoning) == 2 and all(isinstance(x, str) and x.strip()
                                                                        for x in reasoning)):
        out.append("reasoning: exactly two non-empty lines")
    exp = patch.get("expect")
    if not isinstance(exp, dict) or not isinstance(exp.get("by_days"), (int, float)) or exp["by_days"] <= 0:
        out.append("expect: needs by_days (game days > 0)")
    elif not any(k in exp for k in EXPECT_KEYS):
        out.append("expect: needs one observable of %s" % ", ".join(EXPECT_KEYS))
    rows = patch.get("rows")
    if not isinstance(rows, list) or not rows:
        out.append("rows: a non-empty list")
        return out
    for i, r in enumerate(rows):
        if not isinstance(r, dict) or r.get("op") not in OPS:
            out.append("rows[%d]: op is one of %s" % (i, "|".join(OPS)))
            continue
        if r.get("list") not in ROW_LISTS:
            out.append("rows[%d]: list %r is not one a review may change (%s)" % (i, r.get("list"), ", ".join(ROW_LISTS)))
        if r["op"] in ("change", "remove") and not isinstance(r.get("id"), str):
            out.append("rows[%d]: %s needs id" % (i, r["op"]))
        if r["op"] == "change":
            s = r.get("set")
            if not isinstance(s, dict) or not s:
                out.append("rows[%d]: change needs set {dotted key: value}" % i)
            elif any(k == "id" or k.startswith("id.") for k in s):
                out.append("rows[%d]: ids stay stable: a change may not set id" % i)
        if r["op"] == "add" and not (isinstance(r.get("row"), dict) and isinstance(r["row"].get("id"), str)):
            out.append("rows[%d]: add needs row with a new id" % i)
    return out


def _find(lst, rid):
    for i, x in enumerate(lst):
        if isinstance(x, dict) and x.get("id") == rid:
            return i
    return -1


def _set_dotted(row, dotted, value):
    parts = dotted.split(".")
    node = row
    for p in parts[:-1]:
        if not isinstance(node.get(p), dict):
            node[p] = {}
        node = node[p]
    if value is None:
        node.pop(parts[-1], None)
    else:
        node[parts[-1]] = copy.deepcopy(value)


def touched(patch):
    """[(list, id)] the patch touches."""
    out = []
    for r in patch.get("rows") or []:
        rid = r.get("id") if r.get("op") != "add" else (r.get("row") or {}).get("id")
        out.append((r.get("list"), rid))
    return out


def rows_of(plan, keys):
    """{(list, id): the row or None} for the keys."""
    out = {}
    for lst, rid in keys:
        items = plan.get(lst) if isinstance(plan.get(lst), list) else []
        i = _find(items, rid)
        out[(lst, rid)] = copy.deepcopy(items[i]) if i >= 0 else None
    return out


def apply(plan, patch):
    """A new plan with the patch's rows applied; RowError with every reason it cannot."""
    errors = shape_errors(patch)
    if errors:
        raise RowError("; ".join(errors))
    out = copy.deepcopy(plan)
    for i, r in enumerate(patch["rows"]):
        lst = out.setdefault(r["list"], [])
        if not isinstance(lst, list):
            raise RowError("rows[%d]: %s is not a list in the plan" % (i, r["list"]))
        if r["op"] == "add":
            if _find(lst, r["row"]["id"]) >= 0:
                raise RowError("rows[%d]: id %s is already in %s (ids stay stable: change it instead)"
                               % (i, r["row"]["id"], r["list"]))
            pos = r.get("at")
            row = copy.deepcopy(r["row"])
            if isinstance(pos, int) and 0 <= pos <= len(lst):
                lst.insert(pos, row)
            else:
                lst.append(row)
            continue
        j = _find(lst, r["id"])
        if j < 0:
            raise RowError("rows[%d]: no %s row with id %s" % (i, r["list"], r["id"]))
        if r["op"] == "remove":
            lst.pop(j)
        else:
            for k, v in r["set"].items():
                _set_dotted(lst[j], k, v)
            if lst[j].get("id") != r["id"]:
                raise RowError("rows[%d]: the change moved the id" % i)
    return out


def inverse(before, patch):
    """The rows that undo `patch` on any later plan: each touched row restored to `before`'s copy."""
    rows = []
    for (lst, rid), old in rows_of(before, touched(patch)).items():
        if old is None:
            rows.append({"list": lst, "op": "remove", "id": rid})
        else:
            items = before.get(lst) or []
            rows.append({"list": lst, "op": "restore", "id": rid, "row": old, "at": _find(items, rid)})
    return rows


def apply_inverse(plan, rows):
    """Apply `inverse` rows (restore = put the old row back by id, re-adding it at its place if it is gone)."""
    out = copy.deepcopy(plan)
    for r in rows:
        lst = out.setdefault(r["list"], [])
        j = _find(lst, r["id"])
        if r["op"] == "remove":
            if j >= 0:
                lst.pop(j)
        elif j >= 0:
            lst[j] = copy.deepcopy(r["row"])
        else:
            at = r.get("at", len(lst))
            lst.insert(min(max(at, 0), len(lst)), copy.deepcopy(r["row"]))
    return out
