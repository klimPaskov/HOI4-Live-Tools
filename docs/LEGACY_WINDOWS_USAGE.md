# Windows: the Python server

The Windows entry starts the Python desktop server. It uses the matching native reader automatically
for supported observations on HOI4 1.20.3.0.bb4c (9926). You can start a single-player game through the usual
launcher. The Python server still handles input, OCR, saves and logs.
See the [project README](../README.md) for other platforms.

An MCP server that lets AI agents drive a running Hearts of Iron IV on Windows: launch and load games, read the
screen (dates, popups, text, the top bar, tooltips, open panels, the map), run time while answering events, fire
events and effects through the console, save, query the plain-text save, read the error log, and know what is
going on: a structured state model and a one-page briefing of the player's country. It serves two jobs:

- **Feature testing** for mod developers: set up a state, trigger content, run time, capture every popup, read the
  log delta and the save, and get a report, with no human at the keyboard.
- **Campaign play**: an agent plays any country through the real interface: national focus, research,
  production, construction, laws and advisors, decisions, diplomacy and trade (phase 3), and the military:
  division templates, recruitment and deployment, armies, generals, front and offensive lines, fleet and air
  missions (phase 4); and the campaign loop (phase 5): run time until something needs a decision, answer events by
  policy, keep a journal, and follow the playbook in [skills/hoi4-live-campaign](../skills/hoi4-live-campaign/SKILL.md).

