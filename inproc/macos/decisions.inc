/* The player's decisions without the decisions view (included by module.c; facts from core/decisions.c).
 *
 * ONE main-thread job: the decisions the player's panel lists: the country's own allowed list (the decisions whose
 * `allowed` passed for it, the list the panel and the command's authorisation walk; never the whole database), each kept
 * when the panel would show it (its category's and its own `visible` in the country's scope, or it is in effect, running
 * or cooling down), each with the game's own "can do" of CSelectDecisionCommand
 * (a command the game's factory built, filled as the decisions.take row fills it, never posted, freed by its own
 * destructor), and the country's decision status: in effect (the status's first list), running (a CDecisionInstance
 * naming it) and cooldown (a CDecisionCooldown naming it, with its int). Pure reads and the game's own checks; nothing is
 * posted or written. */
typedef unsigned char (*dec_avail_fn)(void *decision, const int32_t *tag);
#define DEC_MAX 1024 /* more rows than this is an explicit error, never a truncated list */
#define DEC_DB_MAX 20000
typedef struct {
    int refs, ok, n, total, unavailable, hidden, allowed; int32_t tag;
    uint64_t p[DEC_MAX]; unsigned char enabled[DEC_MAX], taken[DEC_MAX], running[DEC_MAX]; int32_t cooldown[DEC_MAX];
    char key[DEC_MAX][96];
    char reason[200]; double main_ms;
    dispatch_semaphore_t done;
} decj_t;
static void decj_release(decj_t *j) { if (__atomic_sub_fetch(&j->refs, 1, __ATOMIC_ACQ_REL) == 0) { dispatch_release(j->done); free(j); } }

/* the status's object list at off (CPdxArray: data, count at +0xc): the entry naming decision d of exact class vt */
static int dec_in_list(uint64_t status, uint32_t off, uint64_t vt, uint64_t d, int32_t *val) {
    uint64_t data = 0; int32_t cnt = 0; const dec_facts *f = &g_t.dec;
    uint32_t decision_off = vt == f->vt_instance + (uint64_t)g_slide ? f->instance_dec_off : f->item_dec_off;
    if (!sq(status + off, &data) || !sread(status + off + 0xc, &cnt, 4) || cnt < 0 || cnt > 4096) return 0;
    for (int32_t i = 0; i < cnt; i++) {
        uint64_t e = 0, evt = 0, ed = 0;
        if (!sq(data + 8 * (uint64_t)i, &e) || !sq(e, &evt) || evt != vt || !sq(e + decision_off, &ed)) continue;
        if (ed == d) { if (val) sread(e + f->cd_days_off, val, 4); return 1; }
    }
    return 0;
}

