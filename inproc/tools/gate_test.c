/* gate_test: the module's own build gate (core/policy.c), offline. Nothing here touches a game.
 * usage: gate_test [EXE]
 * Without EXE: a synthetic capability table with every stage-1 capability resolved, once with a verified identity and
 * once with a wrong one. With EXE (a game executable FILE): its real scan, then the same scan with a wrong identity:
 * the byte patterns still match, and posting must still be off with "unsupported_build". */
#include "../core/policy.h"
#include "../core/bindings.h"
#include <fcntl.h>
#include <stdio.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/stat.h>

static int fails = 0;
static void check(const char *name, int ok) {
    printf("%s %s\n", ok ? "PASS" : "FAIL", name);
    if (!ok) fails++;
}

static void all_stage1(caps_table *t) {
    memset(t, 0, sizeof *t);
    for (int i = 0; i < CAP_COUNT; i++) t->cap[i].ok = 1;
    t->cap[CAP_QUEUE_ROOT].extra = 0x90;
    t->speed.range_max = 5;
}

static void gate(const char *label, const caps_table *t, const char *uuid, int want_on) {
    ipc_policy p; memset(&p, 0x5a, sizeof p); /* garbage first: policy_init must set every member it reports */
    policy_init(&p, t, uuid, "set_game_speed,production,events");
    char name[300];
    if (want_on) {
        snprintf(name, sizeof name, "%s: verified identity, posting on (%s)", label, p.post_off_reason);
        check(name, p.build_verified == 1 && p.post_enabled == 1 && p.fam_on[0] == 1);
    } else {
        snprintf(name, sizeof name, "%s: wrong identity %s refuses every post (%s)", label, uuid, p.post_off_reason);
        int fam_off = 1;
        for (int i = 0; i < IPC_ALLOWED_COUNT; i++) if (p.fam_on[i]) fam_off = 0;
        for (int i = 1; i < IPC_ALLOWED_COUNT; i++) if (strcmp(p.fam_reason[i], "unsupported_build")) fam_off = 0;
        check(name, p.build_verified == 0 && p.post_enabled == 0 && fam_off &&
                    !strncmp(p.post_off_reason, "unsupported_build", 17) && !strcmp(p.build, "unverified"));
    }
}

