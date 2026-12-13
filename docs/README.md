# Documentation

These pages describe HOI4 Live Tools as it is on the default branch and in the pre-release 1.5.0-beta.2; the latest
stable release is 1.4.2 ([Install](INSTALL.md) covers both). Start with the [project README](../README.md); to test a mod,
start with [Testing a mod or scenario](MOD_TESTING.md).

## Using it

| Page | For |
| --- | --- |
| [Install](INSTALL.md) | installing on macOS, Windows and Linux; MCP client configuration; update and uninstall |
| [Status](STATUS.md) | what works on which platform and what has been tested live |
| [Play a campaign](CAMPAIGN_GUIDE.md) | the step-by-step guide for players: `hoi4-live play` from the first command to the report |
| [Plans and the executor](PLAYING.md) | how the agent plays: the plan, the executor, the player, the strategist |
| [Testing a mod or scenario](MOD_TESTING.md) | the agentic modding workflow: load, play to a date, read the state, report |
| [Playing a mod the tools have never seen](LEARNING.md) | reading what a mod adds, learning its panels, saving skills |
| [The in-game command module](IN_GAME_MODULE.md) | the experimental macOS module: what it does, how to use it |
| [Tool reference](TOOL_REFERENCE.md) | every native tool with its arguments (generated from the runtime's schema) |
| [Windows: the Python server](LEGACY_WINDOWS_USAGE.md) and [its tool reference](tools.md) | mod testing and screen-based play on Windows |
| [Game versions](GAME_VERSIONS.md) | which game builds are read, what happens when Steam updates the game |
| [Troubleshooting](TROUBLESHOOTING.md) | common problems and their fixes |
| [Changelog](../CHANGELOG.md) | what changed in each version |

## How it fits together

| Page | For |
| --- | --- |
| [How `hoi4-live play` works](PLAY_FLOW.md) | the command, the supervisor and the `hoi4-live-play` proxy |
| [Integration](integration.md) | the installer contract used by HOI4 Agentic Setup and Agentic HOI4 Modding |
| [The owned Linux launcher](OWNED_LINUX_LAUNCHER.md) | the Linux native runtime (for developers) |
| [Campaign playbook](../skills/hoi4-campaign-playbook/SKILL.md) and [strategist](../skills/hoi4-strategist/SKILL.md) | the strategy and the plan-writing skill the agent uses |

## Development

[docs/dev/](dev/README.md) holds the development records: design notes, live validation queues, verification logs,
porting notes, release steps and older handoffs. Contributors may need them; players do not.
