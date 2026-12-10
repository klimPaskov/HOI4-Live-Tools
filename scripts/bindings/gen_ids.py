#!/usr/bin/env python3
"""Generate the member lists of the binding families from the repository sources and one accepted build.

usage: gen_ids.py --reference-binary <hoi4> --accepted <accepted.tsv> [--out native/bindings/members]

Sources: native/layouts (image keys, kinds, RTTI names, which source files use each key), inproc/core/cmd2.c (command
operation -> class) and an accepted table of the reference build (binding, address, verdict, evidence; private,
never committed). The generator LEARNS anchor parameters on the reference build (offset-to-top of a sub-object
vtable, the position of a resolver among the calls of the authorisation function, which constructor among the
functions that store a vtable, the action class a diplomatic constructor stores). It writes no address: the member
lists hold names, positions and counts only; values are always resolved again on every build.
"""
import argparse
import json
import os
import re
import sys


def _dump(obj, path, **kw):
    with open(path, "w") as f:
        json.dump(obj, f, **kw)


def _load(path):
    with open(path) as f:
        return json.load(f)

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import anchors as A  # noqa: E402
import index as I  # noqa: E402
import macho as M  # noqa: E402

ROOT = os.path.dirname(os.path.dirname(HERE))
COVERAGE = "native/layouts/macos-ED135FE5-CDA8-38E8-8835-3F7381B79974.coverage.json"
LAYOUT = "native/layouts/macos-B8BF4554-DC8D-3381-B277-9F4E6230CBA5.json"


def demangle(n):
    """RTTI name (Itanium <name>) -> dotted readable name: 8CAirWing -> CAirWing, N8NProject8CProgramE ->
    NProject.CProgram."""
    def one(s, i):
        j = i
        while s[j].isdigit():
            j += 1
        k = int(s[i:j])
        return s[j:j + k], j + k
    if n.startswith("N") and n.endswith("E"):
        parts, i = [], 1
        while i < len(n) - 1:
            p, i = one(n, i)
            parts.append(p)
        return ".".join(parts)
    p, _ = one(n, 0)
    return p


def mangle(c):
    return c if c.startswith("N") else "%d%s" % (len(c), c)


def load_accepted(path):
    rows = {}
    with open(path) as f:
        for line in f:
            r = line.rstrip("\n").split("\t")
            if len(r) < 3 or r[0] in ("binding", "id") or line.startswith("#"):
                continue
            if r[1] in ("", "-"):
                continue
            rows[r[0]] = (int(r[1], 16), r[2], r[3] if len(r) > 3 else "")
    return rows


