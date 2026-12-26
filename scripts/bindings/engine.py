"""Load binding ids (hand-written groups and generated families), resolve them on one image, give verdicts.

Verdicts (per id):
  pinned     every anchor that found something agrees on exactly one value, and every pin holds
  unpinned   one value, but a pin failed, a dependency is not pinned, or the id has no pin: not trusted
  ambiguous  more than one candidate, or anchors disagree
  missing    no candidate, a dependency is missing or ambiguous, or the id waits for stage 2
A tool is supported on a build only when every id it needs is pinned (fail closed).
"""
import copy
import json
import os
import re

from command_paths import command_anchor
from anchors import Missing, Resolver, STAGE2, h


def _load(path):
    with open(path) as f:
        return json.load(f)

SCHEMA_IDS = "hoi4-bindings-ids/1"
SCHEMA_FAMILY = "hoi4-bindings-family/1"
KINDS = ("vtable", "function", "global", "slot", "field", "type_id")
VALUE_KINDS = ("slot", "field", "type_id")   # resolved numbers, not addresses
_REF_KEYS = ("vtable", "function", "target", "global", "after", "value_of", "exclude_slots_of", "id", "slot", "value")
_REF_LIST_KEYS = ("functions", "vtables", "callees", "exclude", "slots")


# -- loading ----------------------------------------------------------------------------------------------------------
def _get(member, path):
    cur = member
    for part in path.split("."):
        if not isinstance(cur, dict) or part not in cur:
            return None
        cur = cur[part]
    return cur


def _subst(obj, member):
    if isinstance(obj, str):
        m = re.fullmatch(r"\{=([A-Za-z0-9_.]+)\}", obj)
        if m:
            return copy.deepcopy(_get(member, m.group(1)))
        return re.sub(r"\{([A-Za-z0-9_.]+)\}", lambda mm: str(_get(member, mm.group(1))), obj)
    if isinstance(obj, list):
        return [_subst(x, member) for x in obj]
    if isinstance(obj, dict):
        return {k: _subst(v, member) for k, v in obj.items()}
    return obj


def _when(cond, member):
    if not cond:
        return True
    if cond.startswith("!"):
        return not _when(cond[1:], member)
    if "=" in cond:
        k, v = cond.split("=", 1)
        return str(_get(member, k)) == v
    return bool(_get(member, cond))


def expand_family(fam, members):
    out = []
    for mem in members:
        for t in fam["templates"]:
            if not _when(t.get("when"), mem):
                continue
            t2 = {k: v for k, v in t.items() if k not in ("when", "pins_if", "anchors_if")}
            b = _subst(t2, mem)
            for key, field in (("pins_if", "pins"), ("anchors_if", "anchors")):
                for cond, extra in (t.get(key) or {}).items():
                    if _when(cond, mem):
                        b[field] = b.get(field, []) + _subst(extra, mem)
            b["family"] = fam["family"]
            out.append(b)
    return out


def load_bindings(root):
    """All binding ids under native/bindings (ids/*.json and families/*.json with their members)."""
    out = []
    ids_dir = os.path.join(root, "ids")
    for fn in sorted(os.listdir(ids_dir)):
        if fn.endswith(".json"):
            d = _load(os.path.join(ids_dir, fn))
            assert d.get("schema") == SCHEMA_IDS, fn
            for b in d["bindings"]:
                b = dict(b)
                b["group"] = d["group"]
                out.append(b)
    fam_dir = os.path.join(root, "families")
    for fn in sorted(os.listdir(fam_dir)):
        if fn.endswith(".json"):
            fam = _load(os.path.join(fam_dir, fn))
            assert fam.get("schema") == SCHEMA_FAMILY, fn
            mem = _load(os.path.join(root, fam["members"]))["members"]
            for b in expand_family(fam, mem):
                b["group"] = fam["family"]
                out.append(b)
    lt_path = os.path.join(root, "members", "layout_tools.json")
    if os.path.exists(lt_path):
        lt = _load(lt_path)["members"]
        for b in out:
            key = (b.get("legacy") or {}).get("layout_key")
            if key and key in lt:
                b["tools"] = sorted(set(t for t in b.get("tools", []) if not t.startswith("layout:")) | set(lt[key]))
    for b in out:
        b["depends_on"] = sorted(set(b.get("depends_on", [])) | deps_of(b))
    return out


def deps_of(b, fmt=None):
    """Ids named by the anchors and pins of b (with fmt: only those that apply to that image format)."""
    ids = set()
    for item in list(b.get("anchors", [])) + list(b.get("pins", [])):
        if fmt is not None and not applies(item, fmt):
            continue
        for k in _REF_KEYS:
            v = item.get(k)
            if isinstance(v, str) and not v.startswith("0x") and "." in v and not (k == "value" and item["kind"] == "range"):
                ids.add(v)
        for k in _REF_LIST_KEYS:
            for v in item.get(k, []) or []:
                if isinstance(v, str) and "." in v:
                    ids.add(v)
        for k in ("references_id", "tail_jumps_to", "calls_id", "is_id"):
            v = (item.get("filter") or {}).get(k)
            if isinstance(v, str):
                ids.add(v)
    ids.discard(b["id"])
    return ids


