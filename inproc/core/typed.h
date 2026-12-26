/* HOI4 Live Tools in-process module: read-backs of the `typed` family (seat T, 10 Dec).
 *
 * Each typed op's read-back is the field its own command's execution stores the payload into, found in that execution
 * (never a literal): the execution loads the command's payload (mov / movzx from [cmd + payload_off]) and the next
 * store of that register into the resolved object (mov [obj + DISP], reg) gives the object's field and its width. The
 * read op checks every object as the post does (the game's typed resolver gives it back, the game's owner getter names
 * the player) and reads that field: the game's own value, after the command ran. */
#ifndef HOI4LIVE_TYPED_H
#define HOI4LIVE_TYPED_H
#include <stddef.h>
#include <stdint.h>
#include "scan.h"

#define TYPED_RB_MAX 8
typedef struct {
    const char *op;
    uint32_t payload_off; /* the command's field the execution stores */
    int ok;
    uint32_t disp;        /* the object's field */
    int width;            /* 1 or 4 */
    uint64_t exec;        /* unslid, the evidence */
} typed_rb;

/* ground crews (CMoreGroundCrewsCommand's "can do"): the strategic region by id from the game state's region array,
 * the country by tag, and the game's own "has this country More Ground Crews in this region" (a pure lookup) */
typedef struct {
    int ok;
    uint64_t gs_glob, country_of, has_crews; /* unslid */
    uint64_t country_index, countries; /* inlined country lookup */
    uint32_t states_off, states_cnt_off; /* the game state's strategic regions (array, count) */
} crews_facts;

typedef struct {
    int n;
    typed_rb rb[TYPED_RB_MAX];
    crews_facts crews;
} typed_facts;

/* the payload store in [fn, fn+len): 1 when exactly one load of [reg + payload_off] is followed (within 16 bytes) by a
 * store of the same register to [other + disp] */
int typed_store_after_load(const uint8_t *code, size_t len, uint32_t payload_off, uint32_t *disp, int *width);

/* execs[i]: op i's execution (unslid, 0 = the command did not resolve) */
void scan_typed_facts(const scan_image *im, const char *const *ops, const uint64_t *execs, const uint32_t *payloads, int n,
                      typed_facts *out);
/* from the ground-crew command's "can do" (unslid; 0 = not resolved) */
void scan_crews_facts(const scan_image *im, uint64_t valid, crews_facts *out);
const typed_rb *typed_find(const typed_facts *f, const char *op);
#endif
