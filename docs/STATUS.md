# Status

HOI4 Live Tools is **under active development**. This page says what is in the next pre-release (1.5.0-beta.1,
in preparation and not published yet; the latest published release is 1.4.2, see [Install](INSTALL.md)), what has been
tested live and what has not. Nothing here is a finished, accepted product.

## Platforms

| | macOS (Apple silicon) | Windows | Linux (x86_64) |
| --- | --- | --- | --- |
| Runtime | Native runtime (reads the game's memory) | Python server (reads the screen) | Native runtime |
| Tools | 196 ([reference](TOOL_REFERENCE.md)) | 52 ([reference](tools.md)) | the same 196 as macOS |
| Game build | 1.20.1.0 (checksum 724a) exactly | no build check; last live run on 1.19.4.2 | 1.20.1.0 (layout table) |
| Registered with MCP clients | yes: `hoi4-live-play` (native) and `hoi4-live` (Python) | yes: `hoi4-live` | not yet |
| `hoi4-live play` (a campaign from a plan) | yes | hands the campaign to the Python server | not yet: the runtime reads only a game its own launcher started |
| Mod testing | plays and reads a modded game; a campaign starts from a plan | the full toolkit: launch with mods, console, events, `error.log`, saves | no |
| In-game command module | experimental, single player ([details](IN_GAME_MODULE.md)) | no | no |

macOS is the platform everything is developed and tested on. The native runtime's Windows reader passed a first live
read check on 1.20.0.0; it cannot act yet and is not part of this release. On Linux the 1.20.1.0 table was generated
from the macOS build and the previous Linux table, and its reads were checked live on 1.20.0.0; no campaign has been
played on Linux on the current game version.

## What has been tested live (macOS, 1.20.1.0)

- **Reads**: the clock, the economy, research, focus, production, construction, armies, fronts, battles, fleets, air
  wings, diplomacy, intelligence, supply, weather and the interface tree, without pausing the game.
- **Actions by ordinary input**: most tool families, each verified from memory after the click.
- **In-game command module**: 24 command families passed their live tests (game speed, production, air, air wings,
  orders and battle plans, units, decisions, diplomacy, fleet and front holds, research, politics, construction,
  military industrial organisations, navy, doctrine, division moves, decryption, continuous focus, exercises,
  promotions and railways). 11 more (events, training, special projects, naval headquarters, raids, leaders,
  factions, occupation, general abilities and two further diplomacy and faction families) are built and not
  live-passed: they are used only when you ask for them explicitly.
- **Campaigns** (played live through the developer test setup, not yet through a fresh install end to end): Italy
  against Ethiopia was won repeatedly on 1.19.4.1. On 1.20.1.0, Germany's war on Poland from a 1939 save built by the
  tools ended in 19 and 26 days. The western campaign (the Low Countries and France) is not won yet, and no full
  1936-1945 campaign has been finished.

## Known gaps

- Tools marked "not live-tested" in the [tool reference](TOOL_REFERENCE.md) have passed only offline tests.
- Army headquarters (a DLC this project's test copy does not own) are not supported.
- A plain "attach and read" mode for mod tests on macOS, without a campaign plan, does not exist yet.
- The Windows Python server's console-based mod checks (`hoi4_smoke_namespace`, `hoi4_check_trigger`,
  `hoi4_check_focus`, `hoi4_sweep_loc`) were run live once, on 1.19.4.2.
- When Steam updates the game to a build the runtime has no table for, the native runtime refuses to attach until a
  release for that build ships ([Game versions](GAME_VERSIONS.md)).

The [changelog](../CHANGELOG.md) lists every change.
