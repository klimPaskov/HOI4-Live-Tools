/* HOI4 Live Tools in-process module: command-row constructors that need the game's own data objects
 * (core/gcmds.h GCTOR_*). Included once by macos/module.c (it uses that file's readers and its stage-2 job). Every game
 * function called here is one the division designer itself calls for the same button; the only memory written is our
 * own copy of a template's data (made by the game's own copy constructor) and our own fresh command object. */

typedef void (*g_copy_fn)(void *dst, const void *src);
typedef void (*g_dtor_fn)(void *obj);
typedef int64_t (*g_cost_fn)(const void *old_part, const void *new_part, const int32_t *tag);
typedef const void *(*g_part_fn)(const void *data);
typedef void (*g_tmpl_ctor_fn)(void *cmd, const void *data, int64_t cost, const int32_t *tag, void *tmpl);
static int parse_list_u64(const char *s, uint64_t *out, int max);

#define G_TMPL_BUF 0x400 /* 0x230 bytes through A7252CC4, 0x220 on bb4c */
#define G_GRID_CELLS 256

/* the player's country and its templates (array, count); 0 when unreadable */
static uint64_t g_tmpl_country(const gcmd_tmpl_facts *tf, int32_t tag, uint64_t *list, int32_t *cnt) {
    uint64_t cf = tf->country_of + (uint64_t)g_slide;
    if (!country_lookup_ok(cf)) return 0;
    uint64_t country = (uint64_t)(uintptr_t)country_for_tag(cf, tag);
    if (!plausible(country) || !sq(country + tf->list_off, list) || !sread(country + tf->cnt_off, cnt, 4) || *cnt < 0 || *cnt > 4096 ||
        (*cnt && !plausible(*list)))
        return 0;
    return country;
}

static int g_tmpl_owned(const gcmd_tmpl_facts *tf, int32_t tag, uint64_t tmpl) {
    uint64_t list = 0; int32_t cnt = 0;
    if (!g_tmpl_country(tf, tag, &list, &cnt)) return 0;
    for (int32_t k = 0; k < cnt; k++) { uint64_t e = 0; if (sq(list + 8 * (uint64_t)k, &e) && e == tmpl) return 1; }
    return 0;
}

/* a grid of a template's data: first-index count, second-index count, the cells, their count */
typedef struct { int16_t n1, n2; uint64_t cells; int32_t count; } g_grid;
static int g_grid_read(uint64_t grid, g_grid *g) {
    return sread(grid, &g->n1, 2) && sread(grid + 2, &g->n2, 2) && sq(grid + 8, &g->cells) && sread(grid + 0x14, &g->count, 4) &&
           g->n1 >= 0 && g->n2 >= 0 && g->n1 <= 32 && g->n2 <= 32 && g->count >= 0 && g->count <= G_GRID_CELLS &&
           g->count >= (int32_t)g->n1 * g->n2 && (!g->count || plausible(g->cells));
}

/* the sub-unit with this id from the game's own sub-unit database (the array its lookup reads: +0x40, count +0x4c) */
static uint64_t g_subunit(const gcmd_tmpl_facts *tf, int32_t id) {
    uint64_t inst = 0, arr = 0; int32_t n = 0;
    if (!sq(tf->subunit_inst + (uint64_t)g_slide, &inst) || !plausible(inst) || !sq(inst + 0x40, &arr) || !sread(inst + 0x4c, &n, 4) ||
        n < 1 || n > 4096 || !plausible(arr))
        return 0;
    for (int32_t k = 1; k < n; k++) {
        uint64_t e = 0; int32_t eid = 0; uint8_t real = 0; char ty[32];
        if (!sq(arr + 8 * (uint64_t)k, &e) || !plausible(e) || !sread(e + 8, &eid, 4) || eid != id) continue;
        if (!sread(e + 0xc, &real, 1) || !real || !dyn_type(e, ty, sizeof ty) || strcmp(ty, "8CSubUnit")) return 0;
        return e;
    }
    return 0;
}

