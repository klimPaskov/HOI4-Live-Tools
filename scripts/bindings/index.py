"""Static indices over an x86-64 image for stage 1 (standard library only).

No disassembler: references are found by exact encodings whose target does not depend on the instruction start
(a RIP-relative disp32 is always followed by the end of the instruction, or by a known immediate size; a rel32
call or jump is five bytes). Every index is a candidate list; anchors and pins decide.
"""
import bisect
import re
import struct

# opcode + ModRM(mod=00, rm=101: [rip+disp32]); the disp32 ends the instruction
_RIP_NOIMM = re.compile(
    rb"(?:[\x8b\x8d\x89\x3b\x39\x03\x2b\x33\x85\x87\x63\x01\x29\x31\x09\x0b\x21\x23]"
    rb"|\x0f[\xb6\xb7\xbe\xbf\x10\x11\x28\x29\x2e\x2f\x54\x57\x58\x59\x5c\x5e\x6f\x7f\x12\x16])"
    rb"[\x05\x0d\x15\x1d\x25\x2d\x35\x3d]", re.S)
# FF /2 call [rip], FF /4 jmp [rip], FF /6 push [rip]
_RIP_FF = re.compile(rb"\xff[\x15\x25\x35]", re.S)
# group 2 shifts by 1 or cl (D0-D3) and the F6/F7 group without an immediate (/2../7: not, neg, mul, imul, div,
# idiv): rip ModRM, nothing after the displacement
_RIP_NOIMM2 = re.compile(rb"(?:[\xd0-\xd3][\x05\x0d\x15\x1d\x25\x2d\x35\x3d]|[\xf6\xf7][\x15\x1d\x25\x2d\x35\x3d])", re.S)
# opcode + rip ModRM + imm8 after the displacement (group 1 imm8, mov byte, bt group, shifts by imm8, imul imm8,
# test byte)
_RIP_IMM8 = re.compile(rb"(?:[\x80\x83\xc6\xc0\xc1\x6b][\x05\x0d\x15\x1d\x25\x2d\x35\x3d]|\x0f\xba[\x25\x2d\x35\x3d]"
                       rb"|\xf6[\x05\x0d])", re.S)
# opcode + rip ModRM + imm32 after the displacement (imm16 with an operand-size prefix 66, see _imm_size)
_RIP_IMM32 = re.compile(rb"(?:[\x81\xc7\x69][\x05\x0d\x15\x1d\x25\x2d\x35\x3d]|\xf7[\x05\x0d])", re.S)
_PATTERNS = ((_RIP_NOIMM, 0), (_RIP_NOIMM2, 0), (_RIP_FF, 0), (_RIP_IMM8, 1), (_RIP_IMM32, 4))


def _imm_size(buf, start, extra):
    """The immediate after the displacement: a 32-bit immediate is 16-bit when the operand-size prefix 66 precedes
    the opcode (directly or before a REX byte)."""
    if extra == 4:
        q = start - 1
        if q >= 0 and 0x40 <= buf[q] <= 0x4f:
            q -= 1
        if q >= 0 and buf[q] == 0x66:
            return 2
    return extra


def rip_operands(buf, base, lo, hi):
    """(displacement address, target) of every RIP-relative operand the patterns find in buf (loaded at base)."""
    out = []
    for rx, extra in _PATTERNS:
        for m in rx.finditer(buf):
            p = m.end()
            if p + 4 > len(buf):
                continue
            t = base + p + 4 + _imm_size(buf, m.start(), extra) + struct.unpack_from("<i", buf, p)[0]
            if lo <= t < hi:
                out.append((base + p, t))
    return out


