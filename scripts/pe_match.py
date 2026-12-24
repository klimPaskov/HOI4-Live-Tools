#!/usr/bin/env python3
"""Move a Linux layout table (native/layouts/linux-*.json) to a Windows (PE, MSVC) executable of the same game
version by comparing the code of both. Static and read-only: the executables are parsed as data, never run.

usage:
  pe_match.py ELF PE --table linux-<build id>.json [--extra EXTRA.json] [--out-table T.json] [--report R.json]
              [--links LINKS.json] [--truth TRUTH.json] [--cache DIR]

The Linux build is the source because its libstdc++ strings have the size of MSVC's (32 bytes; libc++ on macOS
has 24), so most members sit within a few dozen bytes of each other. The keys of the table stay the macOS values.

cross_platform_map.py votes on aligned instructions. MSVC orders and shapes instructions too differently for
that, so this script compares what a function touches instead of how:
- Classes: MSVC RTTI (type descriptor, complete object locator, vtable) under the Itanium names.
- Functions: vtable slots (MSVC has one destructor slot where Itanium has two), strings only one function uses,
  sets of strings, then the order of calls in functions already paired.
- Globals: the variable that the paired users of the Linux global share.
- Fields: every paired function gives the offsets it takes on the object pointer, with their sizes. The shift
  from Linux to Windows is constant over runs of members, so the most likely shift per member is found over the
  whole class at once (Viterbi over the shift, a change of shift costs). The confidence is the distance to the
  best answer that puts this member elsewhere.
  high: distance >= 2.5 and 2 functions show it. medium: distance >= 1 and 1 function shows it.
  filled: no function shows it, both neighbours have the same shift. Anything else is left out.
--links adds every function that touches a linked class (pe_flow.py), not only its virtual ones.
Its `known` values, read by hand in both executables, go into the table as they are (confidence `reviewed`).
--truth compares the result with offsets known from the running game: {"fields": {"Class": {"0xelf": "0xpe"}},
"image": {"0xelf": "0xrva"}}.
"""
import argparse
import array
import bisect
import collections
import importlib.util
import json
import multiprocessing
import os
import pathlib
import re
import struct
import sys

HERE = pathlib.Path(__file__).resolve().parent


def _load(name):
    spec = importlib.util.spec_from_file_location(name, HERE / (name + '.py'))
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


xmap = _load('cross_platform_map')
migrate = _load('linux_build_migrate')
pe_flow = _load('pe_flow')

ACCEPT = {'high', 'medium'}
SHIFTS = range(-0x200, 0x404, 4)
CHANGE = 1.0            # cost of another shift than the member before
ODD = 1.0               # more when the new shift is no multiple of 8
FAR = 1 / 0x80          # more per byte of a shift beyond 0x40
MISS = 0.35             # a function uses the member on Linux and nothing at this shift on Windows
WIN_CLOBBERED = frozenset({'rax', 'rcx', 'rdx', 'r8', 'r9', 'r10', 'r11'})


def itanium_name(msvc):
    """N3Foo3BarE for .?AVBar@Foo@@; None for templates and anonymous namespaces."""
    m = re.fullmatch(r'\.\?A[VU]([A-Za-z0-9_@]+)@@', msvc)
    if not m:
        return None
    parts = m.group(1).split('@')[::-1]
    if not all(re.fullmatch(r'[A-Za-z_][A-Za-z0-9_]*', p) for p in parts):
        return None
    body = ''.join(f'{len(p)}{p}' for p in parts)
    return body if len(parts) == 1 else f'N{body}E'