/* a cell of a grid that holds no sub-unit (null, or the database's empty entry): what the designer leaves there */
static int g_empty_cell(const g_grid *g, uint64_t *out) {
    for (int32_t k = 0; k < g->count; k++) {
        uint64_t e = 0; uint8_t real = 1;
        if (!sq(g->cells + 8 * (uint64_t)k, &e)) return 0;
        if (!e || (sread(e + 0xc, &real, 1) && !real)) { *out = e; return 1; }
    }
    return 0;
}

/* GCTOR_TEMPLATE_CREATE / _UPDATE: our copy of the template's data, the asked cells, the designer's own price and its own
 * constructor on our fresh command. 1 when the command holds exactly that payload; -1 a refusal of the request (not the
 * player's template, a cell outside its grid, an unknown sub-unit): nothing built; 0 anything unexpected. The copy is
 * destroyed either way. */
static int g_build_tmpl(job2_t *j, const cmd_type *ct, char *cmd, void *objp, uint64_t nullref) {
    const gcmd_tmpl_facts *tf = gcmd_tmpl();
    uint64_t obj = (uint64_t)(uintptr_t)objp, sl = (uint64_t)g_slide, vt = 0, h = 0;
    (void)nullref;
    if (!tf->ok) { snprintf(j->reason, sizeof j->reason, "the designer's functions were not found on this build"); return 0; }
    if (!g_tmpl_owned(tf, j->player_tag, obj)) { snprintf(j->reason, sizeof j->reason, "the template is not one of the player's own"); return -1; }
    uint64_t src = obj + tf->data_off;
    if (!sq(src, &vt) || vt != tf->data_vt + sl || !sq(obj + 8, &h) || !h) { snprintf(j->reason, sizeof j->reason, "the template's data is not the designer's data class"); return 0; }
    uint64_t fn[8] = {tf->copy, tf->dtor, tf->cost_grid, tf->cost_support, tf->part, tf->cost_part,
                      ct->spec->ctor == GCTOR_TEMPLATE_CREATE ? tf->create_ctor : tf->update_ctor, 0};
    for (int k = 0; k < 7; k++) if (!(k == 4 && tf->part_off) && !code_ptr(fn[k] + sl)) { snprintf(j->reason, sizeof j->reason, "a designer function is not game code"); return 0; }
    /* the cell edits (checked by gcmd_tmpl_edits before the job: quads, ending at grid 0) */
    int ne = 0;
    while (4 * ne + 3 < J2_VALS && j->val[4 * ne] != 0) ne++;
    _Alignas(16) uint8_t buf[G_TMPL_BUF];
    memset(buf, 0, sizeof buf);
    ((g_copy_fn)(uintptr_t)(tf->copy + sl))(buf, (const void *)(uintptr_t)src);
    const char *bad = NULL; int refuse = 0;
    g_grid gn[2], go[2];
    for (int g = 0; g < 2 && !bad; g++) {
        if (!g_grid_read((uint64_t)(uintptr_t)buf + tf->grid_off[g], &gn[g]) || !g_grid_read(src + tf->grid_off[g], &go[g])) bad = "a grid of the copy is unreadable";
        else if (gn[g].count && gn[g].cells == go[g].cells) bad = "the copy shares the template's cells"; /* never write the game's own */
        else if (gn[g].n1 != go[g].n1 || gn[g].n2 != go[g].n2 || gn[g].count != go[g].count) bad = "the copy's grid differs from the template's";
    }
    for (int e = 0; e < ne && !bad; e++) {
        int g = (int)j->val[4 * e] - 1, a = (int)j->val[4 * e + 1], b = (int)j->val[4 * e + 2];
        int32_t id = (int32_t)j->val[4 * e + 3];
        if (a >= gn[g].n1 || b >= gn[g].n2) { bad = "a cell outside the template's grid"; refuse = 1; break; }
        int idx = a * gn[g].n2 + b;
        uint64_t su = 0;
        if (id == 0) { if (!g_empty_cell(&gn[g], &su) && !g_empty_cell(&gn[1 - g], &su)) { bad = "no empty cell to copy for an emptied one"; refuse = 1; break; } }
        else if (!(su = g_subunit(tf, id))) { bad = "no sub-unit with that id in the game's database"; refuse = 1; break; }
        *(uint64_t *)(uintptr_t)(gn[g].cells + 8 * (uint64_t)idx) = su; /* our own copy's cell */
    }
    int ok = 0;
    if (!bad) {
        const void *nw = buf, *old = (const void *)(uintptr_t)src;
        int64_t cost = ((g_cost_fn)(uintptr_t)(tf->cost_grid + sl))((const uint8_t *)old + tf->grid_off[0], (const uint8_t *)nw + tf->grid_off[0], &j->player_tag) +
                       ((g_cost_fn)(uintptr_t)(tf->cost_support + sl))((const uint8_t *)old + tf->grid_off[1], (const uint8_t *)nw + tf->grid_off[1], &j->player_tag);
        const void *po = tf->part_off ? (const uint8_t *)old + tf->part_off : ((g_part_fn)(uintptr_t)(tf->part + sl))(old);
        const void *pn = tf->part_off ? (const uint8_t *)nw + tf->part_off : ((g_part_fn)(uintptr_t)(tf->part + sl))(nw);
        cost += ((g_cost_fn)(uintptr_t)(tf->cost_part + sl))(po, pn, &j->player_tag);
        ((g_dtor_fn)(uintptr_t)(tf->dtor + sl))(cmd + 0x28); /* the factory's default data: the constructor builds its own there */
        ((g_tmpl_ctor_fn)(uintptr_t)(fn[6] + sl))(cmd, nw, cost, &j->player_tag, objp);
        /* the payload: our class still, the player's tag, the template's handle, the price, the designer's data */
        const cmd_spec *s = ct->spec;
        uint64_t cv = 0, hv = 0, dv = 0; int32_t tg = 0; int64_t cs = 0;
        uint16_t hoff = s->f[0].off, coff = s->f[s->nf - 1].off;
        ok = sq((uint64_t)(uintptr_t)cmd, &cv) && cv == ct->vtable + sl && sread((uint64_t)(uintptr_t)cmd + s->auth_off, &tg, 4) &&
             tg == j->player_tag && sq((uint64_t)(uintptr_t)cmd + hoff, &hv) && hv == h && sread((uint64_t)(uintptr_t)cmd + coff, &cs, 8) &&
             cs == cost && sq((uint64_t)(uintptr_t)cmd + 0x28, &dv) && dv == tf->data_vt + sl;
        if (!ok) bad = "the constructor built an unexpected payload";
        else snprintf(j->reason, sizeof j->reason, "%d cell(s) changed, experience cost %lld", ne, (long long)cost);
    }
    ((g_dtor_fn)(uintptr_t)(tf->dtor + sl))(buf);
    if (bad) { snprintf(j->reason, sizeof j->reason, "%s", bad); return refuse ? -1 : 0; }
    return ok;
}

