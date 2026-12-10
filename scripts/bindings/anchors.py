"""Anchor resolution and pin checks for binding ids (stage 1, standard library only).

An anchor turns facts that survive a recompile (an RTTI class name, an exported symbol, a unique string, a relation
to another resolved id) into candidate values. A pin is an independent check that must hold at the resolved value.
Slot numbers and field offsets are always resolved values of their own ids, never constants of the schema.
See docs/dev/BINDINGS.md for the meaning of every kind.
"""
import re
import struct

STAGE2 = "stage2"


class Missing(Exception):
    """A dependency of the anchor is not resolved."""


def h(v):
    return "0x%x" % v if isinstance(v, int) and v >= 0 else str(v)


_TPL = re.compile(r"(\d+)([A-Za-z_]\w*)I((?:\d+[A-Za-z_]\w*)+)E$")


def _plain_names(enc):
    out, i = [], 0
    while i < len(enc):
        j = i
        while j < len(enc) and enc[j].isdigit():
            j += 1
        if j == i:
            return None
        n = int(enc[i:j])
        out.append(enc[j:j + n])
        i = j + n
    return out if i == len(enc) else None


def itanium_to_msvc(name):
    """Itanium RTTI name of a plain or namespaced class, or of a one-level template over plain classes ->
    the MSVC type descriptor names (class, struct); other forms -> []."""
    m = _TPL.match(name)
    if m and int(m.group(1)) == len(m.group(2)):
        args = _plain_names(m.group(3))
        if args:
            body = "?$%s@%s@@" % (m.group(2), "".join("V%s@@" % x for x in args))
            return [".?AV" + body, ".?AU" + body]
    parts, i = [], 0
    nested = name.startswith("N") and name.endswith("E")
    body = name[1:-1] if nested else name
    while i < len(body):
        j = i
        while j < len(body) and body[j].isdigit():
            j += 1
        if j == i:
            return []
        n = int(body[i:j])
        parts.append(body[j:j + n])
        i = j + n
    if i != len(body) or not parts or (len(parts) > 1 and not nested) :
        return []
    tail = "@".join(reversed(parts)) + "@@"
    return [".?AV" + tail, ".?AU" + tail]


def msvc_to_itanium(dec):
    """MSVC type descriptor name -> the Itanium spelling ids use (plain and namespaced classes, one-level templates
    over plain classes); else unchanged."""
    m = re.match(r"\.\?A[VU]\?\$([A-Za-z_]\w*)@((?:[VU][A-Za-z_]\w*@@)+)@@$", dec or "")
    if m:
        args = re.findall(r"[VU]([A-Za-z_]\w*)@@", m.group(2))
        return "%d%sI%sE" % (len(m.group(1)), m.group(1), "".join("%d%s" % (len(x), x) for x in args))
    if not dec or not (dec.startswith(".?AV") or dec.startswith(".?AU")) or not dec.endswith("@@") or "?$" in dec:
        return dec
    parts = list(reversed(dec[4:-2].split("@")))
    if any(not p for p in parts):
        return dec
    enc = "".join("%d%s" % (len(p), p) for p in parts)
    return "N%sE" % enc if len(parts) > 1 else enc


