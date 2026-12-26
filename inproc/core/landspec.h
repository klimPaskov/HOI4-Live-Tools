/* HOI4 Live Tools in-process module: read-backs of the `typed_land` family (seat T3, 10 Dec): land specials.
 *
 * Every fact is found in the game's own code per build, never typed in:
 *   - scorched earth (CSetScorchedStateCommand): its execution turns the command's tag into the country (tag-to-country,
 *     also the tactic's) and calls the country's own setter with the state and the on/off byte; that setter keeps the
 *     scorched states as a CPdxArray<CState *> in the country (data, count = data + 0xc), the list the command's "can do"
 *     searches. The read: is each state in the player's country's list.
 *   - preferred tactic of the country (CSetPreferredTacticCommand): its execution stores the tactic pointer into the
 *     country (one load of the payload, one store); a tactic's name is at the offset its own name getter (called by the
 *     same execution) returns.
 *   - preferred tactic of a general (CSetArmyLeaderPreferredTacticCommand): its execution stores the payload into the
 *     resolved leader.
 *   - the tactic database: the tactic command's own reader resolves a tactic by index through the database getter (a
 *     lazily built global) and the by-index lookup (data, count): the module lists the tactics by their names. */
#ifndef HOI4LIVE_LANDSPEC_H
#define HOI4LIVE_LANDSPEC_H
#include <stddef.h>
#include <stdint.h>
#include "scan.h"

typedef struct {
    int scorched_ok, tactic_ok, leader_ok, db_ok;
    uint64_t tag2country;            /* unslid: tag -> CCountry *, zero when both commands inline the country tables */
    uint32_t sc_data_off, sc_cnt_off;/* the country's scorched states */
    uint32_t tactic_off;             /* the country's preferred tactic (a const CCombatTactic *) */
    uint32_t name_off;               /* a tactic's name (libc++ std::string) */
    uint32_t leader_tactic_off;      /* a general's preferred tactic */
    uint64_t db_glob;                /* unslid: the global holding the tactic database pointer */
    uint32_t db_data_off, db_cnt_off;
    uint64_t null_glob;              /* unslid: the global holding the null tactic ("no preferred tactic"); 0 = unproven */
    /* the country's running commander abilities (an array of ab_stride-byte entries: the ability +0, the leader +0x10) */
    int ab_ok;
    uint32_t ab_data_off, ab_cnt_off, ab_stride;
    char evidence[240];
} land_facts;

/* sc_exec, tc_exec, lt_exec: the three executions (vtable + 0x58, unslid; 0 = the type did not resolve); tc_reader: the
 * country tactic command's reader (vtable + 0xb8) */
void scan_land_facts(const scan_image *im, uint64_t sc_exec, uint64_t tc_exec, uint64_t lt_exec, uint64_t tc_reader,
                     land_facts *out);
/* ab_exec: CTriggerAbilityCommand's execution (vtable + 0x58, unslid; 0 = unresolved): fills ab_ok / ab_data_off /
 * ab_cnt_off and appends to the evidence */
void scan_land_abilities(const scan_image *im, uint64_t ab_exec, land_facts *out);
int land_ability_list(const uint8_t *code, size_t len, uint32_t *data_off, uint32_t *cnt_off);
/* pure helpers, exported for tools/landspec_test.c */
int land_store_after_load(const uint8_t *code, size_t len, uint32_t payload_off, uint32_t *disp);
int land_list_setter(const uint8_t *code, size_t len, uint32_t *data_off, uint32_t *cnt_off);
#endif
