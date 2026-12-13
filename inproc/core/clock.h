/* HOI4 Live Tools in-process module: the game's own clock controls, found in its code (read-only scan).
 *
 * - The pause toggle: the in-game idler's virtual that the pause key and the top bar's pause button call. In single
 *   player it flips the idler's pause byte and refreshes the top bar; in multiplayer it posts the pause command. Found
 *   as the one idler vtable slot whose body loads a byte, stores it back flipped and sets the byte after it from the
 *   caller's reason (the "paused by an automatic pause" mark). The scan yields the slot and the pause byte's offset,
 *   so the module's pause read comes from the code, not from a table.
 * - The update-in-progress byte: the game-state byte the hour clock checks before it posts an hour (set while a long
 *   update pumps frames from inside itself, "frame smoothing"). Found next to the clock's accumulator reset (1.0f into
 *   the float just before the scanned speed field). A main-thread job that runs while it is set would read a
 *   half-updated hour, so every job waits for the next pump.
 * Nothing here calls the game or writes memory. */
#ifndef HOI4_INPROC_CLOCK_H
#define HOI4_INPROC_CLOCK_H
#include "scan.h"

/* toggle: value = the vtable slot offset, extra = the pause byte's offset in the idler.
 * update: value = the byte's offset in the game state, extra = the clock function (unslid). */
int scan_pause_toggle(const scan_image *im, uint64_t idler_vtable, scan_cap *toggle);
int scan_update_flag(const scan_image *im, uint32_t speed_field, scan_cap *update);

/* The pause toggle's own gate and the game's start step (found from the toggle, never from a table):
 * - gate: the toggle first calls a predicate on one of the idler's members (mov rdi, [rdi + H]; call G) and returns
 *   without flipping when it answers true. G's first test is the game state's "session started" byte (cmp byte
 *   [gs + S], 0): a session whose start step did not run keeps the pause key dead. value = S, extra = H; `gate_fn`
 *   gets G (unslid) and `gs_global` the global G reads the game state from.
 * - start step: the execute slot (+0x58) of the game's own start-game command (RTTI 17CStartGameCommand), the step a
 *   normal load ends with; it reads only globals. value = the function (unslid). */
extern uint32_t g_gate_members[4]; extern int g_gate_nmembers;
int scan_pause_gate(const scan_image *im, uint64_t toggle_fn, scan_cap *gate, uint64_t *gate_fn, uint64_t *gs_global);
int scan_start_step(const scan_image *im, uint64_t gs_global, scan_cap *step);
/* Pure matchers: the toggle's first member predicate call (returns the byte offset of the call instruction, H in
 * *holder; 0 when absent) and the predicate's started byte read through a RIP global (S; *glob_at = the offset of
 * the lea, *glob_rel its displacement). */
size_t clock_match_gate_call(const uint8_t *code, size_t n, uint32_t *holder);
/* The predicate's member objects it asks (mov rdi/rax, [r14 + disp32] after it saved its argument in r14): up to `max`
 * distinct offsets, in order. A refusal names each one's class, so the window that holds the key is named. */
int clock_match_gate_members(const uint8_t *code, size_t n, uint32_t *out, int max);
uint32_t clock_match_started(const uint8_t *code, size_t n, size_t *glob_at, int32_t *glob_rel);

/* Pure matchers over a code window (tested on synthetic code). Return the pause byte offset / the update byte offset,
 * or 0 when the shape is absent or ambiguous. */
uint32_t clock_match_toggle(const uint8_t *code, size_t n);
uint32_t clock_match_update(const uint8_t *code, size_t n, uint32_t speed_field);
#endif