/* the read-back of template.create / template.edit: the player's templates (the newest last) and, for each named
 * template of the player's own, its two grids by sub-unit id (0 = empty) in the game's own order. Read on the main
 * thread between frames; nothing written, nothing posted. */
#define G_TR_MAX 16
typedef struct { int refs, ok, n, ntl; char reason[160]; uint64_t obj[G_TR_MAX], tl[64]; int32_t cnt; g_grid g[G_TR_MAX][2];
                 int32_t ids[G_TR_MAX][2][G_GRID_CELLS]; dispatch_semaphore_t done; } jobg_t;
static void jobg_release(jobg_t *j) { if (__atomic_sub_fetch(&j->refs, 1, __ATOMIC_ACQ_REL) == 0) { dispatch_release(j->done); free(j); } }
static void run_jobg(void *ctx) {
    jobg_t *j = (jobg_t *)ctx;
    const gcmd_tmpl_facts *tf = gcmd_tmpl();
    uint64_t gs = 0, list = 0; int32_t tag = 0;
    if (!tf->ok) snprintf(j->reason, sizeof j->reason, "the designer's functions were not found on this build");
    else if (!g_gs_glob || !sq(g_gs_glob + (uint64_t)g_slide, &gs) || !plausible(gs) || !sread(gs + g_t.st2.common.player_tag_off, &tag, 4) || tag <= 0)
        snprintf(j->reason, sizeof j->reason, "no player country");
    else if (!g_tmpl_country(tf, tag, &list, &j->cnt)) snprintf(j->reason, sizeof j->reason, "the player's templates are unreadable");
    else {
        j->ok = 1;
        for (int32_t k = 0; k < j->cnt && j->ntl < 64; k++) sq(list + 8 * (uint64_t)k, &j->tl[j->ntl++]);
        for (int i = 0; i < j->n && j->ok; i++) {
            if (!g_tmpl_owned(tf, tag, j->obj[i])) { j->ok = 0; snprintf(j->reason, sizeof j->reason, "0x%llx is not one of the player's templates", (unsigned long long)j->obj[i]); break; }
            for (int g = 0; g < 2 && j->ok; g++) {
                g_grid *gr = &j->g[i][g];
                if (!g_grid_read(j->obj[i] + tf->data_off + tf->grid_off[g], gr)) { j->ok = 0; snprintf(j->reason, sizeof j->reason, "a grid is unreadable"); break; }
                for (int32_t c = 0; c < (int32_t)gr->n1 * gr->n2; c++) {
                    uint64_t e = 0; uint8_t real = 0; int32_t id = 0;
                    if (sq(gr->cells + 8 * (uint64_t)c, &e) && e && sread(e + 0xc, &real, 1) && real) sread(e + 8, &id, 4);
                    j->ids[i][g][c] = id;
                }
            }
        }
    }
    dispatch_semaphore_signal(j->done);
    jobg_release(j);
}
static int g_tmpl_read(const char *cmd, const char *objs, char *out, size_t n) {
    jobg_t *j = (jobg_t *)calloc(1, sizeof *j);
    if (!j) return 0;
    j->n = objs && *objs && strcmp(objs, "0") ? parse_list_u64(objs, j->obj, G_TR_MAX) : 0; /* "0": only the list */
    if (j->n < 0) { free(j); snprintf(out, n, "\"reason\":\"objs: 0 or 1..16 template addresses\""); return 0; }
    j->refs = 2; j->done = dispatch_semaphore_create(0);
    long long t0 = mono_us();
    dispatch_async_f(dispatch_get_main_queue(), j, run_jobg);
    if (dispatch_semaphore_wait(j->done, dispatch_time(DISPATCH_TIME_NOW, 1500 * NSEC_PER_MSEC))) {
        snprintf(out, n, "\"reason\":\"the main thread did not run the read within 1.5 s\"");
        jobg_release(j); return 0;
    }
    int ok = j->ok;
    if (!ok) snprintf(out, n, "\"reason\":\"%s\"", j->reason);
    else {
        size_t at = (size_t)snprintf(out, n, "\"cmd\":\"%s\",\"count\":%d,\"templates\":[", cmd, j->cnt);
        for (int k = 0; k < j->ntl && at < n; k++) at += (size_t)snprintf(out + at, n - at, "%s\"0x%llx\"", k ? "," : "", (unsigned long long)j->tl[k]);
        if (at < n) at += (size_t)snprintf(out + at, n - at, "],\"grids\":[");
        for (int i = 0; i < j->n && at < n; i++) {
            at += (size_t)snprintf(out + at, n - at, "%s{\"template\":\"0x%llx\"", i ? "," : "", (unsigned long long)j->obj[i]);
            for (int g = 0; g < 2 && at < n; g++) {
                const g_grid *gr = &j->g[i][g];
                at += (size_t)snprintf(out + at, n - at, ",\"%s\":{\"n1\":%d,\"n2\":%d,\"ids\":[", g ? "support" : "combat", gr->n1, gr->n2);
                for (int32_t c = 0; c < (int32_t)gr->n1 * gr->n2 && at < n; c++) at += (size_t)snprintf(out + at, n - at, "%s%d", c ? "," : "", j->ids[i][g][c]);
                if (at < n) at += (size_t)snprintf(out + at, n - at, "]}");
            }
            if (at < n) at += (size_t)snprintf(out + at, n - at, "}");
        }
        if (at < n) snprintf(out + at, n - at, "],\"read_ms\":%.2f", (mono_us() - t0) / 1000.0);
    }
    logj("\"event\":\"typed_read\",\"cmd\":\"%s\",\"ok\":%s,\"n\":%d,\"ms\":%.2f", cmd, ok ? "true" : "false", j->n, (mono_us() - t0) / 1000.0);
    jobg_release(j);
    return ok;
}

