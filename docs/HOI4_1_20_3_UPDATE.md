# HOI4 1.20.3.0 open beta (macOS) update record

Build: Operation Postern v1.20.3.0.7728 (checksum e297), Mach-O UUID `A7252CC4-F9B2-3529-9F4A-48228933AE29`,
x86_64, SHA-256 `e8408873289e…`. Previous build: 1.20.2.0 (`AA9181B3`). Static migration on 10 Dec 2026, run
by the migration runbook; no game was launched. The live check is still to do (below).

## What changed in the executable

- **A new linker layout.** No `LC_DYLD_INFO`, no chained fixups, not PIE. Binds go through the classic external
  relocations (`LC_DYSYMTAB` extreloff/nextrel, `r_address` from the first writable segment): a pointer to a weak
  or exported symbol holds only its addend in the file. Every offline reader now applies them before reading
  (`scripts/bindings/macho.py`, `inproc/tools/scan_file.c`, `scripts/cross_platform_map.py` for `game_migrate.py`
  and `macos_resolve.py`, `scripts/macos_build_migrate.py`): 52738 pointers on this build, none on 1.20.2.
- **Code moved** again; the field layouts did not.
- **Renderer:** bgfx on Metal. The game creates its window with `SDL_WINDOW_METAL` in place of `SDL_WINDOW_OPENGL`
  (window creation at 0x102807710: METAL when the renderer is Metal, SHOWN or HIDDEN, FULLSCREEN_DESKTOP only in
  fullscreen). The input profile (`native/src/gui/macos.rs`) accepts exactly one graphics API, OpenGL or Metal,
  with the same shown, input-focused, windowed rule as before.

## Static results

- **Binding ids:** 1018 pinned, 89 not applicable, tools 184/184. Against 1.20.2.0: moved 905, unchanged 113,
  CHANGED 0, lost 0. The authorisation slot stays +0xa8.
- **Layout table** (`game_migrate.py migrate`): 218 of 220 image keys, 511 of 651 field keys (514 with the
  previous build), static check passed; `resolve.py --accepted`: 218 rows bound, 323 values agree, 0 disagree.
- **Migration map** `native/layouts/migrations/macos-DFA875A5-to-A7252CC4.json`, chained from the 1.20.2 map:
  441 image values, 333 high and 108 medium. 38 values that no matcher placed (test fixtures, unused values, and
  listener constants the runtime compares and refuses on a mismatch) take the neighbour delta.
  `macos_build_variant.py --check --binary`: bindings cross-check passed, 0 problems, nothing disabled.
- **Fields:** unchanged. **Tag array root:** 0x10387ad90 (the map, medium; the same +0x28 from the scanned tactic
  database as on 1.20.2).
- **Offline expectations:** `inproc/test_offline.sh` takes the beta executable as a sixth argument: the 1.20.2
  expectations with 51 moved addresses, each checked by the binding ids pinned on both builds, aligned code or one
  whole-body match. ALL PASS on all six builds.

## Struct fields (JV1b check, 11 Dec 2026)

This is the same field check that JV1b required for 1.20.2, run before any beta binary is built. The beta's own
layout table shows these moves:

| Class | Fields moved | By |
|---|---|---|
| `CInGameIdler` | 104 of 117 | 24 |
| `CNationalFocusView` | 29 of 70 | 144 |
| `CEquipmentDesignerView` | 108 of 115 | 96 |
| `CAirWing`, `CShip`, `CStrategicRegion`, `CSubUnitDefinition`, `CEquipmentType`, `CEquipmentVariant` | (as on 1.20.2) | 8 |

`CInGameIdler` reaches almost every tool, so a beta runtime that took fields as unchanged would have read nearly
everything at the wrong offset.

The runtime now reads the table: `xlayout::macos_field`, see GAME_VERSIONS.md, "Fields on other macOS builds". The
map's `fields` come from the table.

`macos_build_variant.py --check`:

- **Problems:** 0.
- **Field keys:** 369 verified, 24 in classes that did not move, 256 unverified and 3 refused. The refused keys are
  `CSubUnitDefinition` +0x280, +0x288 and +0x2a0, used by `units.rs`.
- **Result:** `NOT CLEAN`. An empty list read through an unverified field answers `unsupported_field`.
- **Estimates:** none of the 38 neighbour-delta image estimates is used by production code (`estimated_image` is
  empty).

## Builds and binaries

- **Runtime binary:** one per game build, from its own map with `buildbin120.sh` (map
  `macos-DFA875A5-to-A7252CC4.json`).
- **In-process module:** one module serves every listed build; it carries a binding row per build.

## Still to do

The live check, run by the live engineer:
1. The window profile on the Metal window (`hoi4_doctor` / a read-only input check at 1920x1080).
2. The module's capabilities against `resolve.py --accepted <run>/inproc-caps-A7252CC4-….json`: 0 disagree.
3. The combined tools job; record the outcome here.

Font pixels changed (TrueType through FreeType): any check that compares rendered text pixels needs new
references.
