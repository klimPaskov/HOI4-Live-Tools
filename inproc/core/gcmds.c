/* HOI4 Live Tools in-process module: command rows: value ranges, read-backs and constructors (see gcmds.h). */
#include "gcmds.h"
#include <stdio.h>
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
    if (op && gcmd_is_vlist(op)) { /* command-row constructors: the list after the row's own numbers */
        int m = cmd2_fields_nvals(s), max = gcmd_is_vlist(op);
        if (nv - m > max) return "vals: too many values for this op";
        if ((s->ctor == GCTOR_TEMPLATE_CREATE || s->ctor == GCTOR_TEMPLATE_UPDATE) && gcmd_tmpl_edits(val + m, nv - m) < 0)
            return "vals: cell edits as quads (grid 1 combat or 2 support, row 0..31, column 0..31, sub-unit id 0..65535, 0 = empty), each cell once";
        if (s->ctor == GCTOR_TEMPLATE_UPDATE && gcmd_tmpl_edits(val + m, nv - m) < 1) return "vals: an edit changes at least one cell";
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

/* ---- command-row constructors (gcmds.h GCTOR_*) */
typedef struct { const char *op; int max; } gcmd_vlist;
static const gcmd_vlist VLISTS[] = {
#define G_VLIST(op, max) {op, max},
#include "gcmd_all.inc"
#undef G_VLIST
    {NULL, 0}};

int gcmd_is_ctor(int ctor) { return ctor >= GCTOR_BASE && ctor <= GCTOR_LAST; }

int gcmd_is_vlist(const char *op) {
    for (const gcmd_vlist *v = VLISTS; op && v->op; v++) if (!strcmp(v->op, op)) return v->max;
    return 0;
}

/* the designer's grid is at most 5 columns of 5 (combat) and 1 of 5 (support) on vanilla; a mod may widen it, the module
 * reads the copy's own row and column counts before writing a cell */
int gcmd_tmpl_edits(const int64_t *val, int nv) {
    int n = 0;
    for (int k = 0; k < nv; k += 4) {
        if (val[k] == 0) { for (int z = k; z < nv; z++) if (val[z]) return -1; break; } /* the list ends at grid 0 */
        if (k + 3 >= nv) return -1;
        if (val[k] < 1 || val[k] > 2 || val[k + 1] < 0 || val[k + 1] > 31 || val[k + 2] < 0 || val[k + 2] > 31 ||
            val[k + 3] < 0 || val[k + 3] > 0xffff)
            return -1;
        for (int e = 0; e < k; e += 4) /* each cell edited once */
            if (val[e] == val[k] && val[e + 1] == val[k + 1] && val[e + 2] == val[k + 2]) return -1;
        n++;
    }
    return n;
}

static gcmd_tmpl_facts g_tmpl;
static const scan_image *g_tmpl_im;
const gcmd_tmpl_facts *gcmd_tmpl(void) { return &g_tmpl; }

static uint32_t g_rd32(const uint8_t *p) { uint32_t v; memcpy(&v, p, 4); return v; }
static uint64_t g_rd64(const uint8_t *p) { uint64_t v; memcpy(&v, p, 8); return v; }
/* the call or jump target of the rel32 at address a (the displacement's own address) */
static uint64_t g_rel(uint64_t a, uint32_t disp) { return a + 4 + (uint64_t)(int64_t)(int32_t)disp; }
/* first match of pat in [a, a+len): its offset, caps; -1 when none */
static long g_find(const scan_image *im, uint64_t a, size_t len, const char *pat, uint32_t *caps, int maxcaps) {
    const uint8_t *b = scan_ptr(im, a, len);
    if (!b) return -1;
    for (size_t i = 0; i < len; i++) if (cmd_pmatch(b + i, len - i, pat, caps, maxcaps)) return (long)i;
    return -1;
}
/* a symbol's value (an exported or weak global), from the image's own symbol table */
static uint64_t g_symbol(const scan_image *im, const char *name) {
    const uint8_t *syms = NULL, *strs = NULL;
    size_t sl = strlen(name) + 1, ns = (size_t)im->nsyms * 16;
    for (int pass = 0; pass < 2; pass++) {
        uint64_t off = pass ? im->stroff : im->symoff; size_t len = pass ? im->strsize : ns; const uint8_t *p = NULL;
        if (im->file) p = off + len <= im->file_size ? im->file + off : NULL;
        else for (int i = 0; i < im->nsegs && !p; i++) {
            const scan_seg *s = &im->segs[i];
            if (off >= s->fileoff && off + len <= s->fileoff + s->filesize) p = scan_ptr(im, s->vmaddr + (off - s->fileoff), len);
        }
        if (pass) strs = p; else syms = p;
    }
    if (!syms || !strs) return 0;
    for (uint32_t k = 0; k < im->nsyms; k++) {
        const uint8_t *e = syms + 16 * (size_t)k;
        uint32_t strx = g_rd32(e); uint8_t type = e[4];
        if ((type & 0xe0) || (type & 0x0e) != 0x0e || strx + sl > im->strsize) continue;
        if (!memcmp(strs + strx, name, sl)) return g_rd64(e + 8);
    }
    return 0;
}
uint64_t gcmds_symbol(const scan_image *im, const char *name) { return g_symbol(im, name); }

static int bb4c(const scan_image *im) { return !strcmp(im->uuid, "159A46AC-9085-3693-BBFF-51198B03538C"); }

/* bb4c: the embedded CDivisionTemplateData ends at +0x248, confirmed independently
 * by both constructors and the serializers (keys 0x87, 0x3142, 0x289a and 0x2853). */
const cmd_spec *gcmd_variant(const scan_image *im, const cmd_spec *s) {
    static const cmd_spec create = {"template_build", "template.create", "CCreateDivisionTemplateCommand", 0x268,
        BUILD_CTOR, GCTOR_TEMPLATE_CREATE, 0, 0x248, "27CReferencedDivisionTemplate", 2,
        {{"base", 0x24c, FK_REF, 0, 0x87, 0}, {"cost", 0x258, FK_I64, 0, 0x2853, 0}},
        OBJ2_NONE, 0, AUTH_TAG_PTR, "27CReferencedDivisionTemplate"};
    static const cmd_spec update = {"template_build", "template.edit", "CUpdateDivisionTemplateCommand", 0x260,
        BUILD_CTOR, GCTOR_TEMPLATE_UPDATE, 0, 0x250, "27CReferencedDivisionTemplate", 3,
        {{"template", 0x248, FK_REF, 0, 0x3142, 0}, {"tag", 0x250, FK_TAG, 0, 0x289a, 0}, {"cost", 0x258, FK_I64, 0, 0x2853, 0}},
        OBJ2_NONE, 0, AUTH_TAG_PTR, "27CReferencedDivisionTemplate"};
    if (!bb4c(im)) return s;
    return s->ctor == GCTOR_TEMPLATE_CREATE ? &create : s->ctor == GCTOR_TEMPLATE_UPDATE ? &update : s;
}

/* Pinned call sites are checked in the image, including their argument setup.
 * Read every destination from the call, never from another build. */
static uint64_t g_call(const scan_image *im, uint64_t pc) {
    const uint8_t *p = scan_ptr(im, pc, 5);
    if (!p || *p != 0xe8) return 0;
    uint64_t a = g_rel(pc + 1, g_rd32(p + 1));
    return a >= im->text_addr && a < im->text_addr + im->text_size ? a : 0;
}
static int g_at(const scan_image *im, uint64_t pc, const char *pat) {
    const uint8_t *p = scan_ptr(im, pc, 0x80);
    uint32_t tmp[8];
    return p && cmd_pmatch(p, 0x80, pat, tmp, 8);
}

static int tmpl_bb4c(const scan_image *im, gcmd_tmpl_facts *f) {
    /* Both Save paths pass the same three old/new grid pairs and the country tag. */
    f->confirm = 0x100da6136;
    if (!g_at(im, f->confirm,
        "48 8d 7b 38 49 8d 77 38 4c 89 e2 e8 D 49 89 c6 48 8d 7b 58 49 8d 77 58 4c 89 e2 e8 D "
        "49 89 c5 48 83 c3 78 49 8d 77 78 48 89 df 4c 89 e2 e8 D 4d 01 f5") ||
        !g_at(im, 0x100da61d9,
        "49 8d 7d 38 49 8d 74 24 38 4c 89 fa e8 D 48 89 c3 49 8d 7d 58 49 8d 74 24 58 4c 89 fa e8 D "
        "49 89 c6 49 83 c5 78 49 8d 74 24 78 4c 89 ef 4c 89 fa e8 D 49 01 de 49 01 c6 "
        "48 8b 45 c8 4c 8b 80 88 08 00 00 48 8b 7d d0 4c 89 e6 4c 89 f2 4c 89 f9 e8 D")) return 0;
    f->grid_off[0] = 0x38; f->grid_off[1] = 0x58; f->part_off = 0x78;
    f->cost_grid = g_call(im, 0x100da6141); f->cost_support = g_call(im, 0x100da6154); f->cost_part = g_call(im, 0x100da616a);
    if (!f->cost_grid || !f->cost_support || !f->cost_part || f->cost_grid != g_call(im, 0x100da61e5) ||
        f->cost_support != g_call(im, 0x100da61f9) || f->cost_part != g_call(im, 0x100da6210)) return 0;
    if (!g_at(im, 0x100da62e0, "48 8b 14 c8 48 63 82 8c 01 00 00 48 85 c0 74 3d 48 8b 4d c8 48 8b 89 90 08 00 00 48 8b 92 80 01 00 00") ||
        !g_at(im, 0x100da6319, "4c 8b 04 32 4d 85 c0 74 ee 4d 8d 48 18 49 39 c9 75 e5 eb 03 45 31 c0 4c 89 fe 4c 89 ea 4c 89 e1 e8 D")) return 0;
    f->list_off = 0x180; f->cnt_off = 0x18c; f->data_off = 0x18;
    uint64_t cr = f->create_ctor = g_call(im, 0x100da6339), up = f->update_ctor = g_call(im, 0x100da6233);
    if (!cr || !up || !g_at(im, cr+0x41, "48 8d 05 D 48 89 07 4c 8d 7f 28 4c 89 ff e8 D 41 8b 45 00 89 83 48 02 00 00") ||
        !g_at(im, up+0x41, "48 8d 05 D 48 89 07 4c 8d 67 28 4c 89 e7 e8 D") ||
        !g_at(im, cr+0x6c, "48 89 83 4c 02 00 00") || !g_at(im, up+0x6c, "49 89 87 48 02 00 00") ||
        !g_at(im, cr+0x173, "4c 89 b3 58 02 00 00") || !g_at(im, up+0x162, "41 8b 06 41 89 87 50 02 00 00 49 89 9f 58 02 00 00") ||
        !g_at(im, cr+0x19e, "4c 89 ff e8 D 48 89 df e8 D") || !g_at(im, up+0x18c, "4c 89 e7 e8 D 48 89 df e8 D")) return 0;
    f->copy = g_call(im, cr+0x52); f->dtor = g_call(im, cr+0x1a1);
    if (!f->copy || f->copy != g_call(im, up+0x52) || !f->dtor || f->dtor != g_call(im, up+0x18f)) return 0;
    uint32_t v[1];
    long k = g_find(im, f->copy, 0x30, "48 8d 05 D 48 83 c0 10 48 89 07", v, 1);
    if (k < 0) return 0;
    f->data_vt = g_rel(f->copy + (uint64_t)k + 3, v[0]) + 0x10;
    f->subunit_inst = g_symbol(im, "__ZN17TGameItemDatabaseI16CSubUnitDatabaseE10_pInstanceE");
    return f->subunit_inst != 0;
}

/* The designer's confirm (1.19.4.1 to 1.20.3.0, the same code): the create branch computes the experience cost from the old
 * and new data (combat grid +0x38, support grid +0x58, a third part through a getter), finds the base template in the
 * player's country (array, count) by its data (+data_off), then calls the create constructor's thunk; the edit branch the
 * update constructor's thunk with the parent template. */
static void scan_tmpl(const scan_image *im) {
    gcmd_tmpl_facts *f = &g_tmpl;
    char *ev = f->evidence; size_t en = sizeof f->evidence;
    memset(f, 0, sizeof *f); g_tmpl_im = im;
    if (bb4c(im)) {
        f->ok = tmpl_bb4c(im, f);
        snprintf(ev, en, "bb4c designer %s: create 0x%llx update 0x%llx copy 0x%llx dtor 0x%llx", f->ok ? "verified" : "unresolved",
                 (unsigned long long)f->create_ctor, (unsigned long long)f->update_ctor, (unsigned long long)f->copy, (unsigned long long)f->dtor);
        return;
    }
    static const char COST[] =
        "49 8d 7e 38 48 89 45 d0 48 8d 70 38 4c 89 e2 e8 D 48 89 45 a8 49 8d 7e 58 48 8b 45 d0 48 8d 70 58 4c 89 e2 e8 D "
        "49 89 c5 4c 89 f7 e8 D 49 89 c6 48 8b 7d d0 e8 D 4c 89 f7 48 89 c6 4c 89 e2 e8 D 49 89 c6 4c 8b bb ?? ?? 00 00 "
        "4c 89 e7 e8 D 4c 03 6d a8 4d 01 f5 48 63 88 D 48 85 c9 0f 84 D 48 8b 80 D";
    const uint8_t *t = scan_ptr(im, im->text_addr, im->text_size);
    uint32_t c[12]; long at = -1; unsigned hits = 0;
    for (uint64_t i = 0; t && i + 0xa0 < im->text_size; i++)
        if (t[i] == 0x49 && t[i + 1] == 0x8d && cmd_pmatch(t + i, 0xa0, COST, c, 12)) { if (at < 0) at = (long)i; hits++; }
    if (hits != 1) { snprintf(ev, en, "designer confirm: %u cost blocks (want 1)", hits); return; }
    uint64_t a = im->text_addr + (uint64_t)at;
    /* capture addresses: each D's own address, from the pattern's byte offsets */
    f->cost_grid = g_rel(a + 16, c[0]); f->cost_support = g_rel(a + 40, c[1]); f->part = g_rel(a + 51, c[2]);
    uint64_t part2 = g_rel(a + 63, c[3]); f->cost_part = g_rel(a + 77, c[4]); f->country_of = g_rel(a + 95, c[5]);
    f->cnt_off = c[6]; f->list_off = c[8];
    if (part2 != f->part || f->cnt_off != f->list_off + 0xc || f->list_off > 0x4000) { snprintf(ev, en, "designer confirm: the cost block's calls or list offsets differ (0x%x, 0x%x)", f->cnt_off, f->list_off); return; }
    f->grid_off[0] = 0x38; f->grid_off[1] = 0x58; /* in the pattern */
    f->confirm = a;
    uint32_t d[4];
    long k = g_find(im, a, 0x100, "4c 8b 04 10 4d 85 c0 74 ?? 49 8d 70 B", d, 4);
    if (k < 0) { snprintf(ev, en, "designer confirm: the base template's data offset not found"); return; }
    f->data_off = d[0];
    long u = g_find(im, a, 0x200, "4c 8b 83 ?? ?? 00 00 48 8b 7d d0 4c 89 fe 4c 89 ea 4c 89 e1 e8 D", d, 4);
    long r = g_find(im, a, 0x200, "48 8b 75 d0 4c 89 ea 4c 89 e1 e8 D", d + 1, 3);
    if (u < 0 || r < 0) { snprintf(ev, en, "designer confirm: the constructor calls not found"); return; }
    uint64_t thunks[2] = {g_rel(a + (uint64_t)r + 11, d[1]), g_rel(a + (uint64_t)u + 21, d[0])}, ctors[2] = {0, 0};
    for (int q = 0; q < 2; q++) { /* thunk: push rbp; mov rbp, rsp; pop rbp; jmp ctor */
        uint32_t j[2]; const uint8_t *b = scan_ptr(im, thunks[q], 10);
        if (b && cmd_pmatch(b, 10, "55 48 89 e5 5d e9 D", j, 2)) ctors[q] = g_rel(thunks[q] + 6, j[0]);
        else ctors[q] = thunks[q];
    }
    f->create_ctor = ctors[0]; f->update_ctor = ctors[1];
    /* the create constructor: header, vtable, the data copy (+0x28), the tag (+0x258); its landing pad destroys the data */
    uint32_t e[4];
    long cc = g_find(im, f->create_ctor, 0x80, "48 8d 05 D 48 89 07 4c 8d 7f 28 4c 89 ff e8 D 41 8b 45 00 89 83 58 02 00 00", e, 4);
    long dd = g_find(im, f->create_ctor, 0x140, "4c 89 ff e8 D 48 89 df e8", e + 2, 2);
    if (cc < 0 || dd < 0) { snprintf(ev, en, "template create constructor 0x%llx: not the known shape (%ld, %ld)", (unsigned long long)f->create_ctor, cc, dd); return; }
    f->copy = g_rel(f->create_ctor + (uint64_t)cc + 18, e[1]);
    f->dtor = g_rel(f->create_ctor + (uint64_t)dd + 4, e[2]);
    uint32_t v[2];
    long vv = g_find(im, f->copy, 0x30, "48 8d 05 D 48 83 c0 10 48 89 07", v, 2);
    if (vv < 0) { snprintf(ev, en, "template data copy 0x%llx: no vtable store", (unsigned long long)f->copy); return; }
    f->data_vt = g_rel(f->copy + (uint64_t)vv + 3, v[0]) + 0x10;
    /* the update constructor copies the same data the same way */
    uint32_t w[2];
    if (g_find(im, f->update_ctor, 0x60, "48 89 07 ?? 8d ?? 28 ?? 89 ?? e8 D", w, 2) < 0) {
        snprintf(ev, en, "template update constructor 0x%llx: not the known shape", (unsigned long long)f->update_ctor); return;
    }
    f->subunit_inst = g_symbol(im, "__ZN17TGameItemDatabaseI16CSubUnitDatabaseE10_pInstanceE");
    if (!f->subunit_inst) { snprintf(ev, en, "the sub-unit database's instance symbol is absent"); return; }
    f->ok = 1;
    snprintf(ev, en, "confirm 0x%llx: create 0x%llx update 0x%llx copy 0x%llx dtor 0x%llx vt 0x%llx cost 0x%llx/0x%llx/0x%llx(0x%llx) "
             "country 0x%llx +0x%x/+0x%x data +0x%x subunits 0x%llx",
             (unsigned long long)f->confirm, (unsigned long long)f->create_ctor, (unsigned long long)f->update_ctor,
             (unsigned long long)f->copy, (unsigned long long)f->dtor, (unsigned long long)f->data_vt,
             (unsigned long long)f->cost_grid, (unsigned long long)f->cost_support, (unsigned long long)f->cost_part,
             (unsigned long long)f->part, (unsigned long long)f->country_of, f->list_off, f->cnt_off, f->data_off,
             (unsigned long long)f->subunit_inst);
}

static gcmd_fleet_facts g_fleet;
const gcmd_fleet_facts *gcmd_fleet(void) { return &g_fleet; }
/* the function holding address a (the image's function starts) */
static uint64_t g_fn_start(const scan_image *im, uint64_t a) {
    if (!im->fstarts || !im->nfstarts) return 0;
    size_t lo = 0, hi = im->nfstarts;
    while (hi - lo > 1) { size_t mid = (lo + hi) / 2; if (im->fstarts[mid] <= a) lo = mid; else hi = mid; }
    return im->fstarts[lo] <= a ? im->fstarts[lo] : 0;
}
/* CCreateFleetCommand's UI constructor (1.19.4.1 to 1.20.3.0): header, vtable, tag 0, the null handle at +0x28, the task
 * force list +0x30, ..., flags +0x64 = the int argument; then tag = the first task force's owner (mov eax,[rdi+OWNER];
 * mov [rbx+0x24],eax). The navy view's "new fleet" sets bit 8 of +0x64 after it (1.20.2 0x100883cf0: or byte
 * [rdi+0x64], 8) and posts. */
static int scan_fleet(const scan_image *im, uint64_t vtable) {
    gcmd_fleet_facts *f = &g_fleet;
    memset(f, 0, sizeof *f);
    if (bb4c(im)) {
        /* Only the three-argument constructor selected by the fleet view. The
         * second overload reads three more arguments, including another array. */
        uint64_t ex = 0;
        uint32_t v[1];
        f->ctor = g_call(im, 0x1031d8ecf);
        if (!f->ctor || !g_at(im, 0x1031d8ec4, "48 89 c3 48 89 c7 4c 89 f6 31 d2 e8 D 80 4b 64 08") ||
            g_find(im, f->ctor, 0x60, "48 8d 05 D 48 89 07 c7 47 24 00 00 00 00 48 8d 05", v, 1) != 0x3e ||
            g_rel(f->ctor+0x41, v[0]) != vtable || !g_at(im, f->ctor+0x86, "89 57 64 0f 11 47 68 48 89 4f 78") ||
            !g_at(im, f->ctor+0xa8, "49 8b 17 48 8b 12 8b b2 9c 01 00 00 89 73 24") ||
            !scan_q(im, vtable + 0x58, &ex) || !g_at(im, ex+0x112,
            "4d 8d a7 68 04 00 00 80 3d D 00 41 8b 87 68 04 00 00 74 27 85 c0 75 0e 41 83 bf 6c 04 00 00 00")) return 0;
        f->owner_off = 0x19c; f->flags_off = 0x64; f->new_bit = 8; f->fleet_off = 0x468;
        snprintf(f->evidence, sizeof f->evidence, "fleet view -> 0x%llx: owner +0x19c, flags +0x64 bit 8, fleet +0x468", (unsigned long long)f->ctor);
        return f->ok = 1;
    }
    const uint8_t *t = scan_ptr(im, im->text_addr, im->text_size);
    uint32_t c[4]; unsigned hits = 0; uint64_t site = 0;
    for (uint64_t i = 0; t && i + 0x20 < im->text_size; i++)
        if (t[i] == 0x48 && t[i + 1] == 0x8d && cmd_pmatch(t + i, 0x20, "48 8d 05 D 48 89 07 c7 47 24 00 00 00 00 4c 8d 25 D", c, 4) &&
            g_rel(im->text_addr + i + 3, c[0]) == vtable) { site = im->text_addr + i; hits++; }
    if (hits != 1) { snprintf(f->evidence, sizeof f->evidence, "new fleet constructor: %u sites (want 1)", hits); return 0; }
    uint64_t fs = g_fn_start(im, site);
    uint32_t d[2];
    if (!fs || site - fs > 0x60 || g_find(im, site, 0x60, "89 57 64", d, 2) < 0 || g_find(im, site, 0x90, "8b 87 D 89 43 24", d, 2) < 0) {
        snprintf(f->evidence, sizeof f->evidence, "new fleet constructor 0x%llx: not the known shape", (unsigned long long)fs); return 0;
    }
    f->ctor = fs; f->owner_off = d[0]; f->flags_off = 0x64; f->new_bit = 8;
    /* the read-back: the execution moves each task force into the new fleet; a task force's fleet handle is the field
     * it tests first (lea r15,[r12+FLEET]; ... cmp dword [r12+FLEET+4], 0) */
    uint64_t ex = 0; uint32_t e[2];
    long k = scan_q(im, vtable + 0x58, &ex) ? g_find(im, ex, 0x200, "4d 8d bc 24 D", e, 1) : -1;
    if (k < 0 || g_find(im, ex + (uint64_t)k, 0x40, "41 83 bc 24 D 00", e + 1, 1) < 0 || e[1] != e[0] + 4 || e[0] >= 0x2000) {
        snprintf(f->evidence, sizeof f->evidence, "new fleet execution 0x%llx: the task force's fleet handle not found", (unsigned long long)ex); return 0;
    }
    f->fleet_off = e[0];
    f->ok = d[0] > 0 && d[0] < 0x1000;
    snprintf(f->evidence, sizeof f->evidence, "new fleet constructor 0x%llx: owner +0x%x, flags +0x64 bit 8; fleet handle +0x%x", (unsigned long long)fs, d[0], e[0]);
    return f->ok;
}

/* The air base deploy window (1.19.4.1 to 1.20.3.0, the same code): for each selected entry it allocates the command,
 * calls the constructor's thunk (cmd, tag, source tag, base, NULL, entry, target or NULL, the entry's byte, NULL) and
 * posts it; an entry is an equipment amounts container the window fills with its own "add" (container, design, amount
 * x 1e5) after the container's constructor. Three shapes, each once in __text. */
static gcmd_deploy_facts g_deploy;
const gcmd_deploy_facts *gcmd_deploy(void) { return &g_deploy; }
static uint64_t g_thunk_target(const scan_image *im, uint64_t a) {
    uint32_t c[1]; const uint8_t *p = scan_ptr(im, a, 10);
    return p && cmd_pmatch(p, 10, "55 48 89 e5 5d e9 D", c, 1) ? g_rel(a + 6, c[0]) : a;
}
static unsigned g_find_once(const scan_image *im, const char *pat, size_t span, uint64_t *at, uint32_t *caps, int maxcaps) {
    const uint8_t *t = scan_ptr(im, im->text_addr, im->text_size);
    unsigned hits = 0; uint32_t tmp[8];
    for (uint64_t i = 0; t && i + span < im->text_size; i++)
        if (cmd_pmatch(t + i, span, pat, hits ? tmp : caps, maxcaps)) { if (!hits) *at = im->text_addr + i; hits++; }
    return hits;
}
static int scan_deploy(const scan_image *im, uint64_t vtable) {
    gcmd_deploy_facts *f = &g_deploy;
    memset(f, 0, sizeof *f);
    uint32_t b[1], a[3], c[2], v[1]; uint64_t sb = 0, sa = 0, sc = 0;
    if (bb4c(im)) {
        /* Deploy-window entry, transfer between its two containers (opposite
         * amounts sent to the same function), then the actual command post. */
        if (!g_at(im, 0x102b6923c, "4c 8d bb 10 0d 00 00 4c 89 ff e8 D 4c 8d a3 50 0d 00 00") ||
            !g_at(im, 0x102b6f0a2, "48 f7 da 4c 89 ff 48 89 de e8 D 41 8b 4d 14") ||
            !g_at(im, 0x102b6f1ab, "4c 89 ef 48 89 de 4c 89 e2 e8 D 41 8b 4f 14") ||
            !g_at(im, 0x102b69a3e, "41 0f b6 4f 40 89 4c 24 08 48 89 04 24 48 c7 44 24 10 00 00 00 00 "
                "4c 89 f7 4c 89 e6 48 8d 55 c0 48 8b 4d a8 45 31 c0 4d 89 f9 e8 D 4c 89 ef 4c 89 f6 31 d2 e8 D 49 83 c7 50")) return 0;
        f->cont_ctor = g_call(im, 0x102b69246);
        f->add = g_call(im, 0x102b6f1b4);
        f->ctor = g_call(im, 0x102b69a68);
        if (!f->cont_ctor || !f->ctor || !f->add || f->add != g_call(im, 0x102b6f0ab) ||
            !g_at(im, f->cont_ctor+0x14, "48 8d 05 D 48 89 07 0f 57 c0 0f 11 47 08 48 8b 3d D 48 89 7b 18 0f 11 43 20 48 89 7b 30 c6 43 38 00") ||
            !g_at(im, f->add+0x1b, "48 8b 86 f8 03 00 00 48 8b b0 10 05 00 00 8b 4f 14 85 c9")) return 0;
    } else {
        unsigned nb = g_find_once(im, "e8 D 41 0f b6 ?? dd 0d 00 00 48 8d ?? ?? ?? ?? ?? 4c 89 ?? e8 ?? ?? ?? ?? 49 8d ?? 60 0d 00 00", 0x30, &sb, b, 1);
        unsigned na = g_find_once(im, "48 89 da e8 D 4c 89 ef 4c 89 fe e8 D 48 89 85 ?? ?? ?? ?? 4c 89 ad ?? ?? ?? ?? 4c 89 ef 4c 89 fe 48 89 da e8 D", 0x40, &sa, a, 3);
        unsigned nc = g_find_once(im, "45 31 c0 4d 89 f9 e8 D 4c 89 f7 4c 89 ee 31 d2 e8 D", 0x20, &sc, c, 2);
        if (nb != 1 || na != 1 || nc != 1) { snprintf(f->evidence, sizeof f->evidence, "air deploy anchors: container %u, add %u, deploy %u (want 1 each)", nb, na, nc); return 0; }
        f->cont_ctor = g_thunk_target(im, g_rel(sb + 1, b[0]));
        f->add = g_rel(sa + 43, a[2]);
        f->ctor = g_thunk_target(im, g_rel(sc + 7, c[0]));
    }
    long k = g_find(im, f->cont_ctor, 0x30, "48 8d 05 D 48 89 07", v, 1);
    if (k >= 0) f->cont_vt = g_rel(f->cont_ctor + (uint64_t)k + 3, v[0]);
    long q = g_find(im, f->ctor, 0x60, "48 8d 05 D 48 89 07 8b 06 89 47 24 8b 02 89 47 28", v, 1);
    f->ok = k >= 0 && q >= 0 && g_rel(f->ctor + (uint64_t)q + 3, v[0]) == vtable;
    snprintf(f->evidence, sizeof f->evidence, "air deploy: constructor 0x%llx (%s), container 0x%llx vtable 0x%llx, add 0x%llx",
             (unsigned long long)f->ctor, f->ok ? "stores the class vtable" : "NOT the class", (unsigned long long)f->cont_ctor,
             (unsigned long long)f->cont_vt, (unsigned long long)f->add);
    return f->ok;
}

int gcmd_find_ctor(const scan_image *im, const cmd_spec *s, cmd_type *o) {
    if (s->ctor == GCTOR_AIR_DEPLOY) { if (!scan_deploy(im, o->vtable)) return 0; o->ctor = g_deploy.ctor; return 1; }
    if (s->ctor == GCTOR_FLEET) { if (!scan_fleet(im, o->vtable)) return 0; o->ctor = g_fleet.ctor; return 1; }
    if (g_tmpl_im != im) scan_tmpl(im);
    if (!g_tmpl.ok) return 0;
    uint64_t want = s->ctor == GCTOR_TEMPLATE_CREATE ? g_tmpl.create_ctor : s->ctor == GCTOR_TEMPLATE_UPDATE ? g_tmpl.update_ctor : 0;
    if (!want) return 0;
    /* the constructor stores this class's vtable */
    uint32_t c[2]; long k = g_find(im, want, 0x60, "48 8d 05 D 48 89 07", c, 2);
    if (k < 0 || g_rel(want + (uint64_t)k + 3, c[0]) != o->vtable) return 0;
    o->ctor = want;
    return 1;
}

/* the auth slot of a GCTOR_* row: controls(cmd + TAG, sender) first with a 32-bit displacement (the tag past +0x7f:
 * lea r12,[rdi+TAG]; mov rsi,r12; mov rdx,rbx; call controls), then the slot's own checks (the template's owner). The
 * game's own slot still runs every check at post time. */
int gcmd_auth(const scan_image *im, const cmd_spec *s, cmd_type *o) {
    uint32_t c[2];
    if (!gcmd_is_ctor(s->ctor)) return 0;
    long q = g_find(im, o->auth_fn, 0x30, "48 89 f3 49 89 ff 4c 8d a7 D 4c 89 e6 48 89 da e8 D", c, 2);
    if (q < 0 && bb4c(im) && s->ctor == GCTOR_TEMPLATE_UPDATE)
        q = g_find(im, o->auth_fn, 0x30, "48 89 f3 49 89 fe 4c 8d bf D 4c 89 fe 48 89 da e8 D", c, 2);
    if (q < 0 && bb4c(im) && s->ctor == GCTOR_FLEET) {
        q = g_find(im, o->auth_fn, 0x30, "49 89 f6 48 89 fb 48 8d 77 B 4c 89 f2 e8 D 84 c0", c, 2);
        if (q < 0 || c[0] != s->auth_off) return 0;
        o->controls_fn = g_rel(o->auth_fn + (uint64_t)q + 14, c[1]);
        return o->controls_fn >= im->text_addr && o->controls_fn < im->text_addr + im->text_size;
    }
    if (q < 0 || c[0] != s->auth_off) return 0;
    o->controls_fn = g_rel(o->auth_fn + (uint64_t)q + 20, c[1]);
    return o->controls_fn >= im->text_addr && o->controls_fn < im->text_addr + im->text_size;
}

/* the request rule of a GCTOR_* row: one object (a template of the player's own), no flag, obj2, provs or divs; the
 * row's value list (gcmd_range_check) */
const char *gcmd_args(const cmd_spec *s, int n, int nv, const int64_t *val, int64_t flag, int has_obj2, int has_provs, int has_divs) {
    if (!s || !gcmd_is_ctor(s->ctor)) return "not a command-row constructor row";
    if (s->ctor == GCTOR_FLEET) { /* the selected task forces, nothing else */
        if (n < 1 || n > 32) return "1 to 32 own task forces";
        if (nv || flag || has_obj2 || has_provs || has_divs) return "this op takes no vals, flag, obj2, provs or divs";
        return NULL;
    }
    if (s->ctor == GCTOR_AIR_DEPLOY) { /* one air base, the design (obj2), the number of planes */
        if (n != 1) return "exactly one object (the air base)";
        if (!has_obj2) return "obj2: the design (equipment variant) to deploy";
        if (flag || has_provs || has_divs) return "this op takes no flag, provs or divs";
        if (nv != 1) return "vals: the number of planes";
        return gcmd_range_check(s, nv, val);
    }
    if (n != 1) return "exactly one object (the player's own template to start from)";
    if (flag || has_obj2 || has_provs || has_divs) return "this op takes no flag, obj2, provs or divs";
    return gcmd_range_check(s, nv, val);
}
