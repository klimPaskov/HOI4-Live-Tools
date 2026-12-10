#!/usr/bin/env python3
"""Propose anchors for one place on an accepted build, for a new or broken binding id.

usage: learn.py --binary <accepted build> --value 0x... [--check-binary <other build> --check-value 0x...]

Tries, on the accepted build, every anchor kind that needs no hand reading: RTTI (when the value is a vtable),
symbols at the value, strings the function references only by itself (string_ref), strings whose nearest data
reference in their one function is the value (near_string, for globals), and direct calls from such string-anchored
functions (callee). Prints the anchors that give exactly the value. With --check-* each proposal is also resolved on
a second build and marked carried / lost. Proposals are input for a person writing an id file, never written into
one automatically.
"""
import argparse
import json
import os
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import anchors as A  # noqa: E402
import index as I  # noqa: E402
import macho as M  # noqa: E402


def open_build(path):
    img = M.load(path)
    ix = I.ImageIndex(img)
    return A.Resolver(img, ix)


def unique_strings(R, fn, limit=40):
    out = []
    for _s, t in R.ix.rip_targets_in(fn):
        sec = R.img.section_of(t)
        if sec is None or sec.name not in ("__cstring", ".rodata"):
            continue
        txt = R.img.cstring(t, 200)
        if txt and len(txt) >= 6 and txt not in out and R.a_string_ref({"text": txt}) == [fn]:
            out.append(txt)
        if len(out) >= limit:
            break
    return out


def propose(R, v, max_functions=60):
    props = []
    if R.is_vtable_point(v):
        n = R.vtable_typeinfo_name(v)
        ott = R.img.i64(v - 16)
        if ott == 0:
            props.append({"kind": "rtti", "name": n})
        else:
            for path, off in R.base_paths(n):
                if off == -ott:
                    props.append({"kind": "rtti", "name": n, "base_path": path})
                    break
    for name in R.ix.names_at(v):
        props.append({"kind": "symbol", "name": name})
    if v in R.ix.fn_set:
        for txt in unique_strings(R, v):
            props.append({"kind": "string_ref", "text": txt})
        for caller in R.ix.callers_of(v)[:max_functions]:
            for txt in unique_strings(R, caller, 3):
                calls = R.ix.calls_in(caller, ("call", "jmp"))
                props.append({"kind": "callee", "function": {"string_ref": txt}, "calls": ["call", "jmp"],
                              "nth": calls.index(v)})
                break
    elif R.img.is_data(v):
        for f in R.ix.functions_referencing(v)[:max_functions]:
            for txt in unique_strings(R, f, 6):
                if R.a_near_string({"text": txt}) == [v]:
                    props.append({"kind": "near_string", "text": txt})
    return props


def evaluate(R, a):
    if a["kind"] == "callee" and isinstance(a["function"], dict):
        fns = R.a_string_ref({"text": a["function"]["string_ref"]})
        if len(fns) != 1:
            return []
        R.values["_learn_fn"] = fns[0]
        return R.anchor(dict(a, function="_learn_fn"))
    return R.anchor(a)


def main(argv=None):
    ap = argparse.ArgumentParser()
    ap.add_argument("--binary", required=True)
    ap.add_argument("--value", required=True)
    ap.add_argument("--check-binary")
    ap.add_argument("--check-value")
    a = ap.parse_args(argv)
    R = open_build(a.binary)
    v = int(a.value, 16)
    props = [p for p in propose(R, v) if evaluate(R, p) == [v]]
    R2 = open_build(a.check_binary) if a.check_binary else None
    v2 = int(a.check_value, 16) if a.check_value else None
    for p in props:
        tag = ""
        if R2 is not None:
            got = evaluate(R2, p)
            tag = "carried" if (v2 is not None and got == [v2]) else ("lost: %s" % [hex(x) for x in got[:3]])
        print(json.dumps(p), tag)
    if not props:
        print("no stage-1 anchor found; consider a relation to a resolved id or the stage-2 hook")
    return 0 if props else 1


if __name__ == "__main__":
    sys.exit(main())
