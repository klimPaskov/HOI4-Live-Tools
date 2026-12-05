"""The reviewer's patch: rows of the plan's keyed lists changed, added or removed, and keys of a few plan sections set.

    {"base_version": 2,
     "operation": "op_france",                       # the operation the patch answers (or null)
     "reasoning": ["first line", "second line"],     # exactly two short lines
     "expect": {"by_days": 12,                       # game days after it lands
                "operation": "op_france",
                "progress_at_least": 0.15,           # any of: progress_at_least, lag_days_at_most,
                "verdict_not": "failing"},           #   verdict_not (the operational judge's readings),
                                                     #   quiet (no new request, wake or missed checkpoint on the
                                                     #   same subject before by_days)
     "rows": [{"list": "operations", "op": "change", "id": "op_france",
               "set": {"offensive.target_line": [16, 29], "stall_days": 10}},   # dotted keys inside the row
              {"list": "contingencies", "op": "add", "row": {"id": "C_new", ...}},
              {"list": "checkpoints", "op": "remove", "id": "cp_x"},
              {"list": "production", "op": "change", "key": {"equipment": "motorized_equipment_1",
                                                              "from": "1936.9.1"}, "set": {"factories": 3}},
              {"section": "stockpile_targets", "op": "set", "set": {"motorized_equipment": 15}}]}

THE DECLARED SET (what a campaign review may change, and why):
  ROW_KEYS   lists whose rows the executor keys its memory on, each with the fields that name a row:
             - the strategy rows (operations, checkpoints, contingencies, phases, horizons, invasions, hold_targets,
               objectives; PR #602): how and when the war is fought, judged by the operational judge;
             - the rows the 18 revision requests of pr193a/pr193b named (builder 264): production lines
               (equipment + from), training (template), construction_plan, army_layout and army_group (the
               layout the war lane fills), designs (a line needs a design), mio (organisation + line);
  SECTIONS   objects whose keys are amounts or choices the executor reads every tick and the requests named:
             stockpile_targets (cover floors), resource_sources (trade partners), special_projects, intelligence.
  Never: the goal and goals (what winning is), constraints and the play mode (the rules), war.enemies and
  diplomacy (who is fought: strategy owned by the strategist and the owner), _meta, speed, and every other key.
Ids and keys stay stable (as `hoi4_plan op:set` requires): a change never sets a key field, an added row has a new
key, a removed row must exist. The inverse of an applied patch restores each touched row and section key exactly
(`inverse`), so a rollback undoes this patch only, whatever else changed in the plan since.
"""

import copy
import json

ROW_KEYS = {
    "operations": ("id",), "checkpoints": ("id",), "contingencies": ("id",), "phases": ("id",),
    "horizons": ("id",), "invasions": ("id",), "hold_targets": ("id",), "objectives": ("id",),
    "production": ("equipment", "from"), "training": ("template",), "construction_plan": ("id",),
    "army_layout": ("id",), "army_group": ("id",), "designs": ("id",), "mio": ("organisation", "line"),
}
ROW_LISTS = tuple(ROW_KEYS)
SECTIONS = ("stockpile_targets", "resource_sources", "special_projects", "intelligence")
OPS = ("change", "add", "remove")
EXPECT_KEYS = ("progress_at_least", "lag_days_at_most", "verdict_not", "quiet")


class RowError(ValueError):
    pass


def ident(lst, r):
    """The row's name in its list: the id (a string) for id lists, else {key field: value}; None when missing."""
    fields = ROW_KEYS.get(lst) or ("id",)
    if fields == ("id",):
        v = r.get("id") if isinstance(r, dict) else None
        return v if isinstance(v, str) else None
    k = r.get("key") if isinstance(r, dict) else None
    if isinstance(k, dict) and all(f in k for f in fields) and set(k) <= set(fields):
        return {f: k.get(f) for f in fields}
    return None


def row_ident(lst, row):
    """The name of a plan row (or an added row) in its list."""
    fields = ROW_KEYS.get(lst) or ("id",)
    if fields == ("id",):
        return row.get("id") if isinstance(row, dict) else None
    return {f: row.get(f) for f in fields} if isinstance(row, dict) else None


def _name(rid):
    return rid if isinstance(rid, str) else json.dumps(rid, sort_keys=True, ensure_ascii=False)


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
        if isinstance(r, dict) and "section" in r:
            if r.get("section") not in SECTIONS:
                out.append("rows[%d]: section %r is not one a review may change (%s)"
                           % (i, r.get("section"), ", ".join(SECTIONS)))
            if r.get("op") != "set" or not isinstance(r.get("set"), dict) or not r["set"]:
                out.append("rows[%d]: a section takes op set with set {dotted key: value}" % i)
            continue
        if not isinstance(r, dict) or r.get("op") not in OPS:
            out.append("rows[%d]: op is one of %s" % (i, "|".join(OPS)))
            continue
        lst = r.get("list")
        if lst not in ROW_KEYS:
            out.append("rows[%d]: list %r is not one a review may change (%s; sections: %s)"
                       % (i, lst, ", ".join(ROW_LISTS), ", ".join(SECTIONS)))
            continue
        fields = ROW_KEYS[lst]
        if r["op"] in ("change", "remove") and ident(lst, r) is None:
            need = "id" if fields == ("id",) else "key {%s}" % ", ".join(fields)
            out.append("rows[%d]: %s rows are named by %s" % (i, lst, need))
        if r["op"] == "change":
            s = r.get("set")
            if not isinstance(s, dict) or not s:
                out.append("rows[%d]: change needs set {dotted key: value}" % i)
            elif any(k.split(".")[0] in fields for k in s):
                out.append("rows[%d]: ids stay stable: a change may not set %s" % (i, "/".join(fields)))
        if r["op"] == "add":
            row = r.get("row")
            if not isinstance(row, dict) or (fields == ("id",) and not isinstance(row.get("id"), str)) \
                    or (fields != ("id",) and fields[0] not in row):
                out.append("rows[%d]: add needs row with a new %s" % (i, "/".join(fields)))
    return out


