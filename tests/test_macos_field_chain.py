"""scripts/macos_field_chain.py: which keys it asks about, which fields name a class, and what never votes."""
import importlib.util
import pathlib
import unittest

HERE = pathlib.Path(__file__).resolve().parent


def load(name, file):
    spec = importlib.util.spec_from_file_location(name, HERE.parent / 'scripts' / file)
    m = importlib.util.module_from_spec(spec)
    try:
        spec.loader.exec_module(m)
    except Exception as e:  # macos_disp_match finds llvm-objdump through xcrun when it loads
        raise unittest.SkipTest(f'{file} does not load here: {e}')
    return m


def table(fields, conf):
    return {'fields': fields, 'confidence': {'fields': conf}}


class FieldChain(unittest.TestCase):
    def setUp(self):
        self.fc = load('field_chain', 'macos_field_chain.py')
        self.var = load('variant', 'macos_build_variant.py')
        self.dm = load('disp_match', 'macos_disp_match.py')

    def test_targets_are_keys_verified_before_and_unverified_now(self):
        prev = table({'A': {'0x10': '0x18', '0x20': '0x28'}, 'B': {'0x30': '0x30'}},
                     {'A': {'0x10': 'high', '0x20': 'filled'}, 'B': {'0x30': 'filled'}})
        new = table({'A': {'0x10': '0x20', '0x20': '0x30', '0x40': '0x48'}, 'B': {'0x30': '0x38', '0x8': '0x8'}},
                     {'A': {'0x10': 'filled', '0x20': 'filled', '0x40': 'high'}, 'B': {'0x30': 'filled', '0x8': 'high'}})
        keys = {'classes': {'A': {'offsets': ['0x10', '0x20']}, 'B': {'offsets': ['0x30']}}}
        got = self.fc.targets(prev, new, keys, self.var.carry)
        # A+0x10 was verified (asked at its previous value 0x18); A+0x20 was only filled in a class that moved: not
        # asked; B+0x30 sat in a class none of whose fields moved before (asked at 0x30)
        self.assertEqual(dict(got), {'A': {'0x10': 0x18}, 'B': {'0x30': 0x30}})

    def test_contexts_prefer_moved_high_fields_and_high_offsets(self):
        prev = table({'A': {'0x8': '0x8', '0x100': '0x100', '0x300': '0x300', '0x310': '0x310'}},
                     {'A': {'0x8': 'high', '0x100': 'high', '0x300': 'high', '0x310': 'medium'}})
        new = table({'A': {'0x300': '0x318', '0x310': '0x310'}}, {'A': {'0x300': 'high', '0x310': 'high'}})
        reg, ctx = self.fc.contexts(prev, new, 'A', skip={'0x310'})
        self.assertEqual(reg, {(0x300, 0x318)})
        self.assertEqual(ctx, {0x300})   # 0x8 is too common, 0x100 is below the class's high offsets

    def test_indirect_calls_never_vote(self):
        insns = [('call', 'qword ptr [rcx + 0x268]'), ('mov', 'eax, dword ptr [rdi + 0x268]'),
                 ('jmp', 'qword ptr [rax + 0x10]')]
        self.assertEqual(self.fc.fields_only(insns, self.dm), [[], [('rdi', 0x268)], []])


if __name__ == '__main__':
    unittest.main()