class PE(xmap.Image):
    kind = 'pe'

    def __init__(self, path):
        super().__init__(path)
        d = self.data
        e = struct.unpack_from('<I', d, 0x3C)[0]
        if d[:2] != b'MZ' or d[e:e + 4] != b'PE\0\0' or struct.unpack_from('<H', d, e + 4)[0] != 0x8664:
            raise SystemExit(f'{path}: not an x64 PE file')
        count, optsize, opt = struct.unpack_from('<H', d, e + 6)[0], struct.unpack_from('<H', d, e + 20)[0], e + 24
        self.base = struct.unpack_from('<Q', d, opt + 24)[0]
        for k in range(count):
            o = opt + optsize + 40 * k
            name = d[o:o + 8].rstrip(b'\0').decode(errors='replace')
            vsize, va, rsize, rptr = struct.unpack_from('<IIII', d, o + 8)
            flags = struct.unpack_from('<I', d, o + 36)[0]
            kind = ('text' if flags & 0x20000000 else 'data' if flags & 0x80000000 else
                    'rodata' if name == '.rdata' else 'meta')
            raw = min(vsize, rsize)
            self.sections.append(xmap.Section('', name, self.base + va, raw, rptr, False, kind))
            if vsize > raw and kind == 'data':
                self.sections.append(xmap.Section('', name + '.bss', self.base + va + raw, vsize - raw, 0, True, 'bss'))
        self.names = {}
        self.points, self.index = self._rtti()
        self._functions(struct.unpack_from('<II', d, opt + 112 + 8 * 3))

    def _rtti(self):
        """vtables by type name, in the form of cross_platform_map.vtables."""
        d, types = self.data, {}
        for m in re.finditer(rb'\.\?A[VU][^\0]{1,400}?@@\0', d):
            a = self.address(m.start())
            if a is not None:
                types[a - 16 - self.base] = m.group()[:-1].decode(errors='replace')
        locators, points = {}, collections.defaultdict(list)
        ro = [s for s in self.sections if s.kind == 'rodata']
        for s in ro:
            w = array.array('I', d[s.off:s.off + s.size // 4 * 4])
            first = s.addr - self.base
            for i in range(len(w) - 5):
                if w[i] == 1 and w[i + 5] == first + 4 * i and w[i + 3] in types:
                    locators[s.addr + 4 * i] = (types[w[i + 3]], w[i + 1])
        for s in ro:
            q = array.array('Q', d[s.off:s.off + s.size // 8 * 8])
            for i, v in enumerate(q):
                if v in locators:
                    name, offset = locators[v]
                    points[itanium_name(name) or name].append((offset, s.addr + 8 * i + 8))
        out, index = {}, {}
        for name, found in points.items():
            found.sort()
            out[name] = [a for _, a in found]
            for i, (offset, a) in enumerate(found):
                index[a] = (name, i, -offset)
        return out, index

    def address(self, offset):
        for s in self.sections:
            if not s.nobits and s.off <= offset < s.off + s.size:
                return s.addr + offset - s.off
        return None

    def _functions(self, pdata):
        """Starts and ends from the unwind table, then the leaf functions it does not list: vtable slots."""
        self.ends = {}
        for k in range(pdata[1] // 12):
            begin, end, info = struct.unpack('<III', self.read(self.base + pdata[0] + 12 * k, 12))
            head = self.read(self.base + info, 1) if begin else None
            if not head:
                continue
            if head[0] >> 3 & 4 and self.ends.get(self.last, 0) == self.base + begin:
                self.ends[self.last] = self.base + end      # a further part of the function before
                continue
            self.last = self.base + begin
            self.ends[self.last] = self.base + end
        listed = sorted(self.ends)
        leaves = set()
        for points in self.points.values():
            for p in points:
                for v in xmap.vtable_slots(self, p):
                    i = bisect.bisect_right(listed, v) - 1
                    if v not in self.ends and (i < 0 or v >= self.ends[listed[i]]):
                        leaves.add(v)
        self.starts = sorted(set(listed) | leaves)

    def function_end(self, start):
        end = self.ends.get(start)
        return end if end is not None else min(super().function_end(start), start + 0x200)


def accesses(insns, seeds, clobbered, globals_=(), via=None):
    """{offset: set of sizes} taken on the object pointer. The pointer is followed through copies, additions,
    `lea`, spills to the stack, loads of the `globals_` variables and, with via=(parent offset), through the
    parent's field. Sizes: b w d q x, `l` for an address."""
    held = {r: 0 for r in seeds} if via is None else {}
    parent = {r: 0 for r in seeds} if via is not None else {}
    slots, addr, out = {}, set(), collections.defaultdict(set)
    globals_ = set(globals_)
    for a, size, mn, ops in insns:
        if '[' in ops and 'rip' not in ops:
            m = xmap.MEM.search(ops)
            base, disp, index = _memory(m.group(2))
            if base in held:
                kind = 'l' if mn == 'lea' else (m.group(1) or 'q')[0]
                out[held[base] + disp].add(kind if index is None else 'i')
        if mn == 'call':
            for table in (held, parent):
                for r in [r for r in table if r in clobbered]:
                    del table[r]
            addr -= set(clobbered)
            continue
        if mn in xmap.NO_DEST or mn.startswith('j') or not ops:
            continue
        parts = xmap.split_operands(ops)
        src = parts[1] if len(parts) > 1 else ''
        if '[' in parts[0]:
            m = xmap.MEM.search(parts[0])
            if m and re.match(r'(rsp|rbp)\b', m.group(2)):
                slots.pop(m.group(2), None)
                r = xmap.canon(src)
                if mn == 'mov' and (r in held or r in parent):
                    slots[m.group(2)] = (r in held, held.get(r, parent.get(r)))
            continue
        dst = xmap.canon(parts[0])
        if dst is None:
            continue
        new = None      # (is object, offset)
        point = False
        if mn == 'mov' and src in xmap.REG64:
            r = xmap.canon(src)
            new = (True, held[r]) if r in held else (False, parent[r]) if r in parent else None
            point = r in addr
        elif mn == 'mov' and src.startswith('qword ptr ['):
            inner = xmap.MEM.search(src).group(2)
            if inner.startswith('rip'):
                if xmap.rip_target(a, size, src) in globals_:
                    new = (via is None, 0)
            elif inner in slots:
                new = slots[inner]
            else:
                base, disp, index = _memory(inner)
                if base in addr and disp == 0 and index is None:
                    new = (via is None, 0)
                elif via is not None and base in parent and index is None and parent[base] + disp == via:
                    new = (True, 0)
        elif mn == 'lea' and src.startswith('['):
            inner = xmap.MEM.search(src).group(2)
            if inner.startswith('rip'):
                point = xmap.rip_target(a, size, src) in globals_
            else:
                base, disp, index = _memory(inner)
                if index is None and base in held:
                    new = (True, held[base] + disp)
                elif index is None and base in parent:
                    new = (False, parent[base] + disp)
        elif mn in ('add', 'sub') and xmap.NUMBER.match(src):
            step = int(src, 0) * (1 if mn == 'add' else -1)
            new = (True, held[dst] + step) if dst in held else (False, parent[dst] + step) if dst in parent else None
        for table in (held, parent):
            table.pop(dst, None)
        addr.discard(dst)
        if new is not None:
            (held if new[0] else parent)[dst] = new[1]
        if point:
            addr.add(dst)
    return {x: s for x, s in out.items() if 0 <= x < 0x20000}


def _memory(inner):
    """(base register, displacement, index or None) of a memory operand's inside."""
    base, disp, index = None, 0, None
    for sign, term in re.findall(r'([+-]?) ?([^ +-]+)', inner):
        if xmap.NUMBER.match(term):
            disp += int(term, 0) * (-1 if sign == '-' else 1)
        elif base is None and '*' not in term:
            base = xmap.canon(term)
        else:
            index = term
    return base, disp, index


def shifts(pairs, wanted=()):
    """{Linux offset: (Windows offset, confidence, note)} from [(Linux accesses, Windows accesses)] of the
    paired functions. See the module text for the method."""
    offsets = sorted({x for a, _ in pairs for x in a} | set(wanted))
    if not offsets:
        return {}
    states = list(SHIFTS)
    gain = {x: [0.0] * len(states) for x in offsets}
    hits = {x: collections.Counter() for x in offsets}
    for a, b in pairs:
        if not a or not b:
            continue
        ys = sorted(b)
        for x, kinds in a.items():
            near = bisect.bisect_right(ys, x + 0x200) - bisect.bisect_left(ys, x - 0x200)
            chance = min(near / 128, 0.6)       # a function that touches everything proves little
            row = gain[x]
            for i, s in enumerate(states):
                other = b.get(x + s)
                if other is None:
                    row[i] -= MISS
                elif kinds & other:
                    row[i] += 1 - chance
                    hits[x][s] += 1
                else:
                    row[i] += 0.3 * (1 - chance)
    n = len(states)
    step = [CHANGE + (ODD if s % 8 else 0) + max(0, abs(s) - 0x40) * FAR for s in states]

    def run(order):
        out, prev = {}, [0.0 if s == 0 else -c for s, c in zip(states, step)]
        for x in order:
            best = max(prev)
            before = [max(prev[i], best - step[i]) for i in range(n)]
            out[x] = before
            prev = [before[i] + gain[x][i] for i in range(n)]
        return out
    fore = run(offsets)
    # backward: leaving a state for another costs the entry cost of the state entered
    back, prev = {}, [0.0] * n
    for x in reversed(offsets):
        back[x] = prev
        here = [prev[i] + gain[x][i] for i in range(n)]
        best = max(here[i] - step[i] for i in range(n))
        prev = [max(here[i], best) for i in range(n)]
    out = {}
    for x in offsets:
        total = [fore[x][i] + gain[x][i] + back[x][i] for i in range(n)]
        i = max(range(n), key=lambda k: (total[k], -abs(states[k])))
        margin = total[i] - max(total[k] for k in range(n) if k != i)
        seen = hits[x][states[i]]
        conf = ('high' if margin >= 2.5 and seen >= 2 else 'medium' if margin >= 1 and seen else
                'filled' if margin >= 0.9 and not any(hits[x].values()) else None)
        out[x] = (x + states[i], conf, f'shift {states[i]:+#x}, distance {margin:.1f}, {seen} functions')
    return out


_SHARED = []


def _follow(side):
    return _SHARED[0]._follow(side)


class Matcher(xmap.Matcher):
    """cross_platform_map.Matcher with an ELF as the source and a PE as the target."""

    def __init__(self, elf, pe, cache_dir=None, log=True):
        elf.names = getattr(elf, 'names', {})
        self.slots_of = {}
        for slot, value in getattr(elf, 'relative', {}).items():
            s = elf.section_of(slot)
            if s is not None and s.name == '.got':
                self.slots_of.setdefault(value, []).append(slot)
        self._access = {}
        self.flow = ({}, {})
        real = xmap.vtables
        xmap.vtables = lambda img: (img.points, img.index) if img.kind == 'pe' else real(img)
        try:
            super().__init__(elf, pe, cache_dir, log=log)
        finally:
            xmap.vtables = real

    # -- functions -------------------------------------------------------------
    def _match_functions(self):
        self.mstr, self.estr = self._string_users(self.mac, self.mix), self._string_users(self.elf, self.eix)
        self.sets = [collections.defaultdict(set), collections.defaultdict(set)]
        for users, sets in zip((self.mstr, self.estr), self.sets):
            for s, fs in users.items():
                if len(fs) <= 40 and re.fullmatch(rb'[\x20-\x7e\n\t]{4,}', s):
                    for f in fs:
                        sets[f].add(s)
        # functions nearly everything calls are inlined or wrapped differently: they say nothing about order
        self.common = [self._popular(self.mix), self._popular(self.eix)]
        n = self._accept(self._majority(self.string_pairs()), 'unique-string')
        self.say(f'  function pairs from unique strings: {n}')
        n = self._accept(self._string_sets(), 'string-set')
        self.say(f'  function pairs from string sets: {n}')
        n = self._accept(self._majority(self.vtable_pairs()), 'vtable-slot')
        self.say(f'  function pairs from vtable slots: {n}')
        for rnd in range(14):
            n = self._propagate()
            self.say(f'  callee propagation round {rnd + 1}: +{n} (total {len(self.fmap)})')
            if n < 5:
                break

    @staticmethod
    def _popular(index):
        calls = collections.Counter(t for _, cs, _ in index.values() for t in set(cs))
        return {t for t, n in calls.items() if n > 1500}

    @staticmethod
    def _majority(candidates):
        """a -> b where b has three times the votes of any other candidate of a, and a of any other of b."""
        back = collections.defaultdict(collections.Counter)
        for a, c in candidates.items():
            for b, n in c.items():
                back[b][a] += n
        out = {}
        for a, c in candidates.items():
            (b, n), *rest = c.most_common(2)
            (a2, n2), *rest2 = back[b].most_common(2)
            if a2 == a and (not rest or n >= 3 * rest[0][1]) and (not rest2 or n2 >= 3 * rest2[0][1]):
                out[a] = b
        return out

    def _size_ok(self, f, g):
        if not super()._size_ok(f, g):
            return False
        a, b = self.sets[0].get(f, set()), self.sets[1].get(g, set())
        return not (len(a) >= 2 and len(b) >= 2 and not a & b)

    def _string_sets(self):
        found = [collections.defaultdict(list), collections.defaultdict(list)]
        for sets, by in zip(self.sets, found):
            for f, s in sets.items():
                if len(s) >= 2:
                    by[frozenset(s)].append(f)
        return {fs[0]: found[1][s][0] for s, fs in found[0].items()
                if len(fs) == 1 and len(found[1].get(s, ())) == 1}

    def _slots(self, mp, ep):
        """Paired slots of two vtables. Itanium lists the destructor twice, MSVC once."""
        ms, es = xmap.vtable_slots(self.mac, mp), xmap.vtable_slots(self.elf, ep)
        if len(ms) == len(es):
            return list(zip(ms, es))
        if len(ms) != len(es) + 1:
            return []
        for k in range(len(es)):
            if isinstance(ms[k + 1], int) and any(
                    self.mac.imports.get(t, '').startswith('_ZdlPv') for t in self.mix.get(ms[k + 1], (0, ()))[1]):
                return list(zip(ms[:k] + ms[k + 1:], es)) if k else list(zip([ms[0]] + ms[2:], es))
        size = lambda index, f: index.get(f, (1,))[0] or 1
        def fit(k):
            return sum(min(size(self.mix, a), size(self.eix, b)) / max(size(self.mix, a), size(self.eix, b))
                       for a, b in zip(ms[:k] + ms[k + 1:], es) if isinstance(a, int))
        k = max(range(len(ms)), key=fit)
        return list(zip(ms[:k] + ms[k + 1:], es))

    def vtable_pairs(self):
        cand = collections.defaultdict(collections.Counter)
        used = 0
        for cls, mpts in self.mvt.items():
            epts = self.evt.get(cls)
            if not epts:
                continue
            for mp, ep in zip(mpts, epts) if len(mpts) == len(epts) else [(mpts[0], epts[0])]:
                pairs = self._slots(mp, ep)
                used += bool(pairs)
                for a, b in pairs:
                    if isinstance(a, int) and isinstance(b, int):
                        cand[a][b] += 1
        self.say(f'  vtables compared slot by slot: {used}')
        return cand

    def _label(self, img, t, side):
        if t in self.common[side]:
            return 'C'
        if side == 0:
            return 'M:%x' % t if t in self.fmap else 'U'
        return 'M:%x' % self.rmap[t] if t in self.rmap else 'U'

    def _propagate(self):
        if not getattr(self, 'filtered', False):
            for index, img, common in ((self.mix, self.mac, self.common[0]), (self.eix, self.elf, self.common[1])):
                for f, (n, calls, refs) in index.items():
                    index[f] = (n, tuple(t for t in calls if t not in img.imports and t not in common), refs)
            self.filtered = True
        return super()._propagate()

    # -- globals ---------------------------------------------------------------
    def global_users(self, a):
        targets = {a, *self.slots_of.get(a, ())}
        return {f for t in targets for f in self.mrefs.get(t, ())}, targets

    def _width(self, functions, target, side, sample=16):
        """The size word ('qword', 'byte', ...) the shortest of these functions read or write the variable with."""
        img, dis = (self.mac, self.mdis) if side == 0 else (self.elf, self.edis)
        seen = collections.Counter()
        for f in sorted(functions, key=lambda f: img.function_end(f) - f)[:sample]:
            for a, size, mn, ops in dis(f):
                if 'ptr [rip' in ops and xmap.rip_target(a, size, ops) == target:
                    seen[ops[:ops.index(' ptr [rip')].split()[-1]] += 1
        return seen.most_common(1)[0][0] if seen else None

    def map_global(self, rel):
        users, _ = self.global_users(self.mac.absolute(rel))
        paired = [self.fmap[f] for f in users if f in self.fmap]
        votes = collections.Counter()
        for g in paired:
            for t in set(self.eix[g][2]):
                s = self.elf.section_of(t)
                if s is not None and s.kind in ('data', 'bss'):
                    votes[t] += 1
        scored = []
        for t, n in votes.items():
            others = sum(1 for g in self.erefs[t] if g in self.rmap)
            scored.append((2 * n / (len(paired) + others), n, t))
        # the flags and counters beside a pointer are used by the same functions: keep what is read at its width
        wide = self._width(users, self.mac.absolute(rel), 0)
        scored = [row for row in sorted(scored, reverse=True)[:6]
                  if wide is None or self._width(self.erefs[row[2]], row[2], 1) == wide]
        notes = [f'{len(users)} functions use it, {len(paired)} paired',
                 ', '.join(f'{self.elf.rel(t):#x}: {n} ({v:.2f})' for v, n, t in scored[:3])]
        if scored:
            v, n, t = scored[0]
            second = scored[1][0] if len(scored) > 1 else 0
            conf = ('high' if n >= 3 and v >= 0.4 and v >= 1.5 * second else
                    'medium' if n >= 2 and v >= 0.3 and v >= 1.3 * second else None)
            if conf:
                return dict(status='mapped', elf=t, method='shared-users', confidence=conf, notes=notes)
        return dict(status='unresolved', notes=notes)

    # -- fields ----------------------------------------------------------------
    def _taken(self, side, f, seeds, globals_, via):
        key = (side, f, seeds, tuple(sorted(globals_)), via)
        if key not in self._access:
            insns = (self.mdis if side == 0 else self.edis)(f)
            self._access[key] = accesses(insns, seeds, xmap.CALL_CLOBBERED if side == 0 else WIN_CLOBBERED,
                                         globals_, via)
        return self._access[key]

    def follow(self, links, cache_dir):
        """Walk both images along the links (pe_flow.py), one process each."""
        self.callers = []
        for img in (self.mac, self.elf):
            callers = collections.defaultdict(set)
            for f, (_, calls, _) in xmap.build_index(img, cache_dir).items():
                for t in calls:
                    callers[t].add(f)
            self.callers.append(callers)
        names = set(links['globals']) | {row[3] for row in links['links']}
        more = links.get('methods', {})             # classes derived from a linked one: their functions take it too
        methods = {f: c for c in names for d in [*more.get(c, ()), c] for f in self.class_functions(f'{len(d)}{d}')}
        self.links = links, (methods, {self.fmap[f]: c for f, c in methods.items() if f in self.fmap})
        if hasattr(os, 'fork'):
            _SHARED[:] = [self]             # the children inherit the images, nothing large is sent to them
            with multiprocessing.get_context('fork').Pool(2) as pool:
                self.flow = tuple(pool.map(_follow, (0, 1)))
        else:
            self.flow = self._follow(0), self._follow(1)
        self.say(f'  objects followed through {len(self.flow[0])} and {len(self.flow[1])} functions')

    def _follow(self, side):
        links, methods = self.links
        img, refs = (self.mac, self.mrefs) if side == 0 else (self.elf, self.erefs)
        holders, starts = {}, set()
        for cls, places in links['globals'].items():
            a = img.absolute(int(places[side], 16))
            holders[a] = cls
            starts |= set(refs.get(a, ()))
            for slot in self.slots_of.get(a, ()) if side == 0 else ():
                holders[slot] = '&' + cls
                starts |= set(refs.get(slot, ()))
        steps = {(row[0], int(row[1 + side], 16)): (row[3], row[4]) for row in links['links']}
        return pe_flow.Flow(img, self.mdis if side == 0 else self.edis, self.callers[side], steps, holders,
                            methods[side]).run(starts).taken

    def map_class(self, cls=None, anchors=(), context=(), via=None, wanted=()):
        source = via[0] if via is not None else dict(cls=cls, anchors=anchors, context=context)
        jobs = {}       # function -> (seeds on Linux, on Windows, globals on Linux, on Windows)
        for f in set(self.class_functions(source['cls'])) | {self.mac.absolute(x) for x in source['anchors']} \
                if source['cls'] or source['anchors'] else ():
            jobs[f] = (('rdi',), ('rcx',), (), ())
        for c in source['context']:
            users, targets = self.global_users(self.mac.absolute(c))
            there = self.map_global(c)
            if there['status'] != 'mapped':
                continue
            for f in users:
                jobs.setdefault(f, ((), (), tuple(targets), (there['elf'],)))
        pairs, name = [], re.sub(r'^\d+', '', source['cls'] or '') if via is None else None
        for f, taken in self.flow[0].items():
            g = self.fmap.get(f)
            if name in taken and name in self.flow[1].get(g, ()):
                pairs.append((taken[name], self.flow[1][g][name]))
                jobs.pop(f, None)
        for f, (ms, es, mg, eg) in jobs.items():
            g = self.fmap.get(f)
            if g is not None:
                pairs.append((self._taken(0, f, ms, mg, via[1] if via else None),
                              self._taken(1, g, es, eg, via[2] if via else None)))
        out = {}
        for x, (y, conf, note) in shifts(pairs, wanted).items():
            out[x] = dict(status='mapped' if conf else 'unresolved', elf=y, confidence=conf, notes=[note])
        return out, len(pairs)


def disordered(pairs, sure=()):
    """The keys that do not fit the others: both compilers keep the members of a class in one order, so the places on
    Windows rise with the places on Linux. What lies on every longest rising chain stays, a `sure` key counts for all
    found ones."""
    spots = sorted(set(pairs.values()))
    weight = {s: sum(1000 if k in sure else 1 for k, v in pairs.items() if v == s) for s in spots}
    rises = lambda a, b: a[0] < b[0] and a[1] < b[1]
    up, down = {}, {}
    for s in spots:
        up[s] = weight[s] + max((up[t] for t in up if rises(t, s)), default=0)
    for s in reversed(spots):
        down[s] = weight[s] + max((down[t] for t in down if rises(s, t)), default=0)
    longest = max(up.values(), default=0)
    on = [s for s in spots if up[s] + down[s] - weight[s] == longest]
    keep = {s for s in on if all(s == t or rises(s, t) or rises(t, s) for t in on)}
    return {k for k, v in pairs.items() if v not in keep}


def move_table(m, table, scan, hints, extra, known=None):
    """The Windows table for a Linux one: the same keys, every value that is found."""
    image, fields, report = {}, {}, dict(image={}, classes={})
    conf = dict(image={}, fields={})
    starts = set(m.mac.starts)
    for key, val in sorted(table['image'].items()):
        v = int(val, 16)
        c = migrate.classify_elf(m.mac, v, m.mvt_index, starts)
        r = getattr(m, 'map_' + c['kind'])(v)
        ok = r['status'] == 'mapped' and (r['confidence'] in ACCEPT)
        if ok:
            image[key] = hex(m.elf.rel(r['elf']))
            conf['image'][key] = r['confidence']
        report['image'][key] = dict(kind=c['kind'], linux=val, windows=image.get(key), notes=r.get('notes', []),
                                    rtti=c.get('rtti'))
    specs = migrate.class_specs(m, table, scan, hints, extra)
    done, waiting = set(), list(specs)
    while waiting:
        ready = [n for n in waiting if not specs[n]['via'] or specs[n]['via']['parent'] in done] or waiting
        for cls in ready:
            sp, offs = specs[cls], table['fields'][cls]
            wanted = {int(v, 16) for v in offs.values()}
            via = None
            if sp['via']:
                parent, key = sp['via']['parent'], hex(xmap.parse_int(sp['via']['offset']))
                here, there = table['fields'].get(parent, {}).get(key), fields.get(parent, {}).get(key)
                if here is None or there is None or parent not in specs:
                    report['classes'][cls] = dict(reason=f'parent field {parent}+{key} not found', missing=sorted(offs))
                    continue
                via = (specs[parent], int(here, 16), int(there, 16))
            if not (sp['cls'] or sp['context'] or sp['anchors'] or via):
                report['classes'][cls] = dict(reason='nothing in the code names this class', missing=sorted(offs))
                continue
            res, count = m.map_class(sp['cls'], sp['anchors'], sp['context'], via, wanted)
            got = {}
            for key, val in offs.items():
                r = res.get(int(val, 16))
                if r and r['confidence'] in ('high', 'medium', 'filled'):
                    got[key] = r
            if got:
                fields[cls] = {k: hex(r['elf']) for k, r in got.items()}
                conf['fields'][cls] = {k: r['confidence'] for k, r in got.items()}
            report['classes'][cls] = dict(rtti=sp['cls'], functions=count, missing=sorted(set(offs) - set(got)),
                                          notes={k: r['notes'][0] for k, r in got.items()})
        done |= set(ready)
        waiting = [n for n in waiting if n not in done]
    for cls, values in (known or {}).items():
        fields.setdefault(cls, {}).update(values)
        conf['fields'].setdefault(cls, {}).update(dict.fromkeys(values, 'reviewed'))
    for cls, got in fields.items():
        out_of_order = disordered({k: (int(table['fields'].get(cls, {}).get(k, '0'), 16), int(v, 16)) for k, v in got.items()
                                   if k in table['fields'].get(cls, {})}, set((known or {}).get(cls, ())))
        for key in out_of_order:
            del got[key], conf['fields'][cls][key]
        if out_of_order:
            report['classes'].setdefault(cls, {})['out_of_order'] = sorted(out_of_order)
    return dict(image=image, fields=fields, confidence=conf), report


def compare(m, truth, specs):
    """Every known offset against what the matcher finds: rows (class, linux, known, found, confidence)."""
    rows = []
    for cls, known in truth.get('fields', {}).items():
        sp = specs.get(cls) or dict(cls=cls if cls in m.mvt else None, context=[], anchors=[], via=None)
        res, _ = m.map_class(sp['cls'], sp['anchors'], sp['context'], None, {int(x, 16) for x in known})
        for x, y in known.items():
            r = res.get(int(x, 16))
            rows.append((cls, x, y, hex(r['elf']) if r and r['confidence'] else None, r and r['confidence'],
                         r and r['notes'][0]))
    for x, y in truth.get('image', {}).items():
        r = m.map_global(int(x, 16))
        rows.append(('image', x, y, hex(m.elf.rel(r['elf'])) if r['status'] == 'mapped' else None,
                     r.get('confidence'), r['notes'][-1]))
    return rows


def main(argv=None):
    p = argparse.ArgumentParser(description=__doc__.split('\n')[0])
    p.add_argument('elf')
    p.add_argument('pe')
    p.add_argument('--table', required=True)
    p.add_argument('--extra', help='{macOS key: Linux value} for globals of the core layouts outside the table')
    p.add_argument('--hints', default=str(HERE / 'data' / 'xlayout-hints-1.19.4.1.json'))
    p.add_argument('--src', default=str(HERE.parent / 'native' / 'src'))
    p.add_argument('--links', help='how the game reaches its objects (data/pe-links-*.json)')
    p.add_argument('--out-table')
    p.add_argument('--report')
    p.add_argument('--truth')
    p.add_argument('--cache', default=os.environ.get('XMAP_CACHE', str(pathlib.Path.home() / '.cache' / 'hoi4-xmap')))
    a = p.parse_args(argv)
    read = lambda path: json.loads(pathlib.Path(path).read_text()) if path else {}
    table, extra = read(a.table), read(a.extra)
    m = Matcher(xmap.load_image(a.elf), PE(a.pe), a.cache)
    if m.mac.identity != table['build_id']:
        raise SystemExit(f'{a.table} is for {table["build_id"]}, the ELF is {m.mac.identity}')
    if a.links:
        m.follow(read(a.links), a.cache)
    scan, hints = migrate._gen().scan(a.src), read(a.hints)
    if a.truth:
        rows = compare(m, read(a.truth), migrate.class_specs(m, table, scan, hints, extra))
        count = collections.Counter()
        for cls, x, y, found, conf, note in rows:
            verdict = 'open' if found is None else 'right' if found == y else 'WRONG'
            count[verdict, conf] += 1
            print(f'{verdict:5} {conf or "-":6} {cls}+{x} known {y} found {found} ({note})')
        print(dict(count))
    if a.out_table:
        out, report = move_table(m, table, scan, hints, extra, read(a.links).get('known'))
        migrator = _load('game_migrate')
        ident = migrator.identify(a.pe)
        out.update(build_id=ident['build_id'], sha256=ident['sha256'], game_version=table.get('game_version'),
                   system='windows')
        pathlib.Path(a.out_table).write_text(json.dumps(out, indent=1, sort_keys=True) + '\n', newline='\n')
        votes = collections.Counter(c for f in out['confidence']['fields'].values() for c in f.values())
        report['summary'] = dict(function_pairs=len(m.fmap), image=f"{len(out['image'])} of {len(table['image'])}",
                                 fields=f"{sum(votes.values())} of {sum(map(len, table['fields'].values()))}",
                                 confidence=dict(votes))
        print(json.dumps(report['summary']))
        if a.report:
            pathlib.Path(a.report).write_text(json.dumps(report, indent=1) + '\n', newline='\n')
    return 0


if __name__ == '__main__':
    sys.exit(main())
