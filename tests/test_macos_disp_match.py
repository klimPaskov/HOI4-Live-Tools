"""scripts/macos_disp_match.py: pairing a named old function with its new twin (no game files needed)."""
import importlib.util
import pathlib
import unittest

HERE = pathlib.Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location('disp_match', HERE.parent / 'scripts' / 'macos_disp_match.py')


def load():
    try:
        m = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(m)
        return m
    except Exception as e:  # the script finds llvm-objdump through xcrun when it loads
        raise unittest.SkipTest(f'macos_disp_match.py does not load here: {e}')


def body(a, b):
    return [('push', 'rbp'), ('mov', f'ecx, dword ptr [rdi + {a:#x}]'), ('mov', f'rdx, qword ptr [rdi + {b:#x}]'),
            ('ret', '')]


class PairNamed(unittest.TestCase):
    def setUp(self):
        self.m = load()

    def test_unique_shape_pairs_and_lists_moves(self):
        old = [(0x100, body(0x1c, 0x10)), (0x200, [('nop', '')])]
        new = [(0x900, [('nop', '')]), (0x980, body(0x24, 0x10))]
        self.assertEqual(self.m.pair_named(old, new, {0x100})[0x100], ('unique', 0x980, [(0x1c, 0x24)], 1))

    def test_shared_shape_pairs_only_the_unchanged_reader(self):
        # the first same-shape function in the new build reads another list class (+0x14/+0x8): not the twin
        old = [(0x100, body(0x1c, 0x10)), (0x180, body(0x14, 0x8))]
        new = [(0x900, body(0x14, 0x8)), (0x980, body(0x1c, 0x10))]
        self.assertEqual(self.m.pair_named(old, new, {0x100})[0x100], ('exact', 0x980, [], 2))

    def test_shared_shape_without_one_exact_reader_is_ambiguous(self):
        old = [(0x100, body(0x1c, 0x10))]
        new = [(0x900, body(0x14, 0x8)), (0x980, body(0x24, 0x18))]
        self.assertEqual(self.m.pair_named(old, new, {0x100})[0x100], ('ambiguous', None, [], 2))

    def test_no_twin(self):
        self.assertEqual(self.m.pair_named([(0x100, body(0x1c, 0x10))], [(0x900, [('nop', '')])], {0x100})[0x100],
                         ('none', None, [], 0))


if __name__ == '__main__':
    unittest.main()
