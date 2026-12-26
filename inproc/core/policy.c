/* HOI4 Live Tools in-process module: the posting policy decided at start. See policy.h. */
#include "policy.h"
#include <stdio.h>
#include <string.h>

/* Builds whose posting bindings were verified. A new build is added here only after its migration (docs: the
 * HOI4_<version>_UPDATE record), its offline scan expectations in test_offline.sh and a live session; until then the
 * module refuses to post on it. The field table (caps.c FIELDS) lists the same builds for the reads. */
const post_build POST_BUILDS[] = {
    {"DFA875A5-25BA-35E0-9736-627F8A5C4396", "1.19.4.1 f584 macOS",
     "offline scan expectations (inproc/test_offline.sh, every stage-2 type)"},
    {"ED135FE5-CDA8-38E8-8835-3F7381B79974", "1.20.0.0 0c4f macOS",
     "offline scan expectations (inproc/test_offline.sh); live sessions in docs/dev/LIVE_VALIDATION_QUEUE.md"},
    {"B8BF4554-DC8D-3381-B277-9F4E6230CBA5", "1.20.1.0 724a macOS",
     "offline scan expectations (inproc/test_offline.sh); live run live1206b (112 of 112 types resolved)"},
    {"AA9181B3-50A3-3503-86DE-218522A08B7A", "1.20.2.0 1ca0 macOS",
     "offline scan expectations (inproc/test_offline.sh, 131 of 131 types); the live caps cross-check is the next gate"},
    {"A7252CC4-F9B2-3529-9F4A-48228933AE29", "1.20.3.0 e297 macOS (open beta)",
     "offline scan expectations (inproc/test_offline.sh, every stage-2 type); the live caps cross-check is the next gate"},
    {"159A46AC-9085-3693-BBFF-51198B03538C", "1.20.3.0 bb4c macOS (open beta)",
     "offline scan expectations (inproc/test_offline.sh --beta, every stage-2 type); the live caps cross-check is the next gate"},
};
const int POST_BUILDS_COUNT = (int)(sizeof POST_BUILDS / sizeof POST_BUILDS[0]);

const post_build *policy_build(const char *uuid, char *why, size_t n) {
    for (int i = 0; uuid && i < POST_BUILDS_COUNT; i++)
        if (!strcmp(POST_BUILDS[i].uuid, uuid)) {
            if (why && n) snprintf(why, n, "verified: %s", POST_BUILDS[i].version);
            return &POST_BUILDS[i];
        }
    if (why && n)
        snprintf(why, n, "unsupported_build: image %.40s has no verified bindings in this module", uuid && *uuid ? uuid : "(no identity)");
    return NULL;
}

void policy_init(ipc_policy *p, const caps_table *t, const char *uuid, const char *optin) {
    char bwhy[120];
    const post_build *b = policy_build(uuid, bwhy, sizeof bwhy);
    p->build_verified = b != NULL;
    snprintf(p->build, sizeof p->build, "%s", b ? b->version : "unverified");
    p->speed_max = t->speed.range_max; p->min_interval_ms = 200; p->max_per_minute = 60;
    if (!b) { /* first: nothing below can turn posting on for a build the module has no verified bindings for */
        p->post_enabled = 0;
        snprintf(p->post_off_reason, sizeof p->post_off_reason, "%s", bwhy);
    } else if (!ipc_optin_valid(optin, p->post_off_reason, sizeof p->post_off_reason)) p->post_enabled = 0;
    else if (!(t->cap[CAP_POST].ok && t->cap[CAP_QUEUE_ROOT].ok && t->cap[CAP_POST_LAYOUT].ok && t->cap[CAP_SPEED_CMD].ok &&
               t->cap[CAP_FORBID_TLV].ok && t->cap[CAP_GAMESTATE_VTABLE].ok && t->cap[CAP_IDLER_VTABLE].ok)) {
        p->post_enabled = 0;
        snprintf(p->post_off_reason, sizeof p->post_off_reason, "a stage-1 capability did not resolve on this build");
    } else if (t->cap[CAP_QUEUE_ROOT].extra % 8 || t->cap[CAP_QUEUE_ROOT].extra > 0x800) {
        p->post_enabled = 0;
        snprintf(p->post_off_reason, sizeof p->post_off_reason, "queue getter slot implausible");
    } else {
        p->post_enabled = 1;
        snprintf(p->post_off_reason, sizeof p->post_off_reason, "on: %.180s", optin);
    }
    /* stage 1 (speed) and the stage-2 families: each needs its name in the launcher's opt-in and its scans */
    p->fam_on[0] = p->post_enabled && ipc_optin_has(optin, "set_game_speed");
    p->stage2_jobs_per_minute = 600; p->stage2_cmds_per_minute = 2400; p->stage2_min_gap_ms = 50;
    for (int i = 1; i < IPC_ALLOWED_COUNT && i < IPC_MAX_FAMILIES; i++) {
        int named = ipc_optin_has(optin, IPC_ALLOWED[i]), resolved = stage2_family_on(&t->st2, IPC_ALLOWED[i]);
        p->fam_on[i] = p->post_enabled && named && resolved && t->cap[CAP_STAGE2_COMMON].ok;
        snprintf(p->fam_reason[i], sizeof p->fam_reason[i], "%s", p->fam_on[i] ? "on" : !b ? "unsupported_build" :
                 !p->post_enabled ? "posting off" : !named ? "not named in the launcher's opt-in" :
                 "a command type of the family did not resolve on this build");
    }
}

/* c10 fast orders (HOI4_INPROC_FAST=1 at launch): hundreds of unit orders per game hour. The game drains its command
 * queue every frame and its own AI posts hundreds of commands a day; these limits only bound a runaway client. Requests
 * 2 ms apart, 6000 a minute, 60000 commands a minute (from 50 ms, 600 and 2400). Bed BED-fast-reads E4 measures it. */
void policy_fast(ipc_policy *p) {
    p->stage2_min_gap_ms = 2; p->stage2_jobs_per_minute = 6000; p->stage2_cmds_per_minute = 60000;
}

const char *policy_event_owner(int32_t recipient, int32_t from, int32_t record_from, int32_t player, char *why, size_t n) {
    if (player <= 0) snprintf(why, n, "the player's country is unreadable");
    else if (recipient == 0) snprintf(why, n, "a state-scoped event (recipient 0): not answered in process (its state owner is not read)");
    else if (recipient != player) snprintf(why, n, "the event is not the player's country's (recipient %d, player %d)", recipient, player);
    else if (from <= 0 || from != record_from) snprintf(why, n, "the window's FROM %d differs from its pending record's %d", from, record_from);
    else return NULL;
    return why;
}
