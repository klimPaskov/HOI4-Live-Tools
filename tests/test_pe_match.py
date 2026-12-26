"""scripts/pe_match.py and scripts/pe_flow.py on written-out instructions; no binary and no disassembler needed."""

import collections
import importlib.util
import json
import pathlib
import types
import unittest

ROOT = pathlib.Path(__file__).resolve().parents[1]
_spec = importlib.util.spec_from_file_location('pe_match', ROOT / 'scripts' / 'pe_match.py')
pm = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(pm)


def code(*lines, start=0x1000):
    """(address, size, mnemonic, operands) of instructions that are all 4 bytes long."""
    out = []
    for i, line in enumerate(lines):
        mn, _, ops = line.partition(' ')
        out.append((start + 4 * i, 4, mn, ops))
    return out


class Order(unittest.TestCase):
    def test_a_member_out_of_order_is_dropped_and_a_reviewed_one_stays(self):
        found = {'a': (0x10, 0x18), 'b': (0x50, 0x58), 'c': (0x58, 0x30), 'd': (0x60, 0x68), 'same': (0x60, 0x68)}
        self.assertEqual(pm.disordered(found), {'b', 'c'})      # nothing says which of the two is wrong
        self.assertEqual(pm.disordered(dict(found, e=(0x54, 0x5c))), {'c'})
        self.assertEqual(pm.disordered(found, {'c'}), {'b'})
        self.assertEqual(pm.disordered({}), set())


class Accesses(unittest.TestCase):
    def taken(self, *lines, seeds=('rcx',), **more):
        return pm.accesses(code(*lines), seeds, pm.WIN_CLOBBERED, **more)

    def test_the_object_is_followed_through_copies_stack_and_calls(self):
        got = self.taken('mov rbx, rcx', 'mov qword ptr [rsp + 0x20], rcx', 'mov eax, dword ptr [rbx + 0x58]',
                         'call 0x9000', 'mov r8, qword ptr [rcx + 0x10]',       # rcx does not survive the call
                         'mov rdx, qword ptr [rsp + 0x20]', 'movzx eax, byte ptr [rdx + 0x6d9]')
        self.assertEqual(got, {0x58: {'d'}, 0x6d9: {'b'}})

    def test_an_adjusted_pointer_keeps_its_offset(self):
        self.assertEqual(self.taken('lea rdx, [rcx + 0x100]', 'mov rax, qword ptr [rdx + 0x8]'),
                         {0x100: {'l'}, 0x108: {'q'}})

    def test_through_a_member_of_the_parent(self):
        got = self.taken('mov rax, qword ptr [rcx + 0xf68]', 'mov rdx, qword ptr [rcx + 0xf60]',
                         'mov eax, dword ptr [rax + 0x58]', 'mov eax, dword ptr [rdx + 0x40]', via=0xf68)
        self.assertEqual(got, {0x58: {'d'}})


class Shifts(unittest.TestCase):
    def test_a_run_shares_its_shift_and_fills_the_member_nobody_reads(self):
        a = {0x10: {'q'}, 0x20: {'d'}, 0x400: {'q'}, 0x408: {'d'}, 0x418: {'b'}}
        b = {0x10: {'q'}, 0x20: {'d'}, 0x428: {'q'}, 0x430: {'d'}, 0x440: {'b'}}
        got = pm.shifts([(a, b)] * 3, {0x410})
        self.assertEqual({x: y for x, (y, _, _) in got.items()},
                         {0x10: 0x10, 0x20: 0x20, 0x400: 0x428, 0x408: 0x430, 0x410: 0x438, 0x418: 0x440})
        self.assertEqual((got[0x408][1], got[0x410][1]), ('high', 'filled'))

    def test_one_function_does_not_prove_a_far_move(self):
        self.assertNotIn(pm.shifts([({0x28: {'q'}}, {0x388: {'q'}})])[0x28][1], pm.ACCEPT)


class Names(unittest.TestCase):
    def test_msvc_names_become_itanium_names(self):
        self.assertEqual(pm.itanium_name('.?AVCArmy@@'), '5CArmy')
        self.assertEqual(pm.itanium_name('.?AVCProject@NProject@@'), 'N8NProject8CProjectE')
        self.assertIsNone(pm.itanium_name('.?AV?$TNullObject@VCArmy@@@@'))


class Flow(unittest.TestCase):
    CODE = {
        # the state is loaded from its global, its country array handed to 0x2000
        0x1000: code('mov rax, qword ptr [rip + 0x100]', 'mov rdx, qword ptr [rax + 0x310]',
                     'mov rcx, qword ptr [rdx + rbx*8]', 'call 0x2000', 'ret ', start=0x1000),
        0x2000: code('mov rdi, rcx', 'call 0x3000', 'mov eax, dword ptr [rax + 0x58]',
                     'mov ecx, dword ptr [rdi + 0xc]', 'ret ', start=0x2000),
        # returns the production of its country
        0x3000: code('mov rax, qword ptr [rcx + 0xf68]', 'ret ', start=0x3000),
    }

    def test_objects_are_followed_into_calls_and_back(self):
        callers = collections.defaultdict(set, {0x2000: {0x1000}, 0x3000: {0x2000}})
        links = {('CState', 0x310): ('CCountry', 'array'), ('CCountry', 0xf68): ('CProduction', 'pointer')}
        flow = pm.pe_flow.Flow(types.SimpleNamespace(kind='pe'), self.CODE.__getitem__, callers, links,
                               {0x1104: 'CState'}, {}).run({0x1000})
        self.assertEqual(flow.taken[0x1000], {'CState': {0x310: {'q'}}})
        self.assertEqual(flow.taken[0x3000], {'CCountry': {0xf68: {'q'}}})
        self.assertEqual(flow.returns, {0x3000: ('o', 'CProduction', 0)})

    def test_the_shipped_links_are_well_formed(self):
        links = json.loads((ROOT / 'scripts' / 'data' / 'pe-links-1.20.3.0.json').read_text())
        for cls, linux, windows, target, kind in links['links']:
            self.assertIn(kind, ('pointer', 'array'))
            self.assertTrue(int(linux, 16) >= 0 and int(windows, 16) >= 0 and cls[0] == target[0] == 'C')


if __name__ == '__main__':
    unittest.main()
