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
    /* the capacities (1.20: the division count per invasion and the number of invasion plans), the game's own getters:
     * country_of(tag *) -> CCountry; div_cap(country) = NNavy::BASE_NAVAL_INVASION_DIVISION_CAP + the
     * naval_invasion_division_cap modifier, as "may this division join this order" uses it; plan_cap(country) =
     * NNavy::NAVAL_INVASION_PLAN_CAP + naval_invasion_plan_cap; plan_full(country) = the country's kind-3 orders reach
     * plan_cap (the battle-plan bar's own test before drawing a new invasion). The order's group +group_off, the group's
     * tag +tag_off; the order's assigned divisions: count at +assigned_off. caps_ok = all found. */
    int caps_ok;
    uint64_t country_of, div_cap, plan_cap, plan_full; /* unslid */
    uint32_t group_off, tag_off, assigned_off;
    char evidence[200], cap_evidence[200];
} oready_facts;

int oready_scan(const scan_image *im, oready_facts *f);

/* The game's text without its markup: colour codes (the section sign and one letter, or "!") and icons (between
 * pound signs) removed, the rest kept, JSON-escaped into out. Returns the bytes written (out always terminated). */
size_t oready_plain_json(const char *in, size_t len, char *out, size_t n);
#endif
