/* HOI4 Live Tools in-process module: the player's decisions without the decisions view (see decisions.h). */
#include "decisions.h"
#include "gcmds.h"
#include "cmd.h"
#include <stdio.h>
#include <string.h>

static uint32_t d_rd32(const uint8_t *p) { uint32_t v; memcpy(&v, p, 4); return v; }
static int d_in_text(const scan_image *im, uint64_t a) { return a >= im->text_addr && a < im->text_addr + im->text_size; }
static uint64_t d_call(uint64_t at, const uint8_t *b) { /* b[0] == 0xe8 at address at */
    return at + 5 + (int64_t)(int32_t)d_rd32(b + 1);
}
/* a RIP-relative lea r64 at b (48/4c 8d modrm 05-form): its target, else 0 */
static uint64_t d_lea(const uint8_t *b, uint64_t at) {
    if ((b[0] != 0x48 && b[0] != 0x4c) || b[1] != 0x8d || (b[2] & 0xc7) != 0x05) return 0;
    return at + 7 + (int64_t)(int32_t)d_rd32(b + 3);
}
static int d_str_is(const scan_image *im, uint64_t a, const char *s) {
    size_t n = strlen(s);
    const uint8_t *p = a >= im->cstr_addr && a + n + 1 <= im->cstr_addr + im->cstr_size ? scan_ptr(im, a, n + 1) : NULL;
    return p && !memcmp(p, s, n);
}

static int d_str_eq(const scan_image *im, uint64_t a, const char *s) {
    size_t n = strlen(s);
    const uint8_t *p = a >= im->cstr_addr && a + n + 1 <= im->cstr_addr + im->cstr_size ? scan_ptr(im, a, n + 1) : NULL;
    return p && !memcmp(p, s, n) && p[n] == 0;
}

/* 9926 inlines the status and allowed-list getters, and constructs the visibility
 * scope inside the tag wrapper. Match the command, both writers and that wrapper
 * independently. The database reference goes through a GOT slot. */
