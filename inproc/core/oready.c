/* HOI4 Live Tools in-process module: the game's own order readiness check (see oready.h). */
#include "oready.h"
#include "cmd.h"
#include <string.h>
#include <stdio.h>

static uint64_t o_rel(uint64_t a, uint32_t disp) { return a + 4 + (uint64_t)(int64_t)(int32_t)disp; }

/* 9926 inlines both capacity calculations. Match the define address, modifier
 * array and modifier key at each use to exactly one standalone country getter. */
static uint64_t cap_getter(const scan_image *im, uint64_t define, uint32_t array, uint32_t key, int wide) {
    uint64_t found = 0;
    for (size_t j = 0; j < im->nfstarts; j++) {
        uint64_t a = im->fstarts[j];
        const uint8_t *p = scan_ptr(im, a, 0xc0);
        uint32_t c[3];
        if (!p || !cmd_pmatch(p, 0xc0, "55 48 89 e5 41 57 41 56 41 54 53 48 8d 05 D 4c 8b b7 D 48 63 97 D", c, 3) ||
            o_rel(a + 14, c[0]) != define || c[1] != array || c[2] != array + 12) continue;
        if (!cmd_pmatch(p + 0x6c, 0x40, wide ? "41 81 3c 3e D 73" : "41 83 3c 3e B 73", c, 3) || c[0] != key) continue;
        if (!cmd_pmatch(p + (wide ? 0x90 : 0x8a), 0x30,
            "31 c0 48 b9 09 e1 d1 c6 11 6b f1 29 48 f7 e9 48 89 d0 48 c1 e8 3f 48 c1 ea 0e 01 d0 01 c3 89 d8 5b 41 5c 41 5e 41 5f 5d c3", c, 3)) continue;
        if (found) return 0;
        found = a;
    }
    return found;
}

static void inline_caps(const scan_image *im, const uint8_t *t, uint32_t assigned, oready_facts *f) {
    const char *join = "48 8b 47 B 48 63 40 B 48 85 c0 74 17 48 8d 0d D 48 8b 09 48 85 c9 74 0a 48 8b 09 8b 04 81 eb 02 31 c0 "
                       "48 8d 0d D 48 8b 09 48 8b 09 48 98 48 8b 1c c1 41 8b 45 B 83 f8 03 0f 85 ?? ?? ?? ?? 48 8d 05 D 4c 8b bb D 48 63 93 D";
    const char *bar = "48 8b 3f e8 D 89 c3 84 c0 0f 84 ?? ?? ?? ?? 49 8b 46 08 48 83 38 00 0f 84 ?? ?? ?? ?? 49 8b 0e 48 8d 05 D 4c 8b a1 D 48 63 91 D";
    uint32_t g[8] = {0}, b[4] = {0}, dk[1], pk[1], tmp[8];
    uint64_t x = 0, y = 0;
    for (uint64_t i = 0; t && i + 0xc0 <= im->text_size; i++) {
        if (t[i] != 0x48 || t[i+1] != 0x8b) continue;
        if (cmd_pmatch(t + i, 0xc0, join, x ? tmp : g, 8)) {
            if (x || !cmd_pmatch(t + i + 0xa5, 16, "41 83 3c 3f B 73", dk, 1)) return;
            x = im->text_addr + i;
        }
        if (cmd_pmatch(t + i, 0xc0, bar, y ? tmp : b, 4)) {
            if (y || !cmd_pmatch(t + i + 0x78, 16, "41 81 3c 3c D 73", pk, 1)) return;
            y = im->text_addr + i;
        }
    }
    if (!x || !y || !assigned || assigned >= 0x400 || g[4] != f->kind_off || g[6] != b[2] ||
        g[7] != g[6] + 12 || b[3] != g[7]) return;
    uint64_t map = o_rel(x + 16, g[2]), countries = o_rel(x + 41, g[3]);
    if (countries < im->data_lo || countries + 8 != map || map + 8 > im->data_hi) return;
    uint64_t div = o_rel(x + 73, g[5]), plan = o_rel(y + 38, b[1]), full = o_rel(y + 4, b[0]);
    const uint8_t *p = scan_ptr(im, full, 0xc0);
    uint32_t c[3];
    if (!p || !cmd_pmatch(p + 0xb0, 16, "48 8d 05 D 4c 8b b7 D", c, 3) ||
        o_rel(full + 0xb3, c[0]) != plan || c[1] != b[2]) return;
    f->div_cap = cap_getter(im, div, g[6], dk[0], 0);
    f->plan_cap = cap_getter(im, plan, b[2], pk[0], 1);
    f->plan_full = full; f->group_off = g[0]; f->tag_off = g[1]; f->assigned_off = assigned;
    /* No country_of call on this build. The module reads the two verified tables. */
    f->caps_ok = f->div_cap && f->plan_cap;
    snprintf(f->cap_evidence, sizeof f->cap_evidence, "invasion caps: country tables 0x%llx/0x%llx, division cap 0x%llx, "
             "plan cap 0x%llx, plan full 0x%llx, assigned +0x%x", (unsigned long long)map, (unsigned long long)countries,
             (unsigned long long)f->div_cap, (unsigned long long)f->plan_cap, (unsigned long long)full, assigned);
}

