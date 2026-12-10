#!/usr/bin/env python3
"""Resolve every binding id on one game binary and say, per id, pinned / unpinned / ambiguous / missing.

usage: resolve.py --binary <path> --out <dir> [--accepted <file>]... [--stage2 <command>] [--bindings <dir>]

Stage 1 parses the binary directly (Mach-O: RTTI names, typeinfo, vtables with offset-to-top, symbols, the export
trie, string references, direct calls, vtable slots). It never runs or changes the binary.
Stage 2 (optional) is a private hook for ids that need code analysis: --stage2 "<command>" (or the environment
variable HOI4_BINDINGS_STAGE2) is run as `<command> <request.json> <answer.json>`; the request lists the ids that are
not pinned after stage 1 with their anchors and the binary; the answer maps id -> [candidate values]. Answers are an
extra anchor: they must agree with stage 1 anchors and pass the same pins in this tool.
--accepted compares the result with an accepted table (a bindings-*.json, or a tab separated table whose first two
columns are a legacy row id and an address); a disagreement is reported, never written over.
Writes <out>/bindings-<build id>.json and <out>/report-<build id>.md. Exit 0 when every id is pinned, 2 otherwise.
"""
import argparse
import fnmatch
import json
import os
import shlex
import subprocess
import sys
import tempfile
import time


def _dump(obj, path, **kw):
    with open(path, "w") as f:
        json.dump(obj, f, **kw)


def _load(path):
    with open(path) as f:
        return json.load(f)

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import engine  # noqa: E402
import index  # noqa: E402
import macho  # noqa: E402

ROOT = os.path.dirname(os.path.dirname(HERE))
VERSION = "1"


def load_accepted(path, build=None):
    """legacy row id, binding id or "layout:<canonical key>" -> int value"""
    out = {}
    if path.endswith(".json"):
        d = _load(path)
        if isinstance(d.get("table"), dict) and isinstance(d.get("old"), dict):  # a Linux migration table
            side = "old" if d["old"].get("build_id") == build else "new" if d["new"].get("build_id") == build else None
            if side is None:
                raise SystemExit("%s is a migration between other builds than %s" % (path, build))
            for k, r in d["table"].get("image", {}).items():
                if r.get(side) and (side == "old" or r.get("status") == "mapped"):
                    out["layout:" + k] = int(r[side], 16)
            return out
        if isinstance(d.get("image"), dict) and d.get("build_id"):  # a runtime layout table
            if d["build_id"] != build:
                raise SystemExit("%s is the layout of %s, not %s" % (path, d["build_id"], build))
            for k, v in d["image"].items():
                out["layout:" + k] = int(v, 16) if isinstance(v, str) else int(v)
            return out
        if "stage2" in d and "capabilities" in d:  # the in-process module's own live scan (inproc-caps-*.json)
            caps = {c["name"]: c for c in d["capabilities"]}
            for name, ident in (("command_post", "cap.command_post"), ("queue_root", "cap.queue_root_global"),
                                ("gamestate_vtable", "cap.gamestate_vtable"), ("idler_vtable", "cap.idler_vtable"),
                                ("research_factory", "cap.research_factory"), ("forbid_tlv", "cap.forbid_tlv"),
                                ("research_vtable", "cap.research_vtable")):
                c = caps.get(name)
                if c and c.get("ok") and c.get("value") not in (None, "0x0"):
                    out[ident] = int(c["value"], 16)
            ev = d["stage2"].get("events") or {}
            for k, ident in (("vt_window", "ev.window_vtable"), ("avail", "ev.option_test"), ("thunk", "ev.thunk")):
                if ev.get(k) not in (None, "0x0"):
                    out[ident] = int(ev[k], 16)
            for t in d["stage2"].get("types", []):
                for k in ("ctor", "resolver", "owner"):
                    if t.get(k) not in (None, "0x0"):
                        out["cmd.%s.%s" % (t["op"], k)] = int(t[k], 16)
            return out
        for i, r in d.get("bindings", {}).items():
            if r.get("value") is not None and r.get("verdict") == "pinned":
                out[i] = int(r["value"], 0)
        return out
    with open(path) as f:
        lines = f.read().splitlines()
    for line in lines:
        if line.startswith("#"):
            continue
        r = line.rstrip("\n").split("\t")
        if len(r) < 2 or r[0] in ("binding", "id") or r[1] in ("", "-"):
            continue
        if len(r) > 2 and r[2] in ("contradicted", "not checkable"):
            continue
        try:
            out[r[0]] = int(r[1], 16)
        except ValueError:
            continue
    return out


