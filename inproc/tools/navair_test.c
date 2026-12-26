/* the typed_navair read-back finder (core/navair.c) on synthetic code laid out as the 1.20.1.0 executions. Seat T2. */
#include "../core/navair.h"
#include <stdio.h>
#include <string.h>
#define BASE 0x1000ULL
static uint8_t mem[0x1000];
static const uint8_t *get(const void *ctx, uint64_t a, size_t n) {
    (void)ctx;
    return a >= BASE && a + n <= BASE + sizeof mem ? mem + (a - BASE) : NULL;
}
static void put(uint64_t a, const uint8_t *b, size_t n) { memset(mem + (a - BASE), 0xcc, 0x200); memcpy(mem + (a - BASE), b, n); }
static int bad;
static void check(int ok, const char *what) { printf("%s %s\n", ok ? "ok  " : "FAIL", what); if (!ok) bad++; }
int main(void) {
    uint32_t d = 0; int w = 0, s;
    /* day/night: call lookup; lea rcx,[rax-0x10]; test; cmovne rax,rcx; movzx ecx,byte [rbx+0x2c]; mov [rax+0xa0],cl; pop rbp; ret */
    const uint8_t dn[] = {0x48, 0x8d, 0x48, 0xf0, 0x48, 0x85, 0xc0, 0x48, 0x0f, 0x45, 0xc1, 0x0f, 0xb6, 0x4b, 0x2c,
                          0x88, 0x88, 0xa0, 0x00, 0x00, 0x00, 0x5d, 0xc3};
    put(BASE, dn, sizeof dn);
    s = navair_store_with(get, NULL, BASE, 0x2c, 0x10, &d, &w);
    check(s == 'a' && d == 0xa0 && w == 1, "a byte stored into the class start (the execution subtracts the hint)");
    /* the same without the subtraction: the field is past the reference base */
    put(BASE, dn + 11, sizeof dn - 11);
    s = navair_store_with(get, NULL, BASE, 0x2c, 0x10, &d, &w);
    check(s == 'a' && d == 0xb0, "a store into the reference base adds the hint");
    /* engagement: mov r15d,[rbx+0x40]; mov rdi,r13; call; cmp r15d,eax; cmovg eax,r15d; mov [r13+0x37c],eax */
    const uint8_t en[] = {0x44, 0x8b, 0x7b, 0x40, 0x4c, 0x89, 0xef, 0xe8, 0x00, 0x01, 0x00, 0x00, 0x44, 0x39, 0xf8,
                          0x41, 0x0f, 0x4f, 0xc7, 0x41, 0x89, 0x85, 0x7c, 0x03, 0x00, 0x00, 0x5d, 0xc3};
    put(BASE, en, sizeof en);
    s = navair_store_with(get, NULL, BASE, 0x40, 0x10, &d, &w);
    check(s == 'b' && d == 0x38c && w == 4, "a clamped dword (cmovg) stored past the reference base");
    /* underway: lea rdi,[rax-0x10]; movzx esi,byte [rbx+0x40]; call S; S: push rbp; mov rbp,rsp; push r15; mov [rdi+0x460],sil */
    const uint8_t uw[] = {0x48, 0x8d, 0x78, 0xf0, 0x0f, 0xb6, 0x73, 0x40, 0xe8, 0xf3, 0x01, 0x00, 0x00, 0x5d, 0xc3};
    put(BASE, uw, sizeof uw);
    const uint8_t st[] = {0x55, 0x48, 0x89, 0xe5, 0x41, 0x57, 0x40, 0x88, 0xb7, 0x60, 0x04, 0x00, 0x00, 0xc3};
    memcpy(mem + 0x200, st, sizeof st); /* BASE + 0xd + 0x1f3 = BASE + 0x200 */
    s = navair_store_with(get, NULL, BASE, 0x40, 0x10, &d, &w);
    check(s == 'c' && d == 0x460 && w == 1, "a byte passed to the object's own setter");
    /* auto home base: movzx esi,byte [rbx+0x2c]; mov rdi,rax; jmp S; S: push rbp; mov rbp,rsp; cmp [rdi+0xf4],sil; je; mov [rdi+0xf4],sil */
    const uint8_t ah[] = {0x0f, 0xb6, 0x73, 0x2c, 0x48, 0x89, 0xc7, 0x5d, 0xe9, 0xf3, 0x01, 0x00, 0x00};
    put(BASE, ah, sizeof ah);
    const uint8_t st2[] = {0x55, 0x48, 0x89, 0xe5, 0x40, 0x38, 0xb7, 0xf4, 0x00, 0x00, 0x00, 0x74, 0x07, 0x40, 0x88, 0xb7,
                           0xf4, 0x00, 0x00, 0x00, 0x5d, 0xc3};
    memcpy(mem + 0x200, st2, sizeof st2); /* BASE + 0xd + 0x1f3 */
    s = navair_store_with(get, NULL, BASE, 0x2c, 0x10, &d, &w);
    check(s == 'c' && d == 0x104 && w == 1, "a tail jump to a setter that compares first (into the reference base)");
    /* wing priority: mov esi,[rbx+0x2c]; add rax,-0x10; pop rbp; jmp S, and the NEXT function loads +0x2c again (the
     * tail jump ends this one) */
    memset(mem, 0x90, 0x400);
    const uint8_t wp[] = {0x8b, 0x73, 0x2c, 0x48, 0x83, 0xc0, 0xf0, 0x5d, 0xe9, 0xf4, 0x01, 0x00, 0x00,
                          0x55, 0x48, 0x89, 0xe5, 0x8b, 0x43, 0x2c, 0x5d, 0xc3};
    put(BASE, wp, sizeof wp);
    const uint8_t st3[] = {0x55, 0x48, 0x89, 0xe5, 0x89, 0x77, 0x24, 0x5d, 0xc3};
    memcpy(mem + 0x201, st3, sizeof st3); /* BASE + 0xd + 0x1f4 */
    s = navair_store_with(get, NULL, BASE, 0x2c, 0x10, &d, &w);
    check(s == 'c' && d == 0x24 && w == 4, "a tail jump ends the function; the setter's dword store, the base adjusted");
    /* Two inlined stores with the clamp shared by the two branches. */
    const uint8_t priority[] = {0x8b,0x53,0x2c, 0x89,0x50,0x24, 0x85,0xd2, 0x78,0x0c, 0x31,0xc0,
                                0x8b,0x53,0x2c, 0x89,0x50,0x24, 0x85,0xd2, 0x79,0xf4, 0x31,0xc9, 0x89,0x48,0x24, 0x5d,0xc3};
    put(BASE, priority, sizeof priority);
    s = navair_store_with(get, NULL, BASE, 0x2c, 0, &d, &w);
    check(s == 'a' && d == 0x24 && w == 4, "wing priority: both paths and clamp agree");
    mem[26]++;
    check(!navair_store_with(get, NULL, BASE, 0x2c, 0, &d, &w), "a different clamp field is refused");
    /* A zero flag and a nonzero flag both jump back to the same byte store. */
    const uint8_t reinforce[] = {0x0f,0xb6,0x43,0x40, 0x41,0x88,0x85,0x9f,4,0,0,
                                 0x0f,0xb6,0x43,0x40, 0x84,0xc0, 0x74,6, 0x0f,0x85,0xeb,0xff,0xff,0xff,
                                 0x31,0xc0, 0xe9,0xe4,0xff,0xff,0xff, 0x5d,0xc3};
    put(BASE, reinforce, sizeof reinforce);
    s = navair_store_with(get, NULL, BASE, 0x40, 0x10, &d, &w);
    check(s == 'a' && d == 0x4af && w == 1, "auto-reinforcement: repeated load and shared byte store");
    mem[28]++;
    check(!navair_store_with(get, NULL, BASE, 0x40, 0x10, &d, &w), "a branch missing the store is refused");
    /* two loads of the payload: not proven */
    const uint8_t two[] = {0x0f, 0xb6, 0x4b, 0x2c, 0x88, 0x88, 0xa0, 0x00, 0x00, 0x00, 0x0f, 0xb6, 0x4b, 0x2c, 0x88, 0x88,
                           0xa4, 0x00, 0x00, 0x00, 0x5d, 0xc3};
    put(BASE, two, sizeof two);
    check(!navair_store_with(get, NULL, BASE, 0x2c, 0x10, &d, &w), "two loads of the payload are refused");
    check(!navair_store_with(get, NULL, BASE, 0x30, 0x10, &d, &w), "another payload offset is not matched");
    /* a store back into the command itself is no object field */
    const uint8_t self[] = {0x8b, 0x4b, 0x2c, 0x89, 0x4b, 0x30, 0x5d, 0xc3};
    put(BASE, self, sizeof self);
    check(!navair_store_with(get, NULL, BASE, 0x2c, 0x10, &d, &w), "a store into the command itself is refused");
    printf(bad ? "NAVAIR FAILED\n" : "NAVAIR ALL PASS\n");
    return bad != 0;
}
