/* HOI4 Live Tools in-process module: the game's own clock controls. See clock.h. */
#include "clock.h"
#include <stdio.h>
#include <string.h>

uint32_t g_gate_members[4]; int g_gate_nmembers; /* the gate predicate's member offsets (scan_pause_gate) */

static uint32_t d32(const uint8_t *p) { return (uint32_t)p[0] | (uint32_t)p[1] << 8 | (uint32_t)p[2] << 16 | (uint32_t)p[3] << 24; }
/* a memory operand [base + disp32] with no index: mod 10, rm != 100 (SIB) */
static int mem32(uint8_t m) { return (m & 0xc0) == 0x80 && (m & 7) != 4; }

uint32_t clock_match_toggle(const uint8_t *code, size_t n) {
    uint32_t found = 0;
    for (size_t i = 0; i + 7 <= n; i++) {
        /* movzx r32, byte [base + P] */
        if (code[i] != 0x0f || code[i + 1] != 0xb6 || !mem32(code[i + 2])) continue;
        uint8_t base = code[i + 2] & 7;
        uint32_t p = d32(code + i + 3);
        if (p < 0x100 || p > 0x4000) continue;
        size_t j = i + 7, flip = 0, store = 0;
        for (; j + 6 <= n && j < i + 7 + 24; j++) {
            if ((code[j] == 0x80 && (code[j + 1] & 0xf8) == 0xf0 && code[j + 2] == 1) || (code[j] == 0x34 && code[j + 1] == 1)) flip = 1;
            /* mov byte [base + P], r8: the flipped value back */
            if (flip && code[j] == 0x88 && mem32(code[j + 1]) && (code[j + 1] & 7) == base && d32(code + j + 2) == p) { store = j; break; }
        }
        if (!store) continue;
        for (size_t k = store + 6; k + 7 <= n && k < store + 6 + 24; k++) {
            /* sete byte [base + P + 1]: the reason the pause was set */
            if (code[k] == 0x0f && code[k + 1] == 0x94 && mem32(code[k + 2]) && ((code[k + 2] >> 3) & 7) == 0 &&
                (code[k + 2] & 7) == base && d32(code + k + 3) == p + 1) {
                if (found && found != p) return 0; /* two different bytes: ambiguous */
                found = p;
                break;
            }
        }
    }
    return found;
}

uint32_t clock_match_update(const uint8_t *code, size_t n, uint32_t speed_field) {
    if (speed_field < 0x10) return 0;
    uint32_t acc = speed_field - 4, found = 0;
    for (size_t i = 0; i + 10 <= n; i++) {
        /* mov dword [base + acc], 1.0f: the hour accumulator reset */
        if (code[i] != 0xc7 || !mem32(code[i + 1]) || ((code[i + 1] >> 3) & 7) != 0 || d32(code + i + 2) != acc ||
            d32(code + i + 6) != 0x3f800000)
            continue;
        uint8_t base = code[i + 1] & 7;
        /* cmp byte [base + U], 0 within 16 bytes on either side */
        size_t lo = i > 16 ? i - 16 : 0;
        for (size_t k = lo; k + 7 <= n && k < i + 10 + 16; k++) {
            if (code[k] != 0x80 || (code[k + 1] & 0xf8) != 0xb8 || (code[k + 1] & 7) != base || code[k + 6] != 0) continue;
            uint32_t u = d32(code + k + 2);
            if (u <= speed_field || u > speed_field + 0x40) continue;
            if (found && found != u) return 0;
            found = u;
        }
    }
    return found;
}

static uint64_t fn_end(const scan_image *im, uint64_t fn, size_t cap) {
    uint64_t end = fn + cap;
    if (im->fstarts && im->nfstarts) {
        size_t lo = 0, hi = im->nfstarts;
        while (lo < hi) { size_t mid = (lo + hi) / 2; if (im->fstarts[mid] <= fn) lo = mid + 1; else hi = mid; }
        if (lo < im->nfstarts && im->fstarts[lo] < end) end = im->fstarts[lo];
    }
    if (end > im->text_addr + im->text_size) end = im->text_addr + im->text_size;
    return end;
}

static int in_text(const scan_image *im, uint64_t a) { return a >= im->text_addr && a < im->text_addr + im->text_size; }

int scan_pause_toggle(const scan_image *im, uint64_t idler_vtable, scan_cap *t) {
    memset(t, 0, sizeof *t);
    t->name = "pause_toggle";
    snprintf(t->source, sizeof t->source, "scan");
    if (!idler_vtable) { snprintf(t->evidence, sizeof t->evidence, "no idler vtable"); return 0; }
    int hits = 0;
    uint64_t slot = 0, fn_hit = 0; uint32_t off = 0;
    for (unsigned s = 0; s < 256; s++) {
        uint64_t fn = 0;
        if (!scan_q(im, idler_vtable + 8ull * s, &fn) || !in_text(im, fn)) break;
        uint64_t end = fn_end(im, fn, 0x1000);
        const uint8_t *code = end > fn ? scan_ptr(im, fn, (size_t)(end - fn)) : NULL;
        if (!code) continue;
        uint32_t p = clock_match_toggle(code, (size_t)(end - fn));
        if (!p) continue;
        if (hits && fn == fn_hit) continue; /* the same function in two slots */
        hits++; slot = 8ull * s; off = p; fn_hit = fn;
    }
    if (hits != 1) {
        snprintf(t->evidence, sizeof t->evidence, "%d idler slots load, flip and store a byte and mark the next one (want 1)", hits);
        return 0;
    }
    t->ok = 1; t->value = slot; t->extra = off;
    snprintf(t->evidence, sizeof t->evidence, "idler vtable 0x%llx slot +0x%llx = 0x%llx flips byte +0x%x and marks +0x%x",
             (unsigned long long)idler_vtable, (unsigned long long)slot, (unsigned long long)fn_hit, off, off + 1);
    return 1;
}

