# What is verified live, on which build

This is the current record of what has been run against the real game, by platform and game build. A tool or
command family counts as verified only when it was run against a running game and its result was read back (an
action from memory or the screen, a read against what the game shows). Offline tests do not count here.

For users, [Status](../STATUS.md) gives the short version. The per-tool marks ("not live-tested") are in the
[tool reference](../TOOL_REFERENCE.md); the in-game command module's families are listed in
[In-game command module](../IN_GAME_MODULE.md).

## By platform and build

| Platform | Game build | What was verified live |
| --- | --- | --- |
| macOS | 1.20.1.0 (checksum 724a) | the reads (clock, economy, research, focus, production, construction, armies, fronts, battles, fleets, air wings, diplomacy, intelligence, supply, weather, interface tree) without pausing; most action families by ordinary input, each read back from memory; testing mode (logs, screenshots, console, effects, events, trigger checks); 24 command families of the in-game module; Germany's war on Poland from a 1939 save |
| macOS | 1.19.4.1 (checksum f584) | the full tool count below; Italy against Ethiopia won repeatedly; the first two-year Germany run |
| macOS | 1.19.3 (checksum c01a) | the first memory layouts and the actions listed below as "live only on 1.19.3" |
| Linux | 1.19.4.1 | the native server's reads and actions under a virtual display ([log](LIVE_VERIFICATION_LINUX_1_19_4.md)) |
| Linux | 1.20.3.0 | the core reads of the native server on 24 December 2026, compared with the screen and two saves ([record](PORTING_STATUS.md#live-check-on-24-december-2026-12030)); no input, no campaign |
| Linux | 1.20.0.0 | the reads of the generated layout table; no campaign |
| Windows | 1.20.3.0 | On 25 December 2026 a second reader attached twice. Factory totals, script flags and variables matched the save. See the [Windows record](PORTING_STATUS.md#windows) for limits. On 24 December 2026 the native reader in a game it launched matched the date, player, pause, speed, national factories, projects, political power, stability, war support, division count and research slot count. On 23 December the Python server passed 59 of 60 mod-test steps. The remaining briefing fix was checked against that run's log. |
| Windows | 1.20.0.0 | a first read check of the native runtime's Windows reader; it cannot act yet |
| Windows | 1.19.4.2 | the Python server's tools, including the console-based mod checks once |

## Tool proof state on macOS 1.19.4.1

Counted from the action receipts and read replies of every recorded run on 1.19.4.1, over the 181 tools registered
at the time (tools added since are marked in the tool reference).

| Proof state | Player tools | Diagnostic tools |
| --- | ---: | ---: |
| a verified receipt or an answered read on 1.19.4.1 | 124 | 2 |
| verified in the first week on 1.19.4.1 only, not in later runs | 12 | 3 |
| live only on 1.19.3 | 6 | 0 |
| tried, never succeeded | 7 | 4 |
| never run | 5 | 18 |

- Live, but failing more often than working at that count: `hoi4_operative_assign`, `hoi4_operation_start`,
  `hoi4_agency_upgrade`, `hoi4_general_trait`, `hoi4_template_create`, `hoi4_doctrine_adopt` (the special-forces
  folder), `hoi4_army_area_defense`, `hoi4_army_halt`, `hoi4_design_create`, `hoi4_save`, `hoi4_research_start` and
  `hoi4_event_choose` (mostly argument faults, eased since).
- Tried, never succeeded: `hoi4_mio_policy`, `hoi4_mio_design_team`, `hoi4_faction_create`, `hoi4_faction_leave`,
  `hoi4_naval_invasion`, `hoi4_trade_set` (refused while automatic import is on, by design), `hoi4_deploy_locations`.
- Never run: `hoi4_faction_invite_accept`, `hoi4_fleet_balance`, `hoi4_fleet_delete`, `hoi4_peace_options` (with a
  conference open), `hoi4_template_delete`.
- Live only on 1.19.3: `hoi4_air_hold`, `hoi4_air_wing_merge`, `hoi4_design_obsolete`,
  `hoi4_special_project_recruit`, `hoi4_special_project_stop`, `hoi4_special_project_unassign`.

The first check after the move to 1.19.4.1 verified, with a receipt and a memory read-back: research, construction,
production lines, designs set to production, trade and automatic import; focuses, decisions and events; training,
army creation and assignment, commanders, fronts and template creation and editing; air missions, rebasing, wing
creation, splitting and disbanding; fleet regions, missions, splits, merges, reserve and admirals; special project
assignment and ship designs. Merging task forces that sit in different ports is split by the game into a detached
task force. On macOS, `hoi4_research_nodes` refuses with `capability_unavailable` (it is a Linux tool).

## Not yet verified live

- The peace conference: no conference was arranged while the peace tools were tested, so `hoi4_peace_take` and
  `hoi4_peace_options` report `validated:false`. Their route (the demand kind, a click on the state, Submit Demands,
  Confirm and Exit) was recorded by hand on 1.19.3 with Luxembourg.
- In-game module families that are built but not live-passed (events, training, special projects, naval
  headquarters, raids, leaders, factions, occupation, general abilities and two further diplomacy and faction
  families), and the paradrop and volunteer commands: they run only when asked for explicitly
  (`HOI4_BACKEND=inprocess`). Naval headquarters cannot be tested yet: the command is found, but no read gives a
  headquarters' address.
- The per-region enemy air superiority value (the game's routine and fields are found; the owner object is not
  confirmed), and the air-coverage estimate against the game's own "Coverage in this region".
- The executor's bulk paths other than production chords and air base selection.
- Multiplayer: every in-game command refuses outside single player.
- Per-wing air aggressiveness, day/night and reinforcement preference: no memory field found.
