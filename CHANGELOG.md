# Changelog

## 1.6.0 - 2026-12-26

HOI4 Live Tools 1.6.0 comes for Windows, macOS and Linux. It reads one game build on all three, the current
open beta **1.20.3.0.bb4c (9926)**. The native reader refuses every other build with a message. On Windows, the clock and state tools then use their other sources.

### Windows: read the running game

Start a single-player game as usual. On x86_64 Windows, the installer puts a new native reader beside the
desktop server. The server reads the game directly and uses the keyboard and mouse for actions. If you have
1.5.2, run the Windows installer again.

- Ask for the player, date, pause state, speed, factory counts, political power, stability, war support,
  division count or number of research slots. The server labels the source of each observation.
- In test mode you can compare countries and read script flags and variables. Ask for
  `hoi4_memory {"query":"events"}` while an event is open to see its text and choices.
- A change during a read can make the reader refuse a sample. The clock and state tools then use their other
  sources. A direct native query explains a refusal.
- A private Windows installation with `--home` keeps its command shortcut in that home.
- The updater checks both downloads and starts the reader before replacing any installed package. If the
  desktop server fails to start during verification, the installer restores the previous packages.

### Windows: learned hotkeys

The desktop server looks up shortcuts in your active playset and keyboard profile. It checks the result before
it remembers a key. Test runs can assign unused keys in a private profile.

### macOS: the current open beta

