/* raids_test: the own raid reader (core/raids.c) on a synthetic image laid out with the 1.20.1.0 scanned facts
 * (seat T, 10 Dec). Every row, the type named through the token callback, and the refusals: a wrong vtable, an
 * out-of-range phase or risk, a count past the bound. */
#include "../core/raids.h"
#include <stdio.h>
#include <string.h>

#define BASE 0x10000000ULL
static uint8_t mem[0x4000];
static int rd(uint64_t a, void *b, size_t n) {
    if (a < BASE || a + n > BASE + sizeof mem) return 0;
    memcpy(b, mem + (a - BASE), n);
    return 1;
}
static void w8(uint64_t a, uint64_t v) { memcpy(mem + (a - BASE), &v, 8); }
static void w4(uint64_t a, int32_t v) { memcpy(mem + (a - BASE), &v, 4); }
static void w1(uint64_t a, uint8_t v) { mem[a - BASE] = v; }
static uint64_t nm(int32_t tok) { return tok == 77 ? BASE + 0x3000 : 0; }

static int fails;
static void check(int c, const char *what) { if (!c) { printf("FAIL %s\n", what); fails++; } }

int main(void) {
    raid_facts f;
    memset(&f, 0, sizeof f);
    f.ok = 1; f.list_off = 0x80; f.cnt_off = 0x8c; f.phase_off = 0x38; f.risk_off = 0x40; f.al_off = 0x34; f.ac_off = 0x30;
    f.type_off = 0x90; f.tok_off = 8;
    const uint64_t VT = 0x7000000, rec = BASE, list = BASE + 0x200, i1 = BASE + 0x400, i2 = BASE + 0x800, ty = BASE + 0x2000;
    w8(rec + 0x80, list); w4(rec + 0x8c, 2);
    w8(list, i1); w8(list + 8, i2);
    w8(i1, VT); w4(i1 + 0x38, 2); w4(i1 + 0x40, 1); w4(i1 + 0x34, 3); w1(i1 + 0x30, 1); w8(i1 + 0x90, ty);
    w8(i2, VT); w4(i2 + 0x38, 3); w4(i2 + 0x40, 0); w4(i2 + 0x34, 0); w1(i2 + 0x30, 0); w8(i2 + 0x90, 0);
    w4(ty + 8, 77);
    const char *name = "air_raid_bomb";
    w1(BASE + 0x3000, (uint8_t)(strlen(name) * 2)); memcpy(mem + 0x3001, name, strlen(name));
    char out[2048];
    int n = raids_json(&f, rd, nm, VT, rec, out, sizeof out);
    check(n == 2, "two rows");
    check(strstr(out, "{\"id\":\"0x10000400\",\"type\":\"air_raid_bomb\",\"phase\":\"PREPARING\",\"risk\":\"MEDIUM\",\"auto_launch\":\"HIGH\",\"auto_complete\":true}") != NULL, "row 1");
    check(strstr(out, "\"type\":\"\",\"phase\":\"PREPARED\",\"risk\":\"LOW\",\"auto_launch\":\"VERY_LOW\",\"auto_complete\":false}],\"n\":2") != NULL, "row 2 without a type");
    check(raids_json(&f, rd, nm, VT + 8, rec, out, sizeof out) == -1, "a wrong vtable refuses");
    w4(i2 + 0x38, 6); check(raids_json(&f, rd, nm, VT, rec, out, sizeof out) == -1, "an unknown phase refuses"); w4(i2 + 0x38, 3);
    w4(i2 + 0x40, 3); check(raids_json(&f, rd, nm, VT, rec, out, sizeof out) == -1, "an unknown risk refuses"); w4(i2 + 0x40, 0);
    w4(rec + 0x8c, 100000); check(raids_json(&f, rd, nm, VT, rec, out, sizeof out) == -1, "a count past the bound refuses");
    w4(rec + 0x8c, 0); check(raids_json(&f, rd, nm, VT, rec, out, sizeof out) == 0 && !strcmp(out, "\"raids\":[],\"n\":0"), "no raids");
    f.prio_off = 0x60; w4(rec + 0x60, 2);
    check(raids_json(&f, rd, nm, VT, rec, out, sizeof out) == 0 && !strcmp(out, "\"raids\":[],\"n\":0,\"priority\":2"), "the priority when proven");
    w4(rec + 0x60, 7); check(raids_json(&f, rd, nm, VT, rec, out, sizeof out) == 0 && !strstr(out, "priority"), "an unknown priority is left out");
    f.prio_off = 0;
    w4(rec + 0x8c, 2); check(raids_json(&f, rd, nm, VT, rec, out, 40) == -1, "an output that does not fit refuses");
    f.ok = 0; check(raids_json(&f, rd, nm, VT, rec, out, sizeof out) == -1, "unresolved facts refuse");
    puts(fails ? "RAIDS FAILED" : "RAIDS ALL PASS");
    return fails != 0;
}
