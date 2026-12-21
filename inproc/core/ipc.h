/* HOI4 Live Tools in-process module: the local channel and the posting policy (stage 1).
 *
 * A Unix-domain stream socket at a path the launcher chooses (inside the run folder, mode 0700), created mode 0600,
 * every peer checked to be this user (getpeereid) and then to present the token the module writes beside the socket
 * (<sock>.token, 0600, fresh random per game process). Several clients at once, each its own thread, their requests
 * served one at a time in arrival order (none is dropped for another); newline-delimited JSON, protocol v1:
 *   {"v":1,"op":"hello","token":"..."}            -> capabilities, whether posting is enabled and why not, limits
 *   {"v":1,"op":"read"}                           -> date, speed, paused, player (the module's own reads)
 *   {"v":1,"op":"probe"}                          -> runs the main-thread checks without posting anything
 *   {"v":1,"op":"post","cmd":"set_game_speed","speed":N,"id":K}
 *                                                 -> posted or refused (reason), timings, the read-back
 * The policy lives here so it is the same on every OS: a hard allow-list (stage 1: exactly one command), an explicit
 * opt-in by name from the launcher, every field range-checked against the scanned layout, one post in flight, a rate
 * limit, posting switched off for the rest of the process after any refusal the module cannot explain. */
#ifndef HOI4_INPROC_IPC_H
#define HOI4_INPROC_IPC_H
#include <stddef.h>
#include <stdint.h>

#define IPC_PROTOCOL 1

/* c10 seat H: one order of a batch (post_many): the same members as one stage-2 post */
typedef struct {
    const char *op, *objs, *vals, *obj2, *provs, *divs;
    int64_t flag;
    int nobj;
} ipc_order;
#define IPC_MANY_MAX 1024
/* the batch segment (owner-only POSIX shared memory the runtime creates; /hoi4b-...): a header, the request text (one
 * order a line: op TAB objs TAB vals TAB obj2 TAB provs TAB divs TAB flag), then the answers (one JSON object a line,
 * in request order) */
#define IPC_MANY_MAGIC 0x31425048u /* "HPB1" */
typedef struct {
    uint32_t magic, version, count, req_bytes, req_cap, pad;
    uint64_t out_cap, out_bytes;
} ipc_many_header;

