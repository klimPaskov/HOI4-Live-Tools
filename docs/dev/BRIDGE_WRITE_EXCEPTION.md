# The single store into game memory

The in-process module acts only through the game's own command and validation path: it builds commands with the
game's constructors, asks the game's own checks and posts them. It writes only into objects it built itself. There is
one exception, decided on 10 Dec 2026 (review 1210, S2-5):

- **What:** after the module posts an event answer (`CSelectEventOptionCommand`, built from the open window's own
  fields), it clears the window's gate byte (`events.win_open_off` on `CEventWindow`).
- **Why it is the game's own store:** both places where the game answers a window make the same store right after
  their Post: the option click (1.20.1 `ev.click`, 0x101a91d60) and the timeout answer in the window's update
  (`ev.update`, 0x101a94bb0). The window's next update then closes it. The answer's result is still read back from
  the game's pending event record, never assumed.
- **Why the click is not called instead:** the click takes (window, args) and reads args+8 as the clicked option
  button, a GUI object (its option index at +0x1c0, its text at +0x158 through 0x101a95120). The module has no proven
  way to find that button, and a wrong object would be dereferenced by the game. Calling it becomes possible once the
  window's option buttons are read and proven live; then this exception goes.
- **Bounds:** only that byte. The window must still be the exact `CEventWindow` (its vtable), and the byte must still
  read 1. Unresolved facts mean no store.
- **Guard:** `inproc/tools/no_game_writes.py` (run by `inproc/test_offline.sh`) fails on any other store through a
  game pointer, and on a missing or second exception.
