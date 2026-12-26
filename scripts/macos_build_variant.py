#!/usr/bin/env python3
"""Generate the native runtime's source for another macOS game build from a migration map (no game needed).

usage: macos_build_variant.py MAP.json --out DIR [--src native] [--report FILE] [--check]

The runtime's sources keep the macOS 1.19.4.1 (Mach-O DFA875A5) image addresses as their keys. For another
macOS build this writes DIR/native: a copy of the crate whose macOS image literals are the new build's, taken
from MAP's "image" table (old -> {new, confidence, how}), and whose build identity (Mach-O UUID, SHA-256) is
the new build's. Build it like the normal crate (cargo build --release in DIR/native). Struct field offsets are
not rewritten: the runtime reads them through the build's own layout table (native/layouts/macos-<build>.json,
scripts/game_migrate.py migrate against that build's binary; native/src/xlayout.rs macos_field).

Field check (JV1b, 11 Dec 2026; with --check and before any generation): the target build's layout table must ship,
name the build and be read by xlayout.rs; the map's own "fields" must agree with it (a map that calls a moved field
"unchanged" stops the build, as the 1.20.2 map did); and every field key the sources read is classed as the runtime
classes it: verified (a function matched on the build's binary), class_unmoved (a class whose mapped fields all kept their
offsets), unverified (filled entry, a class with no mapped field, or bracketed by two mapped neighbours with one
delta) or refused (a class that moved, no evidence for
the offset). Image values the map only estimated (neighbour delta) that production code uses count as unverified.
The summary is "clean" only with no problem and nothing unverified or refused; --check exits 1 otherwise, unless
--accept-unverified-fields (the runtime then refuses an empty list read through such a field as unsupported_field).

Which literals: production code only (not native/tests, not after a top-level #[cfg(test)]), in a macOS
context (a macOS path such as launch/macos or gui/macos, or the nearest enclosing const/static named like
MACOS/Mac) or in one of MAP["variant"]["shared_key_files"] (canonical keys that pass through xlayout::img,
which is the identity on macOS); values inside MAP["variant"]["image_range"] that are not listed in
MAP["variant"]["not_image"] (pointer floors, CPU type, masks, field offsets that fall in the range).

Every such literal must map with confidence high or medium. A literal the map leaves unresolved or low is an
error, unless its file is listed in MAP["variant"]["disabled"] {file: reason}: then the literal becomes an
address in the poison range (crate::memory::DISABLED_BASE + old value), which the Reader refuses with
layout_disabled, and the reason is written into builds::DISABLED, so that module stops with a clear message
instead of reading garbage. --check generates nothing and exits 1 when the map does not cover the sources.

Outside a macOS context, a literal that IS a key of MAP's image table (an exact 1.19.4.1 macOS address whose
new value differs) is rewritten too (a canonical key passed through xlayout::img, a match arm comparing a
rewritten layout value), unless it stands in an item named for another platform (LINUX, ELF, WINDOWS, ...)
or its site is listed in MAP["variant"]["not_macos"] {"file" or "file:line": reason}. Test code is skipped
per item: a #[cfg(test)] attribute covers the item that follows it (a use line, a function, a test module),
not the rest of the file.

--verify DIR checks a generated tree (DIR/native) and exits 1 when any production literal there is still an
old key of the map (a 1.19.4.1 address left behind, e.g. by a hand edit or a context the plan missed).
Build scripts run it before cargo so a variant with a leftover address never compiles.

Required cross-check with the binding ids (round 28, before any generation and with --check): the build's resolved
result native/bindings/builds/bindings-<build id>.json must exist and name the map's executable (SHA-256), or with
--binary EXE it is resolved afresh (scripts/bindings/resolve.py, about 3 s); scripts/bindings/to_migration_map.py then
compares every image key the binding ids cover with the map, and any disagreement stops the build (exit 1). The
in-process module's table (inproc/core/bindings_gen.c, scripts/bindings/gen_inproc.py --check) must be current too.
--no-bindings-check skips this only for a map whose build has no Mach-O result by design (tests).
"""
import argparse, json, pathlib, re, shutil, subprocess, sys, tempfile, time

MAC_PATH = re.compile(r'(launch/macos|/mac_|gui/macos|platform/macos|mac_ui|mac_find|mac_panel|mac_map_point|mac_projection)')
ITEM = re.compile(r'^\s*(pub(\([a-z]+\))?\s+)?(const|static)\s+([A-Za-z0-9_]+)')
LIT = re.compile(r'(?<![0-9A-Za-z_])0x([0-9a-fA-F_]{3,12})(?![0-9A-Za-z_])')
POISON = 0x00de_ad00_0000_0000   # memory::DISABLED_BASE
OK_CONFIDENCE = ('high', 'medium')


OTHER = re.compile(r'LINUX|Linux|ELF|Elf|WINDOWS|Windows|WIN_|_WIN|PE_')


