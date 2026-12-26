import json
import pathlib
import sys
import tempfile
import unittest

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[1] / 'scripts'))
import macos_build_variant as V  # noqa: E402

OLD, NEW = 'DFA875A5-25BA-35E0-9736-627F8A5C4396', 'ED135FE5-CDA8-38E8-8835-3F7381B79974'
OLD_SHA, NEW_SHA = 'a' * 64, 'b' * 64


def mapping(**variant):
    v = dict(image_range=['0x8dd0', '0x39d4db0'], not_image={'0x10000': 'pointer floor'},
             shared_key_files=['native/src/shared.rs'])
    v.update(variant)
    return dict(system='macos', **{'from': dict(build_id=OLD, sha256=OLD_SHA)},
                to=dict(build_id=NEW, sha256=NEW_SHA, game_version='1.20.0.0'),
                image={'0x35089d8': dict(new='0x350ce78', confidence='high', how='vtable'),
                       '0x372afc0': dict(new='0x3730150', confidence='medium', how='global'),
                       '0x2460fb0': dict(new='0x2464000', confidence='low', how='guess')},
                fields_default='table', variant=v)


TABLE = dict(build_id=NEW, image={}, fields={'C': {'0x10': '0x18', '0x20': '0x28', '0x40': '0x40'}},
             confidence=dict(fields={'C': {'0x10': 'high', '0x20': 'medium', '0x40': 'filled'}}))


CRATE = {
    'src/builds.rs': f'pub const READER_BUILD: &str = "{OLD}";\npub const DISABLED: &[(&str, &str)] = &[];\n',
    'src/launch/macos/kit.rs': (
        'const IDLER: Class = Class::new("CInGameIdler", 0x35089d8);\n'
        'fn f(base: u64) -> bool { base + 0x372afc0 > 0x10000 } // 0x35089d8 in a comment stays\n'
        '#[cfg(test)]\nmod tests { const T: u64 = 0x35089d8; }\n'),
    'src/game.rs': (
        'pub(crate) const LINUX: Layout = Layout { gs: 0x35089d8 };\n'
        f'pub(crate) const MACOS: Layout = Layout {{ gs: 0x372afc0, build_id: "{OLD}" }};\n'),
    'src/shared.rs': 'const LINE: u64 = 0x35089d8;\n',
    'src/platform/macos.rs': f'pub const BUILD_UUID: &str = "{OLD}";\npub const SHA256: &str = "{OLD_SHA}";\n',
    'tests/fixture.rs': 'const X: u64 = 0x35089d8;\n',
    'src/xlayout.rs': f'const T: &str = include_str!("../layouts/macos-{NEW}.json");\n',
    f'layouts/macos-{NEW}.json': json.dumps(TABLE),
}


