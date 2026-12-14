# The in-process module

An optional macOS module that lets the MCP tools post the game's own UI commands instead of moving the
mouse. It is a dynamic library loaded into the HOI4 process at launch. It finds the game's command types
by scanning the game image in memory, and for each request it builds one command with the game's own
factory or UI constructor, runs the game's own "can do" check, and hands the command to the game's
`Post`, exactly as a click in the UI would. The module never writes game state: the game executes the
command and stamps its sender. The MCP tool keeps its name, schema and Verified read-back from memory.
Only the route changes, and the mouse path stays the fallback inside the same call.

A post is answered at once. The module looks for the command's effect for at most 300 ms (60 ms in a batch, or
when the request carries `"rb":"once"`, which the MCP sends whenever a later picture gives the verdict). An effect
not seen by then is still "posted" with `ok` true and a reason that says the caller's read-back judges it. Only the
game's own refusal or an unexplained step is not ok. The module's one channel serves one request at a time, so a
read-back that waits holds every other read, the picture's included. A later look at a posted order (the picture's
orders section) never queues for the session's connection: it takes a one-off connection. An army's army group is
the parent field that AssignToArmyGroup's own execution compares (`group_parent_ptr_off`), not the orders-group
constructor's parent argument.

The player's decisions are one read (`{"op":"decisions"}`, core/decisions.c): the decision database by its own symbol,
the array its FindInArray reads, the availability function the select-decision command's "can do" calls first (it
opens the "is_available" scope), the country's decision status by that check's getter, and the status lists by the
status writer; list entries are told apart by their exact class (CDecisionInstance running, CDecisionCooldown with its
days). Each available decision gets the command's own "can do" on a factory-built command that is never posted.
The rows are exactly the player's panel: the read walks the country's own allowed list (status +0x10 on 1.20.2: the
decisions whose `allowed` passed for it, the list the command's authorisation slot and the panel walk), never the
database, and keeps a decision when its category's and its own `visible` pass in the country's scope (the "should_show"
test through its tag wrapper) or it is in effect, running or cooling down. The function the command's "can do" calls
first ("is_available") is the decision's `available` trigger, NOT `allowed`: walking the database with it listed every
country's decisions. More rows than the cap is an explicit error, never a cut list, and decisions.take refuses a decision
outside the allowed list or not visible (the command's own "can do" checks neither). Builds without the authorisation
check (before 1.20.2) refuse the read; the panel route serves them. Note
that a one-off connection still waits for the module: the module accepts one client at a time and yields only between
requests, so a look queued behind a long post waits for that post.

## Status

- **macOS only.** Builds covered by the field table in `core/caps.c`: 1.19.4.1 (f584), 1.20.0.0 (0c4f)
  and 1.20.1.0 (724a). On another build the scan refuses the capabilities it cannot prove, and the
  families that need them stay off.
- **Windows and Linux:** there is no module. The server builds and runs on both. Its in-process
  transport (a Unix socket, `native/src/launch/macos/inproc.rs`) never connects on Windows, and finds no
  module on Linux, so every tool takes its mouse path. A call that only exists in process reports
  "in-process module not available on this OS yet".
- **Single player only.** Every post checks that the session's server is the single-player one and
  refuses otherwise. Multiplayer stays closed until a two-client test (sessions S1-MP and S2-MP in
  `docs/dev/LIVE_VALIDATION_QUEUE.md`) has passed.
- **Shipped, off by default.** The macOS release archive carries the built module (`libhoi4live_inproc.dylib`)
  and this file (`MODULE.md`); the installer puts both in `native/`. Nothing loads it unless you start the game with
  it: [docs/IN_GAME_MODULE.md](../docs/IN_GAME_MODULE.md) is the user guide. Experimental.
- **Not affiliated.** An independent fan project, not affiliated with or endorsed by Paradox Interactive. Loading a
  module into the game is your choice.

## How it loads, and what stays off

1. Build it with Apple clang: `inproc/build.sh` writes `build/libhoi4live_inproc.dylib` (x86_64: the
   macOS game runs under Rosetta on Apple silicon), plus the offline scanner and test hosts. Build
   products are not committed.
2. The launcher starts the game with `DYLD_INSERT_LIBRARIES` set to that library. The game's files are
   never changed. In its constructor the module stays inert unless the host is the HOI4 executable and
   `HOI4_INPROC_LOG` names a log. It also removes `DYLD_INSERT_LIBRARIES` from the environment, so
   programs the game starts do not load it.
3. Reads (stage 0) start after a delay. The channel (stage 1+) is served only when the launcher passes
   `HOI4_INPROC_SOCK`, a socket path in the run folder. The socket is owner-only, every peer is checked
   to be the same user, and a fresh token per game process is written beside it (`<sock>.token`).
4. Posting is off unless the launcher also names the families in `HOI4_INPROC_POST` (comma-separated,
   from the allow-list in `core/ipc.c`). A refusal the module cannot explain switches posting off for the
   rest of the process. Kill switch: a file named `<log>.off` makes the module inert within about 2 s.

On the MCP side, `HOI4_INPROC_SOCK` points the server at the channel (without it the backend is off),
and `HOI4_BACKEND` picks the route per call:

| `HOI4_BACKEND` | route |
|---|---|
| unset or `auto` (the default) | in process only for a family that is opted in **and** marked live-passed in the module (`IPC_LIVE_PASSED` in `core/ipc.c`); everything else by mouse |
| `inprocess` | in process for every opted-in family the module resolved, proven live or not (live validation only) |
| `gui` | never in process |

So with nothing set, or on Windows and Linux, every tool runs exactly as it did without the module.

## Families (HOI4 1.20.1.0)

Live-passed, so used under `auto` once opted in (24): `set_game_speed`, `production`, `air`, `airwing`,
`production2`, `orders`, `orders2`, `units`, `picks`, `decisions`, `diplomacy`, `holds`, `research`, `politics`,
`construction`, `mio`, `navy`, `doctrine`, `move`, `decrypt`, `cfocus`, `exercise`, `promote`, `railway`.

Not live-passed, so used only under `inprocess` (11): `events`, `training`, `projects`, `navyhq`, `raids`,
`diplomacy2`, `leader`, `faction`, `faction2`, `occupation`, `ability`. `IPC_LIVE_PASSED` in `core/ipc.c` is the
source of truth; each family's live session, steps and pass rule are in `docs/dev/LIVE_VALIDATION_QUEUE.md`.

## Limits

- One request at a time, rate-limited. Each request is one command per listed object, posted from the
  main thread, and only when the game's thread rule allows game-state access.
- Every object a request names must resolve through the command's own typed resolver and belong to the
  player before a command is made.
- Reads of game memory return an error instead of faulting. Game functions are called only at
  addresses whose code pattern the scan proved, on objects whose dynamic type was checked first.
- The log is bounded at 8 MiB per game process.

## Tests

- `inproc/test_offline.sh EXE_1_19_4_1 EXE_1_19_3 [EXE_1_20_0_0]` runs the scanner over the game's
  executable files (kept outside the repository) and checks it against hand-found values and the
  external runtime's tables. It also loads the module into a stand-in host that is not the game, and
  runs the channel and policy tests (`tools/ipc_test.py`, `tools/ipc_selftest.c`).
- `cargo test --lib inproc` covers the MCP side: the route switch, payloads and read-backs.
