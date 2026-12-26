# Game versions

Hearts of Iron IV updates itself through Steam. This page says which game builds HOI4 Live Tools
can read, what happens when a patch lands, how a new build is brought up, and how the ways of
reading the game compare.

## Supported builds

**On Windows, 1.6.0 targets 1.20.3.0.bb4c (9926).** The four-part version alone cannot identify the
executable. Check the build and the platform archives listed in the [release](https://github.com/hoopsmc/HOI4-Live-Tools/releases/latest).
The Windows server can still use screen reads with an unfamiliar executable. The Linux reader must be
the game's parent, so start it with [the launcher](OWNED_LINUX_LAUNCHER.md).

| System | Game version | Build id | Native runtime (memory) | Python runtime (screen) |
|---|---|---|---|---|
| macOS | 1.19.4.1 (checksum f584) | Mach-O UUID `DFA875A5-25BA-35E0-9736-627F8A5C4396` | the canonical build: the sources hold its values; a runtime built straight from the sources reads it (not the released one) | any version, limited |
| Linux | 1.19.4.1 | GNU build ID `2265e6e7c1f527bf4b1f2c4b4ca3efd4371dc082` | no longer accepted (its table moved to 1.20.0.0) | not available |
| Windows | any other | | none (`unsupported_build`, see [Windows](#windows)) | screen reader, last tested on 1.20.3.0 |
| Windows | 1.20.3.0.bb4c (9926) | CodeView `C60CAB4693164102A5BD8CA6E25017611` | [Single-player reader](STATUS.md#platforms) | The desktop server controls the window. |
| Windows | 1.20.3.0.ffbb (earlier beta) | CodeView `A78299FB51744BA292BBCFA02B3513211` | Earlier test build. The current reader refuses this image. | Screen controls |
| Windows | 1.20.0.0 (checksum 0c4f) | CodeView `3A4878DC2F3A481EA5375E5943C5541C1` | vtables only (164 of 168); no attachment yet | supported |
| macOS | 1.20.0.0 (checksum 0c4f) | Mach-O UUID `ED135FE5-CDA8-38E8-8835-3F7381B79974` | its own runtime binary, generated from the migration map ([below](#macos-120-a-generated-runtime-per-build)); live self-check passed 24 Nov 2026 | |
| macOS | 1.20.1.0 (checksum 724a) | Mach-O UUID `B8BF4554-DC8D-3381-B277-9F4E6230CBA5` | its own runtime binary, generated from the 1.20.0.0 map: the same code in place (`game_migrate.py same-code`, [below](#a-rebuild-with-the-code-in-place)); live self-check passed 27 Nov 2026 (reads, input, save, in-process module) | |
| macOS | 1.20.2.0 (checksum 1ca0) | Mach-O UUID `AA9181B3-50A3-3503-86DE-218522A08B7A` | its own runtime binary, generated from the chained map `macos-DFA875A5-to-AA9181B3.json` (code moved; [HOI4_1_20_2_UPDATE.md](HOI4_1_20_2_UPDATE.md)); offline checks pass, the live self-check is pending | |
| macOS | 1.20.3.0 open beta (checksum e297) | Mach-O UUID `A7252CC4-F9B2-3529-9F4A-48228933AE29` | its own runtime binary, generated from the chained map `macos-DFA875A5-to-A7252CC4.json` (code moved, a new linker layout, a Metal renderer, TrueType fonts; [HOI4_1_20_3_UPDATE.md](HOI4_1_20_3_UPDATE.md)); offline checks pass with the same field evidence as 1.20.2 but one key; the runtime of 1.5.0 is built from this map and played its test wars and campaigns on this build | supported |
| Linux | 1.20.0.0 (checksum 0c4f) | GNU build ID `71806afa707a46fb72f0738a719c3f1c3f5e2e42` | no longer accepted; its table (generated and moved from 1.19.4.1) was checked live on 24 Nov 2026 and moved to 1.20.1.0 | not available |
| Linux | 1.20.1.0 (checksum 724a) | GNU build ID `8e7ff8b3de4402d28ada7f7c976e7464e1fbe458` | read by the releases up to 1.5.2; its table moved to 1.20.3.0 | not available |
| Linux | 1.20.3.0.ffbb (earlier beta) | GNU build ID `937d4e0e60e4c9a60a87c01c5341313459286e38` | Core reads checked on 24 December 2026. This record covers only the earlier beta. | not available |
| Windows | 1.20.1.0 (checksum 724a) | CodeView `BF781FCA70344BAC96568ED624D0FAE81` | vtables only (164 of 179), at the same addresses as 1.20.0.0; core game and army layouts read live on 1.20.0.0, not yet re-checked; no release attachment | supported |

`hoi4-live-native --supported-builds` prints the same list as JSON.

The optional in-game command module (`inproc/`, macOS only, off unless you start the game with it: [IN_GAME_MODULE.md](IN_GAME_MODULE.md))
has its own per-build field row in `inproc/core/caps.c` `FIELDS`. It covers macOS 1.19.4.1, 1.20.0.0
and 1.20.1.0. On any other build, or on Windows and Linux, every tool takes its mouse path. See
`inproc/README.md`.

## Why the native runtime is tied to builds

The native runtime reads the game's memory. Every read needs to know where an object lives
(image addresses: about 216 vtables, globals and functions the tools use) and where a value sits
inside it (field offsets: 617 keys in 282 classes for the management tools, plus the core reads of
the clock, research, focus, production, construction, armies and the interface tree). A patch
recompiles the game: all image addresses move, and field offsets move wherever Paradox added or
removed a member. Nothing in the game's files names these values, so each build needs a table.

The values of the canonical macOS build are the keys. A table for any other build maps every key
to that build's value (`native/layouts/<system>-<build id>.json`). Tables sit side by side, keyed by
build id, so a supported build keeps working while a new one is brought up.

## What happens when a patch lands

Today, on a build without a table, the native runtime refuses before attaching (`unsupported_build`)
and names the builds it reads and what works meanwhile: a newer HOI4 Live Tools release when one
exists, an earlier game version through Steam (Properties > Betas) when Paradox offers it, or the
Python server, which reads the screen and has no build check. It never reads with a guessed table.

Until a table for the new build ships, keep a copy of the supported game outside Steam's folder
(Steam only updates its own folder) and point HOI4 Live Tools at it with `game_dir` in
`config.json` or `HOI4_LIVE_GAME_DIR`. Launch that copy directly, with Steam closed.

## Bringing up a new build (maintainers)

Everything below reads the game files as data; nothing runs the game until the live check.

1. Identify the executable: `python3 scripts/game_migrate.py identify PATH/TO/hoi4` prints the
   system, build id, SHA-256 and the version from `launcher-settings.json`.
2. Map every key: `python3 scripts/game_migrate.py migrate NEW_EXE --canonical CANONICAL_MACHO`
   (needs `pip install capstone`). The matcher pairs functions across the two builds (RTTI vtables by
   class name, functions sharing a unique string, callee propagation, vtable slots), maps globals by
   the instructions that reference them, and maps field offsets by aligning the displacements that
   matched functions take on the object's register. It writes the table with a confidence per entry
   (`high`, `medium`, `filled` from neighbours that moved together, or `live`) and a coverage report
   that lists every unresolved key with its reason and, per source file, whether all its keys mapped.
   First run: about half an hour (both executables are disassembled and indexed once, then cached);
   later runs take minutes.
3. Static check (part of `migrate`, or `game_migrate.py check TABLE EXE --canonical CANONICAL`): every
   image entry lands in a section, a vtable entry is an RTTI vtable of the same class whose first slot
   is code, a function entry is a function start, a global stays in the same section as its key (not the
   GOT slot its users load it through), and field entries keep member order, alignment and a plausible
   size. A table with problems is not used.
4. Live check, about 30 minutes on a paused test game: read the clock, political power, a factory
   count, an army's division count, the research slots, the national focus and the interface tree
   through the native tools, save the game as text at the same moment, and compare with
   `python3 scripts/layout_selfcheck.py SAVE TAG MEMORY.json`. A module that disagrees with the save
   stays disabled. Then the live validation queue (`docs/dev/LIVE_VALIDATION_QUEUE.md`) is the regression
   suite for the tools.
5. With the same system's table for the previous build, `--previous TABLE` carries its values into
   classes whose mapped fields did not move, and its live-measured entries with them (confidence
   `carried` or `live`).
6. Unresolved keys get an owner hint (`scripts/data/xlayout-hints-*.json`) or a live entry with its
   evidence, and the table is regenerated.

`game_migrate.py refcheck` repeats the static check for every committed table whose executable is in
the private reference folder (`HOI4_REFERENCE_DIR`, default `~/.cache/hoi4-live/reference/<system>-<build id>/`).
Game executables are never committed; continuous integration runs the pipeline's tests on synthetic
executables only.

### Measured on a real update

The pipeline was run on the last real update (macOS 1.19.3 to 1.19.4.1, a minor version that moved
most layouts) and compared with the migration that had been done by hand and checked live:

| | Mapped | Agreeing with the hand migration where it has an answer |
|---|---|---|
| Image addresses | 213 of 216 (193 high, 20 medium) | 158 of 158 |
| Field offsets | 431 of 617 (70 %) | 42 of 42 |

The static check caught the only wrong entries of the first run (four globals mapped to their GOT
slots), and the matcher was fixed. The 186 unmapped field keys belong mostly to 51 classes with no
vtable or owner hint; per source file, 8 of 53 have every key. A tool whose key is missing refuses
that read (`layout_unmapped`); it never guesses. The hand migration of the same update took about
two working days plus live sessions.

The pipeline then ran on HOI4 1.20.0.0 (the "To The Bitter End" update) for Linux, from the
macOS 1.19.4.1 keys, with the Linux 1.19.4.1 table as the previous build (`--previous`):

| | Mapped | Notes |
|---|---|---|
| Image addresses | 212 of 216 (208 high, 4 medium) | every one moved (180 of 180 comparable entries), by about 0x7000 to 0x8000 |
| Field offsets | 389 of 617 from the matcher alone; 476 of 617 with the previous build's values carried into 47 classes whose mapped fields did not move | of 2,827 field entries both builds map, 2,821 are identical; 5 of the 6 others are the previous table's live corrections |

On macOS 1.20.0.0 (same system as the keys): image addresses 214 of 216 (213 high, 1 medium),
field offsets 503 of 617, and all 5,714 field entries the matcher wrote are unchanged.

So 1.20 moved the code and data, not the structures. The remaining keys are the ones the 1.19.4.1
table had from live measurement or owner hints for classes without a vtable. The static check also
found five static entries in the 1.19.4.1 Linux table that contradict its own live corrections
(unused by any tool); `migrate` now drops such entries.

A patch release (for example 1.19.4.1 to 1.19.4.2) moves every image address but usually few struct
members, as 1.20 shows.

## macOS 1.20: a generated runtime per build

The runtime's sources keep the macOS 1.19.4.1 values. A runtime for macOS 1.20.0.0 is generated from
them and the migration map, so both builds stay supported side by side and nothing is rewritten by hand:

    python3 scripts/macos_build_variant.py native/layouts/migrations/macos-DFA875A5-to-ED135FE5.json --out OUT
    (cd OUT/native && cargo build --release)

The generator copies the crate and replaces every production macOS image literal (vtables, globals,
functions, code addresses, strings and Objective-C ivar offsets in macOS code, and the canonical keys of
`variant.shared_key_files`) by the map's 1.20 value, and the build identity (Mach-O UUID, SHA-256 and
`builds::READER_BUILD`). Field offsets are not rewritten: the runtime reads them through the build's own layout
table (`native/layouts/macos-<build>.json`, `scripts/game_migrate.py migrate` against that build's binary; see
"Fields on other macOS builds" below). It accepts only entries of
confidence `high` or `medium`; an unresolved or `low` literal stops it, unless the map lists that file in
`variant.disabled` with a reason: then that literal becomes an address in `memory::DISABLED_BASE`, which
the Reader refuses as `layout_disabled` with the reason (also in `--supported-builds`), so the module
stops with a message instead of reading another build's address. `variant.not_image` lists the numbers in
the image range that are not addresses (pointer floors, a CPU type, field offsets). The report
(`--report`) lists every rewritten site with its old and new value, method and confidence.

For 1.20.0.0 the map covers all 681 sites: 675 high, 1 medium (an address quoted in a tool's
description text), 5 identity strings; no module is disabled. Every vtable the macOS code uses (254)
has the same slot count and slot functions in 1.20. Of the 53 literals first left unresolved, 13 were
resolved by aligned code or aligned RIP references and checked against the neighbouring delta
(`scripts/macos_resolve.py`); the other 40 are Linux ELF literals in Linux-only checks or plain numbers.
A unit test fails when a macOS address in `native/src` has no 1.20 entry.

### A rebuild with the code in place

A hotfix often recompiles the game without moving anything: 1.20.1.0 (Steam build 26921304, 26 Nov 2026)
differs from 1.20.0.0 in 376 bytes of 75 MB: the Mach-O UUID, the version and build-stamp strings, one
byte of constant data and the static initializer that stores the version hashes; the changes that
matter are in the game's script files (Romania and Hungary content, two compliance values). Check and
carry such a build in seconds instead of running `migrate`:

    python3 scripts/game_migrate.py same-code native/layouts/migrations/macos-DFA875A5-to-ED135FE5.json \
        PREV/hoi4.app/Contents/MacOS/hoi4 NEW/hoi4.app/Contents/MacOS/hoi4 \
        --out native/layouts/migrations/macos-DFA875A5-to-<NEW>.json \
        --table native/layouts/macos-<PREV>.json --table-out native/layouts/macos-<NEW>.json

It requires the same section layout and file size, finds every changed byte (a code change marks its
whole function, a string change its whole string) and refuses, listing them, when any image value of
the map lies in or reads from a changed byte; then run `migrate`. The map it writes names its base
(`same_code_of`), so an address added to the base later reaches the rebuild too. Then: add the build to
`native/src/builds.rs` `SUPPORTED`, the in-process module's field row (`inproc/core/caps.c` `FIELDS`,
keyed by UUID), generate and build the runtime with the new map (`macos_build_variant.py`), and run the
live self-check. On 1.20.1.0: an 8-second download (an APFS clone of the previous full copy, then
`steamcmd +app_update` into it fetched 18 KB), the check in under a second, the generated runtime in
about 15 minutes (tests and build); the live self-check is the rest.

### Adding a macOS game address

A new macOS literal in `native/src` needs its 1.20 value in the map, or the test above fails:

    xmap-venv/bin/python scripts/macos_resolve.py CANONICAL_MACHO HOI4_1_20_MACHO native/layouts/migrations/macos-DFA875A5-to-ED135FE5.json 0xADDRESS

prints the new value, method and confidence; add it to the map's `image` table (`high` only when two
signals agree: aligned code or references, and the neighbouring delta).

What the generator rewrites, and the leftover check:

- a literal in a macOS context (a macOS path, or an item named MACOS/Mac) in the image range;
- anywhere else, a literal that is an exact key of the map's `image` table (a canonical key passed
  through `xlayout::img`, a match arm comparing a rewritten layout value), unless it stands in an item
  named for another platform (LINUX, ELF, WINDOWS) or its file or `file:line` is listed in
  `variant.not_macos` with a reason;
- test code is skipped per item: `#[cfg(test)]` covers the item after it (and the files of a
  `#[cfg(test)] mod x;`), never the rest of the file. (Before this rule, one `#[cfg(test)] use` near the
  top of `own_focus.rs`, `launch/macos/focus/binding.rs` or `construction/mac_find.rs` hid every literal
  below it: the 1.20 focus reads failed with `invalid_focus_type`.)

After writing the copy the generator re-reads it and refuses (exit 1, copy removed) when any production
literal is still an old key. The same check runs on its own:

    python3 scripts/macos_build_variant.py MAP.json --verify OUT_DIR

Build scripts run it before cargo, so a variant with a 1.19.4.1 address left in production code never
compiles. Flag values and offsets that fall in the image range go in `variant.not_image`.

### Fields on other macOS builds

JV1b (11 Dec 2026): the 1.20.2 and beta maps carried every field as "unchanged" (`fields_default: identity`), but
on 1.20.2 several classes moved by 8 bytes (`CAirWing`, `CShip`, `CStrategicRegion`, `CSubUnitDefinition`,
`CEquipmentType`, `CEquipmentVariant`; the beta also `CInGameIdler` by 24 and `CNationalFocusView` by 144). The
1.20.2 runtime then read wings, fleets, regions and supply at the 1.19.4.1 offsets: lists came back empty and the
reads said nothing.

Now:

- **Runtime:** `xlayout::fld` on macOS returns the key on the key build (1.19.4.1) and otherwise reads the build's
  layout table (`macos_field`). An entry of confidence high or medium is *verified* (a function matched on the
  build's binary reads it). A key of a class whose mapped fields all kept their offsets is read as is (*class_unmoved*). A `filled` entry, a key of a class with no mapped field, or a key bracketed by two mapped
  neighbours with one delta is *unverified*: read, and noted. A key of a class that moved, with no such evidence,
  is *refused* (`unsupported_field`). A read whose answer holds an empty top-level list, and that went through an
  unverified or refused field, answers `unsupported_field` naming the fields, never `[]`.
- **Maps:** `fields` come from the build's layout table (`fields_default: table`); a key the table lacks is
  `unverified` with no value.
- **Check:** `scripts/macos_build_variant.py MAP --check` stops (exit 1) when:
  - the build's table is missing, names another build, or is not read by `xlayout.rs`;
  - the map's `fields` contradict the table;
  - the map says `identity`.

  The summary is `clean` only with nothing unverified, refused or estimated (a neighbour-delta image value that
  production code uses). Otherwise it prints `NOT CLEAN` with the keys per module. `--check` then exits 1 unless
  `--accept-unverified-fields` is given.
- **Test:** `xlayout::every_macos_build_reads_its_own_field_table` fails for a supported macOS build without its table.

### Planned: one binary for every build

The generated runtime is the small safe step. The runtime should instead choose the table when it
attaches, by the running build's UUID, so one binary reads every supported build:

1. `xlayout::img`/`fld` translate on macOS too: the table of the attached build (identity for 1.19.4.1,
   the migration map's `image` for 1.20), chosen by the UUID `platform::macos` already reads at attach.
2. The core layouts (`game`, `own_focus`, `construction`, `research`, `army`, `production_lines`,
   `gui_tree`, `launch/macos/units`) translate their image fields at first use per build, as
   `gui_tree` already does for Linux.
3. The remaining literals (about 250 sites outside `img()`: `base + 0x...` comparisons, match arms on
   vtables, Objective-C ivars, construction and Cocoa globals) go through `img()`; match arms compare
   the canonical key of the read vtable (the inverse table, exact entries only).
4. The macOS gate accepts any build in `builds::SUPPORTED` whose table ships; `DISABLED` becomes per
   build and per module, from the table's confidence.
5. `scripts/macos_build_variant.py` then becomes a check only (the map covers the sources).

## When the canonical build moves

The keys are the canonical macOS build's values, so when the macOS sources move to a new build
(their constants rewritten, as on every macOS update until the runtime selects tables by build),
every other system's table must be re-keyed. Each such move commits a migration map,
`native/layouts/migrations/macos-<from>-to-<to>.json`: for every image key and field key the old
value, the new value and the confidence, the literals no method resolved (`unresolved_image`), and
`fields_default: identity` when the structures did not move. One command applies it to a table:

    python3 scripts/game_migrate.py rekey native/layouts/linux-<build id>.json native/layouts/migrations/macos-DFA875A5-to-ED135FE5.json --write

With generated runtimes per macOS build (above) the canonical build no longer moves: the keys stay
the 1.19.4.1 values for good, as opaque names, and every new build on every system gets a table keyed
by them. No table is re-keyed for 1.20; the map and `rekey` stay for a table someone keyed otherwise.

## Planned: unknown builds on a user's machine

Not built yet. The design, so that patch day is a slower day instead of a broken one:

- The runtime identifies the build. With a shipped table it runs as today.
- Without one, it can make the table locally from the user's own executable (the mapping only reads
  the user's game file, takes minutes once the canonical reference data ships with the release),
  caches it, runs the static check, and enables only modules whose keys all mapped with high or
  medium confidence. Every other module refuses with a message naming what is unavailable.
- Each module proves itself once against the save before it is trusted (the live check above, made
  automatic at an autosave), and disables itself and records an issue if a later check disagrees.
- Each read falls back in order: memory (when its module is proven) -> the telemetry mod's output
  -> the newest save -> the screen. Every value carries its source and age, so the player knows
  how fresh it is.

What the runtime needs for this: the core reads (clock, research, focus, production, construction,
armies, units) still choose their macOS offsets by string ABI instead of by build; they must go
through the same per-build tables as the tool modules first.

## Ways to read the game

| Route | Coverage | Speed and freshness | Across patches | Across systems | Cost |
|---|---|---|---|---|---|
| Memory (native runtime) | everything the game holds, including the interface | microseconds, live | a table per build | one table per system and build | needs the system's permission: the task port on macOS (Developer Tools access), ptrace scope or same-user `process_vm_readv` on Linux, `OpenProcess` with read rights on Windows (no administrator rights for a process of the same user) |
| Telemetry mod (`hoi4live_telemetry`) | what game script can see: political power, stability, war support, manpower, factories, divisions, ships, planes, resources, equipment, research, focus, wars, states, events | daily or weekly lines in `game.log` | stable: game script changes rarely | identical on all three | changes the game checksum (no ironman achievements; in multiplayer every player needs the mod); cannot see the interface, positions of units or orders |
| Saves (`save_as_binary=no`) | the complete strategic state: countries, states, armies and divisions with templates and locations, air wings, ships, production, construction, research, focus, wars | parsing takes seconds to minutes; only as fresh as the last save | version-proof | identical on all three | text saves must be enabled; the binary format is not documented |
| Screen and OCR | what is visible | slow (a capture and recognition per read) | survives most patches; interface changes break it | per-system capture and OCR | needs screen-recording permission; misreads are possible |
| Code injected into the game | everything | fast | breaks every patch | per system | rejected: invasive, and the project never writes to the game's memory |

## Windows

The installed Python server starts `hoi4-live-native --windows-read PID CREATION_FILETIME EXE_PATH` for
the game window it found. The observer does not edit launcher settings, start or close the game, send input
or require Steam to exit. The separate developer launcher `--windows-serve` owns its game and still requires
Steam to be closed.

- The reader checks the user, elevation, exact process start time, executable, loaded image and single-player
  session. It requests query and synchronization rights, then read access for the supported image. It checks
  the session again after reading. A missing, changed or multiplayer session yields no game data.
- Identification: the PE CodeView GUID and age (`game_migrate.py identify` prints it) and the SHA-256 of the
  whole file. Any other executable is refused before a read right is asked for.
- For bb4c the Windows reader uses a new table of unique runtime types and reviewed fields.
  The flag array now uses 24-byte records. The reader checks the executable against
  `9b242be14c99d92ab30b23ecea3e0bc0eb6d60f1bf7ae8514dc1d7482215f1b1`.
- The earlier ffbb table came from `scripts/pe_match.py`, which compares the code of the Linux and the Windows
  executable of the same version: vtables by RTTI, functions by vtable slot, strings and call order, globals
  by the functions that share them, fields by the offsets paired functions take on the same object. Linux is
  the source because its strings have the size of MSVC's. `scripts/data/pe-links-1.20.3.0.json` names how the
  game reaches its main objects, so that every function that touches a country, a state or a production line
  counts, not only the virtual ones.
- For ffbb it placed 215 of 218 addresses and 1,968 of 3,342 fields, 227 of them read by hand in both executables, most from the constructors (`known` in that file). A member that breaks the common order of a class is dropped. Of 28 offsets known from other
  sources it finds 27 and leaves one open. A field it cannot place refuses with `layout_unmapped`.
- MSVC keeps the tail padding of a base class, so the first members of a derived class can sit 4 or 8 bytes
  later than on Linux and macOS.

For a new version, move the Linux table first, then run:

```bash
python scripts/pe_match.py LINUX_HOI4 HOI4_EXE --table native/layouts/linux-<build id>.json \
  --links scripts/data/pe-links-<version>.json --out-table windows.json --report report.json
```
- Input (`SendInput` to the owned window) and a launcher that starts the game without Steam, as
  in [Porting status](dev/PORTING_STATUS.md).
