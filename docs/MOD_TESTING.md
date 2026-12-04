# Testing a mod or scenario

The agentic modding workflow: your agent **loads** the mod, **plays** it to a date, **reads** the state and
**reports** what happened, with nobody at the keyboard. Live testing is something you ask for; an agent should never
start the game on its own initiative.

## Testing mode: the default on every platform

Every session starts in **testing mode**. It is the main mode of HOI4 Live Tools: the full agentic modding workflow
(load the mod, set up a state, play, look, report). In testing mode every tool is open, the console and the other test
tools included, and no FAIR or META rule is checked: the agent uses console commands, effects and events freely, and
needs no campaign plan.

The rules switch on only when a **campaign** is started: a standing plan in the run folder (`hoi4_plan` or
`hoi4-live play`). In a campaign the test tools stay allowed when the agent asks for one explicitly, but every use
**marks the run** (`test_marks.jsonl` in the run folder: tool, time, game date, command; shown by `hoi4_session` on
macOS and `hoi4_status` on Windows). A marked run is never a clean FAIR or META run. Campaign automation (the
executor, the autopilot) never calls a marking test tool by itself.

**Screenshots and log reads are allowed in FAIR and META campaigns and never mark the run.** `hoi4_screenshot` and
`hoi4_logs` show only what the player's own screen and the game's own log files show, no hidden information. In a
campaign the in-game player, the campaign reviewer and the executor's own steps may call them (for example to check
what is on screen where no structured read exists); `clean_run` stays true and `test_marks.jsonl` gets no line. Only
the marking tools (`hoi4_console`, `hoi4_eval_effect`, `hoi4_fire_event`, `hoi4_check_trigger`) mark a campaign, and
campaign automation is refused them (`test_tool_not_for_automation`). A plan whose mode is `"test"` runs the executor without
rules and stays a testing session.

**What decides the session kind (native runtime):** the standing plan's `_meta.mode` (also read from `_validator`, `run_spec` or
`_run_spec`, first found wins). No plan file, or `"test"` / `"testing"`: testing session. `"meta"`: campaign under
META rules. Any other mode, no mode, or a plan file that does not parse: campaign under FAIR rules (a half-written
plan never lifts the rules). The Python server takes the kind from `HOI4_LIVE_MODE` (see below).

**The mark file is a contract:** each line of `test_marks.jsonl` is one JSON object with the stable keys `tool`,
`game_date` (the game date when known, else null), `unix_ms`, `rules` (`"fair"` or `"meta"`) and `request` (the
call's arguments without the lease). Readers (the scorecard, the report, other tools) may rely on `tool` and
`game_date`; new keys may be added, these are not renamed or removed.

Test results are made for another agent to act on without seeing the game: the testing agent does not fix the mod, it
reports to the modding workflow's coordinating agent. Each finding says what is broken, where (panel and element, or
file and key), the evidence (the tool's answer, the `error.log` line, the game date) and how to reproduce it.

| Step | Windows (Python server, `hoi4-live`) | macOS (native runtime) |
| --- | --- | --- |
| Load | `hoi4_launch` with your playset (and `debug: true`), `hoi4_new_game` or `hoi4_load` | you start the game with your mods (or `hoi4-live test --launch` starts it with `-debug`) and start or load the game; `hoi4-live mcp` attaches on the first call |
| Set up a state | `hoi4_console`, `hoi4_eval_effect`, `hoi4_fire_event` | `hoi4_console`, `hoi4_eval_effect`, `hoi4_fire_event` (written, not yet proven in the game; see below) |
| Play to a date | `hoi4_time`, `hoi4_advance` | `hoi4_time` sets the speed; `hoi4_wait_for` until a date; with a plan the executor plays |
| Read | `hoi4_state`, `hoi4_briefing`, `hoi4_logs`, `hoi4_save_query`, `hoi4_screenshot` | the read tools (economy, research, focus, armies, wars, events, alerts, the interface tree), `hoi4_logs` and `hoi4_screenshot` |
| Report | `hoi4_scenario`, `hoi4_smoke_namespace` | `hoi4-live report` for a run with a plan |

### What is proven and what is only written

- **Windows (Python server):** the test tools ran live in earlier releases. The default is now testing mode
  (it used to be campaign mode), and in a campaign a test tool is allowed and marks the run instead of being refused:
  this change is written and unit-tested, not yet run live.
- **macOS (native runtime):** written and unit-tested, **not yet proven in the game**: the session kinds
  (`hoi4_session`), the guard consulted only in a campaign, the run mark, `hoi4_console`, `hoi4_eval_effect`,
  `hoi4_fire_event` and `hoi4_logs`. The console key is the ISO section key (key code 10; `toggle_key_code` picks
  another), which opened the console by hand on the 1.20.1 macOS game. Whether the console is open is read from a
  capture of the game window before and after (its frame colour, or the change in its zone when a dark panel hides
  the frame): an open console is not toggled again, a toggle with no visible effect stops the call before anything is
  typed, and the close is checked. The console's reply comes back as an image of its output area (also saved under
  `screenshots/` in the run folder); the game writes console replies to no log, so there is no text copy. The answer
  also carries the new `error.log` and `game.log` lines.
