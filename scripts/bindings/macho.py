"""Read-only Mach-O 64 parser for the binding resolver (standard library only).

Parses what stage 1 needs: sections, the symbol table, the export trie, LC_FUNCTION_STARTS, LC_UUID, the stub
table (import names of call targets) and plain pointer reads. It never executes or modifies the binary.
Only classic images (LC_DYLD_INFO / no chained fixups) store plain pointers on disk; an image with
LC_DYLD_CHAINED_FIXUPS is refused with a clear error instead of being misread.
"""
import bisect
import hashlib
import struct

LC_SEGMENT_64 = 0x19
LC_SYMTAB = 0x2
LC_DYSYMTAB = 0xB
LC_UUID = 0x1B
LC_FUNCTION_STARTS = 0x26
LC_DYLD_INFO = 0x22
LC_DYLD_INFO_ONLY = 0x80000022
LC_DYLD_EXPORTS_TRIE = 0x80000033
LC_DYLD_CHAINED_FIXUPS = 0x80000034
MH_MAGIC_64 = 0xFEEDFACF
S_ATTR_PURE_INSTRUCTIONS = 0x80000000
S_ATTR_SOME_INSTRUCTIONS = 0x400
S_SYMBOL_STUBS = 0x8
S_TYPE_MASK = 0xFF


class FormatError(Exception):
    pass


class Section:
    __slots__ = ("seg", "name", "addr", "size", "offset", "flags", "reserved1", "reserved2", "execute", "zerofill")

    def __init__(self, seg, name, addr, size, offset, flags, reserved1, reserved2, seg_prot):
        self.seg, self.name, self.addr, self.size, self.offset = seg, name, addr, size, offset
        self.flags, self.reserved1, self.reserved2 = flags, reserved1, reserved2
        self.execute = bool(flags & (S_ATTR_PURE_INSTRUCTIONS | S_ATTR_SOME_INSTRUCTIONS))
        self.zerofill = (flags & S_TYPE_MASK) in (0x1, 0xC, 0x12)  # S_ZEROFILL, S_GB_ZEROFILL, S_THREAD_LOCAL_ZEROFILL

    @property
    def end(self):
        return self.addr + self.size

    def __repr__(self):
        return "Section(%s,%s,0x%x,0x%x)" % (self.seg, self.name, self.addr, self.size)


def uleb(data, pos):
    result = shift = 0
    while True:
        b = data[pos]
        pos += 1
        result |= (b & 0x7F) << shift
        shift += 7
        if b < 0x80:
            return result, pos


