/* landspec_test: the typed_land read-back finders on synthetic code (seat T3, 10 Dec). The bytes are the shapes the
 * 1.20.1 executions have (tactic: mov rax,[r15+0x28]; mov [r14+0x1330],rax; scorched setter: movsxd rax,[rdi+0x1344] ...
 * mov rdi,[rbx+0x1338]); negative cases prove a second store or a mismatched list refuses. */
#include "../core/landspec.h"
#include <stdio.h>
#include <string.h>

static int fails;
#define CHECK(c, what) do { if (!(c)) { printf("FAIL %s\n", what); fails++; } else printf("ok   %s\n", what); } while (0)

int main(void) {
    uint32_t d = 0, a = 0, c = 0;
    const uint8_t tactic[] = {0x48, 0x89, 0xdf, 0xe8, 1, 2, 3, 4, 0x49, 0x89, 0xc6, 0x49, 0x8b, 0x47, 0x28,
                              0x49, 0x89, 0x86, 0x30, 0x13, 0x00, 0x00, 0x48, 0x89, 0xdf, 0x90, 0x90, 0x90};
    CHECK(land_store_after_load(tactic, sizeof tactic, 0x28, &d) && d == 0x1330, "tactic: the store into the country +0x1330");
    CHECK(!land_store_after_load(tactic, sizeof tactic, 0x30, &d), "tactic: no load of another payload");
    const uint8_t leader[] = {0x49, 0x8b, 0x46, 0x30, 0x48, 0x89, 0x83, 0xd8, 0x0e, 0x00, 0x00, 0x90, 0x90, 0x90};
    CHECK(land_store_after_load(leader, sizeof leader, 0x30, &d) && d == 0xed8, "leader: the store into the leader +0xed8");
    uint8_t twice[sizeof leader * 2];
    memcpy(twice, leader, sizeof leader); memcpy(twice + sizeof leader, leader, sizeof leader);
    CHECK(!land_store_after_load(twice, sizeof twice, 0x30, &d), "two stores: not proven");
    const uint8_t setter[] = {0x55, 0x48, 0x89, 0xe5, 0x48, 0x63, 0x87, 0x44, 0x13, 0x00, 0x00, 0x89, 0xc1, 0x48, 0x85, 0xc0,
                              0x7e, 0x1c, 0x48, 0x8b, 0xbb, 0x38, 0x13, 0x00, 0x00, 0x90, 0x90, 0x90};
    CHECK(land_list_setter(setter, sizeof setter, &a, &c) && a == 0x1338 && c == 0x1344, "scorched: the country's list +0x1338 / +0x1344");
    uint8_t bad[sizeof setter];
    memcpy(bad, setter, sizeof setter); bad[21] = 0x30;
    CHECK(!land_list_setter(bad, sizeof bad, &a, &c), "scorched: a count not data + 0xc refuses");
    /* the running abilities: the append (1.20.1 0x101239013) and the new entry's ability +0 and leader +0x10 */
    uint8_t ab[96] = {0x41, 0x8b, 0x85, 0x20, 0x13, 0, 0, 0x45, 0x8b, 0xb5, 0x24, 0x13, 0, 0, 0x41, 0x8d, 0x5e, 0x01,
                      0x44, 0x39, 0xf0, 0x7e, 0x0f, 0x4d, 0x8b, 0xa5, 0x18, 0x13, 0, 0};
    const uint8_t fill[] = {0x48, 0x6b, 0xd8, 0x58, 0x4d, 0x89, 0x3c, 0x1c, 0x48, 0x8b, 0x7d, 0xc8, 0xe8, 1, 2, 3, 4,
                            0x8b, 0x00, 0x41, 0x89, 0x44, 0x1c, 0x08, 0x90, 0x49, 0x89, 0x44, 0x1c, 0x10};
    memset(ab + 30, 0x90, sizeof ab - 30); memcpy(ab + 40, fill, sizeof fill);
    CHECK(land_ability_list(ab, sizeof ab, &a, &c) && a == 0x1318 && c == 0x1324, "abilities: the country's list +0x1318 / +0x1324");
    ab[3] = 0x28;
    CHECK(!land_ability_list(ab, sizeof ab, &a, &c), "abilities: a capacity not data + 8 refuses");
    ab[3] = 0x20; ab[40 + 25] = 0x90;
    CHECK(!land_ability_list(ab, sizeof ab, &a, &c), "abilities: no leader store at +0x10 refuses");
    printf(fails ? "LANDSPEC FAILED\n" : "LANDSPEC ALL PASS\n");
    return fails != 0;
}
