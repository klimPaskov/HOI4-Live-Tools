/* the typed read-back's store finder (core/typed.c) on synthetic code. Seat T, 10 Dec. */
#include "../core/typed.h"
#include <stdio.h>
#include <string.h>
static int bad;
static void check(int ok, const char *what) { printf("%s %s\n", ok ? "ok  " : "FAIL", what); if (!ok) bad++; }
int main(void) {
    uint32_t d = 0; int w = 0;
    /* mov ecx,[rbx+0x2c]; mov [rax+0x1a0],ecx */
    const uint8_t a[] = {0x90, 0x8b, 0x4b, 0x2c, 0x89, 0x88, 0xa0, 0x01, 0x00, 0x00, 0xc3, 0, 0, 0, 0, 0};
    check(typed_store_after_load(a, sizeof a, 0x2c, &d, &w) && d == 0x1a0 && w == 4, "a dword payload stored at +0x1a0");
    /* movzx eax,byte [rbx+0x2c]; mov [r14+0xec],al */
    const uint8_t b[] = {0x0f, 0xb6, 0x43, 0x2c, 0x41, 0x88, 0x86, 0xec, 0x00, 0x00, 0x00, 0xc3, 0, 0, 0, 0};
    check(typed_store_after_load(b, sizeof b, 0x2c, &d, &w) && d == 0xec && w == 1, "a byte payload stored at +0xec");
    /* mov ecx,[rbx+0x28]; mov [rax+0x60],ecx */
    const uint8_t c[] = {0x8b, 0x4b, 0x28, 0x89, 0x48, 0x60, 0xc3, 0, 0, 0, 0, 0, 0, 0, 0, 0};
    check(typed_store_after_load(c, sizeof c, 0x28, &d, &w) && d == 0x60, "the raid priority shape (+0x28 to +0x60)");
    check(!typed_store_after_load(c, sizeof c, 0x2c, &d, &w), "another payload offset is not matched");
    /* two loads and stores: not proven */
    uint8_t two[32] = {0};
    memcpy(two, a + 1, 9); memcpy(two + 9, a + 1, 9);
    two[9 + 5] = 0xb0;
    check(!typed_store_after_load(two, sizeof two, 0x2c, &d, &w), "two stores of the payload are refused");
    /* a load stored back into the command itself (same base) is no store into the object */
    const uint8_t s[] = {0x8b, 0x4b, 0x2c, 0x89, 0x4b, 0x30, 0xc3, 0, 0, 0, 0, 0, 0, 0, 0, 0};
    check(!typed_store_after_load(s, sizeof s, 0x2c, &d, &w), "a store into the command itself is not the object's field");
    printf(bad ? "TYPED FAILED\n" : "TYPED ALL PASS\n");
    return bad != 0;
}