def check(bindings):
    """Static checks of the id set: unique ids, known kinds, at least one anchor and one pin, dependencies exist,
    no cycles. Returns a list of problems."""
    problems = []
    seen = {}
    for b in bindings:
        if b["id"] in seen:
            problems.append("duplicate id %s" % b["id"])
        seen[b["id"]] = b
        if b.get("kind") not in KINDS:
            problems.append("%s: unknown kind %r" % (b["id"], b.get("kind")))
        if not b.get("anchors"):
            problems.append("%s: no anchor" % b["id"])
        if not b.get("pins"):
            problems.append("%s: no pin" % b["id"])
        for a in b.get("anchors", []):
            if b.get("kind") in ("slot", "field") and a["kind"] in ("slot",):
                problems.append("%s: a slot id must be resolved, not read from another slot" % b["id"])
    for b in bindings:
        for d in b["depends_on"]:
            if d not in seen:
                problems.append("%s: depends on unknown id %s" % (b["id"], d))
    try:
        order(bindings)
    except ValueError as e:
        problems.append(str(e))
    return problems


def order(bindings):
    by = {b["id"]: b for b in bindings}
    state, out = {}, []

    def visit(i, stack):
        if state.get(i) == 2:
            return
        if state.get(i) == 1:
            raise ValueError("dependency cycle: " + " -> ".join(stack + [i]))
        state[i] = 1
        for d in by[i]["depends_on"]:
            if d in by:
                visit(d, stack + [i])
        state[i] = 2
        out.append(by[i])

    for b in bindings:
        visit(b["id"], [])
    return out


# -- resolving --------------------------------------------------------------------------------------------------------
def resolve_all(bindings, img, ix, stage2_answers=None):
    R = Resolver(img, ix)
    results = {}
    stage2_answers = stage2_answers or {}
    for b in order(bindings):
        results[b["id"]] = resolve_one(R, b, results, stage2_answers.get(b["id"]))
    return results


def _fmt(kind, v):
    return h(v) if kind not in ("type_id",) else str(v)


def applies(item, fmt):
    """An anchor, pin or id with "formats" (macho, elf, pe) applies only to images of those formats."""
    f = item.get("formats")
    return not f or fmt in f


def resolve_one(R, b, results, stage2=None):
    # Inlining can change the callable contract. Select only on exact build
    # identity. Variants reuse the original dependency graph.
    variant = b.get("build_variants", {}).get(getattr(R.img, "uuid", None))
    if variant:
        b = dict(b, **variant)
    bid, kind = b["id"], b["kind"]
    fmt = getattr(R.img, "format", "macho")
    if not applies(b, fmt):
        return {"verdict": "not_applicable", "evidence": "this id exists only on %s images" % "/".join(b["formats"])}
    live = deps_of(b, fmt) | (set(b["depends_on"]) - deps_of(b))  # written deps always count
    dep_bad = [d for d in b["depends_on"] if d in live and results.get(d, {}).get("verdict") in ("missing", "ambiguous", "not_applicable")]
    if dep_bad:
        return {"verdict": "missing", "evidence": "dependency not resolved: " + ", ".join(dep_bad)}
    dep_weak = [d for d in b["depends_on"] if d in live and results.get(d, {}).get("verdict") == "unpinned"]
    sets, notes, waits = [], [], False
    path = command_anchor(R, b, results) if fmt == "macho" and bid.startswith("cmd.") else None
    metadata = {}
    if path:
        candidates, label, metadata = path
        notes.append(label + ": " + (",".join(map(h, candidates)) or "none"))
        if not candidates:
            return {"verdict": "missing", "evidence": notes[-1]}
        sets.append(candidates)
    for a in (b["anchors"] if not path or bid.endswith(".factory") else []):
        if not applies(a, fmt):
            continue
        try:
            c = R.anchor(a)
        except Missing as e:
            if str(e) == STAGE2:
                waits = True
                continue
            return {"verdict": "missing", "evidence": "dependency not resolved: %s" % e}
        desc = _anchor_desc(a)
        if not c:
            notes.append("%s: none" % desc)
            continue
        notes.append("%s: %s" % (desc, ",".join(_fmt(kind, x) for x in c[:4]) + (" (+%d)" % (len(c) - 4) if len(c) > 4 else "")))
        sets.append(c)
    if stage2:
        c = [int(x, 16) if isinstance(x, str) else x for x in stage2]
        notes.append("stage2 gives %s" % ",".join(_fmt(kind, x) for x in c))
        sets.append(c)
    if not sets:
        r = {"verdict": "missing", "evidence": "; ".join(notes) or "no anchor found anything"}
        if waits:
            r["waits"] = "stage2"
        return r
    common = set(sets[0]).intersection(*map(set, sets[1:]))
    if len(common) != 1:
        if len(sets) > 1 and not common:
            return {"verdict": "ambiguous", "evidence": "anchors disagree; " + "; ".join(notes)}
        return {"verdict": "ambiguous", "evidence": "%d candidates; " % len(common) + "; ".join(notes),
                "candidates": [_fmt(kind, x) for x in sorted(common)[:8]]}
    v = common.pop()
    R.values[bid] = v
    failed, ok, na = [], [], []
    for p in b.get("pins", []):
        # The inline contract names the auth function. The former getter's
        # size bound applies to its read sequence, not the enclosing function.
        if "inline" in metadata and bid.endswith(".owner") and p["kind"] == "max_size":
            length = metadata["inline"]["owner_bytes"]
            (ok if length <= p["bytes"] else failed).append("owner_bytes:%d<=%d" % (length, p["bytes"]))
            continue
        if not applies(p, fmt):
            continue
        try:
            good = R.pin(p, v)
        except Missing as e:
            good = False
            p = dict(p, missing=str(e))
        if good is None:
            na.append(_pin_desc(p))
            continue
        (ok if good else failed).append(_pin_desc(p))
    r = {"value": _fmt(kind, v)}
    if failed:
        r["verdict"] = "unpinned"
        r["evidence"] = "pin failed: %s; held: %s; %s" % (", ".join(failed), ", ".join(ok) or "-", "; ".join(notes))
    elif not ok:
        r["verdict"] = "unpinned"
        r["evidence"] = "no pin; " + "; ".join(notes)
    elif dep_weak:
        r["verdict"] = "unpinned"
        r["evidence"] = "depends on unpinned %s; pins %s; %s" % (", ".join(dep_weak), ", ".join(ok), "; ".join(notes))
    else:
        r["verdict"] = "pinned"
        r["evidence"] = "; ".join(notes) + "; pins " + ", ".join(ok)
    if kind not in VALUE_KINDS:
        r["offset"] = h(v - R.img.base)
    c = contract_for(b, fmt)
    if c:
        r["contract"] = c
    r.update(metadata)
    return r


