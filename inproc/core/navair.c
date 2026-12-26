/* HOI4 Live Tools in-process module: read-backs of the `typed_navair` family (see navair.h). Seat T2, 10 Dec. */
#include "navair.h"
#include <string.h>

/* one instruction "[REX] OP modrm disp" with mod 01 (disp8) or 10 (disp32), no SIB; returns its length or 0 */
static size_t memop(const uint8_t *p, size_t n, const uint8_t *opc, size_t opn, int *reg, int *base, uint32_t *disp) {
    size_t i = 0;
    int rex = 0;
    if (n > 0 && (p[0] & 0xf0) == 0x40) { rex = p[0]; i = 1; }
    if (i + opn + 1 > n || memcmp(p + i, opc, opn)) return 0;
    i += opn;
    uint8_t m = p[i++];
    int mod = m >> 6;
    if ((m & 7) == 4) return 0; /* SIB: not this shape */
    if (mod == 1) { if (i + 1 > n) return 0; *disp = p[i]; i += 1; }
    else if (mod == 2) { if (i + 4 > n) return 0; memcpy(disp, p + i, 4); i += 4; }
    else return 0;
    *reg = ((m >> 3) & 7) | ((rex & 4) ? 8 : 0);
    *base = (m & 7) | ((rex & 1) ? 8 : 0);
    return i;
}
static const uint8_t OP_LOAD[] = {0x8b}, OP_MOVZX[] = {0x0f, 0xb6}, OP_STORE[] = {0x89}, OP_STOREB[] = {0x88};

/* a store "mov [base + D], reg" (dword or byte) at p; returns its length, 0 if none */
static size_t store_at(const uint8_t *p, size_t n, int *reg, int *base, uint32_t *d, int *w) {
    size_t l = memop(p, n, OP_STORE, 1, reg, base, d);
    if (l) { *w = 4; return l; }
    l = memop(p, n, OP_STOREB, 1, reg, base, d);
    if (l) { *w = 1; return l; }
    return 0;
}

/* the function's length: up to its first "pop rbp; ret" or "pop rbp; jmp rel32" (a tail call: the frame is gone, so
 * the function cannot continue past it) */
static size_t func_len(const uint8_t *b, size_t max) {
    for (size_t i = 0; i + 1 < max; i++) {
        if (b[i] == 0x5d && b[i + 1] == 0xc3) return i + 2;
        if (b[i] == 0x5d && b[i + 1] == 0xe9 && i + 6 <= max) return i + 6;
    }
    return max;
}

/* the execution subtracts the reference base's offset (lea r,[r - hint] or add r,-hint) somewhere */
static int adjusts(const uint8_t *b, size_t len, uint32_t hint) {
    if (!hint || hint >= 0x80) return 0;
    uint8_t neg = (uint8_t)(0x100 - hint);
    for (size_t i = 0; i + 3 < len; i++) {
        if (b[i] != 0x48 && b[i] != 0x49 && b[i] != 0x4c && b[i] != 0x4d) continue;
        uint8_t m = b[i + 2];
        if (b[i + 1] == 0x8d && (m >> 6) == 1 && (m & 7) != 4 && b[i + 3] == neg) return 1;
        if (b[i + 1] == 0x83 && (m >> 6) == 3 && ((m >> 3) & 7) == 0 && b[i + 3] == neg) return 1;
    }
    return 0;
}

/* the setter's first store of the value: mov [rdi + D], sil / esi, within its first instructions after the prologue
 * (a setter may compare first: cmp [rdi + D], sil; je) */
static int setter_store(navair_get get, const void *ctx, uint64_t fn, uint32_t *d, int *w) {
    const uint8_t *b = get(ctx, fn, 0x40);
    size_t i = 0;
    if (!b) return 0;
    if (b[0] == 0x55 && b[1] == 0x48 && b[2] == 0x89 && b[3] == 0xe5) i = 4;
    while (i < 0x20 && ((b[i] >= 0x50 && b[i] <= 0x57) || (b[i] == 0x41 && b[i + 1] >= 0x50 && b[i + 1] <= 0x57)))
        i += b[i] == 0x41 ? 2 : 1;
    for (size_t k = i; k < i + 0x18 && k + 8 < 0x40; k++) {
        int r = -1, base = -1;
        if (b[k] == 0xc3 || b[k] == 0xe8 || b[k] == 0xe9) return 0; /* the store comes before any call or return */
        if (store_at(b + k, 0x40 - k, &r, &base, d, w) && r == 6 && base == 7) return 1;
    }
    return 0;
}

/* bb4c inlines two setters. Require both reads to agree on the source
 * and prove that both control-flow paths write the very same field. */
