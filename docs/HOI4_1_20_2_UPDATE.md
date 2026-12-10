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

## Still to do

The live check, run by the live engineer:
1. The module's capabilities against `resolve.py --accepted <run>/inproc-caps-AA9181B3-….json`: 0 disagree required.
2. The combined tools job.
3. Record the outcome here.

Until it passes, posting on 1.20.2 rests on the offline evidence above.
