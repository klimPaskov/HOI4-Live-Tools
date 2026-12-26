# Status

This page covers [HOI4 Live Tools 1.6.0](INSTALL.md) and the game records behind its platform support.

## Platforms

The 1.6.0 rollout starts with Windows. The table describes what each platform does when its archive
is available. On macOS and Linux, check the [release assets](https://github.com/hoopsmc/HOI4-Live-Tools/releases/latest)
before upgrading. The earlier beta has a separate [verification record](dev/PORTING_STATUS.md).

| | macOS (Apple silicon) | Windows | Linux (x86_64) |
| --- | --- | --- | --- |
| Runtime | Native runtime | Python server with native reads and screen controls | Native supervisor and reader |
| Tools | over 200 ([reference](TOOL_REFERENCE.md)) | [Windows tools](tools.md) | [Linux reads](OWNED_LINUX_LAUNCHER.md#test-your-mod) |
| Native game build | [macOS builds](GAME_VERSIONS.md) | 1.20.3.0.bb4c (9926) | [Linux builds](GAME_VERSIONS.md) |
| Registered with MCP clients | yes: `hoi4-live-play` (native) and `hoi4-live` (Python) | yes: `hoi4-live` | yes: `hoi4-live` |
| `hoi4-live play` (a campaign from a plan) | yes | hands the campaign to the Python server | not yet: the runtime reads only a game its own launcher started |
| Mod testing ([test mode](MOD_TESTING.md#switch-test-mode-on)) | console, effects, events, trigger checks, screenshots, logs and native reads | launcher playset, console, events, trigger and focus checks, localisation sweep, `error.log`, saves and native reads | launch with a playset, read open events, script flags, variables and state ownership |
| In-game command module | experimental, single player ([details](IN_GAME_MODULE.md)) | no | no |

On Windows and Linux, the native reader checks the game build and returns only the fields verified for that
system. Both platforms read the clock, player, national factory counts, political power, stability, war support,
division IDs and locations, research slot counts, completed technology IDs, open events and the factory
levels of owned states. Test mode lets you compare countries and check script flags and variables.
Linux also reads active and completed focuses, current research projects and technology levels.
Windows commander data is unavailable. Research time remaining, the full
focus list, balance of power, convoy detail and division experience are outside the verified contract.
See the [live verification record](dev/PORTING_STATUS.md) for what was compared.

## Windowed capture on macOS 1.20.3.0

The Python server read the map and its date in a 1920×1080 window on a Retina display. If the standard title bar
is the only part the game exposes to Accessibility, the server checks its controls against the resolution the game
wrote in the current `system.log`. Unverified bounds still prevent input and screen reads. For a process check
without a screen read, use `hoi4_status` with `look=false`.

In a 1.5.2 test on a Mac with an ISO keyboard, the Python server started Germany in 1936, saved on 1 January
and graphed six countries through March. After loading January and playing to February again, the graph used
the new February save and left March out. An independent count of buildings and production lines matched
all 30 country rows in the two CSV files.

## Windows mod testing on 1.20.3.0

On 23 December 2026 a mod test passed 59 of 60 steps, including launch, starting a game, an event, a mod window,
focus selection, saving, loading and telemetry. The briefing missed a mod message buried in the log. The repair
was verified against that log. The test used borderless mode, so it did not exercise the window-size warning.

## What has been tested live (macOS, 1.20.1.0)

- **Testing mode** (a development build of 1.5.0-beta.2, where it was the default; since 1.5.0 it is switched on):
  `hoi4_logs` (with `system_debug.log`), `hoi4_screenshot` (window and rectangle), `hoi4_console` with its reply
  image, `hoi4_eval_effect` (the effect read back from memory), `hoi4_fire_event` (an event opened and answered),
  `hoi4_check_trigger` (true, false, the failing condition named), and the run mark of a test tool used in a FAIR
  campaign. The fixes for what this testing found are in the release and not run in the game yet; the release build
  itself has not been run against the game.
- **Reads**: the clock, the economy, research, focus, production, construction, armies, fronts, battles, fleets, air
  wings, diplomacy, intelligence, supply, weather and the interface tree, without pausing the game.
- **Actions by ordinary input**: most tool families, each verified from memory after the click.
- **In-game command module**: 24 command families passed their live tests (game speed, production, air, air wings,
  orders and battle plans, units, decisions, diplomacy, fleet and front holds, research, politics, construction,
  military industrial organisations, navy, doctrine, division moves, decryption, continuous focus, exercises,
  promotions and railways). 11 more (events, training, special projects, naval headquarters, raids, leaders,
  factions, occupation, general abilities and two further diplomacy and faction families) are built and not
  live-passed: they are used only when you ask for them explicitly.
- **Campaigns** (played live; not yet run from a fresh install end to end): Italy
  against Ethiopia was won repeatedly on 1.19.4.1. On 1.20.1.0, Germany's war on Poland from a 1939 save built by the
  tools ended in 19 and 26 days. The western campaign (the Low Countries and France) is not won yet, and no full
  1936-1945 campaign has been finished.

The record by platform and game build, with the tools not yet verified live, is in
[What is verified live](dev/LIVE_VERIFICATION.md).

## Known gaps

- Tools marked "not live-tested" in the [tool reference](TOOL_REFERENCE.md) have passed only offline tests.
- Army headquarters (a DLC feature) are not supported.
- A testing session on macOS is started by hand (attach, then the runtime as the MCP server; see
  [Testing a mod](MOD_TESTING.md)); one command through the registered `hoi4-live-play` server does not exist yet.
- On macOS, mod checks run through `hoi4_test` (test plans, file and localisation sweeps; [Testing a mod](MOD_TESTING.md));
  `hoi4_check_focus` and the namespace smoke test exist only in the Windows Python server.
- The Windows Python server's play-mode default and its refusal of test tools in a campaign are unit-tested, not yet run
  in the game.
- The Windows Python server's console-based mod checks (`hoi4_smoke_namespace`, `hoi4_check_trigger`,
  `hoi4_check_focus`, `hoi4_sweep_loc`) were tested as a set on 1.19.4.2.
- When Steam updates the game to a build the runtime has no table for, the native runtime refuses to attach until a
  release for that build ships ([Game versions](GAME_VERSIONS.md)).

The [changelog](../CHANGELOG.md) lists every change.
