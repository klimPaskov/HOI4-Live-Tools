# Engine bindings: ids, anchors, pins and per-build resolution

Every place in the game binary that the runtime or the in-process module relies on (a vtable, a function, a
global, a vtable slot, a structure field, a command type id) is a **binding id**. The repository stores ids, how to
find them (anchors) and how to check them (pins). It never treats an address, a slot number or a field offset as a
constant of the schema: each build resolves them again, and an id that does not resolve cleanly makes the tools that
need it unsupported on that build (fail closed).

## Files

| path | what |
|---|---|
| `native/bindings/schema.json` | JSON schema of id files, family files and result files |
| `native/bindings/ids/*.json` | hand-written ids: `slots`, `module` (command post, idler, thread gate), `events`, `image_other` (image functions and globals) |
| `native/bindings/families/*.json` | templates expanded once per member: `image_vtable`, `command_class`, `command_op` |
| `native/bindings/members/*.json` | generated member lists (names, positions and counts learned on the accepted build; no addresses) |
| `native/bindings/builds/bindings-<build id>.json` | resolver output per build: value, verdict, evidence per id, tool support, the derived layout image table |
| `native/bindings/builds/report-<build id>.md` | the short human report of the same run |
| `scripts/bindings/resolve.py` | resolve every id on one binary (stage 1, optional stage-2 hook) |
| `scripts/bindings/diff.py` | compare two results: moved, unchanged, changed slot/field/type id (dangerous), lost |
| `scripts/bindings/gen_ids.py` | regenerate the member lists from the layouts, `inproc/core/cmd2.c` and an accepted build |
| `scripts/bindings/learn.py` | propose anchors for one place on an accepted build, optionally checked on a second build |
| `scripts/bindings/{macho,elf,pe,index,anchors,engine}.py` | Mach-O, ELF and PE parsers, static indices, anchor and pin kinds, loader and verdicts |
| `scripts/bindings/to_migration_map.py` | turn a result into the migration map `scripts/macos_build_variant.py` reads (keys no id covers disable their modules) |
| `tests/test_bindings_resolver.py`, `tests/test_bindings_elf.py`, `tests/test_bindings_pe.py` | tests on synthetic Mach-O, ELF and PE images built in the test |

Standard library only, Python 3.9+. The resolver reads the binary and never runs or changes it.

## One binding id

```json
{"id": "slot.command.auth", "kind": "slot",
 "what": "command base slot of the authorisation check",
 "anchors": [{"kind": "slot_of", "vtable": "ev.answer_vtable", "function": "ev.auth_country"}],
 "pins": [{"kind": "in_vtable", "vtable": "ev.answer_vtable"}, {"kind": "slot_holds_in", "vtable": "cap.research_vtable"}],
 "tools": ["command-post"],
 "evidence": {"level": "static-confirmed", "build": "B8BF4554-DC8D-3381-B277-9F4E6230CBA5"}}
```

Fields: `id`, `kind` (vtable, function, global, slot, field, type_id), `what`, `anchors[]`, `pins[]`,
`depends_on[]` (derived from the ids that anchors and pins name; may also be written), `tools[]`, `evidence`
(level static-confirmed / static-plausible / live-verified and the build it was reached on), `legacy` (the
canonical `native/layouts` image key it produces and row ids of earlier verification tables), `known` (a value from
another source that is compared, never used), `formats` (the id exists only on these image formats, e.g. the Cocoa
video driver on `macho`; elsewhere its verdict is `not_applicable`). Anchors and pins may carry `formats` too: they
then run only on those formats (a symbol that ELF builds strip, a string whose code differs by compiler).

The example above is the reason for the design: the command base class gained a virtual between 1.19.4.1 and 1.20,
so the authorisation slot is +0x98 on one build and +0xa0 on the other. The slot is found where the event answer
command keeps the one function that reports "a country the event is not pending for"; every command's authorisation
function is then read through that resolved slot.

## Resolution and verdicts

All anchors run; every anchor that finds something must agree on exactly one value. Then every pin is checked at
that value.