static int d_9926(const scan_image *im, uint64_t vt, uint32_t slot, dec_facts *f) {
    uint64_t valid, auth, read, sw, cw, tw;
    if (!vt || slot != 0x50 || !scan_q(im, vt + slot, &valid) || !scan_q(im, vt + 0xa8, &auth) ||
        !scan_q(im, vt + 0xc0, &read) || !scan_q(im, f->vt_status + 0x18, &sw) ||
        !scan_q(im, f->vt_cooldown + 0x18, &cw) || !scan_q(im, f->vt_instance + 0x10, &tw)) return 0;
    const uint8_t *v = scan_ptr(im, valid, 0x330), *a = scan_ptr(im, auth, 0xb0), *r = scan_ptr(im, read, 0x240);
    uint32_t x[4], y[4];
    if (!v || !a || !r || !cmd_pmatch(v + 0x14c, 14, "48 8b 7b 28 4c 89 fe e8 D 84 c0", x, 1) ||
        !cmd_pmatch(v + 0x316, 22, "48 8b b8 D 4c 89 f6 ba 01 00 00 00 e8 D 84 c0", y, 2)) return 0;
    f->is_available = d_call(valid + 0x153, v + 0x153);
    const uint8_t *av = scan_ptr(im, f->is_available, 0x90);
    if (!av || !d_str_eq(im, d_lea(av + 0x86, f->is_available + 0x86), "is_available")) return 0;
    f->status_off = y[0];
    if (!cmd_pmatch(a + 0x85, 31, "48 8b 91 D 8b 4a B 85 c9 7e 2b 48 8b 7a B 31 d2 0f 1f 80 00 00 00 00 48 39 34 d7", x, 3) ||
        x[0] != f->status_off || x[1] != x[2] + 12) return 0;
    f->allowed_off = x[2]; f->allowed_slot = 0xa8;

    if (!cmd_pmatch(r + 0x209, 10, "48 8b 05 D 4c 8b 38", x, 1) ||
        !cmd_pmatch(r + 0x232, 14, "4c 89 ff 89 c6 e8 D 48 89 43 28", y, 1) ||
        !scan_q(im, read + 0x210 + (int32_t)x[0], &f->db_inst) || f->db_inst != 0x1046e1f40) return 0;
    uint64_t find = d_call(read + 0x237, r + 0x237);
    const uint8_t *db = scan_ptr(im, find, 0xf0);
    if (!db || !cmd_pmatch(db + 0x1a, 3, "8b 47 B", x, 1) ||
        !cmd_pmatch(db + 0xe3, 12, "48 8b 53 B 48 0f 4e c1 48 8b 04 c2", y, 1) || x[0] != y[0] + 12) return 0;
    f->arr_off = y[0];

    /* Two cooldown vectors, then the timed decisions. The latter implement a
     * second interface, so their decision pointer follows two vtable pointers. */
    const uint8_t *s = scan_ptr(im, sw, 0x360), *c = scan_ptr(im, cw, 48), *t = scan_ptr(im, tw, 48);
    if (!s || !c || !t || !cmd_pmatch(s + 0x17, 4, "83 7f B 00", x, 1) || x[0] <= 12) return 0;
    f->taken_off = x[0] - 12;
    for (unsigned i = 0; i < 2; i++) {
        if (!cmd_pmatch(s + 0x2bd + i * 0x40, 17, "49 8b 46 B 4a 8b 3c e0 48 8b 07 48 89 de ff 50 10", x, 1)) return 0;
        f->list_off[i] = x[0];
    }
    if (!cmd_pmatch(s + 0x33d, 31, "49 8b 86 D 4a 8b 04 e0 48 8d 78 08 48 85 c0 48 0f 44 f8 48 8b 07 48 89 de ff 50 10", x, 1)) return 0;
    f->timed_off = x[0];
    const char *key = "ba D 48 03 57 B 48 89 f7 be 86 2b 00 00 31 c9 e8 D 41 8b 56 B";
    if (!cmd_pmatch(c + 13, 28, key, x, 4) || !cmd_pmatch(t + 17, 28, key, y, 4) ||
        x[0] != y[0] || x[1] != 8 || y[1] != 16 || x[3] != 16 || y[3] != 24) return 0;
    f->key_off = x[0]; f->item_dec_off = x[1]; f->instance_dec_off = y[1]; f->cd_days_off = x[3];

    /* The wrapper takes (decision, &tag), copies *tag into a local scope,
     * calls should_show, destroys the scope and returns the saved result. */
    f->visible_fn = 0x102061140;
    const uint8_t *w = scan_ptr(im, f->visible_fn, 0x181);
    if (!w || memcmp(w + 0x12, "\x49\x89\xf6\x48\x89\xfb", 6) ||
        !cmd_pmatch(w + 0x10f, 26, "41 8b 06 89 85 30 ff ff ff 48 8d b5 28 ff ff ff 48 89 df e8 D 89 c3", x, 1) ||
        memcmp(w + 0x16f, "\x89\xd8", 2) || w[0x180] != 0xc3) return 0;
    uint64_t show = d_call(f->visible_fn + 0x122, w + 0x122);
    const uint8_t *sb = scan_ptr(im, show, 0x90);
    return sb && d_str_eq(im, d_lea(sb + 0x89, show + 0x89), "should_show") &&
           f->status_off == 0xd28 && f->arr_off == 0x28 && f->allowed_off == 0x10 && f->taken_off == 0x40 &&
           f->list_off[0] == 0x58 && f->list_off[1] == 0x70 && f->timed_off == 0xa0 && f->key_off == 0x108;
}

