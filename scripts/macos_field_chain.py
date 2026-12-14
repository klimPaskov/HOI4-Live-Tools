#!/usr/bin/env python3
"""Settle a new macOS build's unverified field keys from the previous build (static, read-only, no game needed).

usage: macos_field_chain.py PREV_BUILD NEW_BUILD PREV_BIN PREV_ASM NEW_BIN NEW_ASM [--src native] [--write] [--min 3]

PREV_BUILD / NEW_BUILD are Mach-O UUIDs with a layout table native/layouts/macos-<uuid>.json each; the ASM files are
`llvm-objdump -d --no-show-raw-insn --x86-asm-syntax=intel --section=__text` of each binary.

Every field key the runtime reads (the key scan of scripts/macos_build_variant.py --check) that the previous build
verified (high or medium, or a class none of whose fields moved) and the new build reads as unverified or refused
is a target. Its previous value is voted into the new build
through the functions whose instruction shape (numbers removed) is unique in both builds
(scripts/macos_disp_match.py):
  - class-proven: the target counts only when read through a register that, in the same pair, reads another field of
    the same class at its known new offset, where that field moved (the new table's high entries); else
  - class context: the function also reads another field the previous build verified for the class (its fields at
    +0x200 or above when it has any: a high offset names its class better than a low one).
Displacements of indirect calls and jumps are virtual slots and never vote. A key is settled only when no vote
dissents and at least --min votes agree (2 suffice when every one is class-proven); --write then puts the voted value in the new
table with confidence medium and the evidence in its coverage file (disp_evidence). Anything not settled stays as it
was: the runtime keeps refusing empty reads through it (unsupported_field) and it goes on the live list.
The previous build's values are only the question asked; each settled value is the new binary's own displacement.
"""
import collections
import importlib.util
import json
import pathlib
import sys

HERE = pathlib.Path(__file__).resolve().parent


def _load(name, file):
    spec = importlib.util.spec_from_file_location(name, HERE / file)
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def targets(prev, new, keys, carry):
    """{cls: {key: prev value}} for runtime keys verified on the previous build and not on the new one."""
    out = collections.defaultdict(dict)
    pf, pc = prev['fields'], prev['confidence']['fields']
    nf, nc = new['fields'], new['confidence']['fields']
    for cls, d in sorted(keys['classes'].items()):
        for k in d['offsets']:
            st, v = carry(pf, pc, cls, k)
            if st not in ('verified', 'class_unmoved') or carry(nf, nc, cls, k)[0] not in ('unverified', 'refused'):
                continue
            out[cls][k] = int(v, 16)
    return out


def contexts(prev, new, cls, skip):
    """(register-proof pairs {(prev, new)}, plain context {prev}) for one class."""
    pf, pc = prev['fields'].get(cls, {}), prev['confidence']['fields'].get(cls, {})
    nf, nc = new['fields'].get(cls, {}), new['confidence']['fields'].get(cls, {})
    reg, ctx = set(), set()
    for k, v in pf.items():
        if k in skip or pc.get(k) not in ('high', 'medium'):
            continue
        p = int(v, 16)
        if p < 0x40:
            continue   # too common an offset to name a class
        if nc.get(k) == 'high' and k in nf and int(nf[k], 16) != p:
            reg.add((p, int(nf[k], 16)))
        ctx.add(p)
    rare = {p for p in ctx if p >= 0x200}   # a high offset names its class better than a low one
    return reg, (rare or ctx)


def fields_only(insns, dm):
    """The displacements of each instruction, empty for an indirect call or jump: [reg + 0x268] there is a virtual
    slot, not a field (a vtable that grew moves it while the field stays)."""
    return [[] if mn.startswith(('call', 'jmp')) else row for (mn, _), row in zip(insns, dm.disps(insns))]


