"""Stage 1 on PE: a small x64 executable with MSVC run-time type information, built inside the test."""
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

BASE = 0x140000000
TEXT_RVA, TEXT_RAW = 0x1000, 0x400
RDATA_RVA, RDATA_RAW = 0x2000, 0x800
F_A, F_B, F_LEAF, F_TLS = 0x1000, 0x1020, 0x1040, 0x1080  # RVAs
TLS_DIR, TLS_IDX, TLS_BLOCK = 0x23A0, 0x23D0, 0x23E0
TD, COL, CHD, BCA, BCD, VT, HELLO, PDATA, UNW = (0x2000, 0x2040, 0x2060, 0x2080, 0x2090, 0x20C8, 0x2100,
                                                  0x2200, 0x2300)
GUID = bytes(range(16))


def build_pe():
    img = bytearray(0xC00)
    img[0:2] = b"MZ"
    struct.pack_into("<I", img, 0x3C, 0x40)
    img[0x40:0x44] = b"PE\0\0"
    struct.pack_into("<HHIIIHH", img, 0x44, 0x8664, 2, 0x12345678, 0, 0, 240, 0x22)
    opt = 0x58
    struct.pack_into("<H", img, opt, 0x20B)
    struct.pack_into("<Q", img, opt + 24, BASE)
    struct.pack_into("<I", img, opt + 56, 0x3000)
    struct.pack_into("<I", img, opt + 108, 16)
    struct.pack_into("<II", img, opt + 112 + 3 * 8, PDATA, 36)          # exception directory
    struct.pack_into("<II", img, opt + 112 + 6 * 8, 0x2340, 28)         # debug directory
    struct.pack_into("<II", img, opt + 112 + 9 * 8, TLS_DIR, 40)        # TLS directory
    sec = opt + 240
    for name, rva, raw, chars in ((b".text", TEXT_RVA, TEXT_RAW, 0x60000020), (b".rdata", RDATA_RVA, RDATA_RAW, 0x40000040)):
        img[sec:sec + 8] = name.ljust(8, b"\0")
        struct.pack_into("<IIII", img, sec + 8, 0x400, rva, 0x400, raw)
        struct.pack_into("<I", img, sec + 36, chars)
        sec += 40

    def t(rva):  # file offset of an RVA in .text
        return TEXT_RAW + rva - TEXT_RVA

    def r(rva):
        return RDATA_RAW + rva - RDATA_RVA
    # F_A: a frame function; F_B: lea rax, [vtable]; lea rcx, [hello]; call F_A; ret; F_LEAF: mov dword [rdx], 0x2a;
    # mov rax, rdx; ret (an MSVC 'return the type id' leaf, no unwind entry, reached only through the vtable)
    img[t(F_A):t(F_A) + 6] = b"\x40\x53\x48\x83\xec\x20"
    code = b"\x48\x8d\x05" + struct.pack("<i", VT - (F_B + 7))
    code += b"\x48\x8d\x0d" + struct.pack("<i", HELLO - (F_B + 14))
    code += b"\xe8" + struct.pack("<i", F_A - (F_B + 19)) + b"\xc3"
    img[t(F_B):t(F_B) + len(code)] = code
    img[t(F_LEAF):t(F_LEAF) + 10] = b"\xc7\x02\x2a\x00\x00\x00\x48\x8b\xc2\xc3"
    # F_TLS: mov rax, gs:[0x58]; mov ecx, [tls index]; mov rbx, [rax+rcx*8]; mov eax, 0x10; cmp dword [rax+rbx], 0; ret
    tls = b"\x65\x48\x8b\x04\x25\x58\x00\x00\x00" + b"\x8b\x0d" + struct.pack("<i", TLS_IDX - (F_TLS + 15))
    tls += b"\x48\x8b\x1c\xc8\xb8\x10\x00\x00\x00\x83\x3c\x18\x00\xc3"
    img[t(F_TLS):t(F_TLS) + len(tls)] = tls
    # MSVC RTTI for class CFoo (no bases)
    img[r(TD) + 16:r(TD) + 27] = b".?AVCFoo@@\0"
    struct.pack_into("<IIIIII", img, r(COL), 1, 0, 0, TD, CHD, COL)
    struct.pack_into("<IIII", img, r(CHD), 0, 0, 1, BCA)
    struct.pack_into("<I", img, r(BCA), BCD)
    struct.pack_into("<IIiiiII", img, r(BCD), TD, 0, 0, -1, 0, 0, CHD)
    struct.pack_into("<QQQQ", img, r(VT) - 8, BASE + COL, BASE + F_A, BASE + F_B, BASE + F_LEAF)
    img[r(HELLO):r(HELLO) + 6] = b"hello\0"
    struct.pack_into("<IIIIIIIII", img, r(PDATA), F_A, F_A + 6, UNW, F_B, F_B + len(code), UNW, F_TLS, F_TLS + len(tls), UNW)
    struct.pack_into("<QQQ", img, r(TLS_DIR), BASE + TLS_BLOCK, BASE + TLS_BLOCK + 0x40, BASE + TLS_IDX)
    img[r(UNW)] = 1  # version 1, no flags
    # debug directory: one CodeView record (RSDS, GUID, age 3)
    struct.pack_into("<IIHHIIII", img, r(0x2340), 0, 0, 0, 0, 2, 24, 0x2370, r(0x2370))
    img[r(0x2370):r(0x2370) + 4] = b"RSDS"
    img[r(0x2370) + 4:r(0x2370) + 20] = GUID
    struct.pack_into("<I", img, r(0x2370) + 20, 3)
    return bytes(img)