class VariantTest(unittest.TestCase):
    def crate(self, extra=None):
        d = tempfile.TemporaryDirectory()
        self.addCleanup(d.cleanup)
        root = pathlib.Path(d.name) / 'native'
        for rel, text in {**CRATE, **(extra or {})}.items():
            p = root / rel
            p.parent.mkdir(parents=True, exist_ok=True)
            p.write_bytes(text.encode('utf-8'))     # the same line endings on every system
        return root, pathlib.Path(d.name)

    def generate(self, m, extra=None):
        root, tmp = self.crate(extra)
        mp = tmp / 'map.json'
        mp.write_text(json.dumps(m), encoding='utf-8')
        rc = V.main([str(mp), '--src', str(root), '--out', str(tmp / 'out'), '--report', str(tmp / 'r.json'), '--no-bindings-check'])
        return rc, tmp / 'out' / 'native', json.loads((tmp / 'r.json').read_text(encoding='utf-8'))

    def test_the_key_build_constant_is_never_rewritten(self):
        # the 1.20.2 runtime had xlayout::MACOS_KEY_BUILD rewritten to its own id, so every field
        # read at its 1.19.4.1 offset, no field was noted and no read was recorded
        xl = (f'const T: &str = include_str!("../layouts/macos-{NEW}.json");\n'
              f'pub(crate) const MACOS_KEY_BUILD: &str = "{OLD}";\n'
              f'pub(crate) const MACOS_OTHER: &str = "{OLD}";\n')
        rc, out, _ = self.generate(mapping(), {'src/xlayout.rs': xl})
        self.assertEqual(rc, 0)
        text = (out / 'src/xlayout.rs').read_text(encoding='utf-8')
        self.assertIn(f'MACOS_KEY_BUILD: &str = "{OLD}"', text)
        self.assertIn(f'MACOS_OTHER: &str = "{NEW}"', text)       # any other macOS id line still follows the build

    def test_rewrites_macos_literals_and_identity_only(self):
        rc, out, report = self.generate(mapping())
        self.assertEqual(rc, 0)
        kit = (out / 'src/launch/macos/kit.rs').read_text(encoding='utf-8')
        self.assertIn('Class::new("CInGameIdler", 0x350ce78)', kit)
        self.assertIn('base + 0x3730150 > 0x10000', kit)            # not_image keeps the pointer floor
        self.assertIn('// 0x35089d8 in a comment stays', kit)
        self.assertIn('const T: u64 = 0x35089d8', kit)               # test code is not rewritten
        game = (out / 'src/game.rs').read_text(encoding='utf-8')
        self.assertIn('LINUX: Layout = Layout { gs: 0x35089d8 }', game)  # Linux layout untouched
        self.assertIn(f'gs: 0x3730150, build_id: "{NEW}"', game)
        self.assertIn('LINE: u64 = 0x350ce78', (out / 'src/shared.rs').read_text(encoding='utf-8'))
        mac = (out / 'src/platform/macos.rs').read_text(encoding='utf-8')
        self.assertIn(NEW, mac)
        self.assertIn(NEW_SHA, mac)
        self.assertIn(f'READER_BUILD: &str = "{NEW}"', (out / 'src/builds.rs').read_text(encoding='utf-8'))
        self.assertIn('0x35089d8', (out / 'tests/fixture.rs').read_text(encoding='utf-8'))
        self.assertEqual(report['summary']['sites']['image:high'], 2)
        self.assertEqual(report['summary']['sites']['image:medium'], 2)
        self.assertEqual(report['problems'], [])

    def test_unresolved_or_low_literal_is_an_error(self):
        extra = {'src/gui/macos.rs': 'fn g(base: u64) -> u64 { base + 0x2460fb0 + 0x37ed910 }\n'}
        rc, out, report = self.generate(mapping(), extra)
        self.assertEqual(rc, 1)
        self.assertFalse(out.exists())
        self.assertEqual({p['old'] for p in report['problems']}, {'0x2460fb0', '0x37ed910'})
        self.assertEqual({p['confidence'] for p in report['problems']}, {'low', 'unresolved'})

    def test_disabled_module_gets_poison_addresses_and_its_reason(self):
        extra = {'src/gui/macos.rs': 'fn g(base: u64) -> u64 { base + 0x2460fb0 }\n'}
        rc, out, report = self.generate(mapping(disabled={'native/src/gui/macos.rs': 'Cocoa callbacks unresolved'}), extra)
        self.assertEqual(rc, 0)
        self.assertIn(hex(V.POISON + 0x2460fb0), (out / 'src/gui/macos.rs').read_text(encoding='utf-8'))
        builds = (out / 'src/builds.rs').read_text(encoding='utf-8')
        self.assertIn('("native/src/gui/macos.rs", "Cocoa callbacks unresolved")', builds)
        self.assertEqual(report['summary']['sites']['disabled'], 1)


    def test_single_test_item_does_not_end_the_scan(self):
        extra = {'src/launch/macos/late.rs': (
            '#[cfg(test)]\nuse std::fmt;\n'
            'const A: u64 = 0x35089d8;\n'
            '#[cfg(test)]\nfn helper() -> u64 {\n    0x35089d8\n}\n'
            'const B: u64 = 0x372afc0;\n')}
        rc, out, report = self.generate(mapping(), extra)
        self.assertEqual(rc, 0)
        late = (out / 'src/launch/macos/late.rs').read_text(encoding='utf-8')
        self.assertIn('const A: u64 = 0x350ce78', late)
        self.assertIn('    0x35089d8\n', late)                      # the test function stays
        self.assertIn('const B: u64 = 0x3730150', late)

    def test_map_key_outside_a_macos_context_is_rewritten(self):
        extra = {'src/tree.rs': (
            'fn linux() { const BUTTON: Class = Class::new("CButtonStandard", 0x35089d8); }\n'
            'fn f(base: u64) -> u64 { base + 0x1234567 }\n'),
            'src/elf.rs': 'const LINUX_TABLE: [u64; 1] = [0x35089d8];\n',
            'src/skip.rs': 'const K: u64 = 0x35089d8;\n'}
        rc, out, report = self.generate(mapping(not_macos={'native/src/skip.rs': 'Linux literal'}), extra)
        self.assertEqual(rc, 0)
        tree = (out / 'src/tree.rs').read_text(encoding='utf-8')
        self.assertIn('Class::new("CButtonStandard", 0x350ce78)', tree)
        self.assertIn('base + 0x1234567', tree)                      # not a key: left alone
        self.assertIn('[0x35089d8]', (out / 'src/elf.rs').read_text(encoding='utf-8'))
        self.assertIn('0x35089d8', (out / 'src/skip.rs').read_text(encoding='utf-8'))
        self.assertTrue(any(s.get('context') == 'key' for s in report['sites']))

    def test_files_of_a_test_module_are_skipped(self):
        extra = {'src/own.rs': '#[cfg(test)]\npub(crate) mod fixture;\n',
                 'src/own/fixture.rs': 'const F: u64 = 0x35089d8;\n'}
        rc, out, _ = self.generate(mapping(), extra)
        self.assertEqual(rc, 0)
        self.assertIn('0x35089d8', (out / 'src/own/fixture.rs').read_text(encoding='utf-8'))

    def test_verify_finds_a_leftover_old_address(self):
        rc, out, _ = self.generate(mapping())
        self.assertEqual(rc, 0)
        m = mapping()
        self.assertEqual(V.verify(out, m), [])
        (out / 'src/launch/macos/hand.rs').write_text('const H: u64 = 0x35089d8;\n', encoding='utf-8')
        left = V.verify(out, m)
        self.assertEqual([x['old'] for x in left], ['0x35089d8'])
        mp = out.parent / 'm.json'
        mp.write_text(json.dumps(m), encoding='utf-8')
        self.assertEqual(V.main([str(mp), '--verify', str(out.parent)]), 1)


