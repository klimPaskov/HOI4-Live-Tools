/* bridge c9 slice 2: the national focus readers (core/focus.c) on a synthetic image laid out with the scanned facts
 * (1.19.4.1, 1.20.0.0 and 1.20.1.0 share them: done table +0x58 / mask +0x64, name +0x18). Checks: the completed-set probe
 * (hit at its home slot, hit after a displacement, miss on an empty slot, miss past the probe run, an unreadable table),
 * both std::string forms of a key, a key with a character the game never uses, and the reason text. */
#include "../core/focus.h"
#include <stdio.h>
#include <string.h>

#define BASE 0x200000000ull
static uint8_t mem[0x10000];
static uint64_t top = BASE + 0x10;
static int fails;
static int rd(uint64_t a, void *b, size_t n) {
    if (a < BASE || a + n > BASE + sizeof mem) return 0;
    memcpy(b, mem + (a - BASE), n); return 1;
}
static uint64_t alloc(size_t n) { uint64_t a = top; top += (n + 15) & ~(size_t)15; return a; }
static void w64(uint64_t a, uint64_t v) { memcpy(mem + (a - BASE), &v, 8); }
static void w32(uint64_t a, uint32_t v) { memcpy(mem + (a - BASE), &v, 4); }
static void w8(uint64_t a, uint8_t v) { mem[a - BASE] = v; }
static void check(const char *what, int ok) { printf("%s %s\n", ok ? "ok  " : "FAIL", what); if (!ok) fails++; }
static uint32_t fnv(uint64_t p) { uint32_t h = 0x811c9dc5u; for (int k = 0; k < 8; k++) h = (h ^ (uint8_t)(p >> (8 * k))) * 0x1000193u; return h; }

int main(void) {
    focus_facts f = {0};
    f.ok = 1; f.done_data_off = 0x58; f.done_mask_off = 0x64; f.done_probe_off = 0x68; f.name_off = 0x18;
    const uint32_t MASK = 15;
    uint64_t progress = alloc(0x100), table = alloc(16 * (MASK + 1 + 8));
    w64(progress + 0x58, table); w32(progress + 0x64, MASK); w8(progress + 0x68, 4);
    for (uint32_t i = 0; i < MASK + 1 + 8; i++) w8(table + 16 * i + 4, 0);
    w8(table + 16 * (MASK + 1 + 4) + 4, 0xff); /* the end slot */
    /* two focuses whose home slot is the same: the first at home (distance 1), the second displaced (distance 2) */
    uint64_t a = 0x7f0000001000ull, b = 0, c = 0;
    for (uint64_t x = 0x7f0000002000ull; !b || !c; x += 0x10) {
        if ((fnv(x) & MASK) == (fnv(a) & MASK) && !b) b = x;
        else if ((fnv(x) & MASK) == ((fnv(a) + 5) & MASK) && !c) c = x; /* home slot not used: empty */
    }
    uint32_t s = fnv(a) & MASK;
    w32(table + 16 * s, fnv(a)); w8(table + 16 * s + 4, 1); w64(table + 16 * s + 8, a);
    w32(table + 16 * (s + 1), fnv(b)); w8(table + 16 * (s + 1) + 4, 2); w64(table + 16 * (s + 1) + 8, b);
    check("a completed focus at its home slot", focus_done_probe(&f, rd, progress, a) == 1);
    check("a completed focus displaced by one", focus_done_probe(&f, rd, progress, b) == 1);
    check("a focus whose home slot is empty is not completed", focus_done_probe(&f, rd, progress, c) == 0);
    uint64_t d = 0;
    for (uint64_t x = 0x7f0000009000ull; !d; x += 0x10) if ((fnv(x) & MASK) == s && x != a && x != b) d = x;
    check("a focus past the probe run is not completed", focus_done_probe(&f, rd, progress, d) == 0);
    w64(progress + 0x58, 0x10); /* an implausible table */
    check("an unreadable table is unknown, never 'not completed'", focus_done_probe(&f, rd, progress, a) == -1);
    w64(progress + 0x58, table);

    char out[128];
    uint64_t f1 = alloc(0x60), f2 = alloc(0x60), f3 = alloc(0x60);
    const char *shortk = "GER_rhineland", *longk = "GER_oppose_hitler_with_the_army_long_key";
    w8(f1 + 0x18, (uint8_t)(strlen(shortk) << 1)); memcpy(mem + (f1 + 0x19 - BASE), shortk, strlen(shortk));
    uint64_t data = alloc(64); memcpy(mem + (data - BASE), longk, strlen(longk));
    w8(f2 + 0x18, 1); w64(f2 + 0x20, strlen(longk)); w64(f2 + 0x28, data);
    w8(f3 + 0x18, (uint8_t)(3 << 1)); memcpy(mem + (f3 + 0x19 - BASE), "a\"b", 3);
    check("a short key", focus_key_read(&f, rd, f1, out, sizeof out) && !strcmp(out, shortk));
    check("a long key", focus_key_read(&f, rd, f2, out, sizeof out) && !strcmp(out, longk));
    check("a key with a quote is refused (it would break the receipt)", !focus_key_read(&f, rd, f3, out, sizeof out) && !out[0]);
    check("a key longer than the buffer is refused", !focus_key_read(&f, rd, f2, out, 10) && !out[0]);

    char r[200];
    focus_reason_text("{\"key\":\"FOCUS_CANNOT_START\",\"game_check\":false,\"part\":\"prerequisites\",\"group\":0}", r, sizeof r);
    check("reason: key and part", !strcmp(r, "FOCUS_CANNOT_START: prerequisites"));
    focus_reason_text("{\"key\":\"FOCUS_OTHER_IN_PROGRESS\",\"other\":\"GER_x\",\"game_check\":true}", r, sizeof r);
    check("reason: key only", !strcmp(r, "FOCUS_OTHER_IN_PROGRESS"));
    focus_reason_text("", r, sizeof r);
    check("reason: nothing", !r[0]);
    printf("%s\n", fails ? "FOCUS FAIL" : "FOCUS ALL PASS");
    return fails != 0;
}