def function_ranges(bindings, results, img, ix):
    """Pinned function ids -> image-relative [start, end) and how the end is known: "fde" (ELF unwind record,
    the exact length), "next_start" (the next function start, Mach-O LC_FUNCTION_STARTS; may include padding)."""
    out = {}
    fde = getattr(img, "fde_ranges", {})
    for b in bindings:
        r = results[b["id"]]
        if b["kind"] != "function" or r["verdict"] != "pinned":
            continue
        start = int(r["value"], 16)
        if start in fde:
            end, how = start + fde[start], "fde"
        else:
            end, how = ix.function_end(start), "next_start"
        out[b["id"]] = {"start": "0x%x" % (start - img.base), "end": "0x%x" % (end - img.base), "how": how}
    return out


def compare(bindings, results, accepted):
    agree, disagree, unresolved, absent = [], [], [], []
    used = set()
    for b in bindings:
        lk = (b.get("legacy") or {}).get("layout_key")
        keys = list(dict.fromkeys([b["id"]] + list((b.get("legacy") or {}).get("rows", [])) +
                                  (["layout:" + lk] if lk else [])))
        acc = [(k, accepted[k]) for k in keys if k in accepted]
        if b.get("known") is not None:
            acc.append((b["id"] + " (known type id)", b["known"]))
        used.update(k for k, _a in acc)
        if not acc:
            absent.append(b["id"])
            continue
        r = results[b["id"]]
        if r.get("value") is None:
            unresolved.append((b["id"], acc[0][1], r["verdict"]))
            continue
        v = int(r["value"], 0) if not r["value"].isdigit() else int(r["value"])
        off = int(r["offset"], 16) if r.get("offset") else v
        for k, a in acc:
            mine = off if k.startswith("layout:") else v  # layout tables hold image-relative offsets
            (agree if a == mine else disagree).append((b["id"], k, a, mine, r["verdict"]))
    rows_not_bound = sorted(k for k in accepted if k not in used)
    return {"agree": agree, "disagree": disagree, "unresolved": unresolved, "absent": absent,
            "accepted_rows": len(accepted), "accepted_rows_bound": len(accepted) - len(rows_not_bound),
            "accepted_rows_not_bound": rows_not_bound}


