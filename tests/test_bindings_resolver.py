"""Binding resolver tests on synthetic Mach-O images built in the test (no game bytes)."""
import io
import json
import os
import sys
import tempfile
import unittest
from contextlib import redirect_stdout, redirect_stderr


def _write(path, content):
    with open(path, "wb" if isinstance(content, bytes) else "w") as f:
        f.write(content)


def _dump(obj, path, **kw):
    with open(path, "w") as f:
        json.dump(obj, f, **kw)


def _load(path):
    with open(path) as f:
        return json.load(f)

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)
sys.path.insert(0, os.path.join(ROOT, "scripts", "bindings"))
sys.path.insert(0, HERE)

import anchors  # noqa: E402
import bindings_synth  # noqa: E402
import diff  # noqa: E402
import engine  # noqa: E402
import index  # noqa: E402
import macho  # noqa: E402
import resolve  # noqa: E402


def load_image():
    data, addr = bindings_synth.standard()
    img = macho.MachO(data)
    return img, index.ImageIndex(img), addr


def B(id_, kind, anchors_, pins, tools=("t",), **kw):
    d = {"id": id_, "kind": kind, "anchors": anchors_, "pins": pins, "tools": list(tools)}
    d.update(kw)
    d["depends_on"] = sorted(engine.deps_of(d))
    return d


class MachOParse(unittest.TestCase):
    def test_sections_symbols_function_starts(self):
        img, ix, addr = load_image()
        self.assertEqual(img.arch, "x86_64")
        self.assertEqual(img.base, bindings_synth.BASE)
        self.assertIn(addr["f_hello"], img.function_starts)
        self.assertEqual(ix.symbols()["__ZN4CFoo6CreateEv"], [addr["f_factory"]])
        self.assertEqual(img.cstring(addr["s_uni"]), "only this function says hello")
        self.assertTrue(img.uuid)

    def test_refuses_other_formats(self):
        with tempfile.NamedTemporaryFile(delete=False) as f:
            f.write(b"\x7fELF" + b"\0" * 60)
        try:
            with self.assertRaises(macho.FormatError):
                macho.load(f.name)
        finally:
            os.unlink(f.name)


