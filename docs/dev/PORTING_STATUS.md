# Porting status: macOS, Linux and Windows

The native runtime (`native/`, Rust) is developed and played on macOS. This page says, per
platform, which of its tools exist, compile, have a memory layout for the current game version
and were last proven against the running game, and what is left to finish each port. It is kept
current by hand; the check in `tests/test_xlayout_coverage.py` keeps the Linux layout list honest.

The Windows 1.6.0 reader targets 1.20.3.0.bb4c (9926). The December 24 and 25 measurements below
cover the earlier ffbb executable. They cannot establish field support on a later build.
The source keys still refer to the canonical
macOS 1.19.4.1 build. The release workflow generates the macOS variant with
`scripts/macos_build_variant.py` and `native/layouts/migrations/macos-DFA875A5-to-A7252CC4.json`.
Linux and Windows each use a separate table for the exact executable. All three builds keep the same
source keys. [Game versions](../GAME_VERSIONS.md) explains how to migrate and verify a new build.

Run `hoi4-live-native --list-tools` on the target system for its public catalogue.
The [full reference](../TOOL_REFERENCE.md) includes the macOS command tools.

## Summary

| | macOS | Linux | Windows |
|---|---|---|---|
| Client entry | Native server with game commands | Native reader for a supervised game | Python desktop server with a native reader for the running game |
| Compiles in CI | yes | yes (x86_64 and aarch64) | yes (the code compiled there) |
| Memory layout | 1.19.4.1, native (the canonical values) | 1.20.3.0.ffbb, 98 of 99 image keys, 572 of 654 field keys the sources use | [Dedicated bb4c layout](../GAME_VERSIONS.md#windows) |
| Input | CGEvent | X11 XTEST | `SendInput` backend written and unit-tested; a file-driven probe (development builds only, `dev-table`) bound, activated, clicked, typed and scrolled in the live game, left drag partly, right drag not shown; not wired into the product tools |
| Last proven live | continuously | 24 December 2026 on 1.20.3.0: the core reads ([below](#live-check-on-24-december-2026-12030)); 5 November 2026 on 1.19.4.1: 104 tools verified, 11 refusal-only, 8 not reached | [25 December 2026 on 1.20.3.0](#windows), including a second reader, state ownership, script flags and variables |

## Flags and variables

`hoi4_flags` (`native/src/launch/script_flags.rs`, Linux and Windows, test mode only) reads the script flags and
variables of a country, a state or the whole game. Its places come from the constructors of the owning classes and from
the functions that write a save, in both executables of 1.20.3.0. They stand in the module as one table per system,
because macOS has no reviewed values yet. A new game version needs that table read again. On Linux all flags and variables
of the game, its countries and sixty states were compared with a text save of the same moment, twice (24 December 2026,
1 January and 9 February 1936): 49 and 64 flags, 3,898 and 3,926 variables, no difference. The reserve tags D01 to D03
refused in that run and were repaired after it. On Windows, the 25 December comparison covered
500 owners, 69 flags and 3,927 variables without a difference.

## Linux

The installed client connects to the game started by [`hoi4-live start`](../OWNED_LINUX_LAUNCHER.md).
The public reader filters the catalogue, dispatch and returned fields together in
`native/src/protocol/verified_reads.rs`. Earlier input tests below used a separate development binding.
The tools in `native/src/launch/macos/` also compile for Linux. Every memory address and
field offset a tool reads goes through `xlayout`: macOS values are the keys, and the Linux build
looks them up in `native/layouts/linux-<build id>.json`. A key missing from the table fails that
read with `layout_unmapped`; nothing is guessed.

What works:
- The 150 tools that existed on 5 November 2026 were run against the Linux game on that date
  ([record](LIVE_VERIFICATION_LINUX_1_19_4.md)).
- The executor (`hoi4_autopilot`) and the change watcher (`hoi4_observe`, `hoi4_wait_change`) run in
  the Linux supervisor once the management tools are bound, as they do beside the macOS server.
- The learning tools (`hoi4_ui_inspect`, `hoi4_ui_act`, skills and facts) scan the Linux window
  roots (+0x338 views, +0x330 pop-ups) measured on the Linux game.

What is missing:
- 39 tools were added after the Linux live check (battles, army orders such as gather, detach, attack and
  fallback, occupation and its laws, stockpile, war statistics, operations, railways, the learning
  tools, the executor and watcher). None has run on Linux.
- 1 image key and 82 field keys the tools use are not in the Linux 1.20.3.0 table. They are
  listed by source file in `scripts/data/xlayout-unmapped-1.20.3.0.json`; the tools that need them
  refuse on Linux until they are mapped.
- No screen recorder (the macOS recorder uses ScreenCaptureKit).

The Linux build is 1.20.3.0 (GNU build ID `937d4e0e60e4c9a60a87c01c5341313459286e38`, SHA-256
`8163d461f6fb414ac29bf9b6d1fc866188c34832e57382cb726abe100616d019`). `scripts/linux_build_migrate.py --table` moved
the 1.20.1.0 table by matched code: 216 of 218 image values, and 2,919 fields move exactly as the macOS build did
between the same versions. Where the code said nothing, a field was carried when the macOS build of the same class did
not move it (108) or when both neighbours moved alike (65). 107 fields were left out and refuse. Four classes
(`CAirWing`, `CShip`, `CSubUnitDefinition`, `CEquipmentVariant`) grew by 0x18 on Linux where macOS grew by 8.

### Live check on 24 December 2026 (1.20.3.0)

An owned game on Xvfb (GER 1936), started twice. Right against the screen or a save of the same moment: date, speed and
pause (60 reads in a row while the clock ran at speed 5), player, own factories, political power, stability, war support,
the running and the finished focus, the running research, an open news event with its key, title, text and option, and the
owned factories of every country (95 and 94 countries with factories, no difference). `hoi4_armies`, `hoi4_wars`,
`hoi4_commanders`, `hoi4_template_get`, `hoi4_states` and `hoi4_construction_queue` answered and were not compared value by
value. 28 fields the move had left out went into the table with this run (confidence `live`).
`hoi4_production_lines` refused, because the variant's key was read at the wrong place. That was read in the code of both
executables, confirmed on all 4,519 loaded variants and repaired after the run. `hoi4_focus_list` refuses, because the
window addresses it checks are still those of 1.20.1.0. The division experience, the balance of power and the convoy
detail stay unavailable. Openbox withdraws the window of this build, so the display runs without a window manager.

On 25 December we checked the retained 9 February save again. All 30 division IDs and provinces matched,
as did the four research slots, 55 researched technology IDs and their levels, and the completed Rhineland
focus. The 98 state owners included four countries with zero factories. National factory counts differed
from the totals in owned states in 37 rows. Germany had 37 civilian factories in the national count and
35 in its states. Use `hoi4_economy` for the former and `hoi4_factories` for the latter.

Its predecessor was 1.20.1.0 (GNU build ID `8e7ff8b3de4402d28ada7f7c976e7464e1fbe458`, SHA-256
`0ad0c8cad5c8f65d86750454afd79c3f26ba5ca9e0f205a3abfaa8dff96c57a9`). Its table joins two results.
One is generated by `scripts/game_migrate.py` against the macOS key build (report
`native/layouts/linux-8e7ff8b3....coverage.json`). The other moves the 1.20.0.0 table (build ID
`71806afa`) with `scripts/linux_build_migrate.py OLD NEW --table`: all 214 image values mapped, every one
at its 1.20.0.0 address (only `.rodata` grew, by 16 bytes), and 3,368 of 3,420 fields (report
`native/layouts/migrations/linux-71806afa-to-8e7ff8b3.json`). The two agree on all 212 image keys and on
3,245 of the 3,251 fields they share. Where they differ the table keeps the moved value: it is the
1.20.0.0 value, four of the six were confirmed on the running 1.20.0.0 game, and the generator reached the
others through other classes' functions. Entries only the move found are marked `migrated` in the
table's `confidence` section.

The 1.20.0.0 table came the same two ways from the 1.19.4.1 one (`linux_build_migrate.py --table`,
report `native/layouts/migrations/linux-2265e6e7-to-71806afa.json`, and `game_migrate.py`); the core
modules' own Linux values moved with the literal mode then and kept their addresses in 1.20.1.0.

Live check on 24 November 2026 (owned 1.20.0.0 game on Xvfb, GER 1936, management tools bound):
32 read tools were called. 46 fields the move had left out were confirmed: carried unchanged from
1.19.4.1, each made a tool that refused without it return the right GER values
(`scripts/data/xlayout-live-1.20.0.0.json` names the tool and the values). With them, 23 of the 32
tools read; `hoi4_stockpile`, `hoi4_commanders`, `hoi4_armies`, `hoi4_wars`, `hoi4_events`,
`hoi4_occupation`, `hoi4_war_stats`, `hoi4_convoys` and `hoi4_battles` refuse on keys that were
already unmapped on 1.19.4.1.

Steps to finish, in order:
1. Live reads for the remaining keys, added as live entries with their evidence.
2. Run the new tools against the Linux game (any x86_64 Linux with an X server; a virtual display
   such as Xvfb with software rendering works but is slow in war) and add what differs to
   the live entries with its evidence.
3. A recorder for X11 (for example ffmpeg `x11grab` on the owned display) if Linux campaigns are to
   be filmed.

Without the executable, `python3 scripts/gen_linux_layout.py extend native/layouts/linux-<id>.json`
fills the keys whose class has mapped neighbours with the same shift (the generator's bracketed
rule) and prints the rest by source file; `--write` stores the fills, `--unmapped FILE` the list.

## Windows

On 25 December 2026 a second reader attached twice to an existing 1.20.3.0 test game. Its answers
matched the launching reader across 15 tools on both passes, including refusals. The game kept
running after the first reader closed. A different creation time was refused. National factory counts
matched the game's log for 99 countries and later 98. All 98 owned-state totals matched the save.
The 30 division locations and 55 completed technology IDs matched the starting data. A flag set by
an event answer appeared immediately. The open event itself was missed by that build. A guessed list
location can look empty, so the reader now requires a verified location before reporting any result.
Commander reads failed on both dates and remain unavailable. This check used a development build.

- The Python server (`hoi4_live/`, 60 tools) reads the screen with Windows OCR, handles ordinary
  input and starts the installed reader for the selected game window. The reader's
  `--windows-read` mode verifies the user's identity, exact process start time, image file and
  supported 1.20.3.0 build. It requires positive evidence of a single-player game before and
  after each read. Closing the reader leaves the game running.
- The separate native launcher for a game it starts itself checks the parent as well. This launcher
  (`hoi4-live-native --windows-serve CONFIG`) that starts `hoi4.exe` without Steam variables in a
  private user folder, refuses while a game or the Steam client runs, and restores the launcher
  settings it redirected when the game exits (`--windows-restore RUN` repairs an interrupted run).
  Windows strings are MSVC `std::string`/`std::wstring`; `object_type` reads the MSVC complete
  object locator. The core game and army layouts for Windows 1.20.0.0 were read live from an owned
  game (globals, date, speed, pause, player tag, countries, difficulty, playthrough, the country's
  member objects, division strength and organisation, the tag database; checked through the tools on 24
  November 2026: `hoi4_overview` and `hoi4_army` on a paused game). The 1.20.3.0 layouts come from comparing the
  code of the Linux and the Windows executable (`scripts/pe_match.py`) and cover date, speed, pause, player,
  factories, production and construction lines, research, focuses, divisions, states and the widget tree with the top bar.
  A layout alone does not enable a read. The reader checks the full identity at snapshot boundaries,
  checks the held handles between them and refuses a torn snapshot. Its input backend (step 4)
  is bound to no tool yet; development builds expose it to a file-driven probe for live checks
  (`native/src/launch/windows_probe.rs`). A
  development build (`--features dev-table`) reads a table from `HOI4_LIVE_DEV_TABLE` and accepts
  the executable named by `HOI4_LIVE_DEV_WINDOWS_SHA256`; release builds read the one listed build.
  The management tools are compiled and unit-tested on Windows, but nothing binds them there yet.
  Their journals hold the exclusive lock on a sibling `<journal>.lock` file on Windows (a Windows
  lock on the journal itself would stop every other reader); the daily plan store still refuses on
  Windows (its owner-only atomic writes are not verified there).

Steps to finish, in order:
1. Done: the tool modules compile on Windows and Windows CI runs their unit tests.
2. The private-file checks (controller state, daily plan store) for Windows: owner-only ACLs
   instead of POSIX modes.
3. Run on 24 December 2026: a `Process` for an owned Windows game and a launcher that
   starts it without Steam variables in a private user folder, like the Linux launcher.
4. Written; probed live for bind, activate, click, key and scroll (left drag partly, right drag not shown), development builds only: `WinInput` (`native/src/platform/windows/input.rs`), the Windows
   `GameInput`. It binds a top-level window that belongs to the owned game PID, is visible, not
   minimised, at 100% scaling and has exactly the bound client size. Scaling: `GetDpiForWindow`
   must be 96, and for a DPI-unaware window (for which that call always says 96) the monitor's
   effective DPI must be 96 too, read as a per-monitor-aware thread. Each action runs the full
   ownership census once, then re-checks the window state, the client origin
   (`input_geometry_changed` if the window moved after the action was planned) and "is the
   foreground window" before every event with only the cheap handle check (the zero-timeout wait
   plus PID and creation time), so a path drag does not pay a census per move
   (`input_target_not_frontmost` otherwise; it never calls `SetForegroundWindow`; the separate `activate()` does, and only the development probe calls it). Before a press, `WindowFromPoint` at the target must be the owned window
   (`input_point_occluded`), and no key or button may be held (`input_busy`). Input is `SendInput`:
   absolute moves normalised over the virtual desktop to the pixel centre, buttons, wheel (one
   notch of 120 per 120 pixels), and keys as scan codes (`KEYEVENTF_SCANCODE`, US layout, `wVk`
   filled too) as the Python runtime drove the game. Modifiers are held 150 ms around a key or
   click and presses last 60 ms, as on Linux; Ctrl+click, path drags and Alt (`press_option`, no
   dead keys on Windows) are built, Command+click refuses, and shell chords (Alt+F4, Alt+Tab,
   Alt+Space, Alt+Escape, Alt+Return, Ctrl+Escape) are refused. A key or button stays held until
   an up is delivered, so a failed up is sent again by the cleanup. A zero scroll sends nothing.
   Capture is `PrintWindow(PW_CLIENTONLY | PW_RENDERFULLCONTENT)`, then `BitBlt` when
   `PrintWindow` fails or returns a black frame; a black frame from both is refused. The key table, coordinate maths and event sequences are unit-tested as data; nothing
   has sent input to the game, and no launcher binds it yet.
5. Partly done: the layout table for the Windows build comes from `scripts/pe_match.py` ([how it works and what it
   finds](../GAME_VERSIONS.md#windows)). About half of the fields are still missing: members that no paired function
   touches, and classes the matcher has no way to reach yet. More rows in `scripts/data/pe-links-<version>.json` reach
   more classes.
6. Live checks of every tool on a Windows game, recorded like the Linux record.

## Keys the desktop takes (all three systems)

A chord the desktop reserves never reaches the game, and the worst kind stops it without closing it.
macOS: Control with a function key is a symbolic hotkey (Control+F2 moves the keyboard focus to the menu bar; the
app's main thread then sits in menu tracking, the game clock stops and SIGTERM is ignored: build-up bu4e, 29 Nov 2026).
Linux/X11: Control+Alt+F1..F12 switch the virtual terminal, Alt+F2 opens the run dialog, Alt+F4 closes the window.
Windows: Alt+F4 closes the window, Shift+F10 opens the context menu, and a lone Alt or F10 puts a window with a system
menu into menu mode, which holds the main loop the same way. Every input backend refuses a function key with any
modifier, any Command chord and Control with an arrow or Space (`native/src/platform/key_hazards.rs`,
`hoi4_live/platform/key_hazards.py`); on macOS also every chord the user's own symbolic-hotkey settings reserve
(read only). Plain keys go out with every modifier cleared, and map modes go by a click on the slot button of
`interface/mapmodes_interface.gui` where it is readable. After our key, a clock that stands still while unpaused is
looked at: on macOS the main thread is sampled and, in menu tracking only, one Escape is sent and the issue reported;
Linux and Windows report the stall without input until they have their own look.

## Continuous integration

| Workflow | macOS | Linux | Windows |
|---|---|---|---|
| Native Rust | fmt, clippy `-D warnings`, `cargo test` | the same, plus aarch64 clippy, the Yama-gated reader test and an Xvfb input fixture | the same full set (nine tests ignored there with the reason: the daily plan store and three that read a locked journal), plus the owned reader fixture |
| Python | unit tests on 3.9 and 3.13, plan-key check, protocol smoke | the same | the same |

`tests/test_xlayout_coverage.py` (Python workflow, every platform) fails when the sources use a
layout key that is neither in the Linux table nor listed as unmapped, and when a listed key has
been mapped, so each new macOS tool shows its Linux cost in its own pull request.

Known flaky on Windows runners: the focus and research stage timing tests. If only those fail and
the change does not touch them, rerun the failed job once before investigating.

No GitHub-hosted runner can run the game; live checks need a machine with the game installed.