static void run_decisions(void *ctx) {
    decj_t *j = (decj_t *)ctx;
    long long t0 = mono_us();
    const dec_facts *f = &g_t.dec;
    const stage2_common *c = &g_t.st2.common;
    const cmd_type *ct = stage2_find(&g_t.st2, "decisions.take");
    uint64_t sl = (uint64_t)g_slide, gs = 0, vp = 0, db = 0, data = 0, status = 0, fc = g_t.st2.diplo.country_of + sl;
    int32_t cnt = 0;
    void *pc = NULL; char *cmd = NULL;
    if (killed()) snprintf(j->reason, sizeof j->reason, "kill switch");
    else if (!f->ok) snprintf(j->reason, sizeof j->reason, "the decisions read is unresolved on this build: %.150s", f->evidence);
    else if (!ct || !ct->ok || ct->spec->nf < 2) snprintf(j->reason, sizeof j->reason, "the decisions.take row is off on this build");
    else if (!code_ptr(f->is_available + sl) || !code_ptr(ct->factory + sl) || !country_lookup_ok(fc))
        snprintf(j->reason, sizeof j->reason, "the decision functions are not game code");
    else if (!g_gs_glob || !sq(g_gs_glob + sl, &gs) || !sq(gs, &vp) || vp != g_vt_gs || !c->ok ||
             !sread(gs + c->player_tag_off, &j->tag, 4) || j->tag <= 0 || !(pc = country_for_tag(fc, j->tag)))
        snprintf(j->reason, sizeof j->reason, "no loaded game with a player country");
    else if (!sq((uint64_t)(uintptr_t)pc + f->status_off, &status) || !sq(status, &vp) || vp != f->vt_status + sl)
        snprintf(j->reason, sizeof j->reason, "the player's decision status is not a CDecisionStatus");
    else if (!sq(f->db_inst + sl, &db) || !plausible(db) || !sread(db + f->arr_off + 0xc, &cnt, 4) || cnt < 1 || cnt > DEC_DB_MAX ||
             !sq(status + f->allowed_off, &data) || !sread(status + f->allowed_off + 0xc, &j->allowed, 4) || j->allowed < 0 ||
             j->allowed > DEC_DB_MAX)
        snprintf(j->reason, sizeof j->reason, "the decision database or the country's allowed list is not loaded");
    else if (!code_ptr(f->visible_fn + sl))
        snprintf(j->reason, sizeof j->reason, "the decision functions are not game code");
    else if (!(cmd = (char *)((factory_fn)(uintptr_t)(ct->factory + sl))()) || !sq((uint64_t)(uintptr_t)cmd, &vp) || vp != ct->vtable + sl)
        snprintf(j->reason, sizeof j->reason, "the factory built an unexpected object");
    else {
        /* the command as the decisions.take row fills it: the player's tag, then one decision after the other */
        *(int32_t *)(cmd + ct->spec->f[0].off) = j->tag;
        void **vt = *(void ***)cmd;
        j->total = cnt - 1;
        for (int32_t i = 0; i < j->allowed; i++) {
            uint64_t d = 0, dv = 0;
            if (!sq(data + 8 * (uint64_t)i, &d) || !sq(d, &dv) || dv != f->vt_decision + sl) continue;
            unsigned char taken = 0, running = 0; int32_t cd = -1;
            { uint64_t td = 0; int32_t tc = 0;
              if (sq(status + f->taken_off, &td) && sread(status + f->taken_off + 0xc, &tc, 4) && tc >= 0 && tc <= 4096)
                  for (int32_t q = 0; q < tc; q++) { uint64_t e = 0; if (sq(td + 8 * (uint64_t)q, &e) && e == d) { taken = 1; break; } } }
            running = f->timed_off ? dec_in_list(status, f->timed_off, f->vt_instance + sl, d, NULL) :
                      (unsigned char)(dec_in_list(status, f->list_off[0], f->vt_instance + sl, d, NULL) ||
                                      dec_in_list(status, f->list_off[1], f->vt_instance + sl, d, NULL));
            if (!dec_in_list(status, f->list_off[0], f->vt_cooldown + sl, d, &cd)) dec_in_list(status, f->list_off[1], f->vt_cooldown + sl, d, &cd);
            int visible = ((dec_avail_fn)(uintptr_t)(f->visible_fn + sl))((void *)(uintptr_t)d, &j->tag) ? 1 : 0;
            if (!visible && !taken && !running && cd < 0) { j->hidden++; continue; }
            if (j->n >= DEC_MAX) { j->n = 0; snprintf(j->reason, sizeof j->reason, "the panel would list more than %d decisions: refused, not truncated", DEC_MAX); break; }
            if (!((dec_avail_fn)(uintptr_t)(f->is_available + sl))((void *)(uintptr_t)d, &j->tag)) j->unavailable++;
            int k = j->n;
            *(uint64_t *)(cmd + ct->spec->f[1].off) = d;
            j->p[k] = d;
            j->enabled[k] = visible && ((valid_fn2)vt[c->valid_slot / 8])(cmd, 0) ? 1 : 0; /* the game's own "can do" */
            j->taken[k] = taken; j->running[k] = running; j->cooldown[k] = cd;
            if (!read_string(d + f->key_off, j->key[k], sizeof j->key[k])) j->key[k][0] = 0;
            j->n++;
        }
        ((delete_fn2)vt[c->delete_slot / 8])(cmd);
        j->ok = !j->reason[0];
    }
    j->main_ms = (mono_us() - t0) / 1000.0;
    dispatch_semaphore_signal(j->done);
    decj_release(j);
}

static int dec_key_ok(const char *s) {
    if (!*s) return 0;
    for (; *s; s++) if (!isalnum((unsigned char)*s) && *s != '_' && *s != '-' && *s != '.') return 0;
    return 1;
}