class Anchors(unittest.TestCase):
    def setUp(self):
        self.img, self.ix, self.addr = load_image()
        self.R = anchors.Resolver(self.img, self.ix)

    def test_build_variant_requires_both_option_paths(self):
        image = bindings_synth.Image()
        trigger = image.func([("const", 1)])
        layout = image.func([bytes.fromhex(
            "80 bf 55 00 00 00 00 74 13 0f b6 87 54 00 00 00 48 8b 4d a8 3a 81 20 00 00 00 "
            "75 c8 48 81 c7 30 00 00 00 48 8b b5 f8 fe ff ff"), ("call", trigger), b"\x84\xc0"])
        fire = image.func([bytes.fromhex("48 8d bb 30 00 00 00 4c 89 f6"), ("call", trigger), b"\x84\xc0"])
        other = image.func([bytes.fromhex("48 8d bb 38 00 00 00 4c 89 f6"), ("call", trigger), b"\x84\xc0"])
        img = macho.MachO(image.build())
        r = anchors.Resolver(img, index.ImageIndex(img))
        r.values.update({"ev.layout": layout, "ev.fire": fire})
        b = B("ev.test", "function", [{"kind": "symbol", "name": "absent"}],
              [{"kind": "function_start"}], build_variants={img.uuid: {
                  "anchors": [{"kind": "option_trigger", "functions": ["ev.layout", "ev.fire"]}],
                  "contract": {"macho": "embedded_trigger"}}})
        self.assertEqual(engine.resolve_one(r, b, {})["contract"], "embedded_trigger")
        r.values["ev.fire"] = other
        self.assertEqual(engine.resolve_one(r, b, {})["verdict"], "missing")
        r.values["ev.fire"] = fire
        img.uuid = "other"
        self.assertEqual(engine.resolve_one(r, b, {})["verdict"], "missing")

    def test_rtti_primary_vtable(self):
        self.assertEqual(self.R.anchor({"kind": "rtti", "name": "4CFoo"}), [self.addr["vt_foo"]])

    def test_rtti_sub_object_vtable_needs_offset_to_top(self):
        self.assertEqual(self.R.anchor({"kind": "rtti", "name": "4CBar"}), [self.addr["vt_bar"]])
        self.assertEqual(self.R.anchor({"kind": "rtti", "name": "4CBar", "offset_to_top": -8}),
                         [self.addr["vt_bar_sub"]])
        self.assertTrue(self.R.pin({"kind": "rtti_at", "name": "4CBar", "offset_to_top": -8}, self.addr["vt_bar_sub"]))
        self.assertFalse(self.R.pin({"kind": "rtti_at", "name": "4CBar"}, self.addr["vt_bar_sub"]))

    def test_sub_object_by_base_path(self):
        self.assertEqual(self.R.base_paths("4CBar"), [(["4CFoo"], 0), (["4CBaz"], 8)])
        spec = {"kind": "rtti", "name": "4CBar", "base_path": ["4CBaz"]}
        self.assertEqual(self.R.anchor(spec), [self.addr["vt_bar_sub"]])
        self.assertTrue(self.R.pin({"kind": "rtti_at", "name": "4CBar", "base_path": ["4CBaz"]}, self.addr["vt_bar_sub"]))
        self.assertEqual(self.R.anchor({"kind": "rtti", "name": "4CBar", "base_path": ["4CNope"]}), [])

    def test_string_ref_and_relations(self):
        self.assertEqual(self.R.anchor({"kind": "string_ref", "text": "only this function says hello"}),
                         [self.addr["f_hello"]])
        self.assertEqual(sorted(self.R.anchor({"kind": "string_ref", "text": "shared text"})),
                         sorted([self.addr["f_share1"], self.addr["f_share2"]]))
        self.R.values.update({"vt": self.addr["vt_foo"], "hello": self.addr["f_hello"]})
        self.assertEqual(self.R.anchor({"kind": "slot_of", "vtable": "vt", "function": "hello"}), [0])
        self.assertEqual(self.R.anchor({"kind": "const_slot", "vtable": "vt"}), [8])
        self.assertEqual(self.R.anchor({"kind": "const_return", "vtable": "vt", "slot": 8}), [42])
        self.assertEqual(self.R.anchor({"kind": "callee", "function": "hello"}), [self.addr["f_leaf"]])
        self.assertEqual(self.R.anchor({"kind": "symbol", "name": "__ZN4CFoo6CreateEv"}), [self.addr["f_factory"]])
        self.assertEqual(self.R.anchor({"kind": "referrers", "target": "vt"}), [self.addr["f_factory"]])

    def test_typeinfo_symbol_pin_is_not_applicable_without_a_symbol(self):
        self.assertTrue(self.R.pin({"kind": "typeinfo_symbol", "name": "4CFoo"}, self.addr["vt_foo"]))
        self.assertIsNone(self.R.pin({"kind": "typeinfo_symbol", "name": "4CBar"}, self.addr["vt_bar"]))


