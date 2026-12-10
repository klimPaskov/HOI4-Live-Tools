"""RIP-relative operand decoding of the stage-1 index on invented instructions: the target is the end of the
whole instruction (displacement and any immediate) plus the displacement."""
import os
import struct
import sys
import unittest

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, os.path.join(ROOT, "scripts", "bindings"))
import index  # noqa: E402

BASE = 0x1000
TARGET = 0x5000


def enc(prefix, imm):
    """prefix (opcode bytes + ModRM) + disp32 to TARGET + immediate, placed at BASE."""
    end = BASE + len(prefix) + 4 + len(imm)
    return prefix + struct.pack("<i", TARGET - end) + imm


class RipOperands(unittest.TestCase):
    def check(self, prefix, imm):
        buf = enc(prefix, imm)
        got = index.rip_operands(buf, BASE, 0, 0x10000)
        self.assertIn((BASE + len(prefix), TARGET), got, (prefix + imm).hex())
        self.assertEqual([t for _s, t in got if _s == BASE + len(prefix)], [TARGET], (prefix + imm).hex())

    def test_no_immediate(self):
        self.check(b"\x48\x8b\x05", b"")          # mov rax, [rip+X]
        self.check(b"\x48\x8d\x0d", b"")          # lea rcx, [rip+X]
        self.check(b"\xff\x15", b"")              # call [rip+X]
        self.check(b"\xf7\x1d", b"")              # neg dword [rip+X]
        self.check(b"\xd1\x25", b"")              # shl dword [rip+X], 1

    def test_imm8(self):
        self.check(b"\x80\x3d", b"\x00")          # cmp byte [rip+X], 0
        self.check(b"\x83\x3d", b"\xff")          # cmp dword [rip+X], -1
        self.check(b"\xc6\x05", b"\x01")          # mov byte [rip+X], 1
        self.check(b"\xf6\x05", b"\x01")          # test byte [rip+X], 1
        self.check(b"\xc1\x25", b"\x03")          # shl dword [rip+X], 3
        self.check(b"\x6b\x05", b"\x07")          # imul eax, [rip+X], 7
        self.check(b"\x0f\xba\x25", b"\x05")      # bt dword [rip+X], 5

    def test_imm32_and_imm16(self):
        self.check(b"\xc7\x05", b"\x01\x00\x00\x00")          # mov dword [rip+X], 1
        self.check(b"\x48\xc7\x05", b"\x01\x00\x00\x00")      # mov qword [rip+X], 1
        self.check(b"\x81\x3d", b"\x0a\x38\x00\x00")          # cmp dword [rip+X], imm32
        self.check(b"\xf7\x05", b"\x00\x01\x00\x00")          # test dword [rip+X], imm32
        self.check(b"\x66\xc7\x05", b"\x01\x00")              # mov word [rip+X], 1
        self.check(b"\x66\x81\x3d", b"\x34\x12")              # cmp word [rip+X], imm16


if __name__ == "__main__":
    unittest.main()