int oready_scan(const scan_image *im, oready_facts *f) {
    memset(f, 0, sizeof *f);
    const uint8_t *t = scan_ptr(im, im->text_addr, im->text_size);
    /* push rbp..rax; mov rbx,rdi; mov eax,[rdi+KIND]; cmp eax,4; je P; cmp eax,3; jne S; mov rdi,rbx; call INVASION;
     * test al,al; je; mov r15d,[rbx+SUBCOUNT]; test r15d,r15d; jle */
    const char *pat = "55 48 89 e5 41 57 41 56 53 50 48 89 fb 8b 47 B 83 f8 04 74 B 83 f8 03 75 ?? 48 89 df e8 D 84 c0 74 ?? 44 8b bb D 45 85 ff 7e";
    unsigned hits = 0; uint64_t at = 0; uint32_t c[5] = {0}, tmp[5];
    for (uint64_t i = 0; t && i + 0x40 < im->text_size; i++)
        if (t[i] == 0x55 && cmd_pmatch(t + i, 0x40, pat, hits ? tmp : c, 5)) { if (!hits) at = im->text_addr + i; hits++; }
    if (hits != 1) { snprintf(f->evidence, sizeof f->evidence, "order readiness: %u sites (want 1)", hits); return 0; }
    /* the paradrop branch: je +P lands on mov rdi,rbx; call PARADROP; test al,al; jne */
    uint64_t pj = at + 21 + (uint64_t)(int8_t)c[1];
    const uint8_t *p = scan_ptr(im, pj, 12);
    uint32_t pc[1];
    if (!p || !cmd_pmatch(p, 12, "48 89 df e8 D 84 c0 75", pc, 1)) {
        snprintf(f->evidence, sizeof f->evidence, "order readiness 0x%llx: the paradrop branch is not the known shape", (unsigned long long)at); return 0;
    }
    f->ready = at; f->invasion = o_rel(at + 30, c[2]); f->paradrop = o_rel(pj + 4, pc[0]); f->kind_off = c[0];
    f->ok = f->kind_off == 0x30;
    /* the capacities: "may this division join this order" (once in __text): mov r15,rsi; mov r14,rdi; mov rdi,[rdi+G];
     * add rdi,T; call COUNTRY_OF; mov r12,rax; mov eax,[r14+KIND]; cmp eax,3; jne; mov rdi,r12; call DIV_CAP */
    {
        const char *cp = "49 89 f7 49 89 fe 48 8b 7f B 48 83 c7 B e8 D 49 89 c4 41 8b 46 B 83 f8 03 0f 85 ?? ?? ?? ?? 4c 89 e7 e8 D";
        const char *pp = "48 8b 3f e8 D 89 c3 84 c0 0f 84 ?? ?? ?? ?? 49 8b 46 08 48 83 38 00 0f 84 ?? ?? ?? ?? 49 8b 3e e8 D";
        unsigned h1 = 0, h2 = 0; uint64_t a1 = 0, a2 = 0; uint32_t k1[5] = {0}, k2[2] = {0};
        for (uint64_t i = 0; t && i + 0x40 < im->text_size; i++) {
            if (t[i] == 0x49 && cmd_pmatch(t + i, 0x30, cp, h1 ? tmp : k1, 5)) { if (!h1) a1 = im->text_addr + i; h1++; }
            if (t[i] == 0x48 && cmd_pmatch(t + i, 0x30, pp, h2 ? tmp : k2, 2)) { if (!h2) a2 = im->text_addr + i; h2++; }
        }
        /* the invasion check's first read: movslq r15,[rdi+ASSIGNED] (the order's division list count) */
        const uint8_t *q = scan_ptr(im, f->invasion, 0x30); uint32_t as = 0;
        for (int k = 0; q && k + 7 <= 0x30 && !as; k++)
            if (q[k] == 0x4c && q[k + 1] == 0x63 && q[k + 2] == 0xbf) memcpy(&as, q + k + 3, 4);
        if (h1 == 1 && h2 == 1 && k1[3] == 0x30 && as > 0 && as < 0x400) { /* captures in pattern order: G, T, COUNTRY_OF, KIND, DIV_CAP */
            f->group_off = k1[0]; f->tag_off = k1[1]; f->country_of = o_rel(a1 + 15, k1[2]); f->div_cap = o_rel(a1 + 39, k1[4]);
            f->plan_full = o_rel(a2 + 4, k2[0]); f->plan_cap = o_rel(a2 + 36, k2[1]); f->assigned_off = as; f->caps_ok = 1;
        }
        snprintf(f->cap_evidence, sizeof f->cap_evidence, "invasion caps: join check %u, plan bar %u; country_of 0x%llx, division cap 0x%llx, "
                 "plan cap 0x%llx, plan full 0x%llx, assigned +0x%x", h1, h2, (unsigned long long)f->country_of,
                 (unsigned long long)f->div_cap, (unsigned long long)f->plan_cap, (unsigned long long)f->plan_full, as);
        if (!strcmp(im->uuid, "159A46AC-9085-3693-BBFF-51198B03538C")) inline_caps(im, t, as, f);
    }
    snprintf(f->evidence, sizeof f->evidence, "order readiness 0x%llx: kind +0x%x, invasion check 0x%llx, paradrop check 0x%llx",
             (unsigned long long)at, f->kind_off, (unsigned long long)f->invasion, (unsigned long long)f->paradrop);
    return f->ok;
}