class FieldCheckTest(VariantTest):
    KEYS = dict(classes={'C': dict(offsets=['0x10', '0x30', '0x40', '0x8'], declared=['launch/macos/x.rs:3'])})

    def test_fixed_fields_require_a_match_in_both_tables(self):
        src = ('pub(crate) const MACOS: Layout = Layout {\n'
               '    date: 0x10,\n'
               '    other: 0x10,\n'
               '};\n')
        m = mapping(layout_fields={'game.rs': {'date': 'C'}})
        row = dict(new='0x18', confidence='high')
        m['fields'] = {'C': {'0x10': row}}
        root, _ = self.crate({'src/game.rs': src})
        edits, sites, problems = V.plan(root, m)
        self.assertEqual(problems, [])
        self.assertEqual(edits[root / 'src/game.rs'], {1: '    date: 0x18,'})
        self.assertEqual(V.field_check(m, root, sites, self.KEYS)[0], [])
        row['confidence'] = 'filled'
        self.assertTrue(V.plan(root, m)[2])
        row.update(new='0x20', confidence='high')
        self.assertTrue(V.field_check(m, root, V.plan(root, m)[1], self.KEYS)[0])
        m['variant']['layout_fields']['game.rs']['missing'] = 'C'
        self.assertTrue(V.plan(root, m)[2])

    def test_strict_table_refuses_inferred_and_missing_fields(self):
        root, _ = self.crate({f'layouts/macos-{NEW}.json': json.dumps(dict(TABLE, verified_fields_only=True))})
        problems, report = V.field_check(mapping(), root, keys=self.KEYS)
        self.assertFalse(problems)
        self.assertEqual((report['verified'], report['unverified'], report['refused']), (1, 0, 3))
        self.assertIn('C+0x40', report['refused_keys'])

    def test_carry_follows_the_runtime_rules(self):
        f, c = TABLE['fields'], TABLE['confidence']['fields']
        self.assertEqual(V.carry(f, c, 'C', '0x10'), ('verified', '0x18'))
        self.assertEqual(V.carry(f, c, 'C', '0x40'), ('unverified', '0x40'))
        self.assertEqual(V.carry(f, c, 'C', '0x14'), ('unverified', '0x1c'))
        self.assertEqual(V.carry(f, c, 'C', '0x30'), ('refused', None))
        self.assertEqual(V.carry(f, c, 'D', '0x30'), ('unverified', '0x30'))
        self.assertEqual(V.carry({'E': {'0x8': '0x8'}}, {}, 'E', '0x30'), ('class_unmoved', '0x30'))
        # a filled entry of a class none of whose fields moved reads as the class does (JV1d)
        self.assertEqual(V.carry({'E': {'0x8': '0x8'}}, {'E': {'0x8': 'filled'}}, 'E', '0x8'), ('class_unmoved', '0x8'))

    def test_unverified_or_refused_fields_are_never_clean(self):
        root, _ = self.crate()
        problems, s = V.field_check(mapping(), root, keys=self.KEYS)
        self.assertEqual(problems, [])
        # 0x10 matched; 0x40 a filled entry; 0x30 and 0x8 lie where the class moved with no bracket
        self.assertEqual((s['verified'], s['unverified'], s['refused']), (1, 1, 2))
        self.assertEqual(s['refused_keys'], ['C+0x30', 'C+0x8'])
        self.assertFalse(s['clean'])
        problems, s = V.field_check(mapping(), root, keys=dict(classes={'C': dict(offsets=['0x10'])}))
        self.assertTrue(s['clean'])

    def test_a_map_field_the_build_table_contradicts_stops_the_build(self):
        m = mapping()
        m['fields'] = {'C': {'0x10': dict(new='0x10', confidence='unchanged')}}
        root, _ = self.crate()
        problems, _ = V.field_check(m, root, keys=self.KEYS)
        self.assertEqual(len(problems), 1)
        self.assertIn('C+0x10', problems[0])
        m = mapping()
        m['fields_default'] = 'identity'
        self.assertTrue(V.field_check(m, root, keys=self.KEYS)[0])

    def test_a_build_without_its_table_or_not_read_by_the_runtime_stops_the_build(self):
        root, _ = self.crate({'src/xlayout.rs': '// nothing\n'})
        problems, _ = V.field_check(mapping(), root, keys=self.KEYS)
        self.assertTrue(any('does not read' in p for p in problems))
        (root / 'layouts' / f'macos-{NEW}.json').unlink()
        self.assertTrue(V.field_check(mapping(), root, keys=self.KEYS)[0])

    def test_a_raw_offset_on_a_class_the_build_moved_stops_the_build_by_file_and_line(self):
        f, c = TABLE['fields'], TABLE['confidence']['fields']
        root, _ = self.crate({
            'src/launch/macos/x.rs': (
                'const THING: Class = Class::new("C", 0);\nconst AT: u64 = 0x10;\n'
                'fn f(r: &R, thing: u64) {\n    r.u64(thing + 0x10);\n    r.u64(thing + AT);\n'
                '    r.u64(thing + fld(abi, &THING, 0x10)?);\n    r.u64(thing + 0x40);\n}\n'),
            'src/game.rs': ('pub(crate) const MACOS: Layout = Layout {\n    paused: 0x20,\n};\n'
                            'fn g(r: &R, idler: u64, l: &Layout) { r.byte(idler + l.paused); }\n'),
            'src/gui/linux.rs': 'fn h(thing: u64) { r.u64(thing + 0x10); }\n',
        })
        out = V.raw_reads(root, dict(f, CInGameIdler={'0x20': '0x38'}), dict(c, CInGameIdler={'0x20': 'high'}))
        self.assertEqual([x.split(': raw')[0] for x in out],
                         ['native/src/game.rs:4', 'native/src/launch/macos/x.rs:4', 'native/src/launch/macos/x.rs:5'])
        self.assertIn('C+0x10, which this build reads at 0x18 (verified)', out[1])
        self.assertIn('CInGameIdler+0x20', out[0])
        problems, _ = V.field_check(mapping(), root, keys=self.KEYS)
        self.assertEqual(len([p for p in problems if 'raw read' in p]), 2)

    def test_every_raw_offset_on_a_macos_line_is_reviewed_whatever_its_variable_is_called(self):
        f, c = TABLE['fields'], TABLE['confidence']['fields']
        root, _ = self.crate({
            'src/gui/macos.rs': (
                'fn f(r: &Reader<\'_>, base: u64, gfx: u64) -> Result<()> {\n'
                '    let a = r.read(gfx + 0x170, 16)?;\n'          # an unrelated name: named
                '    let b = helper(r, gfx + 0x2c5b0)?;\n'          # a free function given the reader: named
                '    let c = r.u64(base + 0x35089d8)?;\n'           # an image address: not a field
                '    let d = r.u64(gfx + crate::xlayout::mac_field(&G, 0x98)?)?;\n'   # through the table
                '    let e = r.u64(thing + 0x10)?;\n'
                '    Ok(())\n}\n'),
            'src/gui/linux.rs': 'fn h(r: &Reader<\'_>, x: u64) { r.u64(x + 0x10); }\n',
        })
        m = mapping()
        found = V.raw_offset_reads(root, m)
        self.assertEqual([(x['line'], x['base'], x['offset']) for x in found],
                         [(2, 'gfx', '0x170'), (3, 'gfx', '0x2c5b0'), (6, 'thing', '0x10')])
        problems = V.unreviewed_raw_reads(root, m, f, c)
        self.assertEqual(len(problems), 3)
        self.assertIn('native/src/gui/macos.rs:2: unreviewed raw offset gfx + 0x170', problems[0])
        allow = [dict(file='native/src/gui/macos.rs', base='gfx', offset='0x170', reason='r'),
                 dict(file='native/src/gui/macos.rs', base='gfx', offset='0x2c5b0', reason='r'),
                 dict(file='native/src/gui/macos.rs', base='thing', offset='0x10', reason='r', **{'class': 'C'}),
                 dict(file='native/src/gui/macos.rs', base='gone', offset='0x8', reason='r')]
        (root / 'layouts' / V.RAW_ALLOW).write_text(json.dumps(dict(reads=allow)), encoding='utf-8')
        problems = V.unreviewed_raw_reads(root, m, f, c)
        # C+0x10 moves to 0x18 on this build: a listed read of a moved class fails; so does an entry no longer read
        self.assertEqual(len(problems), 2, problems)
        self.assertIn('thing + 0x10 = C+0x10, which this build reads at 0x18', problems[0])
        self.assertIn('gone + 0x8, which the sources no longer read', problems[1])
        problems, _ = V.field_check(mapping(), root, keys=self.KEYS)
        self.assertEqual(len([p for p in problems if 'raw offset' in p or 'no longer read' in p]), 2)

    def test_check_refuses_a_not_clean_build_unless_accepted(self):
        root, tmp = self.crate({'src/launch/macos/x.rs': (
            'const C: Class = Class::new("C", 0);\nfn f(abi: StringAbi) { fld(abi, &C, 0x30); }\n')})
        mp = tmp / 'map.json'
        mp.write_text(json.dumps(mapping()), encoding='utf-8')
        base = [str(mp), '--src', str(root), '--check', '--no-bindings-check']
        _, s = V.field_check(mapping(), root)
        if s['refused'] or s['unverified']:
            self.assertEqual(V.main(base), 1)
            self.assertEqual(V.main(base + ['--accept-unverified-fields']), 0)


