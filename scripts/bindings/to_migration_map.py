#!/usr/bin/env python3
"""Turn a binding result into the migration map scripts/macos_build_variant.py consumes (no runtime change needed).

usage: to_migration_map.py <bindings-new.json> --template <earlier macos map.json> --out <map.json>
                           [--from-result <bindings-of-the-canonical-build.json>]

The map's "image" table (canonical 1.19.4.1 key -> {new, confidence, how}) is filled from the pinned ids that carry
a layout key. Keys of the template's image table that no binding id covers are NOT copied (their values belong to
another build): they are listed in "unresolved_image", and every source file that uses them is put in
variant.disabled, so those modules stop with layout_disabled instead of reading a wrong address (fail closed).
The template only supplies the "variant" settings (image range, literals that are not image addresses, shared key
files, non-macOS sites). Prints how many template keys are covered and how many disagree with the template's own
values when the template is for the same build.
"""
import argparse
import json
import os
import re
import sys

LIT = re.compile(r"(?<![0-9A-Za-z_])0x([0-9a-fA-F_]{3,12})(?![0-9A-Za-z_])")


def _load(p):
    with open(p) as f:
        return json.load(f)


def load_map(path):
    """A migration map; one naming `same_code_of` (scripts/game_migrate.py same-code) takes the base map's tables,
    which lies in the same folder, and keeps its own identity (as scripts/macos_build_variant.py reads it)."""
    m = _load(path)
    base = m.get("same_code_of")
    if base:
        b = load_map(os.path.join(os.path.dirname(os.path.abspath(path)), base))
        b.update({k: v for k, v in m.items() if k != "same_code_of"})
        m = b
    return m


def main(argv=None):
    ap = argparse.ArgumentParser()
    ap.add_argument("result")
    ap.add_argument("--template", required=True)
    ap.add_argument("--out", required=True)
    ap.add_argument("--src", help="native/src: files holding an uncovered key as a literal become disabled")
    a = ap.parse_args(argv)
    res = _load(a.result)
    tpl = load_map(a.template)
    binfo = res["binary"]
    image, how = {}, {}
    for i, r in res["bindings"].items():
        k = r.get("layout_key")
        if k and r["verdict"] == "pinned":
            image[k] = {"new": r["offset"], "confidence": "high", "how": "binding %s pinned" % i}
    tkeys = set(tpl.get("image", {}))
    covered = sorted(k for k in tkeys if k in image)
    uncovered = sorted(k for k in tkeys if k not in image)
    same_build = (tpl.get("to") or {}).get("build_id") == binfo["build_id"]
    disagree = [(k, tpl["image"][k]["new"], image[k]["new"]) for k in covered
                if same_build and int(tpl["image"][k]["new"], 16) != int(image[k]["new"], 16)]
    disabled = dict((tpl.get("variant") or {}).get("disabled", {}))
    if a.src:
        want = {int(k, 16): k for k in uncovered}
        for dp, _dn, fns in os.walk(a.src):
            for fn in fns:
                if not fn.endswith(".rs") or fn == "tests.rs" or "/tests" in dp or fn.endswith("fixture.rs"):
                    continue
                path = os.path.join(dp, fn)
                with open(path, encoding="utf-8") as f:
                    text = f.read()
                for m in LIT.finditer(text):
                    v = int(m.group(1).replace("_", ""), 16)
                    if v in want:
                        rel = os.path.relpath(path, a.src)
                        disabled.setdefault(rel, "image key %s has no pinned binding id on this build" % want[v])
                        break
    for t, v in res.get("tools", {}).items():
        if "/" in t and t.endswith(".rs") and not v["supported"]:
            disabled.setdefault(t, "binding ids not pinned: " + ", ".join(v["not_pinned"][:4]))
    out = {
        "system": "macos",
        "from": tpl.get("from"),
        "to": {"build_id": binfo["build_id"], "game_version": binfo.get("label"), "sha256": binfo["sha256"]},
        "status": "generated from binding ids (scripts/bindings/to_migration_map.py); static, not proven live",
        "image": image,
        "unresolved_image": uncovered,
        # fields come from the build's own layout table (native/layouts/macos-<build>.json), never from the
        # template's build (JV1b, 11 Dec 2026: a carried "unchanged" field block hid the 1.20.2 moves)
        "fields_default": "table",
        "fields": {},
        "variant": dict(tpl.get("variant") or {}, disabled=disabled),
    }
    with open(a.out, "w") as f:
        json.dump(out, f, indent=1, sort_keys=True)
    print("image keys from bindings %d; template keys %d: %d covered, %d not covered (left unresolved)%s" % (
        len(image), len(tkeys), len(covered), len(uncovered),
        "; %d disagree with the template's values for the same build" % len(disagree) if same_build else ""))
    for d in disagree[:20]:
        print("DISAGREE %s template %s bindings %s" % d)
    return 1 if disagree else 0


if __name__ == "__main__":
    sys.exit(main())