class Verdicts(unittest.TestCase):
    def run_set(self, bindings):
        img, ix, addr = load_image()
        self.assertEqual(engine.check(bindings), [])
        res = engine.resolve_all(bindings, img, ix)
        return res, engine.tools_of(bindings, res), addr

    def test_pinned_unpinned_ambiguous_missing_and_fail_closed_tools(self):
        bs = [
            B("vt.foo", "vtable", [{"kind": "rtti", "name": "4CFoo"}], [{"kind": "rtti_at", "name": "4CFoo"}],
              tools=["good", "mixed"]),
            B("fn.hello", "function", [{"kind": "string_ref", "text": "only this function says hello"},
                                       {"kind": "slot", "vtable": "vt.foo", "slot": "slot.hello"}],
              [{"kind": "function_start"}], tools=["good"]),
            B("slot.hello", "slot", [{"kind": "slot_of", "vtable": "vt.foo", "function": "fn.hello.by_string"}],
              [{"kind": "in_vtable", "vtable": "vt.foo"}], tools=["good"]),
            B("fn.hello.by_string", "function", [{"kind": "string_ref", "text": "only this function says hello"}],
              [{"kind": "function_start"}], tools=["good"]),
            # a failed pin: the address is a vtable, but not of the claimed class
            B("vt.wrong", "vtable", [{"kind": "rtti", "name": "4CFoo"}], [{"kind": "rtti_at", "name": "4CBar"}],
              tools=["mixed"]),
            B("vt.dup", "vtable", [{"kind": "rtti", "name": "4CDup"}], [{"kind": "rtti_at", "name": "4CDup"}],
              tools=["dup"]),
            B("fn.shared", "function", [{"kind": "string_ref", "text": "shared text"}], [{"kind": "function_start"}],
              tools=["dup"]),
            B("fn.none", "function", [{"kind": "symbol", "name": "__ZN6CNoneX6CreateEv"}], [{"kind": "function_start"}],
              tools=["gone"]),
            B("fn.after_none", "function", [{"kind": "callee", "function": "fn.none"}], [{"kind": "function_start"}],
              tools=["gone"]),
            # anchors that disagree
            B("fn.conflict", "function", [{"kind": "string_ref", "text": "only this function says hello"},
                                          {"kind": "symbol", "name": "__ZN4CFoo6CreateEv"}],
              [{"kind": "function_start"}], tools=["conflict"]),
        ]
        res, tools, addr = self.run_set(bs)
        self.assertEqual(res["vt.foo"]["verdict"], "pinned")
        self.assertEqual(int(res["vt.foo"]["value"], 16), addr["vt_foo"])
        self.assertEqual(res["slot.hello"]["value"], "0x0")
        self.assertEqual(res["fn.hello"]["verdict"], "pinned")
        self.assertEqual(res["vt.wrong"]["verdict"], "unpinned")
        self.assertIn("pin failed", res["vt.wrong"]["evidence"])
        self.assertEqual(res["vt.dup"]["verdict"], "ambiguous")
        self.assertEqual(res["fn.shared"]["verdict"], "ambiguous")
        self.assertEqual(res["fn.none"]["verdict"], "missing")
        self.assertEqual(res["fn.after_none"]["verdict"], "missing")
        self.assertEqual(res["fn.conflict"]["verdict"], "ambiguous")
        self.assertIn("disagree", res["fn.conflict"]["evidence"])
        self.assertTrue(tools["good"]["supported"])
        for t in ("mixed", "dup", "gone", "conflict"):
            self.assertFalse(tools[t]["supported"], t)
        self.assertEqual(tools["mixed"]["not_pinned"], ["vt.wrong"])

    def test_dependency_on_unpinned_is_not_trusted(self):
        bs = [
            B("vt.wrong", "vtable", [{"kind": "rtti", "name": "4CFoo"}], [{"kind": "rtti_at", "name": "4CBar"}]),
            B("fn.slot0", "function", [{"kind": "slot", "vtable": "vt.wrong", "slot": "0x0"}],
              [{"kind": "function_start"}]),
        ]
        res, tools, _ = self.run_set(bs)
        self.assertEqual(res["fn.slot0"]["verdict"], "unpinned")
        self.assertIn("depends on unpinned", res["fn.slot0"]["evidence"])

    def test_pick_with_population_count_fails_closed(self):
        img, ix, addr = load_image()
        R = anchors.Resolver(img, ix)
        got = R._pick(sorted([addr["f_share1"], addr["f_share2"]]), {"pick": {"index": 1, "count": 2}})
        self.assertEqual(got, [max(addr["f_share1"], addr["f_share2"])])
        got = R._pick(sorted([addr["f_share1"], addr["f_share2"]]), {"pick": {"index": 1, "count": 3}})
        self.assertEqual(len(got), 2)  # population changed: stays ambiguous


