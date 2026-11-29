# Testing a mod or scenario

The agentic modding workflow: your agent **loads** the mod, **plays** it to a date, **reads** the state and
**reports** what happened, with nobody at the keyboard. Live testing is something you ask for; an agent should never
start the game on its own initiative.

Which tools do this depends on the system:

| Step | Windows (Python server, `hoi4-live`) | macOS (native runtime, `hoi4-live-play`) |
| --- | --- | --- |
| Load | `hoi4_launch` with your playset (and `debug: true`), `hoi4_new_game` or `hoi4_load` | you start the game with your mods from the launcher and start or load the game; `hoi4-live play` attaches |
| Set up a state | console in test mode: `hoi4_eval_effect`, `hoi4_fire_event`, `hoi4_console` | no console (campaign rules): the plan and the typed tools set things up the way a player would |
| Play to a date | `hoi4_time` (runs time and answers pop-ups by policy), `hoi4_advance` | the executor runs the plan; `hoi4_wait_for` until a date or an event; `hoi4_time` sets the speed |
| Read | `hoi4_state`, `hoi4_briefing`, `hoi4_logs` (`error.log`, `game.log`), `hoi4_save_query` (plain-text saves) | the 196 read tools (economy, research, focus, armies, wars, events, alerts, the interface tree) |
| Report | `hoi4_scenario` (one report from a scripted scenario), `hoi4_smoke_namespace` | `hoi4-live report` and the run folder's `report.md` |

## Windows: the mod-testing toolkit

1. **Test mode.** The server starts in campaign mode, which refuses the console. For mod tests set
   `HOI4_LIVE_MODE=test` (or `"mode": "test"` in `config.json` in the install folder) before the client starts the
   server.
2. **DLC in a scratch user folder.** If you test in a separate user folder (`HOI4_LIVE_USER_DIR`), call
   `hoi4_prepare` first (or `hoi4_launch {"prepare_dlc": true}`): it copies the two files the Paradox launcher keeps
   for DLC (`launcher-v2.sqlite`, `dlc_signature`) and backs up whatever it replaces. `hoi4_shutdown` puts the folder
   back.
3. **Launch, set up, run, read.** A typical request to your agent:

   > Launch the game in debug mode with my playset, start a new game as GER on 1 January 1936, fire event
   > `my_mod.1`, run 60 days answering every pop-up with the first option, then report every new line in `error.log`
   > and the state of Germany.

4. **Ready-made checks** (in test mode):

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

Not on macOS yet: the console, event firing and `error.log` tools (they belong to the Windows test mode), and a plain
"attach and read" session without a campaign plan.

## With HOI4 Mod Setup and Agentic HOI4 Modding

[HOI4 Mod Setup](https://github.com/klimPaskov/HOI4-Mod-Setup) installs HOI4 Live Tools as an optional workflow for a
mod project, and [Agentic HOI4 Modding](https://github.com/klimPaskov/Agentic-HOI4-Modding) gives the agent the
`hoi4-live-playtest` skill (checks before the first call, a feature-test recipe: set up, trigger, advance, inspect,
compare saves) and routes debugging play tests through these tools. How the projects fit together:
[Integration](integration.md).
