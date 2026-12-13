/* HOI4 Live Tools in-process module: seat G value ranges (see gcmds.h). Seat G, c10, 13 Dec 2026. */
#include "gcmds.h"
#include <string.h>

typedef struct { const char *op; int vi; int64_t lo, hi; } gcmd_range;
static const gcmd_range RANGES[] = {
#define G_FAMILY(name)
#define G_SPEC(...)
#define G_RANGE(op, vi, lo, hi) {op, vi, lo, hi},
#include "gcmd_all.inc"
#undef G_FAMILY
#undef G_SPEC
#undef G_RANGE
    {NULL, 0, 0, 0}};

int gcmd_has_range(const char *op, int vi) {
    for (const gcmd_range *r = RANGES; op && r->op; r++)
        if (!strcmp(r->op, op) && r->vi == vi) return 1;
    return 0;
}

const char *gcmd_range_check(const char *op, int nv, const int64_t *val) {
    for (const gcmd_range *r = RANGES; op && r->op; r++) {
        if (strcmp(r->op, op)) continue;
        if (r->vi < 1 || r->vi > nv) return "vals: the wrong number of values for this op";
        if (val[r->vi - 1] < r->lo || val[r->vi - 1] > r->hi) return "vals: a value outside the range the game's own UI gives";
    }
    return NULL;
}