class SchemaChecks(unittest.TestCase):
    def test_duplicates_cycles_and_missing_pins(self):
        a = B("x.a", "function", [{"kind": "callee", "function": "x.b"}], [{"kind": "function_start"}])
        b = B("x.b", "function", [{"kind": "callee", "function": "x.a"}], [])
        probs = engine.check([a, b, dict(a)])
        self.assertTrue(any("duplicate" in p for p in probs))
        self.assertTrue(any("cycle" in p for p in probs))
        self.assertTrue(any("no pin" in p for p in probs))

    def test_family_expansion(self):
        fam = {"family": "f", "templates": [
            {"id": "c.{name}.vt", "kind": "vtable", "anchors": [{"kind": "rtti", "name": "{rtti}", "offset_to_top": "{=ott}"}],
             "pins": [{"kind": "function_start"}]},
            {"when": "ctor.mode=own", "id": "c.{name}.ctor", "kind": "function",
             "anchors": [{"kind": "referrers", "target": "c.{name}.vt", "pick": {"index": "{=ctor.index}"}}],
             "pins": [], "pins_if": {"typed": [{"kind": "references_typeinfo", "name": "X"}]}}]}
        out = engine.expand_family(fam, [{"name": "A", "rtti": "1A", "ott": -8, "ctor": {"mode": "own", "index": 2},
                                          "typed": True},
                                         {"name": "B", "rtti": "1B", "ott": 0}])
        ids = [b["id"] for b in out]
        self.assertEqual(ids, ["c.A.vt", "c.A.ctor", "c.B.vt"])
        self.assertEqual(out[0]["anchors"][0]["offset_to_top"], -8)
        self.assertEqual(out[1]["anchors"][0]["pick"]["index"], 2)
        self.assertEqual(out[1]["pins"][0]["kind"], "references_typeinfo")


class EndToEnd(unittest.TestCase):
    def test_resolve_cli_and_diff_on_two_synthetic_builds(self):
        data, addr = bindings_synth.standard()
        with tempfile.TemporaryDirectory() as td:
            root = os.path.join(td, "bindings")
            os.makedirs(os.path.join(root, "ids"))
            os.makedirs(os.path.join(root, "families"))
            ids = {"schema": "hoi4-bindings-ids/1", "group": "g", "bindings": [
                {"id": "vt.foo", "kind": "vtable", "anchors": [{"kind": "rtti", "name": "4CFoo"}],
                 "pins": [{"kind": "rtti_at", "name": "4CFoo"}], "tools": ["foo"],
                 "legacy": {"layout_key": "0x1", "rows": ["row.foo"]}},
                {"id": "slot.const", "kind": "slot", "anchors": [{"kind": "const_slot", "vtable": "vt.foo"}],
                 "pins": [{"kind": "in_vtable", "vtable": "vt.foo"}], "tools": ["foo"]},
                {"id": "fn.missing", "kind": "function", "anchors": [{"kind": "string_ref", "text": "not here"}],
                 "pins": [{"kind": "function_start"}], "tools": ["bar"]}]}
            _dump(ids, os.path.join(root, "ids", "g.json"))
            binp = os.path.join(td, "game")
            _write(binp, data)
            acc = os.path.join(td, "accepted.tsv")
            _write(acc, "binding\taddress\tverdict\nrow.foo\t0x%x\tconfirmed\n" % addr["vt_foo"])
            out = os.path.join(td, "out")
            with redirect_stdout(io.StringIO()), redirect_stderr(io.StringIO()):
                rc = resolve.main(["--binary", binp, "--out", out, "--bindings", root, "--accepted", acc])
            self.assertEqual(rc, 2)  # not everything pinned
            files = sorted(os.listdir(out))
            res = _load(os.path.join(out, [f for f in files if f.endswith(".json")][0]))
            self.assertEqual(res["bindings"]["vt.foo"]["verdict"], "pinned")
            self.assertEqual(res["bindings"]["fn.missing"]["verdict"], "missing")
            self.assertTrue(res["tools"]["foo"]["supported"])
            self.assertFalse(res["tools"]["bar"]["supported"])
            self.assertEqual(res["accepted_comparison"]["agree"], 1)
            self.assertEqual(res["layout_image"], {"0x1": res["bindings"]["vt.foo"]["offset"]})
            # a second "build" whose slot moved: diff must name it as dangerous
            new = json.loads(json.dumps(res))
            new["bindings"]["slot.const"]["value"] = "0x10"
            new["bindings"]["vt.foo"]["value"] = "0x%x" % (addr["vt_foo"] + 0x40)
            a, b = os.path.join(td, "a.json"), os.path.join(td, "b.json")
            _dump(res, a)
            _dump(new, b)
            buf = io.StringIO()
            with redirect_stdout(buf):
                rc = diff.main([a, b])
            self.assertEqual(rc, 1)
            self.assertIn("slot.const", buf.getvalue())
            self.assertIn("moved 1", buf.getvalue())