_ITEMS = [None, None]   # [lines (a strong reference, so its id is never reused), names per line]


def item_name(lines, i):
    """The name of the nearest const/static item at or above line i, at most 399 lines up ('' if none).
    One forward pass per file, kept for the file being scanned (the scan of a line used to walk back up to 400 lines,
    about 230 million regex matches per run)."""
    if _ITEMS[0] is not lines:
        names, last, name = [], -1000, ''
        for j, text in enumerate(lines):
            m = ITEM.match(text)
            if m:
                last, name = j, m.group(4)
            names.append(name if j - last < 400 else '')
        _ITEMS[0], _ITEMS[1] = lines, names
    return _ITEMS[1][i]


def mac_block(lines, i):
    return bool(re.search(r'MAC|Mac', item_name(lines, i)))


def other_platform_block(lines, i):
    name = item_name(lines, i)
    return bool(name) and not re.search(r'MAC|Mac', name) and bool(OTHER.search(name))


def code_only(line):
    """The line without string/char literals and // comments (for brace counting)."""
    out, i, n = [], 0, len(line)
    while i < n:
        c = line[i]
        if line.startswith('//', i):
            break
        if c == '"':
            i += 1
            while i < n and line[i] != '"':
                i += 2 if line[i] == '\\' else 1
            i += 1
            continue
        if c == "'" and re.match(r"'(\\.|[^\\'])'", line[i:i + 4]):
            i += len(re.match(r"'(\\.|[^\\'])'", line[i:i + 4]).group(0))
            continue
        out.append(c)
        i += 1
    return ''.join(out)


def test_lines(lines):
    """Indices of lines that belong to an item under #[cfg(test)] (attribute, the item, its body)."""
    skip, i, n = set(), 0, len(lines)
    while i < n:
        if not re.match(r'\s*#\[cfg\((all\()?test\b', lines[i]):
            i += 1
            continue
        j = i
        while j < n and (lines[j].strip().startswith('#[') or not lines[j].strip()):
            skip.add(j)
            j += 1
        depth, opened = 0, False
        while j < n:
            skip.add(j)
            code = code_only(lines[j])
            depth += code.count('{') - code.count('}')
            opened = opened or '{' in code
            if (opened and depth <= 0) or (not opened and code.rstrip().endswith(';')):
                break
            j += 1
        i = j + 1
    return skip


def is_test_path(rel):
    return any(p == 'tests' or p == 'tests.rs' or p.endswith('_tests.rs') for p in pathlib.PurePath(rel).parts)


TEST_MOD = re.compile(r'^\s*(pub(\([a-z]+\))?\s+)?mod\s+([A-Za-z0-9_]+)\s*;')


def test_module_files(src):
    """Files (and folders) of modules declared under #[cfg(test)] (`#[cfg(test)] mod fixture;`)."""
    out = set()
    for f in src.rglob('*.rs'):
        lines = read(f).split('\n')
        for i in test_lines(lines):
            m = TEST_MOD.match(lines[i])
            if m:
                here = f.parent if f.name in ('mod.rs', 'lib.rs', 'main.rs') else f.parent / f.stem
                out.add(here / (m.group(3) + '.rs'))
                out.add(here / m.group(3))
    return out


def production_lines(src_root):
    """(file, rel, lines, index) for every production line of the crate (tests and builds.rs left out)."""
    src = pathlib.Path(src_root) / 'src'
    test_mods = test_module_files(src)
    for f in sorted(src.rglob('*.rs')):
        rel = 'native/' + f.relative_to(src_root).as_posix()
        if is_test_path(f.relative_to(src_root)) or rel == 'native/src/builds.rs':
            continue
        if f in test_mods or any(t in f.parents for t in test_mods):
            continue
        lines = read(f).split('\n')
        skip = test_lines(lines)
        for i in range(len(lines)):
            if i not in skip:
                yield f, rel, lines, i


def load_map(path):
    """A migration map; one that names `same_code_of` (a build with the base build's code in place,
    scripts/game_migrate.py same-code) takes the base map's tables and keeps its own identity."""
    path = pathlib.Path(path)
    m = json.loads(read(path))
    base = m.get('same_code_of')
    if base:
        b = load_map(path.parent / base)
        if b.get('from') != m.get('from'):
            raise SystemExit(f'{path}: same_code_of {base} starts from another build')
        b.update({k: v for k, v in m.items() if k != 'same_code_of'})
        m = b
    return m


KEY_BUILD = 'DFA875A5-25BA-35E0-9736-627F8A5C4396'
# A line that names the key build itself (never rewritten to the target build's id).
KEY_LINE = re.compile(r'\bconst MACOS_KEY_BUILD\b')