class Resolver:
    def __init__(self, img, ix):
        self.img = img
        self.ix = ix
        self.values = {}   # id -> resolved value (int), only for pinned or unpinned-unique results
        self._ti_cache = {}

    # -- helpers ---------------------------------------------------------------------------------------------------
    def dep(self, ident):
        if ident not in self.values:
            raise Missing(ident)
        return self.values[ident]

    def int_or_dep(self, v):
        if isinstance(v, int):
            return v
        if isinstance(v, str) and v.startswith("0x"):
            return int(v, 16)
        return self.dep(v)

    @property
    def msvc(self):
        return getattr(self.img, "format", "macho") == "pe"

    def _cols(self):
        """MSVC complete object locators: type descriptor -> [(locator, sub-object offset)], and the set of all."""
        if getattr(self, "_col_index", None) is None:
            idx, allc = {}, set()
            img = self.img
            for sec in img.data_sections():
                buf = img.data[sec.offset:sec.offset + sec.raw_size]
                words = struct.unpack_from("<%dI" % (len(buf) // 4), buf)
                rva0 = sec.addr - img.base
                for i in range(len(words) - 5):
                    if words[i] == 1 and words[i + 5] == rva0 + 4 * i and words[i + 2] == 0:
                        col = sec.addr + 4 * i
                        idx.setdefault(img.base + words[i + 3], []).append((col, words[i + 1]))
                        allc.add(col)
            self._col_index, self._col_set = idx, allc
        return self._col_index

    def _col_of_vtable(self, vt):
        self._cols()
        col = self.img.u64(vt - 8)
        return col if col in self._col_set else None

    def vtable_ott(self, vt):
        """Offset-to-top of a vtable: Itanium stores it before the typeinfo pointer; MSVC keeps the sub-object
        offset in the complete object locator."""
        if self.msvc:
            col = self._col_of_vtable(vt)
            return None if col is None else -self.img.u32(col + 4)
        return self.img.i64(vt - 16)

    def typeinfos(self, name):
        """Typeinfo objects whose name pointer (at +8) points to the NUL-terminated name (Itanium), or MSVC type
        descriptors (the decorated name at +16)."""
        if name in self._ti_cache:
            return self._ti_cache[name]
        if self.msvc:
            out = [sa - 16 for dec in itanium_to_msvc(name) for sa in self.ix.string_addrs(dec, whole=True)]
            self._ti_cache[name] = out
            return out
        out = []
        for whole in (True, False):
            for na in self.ix.string_addrs(name, whole=whole):
                for loc in self.ix.pointers_to(na):
                    ti = loc - 8
                    if ti not in out:
                        out.append(ti)
            if out:
                break
        self._ti_cache[name] = out
        return out

    def typeinfo_name(self, ti):
        if self.msvc:
            return msvc_to_itanium(self.img.cstring(ti + 16, 400))
        np_ = self.img.u64(ti + 8)
        if np_ is None:
            return None
        return self.img.cstring(np_, 400)

    def vtable_typeinfo_name(self, vt):
        if self.msvc:
            col = self._col_of_vtable(vt)
            return None if col is None else self.typeinfo_name(self.img.base + self.img.u32(col + 12))
        ti = self.img.u64(vt - 8)
        if ti is None:
            return None
        return self.typeinfo_name(ti)

    def bases_of(self, ti):
        """Direct non-virtual bases of a typeinfo as [(base typeinfo, offset)]: a single-inheritance typeinfo holds
        one base pointer at +16; a multiple-inheritance one holds flags, a count and (base, offset<<8|flags) pairs.
        MSVC: the class hierarchy descriptor's flattened base array (entry 0 is the class itself)."""
        if self.msvc:
            return self._msvc_bases(ti)
        b = self.img.u64(ti + 16)
        if b is not None and self.img.is_data(b) and self._looks_typeinfo(b):
            return [(b, 0)]
        w = self.img.u64(ti + 16)
        if w is None:
            return []
        count = w >> 32
        if not 0 < count < 64:
            return []
        out = []
        for i in range(count):
            bt = self.img.u64(ti + 24 + 16 * i)
            of = self.img.i64(ti + 32 + 16 * i)
            if bt is None or of is None or not self._looks_typeinfo(bt):
                return []
            if of & 1:  # virtual base: its offset is not static
                continue
            out.append((bt, of >> 8))
        return out

    def _msvc_bases(self, td):
        cols = self._cols().get(td)
        if not cols:
            return []
        img, base = self.img, self.img.base
        chd = base + img.u32(cols[0][0] + 16)
        n = img.u32(chd + 8) or 0
        bca = base + (img.u32(chd + 12) or 0)
        out, i = [], 1
        while 0 < i < n < 4096:
            bcd = base + img.u32(bca + 4 * i)
            btd = base + img.u32(bcd)
            contained = img.u32(bcd + 4)
            mdisp, pdisp = struct.unpack("<ii", img.read(bcd + 8, 8))
            if pdisp == -1:  # not reached through a virtual base
                out.append((btd, mdisp))
            i += 1 + contained
        return out

    def _looks_typeinfo(self, t):
        n = self.typeinfo_name(t)
        return bool(n) and len(n) < 400 and n[:1].isalnum() and n.isprintable()

    def base_paths(self, name, limit=4):
        """Every (path of base class names, offset) of a class, depth-first, up to `limit` levels."""
        tis = self.typeinfos(name)
        if len(tis) != 1:
            return []
        out = []

        def walk(ti, path, off, depth):
            for bt, bo in self.bases_of(ti):
                p2 = path + [self.typeinfo_name(bt)]
                out.append((p2, off + bo))
                if depth < limit:
                    walk(bt, p2, off + bo, depth + 1)
        walk(tis[0], [], 0, 1)
        return out

    def offset_to_top(self, spec):
        """The offset-to-top a sub-object vtable has: from `base_path` (resolved on this build from the RTTI base
        lists) or a stated `offset_to_top`. None when the path does not exist."""
        if spec.get("base_path"):
            for path, off in self.base_paths(spec["name"], len(spec["base_path"])):
                if path == spec["base_path"]:
                    return -off
            return None
        return spec.get("offset_to_top", 0)

    def vtables_of(self, name, ott=0):
        if self.msvc:
            out = []
            for td in self.typeinfos(name):
                for col, off in self._cols().get(td, []):
                    if -off == ott:
                        out += [loc + 8 for loc in self.ix.pointers_to(col) if loc + 8 not in out]
            return out
        out = []
        for ti in self.typeinfos(name):
            for loc in self.ix.pointers_to(ti):
                if self.img.i64(loc - 8) == ott:
                    ap = loc + 8
                    if ap not in out:
                        out.append(ap)
        return self.live_vtable(out)

    def code_run(self, ap, limit=4096):
        """How many slots from the address point point into code."""
        n = 0
        while n < limit:
            v = self.img.u64(ap + 8 * n)
            if v is None or not self.img.is_code(v):
                break
            n += 1
        return n

    def live_vtable(self, cands):
        """1.20.3 (open beta A7252CC4): 13 classes have a second record holding a zero and a pointer to their typeinfo
        (data records of the new build, not vtables): the vtable is the copy whose address point starts the longest
        run of code pointers (in all 13 it equals the 1.20.2 vtable's slot count). Kept ambiguous when two copies tie."""
        if len(cands) < 2:
            return cands
        runs = [(self.code_run(ap), ap) for ap in cands]
        best = max(r for r, _ in runs)
        top = [ap for r, ap in runs if r == best]
        return top if best > 0 and len(top) == 1 else cands

    def const_return(self, fn):
        """The constant a tiny 'return imm32' function returns, else None."""
        b = self.img.read(fn, 16)
        if not b:
            return None
        if b[:5] == b"\x55\x48\x89\xe5\xb8" and b[9:11] == b"\x5d\xc3":
            return struct.unpack_from("<I", b, 5)[0]
        if b[0] == 0xB8 and b[5] == 0xC3:
            return struct.unpack_from("<I", b, 1)[0]
        if b[:2] == b"\xc7\x02" and b[6:10] == b"\x48\x8b\xc2\xc3":
            # MSVC: the id returned in a structure the caller passes (mov dword [rdx], imm32; mov rax, rdx; ret)
            return struct.unpack_from("<I", b, 2)[0]
        if b[:2] == b"\x8b\x05" and b[6:12] == b"\x89\x02\x48\x8b\xc2\xc3":
            # MSVC: the same, the id loaded from a read-only static constant (mov eax, [rip+K]; mov [rdx], eax; ...)
            k = fn + 6 + struct.unpack_from("<i", b, 2)[0]
            sec = self.img.section_of(k)
            if sec is not None and not sec.execute and sec.seg == "__TEXT":
                return self.img.u32(k)
        return None

    def p_registered_with(self, p, v):
        """PE: a function referencing the resolved factory passes v as the registration's type id (mov ecx, imm32 or
        mov ecx, [rip+K] from a read-only constant) before handing over the factory; not applicable when no function
        references the factory."""
        fac = self.dep(p["factory"])
        refs = self.ix.functions_referencing(fac)
        if not refs:
            return None  # registered through a data record (a registrator vtable): not applicable
        for f in refs:
            b = self.ix.function_bytes(f) or b""
            for m in re.finditer(rb"\x8b\x0d(....)|\xb9(....)", b[:64], re.S):
                if m.group(1) is not None:
                    k = f + m.end() + struct.unpack("<i", m.group(1))[0]
                    sec = self.img.section_of(k)
                    if sec is None or sec.execute or sec.seg != "__TEXT":
                        continue
                    val = self.img.u32(k)
                else:
                    val = struct.unpack("<I", m.group(2))[0]
                if val == v:
                    return True
        return False

    def vtable_slots(self, vt, limit=512):
        """Slot offsets of vt that hold code pointers, until the first non-code qword."""
        out = []
        for off in range(0, limit * 8, 8):
            v = self.img.u64(vt + off)
            if v is None or not self.img.is_code(v):
                break
            out.append((off, v))
        return out

    # -- anchors ---------------------------------------------------------------------------------------------------
    def anchor(self, a):
        k = a["kind"]
        f = getattr(self, "a_" + k, None)
        if f is None:
            raise ValueError("unknown anchor kind " + k)
        return f(a)

    def a_rtti(self, a):
        ott = self.offset_to_top(a)
        return [] if ott is None else self.vtables_of(a["name"], ott)

    def a_typeinfo(self, a):
        return self.typeinfos(a["name"])

    def a_symbol(self, a):
        return list(self.ix.symbols().get(a["name"], []))

    def a_string_ref(self, a):
        """Functions referencing the string. Any address holding exactly the text counts, also the tail of a
        longer string: ELF linkers merge "EventWindow" into the end of "...EventWindow" (string tail merging), and
        code that loads that address uses exactly that text."""
        out = []
        for sa in self.ix.string_addrs(a["text"], whole=False):
            for f in self.ix.functions_referencing(sa):
                if f not in out:
                    out.append(f)
        return out

    def a_slot(self, a):
        vt = self.dep(a["vtable"])
        off = self.int_or_dep(a["slot"])
        v = self.img.u64(vt + off)
        return [v] if v is not None and self.img.is_code(v) else []

    def a_slot_of(self, a):
        vt = self.dep(a["vtable"])
        fn = self.dep(a["function"])
        return [off for off, v in self.vtable_slots(vt) if v == fn]

    def a_const_slot(self, a):
        vt = self.dep(a["vtable"])
        return [off for off, v in self.vtable_slots(vt) if self.const_return(v) is not None]

    def a_const_return(self, a):
        fn = self.dep(a["function"]) if "function" in a else None
        if fn is None:
            vt = self.dep(a["vtable"])
            fn = self.img.u64(vt + self.int_or_dep(a["slot"]))
        c = self.const_return(fn) if fn is not None else None
        return [c] if c is not None else []

    def a_callee(self, a):
        """The nth direct call (or tail jump) target of a resolved function, optionally among the calls whose target
        passes a filter (see _filter)."""
        fn = self.dep(a["function"])
        kinds = tuple(a.get("calls", ["call"]))
        targets = self.ix.calls_in(fn, kinds)
        if a.get("depth", 1) >= 2:  # also the calls of each direct callee, after that callee, in order
            deep = []
            for t in targets:
                deep.append(t)
                if t in self.ix.fn_set and not self.ix.is_stub(t):
                    deep += self.ix.calls_in(t, kinds)
            targets = list(dict.fromkeys(deep))
        if "after" in a:  # only the calls after the first call of another resolved id
            anchor_t = self.dep(a["after"])
            if anchor_t in targets:
                targets = targets[targets.index(anchor_t) + 1:]
            else:
                return []
        if a.get("filter"):
            targets = [t for t in targets if self._filter(t, a["filter"])]
        n = a.get("nth", 0)
        return [targets[n]] if len(targets) > n else []

    def is_vtable_point(self, v):
        if self.msvc:
            return self._col_of_vtable(v) is not None
        ti = self.img.u64(v - 8)
        ott = self.img.i64(v - 16)
        if ti is None or ott is None or not (-0x100000 < ott <= 0) or not self.img.is_data(ti):
            return False
        n = self.typeinfo_name(ti)
        return bool(n) and n[:1].isalnum()

    def ref_targets(self, t):
        """A vtable is referenced at its address point or at its start (address point - 16, then add 16)."""
        if self.msvc:
            return (t,)
        return (t, t - 16) if self.is_vtable_point(t) else (t,)

    def a_referrers(self, a):
        """Functions that reference a resolved id (RIP operand or direct call), minus the functions held by the slots
        of an optional vtable (its destructors, clone), filtered; `pick` chooses by address order."""
        target = self.dep(a["target"])
        fns = []
        for t in self.ref_targets(target):
            fns += [f for f in self.ix.functions_referencing(t) if f not in fns]
        for c in self.ix.callers_of(target):
            if c not in fns:
                fns.append(c)
        if a.get("exclude_slots_of"):
            vt = self.dep(a["exclude_slots_of"])
            members = set(v for _o, v in self.vtable_slots(vt))
            fns = [f for f in fns if f not in members]
        if a.get("filter"):
            fns = [f for f in fns if self._filter(f, a["filter"])]
        fns.sort()
        return self._pick(fns, a)

    def a_data_ref(self, a):
        """The nth distinct data address (non-code) a resolved function references RIP-relatively, optionally only in a
        given section name."""
        fn = self.dep(a["function"])
        seen = []
        for _site, t in self.ix.rip_targets_in(fn):
            s = self.img.section_of(t)
            if s is None or s.execute:
                continue
            if a.get("section") and s.name != a["section"]:
                continue
            if a.get("writable") and s.seg == "__TEXT":
                continue
            if t not in seen:
                seen.append(t)
        n = a.get("nth", 0)
        return [seen[n]] if len(seen) > n else []

    def a_common_callee(self, a):
        """Direct call/jump targets shared by every listed resolved function (or by any slot function of every
        listed vtable); sorted by address for `pick`."""
        kinds = tuple(a.get("calls", ["call", "jmp"]))
        sets = []
        for ident in a.get("functions", []):
            sets.append(set(self.ix.calls_in(self.dep(ident), kinds)))
        slot_sets = [set(f for _o, f in self.vtable_slots(self.dep(i))) for i in a.get("vtables", [])]
        for k, members in enumerate(slot_sets):
            if a.get("own_slots"):  # only the slots this class overrides (not shared with the other listed classes)
                members = members - set().union(*(x for j, x in enumerate(slot_sets) if j != k))
            s = set()
            for f in members:
                s.update(self.ix.calls_in(f, kinds))
            sets.append(s)
        if not sets:
            return []
        out = set.intersection(*sets)
        out = sorted(t for t in out if not self.ix.is_stub(t))
        if a.get("filter"):
            out = [t for t in out if self._filter(t, a["filter"])]
        return self._pick(out, a)

    def a_common_caller(self, a):
        """Functions that call every listed resolved function, minus listed ids."""
        sets = [set(self.ix.callers_of(self.dep(i))) for i in a["callees"]]
        out = set.intersection(*sets) if sets else set()
        for i in a.get("exclude", []):
            out.discard(self.dep(i))
        out = sorted(out)
        if a.get("filter"):
            out = [t for t in out if self._filter(t, a["filter"])]
        return self._pick(out, a)

    def a_near_string(self, a):
        """In the function that references the exact string, the RIP-relative target (data, or code with
        target=code) closest to a reference of that string; ties at the same distance stay ambiguous."""
        want_code = a.get("target") == "code"
        best = None
        out = []
        for sa in self.ix.string_addrs(a["text"], whole=False):
            for site in self.ix.rip_refs_to(sa):
                fn = self.ix.function_containing(site)
                if fn is None:
                    continue
                for s2, t in self.ix.rip_targets_in(fn):
                    if t == sa or not self._target_ok(t, want_code, a):
                        continue
                    d = abs(s2 - site)
                    if a.get("max_distance") and d > a["max_distance"]:
                        continue
                    if a.get("direction") == "after" and s2 < site:
                        continue
                    if a.get("direction") == "before" and s2 > site:
                        continue
                    if best is None or d < best:
                        best, out = d, [t]
                    elif d == best and t not in out:
                        out.append(t)
        return out

    def _target_ok(self, t, want_code, a):
        sec = self.img.section_of(t)
        if sec is None:
            return False
        if want_code:
            return sec.execute and t in self.ix.fn_set
        if sec.execute or sec.name in ("__cstring", "__got", "__la_symbol_ptr", "__nl_symbol_ptr") or \
                sec.name.startswith("__objc"):
            return False
        if a.get("writable", True) and sec.seg == "__TEXT":
            return False
        return True

    def a_code_ref(self, a):
        """The nth distinct function start a resolved function references RIP-relatively (lea of a code address,
        e.g. a callback stored in a table)."""
        fn = self.dep(a["function"])
        seen = []
        for _s, t in self.ix.rip_targets_in(fn):
            if t in self.ix.fn_set and t not in seen:
                seen.append(t)
        return self._pick(seen, a) if "pick" in a else ([seen[a.get("nth", 0)]] if len(seen) > a.get("nth", 0) else [])

    def a_pointer_beside_string(self, a):
        """A static record holds a pointer to the exact string; the qword at `offset` from that pointer (a sibling
        field of the record, e.g. a driver's create function next to its name)."""
        out = []
        for sa in self.ix.string_addrs(a["text"], whole=False):
            for loc in self.ix.pointers_to(sa):
                v = self.img.u64(loc + a["offset"])
                if v is not None and v not in out and (a.get("target") != "code" or v in self.ix.fn_set):
                    out.append(v)
        return out

    def a_vcall_after(self, a):
        """The displacement of the first virtual call (call [reg+disp]) after the nth reference of a resolved global
        inside a resolved function: a slot offset of the object the global holds."""
        fn = self.dep(a["function"])
        g = self.dep(a["global"])
        sites = [s for s, t in self.ix.rip_targets_in(fn) if t == g]
        n = a.get("nth", 0)
        if len(sites) <= n:
            return []
        b = self.img.read(sites[n] + 4, a.get("window", 24))
        if not b:
            return []
        for i in range(len(b) - 2):
            if b[i] == 0xFF:
                modrm = b[i + 1]
                reg = (modrm >> 3) & 7
                if reg != 2 or (modrm & 7) == 4:
                    continue
                if modrm >> 6 == 2 and i + 6 <= len(b):
                    return [struct.unpack_from("<i", b, i + 2)[0]]
                if modrm >> 6 == 1:
                    return [struct.unpack_from("<b", b, i + 2)[0]]
        return []

    def _pick(self, out, a):
        p = a.get("pick")
        if not p:
            return out
        if p.get("count") is not None and len(out) != p["count"]:
            return out  # population changed: ambiguous, never a silent pick
        return [out[p["index"]]] if len(out) > p["index"] else []

    def a_store_field(self, a):
        """The field offset a resolved function stores a resolved code or data address to: lea reg,[rip+X]
        immediately followed by mov [base+disp],reg (the offset of a callback field in a record)."""
        fn = self.dep(a["function"])
        x = self.dep(a["value_of"])
        end = self.ix.function_end(fn)
        out = []
        for site in self.ix.rip_refs_to(x):
            if not fn <= site < end:
                continue
            b = self.img.read(site + 4, 8)
            if not b or b[0] not in (0x48, 0x4C) or b[1] != 0x89:
                continue
            mod = b[2] >> 6
            if (b[2] & 7) == 4:
                continue
            d = b[3] if mod == 1 else (struct.unpack_from("<i", b, 3)[0] if mod == 2 else (0 if mod == 0 else None))
            if d is not None and d not in out:
                out.append(d)
        return out

    def a_tls_offset(self, a):
        """ELF local-exec thread-locals: the constant offsets a resolved function loads into a register
        (mov r64, imm32) and then uses through the fs segment within the next 8 bytes."""
        body = self.ix.function_bytes(self.dep(a["function"])) or b""
        out = []
        for m in re.finditer(rb"\x48\xc7([\xc0-\xc7])(....)", body, re.S):
            if b"\x64" in body[m.end():m.end() + 8]:
                v = struct.unpack("<i", m.group(2))[0]
                if v not in out:
                    out.append(v)
        return out

    _GS_TEB_TLS = re.compile(rb"\x65\x48\x8b[\x04\x0c\x14\x1c\x2c\x34\x3c]\x25\x58\x00\x00\x00")

    def _pe_tls_uses(self, fn):
        """PE implicit TLS: each read of the TEB's thread-local pointer array (gs:[0x58]) in a function, with the
        global its index is loaded from (mov r32, [rip+X] within 12 bytes) and the constant block offset compared
        right after (mov r32, imm32 then cmp dword [r+r] with 0 or a zeroed register), past an optional thread_local initialisation guard
        (cmp byte [r+r], 0; jne; call)."""
        body = self.ix.function_bytes(fn) or b""
        out = []
        for m in self._GS_TEB_TLS.finditer(body):
            lo, hi = max(0, m.start() - 12), m.end() + 12
            idx = None
            for mi in re.finditer(rb"\x8b([\x05\x0d\x15\x1d\x35\x3d])(....)", body[lo:hi], re.S):
                site = fn + lo + mi.start()
                idx = site + 6 + struct.unpack("<i", mi.group(2))[0]
            tail = body[m.end():m.end() + 48]
            g = re.search(rb"[\xb8-\xbf]....[\x40-\x4f]?(?:\x80\x3c..|\x38..)\x75\x05\xe8....", tail, re.S)
            if g:
                tail = tail[g.end():]
            off = re.match(rb".{0,12}?(?:\x41)?[\xb8-\xbf](....)[\x40-\x4f]?(?:\x83\x3c|\x39[\x04-\x3c])", tail, re.S)
            out.append((idx, struct.unpack("<I", off.group(1))[0] if off else None))
        return out

    def a_tls_index(self, a):
        """PE: the global holding the module's TLS index, as loaded next to the thread-local pointer array."""
        out = []
        for idx, _off in self._pe_tls_uses(self.dep(a["function"])):
            if idx is not None and idx not in out:
                out.append(idx)
        return out

    def a_tls_block_offset(self, a):
        """PE: the constant offsets into the module's thread-local block a function compares to zero as a dword."""
        out = []
        for _idx, off in self._pe_tls_uses(self.dep(a["function"])):
            if off is not None and off not in out:
                out.append(off)
        return out

    _STORE_RIP = re.compile(rb"[\x48\x4c]\x89[\x05\x0d\x15\x1d\x25\x2d\x35\x3d]", re.S)

    def a_stored_after_construction(self, a):
        """A singleton's instance global: the functions storing a resolved vtable (its constructors, minus the
        vtable's own slots) are called, and the caller stores the result to a writable global (mov [rip+G], r64)
        within `window` bytes after the call (default 32)."""
        vt = self.dep(a["vtable"])
        members = set(f for _o, f in self.vtable_slots(vt))
        ctors = [f for t in self.ref_targets(vt) for f in self.ix.functions_referencing(t) if f not in members]
        win = a.get("window", 32)
        out = []
        for c in dict.fromkeys(ctors):
            for caller in self.ix.callers_of(c):
                body = self.ix.function_bytes(caller) or b""
                for site, t, _k in self.ix.call_sites_in(caller):
                    if t != c:
                        continue
                    o = site - caller + 5
                    m = self._STORE_RIP.search(body, o, o + win)
                    if not m:
                        continue
                    g = caller + m.end() + 4 + struct.unpack_from("<i", body, m.end())[0]
                    sec = self.img.section_of(g)
                    if sec is not None and not sec.execute and sec.seg != "__TEXT" and g not in out:
                        out.append(g)
        return out

    def a_stage2(self, a):
        raise Missing(STAGE2)

    # -- filters (used by callee / referrers) ----------------------------------------------------------------------
    def _filter(self, fn, flt):
        for k, v in flt.items():
            if k == "references_typeinfo":
                if not any(self.typeinfo_name(t) == v for _s, t in self.ix.rip_targets_in(fn)):
                    return False
            elif k == "references_rtti_contains":
                if not self._refs_rtti_contains(fn, v):
                    return False
            elif k == "not_stub":
                if self.ix.is_stub(fn):
                    return False
            elif k == "function_start":
                if fn not in self.ix.fn_set:
                    return False
            elif k == "max_size":
                if fn not in self.ix.fn_set or self.ix.function_end(fn) - fn > v:
                    return False
            elif k == "single_tail_jump":
                cs = self.ix.call_sites_in(fn)
                if bool(v) != (len(cs) == 1 and cs[0][2] == "jmp"):
                    return False
            elif k == "max_callees":
                if len(self.ix.calls_in(fn, ("call", "jmp"))) > v:
                    return False
            elif k == "max_callers":
                if len(self.ix.callers_of(fn)) > v:
                    return False
            elif k == "references_section":
                if not any((self.img.section_of(t) is not None and self.img.section_of(t).name == v)
                           for _s, t in self.ix.rip_targets_in(fn)):
                    return False
            elif k == "calls_import":
                if not any(self.img.stub_names.get(t) == v for t in self.ix.calls_in(fn, ("call", "jmp"))):
                    return False
            elif k == "tail_jumps_to":
                if self.dep(v) not in self.ix.calls_in(fn, ("jmp",)):
                    return False
            elif k == "references_string":
                if not self.p_references_string_contains({"text": v}, fn):
                    return False
            elif k == "only_data_pointer":
                # reached only through a function pointer kept in data (a registration record): never called,
                # never loaded by code
                refd = bool(self.ix.pointers_to(fn)) and not self.ix.callers_of(fn) and not self.ix.rip_refs_to(fn)
                if bool(v) != refd:
                    return False
            elif k == "references_typeinfos":
                names = set(self.typeinfo_name(t) for _s, t in self.ix.rip_targets_in(fn) if self.img.is_data(t))
                if not all(n in names for n in v):
                    return False
            elif k == "calls_id":
                if self.dep(v) not in self.ix.calls_in(fn, ("call", "jmp")):
                    return False
            elif k == "is_id":
                if self.dep(v) != fn:
                    return False
            elif k == "references_id":
                # references a resolved id (a vtable at its address point or start)
                if not any(fn in self.ix.functions_referencing(t) for t in self.ref_targets(self.dep(v))):
                    return False
            elif k == "address_taken_not_called":
                # its address is taken (by code or data) and no direct call reaches it: a callback or registered factory
                taken = bool(self.ix.pointers_to(fn)) or bool(self.ix.rip_refs_to(fn))
                if bool(v) != (taken and not self.ix.callers_of(fn)):
                    return False
            else:
                raise ValueError("unknown filter " + k)
        return True

    def _refs_rtti_contains(self, fn, text):
        for _s, t in self.ix.rip_targets_in(fn):
            if not self.img.is_data(t):
                continue
            ott = self.vtable_ott(t) if self.msvc else self.img.i64(t - 16)
            if ott is None or not (-0x10000 < ott <= 0):
                continue
            nm = self.vtable_typeinfo_name(t)
            if nm and text in nm:
                return True
        return False

    # -- pins ------------------------------------------------------------------------------------------------------
    def pin(self, p, v):
        k = p["kind"]
        f = getattr(self, "p_" + k, None)
        if f is None:
            raise ValueError("unknown pin kind " + k)
        return f(p, v)

    def p_function_start(self, p, v):
        return v in self.ix.fn_set

    def p_data(self, p, v):
        return self.img.is_data(v)

    def p_in_section(self, p, v):
        s = self.img.section_of(v)
        return s is not None and s.name == p["section"] and (not p.get("segment") or s.seg == p["segment"])

    def p_rtti_at(self, p, v):
        ott = self.vtable_ott(v)
        return ott == self.offset_to_top(p) and self.vtable_typeinfo_name(v) == p["name"]

    def p_typeinfo_symbol(self, p, v):
        """The typeinfo the vtable points to carries the matching __ZTI symbol (a second, independent source)."""
        ti = self.img.u64(v - 8)
        if ti is None:
            return False
        want = "__ZTI" + p["name"]
        if want not in self.ix.symbols():
            return None  # the binary does not name this typeinfo: not applicable
        return want in self.ix.names_at(ti)

    def p_symbol_at(self, p, v):
        return any(p["contains"] in n for n in self.ix.names_at(v))

    def p_slot_holds(self, p, v):
        vt = self.dep(p["vtable"])
        return self.img.u64(vt + self.int_or_dep(p["slot"])) == v

    def p_references(self, p, v):
        return any(self.ix.references_from(v, t) for t in self.ref_targets(self.dep(p["target"])))

    def p_referenced_by(self, p, v):
        return self.ix.references_from(self.dep(p["function"]), v)

    def p_referenced_by_slot(self, p, v):
        vt = self.dep(p["vtable"])
        for s in p["slots"]:
            try:
                off = self.int_or_dep(s)
            except Missing:
                continue
            fn = self.img.u64(vt + off)
            if fn is not None and fn in self.ix.fn_set and self.ix.references_from(fn, v):
                return True
        return False

    def p_references_typeinfo(self, p, v):
        return any(self.typeinfo_name(t) == p["name"] for _s, t in self.ix.rip_targets_in(v)
                   if self.img.is_data(t))

    def p_references_rtti_contains(self, p, v):
        return self._refs_rtti_contains(v, p["text"])

    def p_references_string_contains(self, p, v):
        for _s, t in self.ix.rip_targets_in(v):
            s = self.img.section_of(t)
            if s is None or s.execute:
                continue
            txt = self.img.cstring(t, 300)
            if txt and p["text"] in txt:
                return True
        return False

    def p_co_referenced_with_string(self, p, v):
        """A function that references v also references a string containing text (data globals)."""
        for f in self.ix.functions_referencing(v):
            if self.p_references_string_contains({"text": p["text"]}, f):
                return True
        return False

    def p_returns_constant_of(self, p, v):
        """The vtable's slot (a resolved slot id) returns the resolved constant of another id."""
        fn = self.img.u64(v + self.int_or_dep(p["slot"]))
        return fn is not None and self.const_return(fn) == self.dep(p["value"])

    def p_is_constant_return(self, p, v):
        return self.const_return(v) is not None

    def p_vtable_size_at_least(self, p, v):
        return len(self.vtable_slots(v)) * 8 > self.int_or_dep(p["slot"])

    def p_aligned(self, p, v):
        return v % p.get("to", 8) == 0

    def p_range(self, p, v):
        return p.get("min", 0) <= v <= p.get("max", 1 << 62)

    def p_references_section(self, p, v):
        return self._filter(v, {"references_section": p["section"]})

    def p_single_tail_jump_to_referrer_of(self, p, v):
        """v is a thunk: its one call is a tail jump, to a function that stores the given vtable (a constructor)."""
        cs = self.ix.call_sites_in(v)
        if len(cs) != 1 or cs[0][2] != "jmp":
            return False
        target, vt = cs[0][1], self.dep(p["vtable"])
        return any(target in self.ix.functions_referencing(t) for t in self.ref_targets(vt))

    def p_calls_import(self, p, v):
        return self._filter(v, {"calls_import": p["name"]})

    def p_called_by(self, p, v):
        return v in self.ix.calls_in(self.dep(p["function"]), ("call", "jmp"))

    def p_calls(self, p, v):
        return self.dep(p["target"]) in self.ix.calls_in(v, ("call", "jmp"))

    def p_co_called_with(self, p, v):
        """The resolved function calls v and another resolved id, each directly or through one of its direct callees:
        the two are used together."""
        other = self.dep(p["id"])
        fn = self.dep(p["function"])
        reach = set(self.ix.calls_in(fn, ("call", "jmp")))
        for c in list(reach):
            if c in self.ix.fn_set and not self.ix.is_stub(c):
                reach.update(self.ix.calls_in(c, ("call", "jmp")))
        return v in reach and other in reach

    def p_is_tls_index(self, p, v):
        """PE: the value is the TLS directory's AddressOfIndex."""
        tls = getattr(self.img, "tls", None)
        return bool(tls) and tls["index"] == v

    def p_within_tls_block(self, p, v):
        """PE: the value is an offset inside the module's thread-local template block."""
        tls = getattr(self.img, "tls", None)
        return bool(tls) and 0 <= v < tls["end"] - tls["start"]

    def p_max_size(self, p, v):
        return v in self.ix.fn_set and self.ix.function_end(v) - v <= p["bytes"]

    def p_is_slot_of(self, p, v):
        """v is held by some slot of the resolved vtable."""
        return any(f == v for _o, f in self.vtable_slots(self.dep(p["vtable"])))

    def p_equals(self, p, v):
        return self.dep(p["id"]) == v

    def p_in_vtable(self, p, v):
        """A slot offset that lies inside the resolved vtable and holds a function."""
        return 0 <= v and v % 8 == 0 and v < len(self.vtable_slots(self.dep(p["vtable"]))) * 8

    def p_slot_holds_in(self, p, v):
        """Another resolved vtable also holds a function at this slot offset."""
        f = self.img.u64(self.dep(p["vtable"]) + v)
        return f is not None and f in self.ix.fn_set

    def p_reaches(self, p, v):
        """The function references the target directly, or through one of its direct callees."""
        ts = self.ref_targets(self.dep(p["target"]))
        if any(self.ix.references_from(v, t) for t in ts):
            return True
        return any(self.ix.references_from(c, t) for c in self.ix.calls_in(v, ("call", "jmp"))
                   if c in self.ix.fn_set for t in ts)