int scan_decisions(const scan_image *im, uint64_t select_vtable, uint32_t valid_slot, dec_facts *f) {
    memset(f, 0, sizeof *f);
    scan_cap c;
    if (!scan_class_vtable(im, "9CDecision", &c)) { snprintf(f->evidence, sizeof f->evidence, "CDecision vtable: %s", c.evidence); return 0; }
    f->vt_decision = c.value;
    int optimized = !strcmp(im->uuid, "159A46AC-9085-3693-BBFF-51198B03538C");
    if (!scan_class_vtable(im, optimized ? "14CTimedDecision" : "17CDecisionInstance", &c)) { snprintf(f->evidence, sizeof f->evidence, "CDecisionInstance vtable: %s", c.evidence); return 0; }
    f->vt_instance = c.value;
    if (!scan_class_vtable(im, "17CDecisionCooldown", &c)) { snprintf(f->evidence, sizeof f->evidence, "CDecisionCooldown vtable: %s", c.evidence); return 0; }
    f->vt_cooldown = c.value;
    if (!scan_class_vtable(im, "15CDecisionStatus", &c)) { snprintf(f->evidence, sizeof f->evidence, "CDecisionStatus vtable: %s", c.evidence); return 0; }
    f->vt_status = c.value;
    if (optimized) {
        if (!d_9926(im, select_vtable, valid_slot, f)) {
            snprintf(f->evidence, sizeof f->evidence, "9926 decision command, writer or visibility signature mismatch");
            return 0;
        }
        goto resolved;
    }
    f->db_inst = gcmds_symbol(im, "__ZN17TGameItemDatabaseI17CDecisionDatabaseE10_pInstanceE");
    if (!f->db_inst) { snprintf(f->evidence, sizeof f->evidence, "the decision database's instance symbol is absent"); return 0; }

    /* the command's "can do": the availability function (opens "is_available") and the country's status getter */
    uint64_t valid = 0;
    if (!select_vtable || !valid_slot || !scan_q(im, select_vtable + valid_slot, &valid) || !d_in_text(im, valid)) {
        snprintf(f->evidence, sizeof f->evidence, "the select-decision command's can-do is unresolved"); return 0;
    }
    const uint8_t *vb = scan_ptr(im, valid, 0x200);
    unsigned n_av = 0, n_get = 0; uint32_t get_off = 0;
    for (uint64_t i = 0; vb && i + 5 <= 0x200; i++) {
        if (vb[i] != 0xe8) continue;
        uint64_t t = d_call(valid + i, vb + i);
        const uint8_t *tb = d_in_text(im, t) ? scan_ptr(im, t, 0x40) : NULL;
        if (!tb) continue;
        /* getter: push rbp; mov rbp,rsp; mov rax,[rdi+D32]; pop rbp; ret */
        if (tb[0] == 0x55 && tb[1] == 0x48 && tb[2] == 0x89 && tb[3] == 0xe5 && tb[4] == 0x48 && tb[5] == 0x8b && tb[6] == 0x87 &&
            tb[11] == 0x5d && tb[12] == 0xc3) {
            uint32_t o = d_rd32(tb + 7);
            if (!n_get || o != get_off) { n_get++; get_off = o; }
        }
        if (t == f->is_available) continue;
        for (int k = 0; k + 7 <= 0x40; k++) {
            uint64_t s = d_lea(tb + k, t + k);
            if (s && d_str_eq(im, s, "is_available")) { f->is_available = t; n_av++; break; }
        }
    }
    if (n_av != 1 || n_get != 1 || get_off >= 0x4000) {
        snprintf(f->evidence, sizeof f->evidence, "can-do 0x%llx: %u availability functions, %u status getters (1 each wanted)",
                 (unsigned long long)valid, n_av, n_get); return 0;
    }
    f->status_off = get_off;

    /* the database array: the deserializer among the command's slots calls FindInArray<CDecision>(array, id), which
     * asserts "( Array.GetSize() > 0 )", reads the count at C and the data at D, with D + 0xc == C */
    unsigned n_arr = 0;
    for (uint32_t slot = 0x58; slot <= 0xe8 && n_arr == 0; slot += 8) {
        uint64_t fn = 0;
        if (slot == valid_slot || !scan_q(im, select_vtable + slot, &fn) || !d_in_text(im, fn)) continue;
        const uint8_t *fb = scan_ptr(im, fn, 0x180);
        for (uint64_t i = 0; fb && i + 5 <= 0x180; i++) {
            if (fb[i] != 0xe8) continue;
            uint64_t t = d_call(fn + i, fb + i);
            const uint8_t *tb = d_in_text(im, t) ? scan_ptr(im, t, 0x90) : NULL;
            if (!tb) continue;
            int asserted = 0; uint32_t cnt = 0, dat = 0;
            for (int k = 0; k + 7 <= 0x90; k++) {
                uint64_t s = d_lea(tb + k, t + k);
                if (s && d_str_is(im, s, "( Array.GetSize() > 0 )")) asserted = 1;
                if (!cnt && tb[k] == 0x8b && tb[k + 1] == 0x47 && tb[k + 2] < 0x80) cnt = tb[k + 2];
                if (cnt && !dat && tb[k] == 0x48 && tb[k + 1] == 0x8b && (tb[k + 2] & 0xc0) == 0x40 && (tb[k + 2] & 7) != 4 &&
                    (uint32_t)tb[k + 3] + 0xc == cnt) dat = tb[k + 3];
            }
            if (asserted && cnt && dat) { f->arr_off = dat; n_arr++; break; }
        }
    }
    if (n_arr != 1) { snprintf(f->evidence, sizeof f->evidence, "the database array: no FindInArray<CDecision> call among the command's slots"); return 0; }

    /* the status writer (vtable +0x18): starts by testing the first array's count (cmp dword [rdi+C],0); then the two
     * object lists: mov rax,[r14+D]; mov rsi,[rax+r12*8] (in this order) */
    uint64_t sw = 0;
    const uint8_t *sb = scan_q(im, f->vt_status + 0x18, &sw) && d_in_text(im, sw) ? scan_ptr(im, sw, 0x200) : NULL;
    unsigned nl = 0;
    for (int k = 0; sb && k + 8 <= 0x200; k++) {
        if (!f->taken_off && k < 0x30 && sb[k] == 0x83 && sb[k + 1] == 0x7f && sb[k + 3] == 0x00 && sb[k + 2] >= 0xc) f->taken_off = sb[k + 2] - 0xc;
        if (f->taken_off && nl < 2 && sb[k] == 0x49 && sb[k + 1] == 0x8b && sb[k + 2] == 0x46 && sb[k + 4] == 0x4a && sb[k + 5] == 0x8b &&
            sb[k + 6] == 0x34 && sb[k + 7] == 0xe0 && sb[k + 3] > f->taken_off)
            f->list_off[nl++] = sb[k + 3];
    }
    if (!f->taken_off || nl != 2) { snprintf(f->evidence, sizeof f->evidence, "status writer 0x%llx: first array %s, %u object lists (2 wanted)",
                                             (unsigned long long)sw, f->taken_off ? "found" : "absent", nl); return 0; }

    /* the cooldown writer (vtable +0x18): mov edx,KEY; add rdx,[rdi+P] (the decision's key); mov edx,[r14+I] (its int) */
    uint64_t cw = 0;
    const uint8_t *cb = scan_q(im, f->vt_cooldown + 0x18, &cw) && d_in_text(im, cw) ? scan_ptr(im, cw, 0x60) : NULL;
    for (int k = 0; cb && k + 9 <= 0x60; k++) {
        if (!f->key_off && cb[k] == 0xba && cb[k + 5] == 0x48 && cb[k + 6] == 0x03 && cb[k + 7] == 0x57 && d_rd32(cb + k + 1) < 0x1000) {
            f->key_off = d_rd32(cb + k + 1); f->item_dec_off = cb[k + 8];
        }
        if (f->key_off && !f->cd_days_off && cb[k] == 0x41 && cb[k + 1] == 0x8b && cb[k + 2] == 0x56 && cb[k + 3] > f->item_dec_off)
            f->cd_days_off = cb[k + 3];
    }
    if (!f->key_off || !f->item_dec_off || !f->cd_days_off) {
        snprintf(f->evidence, sizeof f->evidence, "cooldown writer 0x%llx: key %u, decision %u, days %u", (unsigned long long)cw,
                 f->key_off, f->item_dec_off, f->cd_days_off); return 0;
    }
    /* the allowed list: the command's authorisation slot gets the country's status (the getter above) and then the list
     * by a plain address getter (push rbp; mov rbp,rsp; lea rax,[rdi+X8]; pop rbp; ret); exactly one slot does */
    unsigned n_al = 0;
    for (uint32_t slot = 0x58; slot <= 0xe8; slot += 8) {
        uint64_t fn = 0;
        if (slot == valid_slot || !scan_q(im, select_vtable + slot, &fn) || !d_in_text(im, fn)) continue;
        const uint8_t *fb = scan_ptr(im, fn, 0x180);
        int got_status = 0;
        for (uint64_t i = 0; fb && i + 5 <= 0x180; i++) {
            if (fb[i] != 0xe8) continue;
            uint64_t t = d_call(fn + i, fb + i);
            const uint8_t *tb = d_in_text(im, t) ? scan_ptr(im, t, 0x10) : NULL;
            if (!tb || tb[0] != 0x55 || tb[1] != 0x48 || tb[2] != 0x89 || tb[3] != 0xe5) continue;
            if (tb[4] == 0x48 && tb[5] == 0x8b && tb[6] == 0x87 && tb[11] == 0x5d && tb[12] == 0xc3 && d_rd32(tb + 7) == f->status_off) {
                got_status = 1; continue;
            }
            if (got_status && tb[4] == 0x48 && tb[5] == 0x8d && tb[6] == 0x47 && tb[8] == 0x5d && tb[9] == 0xc3) {
                if (!n_al || f->allowed_off != tb[7]) n_al++;
                f->allowed_off = tb[7]; f->allowed_slot = slot; break;
            }
        }
    }
    if (n_al != 1 || f->allowed_off == f->taken_off) {
        snprintf(f->evidence, sizeof f->evidence, "the allowed list: %u authorisation slots read one (1 wanted)", n_al); return 0;
    }

    /* the visible test: in the availability function's code unit, the one small function whose only four calls are the
     * scope's constructor, its country setter (both as the availability function calls them), the "should_show" test and
     * the scope's destructor (also the availability function's) */
    uint64_t av_calls[16]; unsigned n_avc = 0;
    { const uint8_t *ab = scan_ptr(im, f->is_available, 0xf0);
      for (uint64_t i = 0; ab && i + 5 <= 0xf0 && n_avc < 16; i++)
          if (ab[i] == 0xe8) { uint64_t t = d_call(f->is_available + i, ab + i); if (d_in_text(im, t)) av_calls[n_avc++] = t; } }
    unsigned n_vis = 0;
    for (uint64_t a = (f->is_available - 0x8000) & ~0xfull; a < f->is_available + 0x8000; a += 0x10) {
        const uint8_t *b = scan_ptr(im, a, 0x70);
        if (!b || b[0] != 0x55 || b[1] != 0x48 || b[2] != 0x89 || b[3] != 0xe5) continue;
        uint64_t cl[5]; unsigned nc = 0; int end = 0;
        for (uint64_t i = 4; i + 5 <= 0x70 && !end; i++) {
            if (b[i] == 0xe8) { if (nc < 5) cl[nc] = d_call(a + i, b + i); nc++; i += 4; }
            else if (b[i] == 0xc3 && b[i - 1] == 0x5d) end = 1;
        }
        if (!end || nc != 4) continue;
        int in_av[4] = {0, 0, 0, 0};
        for (unsigned q = 0; q < 4; q++) for (unsigned r = 0; r < n_avc; r++) if (av_calls[r] == cl[q]) in_av[q] = 1;
        if (!in_av[0] || !in_av[1] || in_av[2] || !in_av[3]) continue;
        const uint8_t *sb2 = d_in_text(im, cl[2]) ? scan_ptr(im, cl[2], 0x40) : NULL;
        int shows = 0;
        for (int k = 0; sb2 && k + 7 <= 0x40; k++) { uint64_t s = d_lea(sb2 + k, cl[2] + k); if (s && d_str_eq(im, s, "should_show")) shows = 1; }
        if (shows) { n_vis++; f->visible_fn = a; }
    }
    if (n_vis != 1) { snprintf(f->evidence, sizeof f->evidence, "the visible test: %u candidates near 0x%llx (1 wanted)", n_vis,
                               (unsigned long long)f->is_available); return 0; }
    f->instance_dec_off = f->item_dec_off;
resolved:
    f->ok = 1;
    snprintf(f->evidence, sizeof f->evidence, "db 0x%llx +0x%x, available 0x%llx, visible 0x%llx, status +0x%x (allowed +0x%x by slot +0x%x, taken +0x%x, lists +0x%x +0x%x), key +0x%x, cooldown +0x%x",
             (unsigned long long)f->db_inst, f->arr_off, (unsigned long long)f->is_available, (unsigned long long)f->visible_fn,
             f->status_off, f->allowed_off, f->allowed_slot, f->taken_off, f->list_off[0], f->list_off[1], f->key_off, f->cd_days_off);
    return 1;
}
