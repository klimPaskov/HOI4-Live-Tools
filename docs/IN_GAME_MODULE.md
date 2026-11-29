# The in-game command module (experimental, macOS)

The macOS download includes `libhoi4live_inproc.dylib`, an optional module that runs inside the game. With it, a tool
does not move the mouse through the interface: it asks the game to build the same command that the player's click
would build, lets the game run its own "can this be done" check, and hands the command to the game exactly as the
interface does. The result is the same as a click, only faster and more precise (a production line, a battle plan
order or a research choice in milliseconds instead of seconds of clicking).

> **Experimental.** The module is new. It is off unless you start the game with it, and every tool still works
> without it. Use it in your own single-player games only.

## What it does and does not do

- It **posts only commands a player could give**, through the game's own command objects and checks. If the game
  says no, nothing is posted and the tool reports the refusal.
- It **never edits game state, the game's files or your saves**. It does not change any value in memory: the game
  executes the command itself.
- It **works in single player only.** Every command checks that the session is a single-player one and refuses
  otherwise.
- It **reads only your own country's information**, like the tools do.
- It is **not affiliated with or endorsed by Paradox Interactive**. Loading a module into the game is your choice;
  it is off by default.

Each kind of command (a "family") is enabled only by name. A family is used automatically only after it passed a live
test on the current game build:

- **Live-tested (24):** `set_game_speed`, `production`, `production2`, `air`, `airwing`, `orders`, `orders2`, `units`,
  `picks`, `decisions`, `diplomacy`, `holds`, `research`, `politics`, `construction`, `mio`, `navy`, `doctrine`,
  `move`, `decrypt`, `cfocus`, `exercise`, `promote`, `railway`.
- **Built, not live-tested (11):** `events`, `training`, `projects`, `navyhq`, `raids`, `diplomacy2`, `leader`,
  `faction`, `faction2`, `occupation`, `ability`. These are used only when you set `HOI4_BACKEND=inprocess`.

Game builds: macOS 1.19.4.1, 1.20.0.0 and 1.20.1.0. On another build the module finds no proof for the commands it
needs and stays off; the tools then use the mouse.

## How to use it

The module is loaded when the game starts, so the game must be started from a terminal instead of from Steam. These
steps are experimental: please report what happens.

1. Quit Steam and the game.
2. Start the game with the module. This uses the default install and Steam folders; change the paths if yours differ:

   ```sh
   RUN="$HOME/hoi4-module"; mkdir -p "$RUN"; chmod 700 "$RUN"
   MODULE="$HOME/Library/Application Support/hoi4-live-tools/native/libhoi4live_inproc.dylib"
   GAME="$HOME/Library/Application Support/Steam/steamapps/common/Hearts of Iron IV/hoi4.app/Contents/MacOS/hoi4"
   FAMILIES="set_game_speed,production,production2,air,airwing,orders,orders2,units,picks,decisions,diplomacy,holds,research,politics,construction,mio,navy,doctrine,move,decrypt,cfocus,exercise,promote,railway"
   DYLD_INSERT_LIBRARIES="$MODULE" HOI4_INPROC_LOG="$RUN/inproc.log" HOI4_INPROC_SOCK="$RUN/inproc.sock" \
     HOI4_INPROC_POST="$FAMILIES" "$GAME" &
   ```

   Starting the game this way skips the Paradox launcher: the game uses the DLC and mods that the launcher enabled
   last time.
3. Start or load your game as usual, then, in the same terminal:

   ```sh
   HOI4_INPROC_SOCK="$RUN/inproc.sock" hoi4-live play GER "your goal"
   ```

   The runtime connects to the module through that socket. A tool reply says which way it went (in process or by
   mouse).

To switch the module off while the game runs, create the file `"$RUN/inproc.log.off"`: the module goes quiet within
about two seconds and the tools fall back to the mouse. Starting the game from Steam again starts it without the
module.

## Settings

| Variable | Where | Meaning |
| --- | --- | --- |
| `DYLD_INSERT_LIBRARIES` | the game | loads the module; the module removes it again, so programs the game starts do not load it |
| `HOI4_INPROC_LOG` | the game | the module's log (at most 8 MB per game); without it the module stays inert |
| `HOI4_INPROC_SOCK` | the game and `hoi4-live play` | the private socket between the module and the runtime (owner-only; a fresh token per game is written beside it) |
| `HOI4_INPROC_POST` | the game | the families the module may post, comma-separated; posting is off without it |
| `HOI4_BACKEND` | `hoi4-live play` | `auto` (default): in process only for enabled, live-tested families; `inprocess`: every enabled family; `gui`: never |

## Safety details

- The module finds the game's command types by scanning the game's code in memory and calls a game function only at
  an address whose code pattern it proved, on an object whose type it checked first. Reads return an error instead of
  crashing the game.
- One request at a time, rate-limited, posted from the game's main thread when the game allows it.
- A refusal it cannot explain switches posting off for the rest of the game.
- Every object a request names must belong to you before a command is built.

How it works inside, and how it is tested: [inproc/README.md](../inproc/README.md).
