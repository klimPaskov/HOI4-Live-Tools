"""Read-only PE32+ (x64) parser for the binding resolver (standard library only).

Gives stage 1 the same view of a Windows game executable that macho.py gives of a Mach-O image:

- sections (read-only ones report seg "__TEXT", writable ones "__DATA"; the PE name is kept);
- plain pointer reads: a PE file stores pointers for its preferred image base, so values on disk are usable;
  addresses are virtual addresses at that base (`base`), and results give them image-relative (RVA) as offsets;
- function starts and exact ends from the exception directory (.pdata RUNTIME_FUNCTION entries; chained unwind
  entries describe parts of one function and are folded into it);
- imports: the import address table slots named "_" + the imported name (the Mach-O spelling, so one id names
  the same import on all systems);
- the build id: the CodeView debug record (PDB GUID and age), as the runtime's Windows tables are keyed.

MSVC run-time type information is read by anchors.py (it differs from the Itanium layout of Mach-O and ELF).
"""
import bisect
import hashlib
import struct

from macho import FormatError

IMAGE_SCN_CNT_CODE = 0x20
IMAGE_SCN_CNT_UNINITIALIZED_DATA = 0x80
IMAGE_SCN_MEM_EXECUTE = 0x20000000
IMAGE_SCN_MEM_WRITE = 0x80000000
UNW_FLAG_CHAININFO = 0x4


class Section:
    __slots__ = ("seg", "name", "addr", "size", "offset", "flags", "reserved1", "reserved2", "execute", "zerofill",
                 "raw_size")

    def __init__(self, name, addr, vsize, offset, raw_size, chars):
        self.name, self.addr, self.offset, self.raw_size = name, addr, offset, raw_size
        self.size = max(vsize, raw_size) if vsize else raw_size
        self.execute = bool(chars & (IMAGE_SCN_MEM_EXECUTE | IMAGE_SCN_CNT_CODE))
        self.zerofill = raw_size == 0
        self.seg = "__DATA" if chars & IMAGE_SCN_MEM_WRITE else "__TEXT"
        self.flags = 0
        self.reserved1 = self.reserved2 = 0

    @property
    def end(self):
        return self.addr + self.size

    def __repr__(self):
        return "Section(%s,0x%x,0x%x)" % (self.name, self.addr, self.size)


