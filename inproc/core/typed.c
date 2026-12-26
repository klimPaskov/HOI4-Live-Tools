/* HOI4 Live Tools in-process module: read-backs of the `typed` family (see typed.h). Seat T, 10 Dec. */
#include "typed.h"
#include "cmd.h"
#include <string.h>

/* one instruction "[REX] OP modrm disp" with mod 01 (disp8) or 10 (disp32), no SIB; returns its length or 0 */
static size_t memop(const uint8_t *p, size_t n, const uint8_t *opc, size_t opn, int *reg, int *base, uint32_t *disp) {
    size_t i = 0;
    int rex = 0;
    if (n > 0 && (p[0] & 0xf0) == 0x40) { rex = p[0]; i = 1; }
    if (i + opn + 1 > n || memcmp(p + i, opc, opn)) return 0;
    i += opn;
    uint8_t m = p[i++];
    int mod = m >> 6, r = ((m >> 3) & 7) | ((rex & 4) ? 8 : 0), rm = (m & 7) | ((rex & 1) ? 8 : 0);
    if ((m & 7) == 4) return 0; /* SIB: not this shape */
    if (mod == 1) { if (i + 1 > n) return 0; *disp = p[i]; i += 1; }
    else if (mod == 2) { if (i + 4 > n) return 0; memcpy(disp, p + i, 4); i += 4; }
    else return 0;
    *reg = r; *base = rm;
    return i;
}

int typed_store_after_load(const uint8_t *code, size_t len, uint32_t payload_off, uint32_t *disp, int *width) {
    static const uint8_t MOV_LOAD[] = {0x8b}, MOVZX[] = {0x0f, 0xb6}, MOV_STORE[] = {0x89}, MOVB_STORE[] = {0x88};
    int found = 0;
    for (size_t at = 0; at + 4 < len; at++) {
        int reg = -1, base = -1; uint32_t d = 0;
        size_t l = memop(code + at, len - at, MOV_LOAD, 1, &reg, &base, &d);
        if (!l || d != payload_off) l = memop(code + at, len - at, MOVZX, 2, &reg, &base, &d);
        if (!l || d != payload_off) continue;
        /* the next store of that register, within 16 bytes */
        for (size_t k = at + l; k < at + l + 16 && k + 2 < len; k++) {
            int r2 = -1, b2 = -1; uint32_t d2 = 0; size_t l2;
            int w = 4;
            l2 = memop(code + k, len - k, MOV_STORE, 1, &r2, &b2, &d2);
            if (!l2) { l2 = memop(code + k, len - k, MOVB_STORE, 1, &r2, &b2, &d2); w = 1; }
            if (l2 && r2 == reg && b2 != base) {
                if (found++) return 0; /* more than one: not proven */
                *disp = d2; *width = w;
                break;
            }
        }
    }
    return found == 1;
}

/* bb4c emits a second copy of the payload store on the null-handle
 * branch after ret. Require the lookup branch, duplicate and child loop
 * to write the same field. Other ambiguous stores still fail. */
static int cohesion_store(const uint8_t *b, uint32_t payload, uint32_t *disp, int *width) {
    uint32_t c[8];
    if (!cmd_pmatch(b, 0x80,
            "55 48 89 e5 53 50 48 89 fb 83 7f 24 00 75 06 83 7b 28 00 74 55 "
            "48 8d 7b 24 e8 D 8b 4b B 89 88 D 80 78 B 00 74 36", c, 8) ||
        c[1] != payload || c[2] < 8 || c[2] >= 0x4000) return 0;
    uint32_t field = c[2], flag = c[3];
    if (!cmd_pmatch(b + 0x50, 0x30,
            "48 8b 3c 30 89 8f D 48 83 c6 08 48 39 f2 75 ed 48 83 c4 08 5b 5d c3 "
            "31 c0 8b 4b B 89 88 D 80 78 B 00 75 b2 eb e6", c, 8) ||
        c[0] != field || c[1] != payload || c[2] != field || c[3] != flag) return 0;
    *disp = field; *width = 4;
    return 1;
}

void scan_typed_facts(const scan_image *im, const char *const *ops, const uint64_t *execs, const uint32_t *payloads, int n,
                      typed_facts *out) {
    memset(out, 0, sizeof *out);
    for (int i = 0; i < n && i < TYPED_RB_MAX; i++) {
        typed_rb *r = &out->rb[out->n++];
        r->op = ops[i]; r->payload_off = payloads[i]; r->exec = execs[i];
        const uint8_t *code = execs[i] ? scan_ptr(im, execs[i], 0x80) : NULL;
        if (!strcmp(im->uuid, "159A46AC-9085-3693-BBFF-51198B03538C") && !strcmp(ops[i], "typed.cohesion")) {
            r->ok = code && cohesion_store(code, payloads[i], &r->disp, &r->width);
            continue;
        }
        r->ok = code && typed_store_after_load(code, 0x80, payloads[i], &r->disp, &r->width) && r->disp >= 8 && r->disp < 0x4000;
    }
}