class CommittedMapTest(unittest.TestCase):
    def test_the_1_20_2_and_beta_maps_agree_with_their_build_tables_and_are_not_clean(self):
        root = pathlib.Path(__file__).resolve().parents[1]
        for short in ('AA9181B3', 'A7252CC4'):
            m = V.load_map(root / f'native/layouts/migrations/macos-DFA875A5-to-{short}.json')
            problems, s = V.field_check(m, root / 'native')
            self.assertEqual(problems, [], short)
            self.assertFalse(s['clean'], short)
            # JV1b: the wing name moved by 8 on 1.20.2 and the beta; the map says so
            self.assertEqual(m['fields']['CAirWing']['0x938']['new'], '0x940', short)
            self.assertEqual(s['estimated_image'], [], short)

    def test_every_macos_literal_of_the_sources_maps_to_1_20(self):
        root = pathlib.Path(__file__).resolve().parents[1]
        m = json.loads((root / 'native/layouts/migrations/macos-DFA875A5-to-ED135FE5.json').read_text(encoding='utf-8'))
        _, sites, problems = V.plan(root / 'native', m)
        self.assertEqual(problems, [], 'a macOS game address in native/src has no 1.20 entry in '
                         'native/layouts/migrations/macos-DFA875A5-to-ED135FE5.json: find it with scripts/macos_resolve.py '
                         'and add it (docs/GAME_VERSIONS.md, "Adding a macOS game address")')
        self.assertEqual(m['to']['build_id'], 'ED135FE5-CDA8-38E8-8835-3F7381B79974')
        self.assertGreater(sum(s['kind'] == 'image' for s in sites), 600)
        self.assertEqual(sum(s['kind'] == 'identity' for s in sites) >= 3, True)

    def test_every_committed_macos_map_covers_the_sources_and_names_a_supported_build(self):
        root = pathlib.Path(__file__).resolve().parents[1]
        builds = (root / 'native/src/builds.rs').read_text(encoding='utf-8')
        maps = sorted((root / 'native/layouts/migrations').glob('macos-DFA875A5-to-*.json'))
        self.assertGreaterEqual(len(maps), 2)
        for path in maps:
            m = V.load_map(path)
            _, sites, problems = V.plan(root / 'native', m)
            self.assertEqual(problems, [], path.name)
            self.assertIn(f'build_id: "{m["to"]["build_id"]}"', builds, path.name)
            self.assertIn(f'sha256: "{m["to"]["sha256"]}"', builds, path.name)
        same = V.load_map(root / 'native/layouts/migrations/macos-DFA875A5-to-B8BF4554.json')
        base = V.load_map(root / 'native/layouts/migrations/macos-DFA875A5-to-ED135FE5.json')
        self.assertEqual(same['image'], base['image'])
        self.assertEqual(same['to']['game_version'], '1.20.1.0')

    def test_the_focus_and_widget_addresses_e69_patched_by_hand_are_generated(self):
        root = pathlib.Path(__file__).resolve().parents[1]
        m = json.loads((root / 'native/layouts/migrations/macos-DFA875A5-to-ED135FE5.json').read_text(encoding='utf-8'))
        _, sites, _ = V.plan(root / 'native', m)
        by_file = {}
        for s in sites:
            if s['kind'] == 'image':
                by_file.setdefault(s['site'].rsplit(':', 1)[0], set()).add((s['old'], s['new']))
        for f, old, new in [('own_focus.rs', '0x3589270', '0x358e128'),
                            ('construction/mac_find.rs', '0x3665308', '0x366a438'),
                            ('construction/mac_find.rs', '0x3580798', '0x3585618'),
                            ('launch/macos/panelkit.rs', '0x36cca80', '0x36d1be0'),
                            ('construction/mac_ui/selection_state.rs', '0x36a5810', '0x36aa940'),
                            ('launch/macos/focus/binding.rs', '0x36b9738', '0x36be898'),
                            ('gui_tree.rs', '0x36ba978', '0x36bfad8')]:
            self.assertIn((old, new), by_file.get('native/src/' + f, set()), f)


