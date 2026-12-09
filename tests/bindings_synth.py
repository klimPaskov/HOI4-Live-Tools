"""Build tiny synthetic x86_64 Mach-O images for the binding resolver tests (no game bytes)."""
import struct
import uuid as _uuid

BASE = 0x100000000
TEXT = BASE + 0x1000
CSTR = BASE + 0x2000
DCONST = BASE + 0x3000
END = BASE + 0x4000


def uleb(v):
    out = bytearray()
    while True:
        b = v & 0x7F
        v >>= 7
        if v:
            out.append(b | 0x80)
        else:
            out.append(b)
            return bytes(out)


class Image:
    """Assemble code, strings and data at fixed addresses, then write a Mach-O."""

    def __init__(self):
        self.code = bytearray()
        self.cstr = bytearray()
        self.data = bytearray()
        self.funcs = []
        self.syms = []      # (name, addr)
        self.fixups = []    # (section, offset, kind, target-callable)

    # strings and data
    def string(self, s):
        a = CSTR + len(self.cstr)
        self.cstr += s.encode() + b"\0"
        return a

    def qwords(self, values):
        while len(self.data) % 8:
            self.data += b"\0"
        a = DCONST + len(self.data)
        for v in values:
            self.data += struct.pack("<q" if isinstance(v, int) and v < 0 else "<Q", v)
        return a

    def set_qword(self, addr, v):
        struct.pack_into("<Q", self.data, addr - DCONST, v)

    # code
    def func(self, parts):
        """parts: bytes, or ('lea', target_addr), ('call', target), ('jmp', target), ('const', imm32)"""
        while len(self.code) % 16:
            self.code += b"\x90"
        start = TEXT + len(self.code)
        self.funcs.append(start)
        for p in parts:
            pos = TEXT + len(self.code)
            if isinstance(p, bytes):
                self.code += p
            elif p[0] == "lea":
                self.code += b"\x48\x8d\x05"
                self.fixups.append(("rel", len(self.code), pos + 7, p[1]))
                self.code += b"\0\0\0\0"
            elif p[0] in ("call", "jmp"):
                self.code += b"\xe8" if p[0] == "call" else b"\xe9"
                self.fixups.append(("rel", len(self.code), pos + 5, p[1]))
                self.code += b"\0\0\0\0"
            elif p[0] == "const":
                self.code += b"\x55\x48\x89\xe5\xb8" + struct.pack("<I", p[1]) + b"\x5d\xc3"
        self.code += b"\xc3"
        return start

    def symbol(self, name, addr):
        self.syms.append((name, addr))

    def build(self):
        for kind, off, nxt, target in self.fixups:
            t = target() if callable(target) else target
            struct.pack_into("<i", self.code, off, t - nxt)
        assert len(self.code) <= 0x1000 and len(self.cstr) <= 0x1000 and len(self.data) <= 0x1000
        body = bytearray(0x4000)
        body[0x1000:0x1000 + len(self.code)] = self.code
        body[0x2000:0x2000 + len(self.cstr)] = self.cstr
        body[0x3000:0x3000 + len(self.data)] = self.data
        # linkedit: function starts, symtab, strtab
        fs = bytearray()
        prev = BASE
        for f in sorted(self.funcs):
            fs += uleb(f - prev)
            prev = f
        fs += b"\0"
        while len(fs) % 8:
            fs += b"\0"
        strtab = bytearray(b"\0")
        nl = bytearray()
        for name, addr in self.syms:
            sect = 1 if TEXT <= addr < CSTR else (3 if addr >= DCONST else 2)
            nl += struct.pack("<IBBhQ", len(strtab), 0x0F, sect, 0, addr)
            strtab += name.encode() + b"\0"
        linkedit_off = 0x4000
        fs_off = linkedit_off
        sym_off = fs_off + len(fs)
        str_off = sym_off + len(nl)
        linkedit = bytes(fs) + bytes(nl) + bytes(strtab)
        cmds = []

        def seg(name, vmaddr, vmsize, fileoff, filesize, prot, sects):
            c = struct.pack("<II16sQQQQiiII", 0x19, 72 + 80 * len(sects), name.encode(), vmaddr, vmsize, fileoff,
                            filesize, prot, prot, len(sects), 0)
            for sn, sg, addr, size, off, flags in sects:
                c += struct.pack("<16s16sQQIIIIIIII", sn.encode(), sg.encode(), addr, size, off, 4, 0, 0, flags, 0, 0, 0)
            return c

        cmds.append(seg("__PAGEZERO", 0, BASE, 0, 0, 0, []))
        cmds.append(seg("__TEXT", BASE, 0x3000, 0, 0x3000, 5, [
            ("__text", "__TEXT", TEXT, max(len(self.code), 1), 0x1000, 0x80000400),
            ("__cstring", "__TEXT", CSTR, max(len(self.cstr), 1), 0x2000, 0x2)]))
        cmds.append(seg("__DATA", DCONST, 0x1000, 0x3000, 0x1000, 3, [
            ("__const", "__DATA", DCONST, max(len(self.data), 1), 0x3000, 0)]))
        cmds.append(seg("__LINKEDIT", END, 0x1000, linkedit_off, len(linkedit), 1, []))
        cmds.append(struct.pack("<II", 0x1B, 24) + _uuid.UUID(int=0x1234).bytes)
        cmds.append(struct.pack("<IIII", 0x26, 16, fs_off, len(fs)))
        cmds.append(struct.pack("<IIIIII", 0x2, 24, sym_off, len(self.syms), str_off, len(strtab)))
        lc = b"".join(cmds)
        hdr = struct.pack("<IiiIIIII", 0xFEEDFACF, 0x01000007, 3, 2, len(cmds), len(lc), 0, 0)
        assert len(hdr) + len(lc) <= 0x1000
        body[0:len(hdr) + len(lc)] = hdr + lc
        return bytes(body) + linkedit


