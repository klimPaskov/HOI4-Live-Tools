# Engine bindings resolver

The runtime reads a few hundred places inside the game executable: class vtables, functions, globals, vtable
slots, structure fields and command type ids. A game update moves all of them. This folder finds them again on any
build, from the executable alone, and says for each one whether it can be trusted.

Each place is a **binding id** with a stable name. The id files in `native/bindings/` never store an address. They
store **anchors**, which are ways to find the place: a class name in the run-time type information, a string the
function uses, the call order inside an already found function. They also store **pins**, which are independent
facts that must hold at the found place. An id is trusted (pinned) only when its anchors agree on one value and all
its pins hold. Anything else is reported and the tools that need it stay off on that build.

The resolver reads macOS (Mach-O), Linux (ELF) and Windows (PE) executables of x86-64. It only reads the file: it
never runs the game, never changes the file, and needs nothing but Python 3.9 or newer.

## Run it on a build

```
python3 scripts/bindings/resolve.py --binary <path to the game executable> --out native/bindings/builds --label <version>
```

This takes a few seconds. It writes two files:

- `bindings-<build id>.json`, with the value, verdict and evidence of every id;
- `report-<build id>.md`, which lists the tools that are supported on this build and the ids that hold others back.

The build id is the Mach-O UUID, the GNU build id, or the PDB GUID and age.

| Exit code | Meaning |
|---|---|
| 0 | Everything is pinned (or not applicable to this system). |
| 2 | Some ids are not pinned (see the report). |
| 3 | The id files themselves are inconsistent. |
| 4 | The executable format is not supported. |

## Compare two builds

```
python3 scripts/bindings/diff.py <older result.json> <newer result.json>
```

This lists which ids moved, which stayed and which were lost. When a slot number, field offset or type id changed,
the line is marked as dangerous: code that kept the old number would use the wrong place.

## Other tools

- `learn.py --binary <build> --value 0x...` proposes anchors for one place on a build where it is known. Add
  `--check-binary <other build>` to see which proposals also work on another build.
- `to_migration_map.py` turns a result into the migration map the macOS build generator reads. It can also check
  an existing map against the ids.
- `gen_ids.py` regenerates the generated member lists of the id families.

## Verdicts

| Verdict | Meaning |
|---|---|
| pinned | The anchors agree on one value and every pin holds. |
| unpinned | One value was found, but a pin failed or a dependency is not trusted. |
| ambiguous | Several candidates were found, or the anchors disagree. |
| missing | Nothing was found, or a dependency is missing. |
| not_applicable | The id exists only on other systems. |

## Tests

```
python3 -m unittest tests.test_bindings_resolver tests.test_bindings_elf tests.test_bindings_pe
```

The tests build small executables of each format inside the test. No game file is needed.

The full schema, every anchor and pin kind, and the limits are described in `docs/dev/BINDINGS.md`.