static long find_in(const scan_image *im, uint64_t a, size_t len, const char *pat, uint32_t *caps, int maxcaps) {
    const uint8_t *b = scan_ptr(im, a, len);
    long first = -1; unsigned c = 0; uint32_t tmp[8];
    if (!b) return -1;
    for (size_t i = 0; i < len; i++)
        if (cmd_pmatch(b + i, len - i, pat, first < 0 ? caps : tmp, maxcaps)) { if (first < 0) first = (long)i; c++; }
    return c == 1 ? first : -1;
}
static uint64_t rel(uint64_t next, uint32_t d) { return next + (uint64_t)(int64_t)(int32_t)d; }

/* bb4c keeps the region in rsi and the command flag in r14b. Both
 * tag lookups use the same index and the table held in r15. */
static int crews_inline(const scan_image *im, uint64_t valid, crews_facts *o) {
    uint32_t c[8];
    long k = find_in(im, valid, 0x60,
        "48 89 fb 48 63 47 24 48 85 c0 74 17 48 8d 0d D 48 8b 09 48 85 c9 74 0a 48 8b 09 "
        "8b 04 81 eb 02 31 c0 4c 8d 3d D 49 8b 0f 48 8b 09 48 98 48 8b 04 c1", c, 8);
    if (k < 0) return 0;
    o->country_index = rel(valid + k + 19, c[0]); o->countries = rel(valid + k + 44, c[1]);
    k = find_in(im, valid, 0x2d0,
        "8b 43 28 85 c0 7e 71 48 8d 0d D 48 8b 09 39 81 D 7e 5f 48 8b 89 D 48 8b 34 c1 "
        "48 85 f6 74 4f 44 0f b6 73 2c 8b 43 24 48 63 c8 45 84 f6 74 4e", c, 8);
    if (k < 0 || !c[2] || c[2] >= 0x4000 || c[1] != c[2] + 12) return 0;
    o->gs_glob = rel(valid + k + 14, c[0]); o->states_cnt_off = c[1]; o->states_off = c[2];
    /* Follow the flag's zero branch to the presence test. */
    uint64_t at = valid + k + 57 + 0x4e;
    const uint8_t *b = scan_ptr(im, at, 52);
    if (!b || !cmd_pmatch(b, 52,
        "85 c0 74 17 48 8d 15 D 48 8b 12 48 85 d2 74 0a 48 8b 02 8b 04 88 eb 02 31 c0 "
        "49 8b 0f 48 8b 09 48 98 48 8b 3c c1 e8 D 41 38 c6 0f 95 c0", c, 8) ||
        rel(at + 11, c[0]) != o->country_index) return 0;
    o->has_crews = rel(at + 46, c[1]);
    b = scan_ptr(im, o->has_crews, 23);
    return o->has_crews >= im->text_addr && o->has_crews < im->text_addr + im->text_size && b &&
        cmd_pmatch(b, 23, "55 48 89 e5 4c 8b 8f D 4d 85 c9 0f 84 D 48 89 f0", c, 8);
}

void scan_crews_facts(const scan_image *im, uint64_t valid, crews_facts *o) {
    memset(o, 0, sizeof *o);
    uint32_t c[8];
    long k;
    if (!valid) return;
    if (!strcmp(im->uuid, "159A46AC-9085-3693-BBFF-51198B03538C")) {
        o->ok = crews_inline(im, valid, o);
        return;
    }
    /* lea rcx,[rip+GS]; mov rcx,[rcx]; cmp [rcx+CNT],eax; jle; mov rcx,[rcx+ARR]; mov r15,[rcx+rax*8] */
    if ((k = find_in(im, valid, 0x200, "48 8d 0d D 48 8b 09 39 81 D 7e ?? 48 8b 89 D 4c 8b 3c c1", c, 8)) < 0) return;
    o->gs_glob = rel(valid + (uint64_t)k + 7, c[0]); o->states_cnt_off = c[1]; o->states_off = c[2];
    /* mov rdi,r14; call COUNTRY_OF; mov rdi,rax; mov rsi,r15; call HAS_CREWS; cmp [rbx+0x2c],al */
    if ((k = find_in(im, valid, 0x200, "4c 89 f7 e8 D 48 89 c7 4c 89 fe e8 D 38 43 2c", c, 8)) < 0) return;
    o->country_of = rel(valid + (uint64_t)k + 8, c[0]); o->has_crews = rel(valid + (uint64_t)k + 19, c[1]);
    int in = o->country_of >= im->text_addr && o->country_of < im->text_addr + im->text_size &&
             o->has_crews >= im->text_addr && o->has_crews < im->text_addr + im->text_size;
    o->ok = in && o->states_off && o->states_cnt_off && o->states_off < 0x4000 && o->states_cnt_off < 0x4000;
}

const typed_rb *typed_find(const typed_facts *f, const char *op) {
    for (int i = 0; i < f->n; i++)
        if (f->rb[i].op && !strcmp(f->rb[i].op, op)) return &f->rb[i];
    return NULL;
}