CONTRACTS = {
    "inline_auth_resolver": "authorization function containing the lookup and optional typed cast",
    "inline_auth_owner": "authorization function containing the owner load and sender control check",
    "action_default": "default action constructor without sender, receiver or date arguments",
    "action_raw_date": "action constructor taking a scalar date in the indicated register",
    "embedded_trigger": "function(option + trigger offset, scope) after checking the optional flag",
    "direct_constructor": "answer constructor itself, called directly",
    "inline_close": "event update containing the close check, no standalone close function",
    "object_or_null": "function(handle) -> the object of the class, or null (a typed resolver)",
    "is_live_bool": "function(handle) -> whether the handle is a live object of the class; returns no object",
    "owner_of_object": "function(object) -> the owning country of the object",
    "sender_controls_check": "function(command, reference, sender) -> whether the sender controls the referenced object",
    "type_id_constant": "a constant command type id (number)",
    "vtable_slot_offset": "an offset inside a vtable (number)",
}


def contract_for(b, fmt):
    """The calling contract of id b on images of format fmt ("contract": {"<format>" | "default": name}), or None.
    Consumers (the module generator, a runtime adapter) must refuse an id whose contract is not the one they call."""
    c = b.get("contract")
    if not c:
        return None
    return c.get(fmt) or c.get("default")


def require_contract(result, accepted):
    """None when the result is usable by a consumer that calls one of the accepted contracts, else the reason."""
    c = result.get("contract")
    if c is None or c in accepted:
        return None
    return "contract %s, consumer calls %s" % (c, "/".join(sorted(accepted)))


def _anchor_desc(a):
    k = a["kind"]
    if k in ("rtti", "typeinfo", "symbol"):
        return "%s %s%s%s" % (k, a["name"], " ott %d" % a["offset_to_top"] if a.get("offset_to_top") else "",
                               " base %s" % "/".join(a["base_path"]) if a.get("base_path") else "")
    if k in ("string_ref", "near_string", "pointer_beside_string"):
        return "%s %r" % (k, a["text"][:40])
    keys = [x for x in ("function", "vtable", "target", "global", "functions", "vtables", "callees", "slot", "nth",
                        "after", "pick") if x in a]
    return k + "(" + ",".join("%s=%s" % (x, a[x]) for x in keys) + ")"


def _pin_desc(p):
    k = p["kind"]
    extra = [str(p[x]) for x in ("name", "target", "function", "vtable", "id", "text", "section", "bytes") if x in p]
    s = k + (":" + ":".join(extra) if extra else "")
    if p.get("missing"):
        s += "(needs %s)" % p["missing"]
    return s


def tools_of(bindings, results):
    need = {}
    for b in bindings:
        for t in b.get("tools", []) or []:
            need.setdefault(t, []).append(b["id"])
    out = {}
    for t, ids in sorted(need.items()):
        bad = [i for i in ids if results[i]["verdict"] not in ("pinned", "not_applicable")]
        out[t] = {"supported": not bad, "ids": len(ids), "not_pinned": bad}
    return out
