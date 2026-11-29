# Install

HOI4 Live Tools installs per user, without administrator rights, into one folder. The same installer runs on every
system; what it installs depends on the system (see [Status](STATUS.md)).

| | Install folder | What is installed |
| --- | --- | --- |
| macOS | `~/Library/Application Support/hoi4-live-tools` | native runtime (Apple silicon) with the in-game command module, the Python server, the `hoi4-live` command |
| Windows | `%LOCALAPPDATA%\hoi4-live-tools` | the Python server, the `hoi4-live` command |
| Linux | `~/.local/share/hoi4-live-tools` | native runtime (x86_64), the `hoi4-live` command |

Every system needs **Python 3.9 or newer** and an internet connection for the first install (the release from GitHub,
and on Windows and macOS the Python server's packages from PyPI: numpy, Pillow, OpenCV, and PyObjC on macOS).

## The pre-release

This version is a pre-release. GitHub never treats a pre-release as the "latest" release, so the commands below name
the version. Without the version they install the last stable release (1.4.2), which reads only HOI4 1.19.4.1.

## macOS

**You need:** a Mac with Apple silicon (M1 or later), Hearts of Iron IV **1.20.1.0** from Steam, Python 3.9+
(python.org, or Apple's command-line tools: `xcode-select --install`), about 16 GB of memory, and a display that can
show a 1920x1080 window (an external monitor, or a "More Space" display setting on a large laptop screen).

```sh
curl -fsSL https://github.com/klimPaskov/HOI4-Live-Tools/releases/download/v1.5.0-beta.1/install.sh | sh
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

## Windows

**You need:** Windows 10 or 11, Hearts of Iron IV from Steam (windowed or borderless, UI scale 1), Python 3.9+, and
the Windows OCR component for English (installed with an English display language). FFmpeg is optional.

In PowerShell:

```powershell
irm https://github.com/klimPaskov/HOI4-Live-Tools/releases/download/v1.5.0-beta.1/install.ps1 | iex
```

Then run `hoi4-live doctor`. Windows uses the Python server; its usage, configuration and the overhaul-mod profiles
are in [Windows: the Python server](LEGACY_WINDOWS_USAGE.md).

## Linux

**For developers.** The native runtime ships for x86_64 with a table for HOI4 1.20.1.0. It reads only a game started
by its own launcher under its own X display, and no MCP client is registered for it yet.

```sh
curl -fsSL https://github.com/klimPaskov/HOI4-Live-Tools/releases/download/v1.5.0-beta.1/install.sh | sh
```

The launcher and its requirements: [The owned Linux launcher](OWNED_LINUX_LAUNCHER.md).

## Manual install from the release files

Download from the [release page](https://github.com/klimPaskov/HOI4-Live-Tools/releases):

- `hoi4-live-tools-1.5.0-beta.1.zip` (every system), unpack it and run `python3 install.py` (Windows: `python
  install.py`) in that folder. On macOS and Linux it also downloads the native archive of the same release.
- `hoi4-live-native-1.5.0-beta.1-macos-arm64.tar.gz` and `...-linux-x86_64.tar.gz`: the native runtime alone (the
  macOS archive also holds `libhoi4live_inproc.dylib`, the in-game command module, and its `MODULE.md`).
- `SHA256SUMS.txt`: check a download with `shasum -a 256 -c SHA256SUMS.txt --ignore-missing` (Linux: `sha256sum -c`),
  and its build provenance with `gh attestation verify <file> --repo klimPaskov/HOI4-Live-Tools`.

## MCP clients

The installer registers the servers with the clients whose configuration it finds: Claude Code (`~/.claude.json`),
Codex (`~/.codex/config.toml`), Cursor (`~/.cursor/mcp.json`) and OpenCode (`~/.config/opencode/opencode.json`). Each
file is backed up once (`<file>.hoi4live.bak`) and changed atomically. Choose clients with `--register
claude,codex` (or `none`), and run `hoi4-live register` again later. Restart the client after a registration.

| Server | System | Command | Serves |
| --- | --- | --- | --- |
| `hoi4-live-play` | macOS | `<install folder>/hoi4-live mcp` | the native runtime's tools for the campaign started with `hoi4-live play` |
| `hoi4-live` | Windows, macOS | `<install folder>/app/hoi4-live-tools` (Windows: `app\hoi4-live-tools.cmd`) | the Python server |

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

## Update and uninstall

- `hoi4-live update` installs the newest release. On a pre-release it keeps your version when the latest stable
  release is older; pass `--version X.Y.Z` (for example `--version 1.5.0-beta.2`) to move to another release.
- `hoi4-live uninstall` removes the program, the native runtime, the command and the client registrations it wrote;
  `--purge` also removes `config.json` and `artifacts/`.
- `hoi4-live status` prints the installed version, paths and registrations.

The installer never touches the game, its settings, your playset or your saves, and never changes a system security
setting. If your shell does not find `hoi4-live`, use the full path the installer printed (`<install
folder>/hoi4-live`), or add `~/.local/bin` to your `PATH`.

## From a checkout (contributors)

```sh
git clone https://github.com/klimPaskov/HOI4-Live-Tools.git
cd HOI4-Live-Tools
python3 install.py                     # installs this checkout, same layout as a release
```

Building the native runtime needs Rust (stable) and, on macOS, Xcode's command-line tools; the macOS runtime for a
given game build is generated from the sources as described in [Game versions](GAME_VERSIONS.md).
