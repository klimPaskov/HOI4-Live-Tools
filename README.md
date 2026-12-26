<h1 align="center">HOI4 Live Tools</h1>

<p align="center">
  An <a href="https://modelcontextprotocol.io/">MCP</a> server that lets your coding agent test your <em>Hearts of Iron IV</em> mods and play the game live.
</p>

<p align="center">
  <a href="https://hoi4factory.app"><img alt="Website" src="https://img.shields.io/badge/Website-hoi4factory.app-1f6feb"></a>
  <a href="https://github.com/hoopsmc/HOI4-Live-Tools/releases"><img alt="Download" src="https://img.shields.io/github/v/release/hoopsmc/HOI4-Live-Tools?include_prereleases&label=Download&logo=github&color=2ea44f"></a>
  <a href="https://discord.gg/rAXesGcT2t"><img alt="Discord" src="https://img.shields.io/badge/Discord-Join%20Community-7289da?logo=discord&logoColor=white"></a>
  <a href="https://www.youtube.com/@ChaosRedux"><img alt="YouTube" src="https://img.shields.io/badge/YouTube-Chaos%20Redux-ff0000?logo=youtube&logoColor=white"></a>
  <a href="https://ko-fi.com/hoopsmccann"><img alt="Ko-fi" src="https://img.shields.io/badge/Ko--fi-Support%20the%20Project-ff5e5b?logo=kofi&logoColor=white"></a>
  <a href="https://github.com/hoopsmc/HOI4-Live-Tools/issues"><img alt="Issues" src="https://img.shields.io/badge/Bugs%20%26%20Ideas-Issues-24292f?logo=github&logoColor=white"></a>
</p>

<p align="center">
  <a href="#test-my-mod">Test my mod</a> ·
  <a href="#what-it-can-do">What it can do</a> ·
  <a href="#part-of-the-agentic-hoi4-modding-workflow">Workflow</a> ·
  <a href="#install">Install</a> ·
  <a href="#play-a-campaign">Campaigns</a> ·
  <a href="docs/TOOL_REFERENCE.md">Tool reference</a> ·
  <a href="#documentation">Documentation</a>
</p>

Your agent can test mods without you sitting at the keyboard: it launches the game, loads a save, fires events,
answers pop-ups, runs time forward and reads the error log. It can also play campaigns through the real game
interface, from focuses, research and production to construction, politics, diplomacy, armies, navies and air
forces. In a mod it has never seen, even a total conversion, it learns: it reads what the mod adds, inspects the
mod's own panels, tries a button, sees what changed and keeps what worked as a skill for later games.

It works with Claude Code, Codex, Cursor, OpenCode and any other MCP client whose model uses tools. The agent reads
the running game without pausing it and acts through the same input a player uses, checking every result.