def vote(dm, pb, pa, nb, na, want):
    """{(cls, key): Counter(new value)} over the uniquely paired functions; want: {cls: (targets, reg, ctx)}."""
    allt = {v for t, _, _ in want.values() for v in t.values()}
    ofp, keep = collections.Counter(), {}
    for start, insns in dm.functions(pb, pa):
        fp = dm.fingerprint(insns); ofp[fp] += 1
        ds = fields_only(insns, dm)
        if {x for row in ds for _, x in row} & allt:
            keep.setdefault(fp, []).append((start, ds))
    nfp, nkeep = collections.Counter(), {}
    for start, insns in dm.functions(nb, na):
        fp = dm.fingerprint(insns); nfp[fp] += 1
        if fp in keep:
            nkeep.setdefault(fp, []).append((start, fields_only(insns, dm)))
    votes = collections.defaultdict(collections.Counter)
    how = collections.defaultdict(collections.Counter)
    where = {}
    for fp, olds in keep.items():
        if ofp[fp] != 1 or nfp[fp] != 1 or fp not in nkeep:
            continue
        (os_, od), (ns, nd) = olds[0], nkeep[fp][0]
        flat = {x for row in od for _, x in row}
        for cls, (tg, reg, ctx) in want.items():
            proven = {r for ro, rn in zip(od, nd) for (r, x), (r2, y) in zip(ro, rn) if r == r2 and (x, y) in reg}
            inv = {v: k for k, v in tg.items()}
            for ro, rn in zip(od, nd):
                for (r, x), (_, y) in zip(ro, rn):
                    if x not in inv:
                        continue
                    kind = 'class-proven' if reg and r in proven else \
                        'class context' if not reg and flat & (ctx - {x}) else None
                    if kind:
                        votes[(cls, inv[x])][y] += 1; how[(cls, inv[x])][kind] += 1
                        where[(cls, inv[x], y)] = (os_, ns)
    return votes, how, where


def main():
    a = sys.argv[1:]
    write = '--write' in a
    a = [x for x in a if x != '--write']
    src, need = pathlib.Path('native'), 3
    if '--src' in a:
        i = a.index('--src'); src = pathlib.Path(a[i + 1]); del a[i:i + 2]
    if '--min' in a:
        i = a.index('--min'); need = int(a[i + 1]); del a[i:i + 2]
    pbuild, nbuild, pb, pa, nb, na = a[:6]
    var = _load('variant', 'macos_build_variant.py')
    dm = _load('disp_match', 'macos_disp_match.py')
    gen = _load('gen_linux_layout', 'gen_linux_layout.py')
    tpath, cpath = src / 'layouts' / f'macos-{nbuild}.json', src / 'layouts' / f'macos-{nbuild}.coverage.json'
    prev = json.loads((src / 'layouts' / f'macos-{pbuild}.json').read_text())
    new = json.loads(tpath.read_text())
    keys = gen.keys_document(gen.scan(str(src / 'src')))
    tg = targets(prev, new, keys, var.carry)
    want = {}
    for cls, t in tg.items():
        reg, ctx = contexts(prev, new, cls, set(t))
        want[cls] = (t, reg, ctx)
    votes, how, where = vote(dm, pb, pa, nb, na, want)
    settled, open_ = {}, []
    for cls, (t, reg, _) in sorted(want.items()):
        for k, p in sorted(t.items()):
            c = votes.get((cls, k), collections.Counter())
            proven = how.get((cls, k), {}).get('class-proven', 0)
            ok = len(c) == 1 and (sum(c.values()) >= need or proven >= 2)
            row = dict(cls=cls, key=k, prev=hex(p), votes={hex(y): n for y, n in c.items()},
                       e_g={hex(y): '%#x->%#x' % where[(cls, k, y)] for y in c},
                       how=dict(how.get((cls, k), {})), settled=ok)
            print(json.dumps(row))
            if ok:
                settled[f'{cls}+{k}'] = (cls, k, hex(next(iter(c))), row)
            else:
                open_.append(f'{cls}+{k}')
    print(json.dumps(dict(targets=sum(len(t) for t, _, _ in want.values()), settled=len(settled), open=open_)))
    if write and settled:
        cov = json.loads(cpath.read_text())
        ev = cov.setdefault('disp_evidence', {}).setdefault('fields', {})
        for name, (cls, k, v, row) in settled.items():
            new['fields'].setdefault(cls, {})[k] = v
            new['confidence']['fields'].setdefault(cls, {})[k] = 'medium'
            n = sum(row['votes'].values())
            ev[name] = dict(new=v, why=f"scripts/macos_field_chain.py from {pbuild[:8]} {row['prev']}: {n} of {n} "
                                       f"uniquely paired functions read it at {v} ({', '.join(sorted(row['how']))})")
        tpath.write_text(json.dumps(new, indent=1) + "\n")
        cpath.write_text(json.dumps(cov, indent=1) + "\n")


if __name__ == '__main__':
    main()