int scan_update_flag(const scan_image *im, uint32_t speed_field, scan_cap *u) {
    memset(u, 0, sizeof *u);
    u->name = "update_in_progress";
    snprintf(u->source, sizeof u->source, "scan");
    if (!speed_field) { snprintf(u->evidence, sizeof u->evidence, "no scanned speed field"); return 0; }
    const uint8_t *text = scan_ptr(im, im->text_addr, (size_t)im->text_size);
    if (!text) { snprintf(u->evidence, sizeof u->evidence, "text unreadable"); return 0; }
    uint32_t acc = speed_field - 4, found = 0; uint64_t clock = 0; int fns = 0;
    const uint8_t sig[4] = {0x00, 0x00, 0x80, 0x3f};
    for (size_t i = 6; i + 4 <= im->text_size; i++) {
        if (memcmp(text + i, sig, 4) || text[i - 6] != 0xc7 || d32(text + i - 4) != acc) continue;
        uint64_t at = im->text_addr + i - 6, fn = 0;
        if (im->fstarts && im->nfstarts) {
            size_t lo = 0, hi = im->nfstarts;
            while (hi - lo > 1) { size_t mid = (lo + hi) / 2; if (im->fstarts[mid] <= at) lo = mid; else hi = mid; }
            fn = im->fstarts[lo] <= at ? im->fstarts[lo] : 0;
        }
        if (!fn || fn == clock) continue;
        uint64_t end = fn_end(im, fn, 0x800);
        const uint8_t *code = text + (fn - im->text_addr);
        size_t len = (size_t)(end - fn);
        /* the clock reads the speed index: mov r32, [base + speed_field] */
        int reads_speed = 0;
        for (size_t k = 0; k + 6 <= len && !reads_speed; k++)
            if (code[k] == 0x8b && mem32(code[k + 1]) && d32(code + k + 2) == speed_field) reads_speed = 1;
        if (!reads_speed) continue;
        uint32_t v = clock_match_update(code, len, speed_field);
        if (!v) continue;
        if (found && found != v) { snprintf(u->evidence, sizeof u->evidence, "two clocks disagree (+0x%x, +0x%x)", found, v); return 0; }
        found = v; clock = fn; fns++;
    }
    if (fns != 1) { snprintf(u->evidence, sizeof u->evidence, "%d functions read the speed and reset the hour accumulator (want 1)", fns); return 0; }
    u->ok = 1; u->value = found; u->extra = clock;
    snprintf(u->evidence, sizeof u->evidence, "clock 0x%llx reads speed +0x%x, resets +0x%x to 1.0 and checks byte +0x%x",
             (unsigned long long)clock, speed_field, acc, found);
    return 1;
}

size_t clock_match_gate_call(const uint8_t *code, size_t n, uint32_t *holder) {
    /* within the prologue: mov rdi, [rdi + disp32] (48 8b bf) directly followed by call rel32 (e8) */
    for (size_t i = 0; i + 12 <= n && i < 48; i++) {
        if (code[i] == 0x48 && code[i + 1] == 0x8b && code[i + 2] == 0xbf && code[i + 7] == 0xe8) {
            uint32_t h = d32(code + i + 3);
            if (h < 0x10 || h > 0x4000) return 0;
            *holder = h;
            return i + 7;
        }
    }
    return 0;
}

uint32_t clock_match_started(const uint8_t *code, size_t n, size_t *glob_at, int32_t *glob_rel) {
    /* lea rax, [rip + X] (48 8d 05); mov rax, [rax] (48 8b 00); ... cmp byte [rax + S], 0 (80 b8 disp32 00) */
    for (size_t i = 0; i + 10 <= n && i < 64; i++) {
        if (code[i] != 0x48 || code[i + 1] != 0x8d || code[i + 2] != 0x05 || code[i + 7] != 0x48 || code[i + 8] != 0x8b || code[i + 9] != 0x00)
            continue;
        for (size_t k = i + 10; k + 7 <= n && k < i + 40; k++) {
            if (code[k] == 0x80 && code[k + 1] == 0xb8 && code[k + 6] == 0x00) {
                uint32_t s = d32(code + k + 2);
                if (s < 0x10 || s > 0x10000) return 0;
                *glob_at = i; *glob_rel = (int32_t)d32(code + i + 3);
                return s;
            }
        }
        return 0;
    }
    return 0;
}