> [!TIP]
> The easiest way in is **[HOI4 Agentic Setup](https://github.com/hoopsmc/HOI4-Mod-Setup/releases/latest)**:
> tick **HOI4 Live Tools** when you set up your mod and the app installs it, registers it with your coding client
> and adds the playtest skill that teaches your agent how to use it.

## Test my mod

Open your mod in your coding client and say:

> **Test my mod.**

That is the whole instruction. The agent works out the rest:

| | What the agent does |
| --- | --- |
| **Finds what changed** | Reads your mod and its recent changes (events, focuses, decisions, ideas, interface windows, localisation, scripted effects and triggers) and turns them into claims to check. |
| **Checks the files first** | Missing localisation in every language the mod ships, undefined sprites, missing textures, unknown event ids, flags read but never set. |
| **Gets into the game** | Launches the game with your mod in debug mode, or attaches to the game you started, then starts or loads a game as the right country. |
| **Exercises the content** | Fires your events and answers every option, takes focuses and decisions, checks triggers and `available` blocks, opens your interface windows and sets up situations with effects and the console. |
| **Plays through time** | Runs the game forward to the dates that matter while it watches `error.log`, `game.log` and the screen. |
| **Reports with evidence** | A report your modding agent can act on without seeing the game: verdict per claim, each finding with file and line or panel and element, the log line, a screenshot, the game date and the steps to reproduce. |

You can be as specific as you like ("Test the new Irish civil war events", "Check that `my_mod.12` fires on
1 March 1936 and every option works"), but you never have to be. A tester never edits your mod: it reports, and
your modding agent fixes.

> [!NOTE]
> The server starts in **play mode**, which refuses the console, effects, events and the other test tools. To test a mod,
> [switch test mode on](docs/MOD_TESTING.md#switch-test-mode-on) once: then every tool is open and no campaign rule
> applies. On macOS, start the game with your mods first; the agent attaches to it.
> [Testing a mod](docs/MOD_TESTING.md) has the details, test plans and the report format.

## What it can do

<table>
  <tr>
    <td width="50%" valign="top">
      <h3>Test mods</h3>
      Derives a test plan from what changed, or follows one your modding agent sends. Console, effects, events,
      trigger and focus checks, screenshots, <code>error.log</code> and <code>game.log</code>, run as one test plan
      by <code>hoi4_test</code>, with a structured report. On Windows it also launches the game with your playset,
      sweeps the screen for missing localisation and fires a whole event namespace.
    </td>
    <td width="50%" valign="top">
      <h3>Read the game live</h3>
      The clock, economy, research, focus, production, construction, armies, fronts, battles, fleets, air wings,
      diplomacy, intelligence, supply, weather and the interface itself, read while the game keeps running. Reads
      never pause the game or move the cursor.
    </td>
  </tr>
  <tr>
    <td valign="top">
      <h3>Act like a player</h3>
      Over 100 typed action tools use ordinary player input: research and focuses, factories and railways,
      production lines and designs, laws, advisers, decisions and diplomacy, templates, armies, fronts and battle
      plans, encirclements, naval invasions, air missions, peace conferences. Each action is checked against the
      game afterwards and returns a receipt.
    </td>
    <td valign="top">
      <h3>Play whole campaigns</h3>
      <code>hoi4-live play</code> runs a country from a plan: an executor carries out the routine every game day,
      and the agent takes the decisions no rule covers. Plans ship for Italy, Ethiopia, Germany, China and Poland;
      for any other country the agent writes its own.
    </td>
  </tr>
  <tr>
    <td valign="top">
      <h3>Learn any mod</h3>
      Lists what a mod adds against the plain game (resources, buildings, decisions, focus trees, scripted
      interfaces and their buttons), inspects the mod's own panels, tries a button, sees what changed and saves
      what worked as a skill it can run again in later sessions and campaign plans.
    </td>
    <td valign="top">
      <h3>Campaign analytics</h3>
      Every campaign records its metrics and events: factories, divisions, equipment, losses, decisions and outcomes.
      The agent and you query them as time series and event logs while the game runs, in the export format of
      <a href="https://github.com/zVSciy/Hoi4_IC_Graphs">IC Graphs</a>.
    </td>
  </tr>
</table>

The native runtime's tools by family; every tool, with its arguments, is in the [tool reference](docs/TOOL_REFERENCE.md):

| Family | Covers |
| --- | --- |
| Testing | sessions, console, effects, events, trigger checks, screenshots, logs, test plans and reports |
| Session, time and plans | game speed, waiting for a date or an event, the standing plan and its executor, saves, alerts |
| Economy, construction and production | factories, resources, trade, the construction queue, railways, production lines, military industrial organisations |
| Research, focus and special projects | research slots, national focus, doctrines, special projects |
| Politics, diplomacy and intelligence | laws, advisers, decisions, diplomacy, factions, war goals, peace conferences, the intelligence agency |
| Army | divisions, armies and commanders, templates, training, fronts, battle plans, encirclements, orders |
| Navy and air | fleets, naval missions and invasions, convoys, air wings, air missions and bases |
| Map, supply, designs and equipment | states and provinces, supply, weather, war statistics, the tank, ship and plane designers, stockpiles |
| Mod panels and skills | inspecting and acting on any panel, saving and running learned skills |

## Part of the Agentic HOI4 Modding workflow

HOI4 Live Tools is the live-testing piece of **[Agentic HOI4 Modding](https://github.com/hoopsmc/Agentic-HOI4-Modding)**,
the full workflow for building HOI4 mods with a coding agent. Your agent writes the mod with the kit and the
modding tools, then tests it in the running game with HOI4 Live Tools, and the report goes straight back into the
next fix.

| Project | Its part |
| --- | --- |
| **[HOI4 Agentic Setup](https://github.com/hoopsmc/HOI4-Mod-Setup)** | The desktop app for Windows, macOS and Linux that prepares your mod and installs everything below, HOI4 Live Tools included, and registers it with your coding clients. |
| **[Agentic HOI4 Modding](https://github.com/hoopsmc/Agentic-HOI4-Modding)** | The kit: project instructions, skills, specialist agents and an offline wiki. Its `hoi4-live-playtest` skill routes "test my mod" to HOI4 Live Tools. |
| **[HOI4 Agent Tools](https://github.com/hoopsmc/hoi4-agent-tools)** | Builds and previews focus trees, events, decisions, interfaces and maps, and checks script before the game ever starts. |
| **[HOI4 Imagegen](https://github.com/hoopsmc/hoi4-imagegen-mcp)** | Makes focus icons, event pictures, portraits and flags at the exact size and format the game expects. |
| **HOI4 Live Tools** | Tests the result in the running game and plays it like a player. |

How the setup app and the kit install and call HOI4 Live Tools: [Integration](docs/integration.md).

Two newer tools work beside these:

<table>
  <tr>
    <td>
      <b><a href="https://github.com/hoopsmc/hoi4-script-extender">HOI4 Script Extender</a></b><br>
      Lets mods react to battles, close borders and change the ground with ordinary script. Windows, open beta 1.20.3.
    </td>
  </tr>
  <tr>
    <td>
      <b><a href="https://github.com/hoopsmc/hoi4-blender-tools">HOI4 Blender Tools</a></b><br>
      Open, edit, check and export the game's models and animations in Blender.
    </td>
  </tr>
</table>

## Install

Downloads and docs for all HOI4 Factory tools are on [hoi4factory.app](https://hoi4factory.app) ([docs.hoi4factory.app](https://docs.hoi4factory.app)).

### With HOI4 Agentic Setup (recommended)

1. Download **[HOI4 Agentic Setup](https://github.com/hoopsmc/HOI4-Mod-Setup/releases/latest)** and create a
   mod or import an existing one.
2. Tick **HOI4 Live Tools** among the optional workflows. The app installs it, registers it with your coding
   clients and shows **ready** on the project page.
3. Restart your coding client, open your mod and say **"Test my mod."**

### From the command line

You need Python 3.9 or newer and an MCP client. **1.6.0 starts on Windows** for the
1.20.3.0.bb4c open beta (9926). On macOS and Linux, keep your current installation until the
[1.6.0 release](https://github.com/hoopsmc/HOI4-Live-Tools/releases/tag/v1.6.0) lists your platform archive.
These commands install 1.6.0 even while GitHub lists 1.5.2 as Latest.

On macOS and Linux, once your archive is listed, run the following command.

```sh
curl -fsSL https://github.com/hoopsmc/HOI4-Live-Tools/releases/download/v1.6.0/install.sh | sh
```

Windows (PowerShell):

```powershell
irm https://github.com/hoopsmc/HOI4-Live-Tools/releases/download/v1.6.0/install.ps1 | iex
```

The installer checks every file against the release checksums, installs for your user and registers the servers
with the MCP clients it finds (Claude Code, Codex, Cursor, OpenCode). Restart your client, then run:

```sh
hoi4-live doctor
```

It checks the install, the game and its version, memory access, the input and screen permissions, the game's
display settings, Steam and your mods, and prints the one step that fixes each missing item. It only reads and never
changes a system setting.

> [!IMPORTANT]
> On macOS, the first run needs memory access: Developer mode and your user in the `_developer` group. The doctor
> prints both commands for you to run. In the game, choose Options > Graphics: Windowed, 1920x1080, UI scaling 1.0.

<details>
<summary><b>Manual install, updates and uninstalling</b></summary>

<br>

Download [hoi4-live-tools-1.6.0.zip](https://github.com/hoopsmc/HOI4-Live-Tools/releases/download/v1.6.0/hoi4-live-tools-1.6.0.zip),
unpack it and run `python3 install.py`
(Windows: `python install.py`) in that folder. The installer downloads the matching native runtime on supported systems.

To register the server by hand, the macOS entry for Claude Code is:

```sh
claude mcp add hoi4-live-play -- "$HOME/Library/Application Support/hoi4-live-tools/hoi4-live" mcp
```

Other clients take the same command and argument.

**Upgrading from 1.5.1?** Run the install command above again. The old updater can remove
`HOI4_TEST_MODE` from your Claude Code or Codex configuration.

**Upgrading from 1.5.2 on Windows or Linux?** Run the install command again to add the Windows reader or register
the Linux client. After that, use `hoi4-live update`.
`hoi4-live uninstall` removes the program, the native runtime, the command and the client registrations.

Every system and client, step by step: [Install](docs/INSTALL.md). Windows usage and configuration:
[Windows: the Python server](docs/LEGACY_WINDOWS_USAGE.md).

</details>

### Platforms

| | macOS (Apple silicon) | Windows | Linux (x86_64) |
| --- | --- | --- | --- |
| Runtime | Native runtime, over 200 tools | Python server with native reads and screen controls | Native reader with its own [launcher](docs/OWNED_LINUX_LAUNCHER.md) |
| Mod testing | yes | yes, including your launcher playset | read the game with your selected mods |
| Campaigns (`hoi4-live play`) | yes | through the Python server | no |
| Game version for native reads | See the [build list](docs/GAME_VERSIONS.md) | 1.20.3.0.bb4c (9926, x86_64) | See the [build list](docs/GAME_VERSIONS.md) |

On **Windows**, start a single-player game normally and ask the agent for the date or your factory counts.
The installed server reads them directly when it recognizes the game. It still uses the window to click buttons,
and can read the clock from the screen if an update changes the executable.
For a mod test, [turn on test mode](docs/MOD_TESTING.md#switch-test-mode-on) and ask for the new country's
factories, the text and choices of an open event, and the script flags left by your answer.
Use [shortcuts in test mode](docs/MOD_TESTING.md#test-shortcuts) to see the keys your playset uses.

On **Linux**, close Steam and run `hoi4-live start` on your local X display. Load a single-player game,
then ask the registered `hoi4-live` server for `hoi4_overview`. Use `hoi4-live start --test` for script flags
and variables. The [Linux guide](docs/OWNED_LINUX_LAUNCHER.md) explains how to select a playset.

> [!NOTE]
> The native runtime reads exactly the game builds it has a table for and refuses any other build by name, so a
> Steam update never feeds it wrong data. [Game versions](docs/GAME_VERSIONS.md) explains how to keep a supported
> build and how a new one is brought up. [Status](docs/STATUS.md) keeps what is tested on each system.

## Usage examples

> **Test my mod.**

The agent finds what changed, checks the files, gets into the game, exercises the content, plays through time and
reports with evidence.

> **Start a new game as GER on 1 January 1936, fire event `my_mod.1`, run 60 days taking the first option of every
> pop-up, then report every new line in `error.log` and the state of Germany.**

A precise scenario when you already know what to look at.

> **Play Italy and conquer Ethiopia before 1937.**

A campaign: on macOS, `hoi4-live play ITA "conquer Ethiopia before 1937"` attaches to your game and prints the one
line to give your agent.

## Play a campaign

Start a new game as the country (Normal difficulty, historical AI), leave it paused on the first day and run:

```sh
hoi4-live play ITA "conquer Ethiopia before 1937"
```

The command attaches to your game, switches on the plan's executor, starts a supervisor and prints one line to give
your agent. The game keeps running while the agent plays: the executor does the daily routine and the agent decides
the rest, from research and production to fronts, encirclements and peace deals. `hoi4-live report` shows where the
run stands; `hoi4-live stop` ends it. A long campaign continues in segments from the game's own saves.
[Play a campaign](docs/CAMPAIGN_GUIDE.md) walks through it, and [Plans and the executor](docs/PLAYING.md) explains how
the agent plays.

> [!IMPORTANT]
> Campaigns are played fair. **FAIR** (the default) follows common multiplayer house rules; **META** allows the
> tricks a human player can use through the interface. Neither uses console commands, save editing, reload-to-undo
> or hidden enemy information. A test tool used during a campaign marks the run, which then no longer counts as a
> clean FAIR or META run.

On macOS an optional in-game command module posts the same commands a player's click posts, through the game's own
checks, which is faster and more precise than moving the mouse. It works in single player only, never edits the
game's files or saves, and is off unless you start the game with it: [The in-game command module](docs/IN_GAME_MODULE.md).

## Documentation

| Page | For |
| --- | --- |
| [Install](docs/INSTALL.md) and [Troubleshooting](docs/TROUBLESHOOTING.md) | installing on every system, MCP clients, common problems |
| [Testing a mod or scenario](docs/MOD_TESTING.md) | the testing workflow, test plans and the report |
| [Playing a mod the tools have never seen](docs/LEARNING.md) | reading what a mod adds, learning its panels, saving skills |
| [Play a campaign](docs/CAMPAIGN_GUIDE.md) and [Plans and the executor](docs/PLAYING.md) | `hoi4-live play` from the first command to the report |
| [Campaign playbook](skills/hoi4-campaign-playbook/SKILL.md) | the strategy and the FAIR and META rules the agent plays by |
| [Tool reference](docs/TOOL_REFERENCE.md) and [Windows tools](docs/tools.md) | every tool with its arguments |
| [Status](docs/STATUS.md) and [Game versions](docs/GAME_VERSIONS.md) | what works where, and what happens when the game updates |
| [Integration](docs/integration.md) | the installer contract used by HOI4 Agentic Setup and Agentic HOI4 Modding |
| [Every page](docs/README.md) and the [changelog](CHANGELOG.md) | the full index |
| [docs.hoi4factory.app](https://docs.hoi4factory.app) | docs for all HOI4 Factory tools |

## Fair play and safety

- **Your own game, on your own computer.** The tools drive the game running on your machine, in single player.
- **Your files.** Nothing changes your game files, settings or mods. A campaign writes its own run folder and the
  game's own saves.
- **Your system.** Nothing changes a system security setting or asks for a password; the doctor prints the commands
  for you to run.
- **Not affiliated.** This is an independent fan project, not affiliated with or endorsed by Paradox Interactive.
  "Hearts of Iron IV" is a trademark of Paradox Interactive AB.

## Community and contributing

Bugs, questions and ideas: [GitHub Issues](https://github.com/hoopsmc/HOI4-Live-Tools/issues) or the
[Discord](https://discord.gg/rAXesGcT2t). A useful report names your system, the game version, the output of
`hoi4-live doctor`, the tool call and its reply. Support the project on [Ko-fi](https://ko-fi.com/hoopsmccann).

Pull requests are welcome. Python 3.9+: `python -m pip install -e .` and `python -m unittest discover -s tests`.
Rust (the native runtime): `cargo test --manifest-path native/Cargo.toml --locked`. The conventions are in
[AGENTS.md](AGENTS.md).

## Licence

HOI4 Live Tools is free for non-commercial use under the [PolyForm Noncommercial License 1.0.0](LICENSE): you may
use it, change it and share it for any non-commercial purpose. Commercial use, including selling it or a version of
it, running a paid service on it, or monetised videos and streams made with it, needs the author's permission.
Third-party notices are in [NOTICE](NOTICE).