typedef struct {
    /* each writes a JSON fragment (members without the braces) into out and returns 1, or 0 on failure */
    int (*hello)(char *out, size_t n);
    int (*read)(char *out, size_t n);
    int (*probe)(char *out, size_t n);
    /* posts set_game_speed(value) after the policy passed; returns 1 posted and read back, 0 refused/failed.
     * *unexplained is set when the failure is one the module cannot explain (posting is then switched off). */
    int (*post_speed)(int64_t value, long id, char *out, size_t n, int *unexplained);
    /* STAGE 2: posts one family command for each listed object (objs, comma-separated hex addresses of own game
     * objects the client read; vals, per-object integers; obj2, a second object (air base, strategic region); flag).
     * Returns 1 when every object was handled (posted and, where the module can, read back), 0 otherwise. */
    /* a stage-2 post whose caller judges the effect itself on a later picture ("rb":"once" in the request) asks the
     * module for its short read-back only (the batch budget); set by the channel for the duration of one post2 call */
    int (*post2)(const char *op, const char *objs, const char *vals, const char *obj2, const char *provs, const char *divs,
                 int64_t flag, long id, char *out, size_t n, int *unexplained);
    /* engineer 73: the battle-plan order tree of one own orders group (army or army group; hex address): a pure read,
     * served whenever the order facts resolved (no opt-in needed: it reads only the player's own orders) */
    int (*orders)(const char *group, char *out, size_t n);
    /* engineer 74: the fronts of an own group's theatre (the CFront sections a plan root binds to): a pure read of the
     * player's own theatre, served whenever the front facts resolved */
    int (*fronts)(const char *group, char *out, size_t n);
    /* engineer 84: the player's own military-industrial organisations (traits, queue, policies, points): a pure read of
     * the player's own country, served whenever the organisation facts resolved */
    int (*mios)(char *out, size_t n);
    /* engineer 122: every diplomatic action class the game has, its key, shape and the op that posts it (or
     * "unsupported:<shape>"): the scan's catalog, no game state read */
    int (*diplomacy_actions)(char *out, size_t n);
    int (*killed)(void);
    void (*log)(const char *json_members);
    /* bridge c9 slice 4: the player's own armies as one structure (core/armies.h), read between two frames: every row
     * (since < 0, or another epoch) or only the rows changed after generation `since` of tracker `epoch` (hex) */
    int (*armies)(const char *epoch, int64_t since, char *out, size_t n);
    /* bridge c9 F73: the intelligence ledger's own view of one country (its tag id) for the player: the game's estimate
     * of its division count (the range the ledger prints, or none without enough intel) and the player's intel levels
     * (civilian, army, navy, air), each from the game's own functions; nothing written, nothing posted */
    int (*intel)(int64_t target_tag, char *out, size_t n);
    /* naval dominance in the listed strategic regions (objs: hex addresses, 1..64) for the player, by the region
     * tooltip's own functions: the player side's and the enemy side's dominance and the player's record */
    int (*dominance)(const char *objs, char *out, size_t n);
    /* surrender progress and limit of the countries with the listed tag ids (1..64), the war view's own functions */
    int (*surrender)(const char *tags, char *out, size_t n);
    /* ---- seat T */
    /* seat T, 10 Dec: the player's own raid instances (core/raids.h): a pure read of the player's own raid record */
    int (*raids)(char *out, size_t n);
    /* seat T, 10 Dec: a typed op's read-back on own objects (core/typed.h): cmd = the op, objs = hex addresses */
    int (*typed_read)(const char *cmd, const char *objs, char *out, size_t n);
    /* seat T: whether the player keeps More Ground Crews in each strategic region (comma-separated region ids) */
    int (*typed_crews)(const char *regions, char *out, size_t n);
    /* ---- seat T3 */
    /* seat T3, 10 Dec: a typed_land read-back (core/landspec.h) on the player's own objects: the scorched states, the
     * country's and generals' preferred tactics, the tactic list by name; nothing written, nothing posted */
    int (*land_read)(const char *cmd, const char *objs, char *out, size_t n);
    /* ---- seat T2 */
    /* seat T2, 10 Dec: a typed_navair op's read-back on own objects (core/navair.h): cmd = the op, objs = hex addresses */
    int (*navair_read)(const char *cmd, const char *objs, char *out, size_t n);
    /* ---- c10 seat H */
    /* the coherent image capture (core/capture.h) into the runtime's shared segment `name` (/hoi4c-...): one
     * main-thread job while the engine allows game-state access; reads only, writes only into the segment */
    int (*capture)(const char *name, char *out, size_t n);
    /* c10 seat H: the orders of a batch prepared, posted in ONE main-thread job (one frame) and answered each: frags[k]
     * (fragcap bytes each) gets order k's answer, oks[k] whether it posted whole, unexplained[k] an unexplained refusal;
     * `out` the batch's own timings. 0 when the batch could not run at all. */
    int (*post_many)(int n, const ipc_order *orders, char *frags, size_t fragcap, int *oks, int *unexplained, long id,
                     char *out, size_t outn);
    /* c10 seat H: the producer (core/capture.h event ring): on = 0 stops it; ring /hoi4e-..., wake /hoi4w-... (named
     * semaphore, optional), segment /hoi4c-... (capture each new hour, optional), every_ms the date check period */
    int (*produce)(int on, const char *ring, const char *wake, const char *segment, int64_t every_ms, char *out, size_t n);
    int (*produce_stats)(char *out, size_t n);
    /* ---- test-bed save load */
    /* TESTS ONLY (core/testload.h): load the save `name` (a file of the game's own save folder) inside the running
     * session, as the in-game load window does; tag = the country the player takes (0: the current player's). Off unless
     * the launcher passed the test-bed lock (HOI4_INPROC_ACCEL=1); never on the posting allow-list. */
    int (*load_save)(const char *name, int64_t tag, char *out, size_t n);
    /* ---- order readiness */
    /* why the game will not run an own order yet (core/oready.h): the game's own readiness check, its reasons as text */
    int (*order_ready)(const char *group, int64_t order_id, char *out, size_t n);
    /* ---- the clock's pause */
    /* {"op":"post","cmd":"set_game_speed","pause":0|1}: the clock family's other control, the pause the pause key and
     * the top bar's button set (core/clock.h: the idler's own toggle, called with the player's reason, single player
     * only); 1 when the pause reads back as asked (also when it already was) */
    int (*post_pause)(int64_t paused, long id, char *out, size_t n, int *unexplained);
    /* ---- the ledger for many countries */
    /* {"op":"intel","targets":"7,25,5"}: the `intel` read for up to 64 tag ids in ONE main-thread job ("rows":[...], each
     * row as the one-target answer or {"target":t,"reason":...}); 1 when the job ran */
    int (*intel_many)(const char *targets, char *out, size_t n);
    /* ---- the decisions read */
    /* {"op":"decisions"}: the player's available decisions with the game's own "can do" each and the country's decision
     * status (in effect, running, cooldown), in ONE main-thread job, nothing posted (macos/decisions.inc) */
    int (*decisions)(char *out, size_t n);
    /* ---- the start probe's witness */
    /* {"op":"witness","objs":"hex,..","span":bytes}: the module's own start-path facts (roots by RTTI, the idler's and the
     * named objects' typed pointer members, the scanned clock fields, the key window's size and scale), a pure read */
    int (*witness)(const char *objs, int64_t span, char *out, size_t n);
} ipc_backend;