int main(int argc, char **argv) {
    caps_table t; all_stage1(&t);
    check("the verified builds are the field table's builds", POST_BUILDS_COUNT == 4);
    for (int i = 0; i < POST_BUILDS_COUNT; i++) {
        char why[160];
        check(POST_BUILDS[i].version, policy_build(POST_BUILDS[i].uuid, why, sizeof why) == &POST_BUILDS[i]);
    }
    char why[160];
    check("an empty identity is not verified", !policy_build("", why, sizeof why) && strstr(why, "no identity"));
    check("a NULL identity is not verified", !policy_build(NULL, why, sizeof why));
    check("a lower-case identity is not verified (exact match only)", !policy_build("b8bf4554-dc8d-3381-b277-9f4e6230cba5", why, sizeof why));
    /* round 28: the authorisation slot and the type ids come from the resolved binding ids per build (bindings_gen.c) */
    for (int i = 0; i < POST_BUILDS_COUNT; i++) {
        const bind_build *b = bind_build_for(POST_BUILDS[i].uuid);
        check("every verified build has a resolved authorisation slot", b && b->auth_slot && b->ntids > 0);
    }
    check("bindings: 1.19.4.1 slot +0x98", bind_auth_slot("DFA875A5-25BA-35E0-9736-627F8A5C4396", 0x98, why, sizeof why));
    check("bindings: 1.20.1.0 slot +0xa0", bind_auth_slot("B8BF4554-DC8D-3381-B277-9F4E6230CBA5", 0xa0, why, sizeof why));
    check("bindings: the 1.19.4.1 slot on 1.20.1.0 disagrees",
          !bind_auth_slot("B8BF4554-DC8D-3381-B277-9F4E6230CBA5", 0x98, why, sizeof why) && strstr(why, "binding_disagrees"));
    check("bindings: an unknown build's slot is unresolved",
          !bind_auth_slot("B8BF4554-DC8D-3381-B277-9F4E6230CBA6", 0xa0, why, sizeof why) && strstr(why, "binding_unresolved"));
    check("bindings: the speed command's type id", bind_type_id("B8BF4554-DC8D-3381-B277-9F4E6230CBA5", "CSetGameSpeedCommand", 0x2f42, why, sizeof why));
    check("bindings: a wrong type id disagrees",
          !bind_type_id("B8BF4554-DC8D-3381-B277-9F4E6230CBA5", "CSetGameSpeedCommand", 0x2f43, why, sizeof why) && strstr(why, "binding_disagrees"));
    check("bindings: an unknown class is unresolved",
          !bind_type_id("B8BF4554-DC8D-3381-B277-9F4E6230CBA5", "CNoSuchCommand", 1, why, sizeof why) && strstr(why, "binding_unresolved"));
    gate("synthetic", &t, "B8BF4554-DC8D-3381-B277-9F4E6230CBA5", 1);
    gate("synthetic", &t, "B8BF4554-DC8D-3381-B277-9F4E6230CBA6", 0);
    gate("synthetic", &t, "", 0);
    /* bridge c9 (the research notes, Q3): whose event window may be answered. GER = 10, POL = 20 */
    char ew[200];
    check("events: the player's own event (recipient = FROM = player) is answerable", !policy_event_owner(10, 10, 10, 10, ew, sizeof ew));
    check("events: a news window fired by another country (recipient player, FROM = the record's FROM) is answerable",
          !policy_event_owner(10, 20, 20, 10, ew, sizeof ew));
    check("events: another country's window is refused", policy_event_owner(20, 20, 20, 10, ew, sizeof ew) && strstr(ew, "not the player's"));
    check("events: FROM differing from the pending record's is refused", policy_event_owner(10, 20, 30, 10, ew, sizeof ew) && strstr(ew, "FROM"));
    check("events: FROM 0 is refused", policy_event_owner(10, 0, 0, 10, ew, sizeof ew) != NULL);
    check("events: a state-scoped event (recipient 0) is refused", policy_event_owner(0, 20, 20, 10, ew, sizeof ew) && strstr(ew, "state-scoped"));
    check("events: an unreadable player is refused", policy_event_owner(10, 10, 10, 0, ew, sizeof ew) != NULL);
    /* the family stays OFF in auto: events is not live-passed (S8R-EVENTS not run) */
    int ev = -1;
    for (int i = 0; i < IPC_ALLOWED_COUNT; i++) if (!strcmp(IPC_ALLOWED[i], "events")) ev = i;
    check("events: not live-passed, so OFF under auto", ev > 0 && IPC_LIVE_PASSED[ev] == 0);
    if (argc > 1) {
        int fd = open(argv[1], O_RDONLY); struct stat st;
        if (fd < 0 || fstat(fd, &st)) { perror(argv[1]); return 2; }
        const uint8_t *map = mmap(NULL, (size_t)st.st_size, PROT_READ, MAP_PRIVATE, fd, 0);
        scan_image im; caps_table real;
        if (map == MAP_FAILED || !scan_image_open_file(&im, map, (size_t)st.st_size)) { fprintf(stderr, "not an x86_64 Mach-O\n"); return 2; }
        caps_resolve(&im, &real);
        int s1 = real.cap[CAP_POST].ok && real.cap[CAP_POST_LAYOUT].ok && real.cap[CAP_SPEED_CMD].ok;
        printf("image %s: stage-1 scans %s\n", im.uuid, s1 ? "resolved" : "not all resolved");
        if (s1 && policy_build(im.uuid, NULL, 0)) gate("real scan", &real, im.uuid, 1);
        gate("real scan", &real, "00000000-0000-0000-0000-000000000000", 0);
    }
    printf(fails ? "GATE FAILED (%d)\n" : "GATE ALL PASS\n", fails);
    return fails ? 1 : 0;
}
