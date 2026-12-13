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

/* Pure matchers over a code window (tested on synthetic code). Return the pause byte offset / the update byte offset,
 * or 0 when the shape is absent or ambiguous. */
uint32_t clock_match_toggle(const uint8_t *code, size_t n);
uint32_t clock_match_update(const uint8_t *code, size_t n, uint32_t speed_field);
#endif