- `hoi4_screenshot` (macOS, written, not yet proven): the whole window, a rectangle `[x, y, width, height]` in game
  pixels, or the `console` panel. The full-size PNG is saved under `screenshots/` in the run folder and the image comes
  back in the answer (MCP image content, no wider than `max_width`, default 960). A pure read: no lease, never a mark.
- `hoi4_check_trigger` (macOS, written, not yet proven): each top-level condition is asked through the console as an
  `if` whose `log` effect writes `<tag>_<n> TRUE|FALSE` to `game.log`, and the answer is read back from there. A false
  block is not yet explained by its children (the Python server does that). `hoi4_logs` also reads
  `system_debug.log`, where the game writes "illegal position" lines for clipped interface elements.
- The console is not available in multiplayer or ironman games (the 1.20.1 binary's own message); the native tools
  do not read those flags yet, so the refusal shows only in the reply image.
- **Written for the testing session of `hoi4-live mcp`, not yet proven in the game:**
  - `hoi4_ui_text` (native read): every text the open windows show, with candidates `unresolved_variable`
    (`$NAME$` left in the text), `raw_key_shown` (a defined key shown as its key) and `missing_localisation`
    (key-like text no localisation file of the game or the enabled mods defines). Text boxes only.
  - `hoi4_screenshot` `panel`: besides `console`, any window or widget id from `hoi4_ui_inspect` (the rectangle is
    the union of its shown widgets).
  - `hoi4_ui_sweep`: every map mode (the list of `hoi4_map_mode` itself) and every top-bar button (from the interface
    tree, a mod's own included) in turn, each with a screenshot, `hoi4_ui_text` and the new `error.log` lines; a game
    that exits stops it with one blocker finding (the step, the last actions, the crash logs).
  - `hoi4_check_focus`: the focus's `available` block, prerequisites and mutually exclusive focuses (from the merged
    `common/national_focus` files) asked in the game; `hoi4_smoke_namespace`: every event of a namespace fired once
    per option, the option chosen, `error.log` read after each; `hoi4_check_trigger` with `explain: true`: a false
    OR/AND/scope block asked again by its children (two levels).
  - `hoi4_ui_static` (files only, no game; also a tool of the Python server): undefined sprites, missing textures,
    text keys without localisation, duplicate sprites / windows / keys, scripted GUI targets. Every finding is a
    candidate until the game confirms it.
- **Not built on macOS yet:** `hoi4_scenario`, the interface review report, balance runs, and the refusal of the
  console tools in multiplayer or ironman (the runtime does not read those flags yet; the game's own refusal shows
  in the reply image).

### Test plans: deliberate and autonomous testing

A test session usually starts from a **test plan** the modding workflow's coordinating agent sends: what changed,
the claims to verify, how far to explore around the change, the budget. The tester runs it on purpose, step by step,
explores systematically around what changed, and reports back; it never edits the mod. A test plan is not a
campaign plan: it lives in the report folder, never in the run folder's `plan.json`, and never starts the executor.

- **Format:** `hoi4-test-plan/1`, schema `hoi4_live/testplan/test_plan.schema.json` (one file for both servers). A
  worked example with an invented mod: `tests/fixtures/testplan/plan.json`.
  - `changed`: files and ids (events, focuses, decisions, ideas, GUI windows, loc keys, defines, flags).
  - `claims`: each a `setup`, an `act`, an `expect` list and a `restore`. Steps: `effect`, `console`, `fire_event`,
    `choose`, `days`, or `{tool, args}`. Checks: `trigger` (hoi4_check_trigger), `event_open` (title against the
    loc file, option count), `read` (a read tool's value: equals, delta, min, max), `log` (new lines since the claim
    or the plan, none from the mod's files, or a grep), `screenshot` (the agent looks and records a verdict).
  - `explore`: depth of the neighbour walk and the sweeps; `budget`: real minutes, game days, launch modes;
    `blockers`: what stops the run.
- **Validation before anything is typed:** every id against the mod's and the game's files, every step and check
  against the tools the server advertises, console characters the keyboard cannot type. A claim the session cannot
  check is refused with its reason up front, never skipped silently.
- **The run:** files first (missing localisation in every language the mod ships, undefined sprites, missing
  textures, unknown event ids, flags read but never set), then the error.log baseline and the launch mode, then each
  claim (a failed step fails its claim; only a blocker stops the run), then the exploration list derived from the
  files (every option of a changed event, the events it fires, neighbouring focuses, available blocks asked as
  facts), then the sweeps: the error.log delta attributed to the mod's files, raw keys and unresolved variables in
  what the game shows, the shown text against the loc file, `illegal_position` lines, running unpaused for a set
  time, every map mode, an old save. After each risky step the game's liveness is read; a game that is gone is one
  blocker finding with the last actions and the crash log, and the report is still written.
- **It has looked enough** when every item of the derived list has a verdict; the budget only cuts it short, and
  whatever was cut is listed under "Not covered".
- **The report:** `report.json` and `report.md` (verdict, claims PASS / FAIL / NOT_CHECKABLE / NOT_RUN /
  PENDING_LOOK with evidence, findings by severity with file and line or element, evidence, steps to reproduce and
  confidence, duplicates merged, what was not covered and why), `steps.jsonl` (every call) and `screens/`.
- **Running it:** on Windows the Python server's `hoi4_test {op: validate | run | status | report | verdict}`; on
  macOS (until the native server has its own `hoi4_test`) the command line drives the native server:

  ```
  python -m hoi4_live.testplan validate PLAN.json --mod MOD_FOLDER --game GAME_FOLDER [--tools TOOLS.json]
  python -m hoi4_live.testplan run PLAN.json --mod MOD_FOLDER --game GAME_FOLDER --tools TOOLS.json \
      --call "<command that calls one tool: CMD TOOL ARGS_JSON>" --out REPORT_FOLDER
  ```

  `validate` needs no game: a coordinator can check its plan against the mod before any launch.
- **Proof status:** written and unit-tested against a fake server; not yet run in the game. Not built: a second
  launch mode in one session on macOS, top-bar windows (the interface walk), an old save on macOS, defines (balance
  runs).

### macOS: one command for a testing session

The `hoi4-live-play` MCP server that the installer registers (`hoi4-live mcp`) is the one command. While no campaign
runs it serves a **testing session** against your running game: start the game with your mods, start or load a game,
and ask your agent for anything; on its first tool call the server finds the game (one process of your user, the
configured executable), makes a run folder `runs/<date>-testing` with no plan, attaches and starts the native
runtime there. Every tool is open (console, effects, events, logs, screenshots; images come back in the answer), no
FAIR or META rule applies, the input lease and request ids are added for the agent. `hoi4_run {"op":"status"}` shows
the session (run folder, game process, the last actions); `{"op":"stop"}` lets go of the game.

If the game process goes away during the session (a crash or a close), the next call answers one finding,
`game_exited`, with the last 15 actions, the tails of `exceptions.log`, `error.log` and `system_debug.log` and the
newest folders under `crashes/`; it is also saved as `game_exited.json` in the run folder. The call after that
attaches to the next game you start.

To have the game started for you, run in a terminal:

```
hoi4-live test --launch                 # starts the game executable with -debug
hoi4-live test --launch -- -some_arg    # more game arguments after --
hoi4-live test                          # what a testing session needs: runtime, executable, running game
```

`--launch` starts the game binary itself, never through Steam, and refuses while Steam runs (`--allow-steam` starts
it anyway). The mods are the ones your launcher last enabled (`dlc_load.json`). The terminal keeps the process it
started and waits for it to exit; then any settings file the game changed (`settings.txt`, `pdx_settings.txt`,
`dlc_load.json`) is put back from the copy taken before the start. Ctrl+C stops waiting and leaves the game and its
files as they are. For input the game must be windowed at 1920x1080 with UI scale 1.0 (`hoi4-live doctor`).

**Proven:** nothing of this command has run against the game yet (written and unit-tested). The native runtime it
starts is the one that ran tm193a by hand:

```
hoi4-live-native --attach <PID> <RUN_FOLDER>
hoi4-live-native --session <RUN_FOLDER>/session.json --mac-input <RUN_FOLDER>
```

With no `plan.json` in the run folder the session is a testing session: read, act, and use the test tools.

## Windows: the mod-testing toolkit

1. **Test mode.** The server starts in test mode (the default). `HOI4_LIVE_MODE=campaign` (or `"mode": "campaign"`
   in `config.json`) starts a campaign session instead; a campaign session cannot go back to test mode, and a test
   tool used in it marks the run.
2. **DLC in a scratch user folder.** If you test in a separate user folder (`HOI4_LIVE_USER_DIR`), call
   `hoi4_prepare` first (or `hoi4_launch {"prepare_dlc": true}`): it copies the two files the Paradox launcher keeps
   for DLC (`launcher-v2.sqlite`, `dlc_signature`) and backs up whatever it replaces. `hoi4_shutdown` puts the folder
   back.
3. **Launch, set up, run, read.** A typical request to your agent:

   > Launch the game in debug mode with my playset, start a new game as GER on 1 January 1936, fire event
   > `my_mod.1`, run 60 days answering every pop-up with the first option, then report every new line in `error.log`
   > and the state of Germany.

4. **Ready-made checks** (testing mode):

   | Tool | What it answers |
   | --- | --- |
   | `hoi4_smoke_namespace` | fires every event of a namespace, answers each option, takes the decisions of a category, and reads `error.log` after each step |
   | `hoi4_check_trigger` | is this trigger true for this country, and which condition fails |
   | `hoi4_check_focus` | can this country take this focus, and what blocks it |
   | `hoi4_sweep_loc` | visits the map and each panel and lists missing localisation keys, raw keys and unresolved `$VARIABLES$` |

5. **Overhaul and total-conversion mods** that rename menus, months or panels are supported through an interface
   profile derived from the mod's own files; see
   [Overhaul and total-conversion mods](LEGACY_WINDOWS_USAGE.md#overhaul-and-total-conversion-mods).

Every tool and argument: [tools.md](tools.md). Setup and configuration: [Windows: the Python server](LEGACY_WINDOWS_USAGE.md).

## macOS: playing a modded game

On macOS the native runtime reads the game's memory, so it sees a modded game exactly as the game holds it.

1. **What the mod adds.** From a checkout of this repository, `python3 scripts/hoi4facts/facts.py mod-diff` compares
   the game with your enabled mods against the plain game: new resources, buildings, decision categories, ideologies,
   focus trees, the mod's own panels and what their buttons cost, and which typed tools the mod no longer matches.
2. **A plan.** A campaign starts from a plan. For a country without a shipped plan, the strategist writes one from the
   mod's files ([Plans and the executor](PLAYING.md#a-plan-for-anything-else-the-strategist)). The plan can be short:
   a goal, the rules, and a stop date.
3. **Run it.** Start the game with your mods from the launcher, start or load the game, then
   `hoi4-live play TAG "goal" --plan FOLDER --until 1937.01.01`. The run stops at that date, saves, and writes
   `report.md`.
4. **Panels no tool knows.** The agent can inspect and use the mod's own interface and keep what worked as a skill:
   [Playing a mod the tools have never seen](LEARNING.md).

For mod tests on macOS without a plan, see [attach to a running game without a plan](#macos-one-command-for-a-testing-session).

## With HOI4 Mod Setup and Agentic HOI4 Modding

[HOI4 Mod Setup](https://github.com/klimPaskov/HOI4-Mod-Setup) installs HOI4 Live Tools as an optional workflow for a
mod project, and [Agentic HOI4 Modding](https://github.com/klimPaskov/Agentic-HOI4-Modding) gives the agent the
`hoi4-live-playtest` skill (checks before the first call, a feature-test recipe: set up, trigger, advance, inspect,
compare saves) and routes debugging play tests through these tools. How the projects fit together:
[Integration](integration.md).
