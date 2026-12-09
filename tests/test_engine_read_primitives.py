"""Check the shared typed read primitives and the licence notice that ships with them."""
from pathlib import Path
import struct
import unittest

from hoi4_live.engine.clausewitz.memory import ReadPrimitives
from hoi4_live.memory.winproc import ReadOnlyProcess as WindowsReader
from hoi4_live.platform.macos_memory import ReadOnlyProcess as MacReader
from hoi4_live.platform.linux_memory import ReadOnlyProcess as LinuxReader


ROOT = Path(__file__).resolve().parents[1]


class EngineReadPrimitiveTests(unittest.TestCase):
    def test_license_is_preserved_for_packaged_derived_code(self):
        packaged = (ROOT / "hoi4_live/engine/clausewitz/LICENSE").read_bytes()
        native = (ROOT / "native/LICENSE.clausewitz").read_bytes()
        self.assertEqual(packaged, native)
        self.assertTrue(packaged.startswith(b"MIT License"))
        self.assertIn(b"Copyright (c)", packaged)
        self.assertIn(b"The above copyright notice and this permission notice shall be included", packaged)
        self.assertIn("engine/clausewitz/LICENSE", (ROOT / "pyproject.toml").read_text())
        notice = (ROOT / "NOTICE").read_text(encoding="utf-8")
        self.assertIn("hoi4_live/engine/clausewitz/LICENSE", notice)
        self.assertIn("native/LICENSE.clausewitz", notice)

    def test_all_platform_readers_use_same_primitives(self):
        for reader in (WindowsReader, MacReader, LinuxReader):
            self.assertTrue(issubclass(reader, ReadPrimitives))
            for name in ("u8", "u16", "u32", "i32", "u64", "i64", "f32", "f64"):
                self.assertIs(getattr(reader, name), getattr(ReadPrimitives, name))

    def test_typed_decoders_delegate_exact_reads_without_native_imports(self):
        class Fixture(ReadPrimitives):
            def read(self, address, size):
                self.request = address, size
                return self.data
        fixture = Fixture()
        for name, fmt, value in (("u8", "B", 255), ("u16", "H", 65535),
                                 ("u32", "I", 2 ** 32 - 1), ("i32", "i", -1234),
                                 ("u64", "Q", 2 ** 63 + 1), ("i64", "q", -2 ** 40),
                                 ("f32", "f", 1.25), ("f64", "d", -2.75)):
            fixture.data = struct.pack("<" + fmt, value)
            self.assertEqual(getattr(fixture, name)(0x123400), value)
            self.assertEqual(fixture.request, (0x123400, len(fixture.data)))
        self.assertFalse(hasattr(fixture, "write"))
        with self.assertRaises(NotImplementedError):
            ReadPrimitives().read(0x123400, 8)


if __name__ == "__main__":
    unittest.main()