def carry(fields, conf, cls, key):
    """(status, value) of field key `cls`+`key` (hex strings) on a build whose table has `fields` {cls: {key: value}}
    and `conf` {cls: {key: confidence}}; the rules of native/src/xlayout.rs Table::carry."""
    d = fields.get(cls, {})
    pairs = sorted((int(a, 16), int(b, 16)) for a, b in d.items())
    if key in d:
        if conf.get(cls, {}).get(key) in ('high', 'medium'):
            return 'verified', d[key]
        if d[key] == key and all(a == b for a, b in pairs):
            return 'class_unmoved', key   # a filled entry of a class none of whose fields moved
        return 'unverified', d[key]
    k = int(key, 16)
    if not pairs:
        return 'unverified', key
    if all(a == b for a, b in pairs):
        return 'class_unmoved', key
    below = [p for p in pairs if p[0] < k]
    above = [p for p in pairs if p[0] > k]
    if below and above and below[-1][1] - below[-1][0] == above[0][1] - above[0][0]:
        return 'unverified', hex(k + below[-1][1] - below[-1][0])
    if not below and above and above[0][0] == above[0][1]:
        return 'unverified', key
    return 'refused', None


CLASS_CONST = re.compile(r'const\s+([A-Z0-9_]+)\s*:\s*(?:\w+::)*Class\s*=\s*(?:\w+::)*Class::new\(\s*"(\w+)"')
U64_CONST = re.compile(r'const\s+([A-Z0-9_]+)\s*:\s*u64\s*=\s*(0x[0-9a-fA-F_]+)\s*;')
# Pointer variables named for their class where no Class constant names them (game.rs reads `gs` and `idler`).
RAW_ALIASES = {'idler': 'CInGameIdler', 'gs': 'CCurrentGameState'}


def raw_reads(src_root, tf, conf, layout_fields=None):
    """Problems for struct fields the runtime reads with a raw offset where the build's table moves them.

    A field read through xlayout (fld, macos_field, mac_idler) is classed by field_check; a raw `idler + 0x4c0`
    is invisible there and never rewritten (field offsets are not image literals), so it reads the key build's
    offset on every build. On macOS production lines (a macOS path, a Mac-named item, or game.rs) a pointer
    variable named for a class (`idler`, or a Class constant's name in lower case, e.g. `wing` for WING) plus a
    hex literal, a u64 constant of the same file, or game.rs's `l.<field>` of its MACOS layout is looked up in the
    build's table; a key the build reads elsewhere is a problem naming file and line."""
    src = pathlib.Path(src_root)
    alias = {}
    for f in sorted((src / 'src').rglob('*.rs')):
        for m in CLASS_CONST.finditer(read(f)):
            alias.setdefault(m.group(1).lower(), set()).add(m.group(2))
    names = {a: next(iter(c)) for a, c in alias.items() if len(c) == 1}
    names.update(RAW_ALIASES)
    pat = re.compile(r'\b(' + '|'.join(sorted(map(re.escape, names), key=len, reverse=True))
                     + r')\s*\+\s*(0x[0-9a-fA-F_]+|[A-Z][A-Z0-9_]+|l\.[a-z_]+)\b')
    mac_layout = {}
    game = src / 'src' / 'game.rs'
    if game.exists():
        m = re.search(r'const MACOS: Layout = Layout \{(.*?)\n\};', read(game), re.S)
        if m:
            mac_layout = {k: v for k, v in re.findall(r'\b([a-z_]+): (0x[0-9a-fA-F]+),', m.group(1))}
    out, consts = [], {}
    for f, rel, lines, i in production_lines(src_root):
        mac_path = bool(MAC_PATH.search(rel))
        if not (mac_path or rel.endswith('src/game.rs') or mac_block(lines, i)):
            continue
        if not mac_path and other_platform_block(lines, i):
            continue
        if f not in consts:
            consts[f] = {m.group(1): m.group(2) for m in U64_CONST.finditer(read(f))}
        for m in pat.finditer(code_only(lines[i])):
            cls, off = names[m.group(1)], m.group(2)
            if off.startswith('l.'):
                off = mac_layout.get(off[2:]) if rel.endswith('src/game.rs') else None
            else:
                off = consts[f].get(off, off)
            if not off or not off.startswith('0x'):
                continue
            key = hex(int(off.replace('_', ''), 16))
            if cls not in tf:
                continue
            st, val = carry(tf, conf, cls, key)
            if (m.group(2).startswith('l.') and st == 'verified'
                    and (layout_fields or {}).get('game.rs', {}).get(m.group(2)[2:]) == cls):
                # plan() rewrites this exact constant, including every l.* consumer.
                continue
            if val != key:
                out.append(f'{rel}:{i + 1}: raw read {m.group(0)} = {cls}+{key}, which this build reads at '
                           f'{val} ({st}): read it through the table (xlayout::fld / mac_idler)')
    return out


READ_METHOD = re.compile(r'\.(u64|i32|u32|u16|u8|f32|f64|i64|byte|read|string|string_bounded|wstring_bounded|'
                         r'array_header|array_entry|pointer_array|object_type)\(')
