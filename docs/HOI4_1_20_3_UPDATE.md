# HOI4 1.20.3.0 open beta (macOS) update record

Build: Operation Postern v1.20.3.0.7728 (checksum e297), Mach-O UUID `A7252CC4-F9B2-3529-9F4A-48228933AE29`,
x86_64, SHA-256 `e8408873289e…`. Previous build: 1.20.2.0 (`AA9181B3`). Static migration run by the migration
runbook, completed offline to the 1.20.2 state; no game was launched. The live check is still to do (below).

## What changed in the executable

- **A new linker layout.** No `LC_DYLD_INFO`, no chained fixups, not PIE. Binds go through the classic external
  relocations (`LC_DYSYMTAB` extreloff/nextrel, `r_address` from the first writable segment): a pointer to a weak
  or exported symbol holds only its addend in the file. Every offline reader now applies them before reading
  (`scripts/bindings/macho.py`, `inproc/tools/scan_file.c`, `scripts/cross_platform_map.py` for `game_migrate.py`
  and `macos_resolve.py`, `scripts/macos_build_migrate.py`): 52738 pointers on this build, none on 1.20.2.
- **Code moved** again, and some field layouts moved against 1.20.2: `CInGameIdler` by 24 (103 fields),
  `CNationalFocusView` by 144 (29 fields). The other classes the runtime reads kept their 1.20.2 offsets.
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
- **Fields:** see below. **Tag array root:** 0x10387ad90 (the map, medium; the same +0x28 from the scanned tactic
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

## Fields settled from 1.20.2

`scripts/macos_field_chain.py` asks the beta binary, for every field key the runtime reads, which offset it uses where
1.20.2's table holds a verified value. The tool votes only through functions whose instruction shape is unique in
both builds. A vote counts through a register proven to hold the class, or in a function that also reads another
high field of the class. Indirect calls are virtual slots and never vote. It settled 12 of 13 keys with no
dissenting vote:

- **`CSubUnitDefinition`:** +0x268, +0x270, +0x280→0x288, +0x288→0x290, +0x2a0→0x2a8, +0x300→0x308, +0x568→0x570
  and +0x56c→0x574, the same as 1.20.2.
- **`CEquipmentVariant`:** +0x2d8 and +0x318→0x320.
- **`CNationalFocusView`:** zoom +0x2e34→0x2ec4. Two class-proven votes; three focus-view functions also align at
  ratio 1.00.
- **`CTradeOfferWindow`:** +0xd60.

The coverage file's `disp_evidence` records each vote. One key stays open: `CInGameIdler` +0x540 (the selection
size, read +0x558 as filled). No uniquely paired function reads it through an idler register.

`macos_build_variant.py --check` against the 1.20.3 map:

- **Problems:** 0. No image estimate is used.
- **Field keys:** 380 verified, 182 in classes that did not move, 92 unverified and 0 refused.
- **1.20.2 for comparison:** 400 verified, 163 unmoved, 91 unverified and 0 refused.

Division experience (CArmy +0x3c8 battalions, +0x428 summed experience) is proven by the binary:

- The tooltip twin `0x10008c680` aligns with 1.20.2's `0x10008d660` at ratio 1.00.
- The battalion sum `0x10009bba0` has the same body and the same 27 callers through +0x3c8.

The reader now accepts this build. `scripts/macos_disp_match.py --func` no longer pairs a function whose shape is
shared: it had paired that helper with another list's.

## Game files our tools read

- **Hotkeys and interface:**
  - `keybinds/00_keybinds.txt` is unchanged, and no `interface/*.gui` changed.
  - Only the font sprites (`fonts.gfx`, `core.gfx` and others) changed.
- **Fonts:** `gfx/fonts` holds no bitmap font (`*.fnt`) any more; text is TrueType.
  - The legacy Python glyph matcher (`hoi4_live/perception/glyphs.py`) now raises `capability_unavailable` naming
    that cause when a read needs it.
  - The reads that use it: the top-bar fallback (`hoi4_screen`, the political power read), the army card count
    fallback, the decisions cost (glyphs first) and the production factory count.
  - OCR and the memory tools are unaffected.
- **Script files:**
  - Defines: `AIR_WING_UNDERSTRENGTH_RATIO_FOR_REQUESTS` removed; `ORDER_ASSIGNMENT_DISTANCE_FACTOR` 2.0 → 5.0
    (AI only).
  - Italy's AI strategy, the Romanian focus tree and events, and the faction localisation changed.
  - No history or map file changed, and no Live Tools source holds these values.

## Builds and binaries

- **Runtime binary:** one per game build, from its own map with `buildbin120.sh` (map
  `macos-DFA875A5-to-A7252CC4.json`).
- **In-process module:** one module serves every listed build; it carries a binding row per build.

## Still to do

The live check, on the preserved copy (below), read-only first, as the ordered list in the migration handover.

1. **Module attach and hello:** on the non-PIE Metal build, with slide 0.
2. **The pause gate:**
   - holder +0x688;
   - members +0x218, +0x180 and +0x248;
   - the start step after a load.
3. **The settled fields against the game:**
   - the 12 settled fields by value, and the open idler +0x558 after a box selection;
   - division experience.
4. **The window profile and capture:** on the Metal window at 1920x1080.
5. **The module's capabilities:** checked against `resolve.py --accepted`, with 0 disagree.
6. **One tool per family.**
7. **A ten-day hosted-core bed.**

Record the outcome here. Font pixels changed (TrueType through FreeType): any check that compares rendered text
pixels needs new references.

Linux and Windows 1.20.3 have not been migrated. Each needs, from its own executable:

- the binding ids;
- `game_migrate.py migrate`;
- a migration map and field evidence;
- the window profile for its renderer.
