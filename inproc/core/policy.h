/* HOI4 Live Tools in-process module: the posting policy decided at start (bridge c9, 9 Dec 2026).
 *
 * The module's own post gate. Posting needs, in this order: the running image's build identity (the Mach-O UUID on
 * macOS) on the table of builds whose bindings were verified (POST_BUILDS in policy.c), the launcher's explicit opt-in,
 * and every stage-1 capability resolved by scan. An unknown build refuses every post with the reason
 * "unsupported_build: ..." even when its byte patterns still match: the module fails closed by itself, not only because
 * the MCP server refuses the build first.
 *
 * Portable (no OS headers): the macOS module calls policy_init once its scan is done; tools/gate_test.c calls it with a
 * synthetic capability table and a wrong identity. */
#ifndef HOI4_INPROC_POLICY_H
#define HOI4_INPROC_POLICY_H
#include "caps.h"
#include "ipc.h"

typedef struct {
    const char *uuid;     /* Mach-O LC_UUID, upper case with dashes */
    const char *version;  /* the game version and checksum the bindings were verified on */
    const char *evidence; /* how: offline scan expectations (inproc/test_offline.sh) and the live sessions */
} post_build;

extern const post_build POST_BUILDS[];
extern const int POST_BUILDS_COUNT;

/* The verified build for this identity, or NULL (then *why says unsupported_build and names the identity). */
const post_build *policy_build(const char *uuid, char *why, size_t n);

/* Fill the posting policy from the scan, the build identity and the launcher's opt-in (comma-separated family names).
 * Sets p->build_verified; when the build is not verified, posting is off and every family says why. */
void policy_init(ipc_policy *p, const caps_table *t, const char *uuid, const char *optin);
/* c10: the fast stage-2 limits (HOI4_INPROC_FAST=1 at launch) */
void policy_fast(ipc_policy *p);

/* bridge c9 (the research notes, Q3): whose event window the player may answer. recipient = the country of the window's
 * scope (the player for every window the player sees; 0 for a state-scoped event), from = the window's country field
 * (FROM: the firing country, the player itself for its own events), record_from = the pending record's FROM for the
 * window's id. The answer carries FROM as its country, as the window's own click does; the game's auth compares it with
 * the record's. NULL = answerable; else the reason (written to why). A state-scoped event (recipient 0) is refused: the
 * state-owner read is not built (fail closed; the GUI path answers it). */
const char *policy_event_owner(int32_t recipient, int32_t from, int32_t record_from, int32_t player, char *why, size_t n);
#endif
