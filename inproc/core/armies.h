/* HOI4 Live Tools in-process module: the player's OWN armies as one structure (bridge c9 slice 4).
 *
 * One read between two frames (the module runs it as a main-thread job): the player's division list, each division's
 * army, the armies' army groups, names, commanders and plan orders, each division's province, strength, organisation,
 * template and the plan order that holds it. Stable ids are the game's own reference handles (the ids every other
 * tool prints, "%08x:%08x"). A change tracker turns consecutive reads into a generation counter, so a caller asks
 * "what changed since generation N" and gets only those rows (and the ids that are gone).
 *
 * Where each fact comes from (field provenance, printed in every answer as "facts"):
 *   - scan: read from the game's code on the running image: the CArmy and COrdersGroup vtables (RTTI); strength and
 *     organisation (the two CArmy virtual getter triples "current / tail-call / max": a getter returning a field of the
 *     division, a slot that tail-calls it, and a max getter returning a field of the division's stats object clamped
 *     to at least 100); the stats object and the army pointer (the CArmy virtual that reads both before anything
 *     else); the order tree and province id (orders_facts, fronts_facts).
 *   - layout: the per-build field identity the external runtime's layout migration verified
 *     (native/layouts/macos-<uuid>.json): the country's division list, the division's handle, province and template,
 *     the group's handle, name, commander and army group, the commander's name, the template's name. Only for the
 *     builds listed in armies.c; any other build fails closed (no guessed offset).
 * Own data only: every division must carry the exact CArmy vtable and the player's tag, every group the exact
 * COrdersGroup vtable and the player's tag; anything else is skipped and counted, never printed. */
#ifndef HOI4_INPROC_ARMIES_H
#define HOI4_INPROC_ARMIES_H
#include "orders.h"
#include "scan.h"
#include <stddef.h>
#include <stdint.h>

typedef struct {
    int ok;
    /* scan */
    uint64_t vt_army, vt_group;               /* unslid */
    uint64_t vt_army_group;                   /* unslid; 0 when not found: army groups are their own class (10CArmyGroup) */
    uint32_t str_off, org_off, stats_off, str_max_off, org_max_off, str_slot, org_slot;
    uint32_t group_off, prov_id_off, group_tag_off;
    /* layout (per build) */
    uint32_t country_divs_off, div_handle_off, div_tag_off, div_loc_off, div_tmpl_off, tmpl_name_off;
    uint32_t grp_handle_off, grp_name_off, grp_leader_off, grp_parent_off, leader_name_off;
    char layout_build[48];
    char evidence[400];
} army_facts;

int scan_army_facts(const scan_image *im, const orders_facts *of, const fronts_facts *ff, army_facts *f);
const char *army_facts_json(const army_facts *f, char *buf, size_t n);

#define ARMIES_MAX_DIVS 1500
#define ARMIES_MAX_GROUPS 256
#define ARMIES_MAX_ORDERS 16

typedef struct {
    uint64_t addr, group, tmpl;
    uint32_t h0, h1;
    int32_t prov, order;
    int64_t str, str_max, org, org_max;
    char tname[64];
} army_div;

typedef struct {
    uint64_t addr, parent, leader;
    uint32_t h0, h1;
    int32_t orders[ARMIES_MAX_ORDERS]; int norders;
    char name[64], leader_name[64];
} army_group;

typedef struct {
    army_div d[ARMIES_MAX_DIVS]; int nd;
    army_group g[ARMIES_MAX_GROUPS]; int ng;
    int skipped_foreign, skipped_type, truncated;
} army_read;

/* The slid vtables of one process (or of a synthetic image in the test). */
typedef struct { uint64_t army, group, order, army_group; } army_vts; /* army_group 0: army groups are not read */

/* Read the player's own armies from `country` (the player's CCountry). Returns the number of divisions, -1 when the
 * division list itself is unreadable. Pure: only the read callback. */
int armies_read(const army_facts *f, const orders_facts *of, orders_rd rd, army_vts vt, uint64_t country, int32_t tag,
                army_read *out);

/* The change tracker. One per module (rows of one player); reset when the player changes. */
#define ARMIES_TRACK_SLOTS (ARMIES_MAX_DIVS + ARMIES_MAX_GROUPS)
#define ARMIES_TRACK_GONE 512
typedef struct {
    uint64_t epoch;      /* the tracker's identity (set at reset): a "since" from another epoch gets a full answer */
    uint32_t gen;        /* bumped once per read that changed anything */
    int32_t tag;
    int n;
    struct { uint64_t key, hash; uint32_t gen; uint8_t kind, seen; } s[ARMIES_TRACK_SLOTS];
    int ngone;
    struct { uint64_t key; uint32_t gen; uint8_t kind; } gone[ARMIES_TRACK_GONE];
    uint32_t gone_floor; /* the oldest generation whose removals are still all kept */
} armies_track;

void armies_track_reset(armies_track *t, uint64_t epoch, int32_t tag);
/* Fold one read into the tracker; returns the generation after it. */
uint32_t armies_track_update(armies_track *t, const army_read *r);

/* The answer as JSON members (no braces). since < 0 or an unknown epoch or a generation the tracker cannot answer:
 * every row ("full":true). Otherwise only rows changed after `since` and the ids gone since then. Returns the bytes
 * written, -1 when the buffer was too small (nothing usable written). */
int armies_json(const army_facts *f, const armies_track *t, const army_read *r, uint64_t since_epoch, int64_t since,
                char *out, size_t n);
/* The module's own read-back of an army-structure command (pure: the caller reads the fields).
 *   op 0 a new army group: every army's parent is ONE group none of them had before;
 *   op 1 into an army group: every army's parent is `target` and differs from before;
 *   op 2 out of an army group: every army's parent differs from before.
 * Returns 1 when the effect is seen, 0 when not (yet). `common` gets the shared parent (op 0/1). */
enum { UNITS_RB_GROUP_NEW, UNITS_RB_TO_GROUP, UNITS_RB_FROM_GROUP };
int units_parents_moved(int op, int n, const uint64_t *before, const uint64_t *after, uint64_t target, uint64_t *common);
#endif