ROOT = pathlib.Path(__file__).resolve().parents[1]


class BindingsCrossCheck(unittest.TestCase):
    """Round 28: the variant build stops when the map disagrees with the resolved binding ids (committed results)."""

    def committed(self):
        return V.load_map(ROOT / 'native/layouts/migrations/macos-DFA875A5-to-B8BF4554.json')

    def test_the_committed_map_agrees_with_the_ids(self):
        ok, msgs = V.bindings_cross_check(self.committed(), ROOT / 'native')
        self.assertTrue(ok, msgs)
        self.assertIn('0 disagree', msgs[0])

    def test_a_value_that_disagrees_stops_the_build(self):
        m = self.committed()
        res = json.loads((ROOT / 'native/bindings/builds/bindings-B8BF4554-DC8D-3381-B277-9F4E6230CBA5.json').read_text())
        k = next(r['layout_key'] for r in res['bindings'].values()
                 if r.get('layout_key') and r['verdict'] == 'pinned' and r['layout_key'] in m['image'])
        m['image'][k]['new'] = hex(int(m['image'][k]['new'], 16) + 8)
        ok, msgs = V.bindings_cross_check(m, ROOT / 'native')
        self.assertFalse(ok)
        self.assertTrue(any('DISAGREE ' + k in x for x in msgs), msgs)

    def test_a_build_without_resolved_ids_stops_the_build(self):
        m = self.committed()
        m['to'] = dict(m['to'], build_id='B8BF4554-DC8D-3381-B277-9F4E6230CBA6')
        ok, msgs = V.bindings_cross_check(m, ROOT / 'native')
        self.assertFalse(ok)
        self.assertIn('no resolved ids', msgs[0])

    def test_another_executable_stops_the_build(self):
        m = self.committed()
        m['to'] = dict(m['to'], sha256='c' * 64)
        ok, msgs = V.bindings_cross_check(m, ROOT / 'native')
        self.assertFalse(ok)