/* GCTOR_FLEET: the navy view's "new fleet": the game's constructor on the selected task forces (each the player's own),
 * then the view's own "new fleet" bit on our command (1.20.2 0x100883cf0 sets exactly that bit). */
typedef void (*g_fleet_ctor_fn)(void *cmd, const void *array, int32_t flags);
static int g_build_fleet(job2_t *j, const cmd_type *ct, char *cmd) {
    const gcmd_fleet_facts *ff = gcmd_fleet();
    uint64_t sl = (uint64_t)g_slide;
    if (!ff->ok || !code_ptr(ff->ctor + sl)) { snprintf(j->reason, sizeof j->reason, "the new fleet constructor was not found on this build"); return 0; }
    for (int i = 0; i < j->n; i++) {
        int32_t owner = 0;
        if (!sread(j->obj[i] + ff->owner_off, &owner, 4) || owner != j->player_tag) { snprintf(j->reason, sizeof j->reason, "task force %d is not the player's own", i); return -1; }
    }
    pdx_array a = {(void **)(uintptr_t)j->obj, j->n, j->n};
    ((g_fleet_ctor_fn)(uintptr_t)(ff->ctor + sl))(cmd, &a, 0);
    uint8_t fl = 0; uint64_t cv = 0, d = 0; int32_t tg = 0, cnt = -1;
    if (!sread((uint64_t)(uintptr_t)cmd + ff->flags_off, &fl, 1)) return 0;
    *(uint8_t *)(cmd + ff->flags_off) = (uint8_t)(fl | ff->new_bit); /* our own command's flag, as the view sets it */
    int ok = sq((uint64_t)(uintptr_t)cmd, &cv) && cv == ct->vtable + sl && sread((uint64_t)(uintptr_t)cmd + 0x24, &tg, 4) && tg == j->player_tag &&
             sq((uint64_t)(uintptr_t)cmd + ct->spec->f[1].off, &d) && sread((uint64_t)(uintptr_t)cmd + ct->spec->f[1].count_off, &cnt, 4) && cnt == j->n;
    for (int i = 0; ok && i < j->n; i++) { uint64_t hv = 0; ok = sq(d + 8 * (uint64_t)i, &hv) && hv != 0; }
    if (!ok) snprintf(j->reason, sizeof j->reason, "the constructor built an unexpected payload");
    return ok;
}