class MachO:
    """A 64-bit little-endian Mach-O image (x86_64 or arm64), parsed from bytes."""

    format = "macho"

    def __init__(self, data, path=None):
        self.path = path
        self.data = data
        if len(data) < 32:
            raise FormatError("too short for a Mach-O header")
        magic, cputype, _sub, _ftype, ncmds, sizeofcmds, _flags, _res = struct.unpack_from("<IiiIIIII", data, 0)
        if magic != MH_MAGIC_64:
            raise FormatError("not a 64-bit little-endian Mach-O (fat images must be thinned first)")
        self.cputype = cputype
        self.arch = {0x01000007: "x86_64", 0x0100000C: "arm64"}.get(cputype, "cpu%x" % cputype)
        self.sections = []
        self.segments = []
        self.uuid = None
        self.symbols = []  # (name, value, type, sect)
        self.function_starts = []
        self.exports = {}
        self.chained_fixups = False
        self.base = None
        symtab = dysymtab = fstarts = trie = None
        off = 32
        for _ in range(ncmds):
            cmd, size = struct.unpack_from("<II", data, off)
            if size < 8:
                raise FormatError("bad load command size")
            if cmd == LC_SEGMENT_64:
                segname = data[off + 8:off + 24].split(b"\0")[0].decode("ascii", "replace")
                vmaddr, vmsize, fileoff, filesize, maxprot, initprot, nsects, _fl = struct.unpack_from(
                    "<QQQQiiII", data, off + 24)
                self.segments.append((segname, vmaddr, vmsize, fileoff, filesize, initprot))
                if segname == "__TEXT" and self.base is None:
                    self.base = vmaddr
                so = off + 72
                for _i in range(nsects):
                    sect = data[so:so + 16].split(b"\0")[0].decode("ascii", "replace")
                    seg = data[so + 16:so + 32].split(b"\0")[0].decode("ascii", "replace")
                    addr, ssize, foff, _align, _reloff, _nreloc, flags, r1, r2, _r3 = struct.unpack_from(
                        "<QQIIIIIIII", data, so + 32)
                    self.sections.append(Section(seg, sect, addr, ssize, foff, flags, r1, r2, initprot))
                    so += 80
            elif cmd == LC_SYMTAB:
                symtab = struct.unpack_from("<IIII", data, off + 8)
            elif cmd == LC_DYSYMTAB:
                dysymtab = struct.unpack_from("<18I", data, off + 8)
            elif cmd == LC_UUID:
                u = data[off + 8:off + 24].hex().upper()
                self.uuid = "%s-%s-%s-%s-%s" % (u[0:8], u[8:12], u[12:16], u[16:20], u[20:32])
            elif cmd == LC_FUNCTION_STARTS:
                fstarts = struct.unpack_from("<II", data, off + 8)
            elif cmd in (LC_DYLD_INFO, LC_DYLD_INFO_ONLY):
                _ro, _rs, _bo, _bs, _wo, _ws, _lo, _ls, eo, es = struct.unpack_from("<10I", data, off + 8)
                if es:
                    trie = (eo, es)
            elif cmd == LC_DYLD_EXPORTS_TRIE:
                trie = struct.unpack_from("<II", data, off + 8)
            elif cmd == LC_DYLD_CHAINED_FIXUPS:
                self.chained_fixups = True
            off += size
        if self.base is None:
            self.base = 0
        self.sections.sort(key=lambda s: s.addr)
        self._sec_starts = [s.addr for s in self.sections]
        if symtab:
            self._read_symtab(*symtab)
        if fstarts:
            self._read_function_starts(*fstarts)
        if trie:
            self._read_trie(*trie)
        self._dysymtab = dysymtab
        self._symtab = symtab
        self.sha = hashlib.sha256(data).hexdigest()
        self.extrel_applied = self._apply_external_relocations(symtab, dysymtab)
        self.stub_names = self._read_stubs(symtab, dysymtab)

    # -- load commands -------------------------------------------------------------------------------------------
    def _read_symtab(self, symoff, nsyms, stroff, strsize):
        d = self.data
        strtab = d[stroff:stroff + strsize]
        for i in range(nsyms):
            n_strx, n_type, n_sect, _n_desc, n_value = struct.unpack_from("<IBBhQ", d, symoff + 16 * i)
            if n_type & 0xE0:  # stab (debug) entries
                continue
            end = strtab.find(b"\0", n_strx)
            name = strtab[n_strx:end].decode("ascii", "replace")
            self.symbols.append((name, n_value, n_type, n_sect))

    def _apply_external_relocations(self, symtab, dysymtab):
        """Images linked without dyld info (1.20.3 open beta: no LC_DYLD_INFO, no chained fixups, not PIE) bind
        through the classic external relocations: a pointer to a weak or exported symbol (typeinfo names, many
        typeinfos and vtables) holds only its addend on disk. Where the symbol is defined in this image, the
        in-memory copy gets the value dyld writes (symbol + addend); imports stay as they are. The file is not
        touched. x86_64: r_address counts from the first writable segment."""
        if not symtab or not dysymtab:
            return 0
        extreloff, nextrel = dysymtab[14], dysymtab[15]
        if not nextrel:
            return 0
        symoff, nsyms = symtab[0], symtab[1]
        rbase = next((s[1] for s in self.segments if s[5] & 2), None)
        if rbase is None:
            return 0
        d = bytearray(self.data)
        n = 0
        for i in range(nextrel):
            r_address, info = struct.unpack_from("<iI", d, extreloff + 8 * i)
            symnum, pcrel, length, extern, rtype = info & 0xFFFFFF, (info >> 24) & 1, (info >> 25) & 3, (info >> 27) & 1, info >> 28
            if not extern or pcrel or length != 3 or rtype != 0 or symnum >= nsyms:
                continue
            _strx, n_type, n_sect, _desc, n_value = struct.unpack_from("<IBBhQ", d, symoff + 16 * symnum)
            if (n_type & 0x0E) != 0x0E or not n_sect:  # only symbols defined in a section of this image
                continue
            off = self.file_offset(rbase + r_address)
            if off is None or off + 8 > len(d):
                continue
            struct.pack_into("<Q", d, off, (struct.unpack_from("<Q", d, off)[0] + n_value) & 0xFFFFFFFFFFFFFFFF)
            n += 1
        self.data = bytes(d)
        return n

    def _read_function_starts(self, dataoff, datasize):
        d = self.data
        pos, end = dataoff, dataoff + datasize
        addr = self.base
        out = []
        while pos < end:
            delta, pos = uleb(d, pos)
            if delta == 0:
                break
            addr += delta
            out.append(addr)
        self.function_starts = out

    def _read_trie(self, off, size):
        d = self.data[off:off + size]
        if not d:
            return
        stack = [(0, "")]
        seen = set()
        while stack:
            node, prefix = stack.pop()
            if node in seen or node >= len(d):
                continue
            seen.add(node)
            term, p = uleb(d, node)
            if term:
                flags, q = uleb(d, p)
                if not flags & 0x8:  # not a re-export
                    value, _ = uleb(d, q)
                    self.exports[prefix] = self.base + value
            p += term
            nchild = d[p]
            p += 1
            for _ in range(nchild):
                e = d.index(b"\0", p)
                label = d[p:e].decode("ascii", "replace")
                child, p = uleb(d, e + 1)
                stack.append((child, prefix + label))

    def _read_stubs(self, symtab, dysymtab):
        """Map stub (and lazy pointer) addresses to the imported symbol names."""
        out = {}
        if not symtab or not dysymtab:
            return out
        symoff, nsyms, stroff, strsize = symtab
        indirectsymoff, nindirect = dysymtab[12], dysymtab[13]
        d = self.data
        strtab = d[stroff:stroff + strsize]

        def name_of(idx):
            if idx & 0xC0000000 or idx >= nsyms:
                return None
            n_strx = struct.unpack_from("<I", d, symoff + 16 * idx)[0]
            return strtab[n_strx:strtab.find(b"\0", n_strx)].decode("ascii", "replace")

        for s in self.sections:
            stype = s.flags & S_TYPE_MASK
            if stype == S_SYMBOL_STUBS and s.reserved2:
                count, step = s.size // s.reserved2, s.reserved2
            elif stype in (0x6, 0x7):  # non-lazy / lazy symbol pointers
                count, step = s.size // 8, 8
            else:
                continue
            for i in range(count):
                k = s.reserved1 + i
                if k >= nindirect:
                    break
                idx = struct.unpack_from("<I", d, indirectsymoff + 4 * k)[0]
                nm = name_of(idx)
                if nm:
                    out[s.addr + i * step] = nm
        return out

    # -- queries ---------------------------------------------------------------------------------------------------
    def sha256(self):
        return self.sha

    def section_of(self, addr):
        i = bisect.bisect_right(self._sec_starts, addr) - 1
        if i >= 0:
            s = self.sections[i]
            if s.addr <= addr < s.end:
                return s
        return None

    def section(self, seg, name):
        for s in self.sections:
            if s.seg == seg and s.name == name:
                return s
        return None

    def file_offset(self, addr):
        s = self.section_of(addr)
        if s is None or s.zerofill:
            return None
        return s.offset + (addr - s.addr)

    def read(self, addr, n):
        off = self.file_offset(addr)
        if off is None:
            return None
        return self.data[off:off + n]

    def u64(self, addr):
        off = self.file_offset(addr)
        if off is None or off + 8 > len(self.data):
            return None
        return struct.unpack_from("<Q", self.data, off)[0]

    def i64(self, addr):
        off = self.file_offset(addr)
        if off is None or off + 8 > len(self.data):
            return None
        return struct.unpack_from("<q", self.data, off)[0]

    def cstring(self, addr, limit=512):
        off = self.file_offset(addr)
        if off is None:
            return None
        end = self.data.find(b"\0", off, off + limit)
        if end < 0:
            return None
        return self.data[off:end].decode("latin-1")

    def is_code(self, addr):
        s = self.section_of(addr)
        return s is not None and s.execute

    def is_data(self, addr):
        s = self.section_of(addr)
        return s is not None and not s.execute

    def code_sections(self):
        return [s for s in self.sections if s.execute and not s.zerofill and (s.flags & S_TYPE_MASK) != S_SYMBOL_STUBS]

    def data_sections(self):
        return [s for s in self.sections if not s.execute and not s.zerofill]

    def symbol_map(self):
        """name -> list of addresses (symbol table, then the export trie)."""
        m = {}
        for name, value, n_type, n_sect in self.symbols:
            if n_sect == 0 or (n_type & 0x0E) != 0x0E:  # defined in a section only
                continue
            m.setdefault(name, []).append(value)
        for name, value in self.exports.items():
            lst = m.setdefault(name, [])
            if value not in lst:
                lst.append(value)
        return m

    def identity(self):
        return {"format": "macho", "arch": self.arch, "build_id": self.uuid, "image_base": "0x%x" % self.base}


def load(path):
    with open(path, "rb") as f:
        data = f.read()
    if data[:4] == b"\x7fELF":
        import elf
        return elf.ELF(data, path)
    if data[:2] == b"MZ":
        import pe
        return pe.PE(data, path)
    m = MachO(data, path)
    if m.chained_fixups:
        raise FormatError("chained-fixup images store encoded pointers; stage 1 needs a fixup decoder first")
    return m