The macOS runtime now reads 1.20.3.0.bb4c (9926). Reads, orders, saving and reloading were checked in the
running game. Some windows and fields are not available on this build yet:
[limits on macOS](docs/STATUS.md#limits-on-macos).

### Linux

On Linux, 1.6.0 reads the same build, 9926. Start the game with `hoi4-live start`.

## 1.5.2 - 2026-12-25

The Windows Python server can now graph your test run. This release also fixes problems with loading saves,
reading logs and testing mods on game 1.20.3.0. The native runtimes for macOS and Linux only change version number.

### New: an industry graph of your test run

- Ask your agent for an industry graph of the countries you care about, for example Germany, Britain and a country of
  your mod. One call of `hoi4_economy_graph` gives a picture (PNG, 1920x1080) and a table (CSV).
- The graph counts factories in owned states. You can show the total, civilian factories, military factories or dockyards.
  The game's own count can differ because of trade or subjects. The graph and table label IC as an uncalibrated estimate.
- The game keeps only a few autosaves. While the server runs in test mode it notes the numbers of each new save, so the
  graph covers the whole run. Months without a save are named and dashed. Your saves are only read, never changed.
- Each line tracks one game. The graph uses save dates and write times to infer reloads within that game.
- You need test mode, and `save_as_binary=no` and `autosave="MONTHLY"` in the game's `settings.txt`.
  [How to use it](https://github.com/hoopsmc/HOI4-Live-Tools/blob/v1.5.2/docs/LEGACY_WINDOWS_USAGE.md#industry-graph-of-several-countries).

### Repaired

- **Test mode.** The documentation said that the server starts in testing mode. It starts in play mode, which refuses the
  console, events and the other test tools. The documentation and the refusal now
  [show how to switch test mode on](https://github.com/hoopsmc/HOI4-Live-Tools/blob/v1.5.2/docs/MOD_TESTING.md#switch-test-mode-on),
  with the entries for Claude Code and Codex on Windows. A `config.json` written by PowerShell is read too.
- **Updating** no longer empties the `env` entry you set for the server in Claude Code or Codex, which switched test mode
  off. **Upgrading from 1.5.1? Run the install command again.** The 1.5.1 `hoi4-live update` command
  can remove `HOI4_TEST_MODE` from your Claude Code and Codex settings. The new installer preserves it.
- **Errors while the game starts.** The log mark `launch` is now set before the game starts, so `hoi4_logs` and the check
  for map errors include what was written before the window appears.
- **Separate user folder on Windows.** `hoi4_launch` goes by `gameDataPath` in `launcher-settings.json`. The Windows game
  ignored a `-userdir=` argument, so a launch could pass although the game used another folder.
- **Numbers from your mod's log.** `python -m hoi4_live.analytics modlog` reads lines that script writes with `log =`.
  Before, it stored nothing for them and reported no error. A log that gives no value now says why. A map for the factory
  counts of the companion telemetry mod is included: `--map hoi4live_factories`.
- **IC Graphs data.** `report`, `metrics`, `series`, `events`, `compare`, `anomalies`, `export-csv` and `evidence` of
  `python -m hoi4_live.analytics` take `--omni`, so what `icg-import` stored can be shown.
- **Focus and advisor choices.** The Python planner counted some army experience, training and combat
  bonuses twice. It now uses the general weights only when the specific model cannot price a bonus.
- **Game time.** The Python server now uses the game's 365-day year for time steps, save dates and campaign
  deadlines. A step from 2 February to 2 March 1936 takes 672 hours. The old report added a day.
- **Mac keyboards.** If the console stays closed, the Python server tries the other key position used by ISO
  and ANSI keyboards. It uses the same key to close the console. Custom bindings stay unchanged.
- **Windowed play on macOS.** The Python server can read the game when the window exposes only its title bar.
  It checks the current game resolution against the window controls before capturing the screen.
  A process-only status check still works if the server cannot verify the window bounds.
- **Loading another campaign.** The server clears the previous player's identity and telemetry.
  If a save cannot identify the new player, a map request for the capital asks for a target.
- **Mac log messages.** Briefings also recognize script messages with a single date and no source file.

### Windows on game 1.20.3.0

- Telemetry, state, briefing notes, test plans and the log importer read the repeated time and date in new logs
  and the source file in older logs.
- The focus selector recognises an empty button even when text recognition adds punctuation.
- If Windows reads no text on the main menu, the server retries once at 1.5×. This can happen when the
  pointer rests on Subscribe.
- The load dialog moves the pointer out of the list so a tooltip cannot cover a save name. The server reads
  enlarged rows and checks names against the save folder.
- The map can find a capital before the first save, using the player's country and its history file.
- Text searches can match a title split into two widely spaced parts on the same row.
- The launcher and doctor warn when the title bar pushes the game off the screen. Capture moves the title bar
  out of the way. Borderless mode avoids the problem.
- The briefing finds mod messages behind weeks of telemetry and leaves out trigger checks.

### Tested builds and limits

- A Windows mod test on 23 December passed 59 of 60 steps on 1.20.3.0. The briefing fix for the remaining step
  was checked against that run's log.
- On Windows, the graph kept two 1936 games separate and read four plain-text saves from game 1.20.3.0.
  Germany's opening counts matched the game log and an independent count of the buildings in the save.
- On macOS, the graph read three 1936 saves and two 1939 saves from 1.20.3.0. An independent count
  of all 1,081 states in each save matched the graph's figures.
- The native runtime reads 1.20.3.0 on Apple silicon and 1.20.1.0 on Linux x86_64.
  [Status](https://github.com/hoopsmc/HOI4-Live-Tools/blob/v1.5.2/docs/STATUS.md) lists the tools still awaiting live tests.

## 1.5.1 - 2026-12-23

The code of 1.5.0 unchanged. Only the developer name in the licence files and package data, the repository links and two
outdated documentation lines (which release is the stable one) differ. Supported game builds and known limits: see 1.5.0.

## 1.5.0 - 2026-12-20

Supported game builds: Windows (Python server) reads HOI4 1.20.3.0 (unit-tested, not yet confirmed in a live check). macOS: the native runtime reads HOI4 1.20.3.0, build A7252CC4, only. Linux: the native runtime reads 1.20.1.0 only (its layout table has no 1.20.2 or 1.20.3 entry).

Known limits:
- The macOS native runtime reads only HOI4 1.20.3.0 build A7252CC4; other builds answer `unsupported_build`.
- No naval landing or paradrop has been shown in a game: an invasion order is accepted, no landing has launched.
- Poland is not taken within 14 days in test wars (about seven weeks in the recorded campaign).
- The planner is experimental.
- The Windows Python server on game 1.20.3.0 is unit-tested and not yet confirmed in a live check.

- Number reading on game 1.20.3.0 and later: the game no longer ships `.fnt` bitmap fonts, so the top bar, army, decision and production numbers were not read. The glyph templates are now built from the game's own `truetypefont` blocks (`interface/*.gfx`) and the font files listed in `gfx/fonts/truetype_fonts.font`; a `.fnt` is still used first when it exists (1.20.2 and earlier). Unit-tested on invented definitions and rendered text; not yet checked in the game.

- The analytics store is read, not only written:
  - The post-mortem compares the run's own series (factories by kind, divisions, stability, war support) with
    the plan's checkpoints and the AI baseline file. It writes where the run was behind, by how much, and from
    when to FINDINGS.json and POSTMORTEM.md. It also writes the run's military and naval IC per day as an
    IC Graphs file (`icgraphs.txt`).
  - The lookback digest has a section on the measures earlier runs were behind on.
  - The stage packet carries the run's own factory, military IC and division series by month, and its
    shortfalls so far.
  - Each read is counted in `RUN/analytics_reads.jsonl`.
- Lessons are admitted by measurement:
  - The monitor measures the classes the executor does not gauge: an order on the issue's subject passed and the
    issue was resolved within three game days counts as improved; still there after three days, or lost, counts
    as not improved.
  - The executor's measure of a missed checkpoint reads its conditions not yet holding, and that of an army
    outside its group's front reads its divisions. A step whose issue the monitor closed is judged by the
    monitor's closing word. Before, both classes could never show an improvement.
  - `issues_open.json` carries each issue's numbers (the executor's gauges read nothing without them) and the
    latest closes.
  - Every lesson names the issue class it is about, the seeded rules included.
  - A refusal repeated unchanged in one run is kept in that run's folder (`run-learned/`), not in the learned
    store.

- Learning reaches the next plan:
  - Lookback ledger. `RUN/lookback.md` is one page per country built from the earlier runs. It holds:
    - what worked and what failed, by measured effect, and what the game did;
    - the post-mortem findings and the measured tool gaps;
    - the lessons admitted only when their effect was measured;
    - the owner's corrections as general principles.

    The strategist reads it before planning. The stage writer gets it, with the war values, in every re-planning
    request.
  - One "are we winning" value per war, from what the player sees. The monitor writes it to `RUN/war_value.jsonl`
    every game day. The analytics store keeps it as `war.value`, the post-mortem reports it, and every war-lane
    escalation carries it. A war below 0 raises `war_losing`; it is told at the onset and again only when the
    value enters a new 0.1 band.
- The monitor's escalation stream tells an own state held by the enemy the game day it is seen, first among the
  escalations of that read; the others follow by severity. Before, the packet waited for the issue's 7-day deadline
  and queued behind older issues. It is sent again only when its facts change (who holds the state, how many own
  states are lost, its severity), never by the calendar. Each lost state gets its own escalation; before, a second
  state lost within two weeks of the first got none.
- A plan that starts from a save is checked against the save. Before, several checks assumed the 1936/1939
  bookmark or a peace-time start:
  - validate_plan reads `_validator.start_snapshot` as the lint does. The save's templates, divisions, fleets
    and researched techs are the start, not the history file's order of battle.
  - force.exercise and force.regular ask for the 80-day exercise lead only when the plan has those days. A save
    with fewer days gives a warning when the plan does not exercise from its first day; the divisions'
    experience level is not read.
  - production.balance counts stock beyond the divisions' shortfall against losses. Before, it was discarded.
  - war.operation_timing accepts preparation from the plan's first day when the save leaves fewer than 30 days.
  - conquest.vp_selection keeps a target that names the pocket it closes (`vp_targets[].closes_pocket`).
  - army.width_terrain names the missing read: the army experience pool, a new start snapshot field.
  - The schema has `war.why`.
- `hoi4_launch` refuses to start (or restart) the game, on every OS, when the user folder the game would use (a
  `-userdir=` launch argument, else `gameDataPath` in `launcher-settings.json`) is not the one the server reads.
  `allow_user_dir_mismatch` launches anyway.
- Map mode panel read from a mod (#633): when the last mod that ships `interface/mapmodes_interface.gui` has a file
  that does not define the panel, the layout is reported as unknown with the file named (`hoi4_map modes` says so)
  instead of silently using the game's own file; in a single-column panel the F-keys follow each button's
  `shortcut` from the file in top-to-bottom order, so a mod that puts F3 on top no longer mixes up the keys.
- `hoi4_map view` by name (#310): when the Find view lists more than one result named like the target, the call
  fails with `ambiguous_target` and the candidates instead of clicking the first one and reporting success; a state
  id goes straight to the state.
- `hoi4_sweep_loc` (#66): a decision row whose raw key and cost OCR reads as one line (`my_decision 25`,
  `my_decision (25)`) is flagged as `raw_key`.
- `hoi4_smoke_namespace` (#67): a decision without localisation whose raw-key row is not read back from the panel
  is reported as `text_missing` with the reason, not as `not_taken`.
- `scripts/macos_resolve.py` caches its index in `~/.cache/hoi4-xmap`, the folder the cross-platform map guide names.
- Map mode buttons are found where the playset's `interface/mapmodes_interface.gui` puts them, the vanilla places
  as before when it cannot be read (#619). Written and unit-tested on invented files; not yet checked in the game.
- **The plan linter can start from a save** instead of the scenario start: `lint_plan.py --start-snapshot FILE` (or
  `_validator.start_snapshot` in the plan, relative to the plan file) builds the linter's world from one JSON of the
  player's own country on the save's day (factories, lines, stockpile, templates and divisions, armies, air, navy,
  focuses, techs, laws, wars, capitulated countries, owned and controlled states, political power and the rest;
  `scripts/hoi4facts/start_snapshot.py` defines the format and names the read tool of every field).
  `scripts/collect_start_snapshot.py` writes it from pure read tools on a loaded save (or from a run's
  `calls.jsonl`). Without a snapshot the lint is unchanged.
- In a plan from a save the linter counts another country's strength only as the player sees it: the divisions
  `hoi4_wars` shows next to own land (the snapshot's `enemies`). Their width and armour come from the country's
  history order of battle, scaled to that count. The scenario's numbers are used only at a scenario start.
  `facts.enemy_strength` names the source for each country, and `force.enemy_unread` lists the countries whose
  divisions, planes or ships no read gives. `collect_start_snapshot.py --socket <run>/play.sock` collects through a
  running broker (read-lane tools only), and `--server` runs the native binary over stdio. `--enemies` passes the
  plan's enemies to `hoi4_wars`. Army-group marshals now come from `hoi4_commanders`, and fleets read by ship role
  count by their hulls.

- Windows input (`SendInput` backend, not bound to any tool yet; probed live in development builds for bind, activate, click, key and scroll): each action runs the ownership census once and the
  cheap handle check at its inner fences, a window moved after planning refuses with `input_geometry_changed`, a
  DPI-unaware window is checked against its monitor's scaling, a failed key or button up stays held for the cleanup,
  a black `PrintWindow` frame falls back to `BitBlt`, and a zero scroll sends nothing. Development builds add a
  file-driven input probe to the owned Windows server for live checks.

### Changed (breaking, native runtime): play mode is the default; test mode is switched on explicitly

- **A session with no campaign plan is now a play session, not a testing session.** Ordinary player actions work as
  before. The test tools (`hoi4_console`, `hoi4_eval_effect`, `hoi4_fire_event`, `hoi4_check_trigger`) refuse with
  `test_mode_required` and type nothing, and observation returns only what the player's own screens show (another
  country's hidden state is refused or removed with the reason `hidden_by_fog`). Campaigns (FAIR or META) keep their
  rules and get the same observation limits.
- **To test a mod or a scenario, switch test mode on**, by any one of: `HOI4_TEST_MODE=1` in the MCP server's
  environment; `{"test_mode": true}` in `<run folder>/test_mode.json` (never write over `session.json`: it is the owned-session file; a `test_mode` key added to it is also read); or a standing plan whose mode is `"test"`
  (`_validator.mode`, `_meta.mode`, `run_spec.mode` or `_run_spec.mode`; a top-level `"mode"` only when none of those
  is set). Test mode is exactly the old default: every tool and every observation open.
- `hoi4_overview` reports `default_mode: "play"` and the current `session_mode`; `hoi4_session` names the session
  kind and where test mode came from.
- **The Python (Windows) server now starts in play mode too** (the code's default and the shipped `config.json`): no
  FAIR/META rule, but the test tools (`hoi4_console` and the other test-only tools) refuse with `test_mode_required`
  and `hoi4_save_query` answers only `info` (other queries refuse with `hidden_by_fog`). For mod testing switch test
  mode on before the server starts, by any one of: `HOI4_TEST_MODE=1` in the server's environment;
  `HOI4_LIVE_MODE=test`; or `"mode": "test"` in `config.json`. A tool call cannot switch it on: `hoi4_lock`
  `set_mode` may move a session to campaign, never to test (`mode_change_refused`)
  ([mod testing](docs/MOD_TESTING.md)).

### Fixed

- Popups of a mod that draws its own event window are found (#616). The paper colours and the option-button edges
  of the event windows now come from the playset's own interface files: the event windows' `.gui`, their sprite
  definitions and the sprite images, the game first and the enabled mods after it in load order. Only what a mod
  changes is added to the vanilla checks, so the vanilla game is detected exactly as before. Written and
  unit-tested on invented windows and files; not yet checked in the game on a mod.

### Changed (code provenance)

- The vendored copy of an outside live-testing project and its licence files are removed. The few native and Python
  read helpers that had followed its code (typed scalar reads, the libstdc++ string decoder, the calendar arithmetic)
  were rewritten as independent project code with the same behaviour and tests.

## 1.5.0-beta.2 (pre-release) - 2026-12-04

The second pre-release of 1.5.0 and the first one published (1.5.0-beta.1 was prepared on 29 November and never
published; everything in its changelog entry is part of this release too). **Under active development**: this is not
a final release. Some of what is new is proven in the game, some is only written and unit-tested; each part below says which.

### In plain words

- **Testing mode is the default.** Every session starts in testing mode, the main mode of HOI4 Live Tools: your agent
  loads a mod, sets up a state, plays, looks and reports. Every tool is open, the console and the other test tools
  included, and no FAIR or META rule is checked. A client passes nothing to get it.
- **Campaign rules only in a campaign.** The FAIR or META rules switch on only when a campaign is started from a plan
  (`hoi4_plan`, `hoi4-live play`). A test tool used in a campaign is no longer refused: it marks the run
  (`test_marks.jsonl` in the run folder), and a marked run is never counted as a clean run. The executor never calls a
  test tool by itself. On the Windows Python server, `HOI4_LIVE_MODE=campaign` starts a campaign session; with 1.4.2
  you had to set `HOI4_LIVE_MODE=test` for mod testing, which is no longer needed (the settings file the release ships
  now says testing too; it said campaign until this release).
- **Test tools in the native runtime (macOS):** `hoi4_session` (testing or campaign, the rules, whether the run is
  clean), `hoi4_console` (checks whether the console is open, types the command, returns an image of the console's
  reply), `hoi4_eval_effect`, `hoi4_fire_event`, `hoi4_check_trigger` (true or false, and which top-level condition
  fails), `hoi4_screenshot` (the game window or a rectangle, returned to the agent as an image) and `hoi4_logs`
  (`error.log`, `game.log` and `system_debug.log` since a mark). [Testing a mod](https://github.com/hoopsmc/HOI4-Live-Tools/blob/v1.5.0-beta.2/docs/MOD_TESTING.md) has the recipes.
- **203 native tools** (196 in 1.5.0-beta.1). The Python server keeps its 52 tools.
- **The operational judge.** While a campaign's operation runs, it is compared with the plan's own schedule (its
  start, milestones, deadline and expected exchange of casualties). An operation behind it raises
  `operation_failing`, and formations that stand without an executable order raise `operation_stalled_orders`. It
  only reports; it changes no order.
- **Fixes of 4 December** (the campaign executor):
  - No wake and no order repeated for a situation that has not changed; windows are not reopened for a read already
    judged.
  - War: a capitulated enemy's new border becomes the front against the next enemy; a thinned start line is not
    refilled before the war; no wait for organisation that does not rise.
  - A refused order teaches for the run: trade blocks are read from the game, and refused sellers, generals and
    special projects are held until their situation changes.
  - France: one supply budget per province on the start line; the armour keeps its aim.
  - Game speed follows the work that took effect, and weighs each order by what it changes.
  - Refused orders of every kind wait for what they depend on; politics is scanned only after a change.
  - Two event windows stacked on the same spot no longer block each other; a design that already exists is named
    instead of being retried as a wait for experience.

### Proven live, and where

- **macOS, HOI4 1.20.1.0, 4 December**, in one testing session with a development build of this code (before the
  release build): a session with no plan is a testing session; `hoi4_logs` (with `system_debug.log`),
  `hoi4_screenshot` (window and rectangle; a request for the console panel while it is closed is refused),
  `hoi4_console` with its reply image, `hoi4_eval_effect` (an effect read back from the game), `hoi4_fire_event` (an
  event opened and answered), `hoi4_check_trigger` (true, false, and the failing condition named), and the campaign
  run mark (a console call in a FAIR campaign is written to `test_marks.jsonl`, and the run's report says it is not
  clean). The faults that session found are fixed in this release; the fixes have not been run in the game yet.
- **macOS, campaign legs on 4 December** (Germany, 1938 to 1939, from a save): the executor sent 148 orders, 134 were
  verified by the game, and no order class was repeated three times or more. Germany's war in the West is still not
  won in any recorded run.

### Written and unit-tested, not proven in the game yet

- The release build itself: the archives below are built by the release workflow from the sources and have not been
  played with yet.
- The operational judge (checked only by replaying the snapshots of earlier recorded runs).
- The redraw of the front after a capitulation, the refusal lessons and the speed changes of 4 December, beyond
  what the legs above exercised. In those legs the game never ran at speed 5.
- The testing-mode default and the run mark on the Windows Python server.

### Not in this pre-release

- Test plans (a written test plan for a mod, run and reported) and the structured test report.
- One command that starts a testing session through the registered `hoi4-live-play` server. On macOS a testing
  session without a campaign is started by hand: `hoi4-live-native --attach <PID> <RUN_FOLDER>`, then
  `hoi4-live-native --session <RUN_FOLDER>/session.json --mac-input <RUN_FOLDER>` ([how](https://github.com/hoopsmc/HOI4-Live-Tools/blob/v1.5.0-beta.2/docs/MOD_TESTING.md)).
- On macOS: `hoi4_check_focus`, the namespace smoke test, scenarios and the localisation sweep (the Windows Python
  server has them).
- The work on the West (France) and the campaign reviewer.
- The next executor changes, in progress: a faster speed held for its dwell, refusals of unknown cause held until the
  game moves, and a trade cut sent once at a block the seller offers.

### Known limits

- **macOS:** Apple silicon. The native runtime reads exactly HOI4 **1.20.1.0** from Steam. Memory reads need Developer
  mode and your user in the `_developer` group; input needs Accessibility and screenshots need Screen Recording for the
  app that starts the tools (`hoi4-live doctor` prints the steps). The in-game command module is experimental, single
  player only, off unless you start the game with it, and not affiliated with or endorsed by the game's publisher.
- **Windows:** the Python server only (screen-based, mod testing); there is no native runtime for Windows in this
  release. Last live run on 1.19.4.2; not tested on 1.20.1.
- **Linux:** for developers. The native runtime has a table for 1.20.1.0, but its reads were last checked live on
  1.20.0.0, the test tools have never run on Linux, and no MCP client is registered.
- **Game updates:** a new game build is refused (`unsupported_build`) until it is migrated. A 1.20.2 patch is
  expected; it will need a new release.
- No full 1936 campaign has been finished.

## 1.5.0-beta.1 (pre-release, not published) - 2026-11-29

The first public pre-release since 1.4.2. **Under active development**: not a final release, and no campaign has been
accepted as finished. The release is published on GitHub only.

### In plain words

- **HOI4 1.20.1.0.** The macOS runtime in the release reads the current game build (it is generated from the sources
  for each macOS build); Linux has a table for 1.20.1.0. The 1.4.2 runtimes read only 1.19.4.1.
- **The in-game command module (experimental, macOS, single player).** An optional module, included in the macOS
  download, posts the same commands a player's click posts, through the game's own checks: faster and more precise
  than moving the mouse. 24 command families passed their live tests; 11 more are built and used only on request.
  Off unless you start the game with it ([guide](docs/IN_GAME_MODULE.md)).
- **196 native tools** (from about 120 in 1.4.2): railways, weather, paratroopers, commander abilities and traits,
  promotions, exercises, decryption, continuous focus, faction goals and intelligence slots, one diplomacy tool for
  any action (volunteers, attachés, lend-lease, expeditionary forces, war goals by key), MIO traits by name, special
  projects, the alert row, and the game's own capitulation flag ([reference](docs/TOOL_REFERENCE.md)).
- **A stronger executor.** Operations with start lines kept within supply and width, second echelons, armour aimed
  by value, encirclements and battle plans; the war step every game day while an operation runs; refusals change the
  next decision instead of repeating; idle resources spent by computed value unless the plan saves them with a date;
  trade cut to the need; a dated fuel reserve; production and research that follow the plan's dated rows.
- **Computed decisions.** Evaluators compute designs, templates, research order, doctrines, production lines, the
  force and air power a war needs, and a fuel ledger from the game's files, for any country or mod, and the
  strategist uses them before it writes a plan.
- **Mods the tools have never seen.** The agent reads what a mod adds (`facts.py mod-diff`), inspects and uses a
  mod's own panels (`hoi4_ui_inspect`, `hoi4_ui_act`) and keeps what worked as skills. On Windows, overhaul mods that
  rename menus, months and panels are handled by an interface profile from the mod's own files.
- **The product.** One-line installers per release, `hoi4-live doctor`, `hoi4-live play` (attach to your game, run a
  plan, a supervisor in the background), `hoi4-live report` and `hoi4-live stop`; the installer now also installs
  the native runtime on macOS and Linux; `hoi4-live update` never goes back from a pre-release to an older release.
- **FAIR as rule-set switches**: multiplayer rules, then a player's roleplay instruction, then the FAIR defaults.
- **Documentation rewritten for public use**: install per platform, the generated tool reference, plans and the
  executor, mod testing, troubleshooting; development records moved to `docs/dev/`.

### Known limits

- macOS on Apple silicon is the tested platform. Windows: the Python server (mod testing), last live on 1.19.4.2.
  Linux: for developers (no client registration, no `hoi4-live play`).
- Tools marked "not live-tested" in the reference have passed only offline tests.
- No full 1936 campaign has been finished; Germany against the Low Countries and France is not won yet.

### In detail

Windows reader: the full ownership census (owner, parent, executable files, module list) runs at the snapshot
boundaries instead of around every read batch. Between them each read checks the held process handles: the
zero-timeout wait refuses a game or supervisor that has exited, and the PID and creation time confirm the pinned
handle. An overview of a running Windows 1.20.0.0 game now takes about 50 ms instead of 4-5 s and no longer tears
on the moving clock.

Overhaul and total-conversion mods ([guide](docs/LEGACY_WINDOWS_USAGE.md#overhaul-and-total-conversion-mods)): the
Windows Python runtime resolves an interface profile for the enabled playset, so a mod that replaces the main menu,
renames the pause menu, the panel titles or the months no longer stalls `hoi4_launch` or stops `hoi4_time`,
`hoi4_sweep_loc`, `hoi4_decisions` and `hoi4_shutdown`.

- Derived from the mod's own files: month names from the localisation keys `Jan`..`Dec` and
  `January`..`December`; button labels and window titles from the mod's `interface/*.gui` element of the vanilla
  element's name (in the same window) and its localisation (game, then mods in load order, `replace/` last, the
  language of settings.txt); the buttons of a rebuilt main menu become its anchors.
- A profile, `hoi4_live_profile.json` in a mod's root folder or `ui_profile` in config.json /
  `HOI4_LIVE_UI_PROFILE`, adds what cannot be derived (a menu drawn as images); it is validated and every problem is
  named. `"off"` keeps vanilla.
- Named failures instead of timeouts: `main_menu_unrecognised` (the anchors looked for, the text seen),
  `unrecognised_month` (the month word read), `pause_menu_unrecognised`, and the expected titles of a panel that
  does not open. `hoi4_status` shows the resolved profile and its sources.
- With no mod, or mods that rename nothing, every regex and the date parser stay exactly the vanilla ones.

Decide only (`python -m hoi4_live.play.decide`, opt-in): the executor's lanes judged on a supplied snapshot, in the
executor's order and with its lane weights, and the actions they would take returned as data instead of input
(tool, arguments, the plan's reason, minor or heavy, from the state or from the plan alone), with the phase in force,
items waiting on unreadable predicates, lanes that cannot decide without a missing snapshot block, the speed rule's
workload (fighting, heavy, minor, idle) and the findings. Nothing attaches to a game or sends input. For planning
tools, tests and programs that carry decisions out another way.

The agent can learn what no tool defines, a total-conversion mod above all ([guide](docs/LEARNING.md)):

- `hoi4_ui_inspect` reads every open window from the game's interface memory: each widget's stable id (its
  `.gui` names), kind, place on screen, greyed or not, text, and what the game's and the mod's files say about
  it (tooltip text; for a mod's scripted button the effect, what it spends, whether it can be undone).
- `hoi4_ui_act` clicks, right/shift/ctrl-clicks, hovers or scrolls one widget by id under the input lease and
  answers what changed: windows and widgets, and the country's numbers. A click that spends something or
  cannot be undone needs `confirm_irreversible`, a pop-up's button `answer_dialog`.
- Skills: `hoi4_skill_save / list / show / run / retire` and `hoi4_fact_save / list` keep what worked as plain
  JSON files in `learned/` (one file per skill), stamped with the game version and mod set; a skill whose
  panel is gone is marked stale and refused.
- Plans: the `learned` key runs saved skills on the executor's lane (when, max, every_days).
- The player brief says how to learn a panel no tool knows; the situation report names alert icons no tool
  manages.

What a mod adds, in one read: `facts.py mod-diff` compares the merged game of the enabled mods with the plain
game and names the new resources, buildings, decision categories, ideologies, focus trees, the mod's own panels
(scripted interfaces: their buttons, what a click spends, whether it can be undone), map and defines changes,
the replaced interface files, the typed tools whose buttons the mod no longer defines, and what to learn first.
The strategist runs it before it plans for a modded game. `NDefines.X.KEY = v` override lines are now read as
defines.

A campaign through the product, start to report: what the private developer rig did for a run is now in
`hoi4-live play` and a new `hoi4-live report`.

- The run ends by itself when the player is gone (no call for `player_silent_minutes`, 45 by default: a usage
  limit, a closed client) instead of the executor playing on alone, and at a game date the user gives
  (`hoi4-live play ... --until 1938.01.01`).
- At the end of a run the game is saved with its own save (paused first at the supervisor's own ends), the state
  the gate reads is kept (`gate/<date>.json`) and `end.json` names the save.
- Segments: `hoi4-live play --continue [RUN]` starts the next segment from that save in a new run folder, with the
  plan in force and the executor's memory (`plan_state.json`) carried; a save older than the boundary is refused.
  The memory limit is a segment boundary.
- `hoi4-live report [RUN]`: the campaign's segments, the bar audit from the run's own files (the same lines the
  developer rig printed) and the gate: factories and divisions against the game's own AI where a baseline ships
  (or `--marks`), equipment fill, force composition against the plan's force table, air.
- The supervisor keeps the whole feed (`feed.jsonl`) and a production sample every five minutes, brings the game to
  the front before the executor's first input, watches for a system prompt on screen (ends the run if it stays
  five minutes) and removes a plan's `stop_on_date` (a run never pauses itself).
- Arguments the player kept getting wrong are taken: `hoi4_event_choose` takes the option's key from
  `hoi4_events` (`"germany.14.a"`, or `"a"`) or its text as well as its index; `hoi4_research_start` without
  `slot` uses the first empty slot; `hoi4_air_mission` and `hoi4_air_region_probe` take a region id as a number;
  `hoi4_politics_options`/`_choose` take common words for a category and say the slot layout when a slot is
  missing.
- The command-power rule no longer asks a tool the server does not have for the cap: the cap is
  `manage.command_power_max`, else the game's define, never below the power held.
- The sitrep says when the agency has operatives but no intelligence network abroad (no operation can start)
  and when resistance in an occupied state is above the game's own target.
- docs/dev/LIVE_VALIDATION_QUEUE.md: what each tool has shown in the game on 1.19.4.1 and the ordered probes still to
  run; docs/dev/TOOLS_MACOS.md lists every catalogued tool.
- Publish the game clock to a file (opt-in, off by default): `clock_file` in the run's `settings.json` or
  `HOI4_LIVE_CLOCK_FILE` names a file the supervisor rewrites about once a second with the pause flag, the speed
  and the date (reads only), and removes when the run ends.
- docs/CAMPAIGN_GUIDE.md: a campaign walk-through for players (what to type and see, time and cost, segments, the
  report, what to do when something stops); `scripts/live_checks/product_campaign.py`: the acceptance check of
  this path on a live game.

Scale: nothing walks states or divisions one at a time.

- `hoi4_states` with a country tag is one memory pass over the state list for any country size (the Soviet Union's
  152 states in under 50 ms): live building levels, factories, shared building slots (unlocked, used, queued,
  free) for the own country, category, resources, victory points with who holds them, and totals; filters
  (`owned_only`, `ids`, `min_free_slots`, `building` with `min_level`/`max_level`, `resource`), sorting and paging
  in the server. Unlocked slots follow the game's rules (category slots, the slot factor of researched
  technologies and active ideas, the state's own extra slots, the shared-slot cap).
- `hoi4_state_slots` answers from the same memory read; `view: true` keeps the old route through each state's view.
- `hoi4_army_gather`: every division outside an army into one army in one action (the alert's select-all, then the
  army card or the new-army card). The executor gathers instead of assigning state by state
  (`armies.gather_into`, else the fullest army without orders that has room, else a new army).
- Generals: a free general read while the commander list is closed is a candidate again, and a planned general
  the game does not offer yet is not asked for every five days: an army gets the best available general once.
- Doctrines: an empty track takes a subdoctrine once experience covers it (`doctrine_defaults`, else the first the
  game offers; `manage.xp_reserve` keeps experience back for templates).

Objective strikes (`war.strike`): after the opening battle plans the executor sends each army at one province at a
time with a single march order of the whole army, and orders the next objective the tick the last one falls.

- Objectives per army: its next open `vp_targets` row (the first province of the row's path not yet held; from
  afar the army first assembles on the path's first province), else an enemy victory point with two fresh
  divisions beside it, else the nearest enemy victory point no other army strikes. A strike that wears its
  divisions out or stands 18 days ends and the army turns to another objective (the first is closed for 10 or 25
  days); a halt order is sent only with `war.strike.halt` (halted divisions walk back to their army's front line).
  A row that was held and is lost again, and own land an enemy holds beside the army, come before every other
  objective; keep a guard army on the border the advance leaves behind.
- `hoi4_army_move`: `halt:true` cancels an army's march and attack orders (the unit panel's halt button); a march
  order on a province is sent while any division neither marches on it nor stands in it (it was skipped once half
  did). `hoi4_supply` rows carry `heading_province`. New read `hoi4_province_graph` (land provinces of states and
  their neighbours, from the map files).
- While strikes are on, battle plans, pocket fall-back, rests, stall answers, the overdrawn rule and command
  merges leave the driven armies alone.


`hoi4-live play COUNTRY "GOAL"` starts a native campaign on macOS from the install (docs/PLAY_FLOW.md).

- It attaches to the game you started from Steam (or asks Steam with `--launch`), waits while you start or load the
  campaign, and starts a supervisor in the background with the plan's executor on. It never starts the game binary
  and drives no menus.
- One instruction for the coding client: read the run's BRIEF.txt and follow it. The client plays through the new
  `hoi4-live-play` MCP server the installer registers beside `hoi4-live` (the runtime's tools without lease tokens,
  plus `hoi4_batch` and `hoi4_run`).
- The supervisor refuses repeated successful actions, brings the game forward when another window took the focus,
  never pauses the game on its own, ends the run when the game closes and writes `report.md`. Only a long silence
  (no agent call for 15 minutes; `--idle-pause MINUTES` or the run's `settings.json`, 0 = off) pauses a running
  game, after a `wake_player` at half that time; the agent's next call lifts that pause. `hoi4-live stop` ends a run from the terminal; the game keeps running.
- Your settings, saves and mods are never written: they are recorded at the start and the report says whether
  anything changed during the run.
- `--plan FOLDER` plays a strategist plan; without a shipped plan the command explains the strategist step and what
  it costs. The native runtime gains `--attach PID RUN` for a game the user started (macOS; Linux refuses it).
- The doctor checks the native runtime's display profile (windowed 1920x1080, UI scale 1.0, a screen that holds
  it), no longer asks to quit Steam, and ends with what `hoi4-live play` does on the system.
- `scripts/live_checks/play_attach.py` is the live check of this flow for a machine with a running game.

`hoi4-live doctor` checks everything a first run needs and prints the one step for each item that is not in place.

- Checked on every system: the install itself, the game (found through the Steam libraries, with its version), the
  game build against the builds the native runtime reads, memory access (the native runtime's own check), the
  game's display mode, UI scaling and resolution, Steam where the native launcher needs it closed, enabled mods,
  and the Python server's environment check. macOS adds the Accessibility and screen recording permissions and the
  screen size; Windows and Linux say what input needs there.
- Each item is ok, fix (with its step) or note, and belongs to the Python server, the native runtime or both. The
  report ends with one line per runtime; the exit code is 0 when every runtime installed here has nothing to fix.
- The doctor only reads. It changes no setting, asks for no password, starts no game and touches no game process.
- `hoi4-live game-dir "<folder>"` records where the game is when the Steam library search does not find it.
- An install now ends with this doctor.

`hoi4-live play COUNTRY "GOAL"` is the front door of a first campaign.

- It runs the doctor for the runtime that will play and stops with the steps when something is to fix, picks the
  shipped reviewed plan for the country (by tag or name; FAIR first, `--mode` to choose), copies it into a new run
  folder under the install and prints the one instruction to give the coding client.
- It says plainly what the install cannot start yet: a native game on macOS (the coding client plays through the
  Python server instead), anything on Linux, and a country without a shipped plan.
- README: the first screen is install, check, play, per system, with what each system gets today.

One install command per system. `install.sh` (macOS, Linux) and `install.ps1` (Windows) find Python, download
`install.py` from the release, check it against `SHA256SUMS.txt` and run it.

- `install.py` now runs on Linux too and can run on its own: without a copy of the program next to it, or with
  `--version` or `update`, it downloads the release and refuses any file whose SHA-256 is not the one in
  `SHA256SUMS.txt`.
- It installs the native runtime where a build exists (macOS on Apple silicon, Linux x86_64) into `native/`,
  verifies the macOS signature and debugger entitlement, signs the binary with its own `--doctor --sign` when they
  are missing, and starts it once to confirm that it runs. A failed native install is reported (exit code 5) and
  leaves the rest installed; `--native skip` leaves it out.
- The install has one command, `hoi4-live` (`doctor`, `update`, `uninstall`, `status`, `register`), linked into
  `~/.local/bin` or `%LOCALAPPDATA%\Microsoft\WindowsApps` when that folder is on the PATH. `uninstall` removes
  the program, the native runtime, the command, its link and the client registrations.
- An install ends with the doctor. On Linux no client is registered yet: the native runtime serves one game run at
  a time and is started for that run.
- The release workflow publishes `install.py`, `install.sh` and `install.ps1` with the archives, lists them in
  `SHA256SUMS.txt` and installs the release from the built files before publishing.
- `HOI4_LIVE_RELEASE_BASE` names another release location: an https address or a local folder of release files.
- `uninstall` removes only the client registrations that start this install; another install's entry is left and
  named. A home named with `--home` or `HOI4_LIVE_HOME` holds every client file, also when the session sets
  `CLAUDE_CONFIG_DIR` or `CODEX_HOME`, so a scratch install never writes the running client's configuration.
- The doctor reports a native runtime from before its memory-access check (1.4.2) as a note asking for an update,
  not as a bare argument error.
A game build the native runtime cannot read is now refused with the builds it does read and what works meanwhile.

- The `unsupported_build` refusal names the runtime's version, what it saw (the start of the executable's SHA-256,
  or the build a session names), every supported build (HOI4 1.19.4.1 on macOS and on Linux x86_64, with the build
  identifiers) and the three ways forward: `hoi4-live update`, an earlier game version through Steam's Betas tab,
  or the Python server, which reads the screen and has no build check.
- `hoi4-live-native --supported-builds` prints the same table as JSON, for the installer's doctor.

`hoi4-live-native --doctor` says whether memory access will work on this computer and names the one step if not.

- macOS: checks the binary's entitlement, Developer mode, `_developer` membership, the download quarantine mark and
  the right macOS will evaluate, and prints the exact command for whatever is missing. `--doctor --sign` ad-hoc signs
  a self-built binary with `debugger.entitlements` from its own folder and verifies the result. The release workflow
  now fails if the packaged binary lacks the entitlement.
- Linux: reads `kernel.yama.ptrace_scope` (0 and 1 work, since the launcher reads a game it started itself; 2 and 3
  name the administrator's step).
- Windows: states that the native adapter is unfinished and points to the Python package.
- The check only reads system state. It changes no security setting, asks for no password and touches no game.
- README: one "first run" section with what each system needs once.

macOS memory access no longer needs a periodic renewal.

- Cause: before attaching, the tool asked macOS about `system.privilege.taskport`, a password-protected right that
  lapses after about 10 hours. macOS judges a binary signed with the debugger entitlement on
  `system.privilege.taskport.debug` instead, which a `_developer` member holds with no password and no timeout while
  Developer mode is on. The tool refused access macOS would have granted.
- The preflight now reads the running binary's own entitlement and asks about the right that applies to it: the
  `.debug` right for a signed build, the plain right for an unsigned one (which would otherwise raise the password
  dialog). The refusal names the right, its status and the missing step.
- The port request is still the final authority. It runs with a five-second bound, a refusal is reported once, and a
  request the system holds open behind a dialog is not repeated while it is open.

### Fixes

- Campaign configuration backup (issue #309): after the owned game has verifiably exited, the files the game writes itself (`settings.txt`, `pdx_settings.txt`, first-run creation included) are accepted as its own writes, kept as `game-written-<name>` beside the baseline, and the baseline is restored (or the created file removed) instead of ending in "Unexpected config change" with the lock held. A later edit by anyone else, and any change to `dlc_load.json`, remain conflicts. A journal left behind by a restarted MCP session is found and taken over by `hoi4_telemetry action=restore|disable` when no game is running.
- `hoi4_screen` looks again on a fresh capture (twice at most) before answering `unknown`, so one garbled menu frame no longer hides the screen class (issue #311, seen on 1.19.5.0).

## 1.4.2 - 2026-11-14

Fixes for the four problems found on 1.19.4.2, the first live run of the R-5 mod checks (which found and fixed more), and the native and campaign changes merged since 1.4.1.

### Launch, shutdown and menu fixes (HOI4 1.19.4.2)

- `hoi4_launch` stops at once when the owned game process exits or the game opens its fatal-error dialog (the helper
  `hoi4.exe -error_title ...`). The error carries the exit code, the dialog title and message when there is one, the
  `error.log` lines and any crash folder, instead of waiting out the timeout (#30). Live: a normal launch with a broken map
  file ended in 22 s with exit code 0xC0000005 (before, it ran to the timeout).
- `hoi4_shutdown` waits until the owned process is really gone (pid dead and no longer in the process list, creation time
  checked) before it restores the config and DLC files. The DLC restore allows a short grace for a process list that
  clears late (#29). Live: the process was gone when the call returned, in every run.
- `hoi4_new_game` with `exit_to_menu` clicks Exit to Menu on the Playthrough Overview window (#28). The label is read at
  2x and 3x with a pattern that tolerates a misread letter (1.5x read it as "Exit*o Menu" live). The older fallback that
  clicked any "Quit" is limited to the statistics screen: on the main menu, still being drawn, it exited the game.
  Live: the resign took 11 s and the new game started.
- Clicks are scaled from the captured frame to the game window when the capture has the window's shape at another size
  (#27). `hoi4_status` shows the frame size and scale. The live setup on 14 November differed from the report: the
  capture matched the window (2560x1440), but the screen was a single 1920x1080 display, so the START button lay below
  the desktop and the cursor stopped at the corner. A click point outside the desktop now moves the game window until
  the point is reachable (a window that fits is never moved). Live: with the window at 2560x1440 on that display, a new
  game started in 25 s with no START retry (before: START was clicked four times in vain).

### Mod checks (R-5), first live run

Run on 14 November 2026 against a scratch mod with events, decisions and a focus tree, on a 1920x1080 window.

- `hoi4_check_trigger` and `hoi4_check_focus` answered correctly, including the unmet prerequisite, `available`
  conditions and false `OR` and `NOT` blocks.
- `hoi4_smoke_namespace` fired events and answered every option, took a decision and named the unmet condition of
  another. It reported a hidden event without options and a script error. Fixed: the cursor rests on the middle of the
  screen before a window is read (a leftover option tooltip made every second firing unreadable); an option or title
  that shows a raw localisation key is reported as `text_missing`; a decision row that OCR did not read is looked for
  again, and a raw key name is matched more loosely (OCR reads `livetest_missing_loc` as `tivetest_missing_toc`).
- `hoi4_sweep_loc` scrolls the decisions list page by page, so rows below the first screen are read. Before, a sweep
  of the decisions panel found nothing; now it finds the raw key `debug_decisions`.
- Not confirmed: the raw-key decision row of the scratch mod was not flagged by the sweep, and the smoke test did not
  take that decision in one run (both OCR limits, issues #66 and #67); the `-error_title` dialog path of `hoi4_launch` is
  covered by tests only.

### Native runtime and campaign tools (changes merged since 1.4.1)

The executor follows the route a plan gives to a victory-point target, and no plan key is left without a reader.

- Cause: `vp_targets[].path` was accepted by the plan schema as a player key ("executor support later") and used by the
  lint for its supply and river estimates, while the executor read only `province`, `state` and `army` and picked its
  own way to the target's state. A plan could describe a supplied route the armies never took.
- A target's `path` is now followed leg by leg (`native/src/plan_route.rs`): the first waypoint not held is the next
  objective (its state for battle plans, the province itself with `war.direct_moves`), the army first goes to the held
  waypoint before it and draws its front from there, a stall sends the direct move to the waypoint, and after each
  captured waypoint the next leg waits until supply is back at `war.supply_resume` (at most `war.rest_max_days` above
  `war.supply_hold`; an executing plan is stopped for the wait).
- A waypoint held by a country the player is not at war with, or one in no state read around the target, closes the
  path, as does a jump-off the army cannot reach: the executor then routes on its own as before. The run result's `war`
  notes say which is in use and why (`route:<army>`, `pace:<army>`).
- New reconcile `scripts/hoi4facts/plan_keys.py check`, run in CI: every key path of the plan schema has one reader,
  the executor (found in the sources), the planning tools (`x-owner: lint`) or people (`text`); a player key inside an
  executor-owned key needs its planned build item. It found and re-marked 22 keys nothing in the executor reads.
- Lint rule `schema.lint_keys` lists the keys a plan sets that the executor does not act on, and warns when
  `vp_targets` `order` differs from the list order the executor follows.

No action leaves a running game paused: one guard on the input binding covers every tool.

- Cause of the pauses in the shakedown of 10 November (16 of 281 `hoi4_army_move` and 3 of 12 `hoi4_army_merge` calls):
  an army order closes open top-bar panels with Escape first. The loop pressed Escape, slept 250 ms and read the panels
  again; a panel left open by a focus or research action still read as open at that moment, so a second Escape went to
  the free map and opened the game menu, which pauses the game and leaves it paused when closed. Each of the 19 calls
  was the first army order after an action of another kind (16 after a focus or research action); the 218 army moves
  that followed another army order never paused.
- Escape is now pressed only for something that reads as open and never on a timer: the next Escape waits until what
  was open has changed or the game menu has come up, and stops at the menu (`pause_guard::escape_close`; used for the
  top-bar panels, the focus tree and every best-effort dismiss).
- The pause guard moved from one tool path to the input binding itself (`pause_guard::Watched`): each Escape and each
  Space of any tool, the executor or the daily worker is noted with the clock read just before it, and a change of the
  pause state that follows the key is attributed to it. Each action reads the pause state before and after and puts the
  starting state back when the change was its own, in both directions: a stray Space on a game still paused for setup
  or by a host is put back to paused. A menu opened and closed inside one action is covered (the old guard needed to
  see the menu), and so is a typed space that misses its text box.
- A pause by the player or a multiplayer host stays: only a change right after one of our keys counts, and a pause
  found later counts only while the game date still stands at the key. Deliberate clock keys (`hoi4_time`, a date stop)
  go through `press_clock` and are never counted.
- The `[action]` line on stderr gains `self_pause` and `restored`; a result whose action changed the pause state
  carries `pause_guard {changed_by_own_input, paused_before, restored}` so a run report can count them.

Whether a national focus can start is read from the game files, not tried in the game.

- New read-only tool `hoi4_focus_available {focuses:[...]}`: for each focus `available`, `unavailable` or `unknown`,
  decided without opening the focus tree. The rules are the focus files of the running game's content (the install with
  the enabled mods layered over it): prerequisite groups, mutually exclusive focuses and the `available`, `bypass` and
  `allow_branch` triggers, with scripted triggers expanded. They are judged against the state the server already reads
  from memory: completed focuses, the loaded tree's keys, wars, the date, state owners and controllers, stability, war
  support, political power, manpower, factory counts, the faction, overlord and subjects, researched technologies, and
  the install's DLCs. Any country, any mod: nothing is tied to a tag or to the base game.
- `unavailable` is only said when it is certain and names the failing requirement in the game's own script words
  (`needs has_war = no`). A trigger nothing reads (ideas, flags, the ruling ideology, variables, leaders, other
  countries' affairs, `any_`/`all_` scopes) gives `unknown` with the triggers listed. `allow_branch` is judged by the
  game when the tree is laid out, so only its static part (tag, DLC) can make a focus unavailable. A reading that may be
  off by its rounding (the top bar shows whole percent) does not settle a comparison that close. A focus that any script
  of the content names in `unlock_national_focus` is never called unavailable for a failing requirement: the script can
  open it, and whether it did is not read.
- The executor asks before it opens a focus: a listed focus that is certainly unavailable is never opened and is asked
  about again after `skip_hours.focus_unavailable` (24 game hours); `focus_blocked` in the digest carries the reason.
  Only an `unknown` focus is tried in the game, with the refusal back-off, and the back-off now also ends when a war
  starts or ends (the conditions nothing reads mostly move with the wars). A server without the tool behaves as before.
- 76 cases on a mod's focus tree (its own tags, states, DLC and scripted triggers) are kept as data in
  `tests/fixtures/focus_availability_cases.json`, so any other reader of the focus files can be held to the same answers.
- The script reader moved from the macOS lane to the crate root (`script.rs`) so every platform builds the focus rules,
  and the mod layer now carries `events/` too (unlock effects live there).

Every action ends in a terminal receipt; one uncertain action can no longer hold input.

- After a dispatch the game journal re-observes the game for a bounded settlement window (3 s) and records what it sees:
  `Verified`, `NotApplied`, `Diverged`, or the new `Unconfirmed` when the effect could not be proven either way. An
  unconfirmed request answers `action_unconfirmed`, is closed, is never replayed and blocks nothing; the caller reads the
  state again before a fresh request. Before, such a request stayed open and held its domain for three minutes (all
  input, with no limit, in the first version).
- Settlement reads pass the action fence after the action's own deadline or lease ended (input stays refused). An action
  that ran out of time could not be read back at all, because its readback failed on the same expired deadline: the
  commonest uncertain case could never settle.
- The clock journal settles every pause and speed request from the readable clock state: `Verified` when the target
  shows, `NotApplied` when it does not after the verification window. A request left open by an unreadable game or a
  stopped server is settled by the next call that can read; before, it blocked every later input with no limit.
- Only an action interrupted by a server stop still holds its own domain (and global input), for at most ten seconds;
  the next action closes it as `Unconfirmed`.
- The executor counts `action_unconfirmed` as an ordinary failed order (failure ledger and backoff) and re-plans from
  fresh state on its next tick.

The stage journals of the Linux lane end every attempt in a terminal receipt too.

- The focus, research, construction and production stage journals keep observing after their one input, reading only,
  until the stage's deadline or for a settlement window (3 s) after the dispatch, whichever ends later, and always write
  a terminal record: `Verified`, `Diverged` (the active focus or the search order changed under a focus navigation
  stage, or a research close changed what it must preserve) or `Unconfirmed`. A request closed without proof answers `action_unconfirmed`, is never replayed and
  holds nothing; the caller reads the state again and a fresh request is decided by fresh state. Before, the intent stayed
  open and every later clock, focus, research, construction and production request of that game answered
  `action_uncertain` with no limit, also after a restart.
- A result that shows after the deadline is `Verified`. The focus journal no longer writes a terminal quarantine marker
  for it, and the read after the input is not refused on the expired deadline any more (the construction read was, so a
  stage that ran out of time could never settle).
- A read that fails once after the input decides nothing: the next complete state does. A state that stays unreadable for
  a whole window, or a target that shows while input idle cannot be confirmed, closes the request as `Unconfirmed` with
  its cause.
- An ambiguous dispatch error (connection lost after a possible event) is decided by what the game shows instead of being
  recorded as uncertain without a read.
- Only an intent left open by a server that stopped in the middle of a stage still holds its game, for at most ten
  seconds from the time it was written; the next request closes it as `Unconfirmed`. A journal that cannot be written
  still refuses everything: that is a persistence failure, not an uncertain action.
- Journals of older builds load unchanged: an open intent without a time is closed by the next request, a record written
  as `Uncertain` reads as `Unconfirmed`, and a focus terminal quarantine marker is checked and then ignored.
- A production step closed without proof can still be settled by a retry of the same id, by reading only, when its
  original target shows.
- The optional daily worker of the Linux lane keeps its own durable records above these journals. A final research
  assignment that closes unconfirmed is planned again on a later day; its navigation, focus, production and mixed-panel
  layers and the research transit journal still stop the worker on an unproven step.

Focus starts cost less of the input lane.

- A focus the game refuses as not available waits twice as long after each further refusal (10, 20, 40, 80 game days by
  default) and one executor tick opens at most two refused focuses. A completed focus clears the waits. In one shakedown
  three fallback focuses that could not start yet were opened about a hundred times, a quarter of the input lane.
- `hoi4_focus_start` has 24 s for one start, enough for a cold tree and all twelve drags of its pan loop. With 12 s the
  deadline ended at the tenth drag, so a focus far across the tree could never start.


## 1.4.1 - 2026-11-09

The Python server installs on macOS from the release archive.

- `install.py` now supports macOS as well as Windows. It installs into `~/Library/Application Support/hoi4-live-tools`
  (`app/`, `venv/`, `config.json`, `artifacts/`, `install.json`, as on Windows). It installs the PyObjC frameworks
  the macOS platform needs (Cocoa, Quartz, ApplicationServices, ScreenCaptureKit, Vision), checks that the
  server answers, and registers the clients it finds. Linux is still refused; use the native runtime there.
- The new POSIX launcher `app/hoi4-live-tools` is what macOS clients start. It chooses Python and settings the
  same way `hoi4-live-tools.cmd` does on Windows: `HOI4_LIVE_PYTHON`, then the private `venv`, then a checkout
  `.venv`, then `python3`. The release archive stores it with LF line endings and mode 755, and the installer sets
  it executable again after copying.
- `requirements.txt` lists the macOS-only PyObjC dependencies with the same `sys_platform` markers as
  `pyproject.toml`. The Windows install is unchanged.
- Tested on macOS 26.5 (Apple silicon) with Apple's Python 3.9.6: a fresh install took 25 s, the server listed
  52 tools, every selftest line passed (including Vision OCR), and re-running, registering Claude Code and Codex,
  `status` and `uninstall --purge` all worked. The game was not started.

## 1.4.0 - 2026-11-09

Mod-test checks, DLC without the Steam client, four launch fixes on 1.19.4.1, and war tools for the native
macOS and Linux builds. The Windows Python server gains the new test-mode tools; it still has 52 tools.

### War tools (native macOS and Linux)

- New army tools: `hoi4_army_motorization` (set an army's supply motorization), `hoi4_army_detach` (move chosen
  divisions out of an army) and `hoi4_division_disband` (disband divisions of one army).
- New read and map tools: `hoi4_alerts`, `hoi4_occupation`, `hoi4_war_stats` (read-only) and `hoi4_map_mode`.
- `hoi4_research_start` can replace the research in a busy slot (`replace: true`).
- Orders that the game answers with a receipt now settle as errors when the receipt is a refusal, the camera
  is reset more reliably, error messages say what was missing, and the campaign playbook gained notes on army
  organisation and the war operating loop. Details are in the macOS tool list.

### Launch check

- Refusing a launch while a Steam client or steamcmd runs is now opt-in: set `HOI4_LIVE_REQUIRE_STEAM_CLOSED=1`
  (Python server and native Linux supervisor). Unset, the launch goes ahead.

### Launch failures

Four launch failures seen on 1.19.4.1 on 2 November are handled. Offline tests and fakes cover the logic. A live
run on HOI4 1.19.4.2 on 9 November confirmed the MAP_ERROR stop (below) and `hoi4_new_game` with no START
retry needed in two runs; the START retry itself, the custom Select Country screen and the console changes were
not exercised live (see "Live acceptance" below).

- `hoi4_launch` with `-debug` fails at once when the game reports a MAP_ERROR (it waits on an OK dialog),
  with the error lines from `error.log`, the dialog text if OCR reads it, and a screenshot, instead of waiting
  for the launch timeout. A normal launch lists the lines as `map_errors`.
- `hoi4_new_game` clicks START again at most three more times (30 s apart) when the ready screen stays up, then
  fails with `start_not_registered`. The result reports `start_retries`.
- `hoi4_new_game` goes through a mod's own Select Country screen: it recognises it by its heading or by a
  confirming button next to Back to menu, clicks the country by name and the button, and continues from the
  ready screen. When the screen offers neither, the call stops with `custom_country_screen` and the text it saw.
- The console opens over an open sea-region panel and over a total conversion's own interface. A toggle that
  visibly changes the console area counts as opened when the console frame cannot be seen (it is closed the same
  way in the same call, and `keep_open` is refused in that case), and `hoi4_console` closes open windows with
  Esc once before giving up (`console_not_open`).

### DLC without the Steam client

- `hoi4_prepare` (Python, test mode): copies `launcher-v2.sqlite` and `dlc_signature` from the normal user
  folder into the run's user folder with a byte-exact backup, so a launch without the Steam client keeps the
  DLC. `hoi4_shutdown` (or `hoi4_prepare action=restore`) puts the folder back and never overwrites a file
  that changed after the copy. `hoi4_launch prepare_dlc=true` does both steps. The README explains the launch
  order (prepare, launch, test, shutdown). New config key `dlc_source_dir`.
- `docs/tools.md` regenerated from the registry (it had drifted behind `hoi4_front`, `hoi4_memory` and others).

### Smoke tests and checks (R-5)

- `hoi4_check_trigger` (test mode): evaluates a trigger block in the running game for a country (or a state)
  and returns true or false with the unmet condition. Each top-level condition is asked on its own through the
  console (`eval_effect` wrapping an `if` that logs TRUE or FALSE to game.log), and a false `OR`, `NOT` or scope
  block is explained by its children.
- `hoi4_check_focus` (test mode): is a national focus selectable for a country? Reads the focus from the game
  and mod files and asks the game about: already completed, each prerequisite group, each mutually exclusive
  focus, every condition of `available` and `allow_branch`; a holding `bypass` is reported. Not checked: a focus
  already in progress, focus slots, political power.
- New test-mode tool `hoi4_sweep_loc`: sweeps the map and the panels for `[missing_key]`, raw localisation keys, unresolved `$VARIABLES$` and `[Root.GetName]` commands and colour codes shown as text through OCR, and lists the localisation warnings that `error.log` and `text.log` gained during the sweep.
- `hoi4_smoke_namespace` (test mode): fires every event `<namespace>.N` through the console, answers each option
  of its window (one firing per option), takes the decisions of a category or id prefix through the decision
  panel after checking their conditions with the game, and reads the new `error.log` lines after every step.
  One report (Markdown and JSON under `artifacts/`) lists per event and decision what appeared, what was
  answered, the unmet condition of a decision that could not be taken and the error lines. State, unit leader
  and character events, targeted decisions and missions are skipped with the reason. `dry_run` lists the plan.

### Live acceptance (Windows, HOI4 1.19.4.2)

Run on 9 November 2026 with the installed 1.4.0 candidate, a scratch user folder, no mods unless stated, and no
console, save edit or memory write.

- Install and `selftest` pass; the server answers 52 tools. A normal debug launch reaches the main menu in 88 to
  129 s; `hoi4_status` and `hoi4_screen` report the running game and `main_menu`.
- `hoi4_prepare` / `prepare_dlc`: both DLC files are copied, `error.log` has no "Could not find DLC", the main menu
  shows the DLC icons, and the restore removes both files and leaves the real user folder byte-identical.
- `-debug` launch of a scratch mod with province 221 removed from its strategic region fails with
  `map_error_on_launch` about a minute after the start. The log line reads
  `MAP_ERROR: The province 221 -  has no strategic region assigned.`
- `hoi4_new_game` starts a game (1936.1.1.12) for two countries in 9 to 27 s with `start_retries` 0.
- Not confirmed: the START retry (never needed), the custom Select Country screen (Old World Blues and The New
  Order: Rises Again both failed to load their map on 1.19.4.2 with their own script errors, so no total
  conversion could be reached), and every console-based tool (`hoi4_console`, `hoi4_check_trigger`,
  `hoi4_check_focus`, `hoi4_smoke_namespace`, `hoi4_sweep_loc`), which the run did not use.
- Found, not fixed in this release: at a 2560x1440 game window the capture and OCR frame is 1920x1080 and
  clicks go to unscaled coordinates, so menu clicks miss (use a 1920x1080 window); after a resign 1.19.4.2 shows a
  "Playthrough Overview" window whose Exit to Menu button `hoi4_new_game exit_to_menu` does not click;
  `hoi4_shutdown` can return before the process has exited and then leaves the DLC files for
  `hoi4_prepare action=restore`; `hoi4_launch` waits for its timeout when the game crashes on a map error
  instead of reporting the crash.

### Known limits

Windows only; windowed or borderless at 1920x1080 and interface scale 1; the screen language of the game must
match the OCR language; the campaign tools were verified on the vanilla interface with one large mod; the phase 4
exit check was not repeated end to end on the final code and the two-year campaign runs of the plan were not made
(see `docs/STATUS.md`).

## 1.3.0 - 2026-11-05

The native Linux runtime gets the macOS management toolset on HOI4 1.19.4.1:

- `hoi4-live-native` for Linux x86_64 now accepts only HOI4 1.19.4.1 (GNU build ID `2265e6e7...`) and
  binds about 120 tools with `--bind-management`. 104 of them were run live against the Linux game,
  including a declared war ([Linux live verification](docs/dev/LIVE_VERIFICATION_LINUX_1_19_4.md)).
- The macOS build gets the fixes found on Linux (air mode detection, the intelligence agency,
  "Delete task force" and "Agency Created!" pop-ups, stable confirmation clicks).
- The Windows Python package is unchanged apart from its version.

### Native runtime (Linux)

- Linux accepts HOI4 1.19.4.1 x86_64 (GNU build ID `2265e6e7...`) and no longer 1.19.3.
  `--bind-management` binds the full management toolset (about 120 tools) to the owned X11 window.
  `--bind-input`, the 1.19.3 clock and research binding, refuses with `legacy_binding_retired`.
- The tools read the game through `native/layouts/linux-2265e6e7c1f527bf4b1f2c4b4ca3efd4371dc082.json`,
  generated from the macOS build by `scripts/gen_linux_layout.py` (now with a monotone check, a
  bracketed gap fill and `--live`) plus 305 entries checked in the running game, each with its
  evidence (`scripts/data/xlayout-live-1.19.4.1.json`). The core Linux readers moved from 1.19.3 with
  `scripts/linux_build_migrate.py`.
- Live verification on Linux: 104 tools run against the game, including a declared war with fronts,
  offensives and battle plans, air, navy, special projects, the intelligence agency, events and the
  plan runner ([record](docs/dev/LIVE_VERIFICATION_LINUX_1_19_4.md)). Peace conferences and operatives
  were not reached on Linux. The older Linux-only GUI diagnostics written for 1.19.3 refuse on
  1.19.4.1.
- Linux differences fixed: view and popup roots, the fleet panel, navy leaders, trade offers, MIO and
  scientist windows, special-project state machines and the libstdc++ breakthrough map, diplomacy
  action dialogs, event windows, and edit boxes (their text is read from the editor's UTF-32
  `std::wstring`).
- X11 input: modifiers are held 150 ms around a key or click and presses last 60 ms; wheel scrolling
  (one notch per 120 pixels) is verified. Captures of a window partly off screen read the visible
  part from the root window. X11 connections fall back to the abstract socket (WSLg). The launcher
  can seed `dlc_signature`.

### Native runtime (both platforms)

- Strategic air mode is detected from the large air base button; the region probe clicks off the
  capital's star.
- The agency's creation state comes from its cancel button, and Create Agency's logo window is found
  through the agency view. "Delete task force" (`CConfirmDeleteUnits`) is confirmed and "Agency
  Created!" is dismissed as a notice. Confirmation buttons are clicked only once their position is
  stable.
- Fleet region names go through the layout table, and the breakthrough value is read as an i32.

## 1.2.0 - 2026-11-02

HOI4 1.19.4.1. The Windows runtime gets the 1.19.4.1 fixes below. The native runtime ships for the
first time as experimental downloadable builds:

- `hoi4-live-native` for macOS (Apple silicon, ad-hoc signed with the debugger entitlement): the
  full management toolset on HOI4 1.19.4.1 macOS (Mach-O UUID DFA875A5), about 120 tools.
- `hoi4-live-native` for Linux x86_64: the narrower Linux toolset (telemetry, focus, research,
  production and construction). It accepts only HOI4 1.19.3 (GNU build ID a4971c9e...); 1.19.4.1
  Linux builds are refused until their offsets are mapped and verified.

Launch environment for every launcher (Python `hoi4_launch` and the native Linux launcher):

- No Steam variable (`SteamAppId`, `SteamGameId`, `STEAM_COMPAT_*` ...) or Steam overlay preload
  reaches the game. The native Linux launcher also gives the game an empty private `HOME` inside the
  run directory.

### Windows runtime

- Live session on HOI4 1.19.4.1 (2 November 2026, Windows 11, `-debug`, 1920x1080
  borderless, three launches). Launch to the main menu took 81 to 139 s. A new 1936 game, the
  top bar, the console and `eval_effect`, popups, events, politics, the focus
  tree, production lines with an MIO choice and `hoi4_shutdown` worked after
  these fixes:
  - Console replies printed in red ("Unknown command", wrong arguments) are read.
  - The main menu is recognized when OCR garbles one of its buttons.
  - A server whose game exited can launch a new one: an exited bound process has
    no window and its binding is dropped.
  - A user folder without `save games/` reads as having no saves.
  - The game-font reader no longer fails on a crop with only small glyphs.
  - Auto capture retries PrintWindow every 15 s after a blank frame instead of
    staying on ffmpeg ddagrab, which timed out after a relaunch.
- Later fixes from the same session:
  - `hoi4_shutdown` confirms the exit dialog when a `-debug` GUI-inspector tooltip
    covers its OK button (#5).
  - `hoi4_new_game` waits for a fading-in main menu (#5) and clicks START again
    when the ready screen stays up for 30 s (#6). About one START click in five
    did not register.
- Seen on 1.19.4.1 and not fixed yet:
  - The `hoi4_diplomacy` view of a country whose state name differs from the
    country name did not open Find.
  - The console did not open over an open sea-region panel or over a total
    conversion mod's custom interface. Pressing the console key by hand worked.
  - Custom country-select screens stop `hoi4_new_game` at Select Country.
  - With `-debug`, a MAP_ERROR opens error.log in Notepad and an OK dialog over
    the main menu, and `hoi4_launch` waits for the menu until its timeout.
  - Without the Steam client the game finds no DLC in a fresh user folder unless
    `launcher-v2.sqlite` and `dlc_signature` from the real one are copied in, and
    Career Profile is unavailable.

### Native runtime (macOS and Linux)

- Add a dormant read-only Linux animation probe for the retained own Research
  root, with original ownership, membership, witnesses and expiry guards.
  A private three-sample gate observed changing values but still timed out at
  five seconds; preserve its uncertain Intent and clean closure. No public
  diagnostic tool, action permission or readiness change is enabled.

- Record the unified FEX profile's actual 1080p startup and own-state reads.
  The sole retained-goal Research action still timed out at five seconds;
  preserve its Intent, zero retries and clean ordinary closure. Add bounded
  Research-panel pair counts and last-result timestamps using already consumed
  errors, without new game reads, input, proof or deadline changes.

- Make the Research opening timeout fixture consume its captured original
  deadline after a known post-input pending read. Preserve the Linux CI failure
  where journal setup exhausted its former 200 ms test budget before input.
  Production deadlines, delivery classification and retry rules are unchanged.
  Make the FEX metadata-change fixture set an explicit timestamp after restoring
  bytes; rapid Linux writes can share a cached timestamp.

- Add an explicit hash-pinned private FEX configuration option to the Linux
  launcher, retaining cleared environment, ordinary ownership and unchanged
  input permissions. Preserve original file/directory identities through startup;
  refuse per-app overrides, duplicate fields, symlinks and replacements.
  Record the isolated mixed-loader comparison: unified forwarding passed both
  context methods while two stock GL1 negatives remain failures. This is not
  installed-game compatibility or campaign acceptance.

- Record the same-binary FEX capacity comparison at 1080p: the four-CPU, 8 GB
  trial still left one uncertain Research Intent at five seconds, with no retry
  or later settlement. Distinguish panel transition evidence from visibility,
  preserve the separate lease-startup refusal and verify ordinary closure.
  The fresh private harness uses a shorter lease with a repeated final margin
  check; no public permission, native deadline or readiness predicate changed.

- Distinguish fixed container-transition origins and first-result times in
  failure-only Research navigation diagnostics, without additional game reads.
  Preserve the complete report through a dedicated bounded 1 KB transport
  formatter. Record the fresh 1080p timeout: 16 ms dispatch, 4,958 ms readback,
  no accepted Research state, no retry and clean ordinary closure. The rendering
  cause and final panel state remain unknown.

- Add bounded in-attempt timing and readback counters to uncertain ordinary
  Research transit errors. Retain only fixed retryable codes; diagnostics grant
  no current proof, later settlement or input retry and leave journals and the
  original deadline unchanged. Record fresh 1080p setup verification, the retained
  transit timeout and successful ordinary cleanup through the exit-metadata gap.

- Add an internal durable ordinary Research transit and Linux W adapter, retaining
  the original Focus/production goal through busy slots. Persist Intent before
  once-only input; require a fresh retained-scope read after input idle, preserve
  uncertainty across reconnects, and quarantine input-bearing records on controller
  restart until recovery is qualified. Load its separate journal independently of
  permissions and block all other action domains. Twenty-six additional fixtures
  cover transaction, reader and internal cross-domain boundaries; no public tool
  or worker route is enabled. Legacy journal formats remain unchanged.

- Add an internal retained Linux Research transit reader that produces typed
  snapshots under original ownership, membership and deadline witnesses. Thirty
  sparse fixtures cover busy slots, natural completion and refused replacements.
  Legacy JSON, executable stages, journals and worker permissions stay unchanged.
- Record the lower-decoration 1080p Linux setup refusal before campaign Start
  or Research input. Compact lifecycle metadata allowed ordinary close despite
  oversized telemetry; retain the separate exit-time census cleanup failure
  and independent owned resource closure. No latency or campaign result is claimed.
- Make the standing-order idle-Research test publish one simulated day per clock
  poll, removing a CI feeder-thread race while preserving exact firing checks.
- Add an internal navigation-only Research transit identity that retains the
  original Focus/production goal and fixed deadline without an empty-slot or
  fabricated Research-assignment dependency. Eighteen fixtures cover busy slots,
  natural completion, identity changes and deadline handling. This does not add
  an executable route, worker permission or journal migration.
- Record the fresh 1080p no-recorder FEX comparison: structured reads passed,
  but the one Research opener remained uncertain at its original five-second
  deadline. Preserve the separate bounded-diagnostic cleanup failure and later
  exact owned resource cleanup. No retry or campaign acceptance is claimed.
- Join optional typed Linux construction selection to the retained complete
  queue in one witnessed read, preserving the original manager and catalog.
  Eleven additional fixtures cover inactive/requested transitions, replacement
  pointers, other valid templates and unchanged default reads. This grants no
  action or worker permission. Preserve the separate GL1 game-startup failure.
- Add an internal read-only retained construction-queue anchor with complete
  own-country, catalog and ordered queue identity checks under the caller's
  original deadline. Twenty-one synthetic fixtures cover both supported string
  ABIs. This does not enable placement or construction workers.
- Preserve bounded transport-delivery diagnostics on Linux Research errors,
  without changing error categories, action verification or uncertain-intent
  quarantine. Record the failed 1080p FEX adapter attempt separately from earlier
  lower-level input qualification; both owned diagnostic games are now closed.

- Add a dormant Windows read-only foundation with exact process/SID/file
  ownership, bounded PE identity and whole-batch failure handling. Portable
  fixtures check that full ownership inspection happens twice per batch.
  Include a Windows-only owned synthetic-child fixture; production build
  profiles remain empty, with no game adapter, input or tool registration.
  Replace the outdated Windows port guide with current support and acceptance.

- Add default-off Mac ordinary Find-button opening with retained target/queue
  identity, bounded route waits and strict historical replay. A recorded native
  1080p component verified one click in 603 ms without screenshots or pauses.
- Reject pointer actions when another window covers the intended point,
  including floating panels. Add independently checked printable-character
  admission and opaque construction handoffs. Introduce distinct queued-minimum
  plan syntax and scheduling; its native worker adapters explicitly refuse
  until the composite implementation is qualified.

- Add default-off Mac ordinary construction cancellation with immutable target
  ownership, fresh complete keyboard admission, exact inactive/full-queue
  readback and strict historical-only replay. Recorded native 1080p components
  verified one Escape in 686 ms and a separate zero-input replay in 76 ms.
  Preserve the intervening harness freshness-comparison failure and earlier
  refusals. Construction workers and campaign acceptance remain unfinished.
- Shorten the current Mac/Linux handoffs and retain their previous contents
  byte-for-byte in dated checkpoint archives.

- Extend internal pure Mac hit envelopes to exact animated-frame, masked-shield
  and progress-bar resources, with 36 additional fixtures. Preserve separate
  size/hit roles, unsigned masked edges, progress-bar bottom inclusivity and an
  explicit zero-angle trigonometric contract. No new reader, action or permission.

- Add internal pure Mac class-specific hit-envelope calculations with 32
  fixtures for scalar rounding, edge inclusivity, orientation and separate
  size/hit resources. Unknown or unsupported cases cannot become a miss.
  Record a private stationary 44,186-object graphical metadata census with
  complete field witnesses in 912 ms. Full GUI routing and placement remain
  unfinished; no MCP registration, input permission or release pin changes.

- Add optional resident Mac center-terrain evidence to `hoi4_construction_target`.
  Default reads stay unchanged; strict opt-in joins the fixed 1080p center to the
  requested own state within the complete snapshot. Native stationary MCP tests
  measured 2.360 ms median RPC versus 1.996 ms without the option, with no input,
  cursor movement, screenshots or pauses. Full-picker and placement authority
  remain false. Add retained clear-selection readback with eight offline fixtures;
  no Escape input or cancellation adapter is enabled.

- Record a native Mac Luna-medium ordinary placement component: one map move
  and one click, with a retained typed anchor proving exactly one military factory
  queued in own Brandenburg. Preserve the earlier mode-0 harness failure; the
  successful phase sends no repeated opener or selection. This private gate adds
  no public placement permission or worker action; full picker and campaigns
  remain unfinished.

- Add an internal Mac own-scene scope reader. Require complete ordered scene
  membership in fresh own division/fleet/task-force lists, exact types and owner
  tags; unknown entries refuse before candidate payload. Retained reads reject
  replacement country and membership before replacement object payload. Model
  intersection, map routing, placement and worker integration remain unfinished.

- Add optional Mac cached SDL source-point diagnostics with exact owned-window,
  getter and initialized absolute-mode checks. Default geometry reads stay
  unchanged. Stationary native MCP qualification measured 0.257 ms median RPC;
  the cached point differed from the OS pointer and grants no click authority.
  Add internal bounded one-projection terrain arithmetic; the captured center
  point reproduces bit-for-bit and joins own Brandenburg in a private prototype.
  Full picking, placement and worker integration remain unfinished.

- Add internal Mac ray arithmetic from independently recovered current-build
  projection, affine and normalization procedures, with bounded finite inputs
  and explicit scalar rounding. Eighteen debug/release fixtures and captured
  own-camera calculations pass. Rooted live map/camera metadata is verified;
  terrain picking, map placement and worker integration remain unfinished.

- Add default-off Mac `hoi4_construction_find_state`: an already-open verified
  box receives one owned decimal state ID and Return. Retain original typed
  control/state, complete queue and inactive selection throughout; quarantine
  possible partial input without retry or later settlement. A recorded Luna-medium
  native 1080p gate passed in 549 ms with a zero-input historical replay and no
  cursor moves, screenshots or observation pauses. Placement and worker integration
  remain unfinished.

- Support independently verified Mac keyboard receiver families and Standard
  parent/disabled gates. Keep exact ownership, complete ordered membership and
  final read witnesses; unknown handlers still refuse. Live delivery is pending.

- Fix Mac construction-opener canonical window comparison and distinguish active
  keyboard membership from reserved cache capacity. Preserve strict receiver
  checks; live shortcut delivery remains unqualified.

- Add optional Mac construction-choice callback observation: exact requested-item
  capture, complete single-observer membership and the separately observed
  disable-request flag. Default reads stay unchanged; this grants no input.

- Preserve positive Mac key-transport refusals before down without quarantining
  the controller. Keep ambiguous delivery blocked across reconnects; use the
  actual producer stage, never an error code or later UI, to distinguish them.

- Add opt-in current Mac construction-shortcut observation and a default-off
  `hoi4_construction_open` qualification tool. It sends at most one ordinary T,
  never toggles an already-selected panel, and keeps unknown delivery quarantined
  across reconnects. Strict receipts cannot use legacy reached-target settlement.
  No cursor movement or extra modifier-repair input; live qualification is pending.

- Validate independently recovered Mac GUI-registry backlinks before construction
  widget payload. Expose local root transition states and engine visibility
  separately; neither grants settled geometry or input authority.

- Add a separate typed Mac construction UI probe with independent panel owner
  links, canonical ordinary selection and complete choice validation before
  requested-control reads. Share the complete building catalog with target
  observations; retain explicit limits on visibility, special modes and input.

- Refuse unported Mac construction controls, Find/camera observations and queue
  UI labels before any process access. Keep the verified Mac queue, location
  and target readers available; preserve Linux UI behavior.

- Complete the retained Mac support-production request on the next game day with
  a fresh verified attempt, preserving its prior zero-input refusal and all
  eleven earlier receipts. The recorded Luna gate leaves all twelve entries complete.
- Add compact witnessed construction-target reads for Linux and macOS. Count
  the entire queue, bind the public template and own state, and expose incomplete
  evidence instead of zero. Replace the Mac adapter's first-page aggregate.

- Qualify Mac cycle admission with a verified factory step followed by a separate
  same-day production-cap refusal. Preserve the Pending entry, budget and full
  history; retain the preceding no-input foreground-check failure.

- Limit each Mac worker cycle to one input attempt so later actions cannot inherit
  an earlier action's nearly exhausted deadline. Preserve same-day continuation,
  daily budgets, readiness checks and Linux batch behavior.

- Qualify a same-controller Mac plan revision with Luna medium: preserve five
  completed receipts, add five assignments, fill all Research slots, and retain
  daily budget across reconnect. The 733-hour advance had zero observation pauses.

- Qualify the recorded Mac mixed standing plan with Luna medium at native 1080p:
  successive Focus handoffs, Research refill, a factory increase, reconnect and
  unchanged idle files. All five assignments verified with zero observation
  pauses. Preserve four earlier failed controllers; the two-year run and full
  campaigns remain outstanding.

- Bound discarded-read recovery in the typed Mac production path while retaining
  its original target, deadline and single input attempt. Add phase/stage failure
  diagnostics and preserve the fourth mixed gate's unresolved production intent.
  That gate stopped before any clock request; natural Focus completion remains
  unqualified.

- Correct the Mac Focus view's country field: exact-build code shows that zero
  selects the current player, while nonzero overrides that choice. Resolve only
  the positively verified own-player case and retain foreign-country refusal.
  Preserve the third mixed gate's visible-tree readiness timeout and unresolved
  intent; fresh input qualification remains required.

- Preserve the second mixed Mac gate: manual Focus, Research, factory allocation,
  reconnect and idle-file checks passed, but an inconsistent pre-input clock read
  quarantined notice dismissal before Focus navigation. Retain the unresolved
  intent. Bound read-only clock recovery to three retries within the original
  action deadline; never retry input or coherent scope failures.

- Preserve the first Mac Focus/Research/production worker gate: Research and the
  factory step survived reconnect with unchanged idle files, but Focus navigation
  quarantined an ownership mismatch after natural completion. Wait for positive
  own-tree readiness within the original deadline; visibility alone is no longer
  enough. Keep foreign-country refusal and the unresolved controller. This
  correction requires fresh live qualification.

- Add a default-off Mac daily Focus preview with coherent typed own-target
  evidence, retained target/status guards, and a fresh activation receipt.
  Queued Focus entries require natural completed membership before advancing.
  Busy same-day probes do not allocate sequences or rewrite plan files.
  Manual navigation passed a recorded 3.65-second gate; durable mixed-plan live
  qualification remains pending.

- Plan Mac Focus pans across a bounded grid of clear origins, using only the
  displacement needed to reveal the target. Preserve full-tree checks before
  mouse-down and the original five-second deadline. Optional read-only probes
  expose the predicted pan without granting input authority. Live qualification
  remains required; earlier uncertain attempts stay blocked.

- Avoid unrelated Focus renderer reads when checking or clicking one Mac node.
  Retain full item ownership/ambiguity checks and complete obstacle witnesses for
  actual panning. Add a stationary read-only `hoi4_focus_input_probe` with optional
  complete-pan diagnostics and explicitly scoped read counts.

- Include the current stage, elapsed time and requested pan count in Mac Focus
  failures. Distinguish a stage observation timeout from the original action
  deadline, retain native ownership refusals, and bound polling to both limits.
  This adds diagnostics for future attempts; the recorded timeout's stage
  remains unknown and its controller remains blocked.

- Bind Mac Focus clicks to the original own canonical objects and complete GUI
  witnesses, with a final check after cursor settlement and one original action
  deadline. Require complete drag-origin geometry and preserve mouse release on
  failures. The recorded single-attempt gate timed out with an unresolved intent;
  durable Focus and long campaign acceptance remain unavailable.

- Read Mac Focus progress as one complete typed, witnessed snapshot rather than
  merging independently paginated JSON results. Keep public completion pagination
  unchanged and preserve ownership, canonical membership and torn-read refusal.
  This is a read prerequisite; durable Mac Focus input remains unavailable.

- Record Mac component qualification for the corrected factory step, retained
  mixed-plan restart, idle-file stability and natural Research refill. Preserve
  the transient-read interruption and final naval-collection assertion failure;
  all three assignments verified, but a clean long campaign remains pending.

- Add the default-off Mac daily worker: durable ordered Research queues, an
  existing military line's single factory step, fresh digests, terminal events,
  explicit stop/join and retained-plan reconnect. Persist intent before panel
  preparation and require current typed assignment/allocation evidence.
- Load daily quarantine even with worker permissions disabled. Reject replaced
  production journals/progress and foreign owner history. Retain slot-wait state
  across reopen; join even when shutdown notification fails. Idle probes do not
  allocate sequences or sync the plan. The first live gate verified Research,
  then quarantined a production control change; mixed-plan qualification remains
  open. Settle the complete factory-button witness before dispatch and retain
  exact final guards, original deadlines and separate mismatch diagnostics.
- Refuse the unported public research-folder catalog on Mac before process
  access instead of reading Linux offsets and reporting a misleading GUI error.
- Recheck click cancellation after cursor settling and always attempt release
  after possible dispatch, preserving the original failure.

- Retain the Mac controller epoch across reconnects with exact campaign and
  chronology checks, a pinned private state file and single-writer exclusion.
  Reopening creates no lease; older nonempty journals require explicit migration.
- Share clock/gameplay input quarantine and retain failed journal writes. Bound
  research/production reads and input to the original action deadline; preserve
  nested guards and attempt drag release after cancellation or motion failure.
  Share the opened process handle across the server and controller.

- Add a Rust-managed native Mac window recorder with private output, bounded
  startup/finalization, explicit stopping, owner-loss handling and exact failure
  witnesses. Distinguish unchanged-display idle frames from capture loss. Preserve
  the first integration's observer-lifetime failure and its corrected live checks.
- Enforce the Mac game's exact recorded supervisor and parent relationship on
  reads and recording, without requiring a task port for ownership validation.
- Port the durable observation producer's own-country guards to the independently
  verified Mac layouts and canonical process timestamp. Generated Mac fixtures
  and a live read-only sequence/reopen check pass; Mac daily-worker input and
  full campaign acceptance remain unfinished.

- Refuse the Linux-only input-geometry diagnostic on macOS before reading any
  layout offsets. Verify the explicit refusal and own-country read on native Mac.
- Query the visible macOS window stack for focus checks during window sharing,
  preserving exact process and focused-window checks.
- Give discarded decorated-window diagnostic frames the recorder's structured
  transient error code. Process identity loss remains nonretryable. Record the
  successful Mac task-port binding and short continuous-window capture diagnostic;
  campaign acceptance remains unfinished.
- Preflight macOS task-port authorization without OS dialogs before requesting
  the owned task port. Missing approval returns a capability error instead of
  blocking MCP startup; no system policy or game binary changes. Record the
  user-authorized Mac switch and preserve the interrupted Linux qualification.

- Add an explicit pinned-build FEX 1080p input-validation profile, disabled by
  default. Require matching domain dimensions and retain existing ownership,
  lease, journal and readback guards. Rust-adapter live acceptance is pending.
- Record Luna medium entering vanilla historical Normal Germany at 1080p,
  successful own-state reads and stationary Research open/close qualification.
  Local MCP medians were 2.9–6.1 ms for overview/research/production in small
  paused-game samples. Retain private diagnostic video and setup failures;
  mixed-plan, two-year and full campaign acceptance remain incomplete.

- Record two actual ARM Linux/FEX 1080p frontend startups in 43–51 seconds,
  clean ordinary window closes and explicit MCP menu-state refusals. Guest
  software rendering with temporary swap passed; preserve the prior graphics
  crash, OOM kill and slower GPU-offload comparison. In-game reads and translated
  gameplay input remain unqualified.

- Give the construction deadline fixture time for durable journal setup on
  Windows CI while preserving its original-deadline and one-input assertions.
  Record isolated FEX GL-forwarding failures and successful guest software GL
  context creation; neither is campaign acceptance.

- Use indexed Linux memory-map bounds checks for scalar and vectored reads.
  Reject unordered or overlapping mappings before indexing; retain guard-page,
  single-region, ownership, exec and final snapshot verification. A 4,096-region
  ARM Linux microbenchmark measured about 43x faster bounds lookup, not full MCP
  latency. Preserve the first actual FEX game's OpenGL initialization failure
  and pre-menu crash; translated campaign input remains unavailable.

- Add an explicit ARM64 Linux/FEX startup and reader preview. Pin the translator
  separately from the exact x86 game, retain original kernel ownership/witness
  checks, and validate complete guest load mappings at observation boundaries.
  Missing initial load coverage may wait within one deadline; conflicting or
  changed mappings refuse. Preserve fast scalar reads and unchanged native mode.
  Generated-child exec/restart and duplicate checks passed; translated gameplay
  input remains blocked pending actual HOI4 and native 1080p qualification.
  Retain the observed FEX FD-exec argument limitation and original test failures.

- Require the owned Research root to settle before Linux OpenPanel verification.
  Known post-input opening animations wait inside the original deadline and
  lease; changed identity, unknown states and pre-input errors stay strict.
  Keep the initial root binding and bounded timeout diagnostics without repeating
  input or broadening closing permissions. Fresh live validation is pending.

- Preserve Mixed004's background completion across three days and its separate
  local player-path failure. Mixed005's immediate close exposed the opening
  readiness gap before any close input; both runs were cleaned up and audited.
  The full mixed gate, completed restart and campaign acceptance remain pending.

- Bound replacement of torn mixed-destination/selected-identity snapshots to
  four whole reads, 25 ms intervals and one second within the original deadline.
  Keep guards, journal reservations and input outside recovery. Preserve bounded
  first/latest/recovered diagnostics in worker history, STOP and compact digest
  details without changing clean legacy shapes or retrying an action. Live
  validation remains pending.

- Preserve Mixed002's successful paused mixed assignment and subsequent private
  detail-contract failure. Mixed003 stopped before panel selection on a torn
  destination snapshot; neither run passed the full advancing-time gate. Both
  stopped audits found no unresolved input, no clock/pause actions and clean
  owned-process exit. The corrected private detail batch has offline coverage;
  it was not reached in Mixed003.

- Preserve Mixed001: production reached 11 and its departure to Research verified,
  then Research opening retained uncertainty during a known animation. Add a
  distinct continuation-animation readback wait under the original deadline;
  retain strict pre-input/identity checks and never retry input. Timeout errors
  retain rejected-read diagnostics. Mixed live acceptance remains pending.

- Pass ResearchClose002 with one Luna medium player: all 14 steps, 19 RPCs with
  zero errors, unchanged production/research, exact replay/no-op behavior and
  independent stopped recording/ownership audit. Two discarded producer tears
  recovered without repeating input. Retain ResearchClose001's earlier failure.
- Add default-off mixed Research/production worker routing with durable task
  selection, original destination/source pins, separate daily navigation budgets
  and shared restart quarantine. Both domain permissions are required; Focus
  combinations remain unavailable. Mixed-worker live validation is pending.

- Preserve ResearchClose001's pre-Intent torn-read failure and stopped audit.
  Recover only wholly rejected Research-close snapshots within bounded initial,
  candidate, final and pre-queue phases. Keep original state, lease/deadline,
  private journal proofs and input quarantine; never retry commands. Retain
  rejected read phases/causes and distinguish engine/window/GUI witness sections.
  ResearchClose002 subsequently passed closing; mixed live validation is pending.

- Add `hoi4_research_close`, a Linux ordinary-W preview requiring only Research
  permission. Preserve original own roots, slots, assignments, selected folder
  and tab across dispatch and readback; redact private bindings from public
  receipts. Already-closed requests are no-ops and verified replays stay
  historical. Uncertain attempts remain quarantined across restart. Known
  animations may settle within the original deadline without another input.
  ResearchClose002 subsequently passed direct closing; mixed live validation is pending.

- Pass Production008 with one Luna medium player: manual production closing,
  historical replays and no-ops, then a Research/Focus round trip with all 21
  production lines unchanged. All 18 steps, stopped journals, recording and
  normal exit passed. Report bounded validation in production capabilities and
  tool results; mixed-worker routing and full campaigns remain unavailable.
- Preserve Production007's incomplete gate: the builder supplied an obsolete
  Focus ID. Verify grant IDs against the live own canonical catalog before play.

- Add `hoi4_production_close`, an ordinary Linux panel-closing preview with an
  explicit `ensure_closed` target. Require settled shown production or an idle
  already-closed no-op; retain exact original identity, shared uncertainty
  exclusion and restart-safe receipts. Closing cannot count as allocation
  preparation or completion. Production008 verified bounded manual closing;
  mixed-worker routing remains pending.

- Pass Production006 with one Luna medium player: daily production allocation
  reached 14 factories across three days, respected the 2-step daily limit, and
  survived completed-plan restart without repeated input. Fresh final reads,
  stopped journals, recording, release and exact-process cleanup passed. Two
  read-only clock tears recovered in separate worker lifetimes. This is bounded
  Linux worker evidence, not campaign, universal routing or release acceptance.

- Preserve the incomplete Production005 gate: five verified production steps
  reached 14 factories across three days, then a historical `torn_read` ended
  the gate before completed-plan restart/no-replay checks. Stopped journals,
  recording, release and normal close passed independent audit.
- Separate known read-only scheduling clock tears from action failures in daily
  digest/details and STOP. Retain first/latest causes and recovery history for
  the worker lifetime; use the existing wake interval without retrying input.
  Other errors and uncertainty retain their behavior. Keep combined domain
  histories within the 2 KB summary limit with exact detail retrieval. Fresh
  live validation remains pending.

- Add an explicit default-off Linux daily production worker preview with durable
  original-line preparation, bounded one-factory steps across days, separate
  daily step/goal budgets, exact final allocation proof and shared uncertainty
  exclusion. Preserve progress, original failures and chronology through reopen;
  prohibit target reordering within an existing line queue. STOP and compact
  digests retain dated production history. Offline validation passed; recorded
  advancing-time worker acceptance and cross-panel handoffs remain pending.

- Add the standing-production completion foundation: private typed journal proof,
  exact original line/count binding, fresh canonical evidence and per-line target
  ordering. Historical replay and panel opening cannot complete an allocation.
  Durable fixtures preserve completion and budget through restart without input
  replay. This foundation preceded the worker preview above; neither replaces
  the pending advancing-time worker gate.

- Pass the recorded Linux Production004 gate with Luna medium: one ordinary
  panel opening, 10→11→10 factory counts, historical replays and no-input no-ops.
  Factory changes took 765/773 ms including readback. Recording, journal audit,
  lease release and normal close passed. This paused diagnostic is not campaign
  or release acceptance; macOS CI was queued when the Linux gate started.

- Verify Linux production opening with one recorded Luna medium ordinary click,
  historical replay and an already-open no-op. The factory increment refused
  before input; reuse the exact owned parent-position gate already supported by
  the opener instead of requiring null. Factory input and campaigns remain
  unverified; unknown gates and all existing blockers still refuse.

- Correct production input eligibility: the engine’s transient GUI-update phase
  is diagnostic-only for ordinary X11 input. A recorded Luna refusal exposed
  the incorrect prerequisite; static setter/caller evidence established its
  phase lifetime. Actual blockers and ownership checks remain enforced.
- Report specific observed production-opening gates on refusal without extra
  reads or input. Unknown fields remain explicit; authorization is unchanged.
  The first recorded Luna gate refused before input in 78 ms, so production
  live acceptance remains pending.
- Add opt-in Linux `hoi4_production_open`: an ordinary named topbar click with
  durable original panel identity and canonical readback. Already-open panels
  are no-ops. Opening and factory allocation share uncertainty exclusion, and
  existing factory journal records keep their format. Live validation is pending.
- Correct Linux production readiness to manager mode 2. The earlier value 5
  came from unrelated constructor update flags; static callback evidence exposed
  this error before live production acceptance. Require typed settings, menu and
  overview blocker checks for both opening and factory clicks; an unknown
  auxiliary manager object refuses input.

- Add opt-in Linux `hoi4_production_attempt` for one factory increment/decrement
  on an exact current own line in an already-open panel. Persist original
  identity/count before input, recheck the same callback/geometry and verify
  canonical own-line state. Uncertain results block every shared input domain;
  retries only observe the original target, including after journal reopen.
  Targets below one, bulk allocation and line creation are unavailable. This
  preview is fixture-tested; live production acceptance is still pending.
- Recheck X11 input state and window geometry after the final domain callback,
  before transmitting any buffered pointer input. A modifier or window change
  during a slow refresh now refuses without moving the cursor.
- Add `hoi4_production_controls`, a Linux read-only observation of an exact own
  equipment line's factory +/- buttons. Full handles and canonical equipment
  keys join the production row in one witnessed snapshot; named aliases,
  callback captures, local gates and equipment-selection dialogs are checked.
  Optional geometry reuses the existing typed renderer reader. It never opens
  the panel, moves the cursor or enables input. Line creation and live
  validation remain pending; the separate action preview is opt-in.
- Batch Linux GUI registry name reads shared by research, politics and
  construction. A fixture with 256 inline names now needs four name-lookup
  reads, plus the caller's pointer collection and final snapshot checks.
  External strings remain bounded and witnessed; ambiguous requested names,
  malformed collections and changed metadata refuse. The separate button,
  child-container and text registries retain their existing ownership checks.
  This is an offline-tested read optimization, not new live input acceptance.
- Apply the same recovery rule to the shared clock journal: seeing a different
  pause/speed state on retry does not prove the original key never applied.
  Keep the intent unresolved across restart until the target is observed, and
  retain readback/ownership failures as `action_uncertain`. Linux CI exposed
  this defect in the delayed-key regression; retries remain read-only.
- Preserve uncertain macOS action intents when dispatch or readback fails,
  including missing targets and unavailable UI. Restarted retries cannot clear
  an intent from a newly captured before-state: only an observed reached target
  can settle it. Diplomacy, air assignment, army splits and group creation no
  longer treat a missing dispatch verification as proof of unchanged state.
  The standing-plan runner returns unresolved actions to its caller after one
  same-ID settlement attempt, without trying another research choice or army
  move. Missing/nonterminal receipts also stop the runner; refusal diagnostics
  truncate safely at UTF-8 boundaries. These recovery changes have offline
  regression coverage and still need a recorded live recovery gate.
- Campaign actions on macOS (native MCP, Steam 1.19.3 x86_64 under Rosetta,
  Mach-O 089EA519), each driven by ordinary CGEvent input to the owned,
  front-most window, targeted from the live GUI tree and verified by fresh
  memory readback, with an idempotent action journal: time, research (with
  tree scrolling), national focus (tree panning), production lines (add/set,
  offered designs listed on refusal), construction, laws, designers and
  advisors, decisions, division training with deployment locations, army
  creation, army groups and field marshals, front and offensive lines
  (found by comparing captures before and after front-line mode),
  battle-plan execute/stop, event answers (including newspaper-style news
  windows), diplomacy (list, Justify War goal, sent actions), and air wings
  and missions. Reads add armies by group, unassigned divisions by state,
  states by name or country tag, open events and an open peace conference.
  Army groups, field marshals and army splitting (Shift range selection in the
  division list needs a real modifier event). Not yet supported: the peace
  conference itself and naval and invasion actions.
- Standing plans on macOS: `hoi4_plan` reads or merges the run directory's
  `plan.json` and `hoi4_plan_run` carries it out for a bounded time through the
  server's own verified tools under the caller's lease (events, research,
  focus, politics, decisions, training, production balancing, construction),
  returning early when a choice event needs the model.
- Army groups need field marshals: `hoi4_army_commander` now promotes a plain
  general (command-power cost, confirmation dialog) before leading a group.
  The construction panel and the strategic air region window are closed before
  every action, and training finds a template row by its drawn name when the
  game hides decommissioned templates.
- `docs/dev/WINDOWS_HANDOFF.md`: what the Windows port needs and what the macOS runs
  taught.
- A country-agnostic campaign playbook (`skills/hoi4-campaign-playbook/
  references/generic-playbook.md`): army caps, army groups and field marshals,
  templates, build-up, planning and encirclement, the peace conference and
  common mistakes, from a cited research run checked against the 1.19.3 files.

- First native macOS read. `hoi4_overview` now selects a per-build layout:
  Linux ELF a4971c9e or macOS Mach-O 089EA519 (1.19.3.0 c01a under Rosetta).
  On the owned 1920x1080 game on 18 October 2026 it returned the player, date,
  speed, pause, difficulty, historical AI, Focus and research slots in about
  0.4 ms (99 reads). The Mac offsets were mapped live from RTTI roots and value
  changes across unpause, speed and player switches, and kept in a private
  evidence table. The image search now reads the declared Mach-O load commands
  in full. Other macOS tools and all macOS input remain unported.
- Start the native macOS adapter. `platform::macos` attaches read-only to one
  owned game process (the x86_64 Mach-O build 1.19.3.0 under Rosetta) through
  its task port. It verifies the executable SHA-256 and LC_UUID, the process
  start time, path and non-root uid on every check, and finds the image by its
  Mach-O header and UUID. The reader decodes libc++ strings for this build. The
  binary must be ad-hoc signed with `native/macos/debugger.entitlements`, and
  the user must hold Developer Tools task access. No game layout is wired yet,
  so macOS tools still refuse.
- Run092 (18 October 2026, `b0b9b35`, package v87, Haiku 5.5 player, 512x288)
  passed the map placement gate for a coastal building. The server selected a
  dockyard, used the Find view to centre the camera on West Prussia (state 63)
  and queued one dockyard with one map click. place verified in 1.7 s with
  `{in_state 1, elsewhere 0, complete true}`. The open, select and place replays
  returned identical historical receipts, and a second place ID was a zero-input
  no-op. The final queue held exactly one dockyard of amount 1 in state 63
  (location kind state). In this game data a dockyard is a coastal-only state
  building, so the client-centre click needed no province target. The state's
  Find anchor was predicted offline at map position (3059, 1599): the rounded
  bounding-box centre of its provinces, which also reproduces Brandenburg's live
  anchor. That point is inside coastal province 9361, 8 map pixels from the
  nearest outside pixel, which is sea. The live anchor matched exactly, and the
  private broker required that match before any Find key or map click. Lease
  release, exit 0, recording and instance absence passed. True provincial
  buildings (naval bases, bunkers) remain untested.
- New fixtures: placement summaries count dockyard lines by state and
  province-located lines by the state their province joins.
- Run091 (18 October 2026, `7f0728c`, Haiku 5.5 player, 512x288) passed the
  map placement gate. ensure_open, select_building(arms_factory), find_open,
  find_query(64), find_activate(64) and place(arms_factory, state 64, amount 1)
  each sent one server-confirmed ordinary input with canonical readback; place
  verified in 1.9 s with `{in_state 1, elsewhere 0, complete true}`. The open,
  select and place replays returned identical historical receipts, and a second
  place ID was a zero-input no-op. The final queue held exactly one arms_factory
  of amount 1 located in Brandenburg. Lease release, exit 0, recording and
  instance absence passed. Provincial placement is not yet live-tested.
- Re-observe after a torn terminal witness. Run090 (v85) proved the placed
  arms_factory located in state 64 (`status_flags_raw` 6), but the confirmation
  read after input-idle tore in the panel's choice list and the stage recorded
  uncertainty, although the last whole snapshot had already reached the target.
  A torn confirmation read now restarts observation and idle confirmation within
  the same original deadline. A persistently torn witness never verifies.
- Prove construction locations of state buildings queued live. Run089 showed that
  one map click queued exactly one arms_factory line (amount 1, 15 factories), but
  its building status carried flag bits beyond the constructor's 2, so the location
  join refused it as `unsupported_location_status_flags` and the place stage
  stayed uncertain. The reader now takes province or state from bit 0, as the
  engine does. It still requires the exact embedded status, catalog ID and
  reciprocal building slot, and it reports `status_flags_raw`.
- Runs 087–089 (18 October 2026, Haiku 5.5 player, 512x288): ensure_open,
  select_building(arms_factory) and all three Find stages pass with the
  construction panel open. Run087 stopped on an over-strict broker check of Find
  receipts. In Runs 088 and 089 the place click was delivered and a new queue line
  appeared, but the verifier could not prove its location, as above.
- Add the opt-in `place` construction stage: with the canonical building
  selected, the construction panel shown, the game's Find view closed and the
  camera centred on an own state, one left click at the owned client centre must
  bring the queued amount of that building in that state to the requested
  total. The queue is read in the same snapshot, every line of the building
  must have a proven own location, and a click landing elsewhere never counts.
  Asking for an already-reached total is a no-op. Not yet live-accepted.
- Run086 on `3f3d731` passed the keyboard Find gate live at 512x288 with the
  Haiku 5.5 player: `find_open` (382 ms), `find_query` for state 64 (437 ms;
  first of 21 results was the state) and `find_activate` (303 ms) were each one
  server-confirmed ordinary input with canonical readback. Their identical
  replays were historical, a separate activate request was a zero-input no-op,
  and the camera look-at moved to Brandenburg's template position `[3008,
  1569]` with the view closed. Map placement and queueing are still pending.
- Run085 on `679f9e0` passed `find_open` live again; `find_query`'s readback
  refused because typing matched more than an arbitrary 256 results. Only the
  first entry is read, so the bound is now the reader's array limit, and a
  first-row/entry disagreement during refresh is reported as a torn read that
  post-input readback waits out.
- Run084 on `236e3bc` passed `find_open` live: one server-confirmed `f` opened
  the game's Find view with its edit box focused, and the identical replay was
  historical. `find_query` typed the digits but its readback refused, because
  recycled result rows keep their object only in a kind-specific field. The
  observer now reads rows by kind; `find_query` verifies the typed query and a
  refreshed first row, and `find_activate` refuses before input unless the first
  row is the requested state (a province can also match a numeric ID).
- Run083 on `10907e9` sent the first Find stage: the `f` shortcut was
  server-confirmed and the game's Find view opened, but readback compared the
  GUI text receiver with the edit box itself. In this build the receiver is the
  box's embedded receiver (as already proven for the Focus search box), so the
  stage ended durably uncertain and no further input followed. Focus is now
  read as keyboard focus on the box plus its embedded text receiver.
- Add three opt-in keyboard Find stages to `hoi4_construction_attempt`:
  `find_open` presses the game's own `f` shortcut for its map Find view,
  `find_query` types an own state ID's digits into the focused empty query, and
  `find_activate` presses Return to activate the verified first state row. Each
  is one durable ordinary input with same-snapshot readback: view visible with a
  focused text box, exact query and first state row, then a closed view with the
  camera look-at on the state's template position. Existing receipts and the
  public controls output are unchanged. Not yet live-accepted.
- Run082 on `62bcbab` passed the read-only Find view gate at 512x288 with the
  Haiku 5.5 player: all calls succeeded in about 32 ms with no input. The start
  camera's look-at `[3010, 9.5, 1568]` sits about two map units from
  Brandenburg's state-template position `[3008, 1569]`, the unopened Find view
  reported hidden with no results, and a foreign state's anchor stayed unread.
  Opening, typing, result rows and placement remain unexercised.
- Run081 on `350a633` passed preflight (no torn snapshot) and the Find view
  observer's first live call named the real type at the state's anchor field:
  a state template (`CStateTemplate`), not a province. The observer now reads
  that template's map position, which the game's camera centring uses. No input
  occurred; recording, clock gates, release and closure passed.
- Run080 stopped at preflight: the pregrant read-only `hoi4_construction_controls`
  read returned the recurring opener torn read (`read=171; size=4;
  changed_byte=1`). No grant or player call happened. Every such refusal so far
  followed a root click on the construction opener, with the pointer left over
  that button; its hover state is the likely changing field (unproven). The
  read-only construction controls and Find view tools now use the same bounded
  whole-snapshot recovery as action pre-input reads and report discarded
  snapshots.
- Run079 on `e58058b` tested the read-only Find view observer at 512x288 with the
  Haiku 5.5 player. Its first call refused with a shared type-check message, so
  no Find view, camera or anchor values were obtained. Recording, four clock-skew
  gates (all under 0.04 s), lease release, normal exit and exact-process closure
  passed. The observer now names the object and its image-relative type on any
  type refusal.
- Add read-only `hoi4_construction_find_view`: the game's Find view state, first
  result row joined to the state catalog, camera look-at and an optional own
  state's anchor province, as groundwork for map placement. No input; live
  agreement pending. Record the 1080p calibration finding: an owned 1920x1080
  game stayed on Loading GUI for over 30 minutes on the QEMU TCG VM, so live
  runs stay at 512x288 there until a KVM or native host exists.
- Run077 on `5e61fec` passed the bounded Linux construction action gate: one
  ordinary click opened the construction panel (1.59 s) and one selected the
  dockyard (0.85 s), each with server-confirmed delivery and canonical readback.
  Both identical replays returned the historical receipt without input, and both
  no-op requests verified with no delivery. Each action discarded exactly one torn
  `opener` snapshot after intent and before input, then used a fresh coherent
  read. Lease release, normal game exit and exact-process closure passed. The
  recording failed: a guest clock step made ffmpeg spend its run filling
  duplicate frames, so the grant window is not on video. This is a construction
  action gate, not campaign acceptance. The player was Claude Haiku 5.5 at medium
  reasoning.
- Record Run076's repeated pre-input construction refusal: controls passed in
  72 ms, then opening refused in 114 ms with `section=opener; read=171; size=4;
  changed_byte=1`. Empty action journals prove no input. Canonical release,
  finalized recording, normal game exit and exact-process closure passed.
  The request-relative ordinal alone does not identify the semantic field.
- Bound construction pre-input torn-snapshot recovery to four whole producer
  reads, one second after the first rejection, 25 ms intervals and the original
  lease/call deadline. Explicit initial, candidate, before-intent, after-intent
  and final dispatch-check phases preserve rejected-read diagnostics. Context
  acceptance, predicates, scope/point checks, journals and input never retry;
  post-input readback is unchanged. Live action acceptance remains pending.
- Record Run075's first construction-action refusal: the initial controls read
  passed in 44 ms, but `ensure_open` returned `torn_read` before durable intent
  or input. Luna stopped, released control and made no further game observations.
  Four empty action journals, finalized recording and normal closure were audited.
- Add opt-in construction witness diagnostics identifying the producer section,
  first-read ordinal, read size and changed-byte position without addresses or
  payload. Witness checks still refuse unchanged; no automatic retry is added.
  Run075's exact changing field remains unknown.

- Add an explicitly opted-in Linux construction action adapter for ensuring the
  panel is open and selecting one canonical ordinary building type. Pin private
  witnessed identities and the original point before one ordinary click; verify
  canonical readback and persist no-ops, historical receipts and uncertainty.
  Construction uncertainty blocks all shared input adapters and background plans.
  Live action acceptance and map placement remain pending.

- Record Run074's single combined construction read: five successful player RPCs,
  correct lease/capture ordering, 81 ms controls response and zero player input.
  Preserve both false local dispatch gates and the recording-manifest cleanup
  race; finalized recording, canonical release and normal process closure passed.
- Observe Standard's optional parent gate only after joining the exact named own
  window's typed position object. Unknown pointers/types remain unavailable.
  Add durable EnsureOpen/SelectBuilding stage foundations with pinned identity,
  no-op handling, once-only dispatch and persisted uncertainty/refusal causes.
  The separately opted-in adapter above uses this foundation; live action
  acceptance is pending.

- Record Run073's failed combined controls read: correct lease ordering, one
  capture, zero player input and `Unique construction control names required`.
  Correct the overstrict registry policy to require only the requested name to
  be unique, including location text. Preserve full bounded validation and final
  witnesses; the exact failing collection/name remains unknown. Run074 later passed the corrected lookup.

- Add read-only `hoi4_construction_controls` for one canonical building ID.
  One witnessed snapshot joins the nested topbar opener, catalog-backed choice,
  exact callback bindings, local blockers and optional typed geometry. Unknown
  controls remain explicit; no construction input or routing authority is enabled.

- Add optional canonical construction-selection readback under `include_ui`,
  with fresh catalog/ordinal checks and explicit unsupported modes. Static and
  generated evidence only; no construction input is enabled.

- Record Run072's paused dockyard state 56/Weser-Ems label comparison, with
  35–37 ms UI reads and zero player inputs. Preserve the late lease acquisition
  as a protocol deviation rather than a clean pass. Retain the setup menu
  misclick/close and early campaign-unavailable response. Audit canonical release,
  empty action journals, finalized recording and normal owned process closure.

- Add optional `include_ui` construction observations. Within the same witnessed
  snapshot, join exact own panel rows and both full handle copies to located own
  building lines before reading the named location text. Preserve default-off
  behavior and queue-index pagination. Stored UI text and local flags do not
  establish freshness, name agreement, eligibility or input authority.

- Add optional `include_location` to construction observations, default false.
  Selected state/province IDs require own ownership and control, current catalog
  joins, exact embedded status and reciprocal building/template membership.
  Preserve unsupported-location reasons and validate all witnesses before paging.
  Static/generated evidence only; live location comparison remains pending.

- Add read-only `hoi4_construction_queue` with full own-queue validation before
  paging, exact building/railway types, snapshot-scoped handles and canonical
  building keys. Independently distinguish cost from produced work, retain
  conversion/repair/allied flags, and reject stale or foreign-owned payloads.
  Run071 verifies one dockyard across advancing days with stable identity and
  increased produced work: 14 Luna RPCs, zero errors and 31–39 ms queue reads.
  Preserve manual setup's refused inland placement and startup reader error.
  Precise UI comparison, railway payloads, locations, allocation and construction
  input remain pending.

- Pass Linux run070 with one Luna medium player: the worker completes Rhineland,
  searches and starts the Four Year Plan, and preserves receipts/budget through
  restart without duplicate input. Independently audit 12 verified Focus input
  pairs and two assignment reservations; retain one read-only busy retry and
  recovered torn reads. This is bounded automation evidence, not a full campaign.

- Preserve Run069's interrupted initial segment and failed worker continuation.
  Correct the search reader's null country-override handling using the exact
  Linux binary's positive-player fallback, with own-country validation and
  witnesses retained. Add compact search predicate diagnostics; the corrected
  worker route passed run070 without identifying run069's missing predicate.

- Verify full manual Focus search-to-View in Linux run068, including three Tab
  steps and exact historical replays. Add optional explicit `focus_search` hints
  to daily Focus plans with durable ordered-chain validation and unchanged
  serialization for existing entries. Worker live validation remains pending;
  failed/uncertain chains and existing query text are never replayed or replaced.

- Verify Focus search text and two ordinary Tab selection steps in Linux run067.
  Preserve the third step's torn-read refusal before intent, with no pending
  action. Extend bounded snapshot recovery to the three pre-intent search read
  phases, preserving their diagnostic causes and the original action deadline.
  Ownership, state predicates, journaling and input are never retried.

- Preserve run055's passing paused geometry and run056's failed advancing
  second-Focus View, including its exact capacity boundary and actual Rhineland
  membership. Increase only the opt-in Focus position allocation cap to 16,384;
  keep total pointer reads, ordinary/root bounds, ownership and input checks.
  Live successive-Focus verification of the correction remains pending.

- Add optional base equipment keys to authenticated own production lines, with
  fresh reviewed catalog membership, exact type/intern joins and full snapshot
  witnesses before paging. Explicit unavailability covers unsupported variants
  and types. Custom variant identity, allocation and live UI validation remain
  pending; generated Linux fixtures do not establish live behavior.

- Keep portable geometry tests independent of Unix-only journal helpers. The
  persistence check stays in the Unix journal suite; the runtime is unchanged.

- Preserve run054's successful read-only recovery and failed successive-Focus
  gate. Three Four Year Plan View refusals occurred before input; their exact
  hierarchy limits were truncated and remain unknown. Canonical release,
  718.333-second recording and normal exit passed. Compress future policy
  diagnostics to retain all boundary quantities within the durable message bound,
  with no traversal, ownership or retry-policy change.

- Discard and retry torn Focus readiness snapshots before navigation or assignment,
  sharing the existing four-read/one-second bound. Recheck authority and day for
  each read; preserve rejected-read diagnostics in the worker's historical report.
  Invalid state, ownership loss and possible input never gain retry authority.
- Preserve run053's failed successive-Focus gate: five read-only refusals across
  game days, one Rhineland assignment, no Four Year Plan attempt, canonical release,
  622-second recording and normal exit. Run054 later exercised read-only recovery.

- Verify actual Rhineland Focus completion in run052, followed by same-plan
  restart/STOP without duplicate input. Preserve historical background read
  diagnostics and distinguish STOP's last-attempt-day budget from current-day
  digests. Recording and normal exit passed; full campaigns remain unaccepted.
- Describe shared stability errors as snapshot changes instead of research UI
  changes. Error codes, reads and retry policy remain unchanged.

- Scope Focus Start and selected-detail reads to the selected window and its
  Start button. View retains tree-node checks; ownership, canonical identity,
  Start callback/geometry and final torn-read checks remain required.

- Retain each new core NotQueued reason in its durable journal after later
  completion, and expose the refusal count/latest record in assignment history.
  Older missing reasons remain unknown; updates and restarts preserve budgets.

- Verify run050 actual research completion and same-slot queued refill over
  advancing game time, with one assignment reservation per day and unchanged
  restart receipts. Preserve both known-no-input navigation failures, an extra
  refused core reservation whose exact reason was not retained, and read-only
  busy/torn/deadline refusals. The 1,982-second recording and normal exit passed.
- Add the read-only `hoi4_focus_completed` preview. Its bounded own canonical
  membership reader follows the current engine predicate independently of GUI
  state; run052 later verified actual Rhineland completion.

- Verify run049 worker research-to-Focus-to-research assignment and both explicit
  target-wait cases. Preserve Luna's initial stop over an omitted summary receipt;
  independent saved journals proved the earlier transition, and a separate
  restart/STOP supplement preserved all completions and budget 3/3/0 without replay.
  The 561-second recording and normal owned exit passed. Completion over game time
  and full campaigns remain unaccepted.
- Mark the bounded reverse route as live-validated and clarify that Focus details
  contain the latest preparation summary, not the full navigation ledger.
- Separate current continuation instructions from preserved historical checkpoints
  and refresh preview/setup documentation around the current verified behavior.

- Add bounded fresh read-only Focus navigation readiness before any intent or
  reservation: at most four reads, a one-second retry window and the unchanged
  absolute deadline. Positive preflight remains mandatory; reader/context errors
  propagate and uncertain actions are never retried. Run049 passed the combined
  route; no evidence establishes whether the readiness retry branch fired.
- Preserve run048's pre-input Focus navigation refusal, two completed research
  assignments and budget2/3/1. Recording and normal exit passed; reverse navigation
  and successful assignment-target waits remain unaccepted.
- Retain bounded observed mode, roots, blocker counts and selection-state facts
  in future Focus navigation refusals. No new reads or input/retry changes.
- Add a separately typed research-to-Politics preview with positive own panel/tree
  facts, both domain permissions, preserved active Focus and durable nonreplay.
  Existing open-Politics semantics and old receipt serialization remain unchanged.
  Recorded reverse-transition validation passed run049.
- Verify run047 worker-only Focus-to-research assignment and adjacent same-plan
  restart/STOP, retaining both completion IDs and budget2/2. Preserve its one
  known pre-input SelectSlot retry; recording and normal exit passed.
- Add an explicit `until_assignments` target to the read-only server wait. It
  matches the first accepted snapshot and requires all requested active Focus
  and research-slot IDs, avoiding a missed-change timeout after work finishes.
  Successful and already-matching cases passed run049; run048 preserves
  historical-timeout evidence.
- Correct two uncertainty tests to inspect persisted bytes after releasing the
  journal lock. All nine Windows/Linux/macOS CI jobs passed the test-only repair;
  production locks and no-replay assertions are unchanged.

- Preserve run046's unresolved OpenFocus intent and worker quarantine. No Start,
  handoff, research or restart was reached; recording and normal exit passed.
- Retain bounded original causes for Focus/research readback, context, idle,
  authority and commit failures after possible input. They remain
  `action_uncertain`; journals, guards, deadlines and nonreplay are unchanged.

- Verify run045 public Rust ClosePolitics, identical historical-receipt lookup
  without new input, and research assignment while retaining active Rhineland.
  Recording and normal exit passed; no focus completion over game time is claimed.
- Add an opt-in automatic Focus-to-research worker handoff using fresh own-state
  checks and the shared guarded close executor. Retain its durable preparation
  history across restart without spending or resetting assignment reservations.
  Run047 passed combined-plan validation; the reverse direction remains pending.

- Preserve run044's terminal nonqueued Focus Start and consumed budget. No retry,
  close stage or research input occurred; recording and normal owned exit passed.
- Label Focus torn-read refusals with bounded static sections and known relative
  fields, without process addresses, memory payloads, new reads or weaker checks.

- Expose the guarded ordinary `close_politics` Focus stage after run043 verified
  the Q transition and subsequent Rust research assignment. Retain active-focus,
  local-blocker, lease, deadline and durable uncertainty checks; automatic worker
  handoff and the new Rust close-stage live gate remain pending.
- Preserve run043's initial stale pre-input refusal. A distinct guest-local
  diagnostic passed with the unchanged freshness limit, followed by five verified
  research stages (four input stages and one no-input category result). Recording,
  independent lease readback and normal owned exit passed.
- Record run042: read-only Focus UI before lease acquisition and after worker
  Start; immediate restart/STOP retained completion and durable budget 1/1.
  A duplicate update returned nonqueued `input_busy` and was not retried.
  Recording integrity, independent lease proof and normal owned exit passed.
- Derive STOP's historical budget from checked durable state, including after an
  immediate worker restart. Preserve unknown days and all consumed reservations;
  return explicit unavailability if storage cannot be verified.
- Add compact read-only `hoi4_focus_ui` for the owned canonical focus, managed
  mode, local roots and complete own blocker counts. It needs no input lease and
  exposes no command authority; the bounded run042 observation gate passed.
- Record run041: worker-driven Focus Start, active-focus waiting, idempotent plan
  update and two restarts without replay or budget reset. Five digests stayed
  below 2 KB, with eight exact historical detail lookups. Recording and normal
  owned exit passed; full campaign acceptance remains open.
- Keep overflowing daily histories in an exact read-only detail snapshot while
  returning a bounded summary with fresh counts, budget, completion counts,
  quarantine and historical failure codes. Stale detail IDs fail explicitly.
- Preserve Focus transport refusal causes without changing terminal NotQueued
  classification, reservation budgets or replay rules.
- Record run040's nonqueued Start, pending assignment and digest overflow.
  Lease release was verified; host restart interrupted recorder/close cleanup.

- Compact matching completed Focus Start by reference and omit only its successful
  preparation, retaining error history. Run039 verified one original-reservation
  pre-input retry and completion, then stopped on digest overflow before update/restart.
- Report durable assignment completion separately from fresh observations and
  batch receipts in digest/STOP. Preserve latest completion and counts when
  optional IDs truncate; reserve essential counts before filling the 2KB bound.
- Add a runtime-disabled typed ClosePolitics foundation with exact active-focus,
  settled mode/root and blocker guards. Live shortcut and panel handoff acceptance
  remain pending.
- Record run038 worker-driven Rhineland Start and durable assignment completion
  with one consumed attempt. Preserve the player reporting failure: digest
  historical IDs obscured completion, so update/restart were not attempted.
- Bound proven pre-input Focus Start torn-read retries inside the same in-flight
  reservation/request, preserving the original cause, history and daily budget.
  Surface core refusals beside preparation in digest/stop output.
- Return explicitly historical timeout evidence when a later wait sample misses
  its deadline. Discard late payloads; initial and real scope/ownership errors
  retain strict refusal behavior.
- Record run037 verified worker preparation through View, followed by a known
  nonqueued Start `torn_read` that exhausted its single reservation. Preserve the
  wait-deadline refusal and missing core-cause summary; worker acceptance is open.
- Wire a default-off daily Focus preview with separate owner/request permission,
  ordered heads, active-focus waiting and unchanged shared assignment budgets.
  Retain actual verified evidence when late returns require durable quarantine.
  Worker live validation and cross-domain UI handoff remain pending.
- Add bounded connected components and multi-source breadth-first search over
  supplied public/generated topology, with explicit truncation and deterministic
  source ties. The helper has no game-state producer or campaign action adapter.
- Pass recorded run036 exact Rhineland selection and one ordinary Start with
  canonical active-focus readback. Keep full campaign acceptance open.
- Add disabled daily Focus foundations: borrowed executor, strict Start receipt
  conversion, ordered head and separate durable preparation ledger. Worker
  enablement and cross-domain UI handoff remain separate gates.
- Add a compact exact selected-focus window observation after a fields-present
  parsing failure in run035. Keep all original witnesses and action guards;
  label selected-only listener provenance without claiming an absent NOOP.
- Add read-only own equipment-line pages with complete collection validation,
  lossless snapshot-scoped handles and separate signed factory counters. Unknown
  layouts expose bounded metadata; equipment joins and allocation remain unavailable.
- Record worker-only four-slot research assignment, idempotent plan updates and
  restart without resetting the consumed daily budget. Ordered queues now retain
  pending slot heads; refill after a technology finishes still needs live validation.
- Record exact focus selection with witnessed hierarchy/cache closure. Earlier
  runs stopped before Start on unavailable bindings. Bounded diagnostics identified
  a selected-only listener; its narrow
  event binding and the prior two-listener binding now require selector zero.
  Run036 subsequently verified one ordinary focus Start, as recorded above.
- Prefilter occupied research slots using a complete witnessed canonical probe.
  Fixture reads fall while occupied and increase while idle; live latency is unverified.

- Add witnessed own-focus command context, local UI facts and private Sprite
  point preparation. Keep public defaults unchanged; focus dispatch remains
  unavailable. Record one successful industry-category switch/no-op and a later
  electronics verification timeout, with durable quarantine and no retry.
- Combine category verification's canonical research and UI evidence under one
  witness set. Reduce generated logical reads by 58.5% while retaining validation,
  deadlines and replay policy; live latency verification remains pending.

- Add bounded own research UI diagnostics with exact widget/slot joins, primary
  button/render metadata and repeated structural witnesses. No click points or
  input authorization are exposed; installed-game validation is pending.

- Add a fresh own research model with completed membership, canonical joins and
  signed active counters; progress units and eligibility stay unavailable.
  Correct the GUI diagnostic's derived `CGameGui` primary-type check after a
  real installed-game refusal. Own completed membership and GUI dimensions now
  pass installed-game checks; active progress units and click mapping stay unverified.
- Retry only transient torn observations within server waits, bind their own
  campaign context and refuse post-deadline retries or changed context. Record
  the optimized Luna clock endpoint and wait failure, then a fresh passed wait
  and verified pause. Campaign acceptance remains open.
- Start a separate Rust stdio runtime with owned Linux process reads, bounded
  focus/research/clock snapshots, explicit capability errors and server waits.
- Verify selected upstream ordinary actions with one Luna medium player; record
  the final pause timeout and quarantine. No clean campaign acceptance is claimed.
- Measure Rust and guarded Python over the same persistent SSH path: 7.5 ms
  versus 294.9 ms median for 20 live overview samples each.
- Add Rust tests and a three-OS CI matrix.
- Add durable action receipts with restart/replay quarantine and a Linux X11
  keyboard fallback building block. Recovery and isolated Xvfb transport fixtures
  pass; live command tools and governor integration remain disabled.
- Add a persistent ordinary-user Linux launch supervisor, private authenticated
  reconnectable stdio clients, pinned-child shutdown and mutable mapping checks.
  Generated-child fixtures cover reconnect failures, hung termination, fresh
  allocations, permission changes, partial reads, identity changes and exit.
  Actual owned-game frontend reads and two client reconnects passed under the
  original Yama scope 1. Add a private boot/AT_RANDOM witness to refuse same-file
  exec at snapshot boundaries. Refuse failed worker creation without unwinding
  the owner or reaping during an active read; bounded socket connections avoid
  indefinite client hangs. Wait for the configured executable before publishing
  a child identity, fixing a pre-exec race caught by hosted Linux CI. Campaign
  commands remain unavailable.
- Add opt-in owned Linux clock control, an exclusive expiring controller lease,
  explicit Xauthority and display-peer verification, and fresh typed state
  readback. Refuse queued input while busy; synchronize shutdown with key pairs.
  Regression checks cover automatic pause, changing speed, stale no-op receipts,
  expired authority and malformed final pause bytes. Same-campaign load generation
  and full campaign acceptance remain unproved.
- Pass a recorded Luna medium Linux Rust clock test through 3 January 1936,
  including desired speed, unpause, server wait and verified pause. No screenshot,
  cursor movement or kernel-policy change occurred. Publish per-operation lease
  schemas after a rejected release argument; remove nested clock snapshot brackets
  while retaining structural and final ownership/exec checks.
- Port a bounded loaded technology-ID catalog with filtering/pagination and
  complete list/definition readbacks. Add own GUI pointer/dimension/scale
  diagnostics with unverified click mapping explicit. Neither invokes eligibility,
  exposes raw addresses or sends input; the installed catalog and GUI scale pass
  live observations without proving input conversion.
- Simplify README and preserve the existing Windows reference in a separate doc.
  Strategic commands, governor and Windows/macOS native adapters remain unfinished.


## 1.1.0 - 2026-10-11

Speed and long campaigns. 43 tools (new: `hoi4_clock`, `hoi4_standing`, `hoi4_peace`).

- Fast clock: `hoi4_advance` follows the telemetry's day records instead of pausing every two days and reading the date
  by OCR (a game day in 0.7 s instead of 3.3 s); `background=true` keeps the game running while the agent acts and
  `hoi4_clock` joins or stops the run. The clock stops by itself for the peace conference and answers notices.
- Standing orders (`hoi4_standing`): research, focus, construction and production queues the clock executes when their
  situation comes up (`research_idle`, `focus_done`, `focus_idle`, `construction_done`, `production_idle` ...).
- Telemetry schema 3: known and researched technologies, per-state factory levels and free building slots.
- Macros: `hoi4_construction plan`, `hoi4_production fill`, `hoi4_orders attack` and `batch`, `hoi4_peace`,
  `hoi4_diplomacy` `states` and `via`, `hoi4_focus` `if_idle` and `search`.
- Window guard before every campaign action; the clock state is restored after an action that left the game running.
- `hoi4_lock`: `record` (one JSON line per tool call with a time breakdown), `set_pace`, `set_images`.
- `hoi4_orders front/offensive/spearhead` leave an executing army alone unless `replace=true` (F1);
  `hoi4_status.game_mode` and refusal of console tools and manual saves in Ironman and multiplayer games (F2).
- Fixes: focus names with script placeholders, requirement groups and icons, the disabled Start button, NSB armour
  tiles, split panel titles, new army panels, the division designer's battalion lists, Find view OCR slips.
- Scripts: `scripts/bridge.py` (a persistent server for shell agents), `scripts/record_screen.py` (segmented screen
  recording with the GPU encoder).

## 1.0.0 - 2026-10-10

First release. 40 tools, live-verified on Hearts of Iron IV 1.19.2 with a large mod.

- Session and screen: launch, load, save and quit through the game's own screens; screenshots, OCR, tooltips,
  popups, input inside the game window under a shared desktop lock.
- Test mode: console, `eval_effect`, events, error and game log deltas, plain-text save queries and diffs,
  scenario reports, optional telemetry companion mod.
  Error-log lines the Paradox wiki explains (event timers, missing namespaces, duplicate event ids) carry
  `known_mistake` with the documented fix.
- Understanding: one state model of a country (telemetry, newest save, top bar) and a one-page briefing.
- Campaign mode: focus, research, production, construction, laws and advisors, decisions, diplomacy and trade,
  armies, battle plans, fleets and air wings, all verified on screen after acting.
- Campaign loop: `hoi4_advance` (run time until something needs a decision, answer events by policy) and
  `hoi4_journal`.
- Installer (`install.py`): private Python environment, launcher that needs no hard-coded Python, per-user
  registration for Claude Code, Codex, Cursor and OpenCode, upgrade in place, clean uninstall.
- Release archive builder and checklist (`scripts/build_release.py`, `docs/dev/RELEASING.md`).

Known limits: see `docs/STATUS.md` (the phase 4 exit check was not repeated end to end on the final code; the
two-year campaign runs of the plan were not made).
