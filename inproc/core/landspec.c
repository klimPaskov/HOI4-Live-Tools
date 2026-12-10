/* HOI4 Live Tools in-process module: read-backs of the `typed_land` family (see landspec.h). Seat T3, 10 Dec. */
#include "landspec.h"
#include "cmd.h"
#include <stdio.h>
#include <string.h>

static uint64_t rel(uint64_t next, uint32_t d) { return next + (uint64_t)(int64_t)(int32_t)d; }
static int in_text(const scan_image *im, uint64_t a) { return a >= im->text_addr && a < im->text_addr + im->text_size; }

/* the one place in [a, a+len) where pat matches; its offset, or -1 when none or several */
static long find1(const scan_image *im, uint64_t a, size_t len, const char *pat, uint32_t *caps, int maxcaps) {
    const uint8_t *b = a ? scan_ptr(im, a, len) : NULL;
    long first = -1; unsigned c = 0; uint32_t tmp[8];
    if (!b) return -1;
    for (size_t i = 0; i < len; i++)
        if (cmd_pmatch(b + i, len - i, pat, first < 0 ? caps : tmp, maxcaps)) { if (first < 0) first = (long)i; c++; }
    return c == 1 ? first : -1;
}

/* "mov rax,[r?+payload]; mov [r?+disp32],rax" (REX.W 8b /r then REX.W 89 /r, mod 10, no SIB, the same register):
 * exactly one such pair in the code */
int land_store_after_load(const uint8_t *code, size_t len, uint32_t payload_off, uint32_t *disp) {
    int found = 0;
    for (size_t i = 0; i + 11 <= len; i++) {
        const uint8_t *p = code + i;
        if ((p[0] & 0xf8) != 0x48 || p[1] != 0x8b || (p[2] >> 6) != 1 || (p[2] & 7) == 4 || p[3] != payload_off) continue;
        int reg = ((p[2] >> 3) & 7) | ((p[0] & 4) ? 8 : 0);
        const uint8_t *q = p + 4;
        if ((q[0] & 0xf8) != 0x48 || q[1] != 0x89 || (q[2] >> 6) != 2 || (q[2] & 7) == 4) continue;
        int reg2 = ((q[2] >> 3) & 7) | ((q[0] & 4) ? 8 : 0);
        if (reg2 != reg) continue;
        uint32_t d; memcpy(&d, q + 3, 4);
        if (found++) return 0;
        *disp = d;
    }
    return found == 1;
}

/* the country's list setter: "movsxd rax,[rdi+CNT]" first, then "mov rdi,[rbx+DATA]" with CNT = DATA + 0xc (a
 * CPdxArray: data, capacity, count) */
int land_list_setter(const uint8_t *code, size_t len, uint32_t *data_off, uint32_t *cnt_off) {
    uint32_t c[2];
    long a = -1, b = -1;
    for (size_t i = 0; i + 7 <= len && (a < 0 || b < 0); i++) {
        if (a < 0 && cmd_pmatch(code + i, len - i, "48 63 87 D", c, 2)) { a = (long)i; *cnt_off = c[0]; }
        else if (a >= 0 && b < 0 && cmd_pmatch(code + i, len - i, "48 8b bb D", c, 2)) { b = (long)i; *data_off = c[0]; }
    }
    return a >= 0 && b > a && *cnt_off == *data_off + 0xc && *data_off < 0x8000;
}