CALL_OPEN = re.compile(r'(?<![A-Za-z0-9_.])([a-z_][a-z0-9_]*)(?:::<[^>]*>)?\(')
READER_PARAM = re.compile(r'\b([a-z_][a-z0-9_]*)\s*:\s*&(?:\'[a-z_]+\s+)?(?:\w+::)*Reader\b')
READER_LET = re.compile(r'\blet\s+([a-z_][a-z0-9_]*)\s*=\s*&?(?:\w+::)*Reader::new\(')
RAW_ARG = re.compile(r'^(.+?)\s*\+\s*(0x[0-9a-fA-F_]+|[0-9][0-9_]*|[A-Z][A-Z0-9_]*)$')
NOT_A_READ = {'if', 'while', 'match', 'for', 'return', 'Some', 'Ok', 'Err', 'vec', 'assert', 'assert_eq',
              'require', 'format', 'json', 'matches', 'write', 'writeln', 'println', 'eprintln'}
# The reviewed list of raw struct offsets that the macOS runtime reads (native/layouts/raw_reads.json).
RAW_ALLOW = 'raw_reads.json'


def _call_args(text, j):
    """(args, end) of the call whose '(' ends at text[j - 1]: the top-level arguments, whitespace-normalised."""
    depth, k, args, cur = 1, j, [], []
    while k < len(text) and depth:
        c = text[k]
        if c in '([{':
            depth += 1
        elif c in ')]}':
            depth -= 1
            if not depth:
                break
        if c == ',' and depth == 1:
            args.append(' '.join(''.join(cur).split()))
            cur = []
        else:
            cur.append(c)
        k += 1
    args.append(' '.join(''.join(cur).split()))
    return [a for a in args if a], k


def raw_offset_reads(src_root, mapping):
    """Every read of `<expr> + <literal or constant>` on a macOS production line whose sum is not an image address.

    Independent of variable names: a read is a Reader method (`.u64(`, `.read(`, `.byte(` ...) whose first argument is
    such a sum, or any function called with a reader (a variable the file declares as a Reader: a `x: &Reader` parameter
    or `let x = Reader::new`; `r` always) whose other arguments include one. The sum is an image address when its
    offset (a constant resolved in the file) is a key of the map's image table and not listed as not_image; every
    other sum is a struct offset at the key build's value, which a build whose fields move reads wrong unless the
    offset goes through the build's table (xlayout::fld / macos_field / mac_idler / mac_field). Returns dicts
    {file, line, base, offset, value}."""
    image = {int(k, 16) for k in mapping.get('image', {})}
    not_image = {int(k, 16) for k in mapping.get('variant', {}).get('not_image', {})}
    by_file = {}
    for f, rel, lines, i in production_lines(src_root):
        mac_path = bool(MAC_PATH.search(rel))
        if not (mac_path or rel.endswith('src/game.rs') or mac_block(lines, i)):
            continue
        if not mac_path and other_platform_block(lines, i):
            continue
        by_file.setdefault((f, rel), set()).add(i)
    out = []
    for (f, rel), keep in sorted(by_file.items(), key=lambda kv: kv[0][1]):
        whole = read(f)
        lines = whole.split('\n')
        text = '\n'.join(code_only(lines[i]) if i in keep else '' for i in range(len(lines)))
        consts = {m.group(1): m.group(2) for m in U64_CONST.finditer(whole)}
        readers = {'r'} | set(READER_PARAM.findall(whole)) | set(READER_LET.findall(whole))
        found = []
        for m in READ_METHOD.finditer(text):
            args, _ = _call_args(text, m.end())
            if args:
                found.append((m.start(), args[0]))
        for m in CALL_OPEN.finditer(text):
            if m.group(1) in NOT_A_READ:
                continue
            args, _ = _call_args(text, m.end())
            if not any(a.lstrip('&') in readers for a in args):
                continue
            found.extend((m.start(), a) for a in args if a.lstrip('&') not in readers)
        seen = set()
        for pos, arg in sorted(found):
            mm = RAW_ARG.match(arg)
            if not mm or (pos, arg) in seen:
                continue
            seen.add((pos, arg))
            base, off = mm.group(1), mm.group(2)
            val = consts.get(off, off)
            try:
                n = int(val.replace('_', ''), 0)
            except ValueError:
                continue
            if n in image and n not in not_image:
                continue
            out.append(dict(file=rel, line=text.count('\n', 0, pos) + 1, base=base, offset=off, value=hex(n)))
    return out