| verdict | meaning |
|---|---|
| pinned | one value, every applicable pin holds, every dependency pinned |
| unpinned | one value, but a pin failed, a dependency is only unpinned, or no pin applied: not trusted |
| ambiguous | several candidates, or anchors disagree, or a `pick` population changed size |
| missing | nothing found, a dependency is missing or ambiguous, or the id waits for stage 2 |
| not_applicable | the id is limited by `formats` to other image formats; its tools do not wait for it |

A tool (a runtime source file, a command operation `command:<op>`, or a capability such as `command-post` and
`events`) is **supported** on a build only when every id that lists it is pinned.

## Anchor kinds

| kind | finds |
|---|---|
| `rtti {name, base_path?}` | Itanium RTTI: the NUL-terminated class name, the typeinfo whose name pointer points at it, the vtable whose typeinfo slot points at the typeinfo and whose offset-to-top is 0, or, with `base_path`, the offset-to-top of that base sub-object computed on this build from the RTTI base lists |
| `typeinfo {name}` | the typeinfo object |
| `symbol {name}` | a symbol table or export trie entry |
| `string_ref {text}` | the function(s) referencing a complete string |
| `near_string {text}` | in the one function using the string, the data address referenced closest to it (globals, defines) |
| `pointer_beside_string {text, offset}` | a static record holding a pointer to the string; the qword beside it (a driver's create function next to its name) |
| `slot {vtable, slot}` | the function in a resolved vtable at a resolved slot id |
| `slot_of {vtable, function}` | the slot offset where a resolved vtable holds a resolved function (how slots are resolved) |
| `const_slot {vtable}` / `const_return` | the slot whose function returns a constant / that constant (command type ids) |
| `callee {function, nth, after?, depth?, filter?}` | a direct call or tail jump of a resolved function, optionally after another id's call; `depth: 2` also counts the calls of each direct callee |
| `common_callee`, `common_caller` | targets shared by several resolved functions or vtables / callers shared by several targets |
| `referrers {target, exclude_slots_of?, pick {index, count}}` | functions that store a vtable (constructors), minus the vtable's own slots; `pick` chooses by address order only while the population has the learned size |
| `data_ref`, `code_ref` | the nth data or code address a resolved function references |
| `vcall_after {function, global}` | the displacement of the virtual call that follows a global's load: a slot offset |
| `store_field {function, value_of}` | the field offset a resolved function stores a resolved address to: a field offset |
| `tls_offset {function}` | ELF local-exec thread-locals: the constant offsets a function uses through the fs segment |
| `stored_after_construction {vtable}` | a singleton's instance global: the caller of the class's constructor stores the result there right after the call |
| `tls_index {function}`, `tls_block_offset {function}` | PE implicit thread-locals: the global holding the module's TLS index, and the constant offset into the module's thread-local block a function compares to zero (past an optional thread_local initialisation guard) |
| `stage2` | answered only by the private stage-2 hook |

Filters on `callee`, `common_*` and `referrers`: `max_size`, `max_callers`, `max_callees`, `single_tail_jump`,
`references_section`, `calls_import`, `tail_jumps_to`, `references_typeinfo`, `references_rtti_contains`,
`references_string`, `only_data_pointer`, `address_taken_not_called` (a registered factory or callback: its address
is taken, no direct call reaches it), `references_typeinfos` (all the named types), `calls_id`, `is_id`.

## Pin kinds

`function_start` (a function starts there per LC_FUNCTION_STARTS), `data`, `in_section`, `rtti_at` (the vtable's
typeinfo names the class and the offset-to-top matches), `typeinfo_symbol` (when the binary names the typeinfo, it
is the one this vtable uses; not applicable otherwise), `symbol_at`, `references` / `reaches` (the function
references a resolved id directly or through a callee; a vtable counts at its address point or start),
`referenced_by`, `referenced_by_slot`, `references_typeinfo`, `references_rtti_contains`,
`references_string_contains`, `references_section`, `co_referenced_with_string`, `calls`, `called_by`,
`calls_import`, `max_size`, `is_slot_of`, `in_vtable`, `slot_holds`, `slot_holds_in`, `equals` (two independent
derivations must give the same value), `range`, `aligned`, `returns_constant_of`, `is_constant_return`,
`vtable_size_at_least`, `registered_with` (PE: the class registration passes the type id with the factory), `co_called_with` (a resolved function calls the value and another id, directly or through a
direct callee), `is_tls_index` (PE: the TLS directory's index address), `within_tls_block` (PE: an offset inside the
thread-local template block).

## Families

Repeated patterns are templates, not rows. `command_class` gives per class its vtable (RTTI), factory
(`CCommandHelper<...>::CommandRegistrator::Create` symbol), "can do" and authorisation functions (through the
resolved slots) and type id. `command_op` gives per operation the constructor (`referrers` of the class vtable, or
of the diplomatic action class it builds), the typed resolver (the nth call of the authorisation function) and the
owner getter (the call right after the resolver). `image_vtable` gives every vtable of the layout image table.
Templates may carry `pins_if` and `anchors_if` (conditions `var`, `!var`, `var=value`).

**Contracts.** An id may carry `"contract": {"default": ..., "pe": ...}` (names in the schema): what calling or
using the value means on each image format. The result carries the contract of its build, and consumers refuse an
id whose contract is not the one they call (`engine.require_contract`; `gen_inproc.py` does so for the
authorisation slot and the type ids). The command resolvers are `object_or_null` on macOS and Linux and
`is_live_bool` on Windows; the owner getters are `owner_of_object`, the Windows control check
`sender_controls_check`.

The Windows build differs here. Its authorisation checks call a typed validity check (whether a handle is a live
object of the class: the generic handle lookup, then the runtime cast) where macOS and Linux call a resolver returning
the object, and a shared control check (`ref.owner_check`) where they call a per-class owner getter. So on Windows
the resolver is found by its two cast types among the calls of the check and of its direct callees, and is pinned
by those types and by its call of the runtime cast (`rt.dynamic_cast`); `cmd.<op>.owner` is not applicable and
`cmd.<op>.owner_check` (the shared check, called together with `ref.lookup`) takes its place.

The event window also differs on Windows: its per-frame update is a slot of the CUpdateable sub-object vtable
(`slot.event_window.update` is then an offset in `vt.CEventWindow@CUpdateable`), the close test is inlined into
it (`ev.close_test` is not applicable), and the "thread is forbidden to access gamestate" counter is reached as
`gs:[0x58][cap.forbid_tls_index] + cap.forbid_tls_block_offset` instead of through a thread-local accessor (macOS)
or an fs offset (Linux).

MSVC type descriptor names are derived from the Itanium spelling for plain and namespaced classes and for one-level
templates over plain classes (`8CListboxI18CSmoothListboxItem11CDeleteListE` is `.?AV?$CListbox@VCSmoothListboxItem@@VCDeleteList@@@@`).

Still refused on Windows 1.20.0.0, with the reason: 41 constructors (candidate counts differ from macOS; see the
proposals file of the Linux and Windows lanes) and `ev.option_test` (its checks are inlined). The four databases
that once were refused are found as the global the caller stores the new instance to right after calling the
database's constructor (`stored_after_construction`; on Linux it agrees with the string anchors), pinned by the
singleton assertion in the same function; the four type ids read from read-only constants are read through them and
pinned by the class registration that passes the same constant with the factory (`registered_with`, 83 of 85 type
ids; the others register through a data record).

`gen_ids.py` writes the member lists from `native/layouts` (keys, RTTI names, which source files use each key),
`inproc/core/cmd2.c` (operation to class) and an accepted table of the reference build (private input). What it
learns there is structural: a base path, a call position, a position among constructors with the population size, an
action class name, a size bound. It writes no address.

## Running

```
python3 scripts/bindings/resolve.py --binary <hoi4 Mach-O> --out native/bindings/builds --label 1.20.2.0 \
    [--accepted <previous accepted result or table>] [--stage2 "<hook command>"] [--stage2-ask 'cmd.*.resolver']
python3 scripts/bindings/diff.py native/bindings/builds/bindings-<old>.json native/bindings/builds/bindings-<new>.json
```

Exit codes: resolve 0 all pinned, 2 some not pinned, 3 id set invalid, 4 binary format not supported; diff 1 when a
slot, field or type id changed or an id was lost.

**Stage 2.** Ids that need code analysis go to a hook: the command (or `HOI4_BINDINGS_STAGE2`) runs as
`<command> request.json answer.json`. The request lists the binary, the ids not pinned after stage 1 (plus any
matching `--stage2-ask`) with their anchors and pins, and every pinned value. The answer is
`{"candidates": {"<id>": ["0x..."]}}`. Answers are one more anchor: they must agree with the stage-1 anchors and
pass the same pins in this tool. The hook in use is private (headless Ghidra; instruction fingerprints of the
reference build matched on the new build) and lives outside the repository. On the three builds held, no id needs it.

## Results on the builds held (9 Dec 2026)

| build | ids | pinned | accepted rows compared | disagree | stage 1 time |
|---|---|---|---|---|---|
| 1.20.1.0 (B8BF4554) | 875 | 875 | 665 (all addresses of the accepted table) + 83 type ids | 0 | about 5 s |
| 1.20.0.0 (ED135FE5) | 875 | 875 | 664 + 83 | 0 | about 5 s |
| 1.19.4.1 (DFA875A5) | 875 | 875 | 558 known (470 distinct addresses) + 83 | 0 | about 5 s |
| Windows 1.20.0.0 (PE 3A4878DC) | 953 | 838 (73 not applicable) | 164 keys of the Windows table + 80 type ids | 0 | about 8 s |
| Linux 1.20.0.0 (ELF 71806afa) | 953 | 827 (76 not applicable) | 212 layout keys of the Linux migration table + 83 type ids | 0 | about 4 s |

`diff.py` from 1.19.4.1 to 1.20.1.0 names one dangerous change: `slot.command.auth` 0x98 -> 0xa0. Type ids are the
same on all three builds.

## Runtime use (10 Dec 2026)

- The in-process module (`inproc/`) checks its own scans against the resolved ids of the running build:
  `scripts/bindings/gen_inproc.py` writes `inproc/core/bindings_gen.c` (per macOS build: `slot.command.auth` and every
  pinned `cmd.<class>.type_id`). The scanned authorisation slot and each scanned type id must equal it; an id that
  is unresolved for the build turns off what needs it (`binding_unresolved`), a different value too
  (`binding_disagrees`). `CSetGameSpeedCommand` joined `members/command_classes.json` for the stage-1 speed command.
- `scripts/macos_build_variant.py` refuses to generate a variant unless the build's result agrees with the map
  (`to_migration_map.py`, 0 disagree) and `gen_inproc.py --check` passes; `--binary` resolves the ids afresh.

## Limits

- Stage 1 reads Mach-O x86_64 images with plain on-disk pointers (LC_DYLD_INFO) and ELF64 x86-64 executables
  (RELATIVE relocations applied in memory, function starts from `.eh_frame_hdr`, symbol and import names given the
  Mach-O leading underscore) and PE32+ x64 (`scripts/bindings/pe.py`: `.pdata` function ranges, MSVC run-time type
  information in the `rtti` anchor and `rtti_at` pin). Chained-fixup Mach-O is refused with a clear error.
- On the Linux build 74 ids are not pinned: the in-process module's event and command-post chain (its first
  anchors are Mach-O strings), 44 command constructors (the constructor population differs from the macOS one, so
  `pick` fails closed), 6 command factories with several or no candidates, and one production key. The image ids
  the Linux runtime reads are all pinned.
- Static pins prove the place is what the id names. Whether the runtime uses it correctly is a live question: a
  newly resolved build still needs the read-only self tests before any command is posted.
- `pick` and `nth` parameters assume a recompile keeps relative order and call sequence; when the population or
  the call list changes, the id becomes ambiguous or fails a pin instead of resolving to something else.
- Field offsets inside game structures (the 5714 field keys of `native/layouts`) are not yet ids; they are still
  migrated by `scripts/macos_field_migrate.py`. Three SDL video device fields are ids, as the pattern for the rest.
