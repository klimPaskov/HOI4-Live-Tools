#!/usr/bin/env python3
"""Compare two binding results (bindings-<build>.json) of two builds.

usage: diff.py <old.json> <new.json> [--json out.json] [--all]

Classes per id:
  moved       an address that changed (expected after a recompile; the anchors carried it)
  unchanged   the same address or value
  CHANGED     a slot offset, field offset or type id that changed: dangerous, any code that holds the old number
              is wrong on the new build (named one by one)
  lost        pinned on the old build, not pinned on the new one (the tools that need it become unsupported)
  gained      not pinned before, pinned now
  new / gone  ids present in only one file
Exit 1 when anything is CHANGED or lost, else 0.
"""
import argparse
import json
import sys


def _dump(obj, path, **kw):
    with open(path, "w") as f:
        json.dump(obj, f, **kw)


def _load(path):
    with open(path) as f:
        return json.load(f)


VALUE_KINDS = ("slot", "field", "type_id")


def load(p):
    d = _load(p)
    return d, d["bindings"]


def main(argv=None):
    ap = argparse.ArgumentParser()
    ap.add_argument("old")
    ap.add_argument("new")
    ap.add_argument("--json")
    ap.add_argument("--all", action="store_true", help="list moved and unchanged ids too")
    a = ap.parse_args(argv)
    do, bo = load(a.old)
    dn, bn = load(a.new)
    out = {k: [] for k in ("moved", "unchanged", "changed", "lost", "gained", "new", "gone")}
    for i in sorted(set(bo) | set(bn)):
        o, n = bo.get(i), bn.get(i)
        if o is None:
            out["new"].append(i)
            continue
        if n is None:
            out["gone"].append(i)
            continue
        op, np_ = o["verdict"] == "pinned", n["verdict"] == "pinned"
        if op and not np_:
            out["lost"].append((i, n["verdict"], n.get("evidence", "")[:160]))
            continue
        if np_ and not op:
            out["gained"].append(i)
            continue
        if not (op and np_):
            continue
        kind = n.get("kind")
        if o["value"] == n["value"]:
            out["unchanged"].append(i)
        elif kind in VALUE_KINDS:
            out["changed"].append((i, kind, o["value"], n["value"]))
        else:
            out["moved"].append((i, o["value"], n["value"], o.get("offset"), n.get("offset")))
    lost_tools = sorted(t for t, v in dn.get("tools", {}).items()
                        if not v["supported"] and do.get("tools", {}).get(t, {}).get("supported"))
    bo_, bn_ = do["binary"], dn["binary"]
    print("old %s %s (%s)  ->  new %s %s (%s)" % (bo_.get("label") or "", bo_["build_id"], bo_["sha256"][:12],
                                                  bn_.get("label") or "", bn_["build_id"], bn_["sha256"][:12]))
    print("moved %d, unchanged %d, CHANGED %d, lost %d, gained %d, new %d, gone %d" % tuple(
        len(out[k]) for k in ("moved", "unchanged", "changed", "lost", "gained", "new", "gone")))
    if out["changed"]:
        print("\nDANGEROUS: slot / field / type id values that changed (code holding the old number is wrong):")
        for i, k, ov, nv in out["changed"]:
            print("  %-48s %-8s %s -> %s" % (i, k, ov, nv))
    if out["lost"]:
        print("\nLost (pinned before, not now):")
        for i, v, e in out["lost"]:
            print("  %-48s %s: %s" % (i, v, e))
    if lost_tools:
        print("\nTools that become unsupported: " + ", ".join(lost_tools))
    for k in ("gained", "new", "gone"):
        if out[k]:
            print("\n%s: %s" % (k, ", ".join(out[k][:40]) + (" ..." if len(out[k]) > 40 else "")))
    if a.all:
        for i, ov, nv, oo, no in out["moved"]:
            print("  moved %-48s %s -> %s" % (i, ov, nv))
        for i in out["unchanged"]:
            print("  same  %s" % i)
    if a.json:
        _dump(dict(out, tools_lost=lost_tools), a.json, indent=1)
    return 1 if out["changed"] or out["lost"] else 0


if __name__ == "__main__":
    sys.exit(main())
