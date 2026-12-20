"""Read-only ELF64 x86-64 parser for the binding resolver (standard library only).

Gives stage 1 the same view of a Linux game executable that macho.py gives of a Mach-O image:

- sections, with segment-like names: read-only allocated sections report seg "__TEXT", writable ones "__DATA", so
  anchors that ask for read-only or writable data work unchanged; the ELF section name is kept (.rodata, ...);
- plain pointer reads: a position-independent executable stores 0 on disk where the loader adds the image base, so
  every R_X86_64_RELATIVE addend is written into an in-memory copy of the file (the file is never changed); a
  pointer read then gives the image-relative value, as on Mach-O;
- function starts from the .eh_frame_hdr search table (one entry per FDE), the symbol tables (.symtab when present,
  .dynsym always), PLT stubs named from .rela.plt, and the GNU build id.

Addresses are image-relative (the image base is 0), which is how the runtime's Linux tables are keyed. Symbol and
import names get the leading underscore Mach-O adds to C-level names, so one id names the same symbol on both.
"""
import bisect
import hashlib
import struct

from macho import FormatError

SHT_NOBITS = 8
SHF_WRITE = 0x1
SHF_ALLOC = 0x2
SHF_EXECINSTR = 0x4
R_X86_64_64 = 1
R_X86_64_GLOB_DAT = 6
R_X86_64_JUMP_SLOT = 7
R_X86_64_RELATIVE = 8
LOADER_SECTIONS = (".interp", ".note.gnu.property", ".note.gnu.build-id", ".note.ABI-tag", ".gnu.hash", ".hash",
                   ".dynsym", ".dynstr", ".gnu.version", ".gnu.version_r", ".rela.dyn", ".rela.plt", ".eh_frame_hdr",
                   ".eh_frame", ".gcc_except_table", ".dynamic", ".init_array", ".fini_array")
STUB_FLAG = 0x8  # the Mach-O S_SYMBOL_STUBS type, which the index uses to recognise stub sections


class Section:
    __slots__ = ("seg", "name", "addr", "size", "offset", "flags", "reserved1", "reserved2", "execute", "zerofill")

    def __init__(self, name, addr, size, offset, shflags, shtype):
        self.name, self.addr, self.size, self.offset = name, addr, size, offset
        self.execute = bool(shflags & SHF_EXECINSTR)
        self.zerofill = shtype == SHT_NOBITS
        self.seg = "__DATA" if shflags & SHF_WRITE else "__TEXT"
        self.flags = STUB_FLAG if name in (".plt", ".plt.got", ".plt.sec") else 0
        self.reserved1 = self.reserved2 = 0

    @property
    def end(self):
        return self.addr + self.size

    def __repr__(self):
        return "Section(%s,0x%x,0x%x)" % (self.name, self.addr, self.size)


def _read_encoded(d, pos, enc, here, datarel):
    """One DWARF pointer-encoded value as used by .eh_frame_hdr (absptr/udata4/sdata4/sdata8, pcrel/datarel)."""
    fmt = enc & 0x0F
    if fmt == 0x0B:
        v, n = struct.unpack_from("<i", d, pos)[0], 4
    elif fmt == 0x03:
        v, n = struct.unpack_from("<I", d, pos)[0], 4
    elif fmt in (0x00, 0x04):
        v, n = struct.unpack_from("<Q", d, pos)[0], 8
    elif fmt == 0x0C:
        v, n = struct.unpack_from("<q", d, pos)[0], 8
    else:
        raise FormatError("unsupported .eh_frame_hdr encoding 0x%x" % enc)
    app = enc & 0x70
    if app == 0x10:
        v += here
    elif app == 0x30:
        v += datarel
    return v, pos + n


