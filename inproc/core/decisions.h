/* HOI4 Live Tools in-process module: the player's decisions without the decisions view (a pure read).
 *
 * Everything below is found per build by scanning the executable, never copied between builds:
 *   - the decision database: TGameItemDatabase<CDecisionDatabase>::_pInstance (the image's own symbol) and its
 *     CPdxArray<CDecision*> (the offset the database's FindInArray<CDecision> reads, reached from the select-decision
 *     command's deserializer, which calls it);
 *   - the decision's availability for a country: the function the select-decision command's own "can do" calls first,
 *     the one that opens the "is_available" profiling scope (category and decision allowed for the country);
 *   - the country's CDecisionStatus pointer: the getter that "can do" calls on the country (mov rax,[rdi+D]; ret);
 *   - inside the status: the list of decisions in effect (the first array its own writer, vtable +0x18, tests) and the
 *     two object lists the writer saves next; their entries are told apart at run time by their exact class
 *     (CDecisionInstance: a running decision; CDecisionCooldown: a cooldown, its int after the decision pointer);
 *   - the decision's key (the std::string the cooldown's writer saves, decision + D).
 * Whether a decision can be taken now is the game's own "can do" of CSelectDecisionCommand, run on a command the game's
 * factory built (the decisions.take row), nothing posted. */
#ifndef HOI4LIVE_DECISIONS_H
#define HOI4LIVE_DECISIONS_H
#include <stdint.h>
#include "scan.h"

typedef struct {
    int ok;
    char evidence[240];
    uint64_t db_inst;        /* unslid address of the database's instance pointer */
    uint32_t arr_off;        /* the database's CPdxArray<CDecision*> (data pointer; count at +0xc) */
    uint64_t vt_decision, vt_instance, vt_cooldown, vt_status; /* unslid primary vtables */
    uint64_t is_available;   /* unslid: bool (CDecision *, const CCountryTag *) */
    uint32_t key_off;        /* the decision's key (libc++ std::string) */
    uint32_t item_dec_off;   /* a cooldown's CDecision pointer */
    uint32_t instance_dec_off, timed_off; /* running decision pointer and separate timed list, if present */
    uint32_t cd_days_off;    /* the cooldown's int (days left, as the take creates it: max(1, cooldown)) */
    uint32_t status_off;     /* the country's CDecisionStatus pointer */
    uint32_t taken_off;      /* status: CPdxArray<CDecision*> of the decisions in effect (count at +0xc) */
    uint32_t list_off[2];    /* status: the two object lists its writer saves after the first */
    uint32_t allowed_off;    /* status: CPdxArray<CDecision*> of the decisions whose `allowed` passed for the country (count
                              * at +0xc): the list the select-decision command's authorisation slot requires ("decision X
                              * is not allowed for TAG") and the panel walks; never the whole database */
    uint32_t allowed_slot;   /* the command vtable slot that reads it (evidence) */
    uint64_t visible_fn;     /* unslid: bool (CDecision *, const CCountryTag *): the category's and the decision's `visible`
                              * (the "should_show" scope) in the country's scope, as the panel's row state asks it */
} dec_facts;

/* select_vtable: CSelectDecisionCommand's primary vtable (unslid); valid_slot: the "can do" slot */
int scan_decisions(const scan_image *im, uint64_t select_vtable, uint32_t valid_slot, dec_facts *f);

#endif