def unreviewed_raw_reads(src_root, mapping, tf, conf):
    """Problems: a raw struct offset read on a macOS line that the reviewed list (native/layouts/raw_reads.json,
    entries {file, base, offset, class?, reason}) does not name; a listed entry whose class the build's table moves
    (read it through the table instead); and a listed entry the sources no longer hold (the list stays exact)."""
    path = pathlib.Path(src_root) / 'layouts' / RAW_ALLOW
    allow = json.loads(read(path)).get('reads', []) if path.exists() else []
    index = {(a['file'], a['base'], a['offset']): a for a in allow}
    problems, used = [], set()
    for x in raw_offset_reads(src_root, mapping):
        k = (x['file'], x['base'], x['offset'])
        a = index.get(k)
        if a is None or not a.get('reason'):
            problems.append(f"{x['file']}:{x['line']}: unreviewed raw offset {x['base']} + {x['offset']} "
                            f"({x['value']}): read it through the build's field table (xlayout::fld / mac_field), or "
                            f"add it to native/layouts/{RAW_ALLOW} with its class and a reason")
            continue
        used.add(k)
        cls = a.get('class')
        if cls and cls in tf:
            st, val = carry(tf, conf, cls, x['value'])
            if val != x['value']:
                problems.append(f"{x['file']}:{x['line']}: raw offset {x['base']} + {x['offset']} = {cls}+"
                                f"{x['value']}, which this build reads at {val} ({st}): read it through the table")
    for k in sorted(set(index) - used):
        problems.append(f'native/layouts/{RAW_ALLOW} lists {k[0]}: {k[1]} + {k[2]}, which the sources no longer '
                        f'read: remove the entry')
    return problems


def field_check(mapping, src_root, sites=(), keys=None):
    """(problems, summary): the target build's fields as the runtime will read them (see the module help)."""
    to = mapping['to']['build_id']
    if to == KEY_BUILD:
        return [], dict(build=to, note='the key build: field keys are its offsets')
    src = pathlib.Path(src_root)
    path = src / 'layouts' / f'macos-{to}.json'
    if not path.exists():
        return [f'no layout table {path.name}: no field is validated on {to}'], dict(build=to)
    table = json.loads(read(path))
    problems = []
    if table.get('build_id') != to:
        problems.append(f'{path.name} names build {table.get("build_id")}, the map targets {to}')
    xl = src / 'src' / 'xlayout.rs'
    if not xl.exists() or f'macos-{to}.json' not in read(xl):
        problems.append(f'native/src/xlayout.rs does not read {path.name}: the runtime would take every field at '
                        f'its 1.19.4.1 offset')
    tf, conf = table.get('fields', {}), table.get('confidence', {}).get('fields', {})
    for cls, d in sorted(mapping.get('fields', {}).items()):
        for k, e in sorted(d.items()):
            new = (e or {}).get('new')
            if new and k in tf.get(cls, {}) and tf[cls][k] != new:
                problems.append(f'the map gives {cls}+{k} -> {new} ({(e or {}).get("confidence")}), the build\'s '
                                f'table {tf[cls][k]}')
    if mapping.get('fields_default') == 'identity':
        problems.append('the map\'s fields_default is "identity": unmapped fields are claimed unchanged without '
                        'evidence; the build\'s table decides')
    static = mapping.get('variant', {}).get('layout_fields', {})
    for site in sites:
        if site.get('kind') == 'layout':
            cls, key = site['class'], site['old']
            if carry(tf, conf, cls, key) != ('verified', site['new']):
                problems.append(f"{site['site']}: {cls}+{key} has no matching verified layout field")
    problems.extend(raw_reads(src_root, tf, conf, static))
    problems.extend(unreviewed_raw_reads(src_root, mapping, tf, conf))
    if keys is None:
        gen = _load_script('gen_linux_layout', 'gen_linux_layout.py')
        keys = gen.keys_document(gen.scan(str(src / 'src')))
    by = {'verified': [], 'class_unmoved': [], 'unverified': [], 'refused': []}
    modules = {}
    for cls, d in sorted(keys['classes'].items()):
        for o in d['offsets']:
            st, _ = carry(tf, conf, cls, o)
            if table.get('verified_fields_only') and st != 'verified':
                st = 'refused'
            by[st].append(f'{cls}+{o}')
            if st in ('unverified', 'refused'):
                for w in d.get('declared', [])[:1]:
                    modules.setdefault(w.split(':')[0], []).append(f'{cls}+{o} ({st})')
    estimated = sorted({f"{x['old']} {x['site']}" for x in sites
                        if x.get('kind') == 'image' and 'neighbour-delta' in str(x.get('how'))})
    summary = dict(build=to, table=path.name, verified=len(by['verified']), class_unmoved=len(by['class_unmoved']),
                   unverified=len(by['unverified']),
                   refused=len(by['refused']), refused_keys=by['refused'], estimated_image=estimated,
                   modules_unverified={m: v[:12] for m, v in sorted(modules.items())},
                   clean=not problems and not by['unverified'] and not by['refused'] and not estimated)
    return problems, summary


