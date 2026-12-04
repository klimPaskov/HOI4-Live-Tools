<h1 align="center">HOI4 Live Tools</h1>

<p align="center">
  An <a href="https://modelcontextprotocol.io/">MCP</a> server that lets an AI agent play and test <em>Hearts of Iron IV</em> live.
</p>

<p align="center">
  <a href="https://github.com/klimPaskov/HOI4-Live-Tools/releases"><img alt="Releases" src="https://img.shields.io/github/v/release/klimPaskov/HOI4-Live-Tools?include_prereleases&label=Release&logo=github&color=2ea44f"></a>
  <a href="https://discord.gg/rAXesGcT2t"><img alt="Discord" src="https://img.shields.io/badge/Discord-Join%20Community-7289da?logo=discord&logoColor=white"></a>
  <a href="https://www.youtube.com/@ChaosRedux"><img alt="YouTube" src="https://img.shields.io/badge/YouTube-Chaos%20Redux-ff0000?logo=youtube&logoColor=white"></a>
  <a href="https://ko-fi.com/klimpaskov"><img alt="Ko-fi" src="https://img.shields.io/badge/Ko--fi-Support%20the%20Project-ff5e5b?logo=kofi&logoColor=white"></a>
  <a href="https://github.com/klimPaskov/HOI4-Live-Tools/issues"><img alt="Issues" src="https://img.shields.io/badge/Bugs%20%26%20Ideas-Issues-24292f?logo=github&logoColor=white"></a>
</p>

HOI4 Live Tools connects a coding agent (Claude Code, Codex, Cursor, OpenCode or any MCP client) to a running game of
Hearts of Iron IV. The agent reads the game's state directly and plays through ordinary player input: it can run a
whole campaign from a written plan, or load a mod, play it to a date and report what happened.

> **Status: under active development.** Things change from week to week, some tools are not live-tested yet, and no
> campaign has been accepted as finished. Please try it, and tell us what breaks.

