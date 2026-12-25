# Troubleshooting

Start with `hoi4-live doctor`: it checks the install, the game, memory access, permissions, the display settings,
Steam and your mods, and prints the one step that fixes each missing item. The sections below cover what it cannot
fix for you.

## Install

**The installer installed another version than you wanted.** The `releases/latest/...` address always means the
latest stable release. For a specific version or a pre-release, use the versioned address (see
[Install](INSTALL.md)), or `hoi4-live update --version X.Y.Z`.

**`hoi4-live: command not found`.** The installer links the command into `~/.local/bin` only when that folder is on
your `PATH`. Use the full path it printed (macOS: `~/Library/Application Support/hoi4-live-tools/hoi4-live`), or add
`~/.local/bin` to your `PATH`.

**macOS asks to install the command-line developer tools when Python starts.** That is Apple's `/usr/bin/python3`
placeholder. Install Python from python.org, or accept the tools (`xcode-select --install`), and run the installer
again.

**The native runtime could not be installed (exit code 5).** The Python parts are installed; the message names the
cause (a download that failed its checksum, a signature that could not be verified). Run the install again; if it
repeats, open an issue with the message.

## The MCP client

**The client shows no HOI4 tools.** Restart the client after installing. `hoi4-live status` lists the registrations;
`hoi4-live register --clients claude` (or `codex`, `cursor`, `opencode`) writes them again. An existing entry that
belongs to another program is left alone and reported as a conflict.

**Every `hoi4-live-play` tool answers "No campaign is running".** The tools act on the campaign that `hoi4-live play`
started. Run it in a terminal first; it prints what to give the agent.

**Codex stops long calls.** Keep `tool_timeout_sec = 1800` in the server's block of `~/.codex/config.toml` (the
installer writes it): a wait for a game date can take minutes.

## Native reads

**`unsupported_build`** means the reader could not match the game to a supported executable.
This release targets HOI4 1.20.3.0 on all three platforms. Each platform has its own build check.
See [Game versions](GAME_VERSIONS.md) before changing the game or the installation.

**`no_session`** can appear before a single-player game has loaded. Once you reach the map,
repeat the read. On Windows, run one game and the client under the same ordinary account. On
Linux, close Steam and use [`hoi4-live start`](OWNED_LINUX_LAUNCHER.md) on the local X display.
The Linux reader connects only to the game started by that supervisor.

**`single_player_required`** means the Windows reader could not confirm single player.
Let the game finish loading and try again. Test mode keeps this check in place.

**`capability_unavailable`** means this reader cannot verify the requested observation.
See [Status](STATUS.md#platforms) for the fields available on your platform.

## macOS

**Memory access is not ready.** Turn on Developer mode and add your user to the `_developer` group, then log out and
back in:

```sh
sudo DevToolsSecurity -enable
sudo dseditgroup -o edit -a "$USER" -t user _developer
```

A runtime you built yourself must also be signed with the debugger entitlement: `hoi4-live-native --doctor --sign`.

**Input or screenshots are refused.** Give the app that starts the tools (your terminal or MCP client) Accessibility
and Screen Recording in System Settings > Privacy & Security, then restart that app.

**Clicks land in the wrong place.** The input profile is a windowed 1920x1080 game at UI scaling 1.0, on a display
that can show the whole window. Check the game's Options > Graphics and your display settings; the doctor reads both.

**`hoi4-live play` does not find the game.** Start the game first (or add `--launch` to ask Steam), or give it more
time with `--wait MINUTES`. If the game is installed outside a Steam library, record its folder once with
`hoi4-live game-dir "<folder>"`.

**The game paused by itself.** After 15 minutes without a call from the agent (a usage limit, a closed client) the
supervisor pauses the game; the agent's next call lifts the pause. `idle_pause_minutes` in the run folder's
`settings.json` changes the time (`0` switches it off); a running campaign picks the change up.

**The run ended.** `report.md` in the run folder says why (the goal reached, the date given with `--until`, a stop,
45 minutes without the agent, the game closed, memory running high) and which save to continue from with
`hoi4-live play --continue`.

## The in-game command module

**Tools still use the mouse.** The module loads only when the game is started from a terminal with it (see
[The in-game command module](IN_GAME_MODULE.md)), and `hoi4-live play` must be started with the same
`HOI4_INPROC_SOCK`. Look at the module's log (`HOI4_INPROC_LOG`): it says whether the game build is covered and which
families it enabled. A family that is not live-tested is used only with `HOI4_BACKEND=inprocess`.

**The game started from the terminal shows no DLC or mods.** Starting the game directly skips the Paradox launcher; it
uses what the launcher enabled last time. Start the game once from the launcher with the playset you want, quit, and
start it from the terminal again.

## Windows

**The console, events or `hoi4_prepare` are refused.** The server starts in play mode (no test tools, no hidden save
reads) or campaign mode. For mod testing set `HOI4_TEST_MODE=1` or `HOI4_LIVE_MODE=test` (or `"mode": "test"` in
`config.json`) before the client starts the server; a tool call cannot switch it on.

**The game loads 0 DLC in a scratch user folder.** Call `hoi4_prepare` (or launch with `prepare_dlc: true`) so the two
DLC files from your normal user folder are copied in.

**The launch is refused with `user_dir_mismatch`.** The server reads another user folder (`user_dir` or
`HOI4_LIVE_USER_DIR`) than the game uses (`gameDataPath` in the game's `launcher-settings.json`; the Windows game ignored
a `-userdir=` launch argument when it was tried). Make the two the same, or pass `allow_user_dir_mismatch: true` if the
difference is intended.

**Text is not read.** The screen reader uses the Windows OCR component for English: install the English language with
its OCR feature, or use an English display language.

## Still stuck

Open an [issue](https://github.com/hoopsmc/HOI4-Live-Tools/issues) with your system, the game version, the output
of `hoi4-live doctor`, the tool call and its reply, and for a campaign the run folder's `report.md`.