class PE:
    format = "pe"

    def __init__(self, data, path=None):
        self.path = path
        self.data = data
        if data[:2] != b"MZ":
            raise FormatError("not a PE image")
        pe = struct.unpack_from("<I", data, 0x3C)[0]
        if data[pe:pe + 4] != b"PE\0\0":
            raise FormatError("no PE signature")
        machine, nsec, self.timestamp = struct.unpack_from("<HHI", data, pe + 4)
        if machine != 0x8664:
            raise FormatError("only x64 PE is supported (machine 0x%x)" % machine)
        self.arch = "x86_64"
        optsz = struct.unpack_from("<H", data, pe + 20)[0]
        opt = pe + 24
        if struct.unpack_from("<H", data, opt)[0] != 0x20B:
            raise FormatError("only PE32+ is supported")
        self.base = struct.unpack_from("<Q", data, opt + 24)[0]
        self.size_of_image = struct.unpack_from("<I", data, opt + 56)[0]
        ndirs = struct.unpack_from("<I", data, opt + 108)[0]
        self.dirs = [struct.unpack_from("<II", data, opt + 112 + 8 * i) for i in range(min(ndirs, 16))]
        secs = []
        so = opt + optsz
        for _ in range(nsec):
            name = data[so:so + 8].rstrip(b"\0").decode("ascii", "replace")
            vsize, va, rsize, roff = struct.unpack_from("<IIII", data, so + 8)
            chars = struct.unpack_from("<I", data, so + 36)[0]
            secs.append(Section(name, self.base + va, vsize, roff, rsize, chars))
            so += 40
        self.sections = sorted(secs, key=lambda s: s.addr)
        self._sec_starts = [s.addr for s in self.sections]
        self.symbols = []
        self.exports = self._read_exports()
        self.stub_names = self._read_imports()
        self.fde_ranges = {}
        self.function_starts = sorted(set(self._read_pdata()) | self._code_pointers_in_data())
        self.build_id = self._read_codeview() or ("%08X%X" % (self.timestamp, self.size_of_image))
        self.uuid = self.build_id
        self.tls = self._read_tls()

    # -- directories -----------------------------------------------------------------------------------------------
    def _dir(self, i):
        if i >= len(self.dirs):
            return 0, 0
        return self.dirs[i]

    def _rva_off(self, rva):
        return self.file_offset(self.base + rva)

    def _cstr_rva(self, rva):
        o = self._rva_off(rva)
        if o is None:
            return None
        return self.data[o:self.data.index(b"\0", o)].decode("latin-1")

    def _read_exports(self):
        rva, size = self._dir(0)
        out = {}
        o = self._rva_off(rva) if rva else None
        if o is None:
            return out
        nfun, nnames, afun, anames, aords = struct.unpack_from("<IIIII", self.data, o + 20)
        fo, no, oo = self._rva_off(afun), self._rva_off(anames), self._rva_off(aords)
        if None in (fo, no, oo):
            return out
        for i in range(nnames):
            name = self._cstr_rva(struct.unpack_from("<I", self.data, no + 4 * i)[0])
            ordi = struct.unpack_from("<H", self.data, oo + 2 * i)[0]
            if ordi < nfun and name:
                out["_" + name] = self.base + struct.unpack_from("<I", self.data, fo + 4 * ordi)[0]
        return out

    def _read_imports(self):
        rva, _size = self._dir(1)
        out = {}
        o = self._rva_off(rva) if rva else None
        while o is not None and o + 20 <= len(self.data):
            ilt, _ts, _fc, _name, iat = struct.unpack_from("<IIIII", self.data, o)
            if not (ilt or iat):
                break
            lo = self._rva_off(ilt or iat)
            k = 0
            while lo is not None:
                e = struct.unpack_from("<Q", self.data, lo + 8 * k)[0]
                if not e:
                    break
                if not e >> 63:
                    nm = self._cstr_rva((e & 0x7FFFFFFF) + 2)
                    if nm:
                        out[self.base + iat + 8 * k] = "_" + nm
                k += 1
            o += 20
        return out

    def _read_pdata(self):
        rva, size = self._dir(3)
        o = self._rva_off(rva) if rva else None
        if o is None:
            return []
        starts = []
        for i in range(size // 12):
            b, e, u = struct.unpack_from("<III", self.data, o + 12 * i)
            if not b:
                continue
            uo = self._rva_off(u & ~1)
            chained = uo is not None and (self.data[uo] >> 3) & UNW_FLAG_CHAININFO
            if chained:  # a part of a function described elsewhere (a split-off cold block): not a start
                continue
            starts.append(self.base + b)
            self.fde_ranges[self.base + b] = e - b
        return sorted(set(starts))

    def _code_pointers_in_data(self):
        """Leaf functions have no unwind entry; the ones whose address is stored in data (vtable slots, callback
        tables) are function starts too."""
        code = [(s.addr, s.end) for s in self.sections if s.execute]
        out = set()
        for s in self.sections:
            if s.execute or s.zerofill or s.name in (".pdata", ".reloc", ".rsrc"):
                continue
            buf = self.data[s.offset:s.offset + s.raw_size]
            for v, in struct.iter_unpack("<Q", buf[:len(buf) // 8 * 8]):
                for lo, hi in code:
                    if lo <= v < hi:
                        out.add(v)
                        break
        return out

    def _read_tls(self):
        """The TLS directory (VAs): the template block start and end, and the address of the module's TLS index."""
        rva, size = self._dir(9)
        o = self._rva_off(rva) if rva and size >= 40 else None
        if o is None:
            return None
        start, end, index = struct.unpack_from("<QQQ", self.data, o)
        return {"start": start, "end": end, "index": index}

    def _read_codeview(self):
        rva, size = self._dir(6)
        o = self._rva_off(rva) if rva else None
        if o is None:
            return None
        for i in range(size // 28):
            typ, sz, _rva, ptr = struct.unpack_from("<IIII", self.data, o + 28 * i + 12)
            if typ == 2 and self.data[ptr:ptr + 4] == b"RSDS":
                d1, d2, d3 = struct.unpack_from("<IHH", self.data, ptr + 4)
                d4 = self.data[ptr + 12:ptr + 20]
                age = struct.unpack_from("<I", self.data, ptr + 20)[0]
                return "%08X%04X%04X%s%X" % (d1, d2, d3, d4.hex().upper(), age)
        return None

    # -- queries (the MachO interface) -----------------------------------------------------------------------------
    def sha256(self):
        return hashlib.sha256(self.data).hexdigest()

    def section_of(self, addr):
        i = bisect.bisect_right(self._sec_starts, addr) - 1
        if i >= 0:
            s = self.sections[i]
            if s.addr <= addr < s.end:
                return s
        return None

    def section(self, seg, name):
        for s in self.sections:
            if s.name == name and (seg is None or s.seg == seg):
                return s
        return None

    def file_offset(self, addr):
        s = self.section_of(addr)
        if s is None or s.zerofill or addr - s.addr >= s.raw_size:
            return None
        return s.offset + (addr - s.addr)

    def read(self, addr, n):
        off = self.file_offset(addr)
        return None if off is None else self.data[off:off + n]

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

    def u32(self, addr):
        off = self.file_offset(addr)
        if off is None or off + 4 > len(self.data):
            return None
        return struct.unpack_from("<I", self.data, off)[0]

    def cstring(self, addr, limit=512):
        off = self.file_offset(addr)
        if off is None:
            return None
        end = self.data.find(b"\0", off, off + limit)
        return None if end < 0 else self.data[off:end].decode("latin-1")

    def is_code(self, addr):
        s = self.section_of(addr)
        return s is not None and s.execute

    def is_data(self, addr):
        s = self.section_of(addr)
        return s is not None and not s.execute

    def code_sections(self):
        return [s for s in self.sections if s.execute and not s.zerofill]

    def data_sections(self):
        return [s for s in self.sections if not s.execute and not s.zerofill
                and s.name not in (".pdata", ".reloc", ".rsrc")]

    def symbol_map(self):
        return {k: [v] for k, v in self.exports.items()}

    def identity(self):
        return {"format": "pe", "arch": self.arch, "build_id": self.build_id, "image_base": "0x%x" % self.base,
                "timestamp": "0x%x" % self.timestamp}