def run_stage2(cmd, binary, bindings, results, out_dir, build, ask=()):
    pending = [b for b in bindings if results[b["id"]]["verdict"] != "pinned"
               or any(fnmatch.fnmatch(b["id"], p) for p in ask)]
    if not pending:
        return {}, "nothing pending"
    req = {"binary": os.path.abspath(binary), "build_id": build,
           "ids": [{"id": b["id"], "kind": b["kind"], "anchors": b["anchors"], "pins": b.get("pins", []),
                    "stage1": results[b["id"]]} for b in pending],
           "resolved": {i: r["value"] for i, r in results.items() if r.get("verdict") == "pinned"}}
    with tempfile.TemporaryDirectory() as td:
        rq, an = os.path.join(td, "request.json"), os.path.join(td, "answer.json")
        _dump(req, rq, indent=1)
        t = time.time()
        p = subprocess.run(shlex.split(cmd) + [rq, an], stdout=sys.stderr, stderr=sys.stderr)
        took = time.time() - t
        if p.returncode != 0 or not os.path.exists(an):
            return {}, "stage 2 hook failed (exit %d, %.0f s)" % (p.returncode, took)
        ans = _load(an)
    return ans.get("candidates", {}), "stage 2 hook answered %d of %d ids in %.0f s" % (
        len(ans.get("candidates", {})), len(pending), took)


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--binary", required=True)
    ap.add_argument("--out", required=True)
    ap.add_argument("--bindings", default=os.path.join(ROOT, "native", "bindings"))
    ap.add_argument("--accepted", action="append", default=[])
    ap.add_argument("--stage2", default=os.environ.get("HOI4_BINDINGS_STAGE2"))
    ap.add_argument("--stage2-ask", action="append", default=[], metavar="PATTERN",
                    help="also send pinned ids matching this pattern to stage 2 (a cross-check: answers that disagree "
                         "with stage 1 make the id ambiguous)")
    ap.add_argument("--label", default=None, help="game version label for the report, e.g. 1.20.1.0")
    args = ap.parse_args(argv)
    t0 = time.time()
    bindings = engine.load_bindings(args.bindings)
    problems = engine.check(bindings)
    if problems:
        for p in problems:
            print("SCHEMA", p, file=sys.stderr)
        return 3
    try:
        img = macho.load(args.binary)
    except macho.FormatError as e:
        print("unsupported binary: %s" % e, file=sys.stderr)
        return 4
    ix = index.ImageIndex(img)
    results = engine.resolve_all(bindings, img, ix)
    t1 = time.time()
    build = img.uuid or img.sha256()[:16]
    stage2_note = "not run (no hook given)"
    if args.stage2:
        answers, stage2_note = run_stage2(args.stage2, args.binary, bindings, results, args.out, build,
                                           args.stage2_ask)
        if answers:
            results = engine.resolve_all(bindings, img, ix, answers)
    t2 = time.time()
    tools = engine.tools_of(bindings, results)
    counts = {}
    for r in results.values():
        counts[r["verdict"]] = counts.get(r["verdict"], 0) + 1
    waits = sorted(i for i, r in results.items() if r.get("waits") == "stage2" and r["verdict"] != "pinned")
    acc_all = {}
    for a in args.accepted:
        acc_all.update(load_accepted(a, build))
    cmp_ = compare(bindings, results, acc_all) if args.accepted else None
    doc = {
        "schema": "hoi4-bindings-result/1",
        "resolver_version": VERSION,
        "binary": dict(img.identity(), sha256=img.sha256(), size=len(img.data), name=os.path.basename(args.binary),
                       label=args.label),
        "timing_seconds": {"stage1": round(t1 - t0, 1), "stage2": round(t2 - t1, 1)},
        "stage2": stage2_note,
        "summary": dict(counts, total=len(results), tools_supported=sum(1 for t in tools.values() if t["supported"]),
                        tools_total=len(tools)),
        "waits_for_stage2": waits,
        "bindings": {b["id"]: dict(results[b["id"]], kind=b["kind"],
                                   **({"layout_key": b["legacy"]["layout_key"]}
                                      if (b.get("legacy") or {}).get("layout_key") else {}))
                     for b in sorted(bindings, key=lambda x: x["id"])},
        "layout_image": {b["legacy"]["layout_key"]: results[b["id"]]["offset"]
                         for b in bindings if (b.get("legacy") or {}).get("layout_key")
                         and results[b["id"]]["verdict"] == "pinned"},
        "function_ranges": function_ranges(bindings, results, img, ix),
        "tools": tools,
    }
    if cmp_ is not None:
        doc["accepted_comparison"] = {"sources": [os.path.basename(a) for a in args.accepted],
                                      "agree": len(cmp_["agree"]),
                                      "disagree": [list(map(str, d)) for d in cmp_["disagree"]],
                                      "accepted_but_not_resolved": [list(map(str, d)) for d in cmp_["unresolved"]],
                                      "no_accepted_value": len(cmp_["absent"]),
                                      "accepted_rows": cmp_["accepted_rows"],
                                      "accepted_rows_bound": cmp_["accepted_rows_bound"],
                                      "accepted_rows_not_bound": cmp_["accepted_rows_not_bound"]}
    os.makedirs(args.out, exist_ok=True)
    jp = os.path.join(args.out, "bindings-%s.json" % build)
    with open(jp, "w") as f:
        json.dump(doc, f, indent=1, sort_keys=False)
        f.write("\n")
    rp = os.path.join(args.out, "report-%s.md" % build)
    with open(rp, "w") as f:
        f.write(report(doc, results, tools, cmp_))
    print("%s: %s; tools %d/%d supported; stage 1 %.1f s; %s -> %s" % (
        build, ", ".join("%s %d" % kv for kv in sorted(counts.items())), doc["summary"]["tools_supported"],
        len(tools), t1 - t0, stage2_note, jp))
    if cmp_ is not None:
        print("accepted: %d rows, %d bound to ids; %d values agree, %d disagree, %d accepted but not resolved" % (
            cmp_["accepted_rows"], cmp_["accepted_rows_bound"], len(cmp_["agree"]), len(cmp_["disagree"]),
            len(cmp_["unresolved"])))
    return 0 if counts.get("pinned", 0) + counts.get("not_applicable", 0) == len(results) else 2