class ReaderBuildTest(unittest.TestCase):
    """F-JV1 (10 Dec): a runtime built for the 1.20.2 map read 1.20.1 (parallel builds shared one target dir); the
    build refuses a binary whose reader build is not the map's target."""

    MAP = {'to': {'build_id': 'AA9181B3-50A3-3503-86DE-218522A08B7A', 'game_version': '1.20.2.0'}}

    def report(self, reader):
        return {'reader_build': reader, 'builds': [{'build_id': 'B8BF4554-DC8D-3381-B277-9F4E6230CBA5'},
                                                   {'build_id': 'AA9181B3-50A3-3503-86DE-218522A08B7A'}]}

    def test_the_maps_target_passes(self):
        ok, msg = V.reader_build_check(self.report('AA9181B3-50A3-3503-86DE-218522A08B7A'), self.MAP)
        self.assertTrue(ok, msg)

    def test_another_build_or_none_fails(self):
        for reader in ('B8BF4554-DC8D-3381-B277-9F4E6230CBA5', None):
            ok, msg = V.reader_build_check(self.report(reader), self.MAP)
            self.assertFalse(ok)
            self.assertIn('READER BUILD MISMATCH', msg)

    def test_a_binary_that_cannot_answer_fails(self):
        ok, msg = V.verify_binary('/nonexistent/hoi4-live-native', self.MAP)
        self.assertFalse(ok)
        self.assertIn('UNREAD', msg)


if __name__ == '__main__':
    unittest.main()
