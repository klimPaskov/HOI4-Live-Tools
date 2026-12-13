/* HOI4 Live Tools in-process module: the player's decisions without the decisions view (see decisions.h). */
#include "decisions.h"
#include "gcmds.h"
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

int scan_decisions(const scan_image *im, uint64_t select_vtable, uint32_t valid_slot, dec_facts *f) {
    memset(f, 0, sizeof *f);
    scan_cap c;
    if (!scan_class_vtable(im, "9CDecision", &c)) { snprintf(f->evidence, sizeof f->evidence, "CDecision vtable: %s", c.evidence); return 0; }
    f->vt_decision = c.value;
    if (!scan_class_vtable(im, "17CDecisionInstance", &c)) { snprintf(f->evidence, sizeof f->evidence, "CDecisionInstance vtable: %s", c.evidence); return 0; }
    f->vt_instance = c.value;
    if (!scan_class_vtable(im, "17CDecisionCooldown", &c)) { snprintf(f->evidence, sizeof f->evidence, "CDecisionCooldown vtable: %s", c.evidence); return 0; }
    f->vt_cooldown = c.value;
    if (!scan_class_vtable(im, "15CDecisionStatus", &c)) { snprintf(f->evidence, sizeof f->evidence, "CDecisionStatus vtable: %s", c.evidence); return 0; }
    f->vt_status = c.value;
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
    f->ok = 1;
    snprintf(f->evidence, sizeof f->evidence, "db 0x%llx +0x%x, available 0x%llx, status +0x%x (taken +0x%x, lists +0x%x +0x%x), key +0x%x, cooldown +0x%x",
             (unsigned long long)f->db_inst, f->arr_off, (unsigned long long)f->is_available, f->status_off, f->taken_off,
             f->list_off[0], f->list_off[1], f->key_off, f->cd_days_off);
    return 1;
}
