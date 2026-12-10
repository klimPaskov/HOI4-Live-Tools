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

void scan_typed_facts(const scan_image *im, const char *const *ops, const uint64_t *execs, const uint32_t *payloads, int n,
                      typed_facts *out) {
    memset(out, 0, sizeof *out);
    for (int i = 0; i < n && i < TYPED_RB_MAX; i++) {
        typed_rb *r = &out->rb[out->n++];
        r->op = ops[i]; r->payload_off = payloads[i]; r->exec = execs[i];
        const uint8_t *code = execs[i] ? scan_ptr(im, execs[i], 0x80) : NULL;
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

void scan_crews_facts(const scan_image *im, uint64_t valid, crews_facts *o) {
    memset(o, 0, sizeof *o);
    uint32_t c[8];
    long k;
    if (!valid) return;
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
