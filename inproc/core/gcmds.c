/* HOI4 Live Tools in-process module: seat G value ranges (see gcmds.h). Seat G, c10, 13 Dec 2026. */
#include "gcmds.h"
#include <string.h>

typedef struct { const char *op; int vi; int64_t lo, hi; } gcmd_range;
static const gcmd_range RANGES[] = {
#define G_RANGE(op, vi, lo, hi) {op, vi, lo, hi},
#include "gcmd_all.inc"
#undef G_RANGE
    {NULL, 0, 0, 0}};

int gcmd_has_range(const char *op, int vi) {
    for (const gcmd_range *r = RANGES; op && r->op; r++)
        if (!strcmp(r->op, op) && r->vi == vi) return 1;
    return 0;
}

static const char *const STRS[] = {
#define G_STR(op) op,
#include "gcmd_all.inc"
#undef G_STR
    NULL};

int gcmd_is_str(const char *op) {
    for (const char *const *p = STRS; op && *p; p++) if (!strcmp(*p, op)) return 1;
    return 0;
}

const char *gcmd_range_check(const cmd_spec *s, int nv, const int64_t *val) {
    const char *op = s ? s->op : NULL;
    for (const gcmd_range *r = RANGES; op && r->op; r++) {
        if (strcmp(r->op, op)) continue;
        if (r->vi < 1 || r->vi > nv) return "vals: the wrong number of values for this op";
        if (val[r->vi - 1] < r->lo || val[r->vi - 1] > r->hi) return "vals: a value outside the range the game's own UI gives";
    }
    if (op && gcmd_is_str(op)) {
        int m = cmd2_fields_nvals(s), len = nv - m;
        if (len < 1 || len > 63) return "vals: the name as 1..63 byte values after the op's numbers";
        for (int k = m; k < nv; k++) if (val[k] < 32 || val[k] > 255 || val[k] == 127) return "vals: a name byte outside 32..255";
    }
    return NULL;
}

int gcmd_str_copy(const cmd_spec *s, int nv, const int64_t *val, char *dst, size_t n) {
    if (!s || !gcmd_is_str(s->op) || !n) return 0;
    int m = cmd2_fields_nvals(s), k = 0;
    for (; m + k < nv && (size_t)k + 1 < n; k++) dst[k] = (char)(unsigned char)val[m + k];
    dst[k] = 0;
    return 1;
}

/* the read-backs (G_READ rows); one table per process, filled by the stage-2 scan */
typedef struct { const char *op; uint32_t payload; } gcmd_read;
static const gcmd_read READS[] = {
#define G_READ(op, payload) {op, payload},
#include "gcmd_all.inc"
#undef G_READ
    {NULL, 0}};
static typed_facts g_reads;

void gcmd_scan(const scan_image *im, const stage2_table *t) {
    const char *ops[TYPED_RB_MAX] = {0}; uint64_t ex[TYPED_RB_MAX] = {0}; uint32_t pay[TYPED_RB_MAX] = {0};
    int n = 0;
    for (const gcmd_read *r = READS; r->op && n < TYPED_RB_MAX; r++, n++) {
        const cmd_type *ct = stage2_find(t, r->op);
        ops[n] = r->op; pay[n] = r->payload;
        if (ct && ct->ok) scan_q(im, ct->vtable + 0x58, &ex[n]); /* the execution slot */
    }
    scan_typed_facts(im, ops, ex, pay, n, &g_reads);
    /* an execution that also stores the value into each child (an army group's armies: plan.motorization) has the same
     * load and store twice in the 0x80 window, which typed_store_after_load refuses; the FIRST pair is the object's own
     * field: take it from the shortest window that holds exactly one pair */
    for (int i = 0; i < g_reads.n; i++) {
        typed_rb *r = &g_reads.rb[i];
        if (r->ok || !r->exec) continue;
        const uint8_t *code = scan_ptr(im, r->exec, 0x80);
        for (size_t len = 0x10; code && len <= 0x80 && !r->ok; len += 4)
            r->ok = typed_store_after_load(code, len, r->payload_off, &r->disp, &r->width) && r->disp >= 8 && r->disp < 0x4000;
    }
}

const typed_rb *gcmd_find(const char *op) { return typed_find(&g_reads, op); }