def _load_script(name, file):
    import importlib.util
    spec = importlib.util.spec_from_file_location(name, pathlib.Path(__file__).resolve().parent / file)
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def reader_build_check(report, mapping):
    """(ok, message) for a runtime's --supported-builds report against the map it was generated from (pure): its
    reader build must be the map's target, and that build must be in its table."""
    want = mapping['to']['build_id']
    got = report.get('reader_build')
    listed = any(b.get('build_id') == want for b in report.get('builds', []))
    if got != want or not listed:
        return False, (f'READER BUILD MISMATCH: the binary reads {got}, the map targets {want}'
                       f'{"" if listed else " (not even in its table)"}: not the runtime of this map (a stale or '
                       f'raced build); do not use it')
    return True, f'reader build {got} = the map\'s target ({mapping["to"].get("game_version")})'


def verify_binary(binary, mapping):
    """Run the built runtime's --supported-builds (no game needed) and check its reader build (F-JV1, 10 Dec: a
    1.20.2 binary from a shared target dir raced by parallel builds read 1.20.1)."""
    try:
        out = subprocess.run([binary, '--supported-builds'], capture_output=True, text=True, timeout=60, check=True).stdout
        report = json.loads(out)
    except (OSError, subprocess.SubprocessError, ValueError) as e:
        return False, f'READER BUILD UNREAD: {binary} --supported-builds failed: {e}'
    return reader_build_check(report, mapping)


def plan(src_root, mapping):
    """(edits {file: {line index: new text}}, sites, problems). src_root is the crate folder (native)."""
    v = mapping.get('variant', {})
    lo, hi = (int(x, 16) for x in v.get('image_range', ['0x0', '0x0']))
    not_image = {int(k, 16) for k in v.get('not_image', {})}
    shared = set(v.get('shared_key_files', []))
    disabled = v.get('disabled', {})
    not_macos = v.get('not_macos', {})
    image = {int(k, 16): e for k, e in mapping.get('image', {}).items()}
    # Fields in the three fixed MACOS Layout constants are consumed directly
    # (including by the startup probe). Bind by class and member, never by
    # number alone. Fields already routed through fld/mac_field stay as keys.
    static = v.get('layout_fields', {})
    pending = {(file, member) for file, members in static.items() for member in members}
    old_id, new_id = mapping['from'], mapping['to']
    idents = [(old_id['build_id'], new_id['build_id'])]
    if old_id.get('sha256') and new_id.get('sha256'):
        idents.append((old_id['sha256'], new_id['sha256']))
    edits, sites, problems = {}, [], []
    for f, rel, lines, i in production_lines(src_root):
        line = lines[i]
        site = f'{rel}:{i + 1}'
        mac = bool(MAC_PATH.search(rel)) or rel in shared or mac_block(lines, i)
        other = not mac and other_platform_block(lines, i)
        exempt = rel in not_macos or site in not_macos
        new_line = line
        # JV1d: the key build's own id (xlayout::MACOS_KEY_BUILD: "a field key is its own offset on this build")
        # names the key, not the running build; rewritten, every field of the target build read as identity
        if mac and not KEY_LINE.search(line):
            for a, b in idents:
                if a in new_line:
                    new_line = new_line.replace(a, b)
                    sites.append(dict(site=site, kind='identity', old=a, new=b))
        code_end = len(line.split('//')[0])

        def sub(m):
            if m.start() >= code_end:
                return m.group(0)
            val = int(m.group(1).replace('_', ''), 16)
            if not (lo <= val < hi) or val in not_image:
                return m.group(0)
            e = image.get(val) or {}
            if not mac:
                # outside a macOS context only an exact key of the map is a macOS address
                if other or exempt or not e.get('new') or int(e['new'], 16) == val:
                    return m.group(0)
                if e.get('confidence') in OK_CONFIDENCE:
                    sites.append(dict(site=site, kind='image', old=hex(val), new=e['new'], context='key',
                                      confidence=e['confidence'], how=e.get('how')))
                    return e['new']
                problems.append(dict(site=site, old=hex(val), confidence=e.get('confidence', 'unresolved'),
                                     text=line.strip()[:120]))
                return m.group(0)
            if e.get('new') and e.get('confidence') in OK_CONFIDENCE:
                sites.append(dict(site=site, kind='image', old=hex(val), new=e['new'],
                                  confidence=e['confidence'], how=e.get('how')))
                return e['new']
            if rel in disabled:
                sites.append(dict(site=site, kind='disabled', old=hex(val), reason=disabled[rel],
                                  confidence=e.get('confidence', 'unresolved')))
                return hex(POISON + val)
            problems.append(dict(site=site, old=hex(val), confidence=e.get('confidence', 'unresolved'),
                                 text=line.strip()[:120]))
            return m.group(0)
        new_line = LIT.sub(sub, new_line)
        file = f.name
        if rel == f'native/src/{file}' and file in static and item_name(lines, i) == 'MACOS':
            member = re.match(r'^\s*(\w+):\s*(0x[0-9A-Fa-f_]+),', line)
            if member and member[1] in static[file]:
                cls = static[file][member[1]]
                key = hex(int(member[2], 16))
                row = mapping.get('fields', {}).get(cls, {}).get(key, {})
                if ((file, member[1]) not in pending or not row.get('new')
                        or row.get('confidence') not in OK_CONFIDENCE):
                    problems.append(dict(site=site, old=key, confidence='unverified', text=line.strip()))
                else:
                    pending.remove((file, member[1]))
                    new_line = line[:member.start(2)] + row['new'] + line[member.end(2):]
                    sites.append({'site': site, 'kind': 'layout', 'class': cls, 'old': key,
                                  'new': row['new'], 'member': member[1]})
        if new_line != line:
            edits.setdefault(f, {})[i] = new_line
    for file, member in sorted(pending):
        problems.append(dict(site=file, old=member, confidence='absent', text='missing MACOS Layout member'))
    return edits, sites, problems


