/* HOI4 Live Tools in-process module: loading a save inside the running session, for TEST BEDS ONLY.
 *
 * The game's own in-session load: the in-game load window's confirm handler calls
 *     ok = load(controller, desc, &tag)
 * where controller = idler->vfunc(slot)() (the save-game controller the UI uses), desc is a save description the game
 * builds with its own constructor (folder string at +0, file name string at +name_off), and tag is the country the
 * player takes. The game's own console command `savecheck` makes the same call with a fresh description holding only the
 * file name and the current player's country (gamestate +tag_off when positive, else +tag_alt_off). The game state is
 * loaded into the same gamestate object: the roots stay, everything inside them is rebuilt.
 *
 * The scanner takes every fact from two places in the image, which must agree: `savecheck` (the controller slot, the
 * tag offsets, the load function, the description's constructor, destructor and name offset, around its inline
 * "Test_01." literal) and the load window's confirm (the same slot and load function). No address is a literal here.
 *
 * Never reachable from a campaign or a stream: the module answers the op only when the launcher passed the test-bed
 * lock (the same HOI4_INPROC_ACCEL=1 as the accelerated test clock), and the op is not on the posting allow-list. */
#ifndef HOI4LIVE_TESTLOAD_H
#define HOI4LIVE_TESTLOAD_H
#include <stdint.h>
#include <stddef.h>
#include "scan.h"

typedef struct {
    int ok;
    uint64_t load, desc_ctor, desc_dtor;          /* unslid */
    uint32_t ctrl_slot, tag_off, tag_alt_off, name_off;
    uint32_t desc_size;                           /* the description's stack slot in `savecheck` (an upper bound) */
    char evidence[240];
} testload_facts;

int testload_scan(const scan_image *im, testload_facts *f);

/* The file name the module accepts: 1..22 bytes (the game's string keeps it inline, nothing is allocated for it), of
 * A-Z a-z 0-9 _ - . only, not starting with a dot, ending in ".hoi4". NULL when good, else the reason. */
#define TESTLOAD_NAME_MAX 22
const char *testload_name_check(const char *name);

/* The game's save folder: <-userdir=DIR>/save games when the game's own arguments carry -userdir=, else
 * <home>/Documents/Paradox Interactive/Hearts of Iron IV/save games. 0 when it does not fit. */
int testload_save_dir(int argc, char *const *argv, const char *home, char *out, size_t n);

/* The first bytes of a save the game itself wrote: "HOI4txt", "HOI4bin" or a zip ("PK\3\4", a compressed save). */
int testload_magic_ok(const uint8_t *b, size_t n);
#endif