class RepositoryIds(unittest.TestCase):
    """The committed id set is well formed and the committed results agree with it (no binary needed)."""

    def test_committed_ids_pass_static_checks(self):
        bs = engine.load_bindings(os.path.join(ROOT, "native", "bindings"))
        self.assertGreater(len(bs), 800)
        self.assertEqual(engine.check(bs), [])
        for b in bs:
            if b["kind"] in ("slot", "field"):
                self.assertNotIn(b["anchors"][0]["kind"], ("slot",), b["id"])

    def test_no_slot_or_field_constant_in_anchor_slots(self):
        """vtable slots read through an anchor are always resolved slot ids, never numbers."""
        bs = engine.load_bindings(os.path.join(ROOT, "native", "bindings"))
        for b in bs:
            for a in b["anchors"]:
                if a["kind"] in ("slot", "const_return") and "slot" in a:
                    self.assertIsInstance(a["slot"], str, b["id"])
                    self.assertTrue(a["slot"].startswith("slot."), b["id"])

    def test_schema_lists_every_kind_and_each_is_implemented(self):
        schema = _load(os.path.join(ROOT, "native", "bindings", "schema.json"))
        akinds = set(schema["definitions"]["anchor"]["properties"]["kind"]["enum"])
        pkinds = set(schema["definitions"]["pin"]["properties"]["kind"]["enum"])
        for k in akinds:
            self.assertTrue(hasattr(anchors.Resolver, "a_" + k), k)
        for k in pkinds:
            self.assertTrue(hasattr(anchors.Resolver, "p_" + k), k)
        for b in engine.load_bindings(os.path.join(ROOT, "native", "bindings")):
            for a in b["anchors"]:
                self.assertIn(a["kind"], akinds, b["id"])
            for p in b["pins"]:
                self.assertIn(p["kind"], pkinds, b["id"])

    def test_committed_results_cover_every_id(self):
        bs = {b["id"] for b in engine.load_bindings(os.path.join(ROOT, "native", "bindings"))}
        d = os.path.join(ROOT, "native", "bindings", "builds")
        for fn in os.listdir(d):
            if fn.startswith("bindings-") and fn.endswith(".json"):
                res = _load(os.path.join(d, fn))
                self.assertEqual(set(res["bindings"]), bs, fn)
                for t, v in res["tools"].items():
                    bad = [i for i in v["not_pinned"]]
                    self.assertEqual(v["supported"], not bad)


if __name__ == "__main__":
    unittest.main()