void scan_land_facts(const scan_image *im, uint64_t sc_exec, uint64_t tc_exec, uint64_t lt_exec, uint64_t tc_reader,
                     land_facts *o) {
    memset(o, 0, sizeof *o);
    uint32_t c[8];
    long k;
    uint64_t t2c_a = 0, t2c_b = 0;
    /* scorched: mov rdi,r14; call T2C; mov rsi,[r12+0x28]; movzx edx,byte [r12+0x30]; mov rdi,rax; call SET */
    if ((k = find1(im, sc_exec, 0x100, "4c 89 f7 e8 D 49 8b 74 24 28 41 0f b6 54 24 30 48 89 c7 e8 D", c, 8)) >= 0) {
        t2c_a = rel(sc_exec + (uint64_t)k + 8, c[0]);
        uint64_t set = rel(sc_exec + (uint64_t)k + 27, c[1]);
        const uint8_t *sb = in_text(im, set) ? scan_ptr(im, set, 0x40) : NULL;
        o->scorched_ok = in_text(im, t2c_a) && sb && land_list_setter(sb, 0x40, &o->sc_data_off, &o->sc_cnt_off);
    }
    /* country tactic: mov rdi,rbx; call T2C; mov r14,rax; then the payload's load and store into the country */
    if ((k = find1(im, tc_exec, 0x80, "48 89 df e8 D 49 89 c6", c, 8)) >= 0) t2c_b = rel(tc_exec + (uint64_t)k + 8, c[0]);
    const uint8_t *tb = tc_exec ? scan_ptr(im, tc_exec, 0x80) : NULL;
    int stored = tb && land_store_after_load(tb, 0x80, 0x28, &o->tactic_off) && o->tactic_off >= 8 && o->tactic_off < 0x8000;
    /* the tactic's name getter the same execution calls: mov rdi,[r15+0x28]; call NAME; NAME = lea rax,[rdi+N]; ret */
    if ((k = find1(im, tc_exec, 0x100, "49 8b 7f 28 e8 D", c, 8)) >= 0) {
        uint64_t nf = rel(tc_exec + (uint64_t)k + 9, c[0]);
        const uint8_t *nb = in_text(im, nf) ? scan_ptr(im, nf, 10) : NULL;
        if (nb && cmd_pmatch(nb, 10, "55 48 89 e5 48 8d 47 B 5d c3", c, 8)) o->name_off = c[0];
    }
    o->tactic_ok = stored && t2c_b && t2c_b == t2c_a && o->name_off;
    if (t2c_a && t2c_a == t2c_b) o->tag2country = t2c_a;
    if (!o->tag2country) o->scorched_ok = o->tactic_ok = 0;
    /* a general's tactic: the payload +0x30 into the resolved leader */
    const uint8_t *lb = lt_exec ? scan_ptr(im, lt_exec, 0x80) : NULL;
    o->leader_ok = lb && land_store_after_load(lb, 0x80, 0x30, &o->leader_tactic_off) && o->leader_tactic_off >= 8 &&
                   o->leader_tactic_off < 0x8000 && o->name_off;
    /* the tactic database through the reader: call DBGET; mov esi,[rbp-0xc]; mov rdi,rax; call BYINDEX; mov [rbx+0x28],rax */
    if ((k = find1(im, tc_reader, 0x80, "e8 D 8b 75 ?? 48 89 c7 e8 D 48 89 43 28", c, 8)) >= 0) {
        uint64_t get = rel(tc_reader + (uint64_t)k + 5, c[0]), byi = rel(tc_reader + (uint64_t)k + 16, c[1]);
        const uint8_t *gb = in_text(im, get) ? scan_ptr(im, get, 0x10) : NULL;
        const uint8_t *bb = in_text(im, byi) ? scan_ptr(im, byi, 0x14) : NULL;
        uint32_t g[2], b2[3];
        if (gb && bb && cmd_pmatch(gb, 0x10, "55 48 89 e5 41 56 53 48 8b 1d D", g, 2) &&
            cmd_pmatch(bb, 0x14, "55 48 89 e5 85 f6 78 ?? 39 77 B 7e ?? 48 8b 47 B", b2, 3)) {
            o->db_glob = rel(get + 14, g[0]); o->db_cnt_off = b2[0]; o->db_data_off = b2[1];
            o->db_ok = o->db_cnt_off == o->db_data_off + 0xc && o->name_off;
            /* the null tactic: the by-index lookup's out-of-range tail call (pop rbp; jmp NULLGET) is the lazily made
             * "nullCombatTactic" singleton (mov rbx,[rip+G]; test rbx,rbx): what the country holds with no preferred
             * tactic, and what clears it */
            long t = find1(im, byi, 0x30, "5d e9 D", c, 8);
            uint64_t ng = t >= 0 ? rel(byi + (uint64_t)t + 6, c[0]) : 0;
            long u = in_text(im, ng) ? find1(im, ng, 0x20, "48 8b 1d D 48 85 db", c, 8) : -1;
            if (o->db_ok && u >= 0) o->null_glob = rel(ng + (uint64_t)u + 7, c[0]);
        }
    }
    snprintf(o->evidence, sizeof o->evidence, "t2c 0x%llx/0x%llx scorched %d +0x%x/+0x%x tactic %d +0x%x name +0x%x leader %d +0x%x db %d",
             (unsigned long long)t2c_a, (unsigned long long)t2c_b, o->scorched_ok, o->sc_data_off, o->sc_cnt_off, o->tactic_ok,
             o->tactic_off, o->name_off, o->leader_ok, o->leader_tactic_off, o->db_ok);
}