It serves 60 tools ([reference](tools.md)), including [test shortcuts](MOD_TESTING.md#test-shortcuts).
On 23 December 2026 a mod test on Windows with HOI4 1.20.3.0 passed
59 of 60 steps. Recorded campaign attempts with this server did not reach their goals. See [Status](STATUS.md).

## Requirements

- Windows 10 or 11, Hearts of Iron IV (Steam), run borderless, or in a window smaller than the screen, with the UI scale at 1.
- Python 3.9 or newer. The installer creates a private environment with `numpy`, `Pillow` and
  `opencv-python-headless` (downloaded from PyPI once, about 100 MB); the MCP protocol is implemented in the
  standard library.
- The Windows OCR English language component (installed with an en-US Windows display language; check with
  `hoi4-live-tools.cmd selftest`).
- `ffmpeg` on PATH (optional): the fallback screen capture (`ddagrab`) when PrintWindow returns a blank frame.
- For save queries: plain-text saves (`save_as_binary=no` in `Documents/Paradox Interactive/Hearts of Iron IV/settings.txt`).
  The server never edits that file; it reports when saves are binary.

## Install

The quickest route is the release archive:

1. Download `hoi4-live-tools-<version>.zip` from the [releases page](https://github.com/hoopsmc/HOI4-Live-Tools/releases)
   and unpack it anywhere (the folder is only the installer's source).
2. Run, from that folder:

   ```
   python install.py
   ```

   It copies the program to `%LOCALAPPDATA%\hoi4-live-tools\app`, creates the Python environment in `venv\` next to
   it, starts the server once to confirm it lists its tools, and registers it for your user in every coding client
   it finds (Claude Code, Codex, Cursor, OpenCode). Options: `--register claude,codex` (or `all`, `none`),
   `--prefix <folder>`; `python install.py status` shows what is installed and registered.
   Running it again upgrades in place and keeps your `config.json`, `artifacts\` and registrations.
   If you have 1.5.1, use this install command. Its old `hoi4-live update` command can remove
   `HOI4_TEST_MODE` from your Claude Code or Codex configuration.
3. Restart the coding client and check the server is listed (Claude Code: `/mcp`). Check the game side without
   touching the game: `%LOCALAPPDATA%\hoi4-live-tools\app\hoi4-live-tools.cmd selftest`.

The [HOI4 Agentic Setup](https://github.com/hoopsmc/HOI4-Mod-Setup) app installs the same release for you when you
select **HOI4 Live Tools** under the optional workflows, together with the playtest skill of the
[Agentic HOI4 Modding](https://github.com/hoopsmc/Agentic-HOI4-Modding) package.

To remove everything the installer made: `python install.py uninstall` (add `--purge` to delete `config.json` and
`artifacts\` too). Registrations it wrote are removed; a `hoi4-live` entry that belongs to another program is left
alone.

### From a checkout

Clone this repository and install the dependencies yourself (`pip install -r requirements.txt`, or run
`python install.py` from the checkout to get the same layout as a release). The launcher
`hoi4-live-tools.cmd` picks its Python in this order: `HOI4_LIVE_PYTHON`, `..\venv` (installed layout) or `.venv`
(checkout), then a `python` or `py -3` on PATH that can import the three packages. Settings come from
`config.json` next to it (paths are `auto`, see Configuration below).

### Registering by hand

Use the launcher path of the install (`%LOCALAPPDATA%\hoi4-live-tools\app\hoi4-live-tools.cmd`) or of your checkout.

#### Claude Code

```
claude mcp add --scope user hoi4-live -- "C:\Users\<you>\AppData\Local\hoi4-live-tools\app\hoi4-live-tools.cmd"
```

or in a project `.mcp.json`:

```json
{
  "mcpServers": {
    "hoi4-live": {
      "command": "C:\\Users\\<you>\\AppData\\Local\\hoi4-live-tools\\app\\hoi4-live-tools.cmd",
      "args": []
    }
  }
}
```

Claude Code's default tool timeout is long enough for loading a save and running weeks of game time.

The server starts in play mode. For mod testing add `"env": {"HOI4_TEST_MODE": "1"}` to the entry, or use one of the
[other ways](MOD_TESTING.md#switch-test-mode-on).

#### Codex

In `~/.codex/config.toml`:

```toml
[mcp_servers.hoi4-live]
command = 'C:\Users\<you>\AppData\Local\hoi4-live-tools\app\hoi4-live-tools.cmd'
args = []
startup_timeout_sec = 30
tool_timeout_sec = 1800
```

Codex's default tool timeout (60 s) is too short for `hoi4_load` and `hoi4_time step`; keep `tool_timeout_sec`.

### Command line

The same tools run without an MCP client, which is handy for scripts and debugging:

```
hoi4-live-tools.cmd list
hoi4-live-tools.cmd call hoi4_status
hoi4-live-tools.cmd call hoi4_time "{\"action\": \"step\", \"days\": 7}"
python -m hoi4_live call hoi4_click @args.json        (JSON from a file avoids shell quoting)
```

## Tools

Full reference with every argument: [docs/tools.md](tools.md) (generated from the code with
`python -m hoi4_live docs`). Coordinates are game client pixels: (0, 0) is the top-left of the game picture.

| family | tool | what it does |
|---|---|---|
| session | `hoi4_status` | read-only situation: process, window, playset, mode, lock holder, recent saves, screen class, date, popups |
| | `hoi4_launch` | start the game (normal or `-debug`) with the current playset, wait for the main menu |
| | `hoi4_new_game` | Single Player, bookmark, country by name, Play (test mode: `tag` to switch country) |
| | `hoi4_load` | load any save through the game's own load screen (front end or pause menu); verifies the date |
| | `hoi4_save` | save as `hoi4live_<name>` (console in test mode, Save dialog in campaign mode) |
| | `hoi4_shutdown` | quit through the game menu (`confirm` required) |
| | `hoi4_lock` | hold or release the shared desktop lock; enter campaign mode or confirm an existing test session |
| screen and input | `hoi4_screenshot` | PNG or JPEG of the client or a region (full image kept under `artifacts/`) |
| | `hoi4_ocr` | Windows OCR lines with boxes; `white_text` preprocessing for the top bar and console |
| | `hoi4_click`, `hoi4_key`, `hoi4_type`, `hoi4_scroll`, `hoi4_drag` | input inside the game window; each re-reads the screen and reports what changed |
| | `hoi4_hover` | read a tooltip at (x, y) or of a named top-bar item: the box is found on screen, OCR'd, split into label: value pairs |
| test mode | `hoi4_console` | run console commands and read their output back |
| | `hoi4_eval_effect` | `eval_effect` with optional scope, plus the error.log delta |
| | `hoi4_fire_event` | `event <id> [TAG]`, then read (or answer) the popups it opened |
| | `hoi4_logs` | error/game log deltas since a mark, folded and filterable |
| | `hoi4_save_query` | plain-text save queries: info, keys, get, find, variables, flags, diff |
| | `hoi4_scenario` | run a list of tool calls and write a Markdown/JSON report |
| | `hoi4_economy_graph` | industry graph of several countries over a test run: PNG and CSV from the plain-text saves |
| time | `hoi4_time` | status, pause, run, speed, step N days with popup handling |
| popups | `hoi4_popups` | list, read (OCR title/text/options), answer by index or text, answer all |
| understanding | `hoi4_state` | one model of a country from telemetry (current), the newest save (deep) and the top bar, with the source and age of every field |
| | `hoi4_briefing` | one-page situation report: what needs a decision now, government, wars and fronts, economy, military, focus and research, world, events, changes since the last briefing |
| | `hoi4_screen` | screen class, open panel (and its key), other windows, console, popups, date, pause, speed, top-bar values |
| | `hoi4_map` | map modes (named from their buttons), camera to a state / the capital / the front, zoom, region screenshots, map tooltip at a point, front overview |
| | `hoi4_telemetry` | the companion mod: install, enable (dlc_load.json, backed up), disable, restore, watch variables and flags, read records |
| campaign | `hoi4_focus` | the focus tree from the files with each focus's status (available, locked, excluded, completed) from the save; the game's detail window (days, requirements met/unmet, effects); start, progress, cancel |
| | `hoi4_research` | research slots; technologies that can be researched now (path and dependency rules, ahead-of-time years); start one in a slot through the tech tree |
| | `hoi4_production` | production lines and factory counts; add a line (equipment list, MIO choice), assign factories, change equipment, remove |
| | `hoi4_construction` | the construction queue; the building buttons named from their tooltips; queue a building in a named state through the map camera |
| | `hoi4_politics` | laws and advisor slots (tooltips), their choice lists with costs and red marks; change a law, hire an advisor |
| | `hoi4_decisions` | the decision panel as the game shows it (categories, cost, can it be taken, timers) matched to the files; details; take one |
| | `hoi4_diplomacy` | a country's diplomacy view (actions with cost and ok/blocked marks) and acting on it (improve relations, guarantee, justify, faction invite, volunteers, lend-lease ...); the trade panel |
| military | `hoi4_army` | armies, army groups, templates and unassigned divisions (save) and the army cards; the template list; the division designer (duplicate, rename, add or remove battalions, save); recruit and deploy; create an army from the divisions in a state, assign divisions, put a general in command, rename, group armies |
| | `hoi4_orders` | an army's battle plan: front line against the country holding a named state, offensive or spearhead line through a named state, execute, hold, delete; status from the toolbar, the execute button, telemetry, the map tooltip and the save (war score, captured provinces) |
| | `hoi4_navy_air` | fleets and air wings (save); a fleet's mission in a named sea region; an air wing's mission over a state |
| campaign loop | `hoi4_clock` | the background advance: status, join, stop, pause, resume (telemetry, no screen) |
| | `hoi4_standing` | standing orders the clock executes (research, focus, construction, production queues on stop conditions) |
| | `hoi4_peace` | the peace conference: status, take (all states or named), submit, exit |
| | `hoi4_advance` | run time in short chunks until a decision point (technology done, focus completed, free factories, war started or ended, states lost, losing, low stability ...), answer events by policy (news and one-option events automatically, real choices returned to the agent, rules by title or text), then report what changed, the attention items and the tool calls that answer them |
| | `hoi4_journal` | the campaign log per country: notes, plans, decisions and lessons the agent writes; every verified action, advance and answered event the server writes; read, search, the standing plan, a run report |

### Industry graph of several countries

One call at the end of a test run draws the graph:

```json
{"name": "hoi4_economy_graph", "arguments": {}}
{"name": "hoi4_economy_graph", "arguments": {"countries": ["GER", "ENG", "ABC"], "metric": "military", "names": {"ABC": "Example Republic"}}}
```

or `hoi4-live-tools.cmd call hoi4_economy_graph`. It returns a 1920x1080 PNG and a CSV under `artifacts/`, the dates they
cover and the months without a save.

- **Set once:** test mode ([how](MOD_TESTING.md#switch-test-mode-on)), and in the game's `settings.txt`
  `save_as_binary=no` and `autosave="MONTHLY"` (edit it while the game is closed). The server does not edit that file.
- **Let the server run with the game.** The game keeps only its last few autosaves. In test mode the server reads each new
  save once (about one second for 250 MB) and keeps the factory counts in `artifacts/economy/`, so the graph covers every
  month in which it was running. `HOI4_LIVE_ECONOMY=0` turns this off. Saves are only read.
- **One save** gives a bar per country, two or more give lines. A stretch without a save is dashed.
- **One graph is one game.** The newest save names it. Other games in the folder are listed in the answer and drawn with
  `"save": "<name>"`. The graph uses the game ID to separate games. Within one game it infers reloads from
  save dates and write times. A manual save between two autosaves can survive a short rewind. For an exact branch,
  put copies of just the saves you want in a separate folder and give its path as `save`.
- **What the graph counts.** `factories` (default), `civilian`, `military` and `dockyards` count building levels in owned
  states. The game and the `hoi4live_factories` log map can show a different number because of trade or subjects.
  For example, in one February 1936 save Germany owned 35 civilian factories and the game reported 37.
  The picture, CSV and tool response label `ic` as an uncalibrated estimate.
- A save shows hidden information, so the tool is refused in play mode, in campaigns and in multiplayer games.
- On 1.20.3.0 the graph read four plain-text saves from two 1936 games on Windows. On macOS it read
  three 1936 saves and two 1939 saves, with a separate count of every state in each save.

### Examples

A typical event test (an agent would send these as `tools/call` requests):

```json
{"name": "hoi4_lock", "arguments": {"action": "acquire", "purpose": "event 001 test"}}
{"name": "hoi4_load", "arguments": {"save": "qa_001_fresh_head"}}
{"name": "hoi4_logs", "arguments": {"set_mark": "evt001"}}
{"name": "hoi4_fire_event", "arguments": {"event": "my_mod.1", "tag": "USA"}}
{"name": "hoi4_popups", "arguments": {"action": "answer", "option_text": "intervention"}}
{"name": "hoi4_time", "arguments": {"action": "step", "days": 10, "popups": "first"}}
{"name": "hoi4_save", "arguments": {"name": "evt001_post"}}
{"name": "hoi4_save_query", "arguments": {"save": "qa_001_fresh_head", "other": "hoi4live_evt001_post", "query": "diff", "path": "countries/USA/variables"}}
{"name": "hoi4_logs", "arguments": {"log": "error", "since": "evt001"}}
{"name": "hoi4_lock", "arguments": {"action": "release"}}
```

The same run as one call with a report: `hoi4_scenario` with `{"name": "evt001", "steps": [{"tool": ..., "args": ...}, ...]}`.

Reading what is on screen:

```json
{"name": "hoi4_screen", "arguments": {}}
{"name": "hoi4_popups", "arguments": {"action": "read"}}
{"name": "hoi4_ocr", "arguments": {"pattern": "Load Game"}}
{"name": "hoi4_hover", "arguments": {"target": "factories"}}
```

Knowing what is going on (the first calls of an agent's campaign turn):

```json
{"name": "hoi4_briefing", "arguments": {}}
{"name": "hoi4_state", "arguments": {"sections": ["economy", "construction", "production"], "screen": true}}
{"name": "hoi4_map", "arguments": {"action": "front"}}
{"name": "hoi4_map", "arguments": {"action": "view", "mode": "supply", "target": "Texas", "zoom": "region"}}
```

Playing a turn (campaign mode: every action goes through the game's interface and is verified on screen; the
next save shows it in `hoi4_state` and `hoi4_briefing`):

```json
{"name": "hoi4_focus", "arguments": {"action": "list"}}
{"name": "hoi4_focus", "arguments": {"action": "select", "focus": "USA_continue_the_new_deal"}}
{"name": "hoi4_research", "arguments": {"action": "list", "ahead": false}}
{"name": "hoi4_research", "arguments": {"action": "start", "tech": "basic_machine_tools"}}
{"name": "hoi4_production", "arguments": {"action": "add", "equipment": "support_equipment_1", "factories": 2}}
{"name": "hoi4_construction", "arguments": {"action": "build", "building": "industrial_complex", "state": "Michigan"}}
{"name": "hoi4_politics", "arguments": {"action": "options", "slot": "political_advisor"}}
{"name": "hoi4_politics", "arguments": {"action": "hire", "advisor": "Harold L. Ickes"}}
{"name": "hoi4_decisions", "arguments": {"action": "list", "available": true}}
{"name": "hoi4_decisions", "arguments": {"action": "take", "decision": "USA_statehood_for_alaska"}}
{"name": "hoi4_diplomacy", "arguments": {"action": "act", "country": "MEX", "do": "improve_relations"}}
{"name": "hoi4_time", "arguments": {"action": "step", "days": 30}}
```

Working efficiently: the game is slow to load (one to three minutes) and shared, so an agent reuses the running game and
the loaded position (`hoi4_status` first), loads a save only to start or to change the position, saves only when a deep
read is needed (about one save per briefing) and repeats a failed step on its own instead of restarting a whole
sequence. The exit-check scripts follow this: `scripts/exit_check_phase4.py --reuse-game` plays on the running game.

Playing on (campaign mode; the loop of the playbook: advance, read what stopped the run, act, record):

```json
{"name": "hoi4_journal", "arguments": {"action": "add", "kind": "plan", "text": "Industry first, then the Rio Grande border."}}
{"name": "hoi4_advance", "arguments": {"days": 30, "stop_on": ["tech_done", "focus_done", "war_started", "losing"]}}
{"name": "hoi4_advance", "arguments": {"until": "1 Jan 1937", "popup_rules": [{"match": "Earhart", "option": "^No"}]}}
{"name": "hoi4_journal", "arguments": {"action": "report"}}
```

Fighting a war (campaign mode; armies are found by the name on their panel, places by their localised names):

```json
{"name": "hoi4_army", "arguments": {"action": "list"}}
{"name": "hoi4_army", "arguments": {"action": "design", "template": "Infantry Division", "duplicate": true, "new_name": "Infantry Division II", "add": [{"type": "infantry", "column": 4}]}}
{"name": "hoi4_army", "arguments": {"action": "recruit", "template": "Infantry Division II", "count": 2, "state": "Louisiana"}}
{"name": "hoi4_army", "arguments": {"action": "create_army", "state": "San Antonio", "name": "Rio Grande Army", "general": "George S. Patton"}}
{"name": "hoi4_orders", "arguments": {"action": "front", "army": "Rio Grande Army", "target": "Coahuila"}}
{"name": "hoi4_orders", "arguments": {"action": "offensive", "army": "Rio Grande Army", "target": "Coahuila"}}
{"name": "hoi4_orders", "arguments": {"action": "execute", "army": "Rio Grande Army"}}
{"name": "hoi4_navy_air", "arguments": {"action": "naval_mission", "fleet": "Battle Force", "mission": "patrol", "region": "Western Seaboard", "near": "California"}}
{"name": "hoi4_time", "arguments": {"action": "step", "days": 30, "speed": 5}}
{"name": "hoi4_orders", "arguments": {"action": "status", "army": "Rio Grande Army", "target": "Coahuila"}}
{"name": "hoi4_army", "arguments": {"action": "deploy", "template": "Infantry Division II", "early": true}}
```

The campaign tools read structure from the game's and the enabled mods' files (focus trees, technologies and the
tech tree layout, decision categories, laws, advisors, buildings, equipment), so they work for any country and
mod that keeps the vanilla interface; the screen is used to locate and confirm. The first call after a playset
change builds small indexes of those files (10-20 s each, cached on disk afterwards). Overhaul and total-conversion
mods that rename the menus, windows or months are covered by the interface profile below.

## Overhaul and total-conversion mods

The OCR tools anchor on what the screen shows: the main menu's buttons, the pause menu, the pre-game screens, the
panel titles and the month names of the top-bar date. A mod that renames them would otherwise leave `hoi4_launch`
waiting for a main menu it never recognises and `hoi4_time`, `hoi4_sweep_loc`, `hoi4_decisions` and
`hoi4_shutdown` unable to read the date or find their windows. The server therefore resolves an **interface
profile** for the enabled playset (`hoi4_live/perception/uiprofile.py`). With no mod enabled, or with mods that
change none of these labels, the profile is vanilla and every tool keeps its vanilla behaviour exactly.

**Derived from the mod's own files** (once per playset, cheap afterwards):

- month names: the localisation keys `Jan`..`Dec` (the top-bar date) and `January`..`December` (the save list);
  `May` is one key for both, as in the game;
- button labels and window titles: the vanilla element that shows a label is found by its `name` in the game's
  `interface/*.gui` (for example `menu_quit_button` in `ingamemenu.gui`, `decisionview_title` in
  `countrydecisionview.gui`); when an enabled mod defines an element of that name in the same window, the mod's
  `text` / `buttonText` key is used. Covered: the main menu (Single Player, Multiplayer, Credits, Quit, Continue,
  New Game, Load, Tutorial), the pause menu (Load Game, Save Game, Game Options, Exit to Menu, Exit Game), the
  pre-game screens (Select Scenario, Select Country, START, Back to Menu) and the titles of the politics,
  decisions, research, trade, construction, production, deployment, logistics, diplomacy, faction, division
  overview and officer corps panels;
- a main menu rebuilt without the vanilla button names: every button inside the vanilla main-menu containers the
  mod redefines becomes a main-menu anchor;
- localisation is resolved the way the game does: the game first, the mods in load order after it, `replace/`
  folders last, in the language of `settings.txt` (`english` by default); colour codes and `$KEY$` references are
  resolved or dropped.

**A profile file** adds what derivation cannot see (a menu drawn as images, a title the OCR reads differently, a
panel with nothing to derive from). It is read from `hoi4_live_profile.json` in the root folder of each enabled
mod (load order: a later mod adds to and overrides an earlier one), then from the run config: `ui_profile` in
`config.json` (an inline object or the path of a JSON file, relative to config.json) or the
`HOI4_LIVE_UI_PROFILE` environment variable (a path). `"off"` (or `"vanilla"`) there turns the profile off.
Labels are literal text, matched case-insensitively with the spaces OCR may drop; a value is one label or a list.
Labels add to the vanilla and derived ones; months replace them (twelve entries, January first; an entry may be a
list of spellings).

```json
{
  "format": 1,
  "description": "free text",
  "language": "english",
  "months": {"short": ["Aru", "Bel", "Cor", "Dun", "Esk", "Fal", "Gim", "Hal", "Ild", "Jor", "Kes", "Lom"],
             "long": ["Arunel", "Belmora", "Corvane", "Dunhollow", "Esk", "Falweth", "Gimral", "Halcyre",
                      "Ildemar", "Jorvast", "Kestrel", "Lomwyn"]},
  "main_menu": {"anchors": ["Chronicle of Ages"], "single_player": "Begin the Saga", "quit": "Depart"},
  "pause_menu": {"exit_game": "Leave the Realm", "save_game": "Record Chronicle"},
  "setup": {"start": "Embark"},
  "panels": {"decisions": "Edicts", "navy_overview": "Armada"},
  "confirm": ["So be it"]
}
```

Names: `main_menu` takes `anchors` (text that identifies the main menu and nothing else) and `single_player`,
`multiplayer`, `credits`, `quit`, `continue`, `new_game`, `load`, `tutorial`; `pause_menu` takes `load_game`,
`save_game`, `options`, `exit_to_menu`, `exit_game`; `setup` takes `select_scenario`, `select_country`, `start`,
`back_to_menu`; `panels` takes `focus_tree`, `politics`, `decisions`, `intelligence`, `research`, `trade`,
`construction`, `production`, `deployment`, `logistics`, `officer_corps`, `faction`, `army_overview`,
`navy_overview`, `air_overview`, `diplomacy`; `confirm` lists extra labels of a dialog's confirming button. An
unknown key or name, a month list that is not twelve long, or invalid JSON is an error that names the file and
every problem; `hoi4_launch` refuses to start with an invalid profile (`ui_profile_invalid`) and `hoi4_status`
shows the resolved profile with the source of each part (`ui_profile`).

**Failures name what is missing** instead of timing out:

- `hoi4_launch`: once the game's logs have been idle for 45 s and six reads in a row show text but no main-menu
  anchor, it stops with `main_menu_unrecognised`, the anchors it looked for and the text it saw;
- `hoi4_time` (and every tool that reads the date): `unrecognised_month` with the month word the top bar showed
  and the month names it knows;
- the pause menu: `pause_menu_unrecognised` with the labels it looked for; a panel that does not open lists the
  titles it expected (`expected_titles`).

## The telemetry companion mod

`hoi4_state` and `hoi4_briefing` work from the save and the screen alone, but they are then only as current as the
newest save. The companion mod `hoi4live_telemetry` makes them current to the last in-game day: the server writes
it into the user mod folder, and once it is in the playset the game logs the player's numbers every day and a world
summary every week as `HOI4LIVE` lines in `game.log`, which the server reads incrementally.

```json
{"name": "hoi4_telemetry", "arguments": {"action": "enable"}}
{"name": "hoi4_launch", "arguments": {"restart": true}}
{"name": "hoi4_telemetry", "arguments": {"action": "status"}}
{"name": "hoi4_telemetry", "arguments": {"action": "watch", "variables": ["my_mod_counter"], "flags": ["my_mod_started"]}}
{"name": "hoi4_telemetry", "arguments": {"action": "disable"}}
```

- It is tiny and additive: on_actions (`on_daily` and `on_weekly` for the player only; war, peace, faction,
  government and state-control events), a scripted effects file and one localisation file per language, all
  prefixed `hoi4live_`. No vanilla file is overridden and no game state changes (only temporary variables). It
  works with any mod: resources and equipment archetypes are taken from the game's and the enabled mods' files.
- `enable` backs up `dlc_load.json` (to `Documents/Paradox Interactive/Hearts of Iron IV/hoi4live_backups/`) and
  appends the mod after the existing ones; `disable` removes only that entry; `restore` puts back the original
  file. The game reads mods at launch, so restart it after `enable`, `watch` or `install`. Starting the game through
  the Paradox launcher rewrites `dlc_load.json` from the launcher's own playset (the mod is then off until enabled
  again).
- Every `day` line carries the generation id of the files, so `hoi4_telemetry status` tells whether the running
  game loaded the current files, and it lists any error.log line that points at the mod.
- Line format: `[time][date][effectbase.cpp:1783]: HOI4LIVE "k":"day","t":"USA","n":706650,"pp":13.38,...` (flat
  JSON members: the game's localisation drops `{`). Kinds: `day`, `pol`, `fac`, `subject`, `res`, `eq`, `war`,
  `watch` (daily), `wc`, `we`, `wld`, `front`, `lost` (weekly), `ev` (events). See
  `hoi4_live/telemetry/modgen.py`.

## Safety

- **Desktop lock.** Every acting tool holds `%TEMP%\hoi4_live_desktop.lock` (`{pid, purpose, time}`) only while it
  acts; a holder that died or has not refreshed it for 10 minutes is stale. Hold it across a multi-step run with
  `hoi4_lock action=acquire` and always release it. Other agents on the same desktop take turns through it.
- **Only inside the game.** Input goes to the HOI4 window only: the window is found by its process (`hoi4.exe`),
  brought to the foreground first (the tool aborts instead of typing into another window), and every point must
  lie inside the client area.
- **Saves.** Writes only `hoi4live_*` saves. Any save can be loaded or queried; nothing is deleted. Save files are
  memory-mapped only for the duration of one query, so the game can always overwrite them.
- **Settings and playset.** `settings.txt` is never edited. `dlc_load.json` changes only through
  `hoi4_telemetry enable|disable|restore` (backed up first); `hoi4_launch` starts the game with whatever it enables.
- **Modes.** The server starts in `play` mode. For console commands, events and effects,
  [enable test mode](MOD_TESTING.md#switch-test-mode-on) before starting it. Campaigns refuse test tools.
- **Shared machine.** The server starts nothing heavy until used: the OCR host (one PowerShell process) stops
  after 10 idle minutes, ffmpeg runs only for a fallback capture. The game is never quit or relaunched unless a
  tool is asked to; leave it paused on the map when you finish.
- Clipboard: console commands are pasted and the previous clipboard text is restored.

## Configuration

`config.json` (every key optional; environment overrides `HOI4_LIVE_GAME_DIR`, `HOI4_LIVE_USER_DIR`,
`HOI4_LIVE_DLC_SOURCE_DIR`, `HOI4_LIVE_ARTIFACTS`, `HOI4_LIVE_MODE`, `HOI4_LIVE_CONFIG`, and `HOI4_TEST_MODE=1` for test
mode):

| key | default | meaning |
|---|---|---|
| `game_dir`, `user_dir` | `auto` | install folder (Steam registry and libraries) and Documents/Paradox Interactive/Hearts of Iron IV |
| `dlc_source_dir` | `auto` | the folder `hoi4_prepare` copies `launcher-v2.sqlite` and `dlc_signature` from (your normal user folder) |
| `artifacts_dir` | `artifacts` | screenshots, popup crops, scenario reports and the server log (`artifacts/logs/hoi4_live.log`) |
| `mode` | `play` | initial session mode; set `test` for mod testing ([every way to do it](MOD_TESTING.md#switch-test-mode-on)); `campaign` applies the campaign rules, and a campaign session cannot return to test mode |
| `HOI4_LIVE_REQUIRE_STEAM_CLOSED` (environment only) | unset | set to `1` to refuse a launch while a Steam client or steamcmd runs (also read by the native Linux supervisor) |
| `save_prefix` | `hoi4live_` | prefix of every save the server writes |
| `lock.path`, `lock.stale_seconds` | `%TEMP%/hoi4_live_desktop.lock`, 600 | the shared desktop lock |
| `window.pin_client_to_origin` | true | keep a windowed game's client area at the screen's top-left (as other desktop tools on the machine expect) |
| `capture.method` | `auto` | `printwindow`, `ddagrab` or `auto` (PrintWindow, falling back to ffmpeg ddagrab) |
| `console.toggle_key` | `grave` | the console key (US layout `` ` ``) |
| `ocr.language`, `ocr.idle_shutdown_seconds` | `en-US`, 600 | Windows OCR language and host idle timeout |
| `screenshot.max_width` | 960 | default width of returned images |
| `launch.args`, `launch.debug_args` | `[]`, `["-debug"]` | game arguments |
| `time.poll_seconds` | 0.8 | screen polling while time runs |
| `ui_profile` (or `HOI4_LIVE_UI_PROFILE`) | unset | an interface profile for an overhaul mod: an inline object, the path of a JSON file, or `"off"` ([format](#overhaul-and-total-conversion-mods)) |

## Development

```
cd tests
python -m unittest discover -s . -p "test_*.py"
```

Releases are built and checked as described in [docs/dev/RELEASING.md](dev/RELEASING.md); how the HOI4 Agentic Setup app and
the Agentic HOI4 Modding package install and use the server is in [docs/integration.md](integration.md).

Tests cover the protocol (framing, lifecycle, errors, batches, cancellation), schema validation (every tool schema
and documented example), save parsing (synthetic and real saves), popup detection on bundled screenshots plus a
206-image regression set when available, top bar and console detection, the desktop lock and log deltas, and
(phase 2) the telemetry mod's templates, playset edits and log parser, the save model, the briefing builder, the
top-bar reader (OCR and the game's font), tooltip boxes, panel names and the window detector, and (phase 3) the
script-file parsers and planners (constants and overrides, focus trees, technologies and the tech tree layout,
decisions, laws, advisors, buildings, equipment, percentage gridbox widths), the save model's advisors and
decisions, the briefing's handling of a previous briefing from an abandoned timeline, and the panel readers on
live screenshots (tech tree calibration, advisor list, decisions panel, diplomacy actions, production lines), and
the installer (client registrations, payload list, deterministic release archive), (phase 5) the popup policy (rules by title and text), the journal and its report, the stop conditions and suggested
calls of `hoi4_advance` and the advance loop itself against a fake clock and telemetry feed, and (phase 4) the save's military model (templates, divisions, armies with their orders and generals, army groups,
fleets, air wings), the army card boxes, plan lines, fleet cards and air counters on live screenshots, deployment
spots, mission names and the battle plan toolbar layout. The top-bar and panel-reader tests need the Windows OCR
host and the game's files.

Layout:

```
hoi4_live/
  protocol/    jsonrpc.py, server.py (stdio MCP), schema.py (argument validation)
  tools/       registry.py, dispatch.py, session_tools.py, lowlevel.py, testmode.py, time_tools.py,
               telemetry_tools.py, understanding.py (state, briefing, screen, map)
  desktop/     win32.py, window.py, capture.py, inputs.py, clipboard.py, lock.py, images.py
  ocr/         winocr.py + ocr_host.ps1 (persistent Windows.Media.Ocr host)
  game/        process.py, logs.py, console.py, timectl.py, saves.py, menu.py, popups.py, ui.py, mapview.py
  perception/  popups.py, topbar.py (date, pause, speed, resource bar), glyphs.py (game-font digits),
               tooltip.py, screen.py (screen class, panels, windows)
  state/       savefile.py (indexed text-save reader), queries.py, model.py (country model from a save),
               assemble.py (telemetry + save + screen), briefing.py
  telemetry/   modgen.py (the companion mod), playset.py (dlc_load.json), parser.py (HOI4LIVE lines)
  gamedata/    loc.py (localised names), scripts.py (idea slots, technology costs), scriptdb.py (effective script
               files, @constants, cached indexes), focus.py, tech.py (+ tech tree layout), decisions.py,
               politics.py (laws, advisors, slots), economy.py (buildings, equipment)
  game/ (3)    panels.py (open/close, dialogs, text colours), focusview.py, researchview.py, productionview.py,
               constructionview.py, politicsview.py, decisionsview.py, diplomacyview.py (and trade)
  tools/ (3)   campaign_common.py, politics_tools.py (focus, politics, decisions, diplomacy),
               economy_tools.py (research, production, construction)
  game/ (4)    armyview.py (army cards and panel, commanders, battle plan toolbar, plan lines), deployview.py
               (Recruit & Deploy, training lines, the division designer), navalairview.py (fleets, air wings, missions)
  state/ (4)   military.py (templates, divisions, armies and orders, army groups, fleets, air wings from a save)
  tools/ (4)   military_tools.py (hoi4_army, hoi4_orders, hoi4_navy_air)
  state/ (5)   advance.py (stop conditions and suggested tool calls), journal.py (the campaign log and report)
  tools/ (5)   campaign_loop_tools.py (hoi4_advance, hoi4_journal, the action-journal hook of the dispatcher);
               game/popups.py holds the popup policy
  actions/     verify.py (the verified-action primitive for campaign actions)
install.py     installer: private environment, per-user client registration, upgrade, uninstall
scripts/       build_release.py (the release archive), mcp_client.py, exit_check_phase1.py, exit_check_phase2.py, phase2_extra.py, exit_check_phase3.py,
               phase3_extra.py, exit_check_phase4.py, campaign_demo.py (phase 5 example run)
skills/        hoi4-live-campaign (the campaign playbook: the loop, which tool answers which situation)
```
