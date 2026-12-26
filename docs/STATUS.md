# Status

This page covers [HOI4 Live Tools 1.6.0](INSTALL.md) and the game records behind its platform support.

## Platforms

1.6.0 comes for Windows, macOS and Linux. All three read one game build, the current open beta
1.20.3.0.bb4c (9926). The native reader refuses every other build with a message
([Game versions](GAME_VERSIONS.md)). On Windows, the clock and state tools then use their other sources.

| | macOS (Apple silicon) | Windows | Linux (x86_64) |
| --- | --- | --- | --- |
| Runtime | Native runtime | Python server with native reads and screen controls | Native supervisor and reader |
| Tools | over 200 ([reference](TOOL_REFERENCE.md)) | [Windows tools](tools.md) | [Linux reads](OWNED_LINUX_LAUNCHER.md#test-your-mod) |
| Native game build | 1.20.3.0.bb4c (9926) | 1.20.3.0.bb4c (9926) | 1.20.3.0.bb4c (9926) |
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

## macOS

Reads, orders, saving and reloading were checked in the running game on 9926: the clock, research, national
focus, construction, equipment production, training, agency creation, armies, movement and battle plans, air,
fleets and decisions. Saving stops when the game loses input focus, so keep the game window in front while it saves.

### Limits on macOS

These limits affect the named windows or fields on 9926. Other ways to give the same order stay available.

- `occupation` omits extra resistance and the state it comes from. State totals stay visible.
  `occupation_law` cannot use the occupied territories panel.
- `politics_options` and `politics_choose` cannot use the advisor button.
- `diplomacy` and `diplomacy_act` cannot read action dialogs or scroll the state list. `diplomacy_state` works.
- `events` lists events, but `event_choose` cannot find the option buttons.
- `doctrine_adopt` cannot use the chooser. `doctrines` lists doctrines.
- `design_*` and `production_*` cannot read draft variants or the equipment picker. Adding production lines works.
- `fleet_create`, `fleet_split` and `navy_ui` cannot check typed names.
- `air_wing_*` cannot read the wing popup. Splitting wings works through the in-game module.
- `train` and `deploy_locations` cannot read template rows in the recruitment panel. Queuing training works
  through the in-game module.
- `special_projects_panel`, `special_project_assign` and `special_project_recruit` cannot use the project and
  scientist pickers. `special_projects` shows facilities and scientists.
- `state_slots` cannot read slot templates.
- `construction_*` cannot use Find, place buildings on the map or clear the selection by clicking. `army_move`
  works without Find.

On a Retina display the Python server reads the map and its date in a 1920x1080 window. If the standard title bar
is the only part the game exposes to Accessibility, the server checks its controls against the resolution the game
wrote in the current `system.log`. Without verified bounds it sends no input and reads no screen. For a process
check without a screen read, use `hoi4_status` with `look=false`.

## Windows

The native reader is new in 1.6.0. The server also learns the hotkeys of your playset and keyboard profile
([test shortcuts](MOD_TESTING.md#test-shortcuts)).

## Known gaps

- Army headquarters (a DLC feature) are not supported.
- A testing session on macOS is started by hand (attach, then the runtime as the MCP server, see
  [Testing a mod](MOD_TESTING.md)).
- On macOS, mod checks run through `hoi4_test` (test plans, file and localisation sweeps,
  [Testing a mod](MOD_TESTING.md)). `hoi4_check_focus` and the namespace smoke test exist only in the Windows
  Python server.
- No full 1936-1945 campaign has been finished.

The [changelog](../CHANGELOG.md) lists every change.
