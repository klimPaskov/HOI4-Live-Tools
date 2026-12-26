/* HOI4 Live Tools in-process module: the capability table (stage 0 reads, stage 1 command layer).
 * One entry per capability, resolved at load by scanning (or, for object field offsets that no scan derives yet,
 * from a per-build table keyed by the image UUID). A capability that does not resolve is off; nothing that depends
 * on it runs, and the external runtime keeps serving that need. */
#ifndef HOI4_INPROC_CAPS_H
#define HOI4_INPROC_CAPS_H
#include "cmd2.h"
#include "decisions.h"

enum {
    CAP_POST,            /* CCommandQueue::Post (not called in stage 0) */
    CAP_QUEUE_ROOT,      /* the idler global the UI posts through, and the queue getter's vtable slot */
    CAP_RESEARCH_FACTORY,/* CCommandHelper<CSetResearchCommand>::CommandRegistrator::Create (not called in stage 0) */
    CAP_RESEARCH_VTABLE,
    CAP_RESEARCH_TYPE_ID,
    CAP_GAMESTATE_VTABLE,/* RTTI 17CCurrentGameState: finds the game-state root by dynamic type */
    CAP_IDLER_VTABLE,    /* RTTI 12CInGameIdler */
    CAP_FIELDS,          /* per-build field offsets for the three stage-0 reads */
    /* stage 1: what posting ONE command the UI's way needs, each proven from the game's code (core/cmd.c) */
    CAP_POST_LAYOUT,     /* what Post checks and stamps: gate slot, sender source, server, auth slot */
    CAP_SPEED_CMD,       /* CSetGameSpeedCommand: layout, range, Post's gate and auth for it, the read-back field */
    CAP_FORBID_TLV,      /* the game's thread-local _ThreadForbidCount accessor */
    /* stage 2: the generic command builder (core/cmd2.c) */
    CAP_STAGE2_COMMON,   /* validity slot, Post's executing byte, the per-frame gate's player-tag field, handles */
    CAP_COUNT
};

typedef struct {
    const char *uuid, *version;
    uint64_t date, speed, player_tag;   /* CCurrentGameState fields */
    uint64_t paused;                    /* CInGameIdler field */
    uint64_t tag_db_global;             /* unslid image address of the tag name array root */
    uint64_t tag_stride;
    uint64_t country_index, countries; /* when the country lookup was inlined */
} caps_fields;

typedef struct {
    scan_cap cap[CAP_COUNT];
    const caps_fields *fields;          /* NULL: unknown build, reads off */
    post_layout post;
    speed_cmd speed;
    forbid_tlv forbid;
    stage2_table st2;
    scan_cap intel[3];
    scan_cap surrender[2];              /* surrender progress, surrender limit (not in CAP_COUNT) */
    dec_facts dec;                      /* the decisions read without the view (core/decisions.h; not in CAP_COUNT) */
    scan_cap clock[4];                  /* [2] the toggle's gate (started byte, holder), [3] the game's start step */
    uint64_t gate_fn, gate_gs_global;   /* the gate's predicate and the global it reads (unslid) */
    /* clock[0] the idler's pause toggle (slot, pause byte), clock[1] the update-in-progress byte
                                         * (core/clock.h; not in CAP_COUNT) */
    scan_cap dominance[3];              /* naval dominance: own side, enemy side, record lookup (not in CAP_COUNT) */                  /* bridge c9 F73: ledger army getter, intel level, tag index (not in CAP_COUNT) */
} caps_table;

/* Resolve every capability on an image view. Returns the number resolved. */
int caps_resolve(const scan_image *im, caps_table *t);
/* The whole table as one JSON object (buf >= 8 KiB). */
const char *caps_json(const scan_image *im, const caps_table *t, char *buf, size_t n);
#endif
