/* HOI4 Live Tools in-process module: the local channel and the posting policy. See ipc.h. POSIX (macOS, Linux). */
#ifdef __linux__
#define _GNU_SOURCE /* SO_PEERCRED, struct ucred */
#endif
#include "ipc.h"
#include "mainjob.h"
#include <errno.h>
#include <fcntl.h>
#include <poll.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/mman.h>
#include <sys/stat.h>
#include <sys/un.h>
#include <time.h>
#include <unistd.h>
#include <pthread.h>

const char *const IPC_ALLOWED[] = {"set_game_speed", "production", "air", "airwing", "production2", "orders", "orders2", "units", "picks", "events", "decisions", "diplomacy", "holds", "research", "politics", "construction", "training", "mio", "navy", "doctrine", "projects", "navyhq", "move", "raids", "diplomacy2", "leader", "faction", "decrypt", "cfocus", "faction2", "exercise", "occupation", "ability", "promote", "railway",
    /* ---- seat T */
    "typed",
    /* ---- seat T3 */
    "typed_land",
    /* ---- seat T2 */
    "typed_navair",
    /* ---- command rows */
#define G_FAMILY(name) name,
#include "gcmd_all.inc"
#undef G_FAMILY
};
/* counted, so no seat edits a shared number */
const int IPC_ALLOWED_COUNT = (int)(sizeof IPC_ALLOWED / sizeof IPC_ALLOWED[0]);
/* airwing (engineer 71, 24 Nov): split, merge, disband, attach, detach, region by id / hold; OFF in auto until its
 * live session (S3-AIRWING in docs/dev/LIVE_VALIDATION_QUEUE.md) passes */
const int IPC_LIVE_PASSED[] = {1 /* S1, 23 Nov */, 1 /* S2 production, 24 Nov */, 1 /* S2 air, 24 Nov */,
                                1 /* airwing (S3-AIRWING PASSED live 28 Nov 2026, o96a 1940 + s96b 1936: hold, region by id
                                   * over no-base regions 22-145 ms, range refusals unposted, split, merge, attach, disband,
                                   * a running soak; a merge the game cannot shrink further reads NotApplied) */,
                                1 /* production2: add line, priority (S3-PROD2 PASSED live 28 Nov 2026, o96a + s96b: add
                                   * with a design 65-149 ms, the line lands at the bottom, top/up/down/bottom, a running
                                   * soak) */,
                                1 /* orders (engineer 73): delete, execute, set_path, new_front (S4-ORDERS PASSED live 27 Nov
                                   * 2026, s45a/s89a/s89b: tree read = external read, execute/delete, new_front = the X
                                   * stroke's arrow and line with the same 24 divisions, 20 set_path 17 ms median,
                                   * refusals unposted; the 20-day war comparison O7 is read in the runs) */,
                                1 /* orders2 (engineer 74): new_root, assign, unassign, fallback, edit_root, invasion/paradrop
                                   * target, spearhead (S5-PLAN PASSED live 27 Nov 2026, s89b: a root = the Z click's order
                                   * field by field, fallback = the C stroke's fallback + area pair, spearhead, unassign;
                                   * assign of a division in no army is refused by the module; invasion/paradrop target not
                                   * exercised live) */,
                                1 /* units (engineer 75): new army, transfer, leader, rename, army group new / into / out of,
                                   * delete a shell (S6-UNITS PASSED live 24 Nov 2026) */,
                                1 /* picks (engineer 75): a national focus (S7-PICKS PASSED live: F1/F2a/F4 s7l 24 Nov,
                                   * F3 running o96a 28 Nov 2026, 42 ms) */,
                                1 /* events (engineer 76): the answer of an open event window (S8-EVENTS stopped live 24 Nov
                                   * 2026: the answer executed but the window stayed open; engineer 142, 29 Nov: the module
                                   * now clears the window's gate byte after Post as the click does). PASSED live 13-14 Dec
                                   * 2026 on 1.20.2.0 (AA9181B3): 34 answers posted, 34 executed, window gate cleared each
                                   * time, main wait 22-29 ms, read-back 25-31 ms, in the core's K1 Poland opening, R39 1939
                                   * declaration and R36 1936 start beds on builds a2163817, 19c33e28, 79e5e139 */,
                                1 /* decisions (engineer 76): an untargeted decision (S9-DECISIONS PASSED live 24 Nov 2026) */,
                                1 /* diplomacy (engineer 78): guarantee, ask / offer military access, non-aggression pact,
                                   * improve relations, declare war on an own war goal (S10-DIPLOMACY PASSED live 24 Nov
                                   * 2026, s81b: improve relations 93 ms, declare war on Poland 200 ms, refusals unposted) */,
                                1 /* holds (engineer 79): an area-defence order, one map click per state (S11-HOLDS PASSED
                                   * live 24 Nov 2026, s81b/s81c: new order, three states, refusals, states into the army's
                                   * standing order paused and running) */,
                                1 /* research (engineer 79): a technology into a research slot (S12-RESEARCH PASSED live
                                   * 24 Nov 2026, s81b: start, replace, refusals, running) */,
                                1 /* politics (engineer 79): a law / an idea slot (S13-POLITICS PASSED live 24 Nov 2026,
                                   * s81b/s81c: trade and conscription laws Verified after the settle window, refusals) */,
                                1 /* construction (engineer 82): add in a state or on a province (supply hubs included),
                                   * remove a line, move a line (S14-CONSTRUCTION PASSED live 28 Nov 2026, s96b 1936: add
                                   * 35-441 ms, a supply node on a province, an inland naval base refused unposted, move
                                   * top/up/down/bottom, remove, running; a count over the free slots is posted whole and
                                   * the game keeps what fits: read back Diverged) */,
                                1 /* training (engineer 82): a training queue of a template, its series, lines, location,
                                   * deploy, cancel (S15-TRAINING STOPPED live 28 Nov 2026, s96b: count 7 queued 9 lines,
                                   * the add_lines posts of 5 and 1 gave 8 and the receipt read Verified as added >= count;
                                   * a create whose add_lines the game refused left a 1-line queue while the tool said
                                   * nothing was posted). PASSED live on 1.20.2.0 under the trial switch: one
                                   * line posted at a time, the tool reads the queue back: count 3 gave lines 0 -> 3 and
                                   * count 7 gave 3 -> 10, 12 module posts (create, series, add_lines, location), 0 refused */,
                                1 /* mio (engineer 84): an organisation's trait queue / unlock, its policy, a production
                                   * line's organisation (S16-MIO PASSED live 27 Nov 2026, s89c: unlock 0.9 s / 14 ms post
                                   * (GUI 34.6 s), queue, trait_indices of 3, policy refused by the window's gate unposted,
                                   * running; the line's organisation not exercised) */,
                                1 /* navy (engineer 85): task force missions, merge, a fleet's sea regions, its admiral,
                                   * task forces into a fleet (S17-NAVY PASSED live 28 Nov 2026, o96a 1940: regions
                                   * add/remove, missions 3/1/0, admiral assign/unassign/move, a task force into a fleet,
                                   * merge Diverged when not all in one port, running) */,
                                1 /* doctrine (engineer 85): a grand doctrine, a subdoctrine into a track slot
                                   * (S18-DOCTRINE D2/D3 PASSED live 28 Nov 2026, s115a; S29 D1/D2 PASSED s129a: Grand
                                   * Battleplan replacing Mobile Warfare Verified 0.18 s, repeat already_adopted) */,
                                1 /* projects (engineer 85): a facility's project start / stop, its scientist attach /
                                   * unattach (S19-PROJECTS). PASSED live on 1.20.2.0: attach and start posted, the tool read
                                   * the scientist assigned and the project started */,
                                0 /* navyhq (engineer 102, 28 Nov): an admiral to a naval headquarters (S20-NAVYHQ; no
                                   * read gives a headquarters' address yet) */,
                                1 /* move (engineer 105, 28 Nov): a division's move order to a province, the right click's
                                   * CMoveCommand (S20-MOVE PASSED live: M1-M5 s115a 28 Nov, receipts s126a 9/9, FINISH F1-F3
                                   * s163a/s163b 29 Nov 2026: a division standing in the target while marching away is ordered
                                   * back, a repeat sends nothing, save + plain reload) */,
                                0 /* raids (engineer 118, 28 Nov): a prepared raid's Launch and Cancel (S23-RAID; raid
                                   * creation and the raid instance read are not built yet) */,
                                0 /* diplomacy2 (engineer 122, 28 Nov): every other diplomatic action class the game has
                                   * whose player constructor has a known shape, found by the module's catalog (embargo,
                                   * docking rights, air base access, licences access, autonomy, peace proposal ...);
                                   * the diplomacy session S27-DIPLOMACY-ANY) */,
                                0 /* leader (engineer 127, 28 Nov): a general's assignable trait by its key, the trait
                                   * tree's own CLearnTraitCommand (S31-TRAIT) */,
                                1 /* faction (engineer 131, 28 Nov): a faction goal by its key into a free slot, become the
                                   * faction's spymaster (S32-FACTION). PASSED live on 1.20.2.0: a faction goal posted 1,
                                   * executed 1 (the spymaster post not yet seen executed) */,
                                1 /* decrypt (engineer 133, 28 Nov): start or stop decrypting a country's cipher, activate a
                                   * broken cipher's bonuses (S33-DECRYPT T1-T6 PASSED live 29 Nov 2026, s141B; T7/T8, the
                                   * activation, wait for a broken cipher) */,
                                1 /* cfocus (engineer 133, 28 Nov): set or drop the continuous focus (S34-CFOCUS T1-T5, T7
                                   * PASSED live 29 Nov 2026, t141E; the T6 reply class fixed after it; T8/T9 open) */,
                                0 /* faction2 (engineer 136, 28 Nov): an own political advisor into a faction intelligence
                                   * slot, an own facility into the faction's joint research, an own scientist into a
                                   * joint research facility (S36-FACTION2) */,
                                1 /* exercise (engineer 136, 28 Nov): start or stop an army's exercise, stop at the training
                                   * maximum (S37-EXERCISE T1/T3/T4 PASSED live 29 Nov 2026, s141A; the T2 repeat now answers
                                   * nothing_to_change; T5 army group and T6 refusal open) */,
                                0 /* occupation (engineer 144, 29 Nov): the occupation law of one occupied state, the
                                   * state view's own CSetStateOverrideOccupationPolicyCommand (S40-OCCSTATE) */,
                                0 /* ability (engineer 144, 29 Nov): a commander ability by the army card's own
                                   * CTriggerAbilityCommand (S41-ABILITY) */,
                                1 /* promote (engineer 149, 29 Nov: split from `leader` so the promotion, which passed, does
                                   * not wait on the trait step): a general to field marshal by the leader list's own
                                   * CPromoteUnitLeaderCommand (S31-TRAIT T6 PASSED live 29 Nov 2026, s141A: command power
                                   * 54 -> 14) */,
                                1 /* railway (engineer 159, 29 Nov): a railway along a province path by the construction
                                   * view's own CBuildRailwayCommand (S43-RAILWAY PASSED live 29 Nov 2026, s163a 1939: T0-T7,
                                   * queued lines read back, railway_queued on a repeat, remove, refusals unposted) */,
    /* ---- seat T */
                                0 /* typed (seat T, 10 Dec): the base game's settings without a tool (cohesion, carrier
                                   * sticky area, line conversion, fleet home base, raid priority, ground crews; S-TYPED,
                                   * one scenario for all) */,
    /* ---- seat T3 */
                                0 /* typed_land (seat T3, 10 Dec): land specials (scorched earth, preferred tactics of
                                   * the country and of a general; S-TYPED, one scenario for all) */,
    /* ---- seat T2 */
                                0 /* typed_navair (seat T2, 10 Dec): fleet and air wing settings without a tool (task force
                                   * engagement, underway replenishment, auto-reinforcement; wing day/night and
                                   * aggressiveness); S-TYPED, the same scenario */,
    /* ---- command rows: every command-row family starts OFF in auto until its live bed passes */
#define G_FAMILY(name) 0,
#include "gcmd_all.inc"
#undef G_FAMILY
};
_Static_assert(sizeof IPC_LIVE_PASSED / sizeof IPC_LIVE_PASSED[0] == sizeof IPC_ALLOWED / sizeof IPC_ALLOWED[0],
               "IPC_LIVE_PASSED needs one entry per IPC_ALLOWED family");