def tool_of(use):
    if use.startswith("class "):
        return None
    return use.split(":")[0]


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--reference-binary", required=True)
    ap.add_argument("--accepted", required=True)
    ap.add_argument("--root", default=ROOT)
    ap.add_argument("--out", default=None)
    args = ap.parse_args()
    out = args.out or os.path.join(args.root, "native/bindings/members")
    os.makedirs(out, exist_ok=True)
    img = M.load(args.reference_binary)
    ix = I.ImageIndex(img)
    R = A.Resolver(img, ix)
    acc = load_accepted(args.accepted)
    cov = _load(os.path.join(args.root, COVERAGE))
    lay = _load(os.path.join(args.root, LAYOUT))["image"]
    base = img.base
    problems = []

    # -- image vtables ---------------------------------------------------------------------------------------------
    vts = []
    for key, e in sorted(cov["image"].items(), key=lambda kv: int(kv[0], 16)):
        if e["kind"] != "vtable" or not e.get("rtti"):
            continue
        v = lay.get(key)
        if v is None:
            problems.append("image %s has no reference value" % key)
            continue
        va = base + int(v, 16)
        ott = img.i64(va - 16)
        name = e["rtti"]
        cands = R.vtables_of(name, ott)
        if cands != [va]:
            problems.append("image %s %s: rtti/ott %d gives %s" % (key, name, ott, [hex(c) for c in cands]))
        path = None
        if ott != 0:
            paths = sorted((p for p, off in R.base_paths(name) if off == -ott), key=len)
            if not paths:
                problems.append("image %s %s: no base path at offset %d" % (key, name, -ott))
                continue
            path = paths[0]
            if R.vtables_of(name, R.offset_to_top({"name": name, "base_path": path})) != [va]:
                problems.append("image %s %s: base path does not give the vtable" % (key, name))
        ident = "vt." + demangle(name) + ("" if path is None else "@" + demangle(path[-1]))
        tools = sorted(set(t for t in (tool_of(u) for u in e.get("used", [])) if t))
        m = {"id": ident, "rtti": name, "layout_key": key, "tools": tools, "row": "img.%s.vt.%s" % (key, name)}
        if path:
            m["base_path"] = path
        vts.append(m)

    # -- command classes and operations --------------------------------------------------------------------------
    with open(os.path.join(args.root, "inproc/core/cmd2.c")) as f:
        src = f.read()
    op_class = dict(re.findall(r'\{"[a-z0-9_]+", "([a-z0-9_.]+)", "([CN][A-Za-z0-9_]+)"', src))
    classes = {}
    for rid, (val, _v, ev) in acc.items():
        m = re.match(r"cmd\.([CN][A-Za-z0-9_]+)\.vtable$", rid)
        if m:
            c = m.group(1)
            t = re.search(r"typeid:(\d+)", ev)
            classes[c] = {"class": c, "rtti": mangle(c), "type_id_known": int(t.group(1)) if t else None, "ops": []}
    # slots learned on the reference build (only to find the authorisation function here)
    answer_vt = R.vtables_of("25CSelectEventOptionCommand")[0]
    auth_fn = R.a_string_ref({"text": "option selected by a country the event is not pending for"})[0]
    auth_slot = [o for o, f in R.vtable_slots(answer_vt) if f == auth_fn][0]
    ops = []
    op_names = sorted(set(rid[4:].rsplit(".", 1)[0] for rid in acc
                          if re.match(r"cmd\.[a-z0-9_]+\.[a-z0-9_.]+\.(ctor|resolver|owner)$", rid)))
    for op in op_names:
        c = op_class.get(op, "CDiplomaticActionCommand" if op.startswith("diplomacy2.") else None)
        if c is None or c not in classes:
            problems.append("op %s: no class" % op)
            continue
        classes[c]["ops"].append(op)
        vt = R.vtables_of(mangle(c))[0]
        rec = {"op": op, "class": c}
        ctor = acc.get("cmd.%s.ctor" % op)
        if ctor:
            R.values["_vt"] = vt
            refs = R.a_referrers({"target": "_vt", "exclude_slots_of": "_vt"})
            if ctor[0] in refs:
                rec["ctor"] = {"mode": "own", "index": refs.index(ctor[0]), "count": len(refs)}
            else:
                act = None
                for _s, t in ix.rip_targets_in(ctor[0]):
                    if img.is_data(t) and img.i64(t - 16) == 0:
                        n = R.vtable_typeinfo_name(t)
                        if n and n.endswith("Action") and R.vtables_of(n) == [t]:
                            act = (n, t)
                            break
                if act is None:
                    problems.append("op %s: ctor without own or action vtable" % op)
                else:
                    R.values["_av"] = act[1]
                    refs = R.a_referrers({"target": "_av", "exclude_slots_of": "_av"})
                    rec["ctor"] = {"mode": "action", "action_rtti": act[0], "index": refs.index(ctor[0]),
                                   "count": len(refs)}
        res = acc.get("cmd.%s.resolver" % op)
        own = acc.get("cmd.%s.owner" % op)
        if res:
            fa = img.u64(vt + auth_slot)
            calls = ix.calls_in(fa, ("call", "jmp"))
            if res[0] not in calls:
                problems.append("op %s: resolver not called by the auth slot" % op)
            else:
                n = calls.index(res[0])
                rec["resolver"] = {"nth": n,
                                   "typed": R.p_references_typeinfo({"name": "16CReferenceObject"}, res[0])}
                tis = [R.typeinfo_name(t) for _s, t in ix.rip_targets_in(res[0]) if img.is_data(t)]
                tis = [t for t in dict.fromkeys(tis) if t and t != "16CReferenceObject" and R.typeinfos(t)]
                if rec["resolver"]["typed"] and len(tis) == 1:
                    rec["resolver"]["target"] = tis[0]  # the class the resolver casts to
                if own:
                    after = calls[n + 1:]
                    if not after or after[0] != own[0]:
                        problems.append("op %s: owner is not the call after the resolver" % op)
                    else:
                        rec["owner"] = {"size_max": 2 << (ix.function_end(own[0]) - own[0] - 1).bit_length()}
        ops.append(rec)
    # classes added to the members file by hand (not in the accepted table) are kept, unchanged
    prev = os.path.join(out, "command_classes.json")
    if os.path.exists(prev):
        for c in _load(prev).get("members", []):
            if c["class"] not in classes:
                classes[c["class"]] = dict(c, keep=True)
    for c in classes.values():
        if c.pop("keep", False):
            continue
        c["tools"] = ["command:" + o for o in sorted(c["ops"])] or ["command-class:" + c["class"]]
    _dump({"schema": "hoi4-bindings-members/1", "family": "image_vtable",
               "generated_from": "native/layouts coverage + reference build", "members": vts},
              os.path.join(out, "image_vtables.json"), indent=1)
    _dump({"schema": "hoi4-bindings-members/1", "family": "command_class",
               "members": sorted(classes.values(), key=lambda c: c["class"])},
              os.path.join(out, "command_classes.json"), indent=1)
    _dump({"schema": "hoi4-bindings-members/1", "family": "command_op", "members": ops},
              os.path.join(out, "command_ops.json"), indent=1)
    lt = {}
    for key, e in cov["image"].items():
        lt[key] = sorted(set(t for t in (tool_of(u) for u in e.get("used", [])) if t))
    _dump({"schema": "hoi4-bindings-members/1", "family": "layout_tools",
               "what": "layout key -> runtime source files that read it (from the layout coverage)", "members": lt},
              os.path.join(out, "layout_tools.json"), indent=1, sort_keys=True)
    print("image vtables %d, command classes %d, command ops %d" % (len(vts), len(classes), len(ops)))
    for p in problems:
        print("PROBLEM", p)
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main())