/* the fresh command of a GCTOR_* row, before its constructor: what the factory leaves */
/* air.deploy: the deploy window's own steps for one entry: an equipment amounts container (the game's constructor), the
 * design's planes added with the window's own add, the command's constructor (own stockpile, a new wing, no target,
 * the window's flag 1), then the container's two arrays freed through their allocator as the window frees its own. */
typedef void (*g_cont_ctor_fn)(void *c);
typedef void (*g_cont_add_fn)(void *c, void *design, int64_t amount);
typedef void (*g_deploy_ctor_fn)(void *cmd, const int32_t *tag, const int32_t *source, void *base, void *wing, const void *entry,
                                 void *target, uint32_t flag, void *p9);
typedef void (*g_alloc_free_fn)(void *alloc, void *p);
static void g_cont_free(uint8_t *c) {
    for (int k = 0; k < 2; k++) {
        uint64_t data = 0, alloc = 0, avt = 0, fr = 0;
        memcpy(&data, c + 8 + 0x18 * k, 8); memcpy(&alloc, c + 0x18 + 0x18 * k, 8);
        if (data && alloc && sq(alloc, &avt) && sq(avt + 0x18, &fr) && fr) ((g_alloc_free_fn)(uintptr_t)fr)((void *)(uintptr_t)alloc, (void *)(uintptr_t)data);
    }
}
static int g_build_deploy(job2_t *j, const cmd_type *ct, char *cmd) {
    const gcmd_deploy_facts *df = gcmd_deploy();
    uint64_t sl = (uint64_t)g_slide;
    char ty[64];
    if (!df->ok || !code_ptr(df->ctor + sl) || !code_ptr(df->cont_ctor + sl) || !code_ptr(df->add + sl)) {
        snprintf(j->reason, sizeof j->reason, "the deploy window's functions were not found on this build"); return 0;
    }
    if (!plausible(j->obj2) || !dyn_type(j->obj2, ty, sizeof ty) || strcmp(ty, "17CEquipmentVariant")) {
        /* refused: the caller frees our command through its destructor, so the entry must be a built (empty) one */
        ((g_cont_ctor_fn)(uintptr_t)(df->cont_ctor + sl))(cmd + 0x38);
        snprintf(j->reason, sizeof j->reason, "obj2 is not a design (CEquipmentVariant)"); return -1;
    }
    static uint8_t cont[0x80] __attribute__((aligned(16)));
    memset(cont, 0, sizeof cont);
    ((g_cont_ctor_fn)(uintptr_t)(df->cont_ctor + sl))(cont);
    uint64_t cv = 0; memcpy(&cv, cont, 8);
    if (cv != df->cont_vt + sl) { snprintf(j->reason, sizeof j->reason, "the equipment container is not what its constructor builds"); return 0; }
    ((g_cont_add_fn)(uintptr_t)(df->add + sl))(cont, (void *)(uintptr_t)j->obj2, (int64_t)j->val[0] * 100000);
    int32_t groups = 0, items = 0; memcpy(&groups, cont + 0x14, 4); memcpy(&items, cont + 0x2c, 4);
    if (groups != 1 || items != 1) {
        g_cont_free(cont); ((g_cont_ctor_fn)(uintptr_t)(df->cont_ctor + sl))(cmd + 0x38); snprintf(j->reason, sizeof j->reason, "the design did not go into the container (%d/%d)", groups, items); return -1; }
    int32_t tag = j->player_tag, src = 0;
    ((g_deploy_ctor_fn)(uintptr_t)(df->ctor + sl))(cmd, &tag, &src, (void *)(uintptr_t)j->obj[0], NULL, cont, NULL, 1, NULL);
    g_cont_free(cont);
    uint64_t v = 0, ev = 0; int32_t tg = 0, cnt = 0;
    int ok = sq((uint64_t)(uintptr_t)cmd, &v) && v == ct->vtable + sl && sread((uint64_t)(uintptr_t)cmd + 0x24, &tg, 4) && tg == j->player_tag &&
             sq((uint64_t)(uintptr_t)cmd + 0x38, &ev) && ev == df->cont_vt + sl && sread((uint64_t)(uintptr_t)cmd + 0x38 + 0x2c, &cnt, 4) && cnt == 1;
    if (!ok) snprintf(j->reason, sizeof j->reason, "the constructor built an unexpected payload");
    return ok;
}

