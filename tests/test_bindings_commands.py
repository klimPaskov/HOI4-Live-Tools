"""Recompiled command paths must identify a use and advertise the right ABI."""
import os
import struct
import sys
import unittest
from types import SimpleNamespace

sys.path.insert(0, os.path.join(os.path.dirname(os.path.dirname(os.path.abspath(__file__))), "scripts", "bindings"))
import command_paths as paths
import engine


class CommandPaths(unittest.TestCase):
    def test_registration_requires_same_guard_and_registry_store(self):
        f, slot, create, registry = 100, 400, 800, 900
        raw = bytearray.fromhex("554889e5488b05 00000000 80380074025dc3488d0d 00000000 48890d 00000000 c600015dc3")
        for end, address in [(11, slot), (25, create), (32, registry)]:
            struct.pack_into("<i", raw, end - 4, address - f - end)
        symbols = {"__ZGVN14CCommandHelperI3FooE15_InternalDetailE": [200]}
        ix = SimpleNamespace(symbols=lambda: symbols, pointers_to=lambda _: [slot],
                             functions_referencing=lambda _: [f], function_bytes=lambda _: raw)
        resolver = SimpleNamespace(ix=ix, img=SimpleNamespace(is_data=lambda x: x == registry))
        self.assertEqual(paths.factories(resolver, "3Foo"), [create])
        self.assertEqual(paths.factories(resolver, "3Bar"), [])
        raw[7] += 1
        self.assertEqual(paths.factories(resolver, "3Foo"), [])

    def test_owner_requires_stack_argument_and_correct_branch(self):
        body = bytes.fromhex("4885c0740f 488b4020 488b80a8020000 448b6008 448965d8 488d75d8 4c89f7 4889da")
        self.assertEqual(paths._owner(body), ([32, 680, 8], []))
        self.assertIsNone(paths._owner(body.replace(b"\x75\xd8", b"\x75\xd0")))
        self.assertIsNone(paths._owner(body.replace(b"\x74\x0f", b"\x74\x0e")))

    def test_wing_fallback_and_contract(self):
        body = bytes.fromhex("4885c0741b 448ba064090000 4585e47f0f 488b4020 488b4040 448ba090000000 448965d8 488d75d8 4c89f7 4889da")
        self.assertEqual(paths._owner(body), ([2404], [32, 64, 144]))
        self.assertIsNone(paths._owner(body.replace(b"\x7f\x0f", b"\x7f\x10")))
        for kind, old in [("owner", "owner_of_object"), ("resolver", "object_or_null")]:
            self.assertTrue(engine.require_contract({"contract": "inline_auth_" + kind}, {old}))

    def test_wrong_constructor_overload_does_not_match(self):
        data = bytes.fromhex("554889e5 4989cc4989d64989f74889fb") + paths._HEADER + bytes.fromhex("488d05 01000000 488907")
        r = SimpleNamespace(ix=SimpleNamespace(function_bytes=lambda _: data))
        self.assertTrue(paths._command(r, 100, 100 + len(data) - 2, "units.new_army"))
        self.assertFalse(paths._command(r, 100, 100 + len(data) - 2, "units.army_group_new"))
        self.assertFalse(paths._command(r, 100, 100 + len(data), "units.new_army"))