static int repeated_payload(const uint8_t *b, size_t len, size_t first, size_t second, size_t load) {
    if (load > len - second || memcmp(b + first, b + second, load)) return 0;
    const uint8_t *p = b + first + load, *q = b + second + load;
    size_t left = len - second - load;
    /* Wing priority: the normal and null-object branches both copy edx
     * to [rax+D]. Its clamp writes ecx to [rax+D] too. */
    if (load == 3 && second >= first + 7 && left >= 12 && !memcmp(b + first, "\x8b\x53", 2) &&
        !memcmp(p, "\x89\x50", 2) && !memcmp(p, q, 5) && p[3] == 0x85 && p[4] == 0xd2 &&
        p[5] == 0x78 && q[5] == 0x79 && (int64_t)first + (int8_t)p[6] == (int64_t)second &&
        (int64_t)second + (int8_t)q[6] == (int64_t)first &&
        !memcmp(q + 7, "\x31\xc9\x89\x48", 4) && q[11] == p[2]) return 1;
    /* Auto-reinforcement: a second movzx eax tests the flag. The zero
     * branch clears eax and jumps directly to the first store of al.
     * The nonzero path also branches to that store. */
    if (load != 4 || left < 11 || memcmp(b + first, "\x0f\xb6\x43", 3) ||
        memcmp(p, "\x41\x88\x85", 3) || memcmp(q, "\x84\xc0\x74", 3) || q[3] > left - 11) return 0;
    size_t zero = 4 + q[3];
    if (memcmp(q + zero, "\x31\xc0\xe9", 3)) return 0;
    int32_t rel;
    memcpy(&rel, q + zero + 3, 4);
    if ((int64_t)(second + zero + 7) + rel != (int64_t)first) return 0;
    for (size_t i = 4; i + 6 <= zero; ++i) {
        if (q[i] != 0x0f || q[i + 1] != 0x85) continue;
        memcpy(&rel, q + i + 2, 4);
        if ((int64_t)(second + i + 6) + rel == (int64_t)first) return 1;
    }
    return 0;
}

static const uint8_t *im_get(const void *ctx, uint64_t a, size_t n) { return scan_ptr((const scan_image *)ctx, a, n); }
int navair_store(const scan_image *im, uint64_t fn, uint32_t payload_off, uint32_t hint, uint32_t *disp, int *width) {
    return navair_store_with(im_get, im, fn, payload_off, hint, disp, width);
}
int navair_store_with(navair_get get, const void *ctx, uint64_t fn, uint32_t payload_off, uint32_t hint, uint32_t *disp,
                      int *width) {
    const uint8_t *b = fn ? get(ctx, fn, 0x200) : NULL;
    if (!b) return 0;
    size_t len = func_len(b, 0x200);
    /* One load unless a repeated load is proven to converge. */
    size_t at = 0, ll = 0; int reg = -1, lbase = -1, loads = 0;
    for (size_t i = 0; i + 4 < len; i++) {
        int r = -1, bs = -1; uint32_t d = 0;
        size_t l = memop(b + i, len - i, OP_LOAD, 1, &r, &bs, &d);
        if (!l || d != payload_off) l = memop(b + i, len - i, OP_MOVZX, 2, &r, &bs, &d);
        if (!l || d != payload_off || bs == 4 || bs == 5) continue;
        if (++loads > 1) {
            if (loads != 2 || l != ll || !repeated_payload(b, len, at, i, ll)) return 0;
            i += l - 1;
            continue;
        }
        at = i; ll = l; reg = r; lbase = bs;
        i += l - 1; /* past this instruction: its own bytes without the REX prefix decode as a load too */
    }
    if (!loads) return 0;
    int val = reg, shape = 0; uint32_t d = 0; int w = 0;
    for (size_t k = at + ll; k < at + ll + 0x24 && k + 2 < len; k++) {
        int r2 = -1, b2 = -1; uint32_t d2 = 0; int w2 = 0;
        if (store_at(b + k, len - k, &r2, &b2, &d2, &w2) && r2 == val && b2 != lbase) {
            shape = val == reg ? 'a' : 'b'; d = d2; w = w2;
            break;
        }
        /* cmovg / cmovl other, value (mod 11): the clamped value is stored next */
        size_t q = k; int rex = 0;
        if ((b[q] & 0xf0) == 0x40) { rex = b[q]; q++; }
        if (val == reg && q + 2 < len && b[q] == 0x0f && (b[q + 1] == 0x4f || b[q + 1] == 0x4c) && (b[q + 2] >> 6) == 3 &&
            ((b[q + 2] & 7) | ((rex & 1) ? 8 : 0)) == reg) {
            val = ((b[q + 2] >> 3) & 7) | ((rex & 4) ? 8 : 0);
            k = q + 2;
            continue;
        }
        if (val == reg && reg == 6 && (b[k] == 0xe8 || b[k] == 0xe9) && k + 5 <= len) { /* the value in esi to the object's setter (call or tail jump) */
            int32_t rel; memcpy(&rel, b + k + 1, 4);
            if (setter_store(get, ctx, fn + k + 5 + (uint64_t)(int64_t)rel, &d, &w)) shape = 'c';
            break;
        }
    }
    if (!shape || d < 8 || d >= 0x4000) return 0;
    *disp = d + (adjusts(b, len, hint) ? 0 : hint);
    *width = w;
    return shape;
}

void scan_navair_facts(const scan_image *im, const char *const *ops, const uint64_t *execs, const uint32_t *payloads,
                       const uint32_t *hints, int n, navair_facts *out) {
    memset(out, 0, sizeof *out);
    for (int i = 0; i < n && i < NAVAIR_RB_MAX; i++) {
        int k = out->n++;
        typed_rb *r = &out->rb[k];
        r->op = ops[i]; r->payload_off = payloads[i]; r->exec = execs[i];
        out->shape[k] = (char)navair_store(im, execs[i], payloads[i], hints[i], &r->disp, &r->width);
        r->ok = out->shape[k] != 0;
    }
}

const typed_rb *navair_find(const navair_facts *f, const char *op) {
    for (int i = 0; i < f->n; i++)
        if (f->rb[i].op && !strcmp(f->rb[i].op, op)) return &f->rb[i];
    return NULL;
}
