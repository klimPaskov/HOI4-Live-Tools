# Testing a mod or scenario

The agentic modding workflow: your agent **loads** the mod, **plays** it to a date, **reads** the state and
**reports** what happened, with nobody at the keyboard. Live testing is something you ask for; an agent should never
start the game on its own initiative.

On Windows, start the mod in the usual launcher. In a single-player game, `hoi4_memory {"query":"overview"}`
checks the player and clock without moving the mouse. [Enable test mode](#switch-test-mode-on) and
restart your coding client to check your mod. For example, replace `ABC` with your own tag and
`survey` with part of a flag name or a filename from your mod.

- `hoi4_factories {"country":"ABC"}` shows factories in the states that country owns. A missing row
  can mean the country has no land. Check a flag set by its country history to distinguish those cases.
- `hoi4_memory {"query":"events"}` reads an open event's ID, title, description and choices.
  After choosing an option, use `hoi4_flags {"country":"ABC","query":"survey"}` to see its effects.
- `hoi4_logs {"log":"error","since":"all","grep":"survey"}` reads the error log from disk.
  Check that the log exists, is current and was read in full. An empty match list only rules out
  errors containing the search term in the lines read.

The [Windows tool list](tools.md) covers the desktop server and the installed reader together.

On Linux, use [`hoi4-live start --test`](OWNED_LINUX_LAUNCHER.md#test-your-mod) from the local desktop.
The registered client can inspect the loaded mod. Call `hoi4_factories {}` to find the states' owners,
`hoi4_events {}` while an event is open and `hoi4_flags {"country":"GER","query":"survey"}` to check
its effects. Substitute your tag and flag prefix. The Linux reader cannot answer popups or run a test plan.

## Switch test mode on

**Both servers start in play mode, not in test mode.** Play mode is for playing: ordinary player actions work, the test
tools (`hoi4_console`, `hoi4_eval_effect`, `hoi4_fire_event`, `hoi4_check_trigger` and the others) refuse with
`test_mode_required` without typing anything, and the read tools return only what the player's own screens show
(`hidden_by_fog` names what was refused or removed). **For mod or scenario testing, switch test mode on before the
server starts**, by any one of these, then restart your client. A tool call cannot switch it on.

| Way | Python server (Windows) | Native runtime (macOS) |
| --- | --- | --- |
| `HOI4_TEST_MODE=1` in the `env` block of the client's server entry | yes | yes |
| `HOI4_LIVE_MODE=test` in the same place | yes | no |
| `"mode": "test"` in `config.json` | yes | no |
| `{"test_mode": true}` in `<run folder>/test_mode.json` (not `session.json`: that is the owned-session file) | no | yes |
| a standing plan whose mode is `"test"` | no | yes |

**Windows, the file.** `%LOCALAPPDATA%\hoi4-live-tools\config.json` with `{"mode": "test"}` works for every client and
stays through updates. Create it when it is missing. The `config.json` inside the `app` folder is replaced by an update.

**Windows, Claude Code.** The installer has registered the server for your user, so replace that entry:

```
claude mcp remove --scope user hoi4-live
claude mcp add --scope user hoi4-live -e HOI4_TEST_MODE=1 -- "C:\Users\<you>\AppData\Local\hoi4-live-tools\app\hoi4-live-tools.cmd"
```

or in a project `.mcp.json`:

```json
{
  "mcpServers": {
    "hoi4-live": {
      "command": "C:\\Users\\<you>\\AppData\\Local\\hoi4-live-tools\\app\\hoi4-live-tools.cmd",
      "args": [],
      "env": {"HOI4_TEST_MODE": "1"}
    }
  }
}
```

**Windows, Codex.** In `%USERPROFILE%\.codex\config.toml`, add the `env` line to the server's table:

```toml
[mcp_servers.hoi4-live]
command = 'C:\Users\<you>\AppData\Local\hoi4-live-tools\app\hoi4-live-tools.cmd'
args = []
env = { HOI4_TEST_MODE = "1" }
startup_timeout_sec = 30
tool_timeout_sec = 1800
```

`hoi4-live update` run by 1.5.1 or older removes the `env` entry of Claude Code and Codex once; it does not touch
`config.json`.

`hoi4_status` on Windows shows `mode: "test"`, and `hoi4_session` in the native runtime shows `session: "testing"` and
where the switch came from.

Testing mode is the main mode of HOI4 Live Tools for modders: the full agentic modding workflow
(load the mod, set up a state, play, look, report). In testing mode every tool is open, the console and the other test
tools included, and no FAIR or META rule is checked: the agent uses console commands, effects and events freely, and
needs no campaign plan.

The rules switch on only when a **campaign** is started: a standing plan in the run folder (`hoi4_plan` or
`hoi4-live play`). In a campaign (FAIR or META) every test tool is **refused** (`test_tool_not_in_campaign`): the console, effects,
events, trigger checks, save edits and test plans change nothing, and a skill step that names one is refused the same
way. A run folder that was ever a testing session is **marked** (`test_marks.jsonl`; shown by `hoi4_session` on macOS
and `hoi4_status` on Windows); a marked run is never a clean FAIR or META run. Campaign automation (the
executor, the autopilot) never calls a test tool by itself. A plan whose mode is `"test"` runs the executor without
rules and stays a testing session.

**What decides the session kind (native runtime):** the standing plan's mode: the first set of `_validator.mode`,
`_meta.mode`, `run_spec.mode`, `_run_spec.mode`, else the top-level `"mode"` (a nested mode always wins). `"test"` /
`"testing"`: testing session. No plan file: testing session when test mode is switched on (above), else play. `"meta"`: campaign under
META rules. Any other mode, no mode, or a plan file that does not parse: campaign under FAIR rules (a half-written
plan never lifts the rules). The Python server takes the kind from `HOI4_TEST_MODE`, `HOI4_LIVE_MODE` or `config.json` (above).

**The mark file is a contract:** each line of `test_marks.jsonl` is one JSON object with the stable keys `tool`,
`game_date` (the game date when known, else null), `unix_ms`, `rules` (`"fair"` or `"meta"`) and `request` (the
call's arguments without the lease). Readers (the scorecard, the report, other tools) may rely on `tool` and
`game_date`; new keys may be added, these are not renamed or removed.

### Test setups from an edited save (`hoi4_save_edit`, native runtime)

To start a test from a prepared state, `hoi4_save_edit` changes values of a **plain-text** save on a **copy**. It works
only in a testing session: play mode refuses it (`test_mode_required`), a campaign refuses it
(`test_tool_not_in_campaign`), and the executor and the autopilot can never call it (`test_tool_not_for_automation`).
Binary and ironman saves are refused (`binary_save_unsupported`), because their format is not documented. Write a
text save first with `save_as_binary=no` in the game's `settings.txt`, then `hoi4_save`.

- **Find the key:** `{"save": "GER_1939_05_09_03.hoi4", "list": "countries/GER"}` lists a block's keys and scalar
  values and writes nothing (`""` lists the top of the save).
- **Edit:** `{"save": ..., "path": "countries/GER/<key>", "value": 777}`, or `"edits": [{path, value}, ...]` for up to
  16 values on one copy. Each key in a path must occur exactly once in its block; otherwise the call is refused with
  `ambiguous_path` or `path_not_found` and writes nothing. A number replaces a number and a word replaces a word; the
  value's form is kept.
- **The original is never written.** It is opened read-only, and its SHA-256 (with its size and modification time) is
  checked before and after the copy is made. The answer gives `original.sha256_before`, `sha256_after` and
  `unchanged`; if the original changed, the copy is removed (`original_changed`).
- **The copy is marked.** It is written as `EDITED_<name>_<n>.hoi4` beside the original (never over another file) and
  marked in four places:
  - its name;
  - a comment line at its end (`# hoi4_live save_edit v1 {...}`, which survives copying and renaming);
  - a sidecar `<copy>.edit.json`;
  - a line in `save_edits.jsonl` of the save folder.
- **An edited save is never clean campaign evidence.** When the run's loaded save (`continue_game.json`) carries the
  mark:
  - the runtime writes one run mark (tool `hoi4_save_edit`) to `test_marks.jsonl`, and `hoi4_session` shows
    `edited_save`;
  - in a campaign, every acting tool refuses with `edited_save_in_campaign`;
  - the observation collector and the analytics importers read the mark and never count the run, or a recorded
    edited save, as clean.

Test results are made for another agent to act on without seeing the game: the testing agent does not fix the mod, it
reports to the modding workflow's coordinating agent. Each finding says what is broken, where (panel and element, or
file and key), the evidence (the tool's answer, the `error.log` line, the game date) and how to reproduce it.

| Step | Windows (Python server, `hoi4-live`) | macOS (native runtime) |
| --- | --- | --- |
| Load | `hoi4_launch` with your playset (and `debug: true`), `hoi4_new_game` or `hoi4_load` | you start the game with your mods and start or load the game; the runtime attaches to it, with or without a plan |
| Set up a state | `hoi4_console`, `hoi4_eval_effect`, `hoi4_fire_event` | `hoi4_console`, `hoi4_eval_effect`, `hoi4_fire_event` (proven in the game; see below) |
| Play to a date | `hoi4_time`, `hoi4_advance` | `hoi4_time` sets the speed; `hoi4_wait_for` until a date; with a plan the executor plays |
| Read | `hoi4_state`, `hoi4_briefing`, `hoi4_logs`, `hoi4_save_query`, `hoi4_screenshot` | the read tools (economy, research, focus, armies, wars, events, alerts, the interface tree), `hoi4_logs` and `hoi4_screenshot` |
| Report | `hoi4_scenario`, `hoi4_smoke_namespace` | `hoi4-live report` for a run with a plan |

### What is proven and what is only written

- **Windows (Python server):** the test tools ran live in earlier releases. The default is now play mode (test
  tools refused, testing switched on explicitly as above), and in a campaign a test tool is refused: this change is
  written and unit-tested, not yet run live.
- **macOS (native runtime): proven in the game** on 4 December 2026, HOI4 1.20.1.0, in one testing session with a
  development build of 1.5.0-beta.2: a session with no plan is a testing session (`hoi4_session`), `hoi4_logs` (with
  `system_debug.log`), `hoi4_screenshot` (window and rectangle; the console panel refused while closed),
  `hoi4_console` with its reply image, `hoi4_eval_effect` (+100 political power read back from memory),
  `hoi4_fire_event` (an event opened and answered), `hoi4_check_trigger` (true, false, the failing condition named),
  and the run mark (after a FAIR plan was written, a console call was allowed, written to `test_marks.jsonl`, and the
  run was no longer clean). The fixes for the faults that session found (any client name takes the input lease in a
  testing session, `clean_run` is null outside a campaign, the game date in a mark is plain text, the effect's text
  read-back) are written and unit-tested, not yet run in the game, and the released build itself has not been run
  against the game yet. The console key is the ISO section key (key code 10; `toggle_key_code` picks
  another), which opened the console by hand on the 1.20.1 macOS game. Whether the console is open is read from a
  capture of the game window before and after (its frame colour, or the change in its zone when a dark panel hides
  the frame): an open console is not toggled again, a toggle with no visible effect stops the call before anything is
  typed, and the close is checked. The console's reply comes back as an image of its output area (also saved under
  `screenshots/` in the run folder); the game writes console replies to no log, so there is no text copy. The answer
  also carries the new `error.log` and `game.log` lines.
- `hoi4_screenshot` (macOS): the whole window, a rectangle `[x, y, width, height]` in game
  pixels, or the `console` panel. The full-size PNG is saved under `screenshots/` in the run folder and the image comes
  back in the answer (MCP image content, no wider than `max_width`, default 960). A pure read: no lease, never a mark.
- `hoi4_check_trigger` (macOS): each top-level condition is asked through the console as an
  `if` whose `log` effect writes `<tag>_<n> TRUE|FALSE` to `game.log`, and the answer is read back from there. A false
  block is not yet explained by its children (the Python server does that). `hoi4_logs` also reads
  `system_debug.log`, where the game writes "illegal position" lines for clipped interface elements.
- The console is not available in multiplayer or ironman games (the 1.20.1 binary's own message); the native tools
  do not read those flags yet, so the refusal shows only in the reply image.
- **Not built on macOS yet:** named panels other than the console, a false block's explanation in `hoi4_check_trigger`,
  `hoi4_check_focus`, `hoi4_smoke_namespace`, `hoi4_scenario`, `hoi4_sweep_loc`, the interface review report and
  balance runs.

### Test plans: deliberate and autonomous testing

A test session usually starts from a **test plan** the modding workflow's coordinating agent sends: what changed,
the claims to verify, how far to explore around the change, the budget. The tester runs it on purpose, step by step,
explores systematically around what changed, and reports back; it never edits the mod. A test plan is not a
campaign plan: it lives in the report folder, never in the run folder's `plan.json`, and never starts the executor.

- **Format:** `hoi4-test-plan/1`, schema `hoi4_live/testplan/test_plan.schema.json` (the native crate keeps a byte-identical copy in `native/src/testplan/`; tests in both keep them equal). A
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
- **No plan sent ("test my change"):** `hoi4_test {op: derive | run, git_range: "HEAD~1..HEAD"}` (or
  `changed_files: [...]`) derives the plan from what changed in the mod: the definitions whose lines the change
  touches (events, focuses, decisions, ideas, GUI windows, loc keys, defines, scripted effects and triggers), a claim
  for each from what its file says (an event fires and shows its title and options, a focus completes without a mod
  error, a decision's visible block holds, a window is on screen) and a final "no error.log line from the mod"
  claim. The report marks the plan as derived and lists every assumption under "Plan derived from the change".
- **Default exploration:** one step of neighbours around what changed and all the standard sweeps, capped at 60 live
  checks (`explore.max_items`); anything cut is listed under "Not covered".
- **Screenshots:** detectors first (the interface text read, when the server has it, for raw keys and unresolved
  text); what they cannot decide comes back as `pending_looks` (the image and a precise question). The calling agent
  looks and records `hoi4_test {op: verdict, claim, check, ok, note}`; the note (what it saw) is kept as the reason.
- **Running it:** one tool, `hoi4_test {op: validate | derive | run | status | report | verdict}`, in both servers:
  the native server on macOS (`hoi4_test` is part of `hoi4-live-native`) and the
  Python server on Windows. Both read the same schema and write the same report for the same plan (a test compares
  them). `validate` and `derive` need no game: give `mod_dir` and `game_dir`, and a coordinator can check its plan
  against the mod before any launch. In a running session the mod folder is the plan's `mod.path` or `mod.name`, else
  the last enabled mod, and the game folder the running game's. A run takes the input lease for its steps (or uses
  `lease_token`) and releases it after.
- **Proof status:** the plan format and the Python runner ran in the game on 4 Dec (a plain game and The New Order 1.10.0c on 1.20.1, through the native server's tools); their faults (answering an event before its screenshot, option numbers instead of keys, a tool failure reported as a mod finding) are fixed in both runners. The native `hoi4_test` is written and unit-tested against a fake game, with the same report as the Python runner; not yet run in the game. Not built: a second launch
  mode in one session on macOS, top-bar windows (the interface walk), an old save on macOS, defines (balance runs),
  bounded day steps on the native server.

### macOS: attach to a running game without a plan

Start the game yourself with your mods (same user, supported build), start or load a game, then make a run folder
of your own (owned by you, not writable by others) and attach. `input.json` names the controller and the country you
play; the last command is the stdio MCP server your client starts (here registered with Claude Code):

```sh
NATIVE="$HOME/Library/Application Support/hoi4-live-tools/native/hoi4-live-native"
RUN="$HOME/hoi4-tests/run1"
mkdir -p -m 700 "$RUN"
"$NATIVE" --attach "$(pgrep -x hoi4)" "$RUN"
printf '{"controller": "hoi4-live-play", "player": "GER"}\n' > "$RUN/input.json"
claude mcp add hoi4-live-test -- "$NATIVE" --session "$RUN/session.json" --mac-input "$RUN"
```

With no `plan.json` in the run folder the session is a play session; with test mode switched on
(`HOI4_TEST_MODE=1`, or `{"test_mode": true}` in `<RUN_FOLDER>/test_mode.json`) it is a testing session: read, act, and
use the test tools. Acting tools take the input lease first (`hoi4_input_lease {"op": "acquire", "holder": "<your
client's name>"}`), then pass its `lease_token` and a fresh `request_id` with each call. This manual route ran in the
game through the developer test setup; started from an installed release it is not proven yet. One command that does all
of this through the registered `hoi4-live-play` server is not in 1.5.0.

## Test shortcuts

On Windows, [enable test mode](#switch-test-mode-on) and load your playset. Ask the agent to call
`hoi4_shortcuts {}` for the screen names, then `hoi4_shortcuts {"screen":"topbar"}` for the buttons
and their keys. The desktop server reads the game files, enabled mods in load order and your selected
keyboard profile. It remembers successful and failed checks separately for each combination.

To try a mod button, supply its exact GUI names and some text that identifies the screen. For example,
if the panel says **Workshop** and the button should open a **Factory Inspection** window, use

```json
{"screen":"workshop","action":"inspect","press":true,"visible":"Workshop","expect":"Factory Inspection"}
```

The server checks the first text and the absence of the second, sends the key once and looks for the
new text. If it cannot confirm the result, inspect the screen before taking another action.

### Give an unbound button a temporary key

With the game closed, pass `test_hotkeys` to `hoi4_launch`. Substitute your own mod's GUI names.
This example requests a key for the mod button, one for speed 5 and a shortcut back to state 55.

```json
{
  "test_hotkeys": [
    {"screen":"workshop","action":"inspect"},
    {"screen":"topbar","action":"button_speedstep5"},
    {"screen":"hoi4_live_places","action":"state_55"}
  ]
}
```

Omit `key` for an unused shortcut, or request a letter or chord such as `"key":"shift+j"`.
The server refuses duplicate buttons and occupied keys. Use `hoi4_map {"target":"55"}` for the
first visit so the server can learn the camera position through Find. It checks later shortcut
jumps against that position on the minimap.

The temporary mod loads last in a private playset. When the game exits the server removes the
bindings and keeps your saves. Your original settings, playset, game files and source mod stay unchanged.
On Linux, where the reader is available, pass the **array** alone in a JSON file to
`hoi4-live start --test --hotkeys FILE`. The launcher prints the keys for use in the private game.
The Linux client reads game state and leaves the controls to you.

## Windows: the mod-testing toolkit

1. **Test mode.** The server starts in play mode; [switch test mode on](#switch-test-mode-on) first.
   `HOI4_LIVE_MODE=campaign` (or `"mode": "campaign"` in `config.json`) starts a campaign session; a campaign session
   cannot go back to test mode, and a test tool is refused in it.
2. **DLC in a scratch user folder.** If you test in a separate user folder (`HOI4_LIVE_USER_DIR`), call
   `hoi4_prepare` first (or `hoi4_launch {"prepare_dlc": true}`): it copies the two files the Paradox launcher keeps
   for DLC (`launcher-v2.sqlite`, `dlc_signature`) and backs up whatever it replaces. `hoi4_shutdown` puts the folder
   back. The game takes its user folder from `gameDataPath` in `launcher-settings.json` (in the game's folder), not from
   that variable: point `gameDataPath` at the scratch folder too, and put it back afterwards. Do not rely on
   `-userdir=<folder>` in `launch.args` on Windows: the game ignored it when it was tried on 18 December 2026 and used the
   folder of `gameDataPath`. The macOS and Linux games follow the argument. `hoi4_launch` refuses when the two folders
   differ, unless `allow_user_dir_mismatch` is true.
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

For mod tests on macOS without a plan, see [attach to a running game without a plan](#macos-attach-to-a-running-game-without-a-plan).

## With HOI4 Agentic Setup and Agentic HOI4 Modding

[HOI4 Agentic Setup](https://github.com/hoopsmc/HOI4-Mod-Setup) installs HOI4 Live Tools as an optional workflow for a
mod project, and [Agentic HOI4 Modding](https://github.com/hoopsmc/Agentic-HOI4-Modding) gives the agent the
`hoi4-live-playtest` skill (checks before the first call, a feature-test recipe: set up, trigger, advance, inspect,
compare saves) and routes debugging play tests through these tools. How the projects fit together:
[Integration](integration.md).
