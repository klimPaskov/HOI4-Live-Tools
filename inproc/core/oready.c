/* HOI4 Live Tools in-process module: the game's own order readiness check (see oready.h). */
#include "oready.h"
#include "cmd.h"
#include <string.h>
#include <stdio.h>

static uint64_t o_rel(uint64_t a, uint32_t disp) { return a + 4 + (uint64_t)(int64_t)(int32_t)disp; }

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