class ImageIndex:
    def __init__(self, img):
        self.img = img
        self.code = img.code_sections()
        self.fn = sorted(set(a for a in img.function_starts if img.is_code(a)))
        self.fn_set = set(self.fn)
        stubs = [s for s in img.sections if (s.flags & 0xFF) == 0x8]
        self.stub_ranges = [(s.addr, s.end) for s in stubs]
        self._ptr = None
        self._rip = None
        self._calls = None
        self._calls_by_fn = None
        self._symmap = None
        self._addr_syms = None
        self._strcache = {}
        self._callers_cache = {}

    # -- functions -------------------------------------------------------------------------------------------------
    def function_containing(self, addr):
        i = bisect.bisect_right(self.fn, addr) - 1
        if i < 0:
            return None
        start = self.fn[i]
        end = self.function_end(start)
        return start if start <= addr < end else None

    def function_end(self, start):
        i = bisect.bisect_right(self.fn, start)
        sec = self.img.section_of(start)
        end = sec.end if sec else start
        if i < len(self.fn) and self.fn[i] < end:
            end = self.fn[i]
        return end

    def function_bytes(self, start):
        if start not in self.fn_set:
            return None
        return self.img.read(start, self.function_end(start) - start)

    def is_stub(self, addr):
        return any(a <= addr < b for a, b in self.stub_ranges)

    # -- symbols ---------------------------------------------------------------------------------------------------
    def symbols(self):
        if self._symmap is None:
            self._symmap = self.img.symbol_map()
        return self._symmap

    def names_at(self, addr):
        if self._addr_syms is None:
            m = {}
            for name, addrs in self.symbols().items():
                for a in addrs:
                    m.setdefault(a, []).append(name)
            self._addr_syms = m
        return self._addr_syms.get(addr, [])

    # -- strings ---------------------------------------------------------------------------------------------------
    def string_addrs(self, text, whole=True):
        """Addresses of `text` NUL-terminated in non-code sections. whole=True: the string starts after a NUL (or a
        section start), i.e. it is a complete defined string; whole=False: any occurrence ending in NUL."""
        key = (text, whole)
        if key in self._strcache:
            return self._strcache[key]
        pat = text.encode("latin-1") + b"\0"
        out = []
        data = self.img.data
        for s in self.img.data_sections():
            lo, hi = s.offset, s.offset + s.size
            p = data.find(pat, lo, hi)
            while p >= 0:
                if not whole or p == lo or data[p - 1] == 0:
                    out.append(s.addr + (p - lo))
                p = data.find(pat, p + 1, hi)
        self._strcache[key] = out
        return out

    # -- pointers in data ------------------------------------------------------------------------------------------
    def pointers_to(self, value):
        if self._ptr is None:
            self._build_ptr()
        return self._ptr.get(value, ())

    def _build_ptr(self):
        img = self.img
        lo = min(s.addr for s in img.sections)
        hi = max(s.end for s in img.sections)
        idx = {}
        data = img.data
        for s in img.data_sections():
            first = (s.addr + 7) & ~7
            off = s.offset + (first - s.addr)
            n = (s.offset + s.size - off) // 8
            if n <= 0:
                continue
            base = first
            for i, (v,) in enumerate(struct.iter_unpack("<Q", data[off:off + 8 * n])):
                if lo <= v < hi:
                    lst = idx.get(v)
                    if lst is None:
                        idx[v] = [base + 8 * i]
                    else:
                        lst.append(base + 8 * i)
        self._ptr = idx

    # -- code references -------------------------------------------------------------------------------------------
    def rip_refs_to(self, target):
        """Instruction addresses (displacement position) whose RIP-relative operand reaches target."""
        if self._rip is None:
            self._build_rip()
        return self._rip.get(target, ())

    def _build_rip(self):
        img = self.img
        idx = {}
        data = img.data
        lo = min(s.addr for s in img.sections)
        hi = max(s.end for s in img.sections)
        for s in self.code:
            for site, t in rip_operands(data[s.offset:s.offset + s.size], s.addr, lo, hi):
                lst = idx.get(t)
                if lst is None:
                    idx[t] = [site]
                else:
                    lst.append(site)
        self._rip = idx

    def functions_referencing(self, target):
        out = []
        for a in self.rip_refs_to(target):
            f = self.function_containing(a)
            if f is not None and f not in out:
                out.append(f)
        return out

    # -- direct calls and jumps ------------------------------------------------------------------------------------
    def _build_calls(self):
        """E8/E9 rel32 whose target is a function start or a stub: target -> [site], and per function an ordered list
        of (site, target, kind)."""
        img = self.img
        data = img.data
        calls = {}
        by_fn = {}
        fn = self.fn
        fn_set = self.fn_set
        stub_ranges = self.stub_ranges
        for s in self.code:
            buf = data[s.offset:s.offset + s.size]
            base = s.addr
            for op in (b"\xe8", b"\xe9"):
                kind = "call" if op == b"\xe8" else "jmp"
                p = buf.find(op)
                while p >= 0:
                    if p + 5 <= len(buf):
                        t = base + p + 5 + struct.unpack_from("<i", buf, p + 1)[0]
                        if t in fn_set or any(a <= t < b for a, b in stub_ranges):
                            site = base + p
                            calls.setdefault(t, []).append(site)
                            i = bisect.bisect_right(fn, site) - 1
                            if i >= 0:
                                by_fn.setdefault(fn[i], []).append((site, t, kind))
                    p = buf.find(op, p + 1)
        # calls through an import slot (call [rip+slot]: the Windows import table, ELF -fno-plt): recorded as a
        # call of the slot address, which stub_names names
        slots = img.stub_names
        for s in self.code:
            buf = data[s.offset:s.offset + s.size]
            base = s.addr
            p = buf.find(b"\xff\x15")
            while p >= 0:
                if p + 6 <= len(buf):
                    t = base + p + 6 + struct.unpack_from("<i", buf, p + 2)[0]
                    if t in slots:
                        site = base + p
                        calls.setdefault(t, []).append(site)
                        i = bisect.bisect_right(fn, site) - 1
                        if i >= 0:
                            by_fn.setdefault(fn[i], []).append((site, t, "call"))
                p = buf.find(b"\xff\x15", p + 1)
        for f, lst in by_fn.items():
            end = self.function_end(f)
            by_fn[f] = sorted((x for x in lst if x[0] < end), key=lambda x: x[0])
        self._calls = calls
        self._calls_by_fn = by_fn

    def callers_of(self, target):
        if self._calls is None:
            self._build_calls()
        if target in self._callers_cache:
            return self._callers_cache[target]
        out = []
        for site in self._calls.get(target, ()):
            f = self.function_containing(site)
            if f is not None:
                out.append(f)
        out = list(dict.fromkeys(out))
        self._callers_cache[target] = out
        return out

    def calls_in(self, fn, kinds=("call",)):
        """Ordered direct call (and/or tail jump) targets inside function fn."""
        if self._calls is None:
            self._build_calls()
        return [t for (_s, t, k) in self._calls_by_fn.get(fn, ()) if k in kinds]

    def call_sites_in(self, fn):
        if self._calls is None:
            self._build_calls()
        return list(self._calls_by_fn.get(fn, ()))

    def references_from(self, fn, target):
        """True when function fn reaches target by a direct call/jump or a RIP-relative operand."""
        end = self.function_end(fn)
        for a in self.rip_refs_to(target):
            if fn <= a < end:
                return True
        if self._calls is None:
            self._build_calls()
        for (_s, t, _k) in self._calls_by_fn.get(fn, ()):
            if t == target:
                return True
        return False

    def rip_targets_in(self, fn):
        """All RIP-relative targets referenced inside fn (slow path: scans only the function's bytes)."""
        b = self.function_bytes(fn)
        if b is None:
            return []
        lo = min(s.addr for s in self.img.sections)
        hi = max(s.end for s in self.img.sections)
        out = rip_operands(b, fn, lo, hi)
        out.sort()
        return out