def report(doc, results, tools, cmp_):
    b = doc["binary"]
    L = ["# Binding resolution for build %s" % b["build_id"], "",
         "Binary `%s` %s, sha256 %s, %d bytes, %s. Stage 1 took %.1f s; stage 2: %s." % (
             b["name"], b.get("label") or "", b["sha256"], b["size"], b["arch"], doc["timing_seconds"]["stage1"],
             doc["stage2"]), ""]
    s = doc["summary"]
    L.append("| verdict | ids |")
    L.append("|---|---|")
    for k in ("pinned", "unpinned", "ambiguous", "missing"):
        L.append("| %s | %d |" % (k, s.get(k, 0)))
    L.append("| total | %d |" % s["total"])
    L += ["", "Tools supported: %d of %d (a tool is supported only when every id it needs is pinned)." % (
        s["tools_supported"], s["tools_total"]), ""]
    bad = [(i, r) for i, r in sorted(results.items()) if r["verdict"] != "pinned"]
    if bad:
        L += ["## Not pinned", ""]
        for i, r in bad:
            L.append("- `%s` %s%s: %s" % (i, r["verdict"], " (waits for stage 2)" if r.get("waits") else "",
                                          r["evidence"][:300]))
        L.append("")
    uns = [t for t, v in tools.items() if not v["supported"]]
    if uns:
        L += ["## Unsupported tools on this build", ""]
        for t in uns:
            L.append("- `%s`: %s" % (t, ", ".join(tools[t]["not_pinned"][:8])))
        L.append("")
    if cmp_ is not None:
        L += ["## Against the accepted table", "",
              "%d accepted rows, %d bound to binding ids. %d values agree, %d disagree, %d accepted values not "
              "resolved here." % (cmp_["accepted_rows"], cmp_["accepted_rows_bound"], len(cmp_["agree"]),
                                  len(cmp_["disagree"]), len(cmp_["unresolved"])), ""]
        if cmp_["accepted_rows_not_bound"]:
            L.append("Accepted rows no binding id claims: " + ", ".join(cmp_["accepted_rows_not_bound"][:20]))
            L.append("")
        for d in cmp_["disagree"]:
            L.append("- DISAGREE `%s` (%s): accepted 0x%x, resolved 0x%x (%s)" % d)
        for d in cmp_["unresolved"]:
            L.append("- not resolved `%s`: accepted 0x%x, verdict %s" % d)
        L.append("")
    L += ["## What still needs a live check", "",
          "Static pins prove the place is what the id names; whether the runtime uses it correctly is live: run the",
          "read-only self test of each supported tool on this build before any command is posted.", ""]
    return "\n".join(L)


if __name__ == "__main__":
    sys.exit(main())