static int g_fresh(const cmd_type *ct, char *cmd) {
    uint64_t d = 1; int32_t n = 1;
    if (ct->spec->ctor == GCTOR_AIR_DEPLOY) { /* the factory leaves the entry at +0x38 unbuilt (the constructor copies one
                                               * in); its own defaults: +0x78 0, +0x80 0, the window flag +0xa0 1 */
        uint8_t b78 = 9, ba0 = 9;
        return gcmd_deploy()->ok && sread((uint64_t)(uintptr_t)cmd + 0x78, &b78, 1) && b78 == 0 && sq((uint64_t)(uintptr_t)cmd + 0x80, &d) &&
               d == 0 && sread((uint64_t)(uintptr_t)cmd + 0xa0, &ba0, 1) && ba0 == 1;
    }
    if (ct->spec->ctor == GCTOR_FLEET)
        return sq((uint64_t)(uintptr_t)cmd + ct->spec->f[1].off, &d) && d == 0 && sread((uint64_t)(uintptr_t)cmd + ct->spec->f[1].count_off, &n, 4) && n == 0;
    return gcmd_tmpl()->ok && sq((uint64_t)(uintptr_t)cmd + 0x28, &d) && d == gcmd_tmpl()->data_vt + (uint64_t)g_slide;
}

