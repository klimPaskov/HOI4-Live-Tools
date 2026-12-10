"""Stage 1 on ELF: a small position-independent executable built inside the test (no game binary needed)."""
import os
import struct
import sys
import tempfile
import unittest

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, os.path.join(ROOT, "scripts", "bindings"))
import anchors  # noqa: E402
import engine  # noqa: E402
import index  # noqa: E402
import macho  # noqa: E402

F_A, F_B = 0x1000, 0x1020
NAME, HELLO = 0x2000, 0x2008
HDR = 0x2100
TI, VT = 0x3000, 0x3010  # typeinfo; vtable start (address point VT + 16)
RELA, NOTE = 0x3100, 0x3200
BUILD_ID = bytes(range(20))


def build_elf():
    img = bytearray(0x3300)
    # .text: F_A returns; F_B loads the vtable address point, then calls F_A
    img[F_A:F_A + 6] = b"\x55\x48\x89\xe5\x5d\xc3"
    code = b"\x48\x8d\x05" + struct.pack("<i", (VT + 16) - (F_B + 7))
    code += b"\xe8" + struct.pack("<i", F_A - (F_B + 7 + 5)) + b"\xc3"
    img[F_B:F_B + len(code)] = code
    # .rodata
    img[NAME:NAME + 6] = b"4CFoo\0"
    img[HELLO:HELLO + 6] = b"hello\0"
    # .eh_frame_hdr: version 1, eh_frame_ptr sdata4|pcrel, count udata4, table sdata4|datarel
    hdr = bytes([1, 0x1B, 0x03, 0x3B]) + struct.pack("<iI", 0, 2)
    for f in (F_A, F_B):
        hdr += struct.pack("<ii", f - HDR, 0)
    img[HDR:HDR + len(hdr)] = hdr
    # .data.rel.ro: typeinfo [class vtable (import), name], vtable [offset-to-top, typeinfo, slot 0]; pointers 0 on disk
    struct.pack_into("<qq", img, VT, 0, 0)
    # .rela.dyn: R_X86_64_RELATIVE for the three pointers
    for i, (where, add) in enumerate(((TI + 8, NAME), (VT + 8, TI), (VT + 16, F_A))):
        struct.pack_into("<QQq", img, RELA + 24 * i, where, 8, add)
    # .note.gnu.build-id
    struct.pack_into("<III", img, NOTE, 4, len(BUILD_ID), 3)
    img[NOTE + 12:NOTE + 16] = b"GNU\0"
    img[NOTE + 16:NOTE + 16 + len(BUILD_ID)] = BUILD_ID
    # section headers: (name, type, flags, addr, size)
    secs = [("", 0, 0, 0, 0), (".text", 1, 6, F_A, 0x100), (".rodata", 1, 2, NAME, 0x100),
            (".eh_frame_hdr", 1, 2, HDR, len(hdr)), (".data.rel.ro", 1, 3, TI, 0x40),
            (".rela.dyn", 4, 2, RELA, 72), (".note.gnu.build-id", 7, 2, NOTE, 16 + len(BUILD_ID))]
    names = b"\0"
    offs = []
    for s in secs[1:] + [(".shstrtab",)]:
        offs.append(len(names))
        names += s[0].encode() + b"\0"
    shstr_off = len(img)
    img += names
    while len(img) % 8:
        img += b"\0"
    shoff = len(img)
    rows = [struct.pack("<IIQQQQIIQQ", 0, 0, 0, 0, 0, 0, 0, 0, 0, 0)]
    for (n, typ, flags, addr, size), no in zip(secs[1:], offs):
        rows.append(struct.pack("<IIQQQQIIQQ", no, typ, flags, addr, addr, size, 0, 0, 8, 24 if typ == 4 else 0))
    rows.append(struct.pack("<IIQQQQIIQQ", offs[-1], 3, 0, 0, shstr_off, len(names), 0, 0, 1, 0))
    img += b"".join(rows)
    ehdr = b"\x7fELF" + bytes([2, 1, 1]) + b"\0" * 9
    ehdr += struct.pack("<HHIQQQIHHHHHH", 3, 62, 1, 0, 0, shoff, 0, 64, 56, 0, 64, len(rows), len(rows) - 1)
    img[0:64] = ehdr
    return bytes(img)


class ElfStage1(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        f = tempfile.NamedTemporaryFile(delete=False, suffix=".elf")
        f.write(build_elf())
        f.close()
        cls.path = f.name
        cls.img = macho.load(cls.path)
        cls.ix = index.ImageIndex(cls.img)
        cls.R = anchors.Resolver(cls.img, cls.ix)

    @classmethod
    def tearDownClass(cls):
        os.unlink(cls.path)

    def test_identity_and_function_starts(self):
        self.assertEqual(self.img.format, "elf")
        self.assertEqual(self.img.build_id, BUILD_ID.hex())
        self.assertEqual(self.img.function_starts, [F_A, F_B])
        self.assertEqual(self.img.relative, 3)

    def test_relocated_pointers_and_rtti(self):
        self.assertEqual(self.img.u64(TI + 8), NAME)  # 0 on disk, the RELATIVE addend in memory
        self.assertEqual(self.R.vtables_of("4CFoo"), [VT + 16])
        self.assertTrue(self.R.pin({"kind": "rtti_at", "name": "4CFoo"}, VT + 16))
        self.assertEqual(self.R.vtable_slots(VT + 16)[0][1], F_A)

    def test_code_references(self):
        self.assertEqual(self.ix.functions_referencing(VT + 16), [F_B])
        self.assertEqual(self.ix.calls_in(F_B, ("call",)), [F_A])
        self.assertEqual(self.R.a_string_ref({"text": "hello"}), [])

    def test_formats_select_anchors_and_ids(self):
        b = {"id": "vt.foo", "kind": "vtable", "depends_on": [],
             "anchors": [{"kind": "symbol", "name": "__ZTV4CFoo", "formats": ["macho"]}, {"kind": "rtti", "name": "4CFoo"}],
             "pins": [{"kind": "rtti_at", "name": "4CFoo"}]}
        r = engine.resolve_one(self.R, b, {})
        self.assertEqual((r["verdict"], r["value"]), ("pinned", "0x%x" % (VT + 16)))
        only_mac = dict(b, id="vt.mac", formats=["macho"])
        self.assertEqual(engine.resolve_one(self.R, only_mac, {})["verdict"], "not_applicable")


if __name__ == "__main__":
    unittest.main()
