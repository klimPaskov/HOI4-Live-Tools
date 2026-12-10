/* HOI4 Live Tools in-process module: the player's own raid instances (seat T, 10 Dec; 1.20.1.0 static analysis).
 *
 * Every fact is read from the code that uses it, never a literal:
 *   - the country's raid list as the raid-create "can do" walks it ("not allowed to create multiple raids against
 *     same target"): game state +mgr_off (the raid manager) -> per_country(manager, &tag) (the game's own lookup) ->
 *     the country's raid record; its instances (NRaids::CRaidInstance *) +list_off, count +cnt_off (the "raid against
 *     this target" check right after the lookup reads them);
 *   - an instance's phase +phase_off (the risk command's "can do": phase < IN_PROGRESS), risk +risk_off and auto-launch
 *     +al_off (the risk and auto-launch commands' executions store their value there), auto-complete +ac_off (the
 *     auto-complete execution's setter stores its byte there), its raid type +type_off and the type's token +tok_off
 *     (the instance's save writer names the type through the token getter, which jumps to tok2str);
 *   - the instance's exact vtable (RTTI N6NRaids13CRaidInstanceE).
 * The phase, risk and auto-launch names are the engine's own enum spellings (its save writer writes them); they are
 * engine enums, not game content. */
#ifndef HOI4LIVE_RAIDS_H
#define HOI4LIVE_RAIDS_H
#include <stddef.h>
#include <stdint.h>
#include "scan.h"

typedef struct {
    int ok;
    uint64_t per_country, tok2str, vt_inst, writer; /* unslid */
    uint32_t mgr_off, list_off, cnt_off, phase_off, risk_off, al_off, ac_off, type_off, tok_off;
    uint32_t prio_off; /* the record's raid priority (the priority command's execution); 0 = not proven */
    char evidence[400];
} raid_facts;

/* risk_exec / al_exec / ac_exec: the three commands' executions; risk_valid: the risk command's "can do" (all unslid,
 * 0 when the command did not resolve) */
void scan_raid_facts(const scan_image *im, uint64_t risk_exec, uint64_t al_exec, uint64_t ac_exec, uint64_t risk_valid,
                     raid_facts *o);

typedef int (*raid_rd)(uint64_t addr, void *buf, size_t n);
/* tok2str(token) -> the game's const std::string * of that token, or 0 */
typedef uint64_t (*raid_name)(int32_t token);
/* the record's instances as JSON rows ("raids":[...],"n":N); vt = the slid instance vtable. Returns the row count, -1
 * when an instance is not what the facts say (nothing guessed) or the output does not fit. */
int raids_json(const raid_facts *f, raid_rd rd, raid_name nm, uint64_t vt, uint64_t record, char *out, size_t cap);

const char *raid_phase_name(int32_t v);
const char *raid_risk_name(int32_t v);
const char *raid_auto_launch_name(int32_t v);
#endif