def _find(lst_name, items, rid):
    for i, x in enumerate(items):
        if isinstance(x, dict) and row_ident(lst_name, x) == rid:
            return i
    return -1


def _get_dotted(node, dotted):
    for p in dotted.split("."):
        if not isinstance(node, dict) or p not in node:
            return None
        node = node[p]
    return copy.deepcopy(node)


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
    """[(list or "section:<name>.<dotted key>", name)] the patch touches."""
    out = []
    for r in patch.get("rows") or []:
        if "section" in r:
            for k in r.get("set") or {}:
                out.append(("section:%s" % r.get("section"), k))
            continue
        lst = r.get("list")
        rid = row_ident(lst, r.get("row")) if r.get("op") == "add" else ident(lst, r)
        out.append((lst, rid))
    return out


def rows_of(plan, keys):
    """{(list, name as text): the row (or section value) or None} for the keys."""
    out = {}
    for lst, rid in keys:
        if str(lst).startswith("section:"):
            out[(lst, _name(rid))] = _get_dotted(plan.get(lst.split(":", 1)[1]), rid)
            continue
        items = plan.get(lst) if isinstance(plan.get(lst), list) else []
        i = _find(lst, items, rid)
        out[(lst, _name(rid))] = copy.deepcopy(items[i]) if i >= 0 else None
    return out


def apply(plan, patch):
    """A new plan with the patch's rows applied; RowError with every reason it cannot."""
    errors = shape_errors(patch)
    if errors:
        raise RowError("; ".join(errors))
    out = copy.deepcopy(plan)
    for i, r in enumerate(patch["rows"]):
        if "section" in r:
            sec = out.setdefault(r["section"], {})
            if not isinstance(sec, dict):
                raise RowError("rows[%d]: %s is not an object in the plan" % (i, r["section"]))
            for k, v in r["set"].items():
                _set_dotted(sec, k, v)
            continue
        lst = out.setdefault(r["list"], [])
        if not isinstance(lst, list):
            raise RowError("rows[%d]: %s is not a list in the plan" % (i, r["list"]))
        if r["op"] == "add":
            rid = row_ident(r["list"], r["row"])
            if _find(r["list"], lst, rid) >= 0:
                raise RowError("rows[%d]: %s is already in %s (ids stay stable: change it instead)"
                               % (i, _name(rid), r["list"]))
            pos = r.get("at")
            row = copy.deepcopy(r["row"])
            if isinstance(pos, int) and 0 <= pos <= len(lst):
                lst.insert(pos, row)
            else:
                lst.append(row)
            continue
        rid = ident(r["list"], r)
        j = _find(r["list"], lst, rid)
        if j < 0:
            raise RowError("rows[%d]: no %s row %s" % (i, r["list"], _name(rid)))
        if r["op"] == "remove":
            lst.pop(j)
        else:
            for k, v in r["set"].items():
                _set_dotted(lst[j], k, v)
            if row_ident(r["list"], lst[j]) != rid:
                raise RowError("rows[%d]: the change moved the id" % i)
    return out


def inverse(before, patch):
    """The rows that undo `patch` on any later plan: each touched row restored to `before`'s copy."""
    rows = []
    for r in patch.get("rows") or []:
        if "section" in r:
            sec = before.get(r["section"])
            rows.append({"section": r["section"], "op": "restore",
                         "old": {k: _get_dotted(sec, k) for k in r.get("set") or {}}})
            continue
        lst = r["list"]
        rid = row_ident(lst, r.get("row")) if r.get("op") == "add" else ident(lst, r)
        items = before.get(lst) if isinstance(before.get(lst), list) else []
        j = _find(lst, items, rid)
        if j < 0:
            rows.append({"list": lst, "op": "remove", "rid": rid})
        else:
            rows.append({"list": lst, "op": "restore", "rid": rid, "row": copy.deepcopy(items[j]), "at": j})
    return rows


def apply_inverse(plan, rows):
    """Apply `inverse` rows (restore = put the old row back by its name, re-adding it at its place if it is gone)."""
    out = copy.deepcopy(plan)
    for r in rows:
        if "section" in r:
            sec = out.setdefault(r["section"], {})
            for k, v in (r.get("old") or {}).items():
                _set_dotted(sec, k, v)
            continue
        lst = out.setdefault(r["list"], [])
        rid = r.get("rid", r.get("id"))
        j = _find(r["list"], lst, rid)
        if r["op"] == "remove":
            if j >= 0:
                lst.pop(j)
        elif j >= 0:
            lst[j] = copy.deepcopy(r["row"])
        else:
            at = r.get("at", len(lst))
            lst.insert(min(max(at, 0), len(lst)), copy.deepcopy(r["row"]))
    return out
