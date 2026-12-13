# HOI4 1.20.2.0 (macOS) update record

Build: Operation Postern v1.20.2.0.25c1 (checksum 1ca0), Mach-O UUID `AA9181B3-50A3-3503-86DE-218522A08B7A`,
x86_64, SHA-256 `17bc7d020e25…`. Previous build: 1.20.1.0 (`B8BF4554`). Static migration on 10 Dec 2026, run
by `bridge-1209/MIGRATE-RUNBOOK.md`; no game was launched. The live check is still to do (below).

## What changed in the executable

- **Not the same code.** The file is 39 KB larger, and the section layout and code addresses moved, so
  `game_migrate.py same-code` refuses and the full route applies.
- **Binding ids** (`native/bindings/builds/bindings-AA9181B3-….json`): 1011 pinned, 88 not applicable,
  tools 183/183 supported. Against 1.20.1: moved 899, unchanged 111, lost 0, **CHANGED 1**.
  - The one change is `slot.command.auth`, 0xa0 → 0xa8: one virtual was inserted before it in every command class.
  - No runtime code holds the number. The module scans the slot and requires it to equal the resolved id
    (`inproc/core/bindings_gen.c`, regenerated).
  - Slots counted from it moved too. The typed_land tactic reader was the fixed +0xb8; it is now the auth
    slot + 0x18.
- **Authorisation hardened.** The idea and decision commands (`CAddIdeaCommand`, `CReplaceIdeaCommand`,
  `CSelectDecisionCommand`) now check the object inside the authorisation slot, after the usual
  `controls(tag, sender)`. The module's scan accepts the new form; 131 of 131 stage-2 types resolve.
- **Naval dominance scan.** It now counts only real calls into a function start: 1.20.2 has more stray e8 bytes
  before the record call. The resolved values are the same on every build.

## Layout table and map

- **Table** (`native/layouts/macos-AA9181B3-….json`, from `game_migrate.py migrate`):
  - 218 of 220 image keys and 515 of 651 field keys mapped; the static check passed.
  - `resolve.py --accepted`: 322 values agree, **0 disagree**.
- **Map** (`native/layouts/migrations/macos-DFA875A5-to-AA9181B3.json`), chained from the 1.20.0/1.20.1 map.
  Its 441 image values were carried by:
  - the binding ids pinned on both builds: 222, of which 218 were also given by the migrate table, all agreeing;
  - `macos_build_migrate.py`: 146;
  - `macos_resolve.py`: 53;
  - one section delta;
  - the neighbour delta: 19 values no production source uses (test fixtures).

  `macos_build_variant.py --check --binary`: bindings cross-check passed, 0 problems, nothing disabled.
- **Fields:** unchanged. No field binding moved.
- **Tag array root** (`inproc/core/caps.c`): 0x1037260d0, from the map (confidence medium).
- **Offline expectations:** `inproc/test_offline.sh` takes the 1.20.2 executable as a fifth argument. Its 50 moved
  addresses were each checked against the 1.20.1 value. ALL PASS on 1.19.4.1, 1.19.3, 1.20.0, 1.20.1 and 1.20.2.

## Game files our tools read

- **Hotkeys and interface:**
  - `keybinds/00_keybinds.txt` is unchanged.
  - Under `interface/`, only `ideas.gfx` changed: one new Romanian idea sprite.
- **Script files:** 68 files changed under `common/`. Every tool reads them at run time; no value is copied into the code.
- **Values the patch notes name** (checked in the files):
  - **Air detection:** `DETECT_CHANCE_FROM_NIGHT` -0.2 → -0.5.
  - **Strategic bombers:** air attack cut (for example 50 → 8, 100 → 18, 150 → 32) and air bombing lowered
    (30 → 25, 45 → 40, 60 → 55) in `x_plane_airframes.txt`. Plane module air attack raised in `00_plane_modules.txt`.
  - **Blitzkrieg level 2:** the German focus tree moves the Blitzkrieg modifier steps between focuses
    (`national_focus/germany.txt`). It is a focus effect read from the file, not a doctrine change.
  - **`threads=`:** a new command line argument (a string in the executable). Live Tools does not pass it.
  - **`MAX_AIR_WINGS_RELEASED_PER_UPDATE`** (new, 1) and `AIR_WING_UNDERSTRENGTH_RATIO_FOR_REQUESTS`: AI only.
  - **`max_strength_factor`:** a new sub-unit modifier, used by one armour technology.
  - **`building_level_target`:** a new AI strategy type.
  - **Fuel:** `FUEL_CONSUMPTION_MULT_REGULAR_FUEL_MODE` now rises with the fuel ratio up to `_HIGH` 1.5.

  No Live Tools source holds any of these values.

## Builds and binaries

- **Runtime binary:** one per game build. Each comes from its own map with `buildbin120.sh`, as for
  1.20.0 and 1.20.1.
- **In-process module:** one module serves every listed build; it carries a binding row per build.

## JV1b: struct fields (11 Dec 2026)

The live job JV1b (10 Dec, 23:45) failed with empty lists on 1.20.2: wings, fleets and task forces, air regions,
supply hubs and the invasion source. The cause: the map said every field was unchanged, but the build's own layout
table shows these moves, all +8:

