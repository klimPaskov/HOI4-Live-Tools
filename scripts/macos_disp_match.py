#!/usr/bin/env python3
"""Vote on how memory displacements moved between two builds.

Inputs are llvm-objdump Intel-syntax disassemblies of both __text sections and
the two Mach-O files (for LC_FUNCTION_STARTS). Every function is fingerprinted
by its instruction stream with all numbers removed; functions whose fingerprint
is unique in both builds are paired, and each target displacement found in an
old function is paired with the displacement at the same position in the new
one. Optional context words (e.g. another displacement that must appear in the
same function) narrow a vote to one class. --reg OLD:NEW,... narrows it further to
a base register: a target counts only when read through a register that, in the
same paired function, reads a class field known to move OLD -> NEW (the register
then holds that class; a common offset of another class does not vote).
Static evidence only.

usage: macos_disp_match.py OLD_BIN OLD_ASM NEW_BIN NEW_ASM 0x7b5 0x18f0 ... [--with 0x9b9] [--reg 0x670:0x688]
"""
import bisect
import collections
import hashlib
import importlib.util
import pathlib
import re
import sys

HERE = pathlib.Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location('fm', HERE / 'macos_field_migrate.py')
fm = importlib.util.module_from_spec(spec)
spec.loader.exec_module(fm)

LINE = re.compile(r'^\s*([0-9a-f]+):\s+(\S+)\s*(.*)$')
NUM = re.compile(r'0x[0-9a-f]+|\b\d+\b')
DISP = re.compile(r'\[([a-z0-9]+)(?: \+ [a-z0-9]+\*\d)? ([+-]) (0x[0-9a-f]+)\]')


def functions(binpath, asmpath):
    starts = fm.function_starts(fm.mig.MachO(binpath))
    cur, insns, start = None, [], None
    idx = 0
    with open(asmpath, errors='replace') as f:
        for line in f:
            m = LINE.match(line)
            if not m:
                continue
            a = int(m.group(1), 16)
            while idx < len(starts) and starts[idx] <= a:
                if insns:
                    yield start, insns
                start, insns = starts[idx], []
                idx += 1
            ops = m.group(3).split('#')[0].strip()
            insns.append((m.group(2), ops))
    if insns:
        yield start, insns


def fingerprint(insns):
    h = hashlib.blake2b(digest_size=12)
    for mn, ops in insns:
        h.update(mn.encode()); h.update(NUM.sub('#', ops).encode()); h.update(b'\n')
    return h.digest()


def disps(insns):
    out = []
    for _, ops in insns:
        out.append([(r, int(v, 16) * (1 if s == '+' else -1)) for r, s, v in DISP.findall(ops)])
    return out


def main():
    args = sys.argv[1:]
    context = set()
    reg_ctx = set()
    if '--reg' in args:
        i = args.index('--reg')
        reg_ctx = {tuple(int(v, 16) for v in p.split(':')) for p in args[i+1].split(',')}; del args[i:i+2]
        context |= {o for o, _ in reg_ctx}
    if '--with' in args:
        i = args.index('--with'); context = {int(x, 16) for x in args[i+1].split(',')}; del args[i:i+2]
    func = None
    if '--func' in args:
        i = args.index('--func'); func = {int(x, 16) for x in args[i+1].split(',')}; del args[i:i+2]
    ob, oa, nb, na = args[:4]
    if func:
        return show(ob, oa, nb, na, func)
    if '--fuzzy' in args:
        i = args.index('--fuzzy'); addrs = [int(x, 16) for x in args[i+1].split(',')]; del args[i:i+2]
        t = {int(x, 16) for x in args[4:]} or None
        return fuzzy(ob, oa, nb, na, addrs, t)
    targets = {int(x, 16) for x in args[4:]}
    old_fp, old_keep = collections.Counter(), {}
    for start, insns in functions(ob, oa):
        fp = fingerprint(insns); old_fp[fp] += 1
        ds = disps(insns)
        flat = {d for row in ds for _, d in row}
        if flat & targets and (not context or flat & context):
            old_keep.setdefault(fp, []).append((start, ds))
    new_fp, new_keep = collections.Counter(), {}
    for start, insns in functions(nb, na):
        fp = fingerprint(insns); new_fp[fp] += 1
        if fp in old_keep:
            new_keep.setdefault(fp, []).append((start, disps(insns)))
    votes = collections.defaultdict(collections.Counter)
    where = collections.defaultdict(list)
    for fp, olds in old_keep.items():
        if old_fp[fp] != 1 or new_fp[fp] != 1 or fp not in new_keep:
            continue
        (os_, od), (ns, nd) = olds[0], new_keep[fp][0]
        proven = {r for ro, rn in zip(od, nd) for (r, x), (r2, y) in zip(ro, rn) if r == r2 and (x, y) in reg_ctx}
        for ro, rn in zip(od, nd):
            for (r, x), (_, y) in zip(ro, rn):
                if x in targets and (not reg_ctx or r in proven):
                    votes[x][y] += 1
                    where[x].append((os_, ns))
    for t in sorted(targets):
        print(hex(t), {hex(k): v for k, v in votes[t].most_common(4)},
              ' e.g.', ', '.join(f'{a:#x}->{b:#x}' for a, b in where[t][:2]))