#define IPC_MAX_FAMILIES 64 /* 48 families with the advisers rows; room for more */
typedef struct {
    /* bridge c9: the running image's build identity is one this module has verified bindings for (policy.c
     * POST_BUILDS). Checked again on every post by the channel: 0 refuses every post with "unsupported_build". */
    int build_verified;
    char build[64];
    int post_enabled;           /* build verified AND opt-in given AND every capability resolved */
    /* stage 2: per family (IPC_ALLOWED[1..]), opted in by the launcher AND every command type of it resolved */
    int fam_on[IPC_MAX_FAMILIES];
    char fam_reason[IPC_MAX_FAMILIES][120];
    int stage2_jobs_per_minute, stage2_cmds_per_minute, stage2_min_gap_ms;
    char post_off_reason[200];
    int64_t speed_max;          /* exclusive upper bound from the scan (5) */
    long min_interval_ms;       /* between two posts */
    int max_per_minute;
    /* pure reads under their own lock, beside posts (1, the default) or every request under the one request lock (0):
     * set at start from HOI4_INPROC_READS_BESIDE_POSTS ("0" switches it off, without a rebuild); the hello says which */
    int reads_beside_posts;
} ipc_policy;

/* The compiled-in allow-list: stage 1's one command, then the stage-2 FAMILIES. An entry posts only when the
 * launcher's opt-in names it and every scan behind it resolved. IPC_LIVE_PASSED says which entries passed their live
 * session; the backend switch's "auto" uses only those (a family not yet proven live runs only when named explicitly). */
extern const char *const IPC_ALLOWED[];
extern const int IPC_ALLOWED_COUNT;
extern const int IPC_LIVE_PASSED[];
/* the family of a stage-2 op ("air.transfer" -> index of "air"), or -1 */
int ipc_family_of(const char *op);
/* Whether an op is a pure read served under the read lock (never queued behind a post). */
int ipc_pure_read_op(const char *op);
/* 1 if every name in the comma-separated opt-in list is on the allow-list (and the list is not empty). */
int ipc_optin_valid(const char *list, char *why, size_t n);
int ipc_optin_has(const char *list, const char *name);

/* Creates the socket and token, then serves until the kill switch; returns 0 on a setup failure (logged). */
int ipc_serve(const char *sock_path, const ipc_backend *b, ipc_policy *p);

/* bridge c9: the stage a command request reached, in order; every post receipt carries "stage":"<name>".
 * none: nothing was built (a policy refusal, the main thread did not run the job); constructed: the command was
 * built and the game's own "can do" said no; accepted: the game's own check said yes but nothing was queued (a
 * check-only request, or Post dropped it); queued: Post took it; executed: the module's own read-back saw the effect.
 * verified is never written by the module: it is the MCP side's own read-back from game memory. */
enum { IPC_STAGE_NONE, IPC_STAGE_CONSTRUCTED, IPC_STAGE_ACCEPTED, IPC_STAGE_QUEUED, IPC_STAGE_EXECUTED, IPC_STAGE_VERIFIED };
extern const char *const IPC_STAGE_NAMES[];

/* bridge c9: request identity. A post may carry "rid" (1..64 of A-Z a-z 0-9 . _ : -), the tool's request id. The
 * channel keeps the receipts of the last IPC_RID_KEEP requests that reached the game path (any stage but none), for
 * the life of the game process and across reconnects: the same rid with the same request returns the first receipt
 * with "replayed":true and posts nothing; the same rid with a different request is refused (rid_conflict). A request
 * refused before the game path (policy, rate limit, main thread not run) is not kept: its retry may post. */
#define IPC_RID_MAX 64
/* bridge c9 slice 4: one answer's fragment. The armies read answers every own division in one line (about 190 bytes a
 * division, 1500 at most; the worst case, every name and number at its longest, is 543 KB: tools/armies_test.c checks
 * it fits); 64 KiB held about 340 divisions, fewer than a 1941 Germany has. */
#define IPC_FRAG_MAX (768 * 1024)
#define IPC_RID_KEEP 64
int ipc_rid_valid(const char *rid);

/* Exposed for the offline test: parse one request line into at most 8 members (strings or integers). */
typedef struct { char key[24]; char str[8192]; int64_t num; int is_num; } ipc_member; /* 8 KiB: a front's province list */
int ipc_parse(const char *line, ipc_member *m, int max);
/* The bundle made ahead (ipc.c): the producer's new hour starts it (never runs it); pure helpers for the offline test. */
void ipc_bundle_hour(int32_t hour);
int ipc_pb_same(const ipc_member *a, int na, const ipc_member *b, int nb);
int ipc_pb_predict(const ipc_member *m, int nm, const char *ans, ipc_member *out, int cap);
extern int ipc_rb_once;
#endif