/* seat T3, 10 Dec: the running abilities. Read from 1.20.1.0 (the same code in 1.19.4.1 and 1.20.0): the trigger's
 * execution 0x100219cb0 calls, per leader, "lea rdi,[rbp-0x48]; mov rsi,r13; call PER" (0x100219fb0); PER starts the
 * ability with "mov ecx,1; call START" (0x101238ec0, on the country). START appends to the country's list: "mov eax,
 * [r13+CAP]; mov r14d,[r13+CNT]; lea ebx,[r14+1]; cmp eax,r14d; jle; mov r12,[r13+DATA]" (CPdxArray: DATA, CAP =
 * DATA+8, CNT = DATA+0xc), then fills the new entry: "imul rbx,rax,0x58; mov [r12+rbx],r15" (the ability) ...
 * "mov [r12+rbx+0x10],rax" (the leader the trigger's scope names). Both shapes must hold. */
int land_ability_list(const uint8_t *code, size_t len, uint32_t *data_off, uint32_t *cnt_off) {
    uint32_t c[3];
    for (size_t i = 0; i + 30 <= len; i++) {
        if (!cmd_pmatch(code + i, len - i, "41 8b 85 D 45 8b b5 D 41 8d 5e 01 44 39 f0 7e ?? 4d 8b a5 D", c, 3)) continue;
        if (c[0] != c[2] + 8 || c[1] != c[2] + 0xc || c[2] >= 0x8000) return 0;
        for (size_t j = i + 30; j + 37 <= len && j < i + 0x300; j++)
            if (cmd_pmatch(code + j, len - j, "48 6b d8 58 4d 89 3c 1c", NULL, 0)) {
                for (size_t k = j + 8; k + 5 <= len && k < j + 40; k++)
                    if (cmd_pmatch(code + k, len - k, "49 89 44 1c 10", NULL, 0)) { *data_off = c[2]; *cnt_off = c[1]; return 1; }
                return 0;
            }
        return 0;
    }
    return 0;
}

void scan_land_abilities(const scan_image *im, uint64_t ab_exec, land_facts *o) {
    uint32_t c[2];
    long k;
    uint64_t per = 0, start = 0;
    o->ab_ok = 0;
    if (ab_exec && (k = find1(im, ab_exec, 0x200, "48 8d 7d b8 4c 89 ee e8 D", c, 2)) >= 0) per = rel(ab_exec + (uint64_t)k + 12, c[0]);
    if (in_text(im, per) && (k = find1(im, per, 0xd0, "b9 01 00 00 00 e8 D", c, 2)) >= 0) start = rel(per + (uint64_t)k + 10, c[0]);
    const uint8_t *b = in_text(im, start) ? scan_ptr(im, start, 0x600) : NULL;
    if (b) o->ab_ok = land_ability_list(b, 0x600, &o->ab_data_off, &o->ab_cnt_off);
    size_t at = strlen(o->evidence);
    if (at < sizeof o->evidence)
        snprintf(o->evidence + at, sizeof o->evidence - at, " abilities %d +0x%x", o->ab_ok, o->ab_data_off);
}