size_t oready_plain_json(const char *in, size_t len, char *out, size_t n) {
    size_t w = 0;
    if (!n) return 0;
    for (size_t i = 0; i < len && w + 7 < n; i++) {
        unsigned char ch = (unsigned char)in[i];
        /* the section sign is 0xa7 in the game's 8-bit text, or C2 A7 in UTF-8; the colour letter (or !) follows */
        if (ch == 0xa7) { i++; continue; }
        if (ch == 0xc2 && i + 1 < len && (unsigned char)in[i + 1] == 0xa7) { i += 2; continue; }
        if (ch == 0xa3 || (ch == 0xc2 && i + 1 < len && (unsigned char)in[i + 1] == 0xa3)) { /* an icon: skip to the closing pound sign */
            i += ch == 0xc2 ? 2 : 1;
            while (i < len && !((unsigned char)in[i] == 0xa3 || ((unsigned char)in[i] == 0xc2 && i + 1 < len && (unsigned char)in[i + 1] == 0xa3))) i++;
            if (i < len && (unsigned char)in[i] == 0xc2) i++;
            continue;
        }
        if (ch == '"' || ch == '\\') { out[w++] = '\\'; out[w++] = (char)ch; }
        else if (ch == '\n') { out[w++] = '\\'; out[w++] = 'n'; }
        else if (ch < 0x20) continue;
        else if (ch >= 0x80) w += (size_t)snprintf(out + w, n - w, "\\u%04x", ch); /* the game's text is 8-bit (cp1252-like) */
        else out[w++] = (char)ch;
    }
    out[w] = 0;
    return w;
}
