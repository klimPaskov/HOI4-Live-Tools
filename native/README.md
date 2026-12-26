# The native runtime

`hoi4-live-native` is the Rust runtime behind the campaign tools. It reads the game's state directly from the game
process (no screenshots, no save parsing), acts through ordinary player input or the experimental in-game command
module, verifies every effect from memory, and serves the tools over MCP on standard input and output.

Use the [release installer](../docs/INSTALL.md). On macOS, `hoi4-live play` and the `hoi4-live-play` server
start the runtime. On Windows, the installed Python server starts a read-only observer. On Linux,
`hoi4-live start` runs the supervisor for the registered `hoi4-live` client.

## Commands

| Command | What it does |
| --- | --- |
| `hoi4-live-native --doctor` | checks memory access and prints the step that fixes anything missing (`--sign` signs a binary you built) |
| `hoi4-live-native --list-tools` | prints the tool catalogue as JSON, without a game |
| `hoi4-live-native --supported-builds` | prints the game builds this binary reads, as JSON |
| `hoi4-live-native --attach PID RUN_DIR` | attaches to a running game on macOS |
| `hoi4-live-native --windows-read PID CREATION_FILETIME EXE_PATH` | reads the exact Windows game identified by the desktop server |
| `hoi4-live-native --connect RUN_DIR` | connects to a [Linux supervisor](../docs/OWNED_LINUX_LAUNCHER.md) |

## Build

Rust stable, and on macOS Xcode's command-line tools (the window recorder is built from Objective-C):

```sh
cargo build --manifest-path native/Cargo.toml --release --locked
cargo test --manifest-path native/Cargo.toml --locked
```

The sources hold the values of the canonical macOS build (1.19.4.1). A runtime for another macOS game build is
generated from them and that build's migration map, then built and signed:

```sh
python3 scripts/macos_build_variant.py native/layouts/migrations/macos-DFA875A5-to-B8BF4554.json --src native --out OUT
python3 scripts/macos_build_variant.py native/layouts/migrations/macos-DFA875A5-to-B8BF4554.json --verify OUT
cargo build --manifest-path OUT/native/Cargo.toml --release --locked --bin hoi4-live-native
codesign --force --sign - --entitlements native/macos/debugger.entitlements OUT/native/target/release/hoi4-live-native
```

The release workflow uses the migration map for the current macOS archive. Linux and Windows use per-build tables in
`native/layouts/`. [Game versions](../docs/GAME_VERSIONS.md) explains both and how a new build is brought up.

## Licence

The PolyForm Noncommercial License 1.0.0, like the rest of the repository ([LICENSE](../LICENSE)). Third-party code
keeps its own licence notices; see the repository's [NOTICE](../NOTICE).