def standard():
    """An image with: a primary vtable (CFoo), a class with a sub-object vtable (CBar, offset-to-top -8), a class
    whose name has two typeinfos and two primary vtables (CDup: ambiguous), a uniquely referenced string, a direct
    call, a constant-returning slot and an exported factory symbol."""
    im = Image()
    n_foo = im.string("4CFoo")
    n_bar = im.string("4CBar")
    n_dup = im.string("4CDup")
    s_uni = im.string("only this function says hello")
    s_two = im.string("shared text")
    addr = {}
    ti_foo = im.qwords([0, n_foo, 0])

    def ti_foo_ph():
        return ti_foo
    addr["f_const"] = im.func([("const", 42)])
    addr["f_leaf"] = im.func([b"\x55\x48\x89\xe5\x5d"])
    addr["f_hello"] = im.func([b"\x55\x48\x89\xe5", ("lea", s_uni), ("call", addr["f_leaf"]), b"\x5d"])
    addr["f_share1"] = im.func([("lea", s_two)])
    addr["f_share2"] = im.func([("lea", s_two)])
    addr["g0"] = im.func([b"\x90"])
    addr["g1"] = im.func([b"\x90\x90"])
    addr["g2"] = im.func([b"\x90\x90\x90"])
    ti_foo = im.qwords([0, n_foo])
    n_baz = im.string("4CBaz")
    ti_baz = im.qwords([0, n_baz, 0])
    # CBar : CFoo (at 0), CBaz (at 8): a multiple-inheritance typeinfo with two (base, offset << 8 | public) pairs
    ti_bar = im.qwords([0, n_bar, 2 << 32, ti_foo_ph(), 2, ti_baz, (8 << 8) | 2])
    ti_dup1 = im.qwords([0, n_dup])
    ti_dup2 = im.qwords([0, n_dup])
    vt_foo = im.qwords([0, ti_foo, addr["f_hello"], addr["f_const"], addr["f_leaf"]]) + 16
    im.qwords([0])
    vt_bar = im.qwords([0, ti_bar, addr["g0"], addr["g1"]]) + 16
    vt_bar_sub = im.qwords([-8, ti_bar, addr["g2"]]) + 16
    im.qwords([0])
    vt_dup1 = im.qwords([0, ti_dup1, addr["g0"]]) + 16
    im.qwords([0])
    vt_dup2 = im.qwords([0, ti_dup2, addr["g1"]]) + 16
    im.qwords([0])
    addr["f_factory"] = im.func([("lea", vt_foo), b"\x48\x89\x07"])
    im.symbol("__ZN4CFoo6CreateEv", addr["f_factory"])
    im.symbol("__ZTI4CFoo", ti_foo)
    addr.update(ti_foo=ti_foo, ti_bar=ti_bar, vt_foo=vt_foo, vt_bar=vt_bar, vt_bar_sub=vt_bar_sub, vt_dup1=vt_dup1,
                vt_dup2=vt_dup2, s_uni=s_uni)
    return im.build(), addr