class PeStage1(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        f = tempfile.NamedTemporaryFile(delete=False, suffix=".exe")
        f.write(build_pe())
        f.close()
        cls.path = f.name
        cls.img = macho.load(cls.path)
        cls.ix = index.ImageIndex(cls.img)
        cls.R = anchors.Resolver(cls.img, cls.ix)

    @classmethod
    def tearDownClass(cls):
        os.unlink(cls.path)

    def test_identity_and_functions(self):
        self.assertEqual(self.img.format, "pe")
        d1, d2, d3 = struct.unpack_from("<IHH", GUID)
        self.assertEqual(self.img.build_id, "%08X%04X%04X%s3" % (d1, d2, d3, GUID[8:].hex().upper()))
        self.assertEqual(self.img.function_starts, [BASE + F_A, BASE + F_B, BASE + F_LEAF, BASE + F_TLS])
        self.assertEqual(self.img.fde_ranges[BASE + F_A], 6)

    def test_msvc_rtti(self):
        self.assertEqual(anchors.itanium_to_msvc("N2Ns4CFooE")[0], ".?AVCFoo@Ns@@")
        self.assertEqual(anchors.msvc_to_itanium(".?AVCFoo@Ns@@"), "N2Ns4CFooE")
        tpl = "8CListboxI5CItem5CListE"  # a one-level template over plain classes
        self.assertEqual(anchors.itanium_to_msvc(tpl)[0], ".?AV?$CListbox@VCItem@@VCList@@@@")
        self.assertEqual(anchors.msvc_to_itanium(".?AV?$CListbox@VCItem@@VCList@@@@"), tpl)
        vt = BASE + VT
        self.assertEqual(self.R.vtables_of("4CFoo"), [vt])
        self.assertTrue(self.R.pin({"kind": "rtti_at", "name": "4CFoo"}, vt))
        self.assertEqual(self.R.base_paths("4CFoo"), [])
        self.assertEqual([f for _o, f in self.R.vtable_slots(vt)], [BASE + F_A, BASE + F_B, BASE + F_LEAF])
        self.assertEqual(self.R.const_return(BASE + F_LEAF), 42)

    def test_code_references_and_resolve(self):
        self.assertEqual(self.R.a_string_ref({"text": "hello"}), [BASE + F_B])
        self.assertEqual(self.ix.functions_referencing(BASE + VT), [BASE + F_B])
        b = {"id": "vt.foo", "kind": "vtable", "depends_on": [], "anchors": [{"kind": "rtti", "name": "4CFoo"}],
             "pins": [{"kind": "rtti_at", "name": "4CFoo"}]}
        r = engine.resolve_one(self.R, b, {})
        self.assertEqual((r["verdict"], r["value"]), ("pinned", "0x%x" % (BASE + VT)))

    def test_thread_local_route(self):
        self.assertEqual(self.img.tls["index"], BASE + TLS_IDX)
        self.R.values["fn.tls"] = BASE + F_TLS
        f = "fn.tls"
        self.assertEqual(self.R.a_tls_index({"function": f}), [BASE + TLS_IDX])
        self.assertEqual(self.R.a_tls_block_offset({"function": f}), [0x10])
        self.assertTrue(self.R.pin({"kind": "is_tls_index"}, BASE + TLS_IDX))
        self.assertTrue(self.R.pin({"kind": "within_tls_block"}, 0x10))
        self.assertFalse(self.R.pin({"kind": "within_tls_block"}, 0x40))


if __name__ == "__main__":
    unittest.main()