def verify(out_root, mapping):
    """Leftover 1.19.4.1 keys in a generated crate (out_root = DIR/native): [{site, old, text}]."""
    v = mapping.get('variant', {})
    not_image = {int(k, 16) for k in v.get('not_image', {})}
    not_macos = v.get('not_macos', {})
    image = {int(k, 16): e for k, e in mapping.get('image', {}).items()}
    new_values = {int(e['new'], 16) for e in image.values() if e.get('new')}
    old_keys = {k for k, e in image.items() if e.get('new') and int(e['new'], 16) != k
                and k not in not_image and k not in new_values}
    left = []
    for f, rel, lines, i in production_lines(out_root):
        line = lines[i]
        site = f'{rel}:{i + 1}'
        if rel in not_macos or site in not_macos or other_platform_block(lines, i):
            continue
        code = line.split('//')[0]
        for m in LIT.finditer(code):
            val = int(m.group(1).replace('_', ''), 16)
            if val in old_keys:
                left.append(dict(site=site, old=hex(val), text=line.strip()[:120]))
    return left


def read(path):
    with open(path, encoding='utf-8', newline='') as f:
        return f.read()


def write(path, text):
    with open(path, 'w', encoding='utf-8', newline='') as f:
        f.write(text)


def builds_disabled(text, disabled, build_id):
    entries = ''.join(f'\n    ("{f}", "{r}"),' for f, r in sorted(disabled.items()))
    return re.sub(r'pub const DISABLED: &\[\(&str, &str\)\] = &\[[^\]]*\];',
                  f'pub const DISABLED: &[(&str, &str)] = &[{entries}\n];' if entries else
                  'pub const DISABLED: &[(&str, &str)] = &[];', text)


def bindings_cross_check(mapping, src, binary=None):
    """The map against the resolved binding ids of its build: (ok, message lines). See the module doc."""
    root = pathlib.Path(src).resolve().parent
    tools = root / 'scripts' / 'bindings'
    to = mapping.get('to') or {}
    bid = to.get('build_id', '')
    t0 = time.time()
    msgs = []
    with tempfile.TemporaryDirectory() as tmp:
        tmp = pathlib.Path(tmp)
        if binary:
            r = subprocess.run([sys.executable, str(tools / 'resolve.py'), '--binary', str(binary), '--out', str(tmp),
                                '--label', to.get('game_version') or 'variant'], capture_output=True, text=True)
            if r.returncode not in (0, 2):
                return False, [f'BINDINGS resolve.py failed ({r.returncode}): {r.stderr.strip()[-300:]}']
            res = tmp / f'bindings-{bid}.json'
            if not res.exists():
                return False, [f'BINDINGS {binary} is not build {bid} (no result under that id)']
        else:
            res = root / 'native' / 'bindings' / 'builds' / f'bindings-{bid}.json'
            if not res.exists():
                return False, [f'BINDINGS no resolved ids for build {bid}: run scripts/bindings/resolve.py (or pass --binary)']
        rb = json.loads(read(res))['binary']
        if to.get('sha256') and rb.get('sha256') != to['sha256']:
            return False, [f"BINDINGS result {res.name} is executable {rb.get('sha256','')[:16]}, the map's is {to['sha256'][:16]}"]
        tpl = tmp / 'template.json'
        write(tpl, json.dumps(mapping))
        r = subprocess.run([sys.executable, str(tools / 'to_migration_map.py'), str(res), '--template', str(tpl),
                            '--out', str(tmp / 'from-ids.json')], capture_output=True, text=True)
        msgs += [f'BINDINGS {x}' for x in r.stdout.strip().splitlines()[:21]]
        if r.returncode != 0:
            return False, msgs + [f'BINDINGS to_migration_map disagrees with the map (exit {r.returncode}): no build']
    g = subprocess.run([sys.executable, str(tools / 'gen_inproc.py'), '--check'], capture_output=True, text=True)
    if g.returncode != 0:
        return False, msgs + ['BINDINGS ' + g.stderr.strip()]
    msgs.append(f'BINDINGS cross-check passed in {time.time() - t0:.1f} s')
    return True, msgs