static int be_decisions(char *out, size_t n) {
    decj_t *j = (decj_t *)calloc(1, sizeof *j);
    if (!j) return 0;
    j->refs = 2; j->done = dispatch_semaphore_create(0);
    long long t0 = mono_us();
    mj_async(j, run_decisions);
    if (dispatch_semaphore_wait(j->done, dispatch_time(DISPATCH_TIME_NOW, 1500 * NSEC_PER_MSEC))) {
        snprintf(out, n, "\"reason\":\"the main thread did not run the read within 1.5 s\"");
        decj_release(j); return 0;
    }
    int ok = j->ok;
    if (ok) {
        size_t w = (size_t)snprintf(out, n, "\"player_tag_id\":%d,\"database\":%d,\"allowed\":%d,\"hidden\":%d,\"unavailable\":%d,\"truncated\":false,\"decisions\":[",
                                    j->tag, j->total, j->allowed, j->hidden, j->unavailable);
        int first = 1, i = 0;
        for (; i < j->n && w + 256 < n; i++) {
            if (!dec_key_ok(j->key[i])) continue;
            w += (size_t)snprintf(out + w, n - w, "%s{\"p\":\"0x%llx\",\"key\":\"%s\",\"enabled\":%s,\"taken\":%s,\"running\":%s,\"cooldown\":%d}",
                                  first ? "" : ",", (unsigned long long)j->p[i], j->key[i], j->enabled[i] ? "true" : "false",
                                  j->taken[i] ? "true" : "false", j->running[i] ? "true" : "false", (int)j->cooldown[i]);
            first = 0;
        }
        if (i < j->n || w + 64 >= n) { /* the answer does not fit: an explicit error, never a cut list */
            ok = 0; snprintf(out, n, "\"reason\":\"the answer would exceed the reply buffer (%d rows): refused, not truncated\"", j->n);
        } else snprintf(out + w, n - w, "],\"main_ms\":%.2f,\"read_ms\":%.2f", j->main_ms, (mono_us() - t0) / 1000.0);
    } else snprintf(out, n, "\"reason\":\"%s\"", j->reason);
    logj("\"event\":\"decisions_read\",\"ok\":%s,\"n\":%d,\"allowed\":%d,\"hidden\":%d,\"main_ms\":%.2f,\"ms\":%.2f", ok ? "true" : "false", j->n,
         j->allowed, j->hidden, j->main_ms,
         (mono_us() - t0) / 1000.0);
    decj_release(j);
    return ok;
}

/* The take's gate (decisions.take, on the main thread inside the post job): the decision is in the player's allowed list
 * and the panel would show it (visible in the country's scope). The select-decision command's own "can do" checks
 * neither, so without this a take could post a decision another country's panel lists. 1 = passes; else why. */
static int dec_take_gate(uint64_t d, int32_t tag, char *why, size_t n) {
    const dec_facts *f = &g_t.dec;
    uint64_t sl = (uint64_t)g_slide, fc = g_t.st2.diplo.country_of + sl, status = 0, vp = 0, data = 0;
    int32_t cnt = 0;
    void *pc = NULL;
    if (!f->ok || !country_lookup_ok(fc) || !code_ptr(f->visible_fn + sl)) { snprintf(why, n, "the decisions filter is unresolved on this build: refused"); return 0; }
    if (tag <= 0 || !(pc = country_for_tag(fc, tag)) || !sq((uint64_t)(uintptr_t)pc + f->status_off, &status) ||
        !sq(status, &vp) || vp != f->vt_status + sl || !sq(status + f->allowed_off, &data) ||
        !sread(status + f->allowed_off + 0xc, &cnt, 4) || cnt < 0 || cnt > DEC_DB_MAX) {
        snprintf(why, n, "the player's allowed decisions are unreadable: refused"); return 0;
    }
    int in = 0;
    for (int32_t i = 0; i < cnt && !in; i++) { uint64_t e = 0; if (sq(data + 8 * (uint64_t)i, &e) && e == d) in = 1; }
    if (!in) { snprintf(why, n, "the decision is not allowed for the player's country (not in its allowed list): refused"); return 0; }
    if (!((dec_avail_fn)(uintptr_t)(f->visible_fn + sl))((void *)(uintptr_t)d, &tag)) {
        snprintf(why, n, "the decision is not visible to the player's country (its panel does not show it): refused"); return 0;
    }
    return 1;
}
