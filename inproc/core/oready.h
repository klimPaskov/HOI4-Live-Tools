/* HOI4 Live Tools in-process module: why the game will not run an order yet, in the game's own words.
 *
 * The game's order readiness check `ready(order, std::string *why)` (the battle-plan tooltip calls it with a string,
 * the plan executor without): for a naval invasion (kind 3) it runs the invasion's gates (reserved convoys VAL/NEED,
 * preparation VAL/NEED days, naval dominance per sea region on the path SUP/NEEDED, intel on the path, a blocked
 * strait, divisions not at the start); for a paradrop (kind 4) the paradrop's (air superiority in the regions on the
 * path, preparation, transport wings required); any other order is ready when its sub-orders are. With a string it
 * appends the localised reasons. The module calls it on the main thread on the player's own order and answers the
 * reasons as text: a pure read (the check computes, it changes nothing).
 *
 * Found by one shape (the kind switch: 4 -> the paradrop check, 3 -> the invasion check, then the sub-order loop)
 * that must match once in __text. No address is a literal here. */
#ifndef HOI4LIVE_OREADY_H
#define HOI4LIVE_OREADY_H
#include <stdint.h>
#include <stddef.h>
#include "scan.h"

typedef struct {
    int ok;
    uint64_t ready, invasion, paradrop;   /* unslid */
    uint32_t kind_off;
    char evidence[200];
} oready_facts;

int oready_scan(const scan_image *im, oready_facts *f);

/* The game's text without its markup: colour codes (the section sign and one letter, or "!") and icons (between
 * pound signs) removed, the rest kept, JSON-escaped into out. Returns the bytes written (out always terminated). */
size_t oready_plain_json(const char *in, size_t len, char *out, size_t n);
#endif
