"""Follow game objects through the code of one image: which function takes which member of which class.

pe_match.py uses it for classes whose virtual functions say too little (CCountry has 11, but thousands of functions
read a country). A few links name how the game reaches an object: a global holds it, a member points to it, a
member is an array of pointers to it. From there each function is walked once with a class and an offset per
register. Calls hand the classes on to the function they call, a function that returns an object gives its callers
one. What two callers hand over differently stays unknown. Static, one pass per function, no branches followed:
it needs to be right most of the time only, because pe_match.py counts agreeing functions.
"""
import collections
import importlib.util
import pathlib
import re

_spec = importlib.util.spec_from_file_location('cross_platform_map',
                                               pathlib.Path(__file__).resolve().parent / 'cross_platform_map.py')
xmap = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(xmap)

ARGUMENTS = {'elf': ('rdi', 'rsi', 'rdx', 'rcx', 'r8', 'r9'), 'pe': ('rcx', 'rdx', 'r8', 'r9')}
CLOBBERED = {'elf': frozenset(xmap.CALL_CLOBBERED),
             'pe': frozenset({'rax', 'rcx', 'rdx', 'r8', 'r9', 'r10', 'r11'})}
TERM = re.compile(r'([+-]?) ?([^ +-]+)')


def memory(inner, cache={}):
    """(base, index, scale, displacement) of a memory operand's inside."""
    hit = cache.get(inner)
    if hit is None:
        base = index = None
        scale, disp = 1, 0
        for sign, term in TERM.findall(inner):
            if xmap.NUMBER.match(term):
                disp += int(term, 0) * (-1 if sign == '-' else 1)
            elif '*' in term:
                reg, times = term.split('*')
                index, scale = xmap.canon(reg), int(times, 0)
            elif base is None:
                base = xmap.canon(term)
            else:
                index = xmap.canon(term)
        hit = cache[inner] = (base, index, scale, disp)
    return hit


class Flow:
    """links: {(class, offset): (class, 'pointer' | 'array')}; globals_: {address: class}; methods: {function: class}."""

    def __init__(self, img, dis, callers, links, globals_, methods, limit=14000):
        self.dis, self.links, self.globals, self.limit = dis, links, globals_, limit
        self.kind = 'pe' if img.kind == 'pe' else 'elf'
        self.args, self.clobbered = ARGUMENTS[self.kind], CLOBBERED[self.kind]
        self.callers = callers
        self.entry = {f: {self.args[0]: (c, 0)} for f, c in methods.items()}
        self.fixed = set(self.entry)
        self.given = collections.defaultdict(dict)      # function -> {register: value or None when callers differ}
        self.returns = {}
        self.taken = {}                                 # function -> {class: {offset: set of sizes}}

    def run(self, starts, rounds=5):
        todo = set(starts) | set(self.entry)
        for _ in range(rounds):
            if not todo:
                break
            self.next = set()
            for f in sorted(todo):
                if f in self.taken or len(self.taken) < self.limit:
                    self.walk(f)
            todo = self.next
        return self

    def hand_over(self, target, held):
        if target in self.fixed:
            return
        seen = self.given[target]
        for r in self.args:
            v = held.get(r)
            v = v[1:] if v is not None and v[0] == 'o' else None
            if r not in seen:
                if v is not None:
                    seen[r] = v
                    self.next.add(target)
            elif v is not None and seen[r] is not None and seen[r] != v:
                seen[r] = None

    def walk(self, f):
        held = {r: ('o', *v) for r, v in (self.entry.get(f) or self.given.get(f) or {}).items() if v is not None}
        slots, out, back = {}, {}, []
        for a, size, mn, ops in self.dis(f):
            cell = None
            if '[' in ops:
                m = xmap.MEM.search(ops)
                inner = m.group(2)
                if inner.startswith('rip'):
                    at = xmap.rip_target(a, size, ops)
                    cls = self.globals.get(at)
                    if cls is not None:
                        cell = ('a', cls) if mn == 'lea' else ('o', cls, 0) if cls[0] != '&' else ('a', cls[1:])
                else:
                    base, index, scale, disp = memory(inner)
                    v = held.get(base)
                    if v is None and index is not None and scale == 1:
                        v, index = held.get(index), base
                    if v is None:
                        if base in ('rsp', 'rbp') and index is None:
                            cell = slots.get(inner)
                    elif v[0] == 'o':
                        _, cls, off = v
                        if mn == 'lea':
                            cell = ('o', cls, off + disp) if index is None else None
                        else:
                            if index is None and 0 <= off + disp < 0x20000:
                                out.setdefault(cls, {}).setdefault(off + disp, set()).add((m.group(1) or 'q')[0])
                            link = self.links.get((cls, off + disp)) if index is None else None
                            if link is not None:
                                cell = ('o', link[0], 0) if link[1] == 'pointer' else ('a', link[0])
                    elif v[0] == 'a':
                        cell = v if mn == 'lea' else ('o', v[1], 0)
            if mn == 'call' or mn == 'jmp':
                target = xmap.branch_target(ops)
                if target is not None and (mn == 'call' or target in self.callers):
                    self.hand_over(target, held)
                if mn == 'call':
                    for r in self.clobbered:
                        held.pop(r, None)
                    if target in self.returns:
                        held['rax'] = self.returns[target]
                continue
            if mn == 'ret':
                back.append(held.get('rax'))
                continue
            if mn in xmap.NO_DEST or not ops or mn[0] == 'j':
                continue
            parts = xmap.split_operands(ops)
            src = parts[1] if len(parts) > 1 else ''
            if '[' in parts[0]:
                m = xmap.MEM.search(parts[0])
                if m and m.group(2)[:3] in ('rsp', 'rbp'):
                    v = held.get(xmap.canon(src)) if mn == 'mov' else None
                    if v is None:
                        slots.pop(m.group(2), None)
                    else:
                        slots[m.group(2)] = v
                continue
            dst = xmap.canon(parts[0])
            if dst is None:
                continue
            new = None
            if '[' in src:
                if mn == 'lea' or (mn == 'mov' and src.startswith('qword')):
                    new = cell
            elif mn == 'mov' and src in xmap.REG64:
                new = held.get(xmap.canon(src))
            elif mn in ('add', 'sub'):
                v = held.get(dst)
                if v is not None and v[0] == 'o' and xmap.NUMBER.match(src):
                    new = ('o', v[1], v[2] + int(src, 0) * (1 if mn == 'add' else -1))
                elif v is not None and v[0] == 'a':
                    new = v
            if new is None:
                held.pop(dst, None)
            else:
                held[dst] = new
        self.taken[f] = out
        known = {v for v in back if v is not None}
        if len(known) == 1 and f not in self.returns:
            v = known.pop()
            if v[0] == 'o' and v[2] == 0:
                self.returns[f] = v
                self.next |= self.callers.get(f, set())