def containing(starts, a):
    return starts[bisect.bisect_right(starts, a) - 1]


def fuzzy(ob, oa, nb, na, addrs, targets=None):
    """Align functions containing ADDRS with their most similar new twin near matched anchors."""
    import difflib
    old = dict(functions(ob, oa)); new = dict(functions(nb, na))
    ofp = collections.Counter(fingerprint(i) for i in old.values())
    nfp = {}
    for s_, i in new.items():
        nfp.setdefault(fingerprint(i), []).append(s_)
    anchors = sorted((s_, nfp[fingerprint(i)][0]) for s_, i in old.items()
                     if ofp[fingerprint(i)] == 1 and len(nfp.get(fingerprint(i), [])) == 1 and len(i) > 8)
    akeys = [a for a, _ in anchors]; ostarts = sorted(old); nstarts = sorted(new)
    for a in addrs:
        o = containing(ostarts, a)
        k = bisect.bisect_right(akeys, o)
        lo = anchors[k-1][1] if k else nstarts[0]
        hi = anchors[k][1] if k < len(anchors) else nstarts[-1]
        cand = [x for x in nstarts[bisect.bisect_left(nstarts, lo):bisect.bisect_right(nstarts, hi)]][:400]
        om = [m for m, _ in old[o]]
        best = max(cand, key=lambda c: difflib.SequenceMatcher(None, om, [m for m, _ in new[c]], autojunk=False).ratio())
        sm = difflib.SequenceMatcher(None, om, [m for m, _ in new[best]], autojunk=False)
        od, nd = disps(old[o]), disps(new[best])
        pairs = collections.Counter()
        for blk in sm.get_matching_blocks():
            for j in range(blk.size):
                for (_, x), (_, y) in zip(od[blk.a + j], nd[blk.b + j]):
                    if targets is None or x in targets:
                        pairs[(x, y)] += 1
        moved = {f'{x:#x}->{y:#x}': n for (x, y), n in sorted(pairs.items()) if x != y or (targets and x in targets)}
        print(f'{a:#x} in {o:#x} -> {best:#x} ratio {sm.ratio():.2f}', moved)


def moved_disps(old_insns, new_insns):
    return sorted({(x, y) for ro, rn in zip(disps(old_insns), disps(new_insns)) for (_, x), (_, y) in zip(ro, rn)
                   if x != y})


def pair_named(old_funcs, new_funcs, func):
    """{old start: (verdict, new start or None, moved displacements, candidates)} for each named old function.
    A twin is paired only when its fingerprint is unique in BOTH builds ('unique'). A shape shared by several functions
    pairs only when exactly one candidate reads every displacement unchanged ('exact'); otherwise 'ambiguous' (no twin
    is named: the first candidate of a shared shape is often another function, e.g. a helper of another list class)."""
    ofp = collections.Counter(fingerprint(i) for _, i in old_funcs)
    olds = {s: i for s, i in old_funcs if s in func}
    cand = collections.defaultdict(list)
    want = {fingerprint(i) for i in olds.values()}
    for s, insns in new_funcs:
        fp = fingerprint(insns)
        if fp in want:
            cand[fp].append((s, insns))
    out = {}
    for o, insns in sorted(olds.items()):
        fp = fingerprint(insns)
        cs = cand.get(fp, [])
        if not cs:
            out[o] = ('none', None, [], 0)
        elif len(cs) == 1 and ofp[fp] == 1:
            out[o] = ('unique', cs[0][0], moved_disps(insns, cs[0][1]), 1)
        else:
            exact = [s for s, i in cs if not moved_disps(insns, i)]
            if len(exact) == 1:
                out[o] = ('exact', exact[0], [], len(cs))
            else:
                out[o] = ('ambiguous', None, [], len(cs))
    return out


def show(ob, oa, nb, na, func):
    """Pair each named old function with its new twin (see pair_named) and list moved displacements."""
    for o, (verdict, s, moved, n) in pair_named(list(functions(ob, oa)), list(functions(nb, na)), func).items():
        if verdict == 'none':
            print(f'{o:#x} -> no identical-shape twin')
        elif verdict == 'ambiguous':
            print(f'{o:#x} -> ambiguous: {n} new functions share its shape and none (or several) read it unchanged')
        else:
            note = '' if verdict == 'unique' else f' (one of {n} same-shape functions reads it unchanged)'
            print(f'{o:#x} -> {s:#x}{note}', [(hex(x), hex(y)) for x, y in moved])


if __name__ == '__main__':
    main()
