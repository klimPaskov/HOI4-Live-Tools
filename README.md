# HOI4 Live Tools

An [MCP](https://modelcontextprotocol.io/) server that lets an AI agent test mods for, and play, *Hearts of Iron IV*
while the game runs.

## What it does

- **Tests your mod.** Your agent (Claude Code, Codex, Cursor or any MCP client) loads the mod, sets up a situation
  with the console, effects and events, plays it to a date, checks triggers, reads the screen and `error.log`, and
  reports what broke. Every session starts in this testing mode.
- **Plays the game.** The same tools read the game state without pausing it and act through ordinary player input,
  checking each result. A campaign runs from a written plan: an executor handles the routine every game day, and the
  agent decides the rest under FAIR (multiplayer house rules) or META rules.

## Platforms

| | macOS (Apple silicon) | Linux (x86_64) | Windows |
| --- | --- | --- | --- |
| Runtime | native: reads the game's memory, 200+ tools | native, for developers ([launcher](docs/OWNED_LINUX_LAUNCHER.md)) | Python server: reads the screen |
| Game version | 1.20.1.0 | 1.20.1.0 | any |
| Campaigns (`hoi4-live play`) | yes | no | no |

The native runtime reads only the game builds it has a table for and refuses any other build by name;
[Game versions](docs/GAME_VERSIONS.md) explains how to keep a supported build when Steam updates the game.

## Install

You need Python 3.9 or newer and an MCP client. macOS and Linux:

```sh
curl -fsSL https://github.com/klimPaskov/HOI4-Live-Tools/releases/download/v1.5.0-beta.2/install.sh | sh
```

Windows (PowerShell):

```powershell
irm https://github.com/klimPaskov/HOI4-Live-Tools/releases/download/v1.5.0-beta.2/install.ps1 | iex
```

The installer checks every file against the release checksums, installs for your user and registers the servers with
the MCP clients it finds. Restart your client, then run `hoi4-live doctor`: it checks the install, the game, memory
access and the input and screen permissions, and prints the one command that fixes each missing item. Manual installs
and every client: [Install](docs/INSTALL.md).

## First run

**Test a mod.** Start the game with your mods, then ask your agent, for example:

> Start a new game as GER on 1 January 1936, fire event `my_mod.1`, run 60 days taking the first option of every
> pop-up, then report every new line in `error.log` and the state of Germany.

On macOS a testing session attaches to the game you started:
[Testing a mod](docs/MOD_TESTING.md#macos-attach-to-a-running-game-without-a-plan) has the commands.

**Play a campaign (macOS).** Start a new game as the country (Windowed, 1920x1080, UI scale 1.0), leave it paused on
the first day, and run:

```sh
hoi4-live play ITA "conquer Ethiopia before 1937"
```

It prints one line to give your agent. `hoi4-live report` shows progress and `hoi4-live stop` ends the run. Plans ship
for Italy, Ethiopia, Germany, China and Poland: [Play a campaign](docs/CAMPAIGN_GUIDE.md).

## Documentation

- [Install](docs/INSTALL.md) and [Troubleshooting](docs/TROUBLESHOOTING.md)
- [Testing a mod](docs/MOD_TESTING.md) and [Playing a mod the tools have never seen](docs/LEARNING.md)
- [Play a campaign](docs/CAMPAIGN_GUIDE.md) and [Plans and the executor](docs/PLAYING.md)
- [Tool reference](docs/TOOL_REFERENCE.md) and the [Windows tools](docs/tools.md)
- [Every page](docs/README.md), the [changelog](CHANGELOG.md) and the [contributor guide](AGENTS.md)

## Fair play

The tools are for your own single-player games. Campaigns use no console, save editing, reload-to-undo or hidden
enemy information; a test tool used during a campaign marks the run. Nothing changes your game files, mods or system
settings. This is an independent fan project, not affiliated with or endorsed by Paradox Interactive; "Hearts of
Iron IV" is a trademark of Paradox Interactive AB.

## Community and licence

Bugs and ideas: [Issues](https://github.com/klimPaskov/HOI4-Live-Tools/issues) or
[Discord](https://discord.gg/rAXesGcT2t). Support the project on [Ko-fi](https://ko-fi.com/klimpaskov).

Free for noncommercial use under the [PolyForm Noncommercial License 1.0.0](LICENSE). Commercial use, including
monetised videos and streams made with the tool, needs the author's permission. The campaign analytics follow the
export format of [IC Graphs](https://github.com/zVSciy/Hoi4_IC_Graphs); third-party notices are in [NOTICE](NOTICE).