def main(argv=None):
    p = argparse.ArgumentParser(description=__doc__.split('\n')[0])
    p.add_argument('map')
    p.add_argument('--src', default='native')
    p.add_argument('--out')
    p.add_argument('--report')
    p.add_argument('--check', action='store_true')
    p.add_argument('--verify', metavar='DIR', help='check a generated tree for leftover old addresses')
    p.add_argument('--binary', help='the build\'s executable: resolve its binding ids afresh for the cross-check')
    p.add_argument('--no-bindings-check', action='store_true', help='tests only: skip the binding ids cross-check')
    p.add_argument('--accept-unverified-fields', action='store_true',
                   help='--check exits 0 though fields are unverified (the runtime refuses empty lists read through them)')
    p.add_argument('--verify-binary', metavar='BIN',
                   help='the built runtime: its --supported-builds must name the map\'s target as reader_build')
    a = p.parse_args(argv)
    mapping = load_map(a.map)
    if a.verify_binary:
        ok, msg = verify_binary(a.verify_binary, mapping)
        print(msg, file=sys.stderr if not ok else sys.stdout)
        return 0 if ok else 1
    if not a.verify and not a.no_bindings_check:
        ok, msgs = bindings_cross_check(mapping, a.src, a.binary)
        for x in msgs:
            print(x, file=sys.stderr)
        if not ok:
            return 1
    if a.verify:
        left = verify(pathlib.Path(a.verify) / 'native', mapping)
        for x in left[:60]:
            print(f"LEFTOVER {x['old']} {x['site']}: {x['text']}", file=sys.stderr)
        print(json.dumps(dict(verified=str(a.verify), leftovers=len(left))))
        return 1 if left else 0
    edits, sites, problems = plan(a.src, mapping)
    kinds = {}
    for s in sites:
        key = s['kind'] + ('' if s['kind'] != 'image' else ':' + s['confidence'])
        kinds[key] = kinds.get(key, 0) + 1
    fproblems, fields = field_check(mapping, a.src, sites)
    clean = not problems and fields.get('clean', True)
    summary = dict(build=mapping['to'], sites=kinds, problems=len(problems) + len(fproblems),
                   disabled=mapping.get('variant', {}).get('disabled', {}),
                   fields={k: v for k, v in fields.items() if k not in ('refused_keys', 'modules_unverified')},
                   clean=clean and not fproblems)
    if a.report:
        write(a.report, json.dumps(dict(summary=summary, sites=sites, problems=problems, field_problems=fproblems,
                                        fields=fields), indent=1) + '\n')
    print(json.dumps(summary, indent=1))
    for x in problems[:40]:
        print(f"UNMAPPED {x['old']} ({x['confidence']}) {x['site']}: {x['text']}", file=sys.stderr)
    for x in fproblems[:40]:
        print(f'FIELDS {x}', file=sys.stderr)
    if problems or fproblems:
        return 1
    if not summary['clean']:
        print(f"NOT CLEAN: on {mapping['to']['build_id'][:8]} {fields.get('unverified', 0)} field keys are unverified, "
              f"{fields.get('refused', 0)} refused, {len(fields.get('estimated_image', []))} image values estimated; "
              f"refused keys stop the read with unsupported_field", file=sys.stderr)
        for m, v in list(fields.get('modules_unverified', {}).items())[:60]:
            print(f'  {m}: {", ".join(v)}', file=sys.stderr)
        if a.check and not a.accept_unverified_fields:
            return 1
    if a.check or not a.out:
        return 0
    out = pathlib.Path(a.out) / 'native'
    if out.exists():
        shutil.rmtree(out)
    shutil.copytree(a.src, out, ignore=shutil.ignore_patterns('target'))
    for f, changed in edits.items():
        g = out / f.relative_to(a.src)
        lines = read(g).split('\n')
        for i, text in changed.items():
            lines[i] = text
        write(g, '\n'.join(lines))
    b = out / 'src' / 'builds.rs'
    write(b, builds_disabled(read(b), mapping.get('variant', {}).get('disabled', {}), mapping['to']['build_id'])
                 .replace('pub const READER_BUILD: &str = "' + mapping['from']['build_id'],
                          'pub const READER_BUILD: &str = "' + mapping['to']['build_id']))
    left = verify(out, mapping)
    if left:
        for x in left[:60]:
            print(f"LEFTOVER {x['old']} {x['site']}: {x['text']}", file=sys.stderr)
        shutil.rmtree(out)
        return 1
    write(pathlib.Path(a.out) / 'VARIANT.json', json.dumps(summary, indent=1) + '\n')
    print(f'wrote {out} ({sum(len(c) for c in edits.values())} lines in {len(edits)} files)')
    return 0


if __name__ == '__main__':
    sys.exit(main())