int scan_pause_gate(const scan_image *im, uint64_t toggle_fn, scan_cap *g, uint64_t *gate_fn, uint64_t *gs_global) {
    memset(g, 0, sizeof *g);
    g->name = "pause_gate";
    snprintf(g->source, sizeof g->source, "scan");
    *gate_fn = 0; *gs_global = 0;
    if (!toggle_fn || !in_text(im, toggle_fn)) { snprintf(g->evidence, sizeof g->evidence, "no pause toggle"); return 0; }
    const uint8_t *code = scan_ptr(im, toggle_fn, 64);
    uint32_t holder = 0;
    size_t at = code ? clock_match_gate_call(code, 64, &holder) : 0;
    if (!at) { snprintf(g->evidence, sizeof g->evidence, "the toggle does not open with a member predicate call"); return 0; }
    uint64_t fn = toggle_fn + at + 5 + (uint64_t)(int64_t)(int32_t)d32(code + at + 1);
    const uint8_t *gc = in_text(im, fn) ? scan_ptr(im, fn, 96) : NULL;
    size_t gat = 0; int32_t rel = 0;
    uint32_t started = gc ? clock_match_started(gc, 96, &gat, &rel) : 0;
    if (!started) { snprintf(g->evidence, sizeof g->evidence, "predicate 0x%llx reads no started byte", (unsigned long long)fn); return 0; }
    *gate_fn = fn; *gs_global = fn + gat + 7 + (uint64_t)(int64_t)rel;
    g_gate_nmembers = 0;
    {
        uint64_t e = fn_end(im, fn, 0x200);
        const uint8_t *body = e > fn ? scan_ptr(im, fn, (size_t)(e - fn)) : NULL;
        if (body) g_gate_nmembers = clock_match_gate_members(body, (size_t)(e - fn), g_gate_members, 4);
    }
    g->ok = 1; g->value = started; g->extra = holder;
    snprintf(g->evidence, sizeof g->evidence, "toggle 0x%llx calls 0x%llx on idler +0x%x; it reads global 0x%llx and its +0x%x byte",
             (unsigned long long)toggle_fn, (unsigned long long)fn, holder, (unsigned long long)*gs_global, started);
    return 1;
}

int scan_start_step(const scan_image *im, uint64_t gs_global, scan_cap *st) {
    scan_cap vt;
    memset(st, 0, sizeof *st);
    st->name = "start_step";
    snprintf(st->source, sizeof st->source, "rtti");
    if (!scan_class_vtable(im, "17CStartGameCommand", &vt)) { snprintf(st->evidence, sizeof st->evidence, "start-game command: %s", vt.evidence); return 0; }
    uint64_t fn = 0;
    if (!scan_q(im, vt.value + 0x58, &fn) || !in_text(im, fn)) { snprintf(st->evidence, sizeof st->evidence, "execute slot not code"); return 0; }
    /* the step reads the same game-state global as the gate (a RIP-relative load of it) */
    uint64_t end = fn_end(im, fn, 0x400);
    const uint8_t *code = end > fn ? scan_ptr(im, fn, (size_t)(end - fn)) : NULL;
    int reads = 0;
    for (size_t i = 0; code && i + 7 <= (size_t)(end - fn) && !reads; i++)
        if (code[i] == 0x48 && (code[i + 1] == 0x8d || code[i + 1] == 0x8b) && (code[i + 2] & 0xc7) == 0x05 &&
            fn + i + 7 + (uint64_t)(int64_t)(int32_t)d32(code + i + 3) == gs_global) reads = 1;
    if (!reads) { snprintf(st->evidence, sizeof st->evidence, "execute 0x%llx does not read the game-state global", (unsigned long long)fn); return 0; }
    st->ok = 1; st->value = fn;
    snprintf(st->evidence, sizeof st->evidence, "17CStartGameCommand vtable 0x%llx execute 0x%llx reads global 0x%llx",
             (unsigned long long)vt.value, (unsigned long long)fn, (unsigned long long)gs_global);
    return 1;
}

int clock_match_gate_members(const uint8_t *code, size_t n, uint32_t *out, int max) {
    int k = 0;
    for (size_t i = 0; i + 7 <= n && k < max; i++) {
        /* The predicate retains its receiver in r14. The optimized form also uses
         * rdi immediately after saving it, and loads members into r15 and rcx. */
        int first = i >= 3 && !memcmp(code + i - 3, "\x49\x89\xfe\x48\x8b\x87", 6);
        int saved = code[i + 1] == 0x8b &&
                    ((code[i] == 0x49 && (code[i + 2] == 0xbe || code[i + 2] == 0x86 || code[i + 2] == 0x8e)) ||
                     (code[i] == 0x4d && code[i + 2] == 0xbe));
        if (!first && !saved) continue;
        uint32_t o = d32(code + i + 3), seen = 0;
        if (o < 0x8 || o > 0x4000) continue;
        for (int e = 0; e < k; e++) if (out[e] == o) seen = 1;
        if (!seen) out[k++] = o;
    }
    return k;
}