| Class | Fields moved |
|---|---|
| `CAirWing` | 24 of 59 |
| `CShip` | 24 of 34 |
| `CStrategicRegion` | 14 of 23 |
| `CSubUnitDefinition` | 50 of 54 |
| `CEquipmentType` | 40 of 48 |
| `CEquipmentVariant` | 29 of 56 |

`CEquipmentDesignerView` moved by 96. For example, the wing name moved from `+0x938` to `+0x940`; a matched
CAirWing virtual function confirms it.

The runtime now reads fields through that table. A field without evidence is named, and an empty list read through
it answers `unsupported_field` (see GAME_VERSIONS.md, "Fields on other macOS builds"). The offline check reports
the build as not clean (keys per module) instead of "0 problems".

Fifteen keys the table had left open were settled from the binaries. The evidence is in the coverage file,
`disp_evidence`. It comes from functions with one fingerprint in both builds, counting only a register that, in the
same function, reads a moved field of the class at its new offset:

- **`CEquipmentVariant`:** +0x2d8 → +0x2e0 and +0x318 → +0x320.
- **Unchanged:** `CShip` +0x90 and 11 low `CSubUnitDefinition` fields.
- **`CAirWing` +0x320** (the wing's unit type) stays. It is +0x58 of the `CSubUnitDefinition` that the wing embeds
  at +0x2c8, below that object's moved part.

`macos_build_variant.py --check` now gives:

- **Problems:** 0.
- **Field keys:** 374 verified, 24 in classes that did not move, 251 unverified and 3 refused. The refused keys are
  `CSubUnitDefinition` +0x280, +0x288 and +0x2a0, used by `units.rs`.
- **Result:** `NOT CLEAN`.

## JV1d: the runtime read 1.19.4.1 offsets (11 Dec 2026)

JV1b and JV1c changed almost nothing live, and no read answered `unsupported_field`. The cause was in the
generator, not in the field table: `scripts/macos_build_variant.py` rewrites the key build's id to the target
build's id on every macOS line, and that included `xlayout::MACOS_KEY_BUILD`. The 1.20.2 runtime therefore took
itself for the key build. Every field read at its 1.19.4.1 offset (the ship name at +0x7d0 instead of +0x7d8,
hence `hoi4_fleets` "Invalid bounded short string"), nothing was noted, and the JV1c hop recorder stayed off.

- The generator never rewrites the line defining `MACOS_KEY_BUILD` (`KEY_LINE`). A test checks this on a fixture.
  A Rust test asserts the key build's id. Test code is not rewritten, so a runtime whose constant changed fails
  it.
- A filled table entry of a class none of whose mapped fields moved now reads like the rest of that class
  (`class_unmoved`). The check counts 115 unverified keys on 1.20.2 (was 252).
- CSubUnitDefinition +0x290 (5 votes) and +0x2a8 (13 votes) are unchanged on 1.20.2. The votes are
  class-proven: they come from registers that also read a moved field at its new offset. So weight, armor and
  piercing (+0x2a0, +0x280, +0x288) are carried (noted), no longer refused: 0 refused keys on 1.20.2.
- navair's settings read notes a failed module object read or a shape mismatch. An empty fleets, task_forces or
  wings list then answers `read_failed`, never `[]`.

## Pause gate and the start step after an in-session load

The pause toggle (idler slot +0x260) first calls a predicate on its idler member +0x670 and returns without
flipping when it answers true. The predicate's first test is the game state's "session started" byte +0x9b9. Its
other tests ask three window members (+0x218, +0x180, +0x248). The byte is set only by the start-game command's
execute (17CStartGameCommand, slot +0x58), through the idler's start slot +0x2a8. The module's direct load does not
run that command, so after it the byte stays 0 and the pause key stays dead. The module scans all of these (inproc
core/clock.c: scan_pause_gate, scan_start_step), names the holding gate in a refusal, and runs the start step after
its load only when the byte reads 0. Offline: all six builds resolve (1.20.3 holder +0x688). Live: not yet run.

## Module read-backs for army orders

units.leader reads the army's commander field (+0x88) back; army-group orders read each army's parent
(the scanned group parent field). A posted order that the module cannot read back says so
(`module_readback:false`); the MCP tool's own read-back decides. Final results at send time are handed over once in
the snapshot's orders section with `at_send:true`.

## War goals

The game's `common/wargoals/00_invasion.txt` wraps every type in one `wargoal_types = { ... }` block. The readers of
the war goal keys and their `expire` days now read inside that wrapper; before, every goal's `expire_days` was null and
the only key found was the wrapper itself. A war goal's attacker (+0x38), target (+0x3c) and type key (through +0x40)
match the game's history files on the clean starts: 1936 has none, and 1939 has Germany's one `take_state_focus` on
Poland. The diplomacy status lists that one goal in two arrays (0x68 and 0x80). A goal object listed twice is now
reported once with all its arrays and its `goal_id`. What each array means, and the timers, are still not established.

## Still to do

The live check, run by the live engineer:
1. The module's capabilities against `resolve.py --accepted <run>/inproc-caps-AA9181B3-….json`: 0 disagree required.
2. The combined tools job.
3. Record the outcome here.

Until it passes, posting on 1.20.2 rests on the offline evidence above.