class ELF:
    format = "elf"

    def __init__(self, data, path=None):
        self.path = path
        if data[:4] != b"\x7fELF":
            raise FormatError("not an ELF image")
        if data[4] != 2 or data[5] != 1:
            raise FormatError("only 64-bit little-endian ELF is supported")
        e_type, e_machine = struct.unpack_from("<HH", data, 16)
        if e_machine != 62:
            raise FormatError("only x86-64 ELF is supported (machine %d)" % e_machine)
        self.arch = "x86_64"
        self.pie = e_type == 3
        self.base = 0
        e_shoff, = struct.unpack_from("<Q", data, 0x28)
        e_shentsize, e_shnum, e_shstrndx = struct.unpack_from("<HHH", data, 0x3A)
        if not e_shoff or not e_shnum:
            raise FormatError("ELF without section headers (stage 1 needs them)")
        raw = []
        for i in range(e_shnum):
            nm, typ, flags, addr, off, size, link, info, _al, ent = struct.unpack_from(
                "<IIQQQQIIQQ", data, e_shoff + i * e_shentsize)
            raw.append((nm, typ, flags, addr, off, size, link, info, ent))
        so = raw[e_shstrndx][4]

        def sname(n):
            return data[so + n:data.index(b"\0", so + n)].decode("ascii", "replace")
        self._raw = [(sname(r[0]),) + r[1:] for r in raw]
        self.sections = sorted((Section(n, addr, size, off, flags, typ)
                                for n, typ, flags, addr, off, size, _l, _i, _e in self._raw
                                if flags & SHF_ALLOC and addr), key=lambda s: s.addr)
        self._sec_starts = [s.addr for s in self.sections]
        self.build_id = self._read_build_id(data)
        self.uuid = self.build_id  # resolve.py names results by this
        buf = bytearray(data)
        self.relative = 0
        self.import_slots = {}  # data address (GOT / pointer) -> imported symbol name
        self.symbols = []
        dynsyms = self._read_symbols(data, ".dynsym", ".dynstr")
        self._apply_relocs(data, buf, dynsyms)
        self.data = bytes(buf)
        self.symbols = dynsyms + self._read_symbols(data, ".symtab", ".strtab")
        self.function_starts = self._read_eh_frame_hdr()
        for name, value, typ, shndx in self.symbols:
            if typ == 2 and value and shndx:  # STT_FUNC defined here
                self.function_starts.append(value)
        self.function_starts = sorted(set(self.function_starts))
        self.stub_names = self._read_plt(data, dynsyms)
        self.exports = {}

    # -- parsing ---------------------------------------------------------------------------------------------------
    def _sec(self, name):
        for r in self._raw:
            if r[0] == name:
                return r
        return None

    def _read_build_id(self, data):
        r = self._sec(".note.gnu.build-id")
        if not r:
            return None
        off = r[4]
        namesz, descsz, _typ = struct.unpack_from("<III", data, off)
        p = off + 12 + ((namesz + 3) & ~3)
        return data[p:p + descsz].hex()

    def _read_symbols(self, data, tab, strtab):
        r, s = self._sec(tab), self._sec(strtab)
        if not r or not s:
            return []
        out = []
        soff = s[4]
        for i in range(r[5] // 24):
            st_name, st_info, _o, st_shndx, st_value, _sz = struct.unpack_from("<IBBHQQ", data, r[4] + 24 * i)
            name = data[soff + st_name:data.index(b"\0", soff + st_name)].decode("ascii", "replace") if st_name else ""
            out.append((name, st_value, st_info & 0xF, st_shndx))
        return out

    def _apply_relocs(self, data, buf, dynsyms):
        for name in (".rela.dyn", ".rela.plt"):
            r = self._sec(name)
            if not r:
                continue
            for i in range(r[5] // 24):
                off, info, add = struct.unpack_from("<QQq", data, r[4] + 24 * i)
                typ, sym = info & 0xFFFFFFFF, info >> 32
                fo = self.file_offset(off)
                if typ == R_X86_64_RELATIVE:
                    if fo is not None:
                        struct.pack_into("<q", buf, fo, add)
                        self.relative += 1
                elif typ in (R_X86_64_64, R_X86_64_GLOB_DAT, R_X86_64_JUMP_SLOT) and sym < len(dynsyms):
                    nm, value, _t, shndx = dynsyms[sym]
                    if shndx and value and fo is not None:  # a symbol defined in this image: its address
                        struct.pack_into("<q", buf, fo, value + (add if typ == R_X86_64_64 else 0))
                    elif nm:
                        self.import_slots[off] = "_" + nm

    def _read_eh_frame_hdr(self):
        r = self._sec(".eh_frame_hdr")
        if not r:
            return []
        d, base_off, base_va = self.data, r[4], r[3]
        _ver, ptr_enc, cnt_enc, tab_enc = d[base_off:base_off + 4]
        pos = base_off + 4
        _eh, pos = _read_encoded(d, pos, ptr_enc, base_va + (pos - base_off), base_va)
        count, pos = _read_encoded(d, pos, cnt_enc, base_va + (pos - base_off), base_va)
        out = []
        self.fde_ranges = {}
        for _ in range(count):
            loc, pos = _read_encoded(d, pos, tab_enc, base_va + (pos - base_off), base_va)
            fde, pos = _read_encoded(d, pos, tab_enc, base_va + (pos - base_off), base_va)
            out.append(loc)
            # the FDE's own pc_begin (pcrel sdata4, the GCC default) must equal the table entry; then pc_range is
            # the function's exact length (cold parts split off by the compiler have their own FDE)
            fo = self.file_offset(fde)
            if fo is not None and fo + 16 <= len(d):
                begin = fde + 8 + struct.unpack_from("<i", d, fo + 8)[0]
                if begin == loc:
                    self.fde_ranges[loc] = struct.unpack_from("<I", d, fo + 12)[0]
        return out

    def _read_plt(self, data, dynsyms):
        """PLT entry -> imported name. Lazy .plt: entry k+1 (16 bytes each, after the resolver entry) jumps through
        the GOT slot of .rela.plt entry k; .plt.got / .plt.sec entries are `jmp [rip+GOT]`, named by their GOT slot."""
        out = {}
        for sec in self.sections:
            if sec.flags != STUB_FLAG:
                continue
            for a in range(sec.addr, sec.end, 8 if sec.name == ".plt.got" else 16):
                b = self.read(a, 16) or b""
                for p in range(0, 10):
                    if b[p:p + 2] == b"\xff\x25":  # jmp [rip+disp32]
                        slot = a + p + 6 + struct.unpack_from("<i", b, p + 2)[0]
                        nm = self.import_slots.get(slot)
                        if nm:
                            out[a] = nm
                        break
        for slot, nm in self.import_slots.items():
            out.setdefault(slot, nm)
        return out

    # -- queries (the MachO interface) -----------------------------------------------------------------------------
    def sha256(self):
        with open(self.path, "rb") as f:
            return hashlib.sha256(f.read()).hexdigest()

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
        if s is None or s.zerofill:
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
        return [s for s in self.sections if s.execute and not s.zerofill and s.flags != STUB_FLAG]

    def data_sections(self):
        """Program data only: loader tables (relocations, symbols, notes, unwind tables) hold addresses too and
        would read as false references."""
        return [s for s in self.sections if not s.execute and not s.zerofill and s.name not in LOADER_SECTIONS]

    def symbol_map(self):
        m = {}
        for name, value, typ, shndx in self.symbols:
            if name and shndx and value and typ in (1, 2):  # STT_OBJECT, STT_FUNC
                lst = m.setdefault("_" + name, [])
                if value not in lst:
                    lst.append(value)
        return m

    def identity(self):
        return {"format": "elf", "arch": self.arch, "build_id": self.build_id, "image_base": "0x0"}
