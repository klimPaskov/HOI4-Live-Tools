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
#endif