static int g_build(job2_t *j, const cmd_type *ct, char *cmd, void *objp, uint64_t nullref) {
    if (ct->spec->ctor == GCTOR_FLEET) return g_build_fleet(j, ct, cmd);
    if (ct->spec->ctor == GCTOR_AIR_DEPLOY) return g_build_deploy(j, ct, cmd);
    return g_build_tmpl(j, ct, cmd, objp, nullref);
}

/* navy.new_fleet's read-back: each named task force of the player's own and its fleet's handle (a new fleet = a new
 * handle after the post) */
typedef struct { int refs, ok, n; char reason[160]; uint64_t obj[32], fleet[32]; dispatch_semaphore_t done; } jobf_t;
static void jobf_release(jobf_t *j) { if (__atomic_sub_fetch(&j->refs, 1, __ATOMIC_ACQ_REL) == 0) { dispatch_release(j->done); free(j); } }
static void run_jobf(void *ctx) {
    jobf_t *j = (jobf_t *)ctx;
    const gcmd_fleet_facts *ff = gcmd_fleet();
    uint64_t gs = 0, vt = 0; int32_t tag = 0;
    const cmd_type *ct = stage2_find(&g_t.st2, "navy.new_fleet");
    if (!ff->ok || !ct || !ct->vt_obj) snprintf(j->reason, sizeof j->reason, "the task force facts were not found on this build");
    else if (!g_gs_glob || !sq(g_gs_glob + (uint64_t)g_slide, &gs) || !plausible(gs) || !sread(gs + g_t.st2.common.player_tag_off, &tag, 4) || tag <= 0)
        snprintf(j->reason, sizeof j->reason, "no player country");
    else {
        j->ok = 1;
        for (int i = 0; i < j->n && j->ok; i++) {
            int32_t owner = 0;
            if (!plausible(j->obj[i]) || !sq(j->obj[i], &vt) || vt != ct->vt_obj + (uint64_t)g_slide || !sread(j->obj[i] + ff->owner_off, &owner, 4) ||
                owner != tag || !sq(j->obj[i] + ff->fleet_off, &j->fleet[i])) {
                j->ok = 0; snprintf(j->reason, sizeof j->reason, "0x%llx is not a task force of the player's own", (unsigned long long)j->obj[i]);
            }
        }
    }
    dispatch_semaphore_signal(j->done);
    jobf_release(j);
}
static int g_fleet_read(const char *cmd, const char *objs, char *out, size_t n) {
    jobf_t *j = (jobf_t *)calloc(1, sizeof *j);
    if (!j) return 0;
    j->n = parse_list_u64(objs, j->obj, 32);
    if (j->n <= 0) { free(j); snprintf(out, n, "\"reason\":\"objs: 1..32 task force addresses\""); return 0; }
    j->refs = 2; j->done = dispatch_semaphore_create(0);
    long long t0 = mono_us();
    dispatch_async_f(dispatch_get_main_queue(), j, run_jobf);
    if (dispatch_semaphore_wait(j->done, dispatch_time(DISPATCH_TIME_NOW, 1500 * NSEC_PER_MSEC))) {
        snprintf(out, n, "\"reason\":\"the main thread did not run the read within 1.5 s\""); jobf_release(j); return 0;
    }
    int ok = j->ok;
    if (!ok) snprintf(out, n, "\"reason\":\"%s\"", j->reason);
    else {
        size_t at = (size_t)snprintf(out, n, "\"cmd\":\"%s\",\"field\":\"+0x%x\",\"fleets\":[", cmd, gcmd_fleet()->fleet_off);
        for (int i = 0; i < j->n && at < n; i++) at += (size_t)snprintf(out + at, n - at, "%s\"0x%llx\"", i ? "," : "", (unsigned long long)j->fleet[i]);
        if (at < n) snprintf(out + at, n - at, "],\"read_ms\":%.2f", (mono_us() - t0) / 1000.0);
    }
    logj("\"event\":\"typed_read\",\"cmd\":\"%s\",\"ok\":%s,\"n\":%d,\"ms\":%.2f", cmd, ok ? "true" : "false", j->n, (mono_us() - t0) / 1000.0);
    jobf_release(j);
    return ok;
}