> **Releases.** The latest published release is [1.4.2](https://github.com/klimPaskov/HOI4-Live-Tools/releases/tag/v1.4.2). This page describes
> **1.5.0-beta.2**, the next pre-release (the native runtime for HOI4 1.20.1, testing mode by default, the in-game command module), which is
> in preparation and not published yet. With 1.4.2 you get the Python server on Windows (mod testing; last live run on
> HOI4 1.19.4.2, not tested on 1.20.1) and a native runtime for macOS and Linux that reads only HOI4 1.19.4.1, so it
> refuses the current game, 1.20.1. [Install](docs/INSTALL.md) shows how to install 1.4.2 on each system.

Part of the HOI4 modding toolkit: [HOI4 Mod Setup](https://github.com/klimPaskov/HOI4-Mod-Setup) installs it for you,
[Agentic HOI4 Modding](https://github.com/klimPaskov/Agentic-HOI4-Modding) gives your agent modding skills, and
[HOI4 Agent Tools](https://github.com/klimPaskov/hoi4-agent-tools) builds and previews mod content.

## What works today

| | macOS (Apple silicon) | Windows | Linux (x86_64) |
| --- | --- | --- | --- |
| What you get | The native runtime: **196 tools** that read the game's memory and act with ordinary input; `hoi4-live play` campaigns with a plan and an executor; the experimental in-game command module | The Python server: **52 tools** that read the screen; mod testing (launch with your mods, console, events, `error.log`) | The native runtime |
| Game version | **1.20.1.0** from Steam (the runtime reads exactly this build) | Any version; last live run on 1.19.4.2 | 1.20.1.0 |
| How far it is tested | **The tested platform.** The tools are run against the live game; campaigns are played live (Italy against Ethiopia won on 1.19.4.1; on 1.20.1.0 Germany took Poland in 19 and 26 days from a 1939 save; the West and a full 1936 campaign are not there yet) | Mod-testing tools live-tested on 1.19.4.2. The native runtime's Windows reader passed a first live read check and is not in this release | A layout table for 1.20.1.0 ships; the runtime only reads a game its own launcher started, and no MCP client is registered yet. For developers |

The [status page](docs/STATUS.md) keeps the details, and [Game versions](docs/GAME_VERSIONS.md) says what happens when
Steam updates the game.

## Quick start (macOS)

You need a Mac with Apple silicon, Hearts of Iron IV 1.20.1.0 from Steam, Python 3.9 or newer, a display that can
show a 1920x1080 window, and an MCP client with a model that uses tools.

**1. Install** the next pre-release, 1.5.0-beta.2: the macOS route below needs it, because the published 1.4.2 does
not read HOI4 1.20.1. It is in preparation and not published yet; its one-line install command is added here and in
[Install](docs/INSTALL.md) on the day it is. Until then, [Install](docs/INSTALL.md) shows what the published 1.4.2
gives on each system.


The installer checks every file against the release's `SHA256SUMS.txt`, installs into
`~/Library/Application Support/hoi4-live-tools`, links the `hoi4-live` command into `~/.local/bin` when that folder
is on your `PATH`, and registers the servers with the MCP clients it finds. Restart your client afterwards.

**2. Check:**

```sh
hoi4-live doctor
```

It checks the install, the game and its version, memory access, the input and screen permissions, the game's display
settings, Steam and your mods, and prints the one step that fixes each missing item. It only reads; it never changes a
system setting. The first time, macOS memory access needs Developer mode and your user in the `_developer` group: the
doctor prints both commands.

**3. Play:** start the game from Steam (Options > Graphics: Windowed, 1920x1080, UI scaling 1.0), start a new game as
the country (Normal difficulty, historical AI) and leave it paused on the first day. Then:

```sh
hoi4-live play ITA "conquer Ethiopia before 1937"
```

The command attaches to your game, switches the plan's executor on, starts a supervisor in the background and prints
one line to give your MCP client: `Read <run folder>/BRIEF.txt and follow it word for word.` Plans ship for Italy,
Ethiopia, Germany and China (FAIR rules) and Poland (META rules). `hoi4-live report` shows where the run stands;
`hoi4-live stop` ends it. The full walk-through: [Play a campaign](docs/CAMPAIGN_GUIDE.md).

Windows and Linux, and the published 1.4.2: [Install](docs/INSTALL.md).

## MCP client configuration

The installer writes this for you. To add it by hand, the macOS entry for Claude Code (`~/.claude.json`) is:

```json
{
  "mcpServers": {
    "hoi4-live-play": {
      "type": "stdio",
      "command": "/Users/YOU/Library/Application Support/hoi4-live-tools/hoi4-live",
      "args": ["mcp"],
      "env": {}
    }
  }
}
```

or, from a terminal: `claude mcp add hoi4-live-play -- "$HOME/Library/Application Support/hoi4-live-tools/hoi4-live" mcp`.
Other clients take the same command and argument. `hoi4-live-play` serves the native runtime's tools for the campaign
started with `hoi4-live play`. The installer also registers `hoi4-live`, the Python server (`app/hoi4-live-tools`):
the main server on Windows; on macOS it is not live-tested. Details for every client: [Install](docs/INSTALL.md#mcp-clients).

## The tools

The native runtime serves 196 tools, listed with their arguments in the [tool reference](docs/TOOL_REFERENCE.md)
(generated from the runtime's own schema). Reads never pause the game or move the cursor; actions use ordinary player
input, verify the effect from memory and return a receipt.

| Family | Tools | Examples |
| --- | ---: | --- |
| Session, time and plans | 27 | `hoi4_overview`, `hoi4_time`, `hoi4_wait_for`, `hoi4_plan`, `hoi4_plan_run`, `hoi4_events`, `hoi4_alerts`, `hoi4_save`, learning a mod's panels (`hoi4_ui_inspect`, `hoi4_skill_save`) |
| Economy, construction and production | 36 | `hoi4_economy`, `hoi4_construction_add`, `hoi4_railway_build`, `hoi4_production_add`, `hoi4_trade_set`, `hoi4_mio_trait` |
| Research, focus and special projects | 26 | `hoi4_research_start`, `hoi4_focus_start`, `hoi4_doctrine_adopt`, `hoi4_special_project_assign` |
| Politics, diplomacy and intelligence | 27 | `hoi4_politics_choose`, `hoi4_decision_take`, `hoi4_diplomacy_act`, `hoi4_peace_submit`, `hoi4_operative_assign` |
| Army | 42 | `hoi4_army_create`, `hoi4_army_front`, `hoi4_army_offensive`, `hoi4_template_edit`, `hoi4_train`, `hoi4_encirclement_candidates` |
| Navy and air | 26 | `hoi4_fleet_mission`, `hoi4_naval_invasion`, `hoi4_convoys`, `hoi4_air_mission`, `hoi4_air_rebase` |
| Map, states, supply and war | 7 | `hoi4_states`, `hoi4_supply`, `hoi4_weather`, `hoi4_war_stats` |
| Designs and equipment | 5 | `hoi4_design_create`, `hoi4_designs`, `hoi4_stockpile` |

A campaign runs on a **plan** (a JSON file: phases, research and production orders, operations, checkpoints) and an
**executor** in the runtime that carries the routine part out every game day, so the agent decides only what no rule
covers. [Plans and the executor](docs/PLAYING.md) explains both.

## Testing a mod

The agentic modding workflow: load the mod, play it to a date, read the state, report.

Every session starts in **testing mode**, the default: every tool is open, console commands included, and no FAIR
or META rule is checked. The rules apply only once a campaign is started from a plan.

- **Windows** has the mod-testing toolkit in the Python server: launch with your playset (and `-debug`), new game or
  load, fire events and effects through the console, answer pop-ups, run time, read `error.log` and plain-text saves.
- **macOS** plays and reads a modded game through the native runtime, with or without a plan; the agent reads what
  the mod adds from its files and can learn a mod's own panels. The console, effect, event and log tools are written
  for the native runtime but not yet proven in the game.

[Testing a mod or scenario](docs/MOD_TESTING.md) has the recipes.

## The in-game command module (experimental, macOS)

The macOS download includes an optional module that is loaded into the game when you start it from a terminal. Instead
of moving the mouse, it posts the same commands a player's click posts, through the game's own checks, which is faster
and more precise. It is **experimental**, works in **single player only** (it refuses in multiplayer), never edits the
game's files or saves, and posts only commands a player could give. It is off unless you start the game with it.
[The in-game command module](docs/IN_GAME_MODULE.md) explains what it does and how to use it.

## Fair play and safety

- **Single player.** The tools are made for your own single-player games. Do not use them in multiplayer.
- **No cheats in a campaign.** Campaigns run without console commands, save editing, reload-to-undo or hidden enemy
  information. FAIR (the default) follows multiplayer-style house rules; META allows single-player tricks a human
  could use. The executor never uses console tools by itself; if the agent asks for one during a campaign, the run is
  marked and no longer counts as a clean FAIR or META run.
- **Your files.** The tools never change your game's files, settings or mods. A campaign writes its own run folder and
  the game's own saves.
- **Your system.** Nothing changes a system security setting or asks for a password; the doctor prints the commands
  for you to run.
- **Not affiliated.** This is an independent fan project. It is not affiliated with, endorsed by or supported by
  Paradox Interactive. "Hearts of Iron IV" and "Hearts of Iron" are trademarks of Paradox Interactive AB.

## Feedback and issues

Bugs, questions and ideas: [GitHub Issues](https://github.com/klimPaskov/HOI4-Live-Tools/issues) or the
[Discord](https://discord.gg/rAXesGcT2t). A useful report names your system, the game version, the output of
`hoi4-live doctor`, the tool call and its reply, and for a campaign the run folder's `report.md`. Before reporting,
[Troubleshooting](docs/TROUBLESHOOTING.md) covers the common problems.

## Roadmap

- Win a full 1936 campaign with Germany under FAIR rules, then Japan and a META run.
- Bring the remaining tool families through their live tests (events, training, special projects and others marked
  "not live-tested" in the reference) and the in-game module through a multiplayer-safety review.
- The native runtime on Windows, and campaigns and client registration on Linux.
- Prove the macOS testing tools in the game, then a screenshot tool, an interface review report and balance runs.
- Support for each new game patch soon after it ships.

## Documentation

[docs/README.md](docs/README.md) is the index: install per platform, the tool reference, plans and the executor, mod
testing, the in-game module, game versions, troubleshooting, and the [changelog](CHANGELOG.md).

## Contributing

Pull requests are welcome. Python 3.9+: `python -m pip install -e .` and `python -m unittest discover -s tests`.
Rust (the native runtime): `cargo test --manifest-path native/Cargo.toml --locked`. Read [AGENTS.md](AGENTS.md) for
the conventions; development notes are under [docs/dev/](docs/dev/README.md). Game files, saves, recordings,
credentials and personal paths never go into this repository.

## License

Apache-2.0 ([LICENSE](LICENSE)). Third-party components keep their own licences; see [NOTICE](NOTICE).

## A roleplay companion (in development)

A roleplay companion built on this MCP server is in development: an AI that plays its own country beside you, with
personas, voice, and goals you set in plain words ("no war with Britain", "navy first"). It uses the same engine and
tools as the campaigns described here. It is not released yet.
