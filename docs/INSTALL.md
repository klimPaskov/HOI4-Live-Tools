# Install

## What changes in 1.6.0

| Release | State | What it gives you |
| --- | --- | --- |
| **1.6.0** | **this version** | The Windows server uses the native reader automatically on 1.20.3.0.bb4c (9926). Check the release assets for other platforms. |
| **1.5.2** (25 December 2026) | the previous release | The Python server plots industry over a test run with `hoi4_economy_graph`. It also fixes Windows display detection, log reading and updates. The native runtime is unchanged. |
| **1.5.1** (23 December 2026) | an older release | the code of 1.5.0 unchanged: only names, links and documentation lines differ |
| **1.5.0** (20 December 2026) | an older release | play mode by default, and test mode with its test tools; the Python server for Windows, which reads HOI4 **1.20.3.0** from the screen; the native runtime for HOI4 **1.20.3.0** on macOS (Apple silicon, build A7252CC4) and HOI4 **1.20.1.0** on Linux x86_64; the in-game command module (macOS) |
| **1.4.2** (14 November 2026) | an older release | Windows: the Python server (mod testing, screen-based play). macOS and Linux: a native runtime that reads only HOI4 **1.19.4.1**, so it refuses HOI4 1.20 |

**Check your platform before upgrading.** Windows is first. On macOS and Linux, keep your existing version
until the [1.6.0 release](https://github.com/hoopsmc/HOI4-Live-Tools/releases/tag/v1.6.0) includes the matching native
archive. The installer downloads both packages, checks their contents and starts the reader before replacing
either package. If a download is missing or damaged, your existing installation stays in place.
See [Game versions](GAME_VERSIONS.md) for the exact builds.
The commands below install 1.6.0 even while GitHub lists 1.5.2 as Latest. Instructions for 1.4.2 are at the
[end of this page](#the-older-release-142).

## Install the latest release

HOI4 Live Tools installs per user, without administrator rights, into one folder. The same installer runs on every
system; what it installs depends on the system (see [Status](STATUS.md)).

| | Install folder | What is installed |
| --- | --- | --- |
| macOS | `~/Library/Application Support/hoi4-live-tools` | native runtime (Apple silicon) with the in-game command module, the Python server, the `hoi4-live` command |
| Windows | `%LOCALAPPDATA%\hoi4-live-tools` | the Python server, the native reader on x86_64, the `hoi4-live` command |
| Linux | `~/.local/share/hoi4-live-tools` | native runtime (x86_64), the `hoi4-live` command |

Every system needs **Python 3.9 or newer** and an internet connection for the first install (the release from GitHub,
and on Windows and macOS the Python server's packages from PyPI: numpy, Pillow, OpenCV, and PyObjC on macOS).

The server starts in **play mode**, which refuses the console, effects, events and the other test tools. To test a mod,
[switch test mode on](MOD_TESTING.md#switch-test-mode-on) before the client starts the server; then
[Testing a mod or scenario](MOD_TESTING.md) is the place to start. Campaigns are in
[Play a campaign](CAMPAIGN_GUIDE.md).

### macOS

Use these steps when the release includes `macos-arm64`.

**You need:** a Mac with Apple silicon (M1 or later), Hearts of Iron IV **1.20.3.0** from Steam, Python 3.9+
(python.org, or Apple's command-line tools: `xcode-select --install`), about 16 GB of memory, and a display that can
show a 1920x1080 window (an external monitor, or a "More Space" display setting on a large laptop screen).

**Install:**

```sh
curl -fsSL https://github.com/hoopsmc/HOI4-Live-Tools/releases/download/v1.6.0/install.sh | sh
```

Then, once:

1. **Memory access.** The native runtime reads the game's memory with the debugger right that macOS gives to signed
   developer tools. Turn on Developer mode and add your user to the `_developer` group, then log out and back in:

   ```sh
   sudo DevToolsSecurity -enable
   sudo dseditgroup -o edit -a "$USER" -t user _developer
   ```

   The release's runtime is already signed with the debugger entitlement; the installer verifies it.
2. **Input and screen.** The app that starts the tools (your terminal or MCP client) needs **Accessibility** and
   **Screen Recording** in System Settings > Privacy & Security. The doctor names the app.
3. **The game's display.** In the game's Options > Graphics: Windowed, 1920x1080, UI scaling 1.0.
4. Run `hoi4-live doctor` and fix what it lists.

If you downloaded an archive with a browser instead of the installer, remove the quarantine flag from the runtime:
`xattr -d com.apple.quarantine hoi4-live-native`.

### Windows

**You need:** Windows 10 or 11, Hearts of Iron IV from Steam (borderless, or a window smaller than the screen, UI scale 1), Python 3.9+, and
the Windows OCR component for English (installed with an English display language). FFmpeg is optional.

**Install** (PowerShell):

```powershell
irm https://github.com/hoopsmc/HOI4-Live-Tools/releases/download/v1.6.0/install.ps1 | iex
```

The Python server starts in play mode. For mod testing, the main use on Windows, write this into
`%LOCALAPPDATA%\hoi4-live-tools\config.json` (create the file when it is missing; an update keeps it) and restart your
client:

```json
{"mode": "test"}
```

The other two ways, with the entries for Claude Code and Codex, are under
[Switch test mode on](MOD_TESTING.md#switch-test-mode-on). `HOI4_LIVE_MODE=campaign` starts a campaign session.

Then run `hoi4-live doctor`. On x86_64 the Python server automatically opens its matching native reader for the
running single-player game. Start the game and your client as the same ordinary Windows user. No administrator
rights are needed. Ask for `hoi4_time` with `{"action":"status"}` and check `source`. A native query that cannot
verify the game returns a reason. The ordinary state and clock tools can still use their other sources.
See [Windows usage and configuration](LEGACY_WINDOWS_USAGE.md).

### Linux

Use these steps when the release includes `linux-x86_64`. The native runtime starts the game as your user and registers the
`hoi4-live` server with your coding client.

**Install:**

```sh
curl -fsSL https://github.com/hoopsmc/HOI4-Live-Tools/releases/download/v1.6.0/install.sh | sh
```

Close Steam, run `hoi4-live start` from your local X desktop and leave the terminal open. Load a single-player game
and ask your client to run `hoi4_overview`. For mod tests use `hoi4-live start --test`.
See [Linux launcher and playsets](OWNED_LINUX_LAUNCHER.md).

### Manual install from the release files

Open [release 1.6.0](https://github.com/hoopsmc/HOI4-Live-Tools/releases/tag/v1.6.0) and use `1.6.0` for `<version>`.

- `hoi4-live-tools-<version>.zip` (every system), unpack it and run `python3 install.py` (Windows: `python
  install.py`) in that folder. It also downloads the native archive for your system when available.
- `hoi4-live-native-<version>-macos-arm64.tar.gz`, `...-windows-x86_64.tar.gz` and `...-linux-x86_64.tar.gz` contain the native runtime (the
  macOS archive also holds `libhoi4live_inproc.dylib`, the in-game command module, and its `MODULE.md`).
- `SHA256SUMS.txt`: check a download with `shasum -a 256 -c SHA256SUMS.txt --ignore-missing` (Linux: `sha256sum -c`),
  and its build provenance with `gh attestation verify <file> --repo hoopsmc/HOI4-Live-Tools`. For a file of 1.5.1 use
  `--repo hoops-mccann-dev/HOI4-Live-Tools`: it was built under this earlier name of the account.

### MCP clients

The installer registers the servers with the clients whose configuration it finds: Claude Code (`~/.claude.json`),
Codex (`~/.codex/config.toml`), Cursor (`~/.cursor/mcp.json`) and OpenCode (`~/.config/opencode/opencode.json`). Each
file is backed up once (`<file>.hoi4live.bak`) and changed atomically. Choose clients with `--register
claude,codex` (or `none`), and run `hoi4-live register` again later. Restart the client after a registration.

| Server | System | Command | Serves |
| --- | --- | --- | --- |
| `hoi4-live-play` | macOS | `<install folder>/hoi4-live mcp` | the native runtime's tools for the campaign started with `hoi4-live play` |
| `hoi4-live` | Windows, macOS | `<install folder>/app/hoi4-live-tools` (Windows: `app\hoi4-live-tools.cmd`) | the Python server |
| `hoi4-live` | Linux | `<install folder>/native/hoi4-live-native --connect <install folder>/run/current` | the game started with `hoi4-live start` |

By hand, for Claude Code:

```sh
claude mcp add --scope user hoi4-live-play -- "$HOME/Library/Application Support/hoi4-live-tools/hoi4-live" mcp
```

For Codex, in `~/.codex/config.toml` (a long tool timeout matters: a wait for a game date can take minutes):

```toml
[mcp_servers.hoi4-live-play]
command = '/Users/YOU/Library/Application Support/hoi4-live-tools/hoi4-live'
args = ['mcp']
startup_timeout_sec = 30
tool_timeout_sec = 1800
```

Cursor (`~/.cursor/mcp.json`) takes `{"mcpServers": {"hoi4-live-play": {"command": "...", "args": ["mcp"]}}}`;
OpenCode takes `{"mcp": {"hoi4-live-play": {"type": "local", "command": ["...", "mcp"], "enabled": true}}}`.

### Update and uninstall

**From 1.5.2 on Windows or Linux**, use the install command above once your platform is listed. The old updater
can miss the Windows reader or replace the Linux app before it discovers a missing runtime. If you already
tried it, use the same install command to repair the installation and restart the client.

**Upgrading from 1.5.1 with test mode enabled in a client?** Run the install command above again.
The 1.5.2 installer keeps the client's environment settings. The older `hoi4-live update` command
runs the 1.5.1 installer once and can clear those settings. Test mode in `config.json` is unaffected.

- `hoi4-live update` follows GitHub's Latest release and keeps your version if it is newer. Pass
  `--version X.Y.Z` to select a specific release.
- `hoi4-live uninstall` removes the program, the native runtime, the command and the client registrations it wrote;
  `--purge` also removes `config.json` and `artifacts/`.
- `hoi4-live status` prints the installed version, paths and registrations.

The installer never touches the game, its settings, your playset or your saves, and never changes a system security
setting. If your shell does not find `hoi4-live`, use the full path the installer printed (`<install
folder>/hoi4-live`), or add `~/.local/bin` to your `PATH`.

## The older release 1.4.2

Download from the [1.4.2 release](https://github.com/hoopsmc/HOI4-Live-Tools/releases/tag/v1.4.2). 1.4.2 has no one-line installer; its installer is
`install.py` inside the ZIP. Its own instructions: the [1.4.2 README](https://github.com/hoopsmc/HOI4-Live-Tools/blob/v1.4.2/README.md).

- **Windows** (10 or 11, HOI4 from Steam windowed or borderless at UI scale 1, Python 3.9+, the English Windows OCR
  component): download [`hoi4-live-tools-1.4.2.zip`](https://github.com/hoopsmc/HOI4-Live-Tools/releases/download/v1.4.2/hoi4-live-tools-1.4.2.zip), unpack
  it, run `python install.py` in that folder, restart your coding client, then run
  `%LOCALAPPDATA%\hoi4-live-tools\app\hoi4-live-tools.cmd selftest`. In 1.4.2 the server starts in campaign mode;
  for mod testing (console, events, effects) set `HOI4_LIVE_MODE=test` before starting it. Usage:
  [Windows setup and usage (1.4.2)](https://github.com/hoopsmc/HOI4-Live-Tools/blob/v1.4.2/docs/LEGACY_WINDOWS_USAGE.md).
- **macOS**: the same ZIP and `python3 install.py` install the Python server, which is not live-tested on macOS. The
  native runtime, [`hoi4-live-native-1.4.2-macos-arm64.tar.gz`](https://github.com/hoopsmc/HOI4-Live-Tools/releases/download/v1.4.2/hoi4-live-native-1.4.2-macos-arm64.tar.gz),
  reads only HOI4 1.19.4.1 (checksum f584, under Rosetta) and refuses 1.20.1. Setup:
  [native setup (1.4.2)](https://github.com/hoopsmc/HOI4-Live-Tools/blob/v1.4.2/native/README.md).
- **Linux**: the 1.4.2 `install.py` refuses Linux. The native runtime,
  [`hoi4-live-native-1.4.2-linux-x86_64.tar.gz`](https://github.com/hoopsmc/HOI4-Live-Tools/releases/download/v1.4.2/hoi4-live-native-1.4.2-linux-x86_64.tar.gz),
  reads only HOI4 1.19.4.1 and refuses 1.20.1. Its launcher:
  [the owned Linux launcher (1.4.2)](https://github.com/hoopsmc/HOI4-Live-Tools/blob/v1.4.2/docs/OWNED_LINUX_LAUNCHER.md).

Check a download against [`SHA256SUMS.txt`](https://github.com/hoopsmc/HOI4-Live-Tools/releases/download/v1.4.2/SHA256SUMS.txt):
`shasum -a 256 -c SHA256SUMS.txt --ignore-missing` (Linux: `sha256sum -c`).

## From a checkout (contributors)

```sh
git clone https://github.com/hoopsmc/HOI4-Live-Tools.git
cd HOI4-Live-Tools
python3 install.py                     # installs this checkout, same layout as a release
```

A checkout install on macOS and Linux downloads the native runtime of the checkout's version from its release; for a
version that has no published release it ends with exit code 5 (the Python parts installed): pass `--native <archive>`
with a native archive you built, or `--native skip`.

Building the native runtime needs Rust (stable) and, on macOS, Xcode's command-line tools; the macOS runtime for a
given game build is generated from the sources as described in [Game versions](GAME_VERSIONS.md).