/* every family has a switch: the advisers rows made the 48th family, the old table's last place */
_Static_assert(sizeof IPC_ALLOWED / sizeof IPC_ALLOWED[0] <= IPC_MAX_FAMILIES, "raise IPC_MAX_FAMILIES");

const char *const IPC_STAGE_NAMES[] = {"none", "constructed", "accepted", "queued", "executed", "verified"};

int ipc_rid_valid(const char *rid) {
    size_t n = rid ? strlen(rid) : 0;
    if (n < 1 || n > IPC_RID_MAX) return 0;
    for (size_t i = 0; i < n; i++) {
        char c = rid[i];
        if (!((c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z') || (c >= '0' && c <= '9') || c == '.' || c == '_' || c == ':' || c == '-')) return 0;
    }
    return 1;
}

/* bridge c9: the receipts kept by request id (see ipc.h). One table per game process: it outlives a connection. */
typedef struct { int used, ok; uint64_t h; long long t; char rid[IPC_RID_MAX + 1]; char frag[8192]; } rid_entry;
typedef struct { rid_entry e[IPC_RID_KEEP]; int next; } rid_table;

static uint64_t fnv(uint64_t h, const char *s) {
    for (; s && *s; s++) { h ^= (unsigned char)*s; h *= 1099511628211ull; }
    h ^= 0x1f; h *= 1099511628211ull; /* a separator, so "ab"+"c" differs from "a"+"bc" */
    return h;
}

static rid_entry *rid_find(rid_table *t, const char *rid) {
    for (int i = 0; i < IPC_RID_KEEP; i++) if (t->e[i].used && !strcmp(t->e[i].rid, rid)) return &t->e[i];
    return NULL;
}

/* the value of a short string member of a JSON fragment ("result":"x"), or "" */
static void frag_member(const char *frag, const char *key, char *out, size_t n) {
    char k[40]; snprintf(k, sizeof k, "\"%s\":\"", key);
    const char *a = strstr(frag, k);
    out[0] = 0;
    if (!a) return;
    a += strlen(k);
    size_t i = 0;
    while (a[i] && a[i] != '"' && i + 1 < n) { out[i] = a[i]; i++; }
    out[i] = 0;
}

static void rid_store(rid_table *t, const char *rid, uint64_t h, int ok, const char *frag) {
    rid_entry *e = rid_find(t, rid);
    if (!e) { e = &t->e[t->next]; t->next = (t->next + 1) % IPC_RID_KEEP; }
    memset(e, 0, sizeof *e);
    e->used = 1; e->ok = ok; e->h = h; e->t = 0;
    snprintf(e->rid, sizeof e->rid, "%s", rid);
    if (strlen(frag) < sizeof e->frag) snprintf(e->frag, sizeof e->frag, "%s", frag);
    else { /* a receipt larger than a slot keeps its verdict */
        char r[64], st[24], op[64];
        frag_member(frag, "result", r, sizeof r); frag_member(frag, "stage", st, sizeof st); frag_member(frag, "op", op, sizeof op);
        snprintf(e->frag, sizeof e->frag, "\"op\":\"%s\",\"result\":\"%s\",\"stage\":\"%s\",\"receipt_truncated\":true", op, r, st);
    }
}

int ipc_family_of(const char *op) {
    const char *dot = op ? strchr(op, '.') : NULL;
    if (!dot) return -1;
    for (int i = 1; i < IPC_ALLOWED_COUNT; i++)
        if ((size_t)(dot - op) == strlen(IPC_ALLOWED[i]) && !strncmp(op, IPC_ALLOWED[i], (size_t)(dot - op))) return i;
    return -1;
}

static long long mono_ms(void) {
    struct timespec t; clock_gettime(CLOCK_MONOTONIC, &t);
    return (long long)t.tv_sec * 1000 + t.tv_nsec / 1000000;
}

int ipc_optin_valid(const char *list, char *why, size_t n) {
    if (!list || !*list) { snprintf(why, n, "no opt-in: HOI4_INPROC_POST not given"); return 0; }
    char buf[1024]; snprintf(buf, sizeof buf, "%s", list); /* engineer 159: every family named is 288 bytes */
    int any = 0;
    for (char *save = NULL, *tok = strtok_r(buf, ",", &save); tok; tok = strtok_r(NULL, ",", &save)) {
        int ok = 0;
        for (int i = 0; i < IPC_ALLOWED_COUNT; i++) if (!strcmp(tok, IPC_ALLOWED[i])) ok = 1;
        if (!ok) { snprintf(why, n, "opt-in names %.60s, which is not on the allow-list", tok); return 0; }
        any = 1;
    }
    if (!any) snprintf(why, n, "empty opt-in");
    return any;
}

int ipc_optin_has(const char *list, const char *name) {
    if (!list) return 0;
    char buf[1024]; snprintf(buf, sizeof buf, "%s", list); /* engineer 159: every family named is 288 bytes */
    for (char *save = NULL, *tok = strtok_r(buf, ",", &save); tok; tok = strtok_r(NULL, ",", &save))
        if (!strcmp(tok, name)) return 1;
    return 0;
}

/* A strict parser for one flat JSON object of at most `max` members whose values are short strings without escapes
 * or integers. Anything else (nesting, escapes, floats, duplicates, long values) is refused. */
int ipc_parse(const char *s, ipc_member *m, int max) {
    int n = 0;
    while (*s == ' ') s++;
    if (*s++ != '{') return -1;
    for (;;) {
        while (*s == ' ') s++;
        if (*s == '}' && n == 0) { s++; break; }
        if (*s++ != '"' || n >= max) return -1;
        ipc_member *e = &m[n]; memset(e, 0, sizeof *e);
        size_t k = 0;
        while (*s && *s != '"') { if (*s == '\\' || k + 1 >= sizeof e->key) return -1; e->key[k++] = *s++; }
        if (*s++ != '"') return -1;
        for (int j = 0; j < n; j++) if (!strcmp(m[j].key, e->key)) return -1;
        while (*s == ' ') s++;
        if (*s++ != ':') return -1;
        while (*s == ' ') s++;
        if (*s == '"') {
            s++; k = 0;
            while (*s && *s != '"') {
                if (*s == '\\' || (unsigned char)*s < 0x20 || k + 1 >= sizeof e->str) return -1;
                e->str[k++] = *s++;
            }
            if (*s++ != '"') return -1;
        } else {
            int neg = 0; int64_t v = 0; int digits = 0;
            if (*s == '-') { neg = 1; s++; }
            while (*s >= '0' && *s <= '9') { if (++digits > 12) return -1; v = v * 10 + (*s++ - '0'); }
            if (!digits) return -1;
            e->num = neg ? -v : v; e->is_num = 1;
        }
        n++;
        while (*s == ' ') s++;
        if (*s == ',') { s++; continue; }
        if (*s == '}') { s++; break; }
        return -1;
    }
    while (*s == ' ' || *s == '\r' || *s == '\n') s++;
    return *s ? -1 : n;
}

static const ipc_member *get(const ipc_member *m, int n, const char *key) {
    for (int i = 0; i < n; i++) if (!strcmp(m[i].key, key)) return &m[i];
    return NULL;
}

/* {"op":"bundle", ...}: the picture's hourly main-thread reads in ONE main-thread job (core/mainjob.h). Members name
 * the parts: "armies":1 (with the armies read's own "epoch" and "since"), "targets" (the intel read for those tag
 * ids), "tags" (the surrender read for those tag ids), "decisions":1. Each part is the very read its own op serves,
 * answered as "parts":{"<part>":{"ok":...,<its members>}}; a part that does not fit the answer, or that this module
 * does not serve, answers ok false with a reason, never a cut list. */
enum { BP_ARMIES, BP_INTEL, BP_SURRENDER, BP_DECISIONS, BP_COUNT };
static const char *const BP_NAMES[BP_COUNT] = {"armies", "intel", "surrender", "decisions"};
typedef struct {
    const ipc_backend *b;
    const char *epoch, *targets, *tags;
    int64_t since;
    int kind[BP_COUNT], ok[BP_COUNT], served[BP_COUNT];
    char *buf[BP_COUNT];
    size_t cap;
} bundle_req;
static void bundle_part(int i, void *arg) {
    bundle_req *q = (bundle_req *)arg;
    int k = q->kind[i];
    char *o = q->buf[i];
    const ipc_backend *b = q->b;
    o[0] = 0;
    q->served[i] = 1;
    if (k == BP_ARMIES && b->armies) q->ok[i] = b->armies(q->epoch, q->since, o, q->cap);
    else if (k == BP_INTEL && b->intel_many) q->ok[i] = b->intel_many(q->targets, o, q->cap);
    else if (k == BP_SURRENDER && b->surrender) q->ok[i] = b->surrender(q->tags, o, q->cap);
    else if (k == BP_DECISIONS && b->decisions) q->ok[i] = b->decisions(o, q->cap);
    else q->served[i] = 0;
}
static const char *ipc_bundle(const ipc_backend *b, const ipc_member *m, int nm, char *out, size_t n, int *ok) {
    const ipc_member *ar = get(m, nm, "armies"), *ep = get(m, nm, "epoch"), *sn = get(m, nm, "since"),
                     *tg = get(m, nm, "targets"), *ts = get(m, nm, "tags"), *dc = get(m, nm, "decisions");
    if ((ar && !ar->is_num) || (ep && ep->is_num) || (sn && !sn->is_num) || (tg && (tg->is_num || !tg->str[0])) ||
        (ts && (ts->is_num || !ts->str[0])) || (dc && !dc->is_num))
        return "bundle: armies 0|1 (epoch, since), targets and tags comma-separated tag ids, decisions 0|1";
    bundle_req q;
    memset(&q, 0, sizeof q);
    q.b = b; q.epoch = ep ? ep->str : ""; q.since = sn ? sn->num : -1; q.targets = tg ? tg->str : ""; q.tags = ts ? ts->str : "";
    int np = 0;
    if (ar && ar->num) q.kind[np++] = BP_ARMIES;
    if (tg) q.kind[np++] = BP_INTEL;
    if (ts) q.kind[np++] = BP_SURRENDER;
    if (dc && dc->num) q.kind[np++] = BP_DECISIONS;
    if (!np) return "bundle: name at least one part (armies, targets, tags, decisions)";
    q.cap = IPC_FRAG_MAX;
    for (int i = 0; i < np; i++)
        if (!(q.buf[i] = (char *)malloc(q.cap))) {
            for (int j = 0; j < i; j++) free(q.buf[j]);
            return "bundle: out of memory";
        }
    mj_stats st;
    int all = mj_bundle(np, bundle_part, &q, 1500, &st);
    size_t at = (size_t)snprintf(out, n, "\"parts\":{");
    for (int i = 0; i < np && at < n; i++) {
        const char *name = BP_NAMES[q.kind[i]];
        size_t len = strlen(q.buf[i]), room = n - at;
        if (!q.served[i])
            at += (size_t)snprintf(out + at, room, "%s\"%s\":{\"ok\":false,\"reason\":\"not served by this module\"}", i ? "," : "", name);
        else if (len + strlen(name) + 64 + 256 >= room) /* 256: the rest of the answer */
            at += (size_t)snprintf(out + at, room, "%s\"%s\":{\"ok\":false,\"reason\":\"the part does not fit the bundle's answer (%zu bytes): ask it alone\"}",
                                   i ? "," : "", name, len);
        else
            at += (size_t)snprintf(out + at, room, "%s\"%s\":{\"ok\":%s%s%s}", i ? "," : "", name, q.ok[i] ? "true" : "false",
                                   len ? "," : "", q.buf[i]);
    }
    if (at < n)
        snprintf(out + at, n - at, "},\"jobs\":%d,\"queued\":%d,\"ran\":%s,\"gather_ms\":%.2f,\"main_ms\":%.2f", st.jobs, st.queued,
                 st.ran ? "true" : "false", st.gather_ms, st.main_ms);
    for (int i = 0; i < np; i++) free(q.buf[i]);
    *ok = all;
    char lg[200];
    snprintf(lg, sizeof lg, "\"event\":\"bundle_read\",\"parts\":%d,\"queued\":%d,\"jobs\":%d,\"gather_ms\":%.2f,\"main_ms\":%.2f", np, st.queued,
             st.jobs, st.gather_ms, st.main_ms);
    b->log(lg);
    return NULL;
}

static int send_all(int fd, const char *s, size_t n) {
    while (n) {
#ifdef MSG_NOSIGNAL
        ssize_t w = send(fd, s, n, MSG_NOSIGNAL);
#else
        ssize_t w = send(fd, s, n, 0);
#endif
        if (w <= 0) { if (w < 0 && errno == EINTR) continue; return 0; }
        s += w; n -= (size_t)w;
    }
    return 1;
}

static int peer_is_us(int fd) {
#ifdef __linux__
    struct ucred c; socklen_t l = sizeof c;
    return getsockopt(fd, SOL_SOCKET, SO_PEERCRED, &c, &l) == 0 && c.uid == getuid();
#else
    uid_t u; gid_t g;
    return getpeereid(fd, &u, &g) == 0 && u == getuid();
#endif
}

static int make_token(const char *sock, char *tok, size_t tn) {
    unsigned char r[16];
    int fd = open("/dev/urandom", O_RDONLY | O_CLOEXEC);
    if (fd < 0 || read(fd, r, sizeof r) != (ssize_t)sizeof r) { if (fd >= 0) close(fd); return 0; }
    close(fd);
    for (int i = 0; i < 16 && 2 * i + 2 < (int)tn; i++) snprintf(tok + 2 * i, 3, "%02x", r[i]);
    char p[1100]; struct stat st;
    snprintf(p, sizeof p, "%s.token", sock);
    if (lstat(p, &st) == 0) {
        if (!S_ISREG(st.st_mode) || st.st_uid != getuid()) return 0;
        unlink(p);
    }
    fd = open(p, O_WRONLY | O_CREAT | O_EXCL | O_NOFOLLOW | O_CLOEXEC, 0600);
    if (fd < 0) return 0;
    int ok = write(fd, tok, 32) == 32;
    close(fd);
    return ok;
}

static int consttime_eq(const char *a, const char *b, size_t n) {
    unsigned char d = 0;
    if (strlen(a) != n || strlen(b) != n) return 0;
    for (size_t i = 0; i < n; i++) d |= (unsigned char)(a[i] ^ b[i]);
    return d == 0;
}

#define RATE_CHECKS 900
/* c10: the stage-2 window holds up to this many requests a minute (the policy's own cap is the limit) */
#define RATE2_SLOTS 8192
typedef struct {
    long long last_post, window[64];
    int nwin, in_flight;
    long long last2, win2[RATE2_SLOTS]; int nwin2, cmds2[RATE2_SLOTS];
    long long lastc, winc[RATE_CHECKS]; int nwinc;
} rate_state;

/* live F82 (-zu): a check (flag 2 check only, flag 3 check and acceptance: nothing is posted, every op that is not a
 * check refuses those flags) has its own budget, so a burst of reads never starves the next action's command */
static int rate_check_ok(rate_state *r, char *why, size_t n) {
    long long now = mono_ms();
    int k = 0;
    for (int i = 0; i < r->nwinc; i++) if (now - r->winc[i] < 60000) r->winc[k++] = r->winc[i];
    r->nwinc = k;
    if (r->in_flight) { snprintf(why, n, "a post is in flight"); return 0; }
    if (r->lastc && now - r->lastc < 50) { snprintf(why, n, "rate limit: %lld ms since the last check (minimum 50)", now - r->lastc); return 0; }
    if (r->nwinc >= RATE_CHECKS) { snprintf(why, n, "rate limit: %d checks in the last minute", r->nwinc); return 0; }
    return 1;
}

/* stage 2: at most p->stage2_jobs_per_minute requests and p->stage2_cmds_per_minute commands a minute,
 * p->stage2_min_gap_ms apart (50 by default; policy_fast: 2) */
static int rate2_ok(rate_state *r, const ipc_policy *p, int ncmds, char *why, size_t n) {
    long long now = mono_ms();
    int k = 0, cmds = 0;
    for (int i = 0; i < r->nwin2; i++)
        if (now - r->win2[i] < 60000) { r->win2[k] = r->win2[i]; r->cmds2[k] = r->cmds2[i]; cmds += r->cmds2[k]; k++; }
    r->nwin2 = k;
    if (r->in_flight) { snprintf(why, n, "a post is in flight"); return 0; }
    if (r->last2 && now - r->last2 < p->stage2_min_gap_ms) { snprintf(why, n, "rate limit: %lld ms since the last request (minimum %d)", now - r->last2, p->stage2_min_gap_ms); return 0; }
    if (r->nwin2 >= p->stage2_jobs_per_minute || r->nwin2 >= RATE2_SLOTS) { snprintf(why, n, "rate limit: %d requests in the last minute", r->nwin2); return 0; }
    if (cmds + ncmds > p->stage2_cmds_per_minute) { snprintf(why, n, "rate limit: %d commands in the last minute", cmds); return 0; }
    return 1;
}

static int rate_ok(rate_state *r, const ipc_policy *p, char *why, size_t n) {
    long long now = mono_ms();
    int k = 0;
    for (int i = 0; i < r->nwin; i++) if (now - r->window[i] < 60000) r->window[k++] = r->window[i];
    r->nwin = k;
    if (r->in_flight) { snprintf(why, n, "a post is in flight"); return 0; }
    if (r->last_post && now - r->last_post < p->min_interval_ms) {
        snprintf(why, n, "rate limit: %lld ms since the last post (minimum %ld)", now - r->last_post, p->min_interval_ms);
        return 0;
    }
    if (r->nwin >= p->max_per_minute || r->nwin >= 64) { snprintf(why, n, "rate limit: %d posts in the last minute", r->nwin); return 0; }
    return 1;
}

/* c10 seat H: post_many. The segment is checked (the user's own, owner-only), every order line gated like one post
 * (family on, 1..32 objects, no check flags), the batch counted as ONE request of the sum of its objects against the
 * stage-2 rate limits, then the backend posts all of them in one main-thread job and the answers are written back into
 * the segment, one line per order. Returns NULL (ok set) or the refusal of the whole batch. */
static const char *ipc_post_many(const char *name, const ipc_backend *b, ipc_policy *p, rate_state *rs, long id,
                                 char *frag, size_t fragn, char *why, size_t whyn, int *ok) {
    size_t len = strlen(name);
    int good = len > 7 && len < 40 && !strncmp(name, "/hoi4b-", 7);
    for (size_t i = 1; good && i < len; i++) good = (name[i] >= 'a' && name[i] <= 'z') || (name[i] >= '0' && name[i] <= '9') || name[i] == '-';
    if (!good) return "segment: a name /hoi4b-<lowercase letters, digits, dashes>";
    int fd = shm_open(name, O_RDWR, 0);
    struct stat st;
    if (fd < 0 || fstat(fd, &st) || st.st_uid != getuid() || (st.st_mode & 077) || st.st_size < (off_t)sizeof(ipc_many_header) ||
        st.st_size > (off_t)64 << 20) {
        if (fd >= 0) close(fd);
        return "segment: not found, not the user's own, not owner-only, or out of size";
    }
    size_t size = (size_t)st.st_size;
    uint8_t *base = (uint8_t *)mmap(NULL, size, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
    close(fd);
    if (base == MAP_FAILED) return "segment: mmap failed";
    ipc_many_header *h = (ipc_many_header *)base;
    const char *bad = NULL;
    size_t areas = sizeof *h + (size_t)h->req_cap;
    if (h->magic != IPC_MANY_MAGIC || h->version != 1) bad = "segment: not a batch segment of this version";
    else if (h->count < 1 || h->count > IPC_MANY_MAX) bad = "segment: 1 to 1024 orders";
    else if (h->req_bytes > h->req_cap || areas > size || h->out_cap > size - areas) bad = "segment: areas out of bounds";
    if (bad) { munmap(base, size); return bad; }
    /* parse a private copy of the request text */
    char *text = (char *)malloc((size_t)h->req_bytes + 1);
    ipc_order *ord = (ipc_order *)calloc(h->count, sizeof *ord);
    int *oks = (int *)calloc(h->count, sizeof *oks), *unx = (int *)calloc(h->count, sizeof *unx);
    const size_t FC = 2048;
    char *frags = (char *)calloc(h->count, FC);
    if (!text || !ord || !oks || !unx || !frags) { free(text); free(ord); free(oks); free(unx); free(frags); munmap(base, size); return "out of memory"; }
    memcpy(text, base + sizeof *h, h->req_bytes); text[h->req_bytes] = 0;
    int n = 0, total = 0, checks = 0;
    char *line = text;
    while (!bad && line && *line && n < (int)h->count) {
        char *nl = strchr(line, '\n'); if (nl) *nl = 0;
        char *f[7] = {0}; int nf = 0;
        for (char *q = line; nf < 7; ) { f[nf++] = q; char *t = strchr(q, '\t'); if (!t) break; *t = 0; q = t + 1; }
        ipc_order *o = &ord[n];
        int fam = nf >= 2 ? ipc_family_of(f[0]) : -1;
        if (nf != 7) { snprintf(why, whyn, "order %d: 7 tab-separated fields", n); bad = why; break; }
        o->op = f[0]; o->objs = f[1]; o->vals = f[2]; o->obj2 = f[3]; o->provs = f[4]; o->divs = f[5];
        o->flag = strtoll(f[6], NULL, 10);
        o->nobj = o->objs[0] ? 1 : 0; for (const char *q = o->objs; *q; q++) if (*q == ',') o->nobj++;
        for (int k = 0; k < 6 && !bad; k++) for (const char *q = f[k]; *q; q++) if (*q == '"' || *q == '\\') { snprintf(why, whyn, "order %d: quote or backslash", n); bad = why; break; }
        if (bad) break;
        if (fam <= 0) { snprintf(why, whyn, "order %d: %.60s is not a stage-2 family command", n, o->op); bad = why; }
        else if (fam >= IPC_MAX_FAMILIES || !p->fam_on[fam]) { snprintf(why, whyn, "order %d: family %s off: %s", n, IPC_ALLOWED[fam], fam < IPC_MAX_FAMILIES ? p->fam_reason[fam] : "?"); bad = why; }
        else if (o->nobj < 1 || o->nobj > 32) { snprintf(why, whyn, "order %d: objs: 1 to 32 comma-separated object addresses", n); bad = why; }
        checks += o->flag == 2 || o->flag == 3;
        total += o->nobj; n++;
        line = nl ? nl + 1 : NULL;
    }
    if (!bad && n != (int)h->count) { snprintf(why, whyn, "segment: %u orders declared, %d lines", h->count, n); bad = why; }
    /* c10: a batch of checks only (flag 2 or 3: the game's own "can do" asked, nothing posted) answers a whole list in one
     * main-thread job and is not counted against the posting rate; checks and posts never share a batch */
    if (!bad && checks && checks != n) { snprintf(why, whyn, "a batch is either all checks (flag 2 or 3) or all posts"); bad = why; }
    if (!bad && !checks && !rate2_ok(rs, p, total, why, whyn)) bad = why;
    if (!bad) {
        long long t0 = mono_ms();
        rs->in_flight = 1;
        int ran = b->post_many(n, ord, frags, FC, oks, unx, id, frag, fragn);
        rs->in_flight = 0;
        if (!checks) {
            rs->last2 = t0;
            if (rs->nwin2 < RATE2_SLOTS) { rs->win2[rs->nwin2] = t0; rs->cmds2[rs->nwin2] = total; rs->nwin2++; }
        }
        size_t at = 0, cap = (size_t)h->out_cap;
        uint8_t *outp = base + areas;
        int all = ran;
        for (int k = 0; k < n; k++) {
            if (unx[k]) {
                int fam = ipc_family_of(ord[k].op);
                if (fam > 0 && fam < IPC_MAX_FAMILIES) {
                    p->fam_on[fam] = 0;
                    snprintf(p->fam_reason[fam], sizeof p->fam_reason[fam], "switched off after an unexplained refusal");
                    b->log("\"event\":\"family_off\",\"reason\":\"unexplained refusal\"");
                }
            }
            all = all && oks[k];
            int w = snprintf((char *)outp + at, at < cap ? cap - at : 0, "{\"i\":%d,\"ok\":%s%s%s}\n", k, oks[k] ? "true" : "false",
                             frags[k * FC] ? "," : "", frags + k * FC);
            if (w < 0 || at + (size_t)w >= cap) { snprintf(why, whyn, "segment: the answers do not fit (%zu bytes)", cap); bad = why; break; }
            at += (size_t)w;
        }
        h->out_bytes = at;
        *ok = all && !bad;
        if (!bad) {
            size_t fl = strlen(frag);
            snprintf(frag + fl, fragn - fl, "%s\"orders\":%d,\"objects\":%d,\"answers_bytes\":%zu", fl ? "," : "", n, total, at);
        }
    }
    free(text); free(ord); free(oks); free(unx); free(frags);
    munmap(base, size);
    return bad;
}

int ipc_rb_once = 0;

/* Several clients at once (each connection its own thread): their requests are served one at a time, in arrival
 * order, under this lock (the backend, the policy, the rate limiter and the request-id table are shared). Before, a
 * second client ended an idle first one (ipc_superseded); a client then lost its connection between its hello and its
 * request when clients alternated quickly, and its call failed (live: a storm of supersedes in the same millisecond,
 * the order answered inproc_channel). Now no client is ever dropped for another. */
static pthread_mutex_t g_req_mu = PTHREAD_MUTEX_INITIALIZER;
/* The pure reads take their own lock: they are served one at a time among themselves (the bundle already runs their
 * parts side by side, so they share nothing with each other but the reader's own tracker) and never wait behind a post
 * and its read-back. A war bed: the picture's armies read took 200 to 270 ms while its module read took 30 to 75 ms,
 * queued behind the hour's bundle and an army order's post; a read and a post now queue their main-thread jobs side by
 * side and may share a frame. Posts, hello and every other op keep g_req_mu (policy, rate limiter, request ids). */
static pthread_mutex_t g_read_mu = PTHREAD_MUTEX_INITIALIZER;
int ipc_pure_read_op(const char *op) {
    static const char *const reads[] = {"read", "armies", "intel", "surrender", "decisions", "bundle", "mios", "raids",
                                        "dominance", "capture", "diplomacy_actions", "witness", NULL};
    for (int i = 0; op && reads[i]; i++)
        if (!strcmp(op, reads[i])) return 1;
    return 0;
}
/* The hour's bundle made ahead. At each new game hour the producer's safe point (main thread) calls ipc_bundle_hour,
 * which only starts a worker thread: the bundle waits for its job on the main thread, so it can never run inside the
 * hour handler (that would deadlock). The worker runs the bundle the client will ask next (its last request, with the
 * armies tracker's epoch and generation it was last answered with) and keeps the answer with its hour; a client bundle
 * request equal to it in that same live hour is answered at once, without waiting for a main-thread turn.
 * Bounded: at most one worker at a time; an hour whose previous bundle took more than PB_BUDGET_MS of main-thread time
 * is skipped (the next hour tries again); a worker that finds the read lock taken for 40 ms skips its hour; nothing here blocks
 * or holds the game's tick. Armed only while a client asked a bundle within PB_ARMED_MS of wall time, so a session
 * without a core pays nothing. Any op that may change the game drops the kept answer. */
#define PB_BUDGET_MS 25.0
#define PB_ARMED_MS 2000
#define PB_MEMBERS 12
#define PB_LOCK_TRIES 20
static struct {
    pthread_mutex_t mu;
    const ipc_backend *b;
    const ipc_policy *p;
    ipc_member *req; int nreq;  /* the next request predicted (heap, PB_MEMBERS) */
    long long last_req_ms;
    char *ans; int ans_ok, valid; int32_t ans_hour, live_hour;
    unsigned long long writes;
    double last_main_ms;
    int running;
    unsigned long long made, served, missed, skipped_budget, skipped_busy, dropped;
} g_pb = {PTHREAD_MUTEX_INITIALIZER, NULL, NULL, NULL, 0, 0, NULL, 0, 0, 0, 0, 0, 0.0, 0, 0, 0, 0, 0, 0, 0};

/* The number after `"key":` at or after `from` in `s` (pure); -1 when absent. */
static double pb_num_after(const char *s, const char *from, const char *key) {
    const char *at = from ? strstr(s, from) : s;
    if (!at) return -1;
    char k[40]; snprintf(k, sizeof k, "\"%s\":", key);
    const char *v = strstr(at, k);
    return v ? strtod(v + strlen(k), NULL) : -1;
}

/* Whether two bundle requests ask the same reads (pure): every member but the request id equal. */
int ipc_pb_same(const ipc_member *a, int na, const ipc_member *b, int nb) {
    int ca = 0, cb = 0;
    for (int i = 0; i < na; i++) {
        if (!strcmp(a[i].key, "id")) continue;
        ca++;
        const ipc_member *o = get(b, nb, a[i].key);
        if (!o || o->is_num != a[i].is_num || (a[i].is_num ? o->num != a[i].num : strcmp(o->str, a[i].str) != 0)) return 0;
    }
    for (int i = 0; i < nb; i++) if (strcmp(b[i].key, "id")) cb++;
    return ca == cb;
}

/* The request the client sends next after `m` was answered with `ans` (pure): the same members with the armies
 * tracker's epoch and generation from the answer (the client asks the rows changed since the answer it applied). */
int ipc_pb_predict(const ipc_member *m, int nm, const char *ans, ipc_member *out, int cap) {
    int n = 0;
    for (int i = 0; i < nm && n < cap; i++) if (strcmp(m[i].key, "id")) out[n++] = m[i];
    const char *ar = strstr(ans, "\"armies\":{\"ok\":true");
    if (!ar || !get(out, n, "armies")) return n;
    double gen = pb_num_after(ar, NULL, "gen");
    const char *ep = strstr(ar, "\"epoch\":\"");
    if (gen < 0 || !ep) return n;
    ep += 9;
    const char *end = strchr(ep, '"');
    if (!end || end - ep >= (long)sizeof out[0].str) return n;
    ipc_member *e = (ipc_member *)get(out, n, "epoch"), *sn = (ipc_member *)get(out, n, "since");
    if (!e && n < cap) { e = &out[n++]; memset(e, 0, sizeof *e); snprintf(e->key, sizeof e->key, "epoch"); }
    if (!sn && n < cap) { sn = &out[n++]; memset(sn, 0, sizeof *sn); snprintf(sn->key, sizeof sn->key, "since"); }
    if (!e || !sn) return n;
    e->is_num = 0; memcpy(e->str, ep, (size_t)(end - ep)); e->str[end - ep] = 0;
    sn->is_num = 1; sn->num = (int64_t)gen;
    return n;
}

static void pb_note_write(void) {
    pthread_mutex_lock(&g_pb.mu);
    g_pb.writes++;
    if (g_pb.valid) g_pb.dropped++;
    g_pb.valid = 0;
    pthread_mutex_unlock(&g_pb.mu);
}

/* A client's bundle: answered from the kept one when it is of the live hour and asks the same reads. */
static int pb_serve(const ipc_member *m, int nm, char *out, size_t n, int *ok) {
    int hit = 0;
    pthread_mutex_lock(&g_pb.mu);
    g_pb.last_req_ms = mono_ms();
    if (g_pb.valid && g_pb.req && ipc_pb_same(m, nm, g_pb.req, g_pb.nreq)) {
        if (g_pb.ans_hour == g_pb.live_hour && strlen(g_pb.ans) < n) {
            snprintf(out, n, "%s", g_pb.ans);
            *ok = g_pb.ans_ok; hit = 1; g_pb.served++;
        } else g_pb.missed++;
        g_pb.valid = 0;
    }
    pthread_mutex_unlock(&g_pb.mu);
    return hit;
}

/* After every client bundle answer: the next request predicted, the main-thread time, the counters in the answer. */
static void pb_answered(const ipc_member *m, int nm, char *out, size_t n, int from_store) {
    pthread_mutex_lock(&g_pb.mu);
    if (!g_pb.req) g_pb.req = (ipc_member *)calloc(PB_MEMBERS, sizeof *g_pb.req);
    if (g_pb.req) g_pb.nreq = ipc_pb_predict(m, nm, out, g_pb.req, PB_MEMBERS);
    if (!from_store) { double ms = pb_num_after(out, NULL, "main_ms"); if (ms >= 0) g_pb.last_main_ms = ms; }
    size_t at = strlen(out);
    if (at + 200 < n)
        snprintf(out + at, n - at, ",\"prefetch\":{\"answered\":%s,\"made\":%llu,\"served\":%llu,\"missed\":%llu,\"dropped\":%llu,"
                 "\"skipped_budget\":%llu,\"skipped_busy\":%llu}", from_store ? "true" : "false", g_pb.made, g_pb.served,
                 g_pb.missed, g_pb.dropped, g_pb.skipped_budget, g_pb.skipped_busy);
    pthread_mutex_unlock(&g_pb.mu);
}

static void *pb_worker(void *arg) {
    int32_t hour = (int32_t)(intptr_t)arg;
    ipc_member *req = (ipc_member *)calloc(PB_MEMBERS, sizeof *req);
    char *buf = (char *)malloc(IPC_FRAG_MAX);
    int nreq = 0; unsigned long long w0 = 0;
    const ipc_backend *b = NULL; pthread_mutex_t *rl = &g_req_mu;
    pthread_mutex_lock(&g_pb.mu);
    if (req && buf && g_pb.req) { memcpy(req, g_pb.req, sizeof *req * (size_t)g_pb.nreq); nreq = g_pb.nreq; }
    w0 = g_pb.writes; b = g_pb.b;
    if (g_pb.p && g_pb.p->reads_beside_posts) rl = &g_read_mu;
    pthread_mutex_unlock(&g_pb.mu);
    int made = 0, ok = 0; double main_ms = -1;
    if (nreq && b) {
        /* a client request holding the read lock ends within milliseconds: the worker (never the game's thread)
         * tries again every 2 ms for up to PB_LOCK_TRIES before it skips its hour */
        int locked = pthread_mutex_trylock(rl) == 0;
        for (int t = 0; !locked && t < PB_LOCK_TRIES; t++) {
            usleep(2000);
            locked = pthread_mutex_trylock(rl) == 0;
        }
        if (locked) {
            buf[0] = 0;
            const char *err = ipc_bundle(b, req, nreq, buf, (size_t)IPC_FRAG_MAX, &ok);
            pthread_mutex_unlock(rl);
            made = !err;
            main_ms = pb_num_after(buf, NULL, "main_ms");
        }
    }
    pthread_mutex_lock(&g_pb.mu);
    if (!made) g_pb.skipped_busy += nreq && b ? 1 : 0;
    if (main_ms >= 0) g_pb.last_main_ms = main_ms;
    if (made && g_pb.writes == w0 && g_pb.live_hour == hour) {
        char *old = g_pb.ans; g_pb.ans = buf; buf = old;
        g_pb.ans_ok = ok; g_pb.ans_hour = hour; g_pb.valid = 1; g_pb.made++;
    }
    g_pb.running = 0;
    pthread_mutex_unlock(&g_pb.mu);
    free(buf); free(req);
    return NULL;
}

/* The producer's new hour (main thread): starts the worker when armed and within budget; never waits. */
void ipc_bundle_hour(int32_t hour) {
    pthread_mutex_lock(&g_pb.mu);
    g_pb.live_hour = hour;
    g_pb.valid = g_pb.valid && g_pb.ans_hour == hour;
    int armed = g_pb.b && g_pb.req && g_pb.nreq && g_pb.last_req_ms && mono_ms() - g_pb.last_req_ms < PB_ARMED_MS;
    int start = 0;
    if (armed && !g_pb.running) {
        if (g_pb.last_main_ms > PB_BUDGET_MS) { g_pb.skipped_budget++; g_pb.last_main_ms = 0; }
        else start = g_pb.running = 1;
    }
    pthread_mutex_unlock(&g_pb.mu);
    if (!start) return;
    pthread_t t; pthread_attr_t at;
    pthread_attr_init(&at); pthread_attr_setdetachstate(&at, PTHREAD_CREATE_DETACHED);
    if (pthread_create(&t, &at, pb_worker, (void *)(intptr_t)hour) != 0) {
        pthread_mutex_lock(&g_pb.mu); g_pb.running = 0; pthread_mutex_unlock(&g_pb.mu);
    }
    pthread_attr_destroy(&at);
}

typedef struct { char line[20000]; char frag[IPC_FRAG_MAX], out[IPC_FRAG_MAX + 1024]; ipc_member m[12]; } conn_bufs;
static void handle(int fd, const ipc_backend *b, ipc_policy *p, rate_state *rs, rid_table *rt, const char *token) {
    conn_bufs *cb = (conn_bufs *)malloc(sizeof *cb);
    if (!cb) return;
    char *line = cb->line, *frag = cb->frag, *out = cb->out; ipc_member *m = cb->m;
    size_t at = 0; int authed = 0; /* one request at a time per connection */
    for (;;) {
        if (b->killed()) break;
        struct pollfd pf = {fd, POLLIN, 0};
        int pr = poll(&pf, 1, 1000);
        if (pr < 0 && errno == EINTR) continue;
        if (pr < 0) break;
        if (pr == 0) continue;
        ssize_t r = recv(fd, line + at, sizeof cb->line - 1 - at, 0);
        if (r <= 0) break;
        at += (size_t)r; line[at] = 0;
        char *nl;
        while ((nl = strchr(line, '\n'))) {
            *nl = 0;
            int nm = ipc_parse(line, m, 12);
            const ipc_member *op0 = nm > 0 ? get(m, nm, "op") : NULL;
            pthread_mutex_t *mu = op0 && !op0->is_num && authed == 1 && p->reads_beside_posts && ipc_pure_read_op(op0->str) ? &g_read_mu : &g_req_mu;
            pthread_mutex_lock(mu);
            const ipc_member *v = nm > 0 ? get(m, nm, "v") : NULL, *op = nm > 0 ? get(m, nm, "op") : NULL;
            const ipc_member *idm = nm > 0 ? get(m, nm, "id") : NULL;
            long id = idm && idm->is_num ? (long)idm->num : 0;
            int ok = 0; const char *err = NULL; char why[220] = ""; frag[0] = 0;
            /* an op that may change the game drops the bundle made ahead for this hour */
            if (authed == 1 && op && !op->is_num && !ipc_pure_read_op(op->str) && strcmp(op->str, "hello") &&
                strcmp(op->str, "produce_stats"))
                pb_note_write();
            if (nm <= 0 || !v || !v->is_num || !op || op->is_num) err = "malformed request";
            else if (v->num != IPC_PROTOCOL) err = "unsupported protocol version";
            else if (!strcmp(op->str, "hello")) {
                const ipc_member *t = get(m, nm, "token");
                if (!t || t->is_num || !consttime_eq(t->str, token, 32)) { err = "bad token"; authed = -1; }
                else {
                    authed = 1;
                    char h[6000] = "";
                    b->hello(h, sizeof h);
                    /* sized for every family; each append is bounded (a 200-byte list overflowed into the
                       families once 16 names were allowed: live engineer 81, s81a hello not JSON) */
                    char allow[1024] = ""; size_t aa = 0;
                    for (int i = 0; i < IPC_ALLOWED_COUNT && aa < sizeof allow - 1; i++) {
                        int n = snprintf(allow + aa, sizeof allow - aa, "%s\"%s\"", i ? "," : "", IPC_ALLOWED[i]);
                        if (n < 0 || (size_t)n >= sizeof allow - aa) { allow[aa] = 0; break; }
                        aa += (size_t)n;
                    }
                    char fams[8192] = ""; size_t fa = 0; /* engineer 159: 35 families with their reasons */
                    for (int i = 1; i < IPC_ALLOWED_COUNT && i < IPC_MAX_FAMILIES && fa < sizeof fams - 1; i++) {
                        int n = snprintf(fams + fa, sizeof fams - fa, "%s\"%s\":{\"on\":%s,\"live_passed\":%s,\"reason\":\"%s\"}",
                                               i > 1 ? "," : "", IPC_ALLOWED[i], p->fam_on[i] ? "true" : "false",
                                               IPC_LIVE_PASSED[i] ? "true" : "false", p->fam_reason[i]);
                        if (n < 0 || (size_t)n >= sizeof fams - fa) { fams[fa] = 0; break; }
                        fa += (size_t)n;
                    }
                    snprintf(frag, (size_t)IPC_FRAG_MAX,
                             "\"protocol\":%d,%s,\"build\":{\"verified\":%s,\"version\":\"%s\"},\"post\":{\"enabled\":%s,\"reason\":\"%s\",\"allow\":[%s],"
                             "\"min_interval_ms\":%ld,\"max_per_minute\":%d,\"reads_beside_posts\":%s},\"families\":{%s},"
                             "\"stage2_limits\":{\"max_objects\":32,\"requests_per_minute\":%d,\"commands_per_minute\":%d,\"min_gap_ms\":%d}",
                             IPC_PROTOCOL, h, p->build_verified ? "true" : "false", p->build, p->post_enabled ? "true" : "false", p->post_off_reason, allow,
                             p->min_interval_ms, p->max_per_minute, p->reads_beside_posts ? "true" : "false", fams, p->stage2_jobs_per_minute, p->stage2_cmds_per_minute, p->stage2_min_gap_ms);
                    ok = 1;
                }
            } else if (authed != 1) err = "hello first";
            else if (!strcmp(op->str, "read")) ok = b->read(frag, (size_t)IPC_FRAG_MAX);
            else if (!strcmp(op->str, "probe")) ok = b->probe(frag, (size_t)IPC_FRAG_MAX);
            else if (!strcmp(op->str, "orders")) {
                const ipc_member *g = get(m, nm, "group");
                if (!g || g->is_num || !g->str[0]) err = "group: the hex address of an own army or army group";
                else ok = b->orders(g->str, frag, (size_t)IPC_FRAG_MAX);
            }
            else if (!strcmp(op->str, "fronts")) {
                const ipc_member *g = get(m, nm, "group");
                if (!g || g->is_num || !g->str[0]) err = "group: the hex address of an own army or army group";
                else ok = b->fronts(g->str, frag, (size_t)IPC_FRAG_MAX);
            }
            else if (!strcmp(op->str, "mios")) ok = b->mios ? b->mios(frag, (size_t)IPC_FRAG_MAX) : 0; /* engineer 84: a pure read */
            else if (!strcmp(op->str, "decisions")) ok = b->decisions ? b->decisions(frag, (size_t)IPC_FRAG_MAX) : 0; /* a pure read */
            else if (!strcmp(op->str, "bundle")) { /* the hourly reads, one main-thread job (or the one made ahead) */
                int stored = pb_serve(m, nm, frag, (size_t)IPC_FRAG_MAX, &ok);
                if (!stored) err = ipc_bundle(b, m, nm, frag, (size_t)IPC_FRAG_MAX, &ok);
                if (!err) pb_answered(m, nm, frag, (size_t)IPC_FRAG_MAX, stored);
            }
            else if (!strcmp(op->str, "armies")) { /* bridge c9 slice 4: a pure read of the player's own armies */
                const ipc_member *ep = get(m, nm, "epoch"), *sn = get(m, nm, "since");
                if ((ep && ep->is_num) || (sn && !sn->is_num)) err = "armies: epoch is the tracker's hex id, since a generation";
                else ok = b->armies ? b->armies(ep ? ep->str : "", sn ? sn->num : -1, frag, (size_t)IPC_FRAG_MAX) : 0;
            }
            else if (!strcmp(op->str, "surrender")) { /* surrender progress and limit per country (a pure read) */
                const ipc_member *tg = get(m, nm, "tags");
                if (!tg || tg->is_num || !tg->str[0]) err = "surrender: tags, comma-separated decimal tag ids";
                else ok = b->surrender ? b->surrender(tg->str, frag, (size_t)IPC_FRAG_MAX) : 0;
            }
            else if (!strcmp(op->str, "post_many")) { /* c10 seat H: a batch of stage-2 orders in one main-thread job */
                const ipc_member *sg = get(m, nm, "segment");
                if (!sg || sg->is_num || !sg->str[0]) err = "post_many: segment, the shared-memory name /hoi4b-...";
                else if (!p->build_verified) { snprintf(why, sizeof why, "unsupported_build: %.190s", p->post_off_reason); err = why; }
                else if (!p->post_enabled) { snprintf(why, sizeof why, "posting off: %s", p->post_off_reason); err = why; }
                else if (!b->post_many) err = "post_many: not in this module";
                else err = ipc_post_many(sg->str, b, p, rs, id, frag, (size_t)IPC_FRAG_MAX, why, sizeof why, &ok);
            }
            else if (!strcmp(op->str, "produce")) { /* c10 seat H: the producer and its event ring (reads only) */
                const ipc_member *on = get(m, nm, "on"), *rg = get(m, nm, "ring"), *wk = get(m, nm, "wake"), *sg = get(m, nm, "segment"),
                                 *ev = get(m, nm, "every_ms");
                if (!on || !on->is_num || (on->num && (!rg || rg->is_num || !rg->str[0])) || (wk && wk->is_num) || (sg && sg->is_num) ||
                    (ev && !ev->is_num))
                    err = "produce: on (0 or 1), ring /hoi4e-..., optional wake /hoi4w-..., segment /hoi4c-..., every_ms";
                else ok = b->produce ? b->produce((int)on->num, rg ? rg->str : "", wk ? wk->str : "", sg ? sg->str : "",
                                                  ev ? ev->num : 5, frag, (size_t)IPC_FRAG_MAX) : 0;
            }
            else if (!strcmp(op->str, "produce_stats")) ok = b->produce_stats ? b->produce_stats(frag, (size_t)IPC_FRAG_MAX) : 0;
            /* ---- order readiness */
            else if (!strcmp(op->str, "order_ready")) { /* a pure read: the game's own readiness check of an own order */
                const ipc_member *gr = get(m, nm, "group"), *oi = get(m, nm, "order_id");
                if (!gr || gr->is_num || !gr->str[0]) err = "order_ready: group, the hex address of an own army or army group";
                else if (!oi || !oi->is_num || oi->num < 1 || oi->num > 0x7fffffff) err = "order_ready: order_id, the order's id (from orders)";
                else ok = b->order_ready ? b->order_ready(gr->str, oi->num, frag, (size_t)IPC_FRAG_MAX) : 0;
            }
            /* ---- test-bed save load */
            else if (!strcmp(op->str, "load_save")) { /* TESTS ONLY (core/testload.h): the module refuses unless launched for a test bed */
                const ipc_member *nmb = get(m, nm, "name"), *tg = get(m, nm, "tag");
                if (!nmb || nmb->is_num || !nmb->str[0]) err = "load_save: name, a .hoi4 file of the game's own save folder (6..22 bytes)";
                else if (tg && (!tg->is_num || tg->num < 0 || tg->num > 4095)) err = "load_save: tag, a country tag id 1..4095 (0 or absent: the current player's)";
                else ok = b->load_save ? b->load_save(nmb->str, tg ? tg->num : 0, frag, (size_t)IPC_FRAG_MAX) : 0;
            }
            else if (!strcmp(op->str, "capture")) { /* c10 seat H: the coherent image capture (a pure read) */
                const ipc_member *sg = get(m, nm, "segment");
                if (!sg || sg->is_num || !sg->str[0]) err = "capture: segment, the shared-memory name /hoi4c-...";
                else ok = b->capture ? b->capture(sg->str, frag, (size_t)IPC_FRAG_MAX) : 0;
            }
            else if (!strcmp(op->str, "dominance")) { /* naval dominance per strategic region (a pure read) */
                const ipc_member *ob = get(m, nm, "objs");
                if (!ob || ob->is_num || !ob->str[0]) err = "dominance: objs, comma-separated hex addresses of strategic regions";
                else ok = b->dominance ? b->dominance(ob->str, frag, (size_t)IPC_FRAG_MAX) : 0;
            }
            else if (!strcmp(op->str, "intel")) { /* bridge c9 F73: the ledger's own estimate (a pure read) */
                const ipc_member *tg = get(m, nm, "target"), *ts = get(m, nm, "targets");
                if (ts) {
                    if (tg || ts->is_num || !ts->str[0]) err = "intel: targets, comma-separated tag ids (or one target alone)";
                    else if (!b->intel_many) err = "intel: targets not served by this module";
                    else ok = b->intel_many(ts->str, frag, (size_t)IPC_FRAG_MAX);
                }
                else if (!tg || !tg->is_num || tg->num <= 0 || tg->num > 100000) err = "intel: target is a country tag id (a positive integer)";
                else ok = b->intel ? b->intel(tg->num, frag, (size_t)IPC_FRAG_MAX) : 0;
            }
            /* ---- seat T */
            else if (!strcmp(op->str, "raids")) ok = b->raids ? b->raids(frag, (size_t)IPC_FRAG_MAX) : 0; /* a pure read of the own raids */
            else if (!strcmp(op->str, "typed_read")) { /* seat T: a typed op's read-back on own objects */
                const ipc_member *c = get(m, nm, "cmd"), *o = get(m, nm, "objs");
                if (!c || c->is_num || !o || o->is_num) err = "typed_read: cmd (a typed op) and objs (hex addresses)";
                else ok = b->typed_read ? b->typed_read(c->str, o->str, frag, (size_t)IPC_FRAG_MAX) : 0;
            }
            else if (!strcmp(op->str, "typed_crews")) { /* seat T: the player's More Ground Crews per strategic region */
                const ipc_member *s = get(m, nm, "regions");
                if (!s || s->is_num) err = "typed_crews: regions (comma-separated strategic region ids)";
                else ok = b->typed_crews ? b->typed_crews(s->str, frag, (size_t)IPC_FRAG_MAX) : 0;
            }
            /* ---- seat T3 */
            else if (!strcmp(op->str, "land_read")) { /* seat T3: a typed_land read-back on own objects (a pure read) */
                const ipc_member *c = get(m, nm, "cmd"), *o = get(m, nm, "objs");
                if (!c || c->is_num || (o && o->is_num)) err = "land_read: cmd (a typed_land op or typed_land.tactics) and objs (hex addresses)";
                else ok = b->land_read ? b->land_read(c->str, o ? o->str : "", frag, (size_t)IPC_FRAG_MAX) : 0;
            }
            /* ---- seat T2 */
            else if (!strcmp(op->str, "navair_read")) { /* seat T2: a typed_navair op's read-back on own objects */
                const ipc_member *c = get(m, nm, "cmd"), *o = get(m, nm, "objs");
                if (!c || c->is_num || !o || o->is_num) err = "navair_read: cmd (a typed_navair op) and objs (hex addresses)";
                else ok = b->navair_read ? b->navair_read(c->str, o->str, frag, (size_t)IPC_FRAG_MAX) : 0;
            }
            else if (!strcmp(op->str, "witness")) { /* the start probe's witness (a pure read) */
                const ipc_member *ob = get(m, nm, "objs"), *sp = get(m, nm, "span");
                if ((ob && ob->is_num) || (sp && !sp->is_num)) err = "witness: objs (comma-separated hex addresses), span (bytes)";
                else ok = b->witness ? b->witness(ob ? ob->str : "", sp ? sp->num : 0, frag, (size_t)IPC_FRAG_MAX) : 0;
            }
            else if (!strcmp(op->str, "diplomacy_actions")) ok = b->diplomacy_actions ? b->diplomacy_actions(frag, (size_t)IPC_FRAG_MAX) : 0; /* engineer 122: the scan's catalog */
            else if (!strcmp(op->str, "post")) {
                const ipc_member *c = get(m, nm, "cmd"), *sp = get(m, nm, "speed"), *ridm = get(m, nm, "rid"),
                                 *pz = get(m, nm, "pause");
                int allowed = 0, fam = c && !c->is_num ? ipc_family_of(c->str) : -1, reached = 0;
                for (int i = 0; c && !c->is_num && i < 1; i++) if (!strcmp(c->str, IPC_ALLOWED[i])) allowed = 1;
                /* bridge c9: the request's identity over what it asks (cmd and every argument; not v, id or rid) */
                uint64_t rh = 1469598103934665603ull;
                static const char *const AK[] = {"cmd", "objs", "vals", "obj2", "provs", "divs", "flag", "speed", "pause"};
                for (size_t k = 0; k < sizeof AK / sizeof AK[0]; k++) {
                    const ipc_member *a = get(m, nm, AK[k]); char num[24] = "";
                    if (a && a->is_num) snprintf(num, sizeof num, "#%lld", (long long)a->num);
                    rh = fnv(fnv(rh, AK[k]), !a ? "" : a->is_num ? num : a->str);
                }
                rid_entry *seen = ridm && !ridm->is_num && ipc_rid_valid(ridm->str) ? rid_find(rt, ridm->str) : NULL;
                if (ridm && (ridm->is_num || !ipc_rid_valid(ridm->str))) err = "rid: 1 to 64 of A-Z a-z 0-9 . _ : -";
                else if (seen && seen->h != rh) {
                    snprintf(why, sizeof why, "rid_conflict: request id %s was used for a different request; nothing was posted", ridm->str);
                    err = why;
                } else if (seen) { /* the first receipt again; nothing is posted */
                    snprintf(frag, (size_t)IPC_FRAG_MAX, "%s,\"replayed\":true", seen->frag);
                    ok = seen->ok;
                    char lg[300];
                    snprintf(lg, sizeof lg, "\"event\":\"post_replayed\",\"id\":%ld,\"rid\":\"%s\"", id, ridm->str);
                    b->log(lg);
                } else if (!p->build_verified) { /* bridge c9: the module's own build gate, before any other rule */
                    snprintf(why, sizeof why, "%s%.190s", strncmp(p->post_off_reason, "unsupported_build", 17) ? "unsupported_build: " : "",
                             p->post_off_reason);
                    err = why;
                } else if (fam > 0) { /* STAGE 2: a family command */
                    const ipc_member *ob = get(m, nm, "objs"), *va = get(m, nm, "vals"), *o2 = get(m, nm, "obj2"), *fl = get(m, nm, "flag"),
                                     *pv = get(m, nm, "provs"), *dv = get(m, nm, "divs");
                    int nobj = 0, check = fl && fl->is_num && (fl->num == 2 || fl->num == 3);
                    if (ob && !ob->is_num && ob->str[0]) { nobj = 1; for (const char *q = ob->str; *q; q++) if (*q == ',') nobj++; }
                    if (!p->post_enabled) { snprintf(why, sizeof why, "posting off: %s", p->post_off_reason); err = why; }
                    else if (fam >= IPC_MAX_FAMILIES || !p->fam_on[fam]) { snprintf(why, sizeof why, "family %s off: %s", IPC_ALLOWED[fam], fam < IPC_MAX_FAMILIES ? p->fam_reason[fam] : "?"); err = why; }
                    else if (!ob || ob->is_num || nobj < 1 || nobj > 32) err = "objs: 1 to 32 comma-separated object addresses";
                    else if ((va && va->is_num) || (o2 && o2->is_num) || (fl && !fl->is_num) || (pv && pv->is_num) || (dv && dv->is_num)) err = "member types";
                    else if (!(check ? rate_check_ok(rs, why, sizeof why) : rate2_ok(rs, p, nobj, why, sizeof why))) err = why;
                    else {
                        int unexplained = 0;
                        const ipc_member *rbm = get(m, nm, "rb");
                        ipc_rb_once = rbm && !rbm->is_num && !strcmp(rbm->str, "once");
                        rs->in_flight = 1;
                        long long t0 = mono_ms();
                        ok = b->post2(c->str, ob->str, va ? va->str : "", o2 ? o2->str : "", pv ? pv->str : "", dv ? dv->str : "",
                                      fl ? fl->num : 0, id, frag, (size_t)IPC_FRAG_MAX, &unexplained);
                        ipc_rb_once = 0;
                        reached = 1;
                        rs->in_flight = 0;
                        if (check) { rs->lastc = t0; if (rs->nwinc < RATE_CHECKS) rs->winc[rs->nwinc++] = t0; }
                        else {
                            rs->last2 = t0;
                            if (rs->nwin2 < RATE2_SLOTS) { rs->win2[rs->nwin2] = t0; rs->cmds2[rs->nwin2] = nobj; rs->nwin2++; }
                        }
                        if (unexplained) {
                            p->fam_on[fam] = 0;
                            snprintf(p->fam_reason[fam], sizeof p->fam_reason[fam], "switched off after an unexplained refusal");
                            b->log("\"event\":\"family_off\",\"reason\":\"unexplained refusal\"");
                        }
                    }
                } else if (!p->post_enabled) { snprintf(why, sizeof why, "posting off: %s", p->post_off_reason); err = why; }
                else if (!allowed) err = "command not on the allow-list";
                else if (!p->fam_on[0]) err = "set_game_speed not named in the launcher's opt-in";
                else if (nm != 4 + (idm ? 1 : 0) + (ridm ? 1 : 0) || (sp && pz)) err = "unexpected members for set_game_speed";
                else if (pz && (!pz->is_num || pz->num < 0 || pz->num > 1)) err = "pause: 0 (run) or 1 (pause)";
                else if (pz && !b->post_pause) err = "pause: not served by this module";
                else if (!pz && (!sp || !sp->is_num || sp->num < 0 || sp->num >= p->speed_max)) err = "speed out of the scanned range";
                else if (!rate_ok(rs, p, why, sizeof why)) err = why;
                else {
                    int unexplained = 0;
                    rs->in_flight = 1;
                    long long t0 = mono_ms();
                    ok = pz ? b->post_pause(pz->num, id, frag, (size_t)IPC_FRAG_MAX, &unexplained)
                            : b->post_speed(sp->num, id, frag, (size_t)IPC_FRAG_MAX, &unexplained);
                    reached = 1;
                    rs->in_flight = 0;
                    rs->last_post = t0;
                    if (rs->nwin < 64) rs->window[rs->nwin++] = t0;
                    if (!ok && unexplained) {
                        p->post_enabled = 0;
                        snprintf(p->post_off_reason, sizeof p->post_off_reason, "switched off after an unexplained refusal");
                        b->log("\"event\":\"posting_off\",\"reason\":\"unexplained refusal\"");
                    }
                }
                /* bridge c9: keep the receipt of a request that reached the game path (the backend ran it, any stage but
                 * none); echo the request id */
                if (reached && ridm && !strstr(frag, "\"stage\":\"none\"")) rid_store(rt, ridm->str, rh, ok, frag);
                if (err && !strstr(frag, "\"stage\":")) { /* a refusal before the game path: nothing was built */
                    size_t fl0 = strlen(frag);
                    snprintf(frag + fl0, (size_t)IPC_FRAG_MAX - fl0, "%s\"stage\":\"none\"", fl0 ? "," : "");
                }
                if (ridm && !ridm->is_num && ipc_rid_valid(ridm->str) && strlen(frag) + IPC_RID_MAX + 16 < (size_t)IPC_FRAG_MAX) {
                    size_t fl0 = strlen(frag);
                    snprintf(frag + fl0, (size_t)IPC_FRAG_MAX - fl0, "%s\"rid\":\"%s\"", fl0 ? "," : "", ridm->str);
                }
                if (err) {
                    char lg[400];
                    snprintf(lg, sizeof lg, "\"event\":\"post\",\"id\":%ld,\"cmd\":\"%s\",\"result\":\"refused_by_policy\",\"reason\":\"%s\"",
                             id, c && !c->is_num ? c->str : "?", err);
                    b->log(lg);
                }
            } else err = "unknown op";
            int w = snprintf(out, (size_t)(IPC_FRAG_MAX + 1024), "{\"v\":%d,\"id\":%ld,\"op\":\"%s\",\"ok\":%s%s%s%s%s%s}\n", IPC_PROTOCOL, id,
                             op && !op->is_num ? op->str : "", ok && !err ? "true" : "false", frag[0] ? "," : "", frag,
                             err ? ",\"error\":\"" : "", err ? err : "", err ? "\"" : "");
            pthread_mutex_unlock(mu);
            if (w <= 0 || w >= (int)sizeof cb->out || !send_all(fd, out, (size_t)w)) { free(cb); return; }
            if (authed == -1) { free(cb); return; } /* a wrong token ends the connection */
            size_t rest = at - (size_t)(nl + 1 - line);
            memmove(line, nl + 1, rest + 1); at = rest;
        }
        if (at >= sizeof cb->line - 1) break; /* a line longer than about 20 KB: drop the client (engineer 74: a fallback line with its divisions) */
    }
    free(cb);
}

#define IPC_CLIENTS_MAX 16
static int g_clients;
typedef struct { int fd; const ipc_backend *b; ipc_policy *p; rate_state *rs; rid_table *rt; const char *token; } client_arg;
static void *client_thread(void *a) {
    client_arg *ca = (client_arg *)a;
    handle(ca->fd, ca->b, ca->p, ca->rs, ca->rt, ca->token);
    close(ca->fd);
    free(ca);
    __atomic_sub_fetch(&g_clients, 1, __ATOMIC_ACQ_REL);
    return NULL;
}

int ipc_serve(const char *sock, const ipc_backend *b, ipc_policy *p) {
    char lg[600];
    pthread_mutex_lock(&g_pb.mu); g_pb.b = b; g_pb.p = p; pthread_mutex_unlock(&g_pb.mu);
    struct sockaddr_un a; memset(&a, 0, sizeof a); a.sun_family = AF_UNIX;
    if (!sock || strlen(sock) >= sizeof a.sun_path) { b->log("\"event\":\"ipc_off\",\"reason\":\"socket path missing or too long\""); return 0; }
    snprintf(a.sun_path, sizeof a.sun_path, "%s", sock);
    char dir[sizeof a.sun_path]; snprintf(dir, sizeof dir, "%s", sock);
    char *sl = strrchr(dir, '/');
    struct stat st;
    if (!sl) { b->log("\"event\":\"ipc_off\",\"reason\":\"socket path must be absolute\""); return 0; }
    *sl = 0;
    if (stat(dir, &st) || !S_ISDIR(st.st_mode) || st.st_uid != getuid() || (st.st_mode & 077)) {
        b->log("\"event\":\"ipc_off\",\"reason\":\"socket folder must be ours and mode 0700\"");
        return 0;
    }
    if (lstat(sock, &st) == 0) {
        if (!S_ISSOCK(st.st_mode) || st.st_uid != getuid()) { b->log("\"event\":\"ipc_off\",\"reason\":\"socket path taken\""); return 0; }
        unlink(sock);
    }
    char token[40] = "";
    if (!make_token(sock, token, sizeof token)) { b->log("\"event\":\"ipc_off\",\"reason\":\"no token file\""); return 0; }
    int fd = socket(AF_UNIX, SOCK_STREAM, 0);
    if (fd < 0) { b->log("\"event\":\"ipc_off\",\"reason\":\"socket()\""); return 0; }
    fcntl(fd, F_SETFD, FD_CLOEXEC);
    if (bind(fd, (struct sockaddr *)&a, sizeof a) || chmod(sock, 0600) || listen(fd, 16)) {
        snprintf(lg, sizeof lg, "\"event\":\"ipc_off\",\"reason\":\"bind/listen: %s\"", strerror(errno));
        b->log(lg); close(fd); return 0;
    }
    snprintf(lg, sizeof lg, "\"event\":\"ipc_listening\",\"protocol\":%d,\"post_enabled\":%s,\"reason\":\"%s\"",
             IPC_PROTOCOL, p->post_enabled ? "true" : "false", p->post_off_reason);
    b->log(lg);
    static rate_state rs; memset(&rs, 0, sizeof rs); /* c10: 100 KB with RATE2_SLOTS: off the thread's stack */
    static rid_table rt; memset(&rt, 0, sizeof rt);
    while (!b->killed()) {
        struct pollfd pf = {fd, POLLIN, 0};
        int pr = poll(&pf, 1, 1000);
        if (pr <= 0) continue;
        int c = accept(fd, NULL, NULL);
        if (c < 0) continue;
        fcntl(c, F_SETFD, FD_CLOEXEC);
#ifdef SO_NOSIGPIPE
        int one = 1; setsockopt(c, SOL_SOCKET, SO_NOSIGPIPE, &one, sizeof one);
#endif
        if (!peer_is_us(c)) { b->log("\"event\":\"ipc_reject\",\"reason\":\"peer is another user\""); close(c); continue; }
        /* every client its own thread (IPC_CLIENTS_MAX at once); a client beyond that is told so and closed */
        int busy = __atomic_load_n(&g_clients, __ATOMIC_ACQUIRE) >= IPC_CLIENTS_MAX;
        client_arg *ca = busy ? NULL : (client_arg *)malloc(sizeof *ca);
        pthread_t th;
        if (ca) {
            ca->fd = c; ca->b = b; ca->p = p; ca->rs = &rs; ca->rt = &rt; ca->token = token;
            __atomic_add_fetch(&g_clients, 1, __ATOMIC_ACQ_REL);
            if (pthread_create(&th, NULL, client_thread, ca) == 0) { pthread_detach(th); b->log("\"event\":\"ipc_client\""); continue; }
            __atomic_sub_fetch(&g_clients, 1, __ATOMIC_ACQ_REL);
            free(ca);
        }
        static const char full[] = "{\"v\":1,\"id\":0,\"op\":\"\",\"ok\":false,\"error\":\"too many clients at once\"}\n";
        send_all(c, full, sizeof full - 1);
        b->log("\"event\":\"ipc_reject\",\"reason\":\"too many clients at once\"");
        close(c);
    }
    while (__atomic_load_n(&g_clients, __ATOMIC_ACQUIRE) > 0) usleep(10000); /* the kill switch ends every client within 1 s */
    close(fd); unlink(sock);
    b->log("\"event\":\"ipc_closed\"");
    return 1;
}
