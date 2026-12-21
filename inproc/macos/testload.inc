/* HOI4 Live Tools in-process module: loading a save inside the running session, for TEST BEDS ONLY (core/testload.h).
 * Included by module.c after the stage-2 posting code (it uses its helpers: sread/sq, dyn_type, code_ptr, do_reads,
 * prod_stop, the armies tracker). */
#include <crt_externs.h>

static testload_facts g_load;
static int g_testbed_lock; /* HOI4_INPROC_ACCEL was exactly "1" when the module loaded (the launcher's test-bed lock) */

typedef void (*desc_fn)(void *desc);
typedef char (*load_fn)(void *ctrl, void *desc, int32_t *tag);
typedef void *(*ctrl_fn)(void *idler);

typedef struct {
    int refs; dispatch_semaphore_t done;
    long long queued_us, deadline_us, main_us;
    int requeues, ran, loaded;
    char name[TESTLOAD_NAME_MAX + 1];
    int32_t tag_req, tag_used;
    reads_t before, after;
    char reason[200];
    int start_step, started_before, started_after; /* -1 not resolved; 0 not needed; 1 ran */
} jobload_t;
static void jobload_release(jobload_t *j) { if (__atomic_sub_fetch(&j->refs, 1, __ATOMIC_ACQ_REL) == 0) { dispatch_release(j->done); free(j); } }
static void jobload_finish(jobload_t *j) { dispatch_semaphore_signal(j->done); jobload_release(j); }

static void run_jobload(void *ctx) {
    jobload_t *j = (jobload_t *)ctx;
    long long t0 = mono_us();
    if (t0 > j->deadline_us) { snprintf(j->reason, sizeof j->reason, "the main thread did not reach the load within 2 s"); jobload_finish(j); return; }
    if (killed()) { snprintf(j->reason, sizeof j->reason, "kill switch"); jobload_finish(j); return; }
    /* the point where the UI could act: no thread-forbid count (the load asserts it) */
    int32_t fc = -1;
    uint64_t acc = g_t.forbid.accessor + (uint64_t)g_slide;
    int *pc = code_ptr(acc) ? ((tlv_fn)(uintptr_t)acc)() : NULL;
    if (!pc || !sread((uint64_t)(uintptr_t)pc, &fc, 4)) { snprintf(j->reason, sizeof j->reason, "thread-forbid count unreadable"); jobload_finish(j); return; }
    if (fc != 0) {
        if (t0 + 3000 < j->deadline_us) {
            j->requeues++;
            dispatch_after_f(dispatch_time(DISPATCH_TIME_NOW, 2 * NSEC_PER_MSEC), dispatch_get_main_queue(), j, run_jobload);
            return;
        }
        snprintf(j->reason, sizeof j->reason, "game-state access forbidden until the deadline (count %d)", fc); jobload_finish(j); return;
    }
    /* a loaded single-player game, paused, the roots what the scan says */
    uint64_t gs, idler, vp, getter, q, server, cget;
    char qt[64], st[64];
    if (!g_gs_glob || !g_idler_glob || !sq(g_gs_glob + (uint64_t)g_slide, &gs) || !sq(gs, &vp) || vp != g_vt_gs ||
        !sq(g_idler_glob + (uint64_t)g_slide, &idler) || !sq(idler, &vp) || vp != g_vt_idler) {
        snprintf(j->reason, sizeof j->reason, "no loaded game"); jobload_finish(j); return;
    }
    if (!sq(vp + g_t.cap[CAP_QUEUE_ROOT].extra, &getter) || !code_ptr(getter)) { snprintf(j->reason, sizeof j->reason, "queue getter not game code"); jobload_finish(j); return; }
    q = (uint64_t)(uintptr_t)((getq_fn)(uintptr_t)getter)((void *)(uintptr_t)idler);
    if (!dyn_type(q, qt, sizeof qt) || strcmp(qt, "8CSession") || !sq(q + g_t.post.server_off, &server) ||
        !dyn_type(server, st, sizeof st) || strcmp(st, "12CDummyServer")) {
        snprintf(j->reason, sizeof j->reason, "not a single-player session (%s / %s): never loads in multiplayer", qt, st); jobload_finish(j); return;
    }
    if (!do_reads(&j->before) || !j->before.has_date) { snprintf(j->reason, sizeof j->reason, "the date and country are unreadable before the load"); jobload_finish(j); return; }
    if (!j->before.paused) { snprintf(j->reason, sizeof j->reason, "the game is running: pause it first (the load window is opened from the paused game)"); jobload_finish(j); return; }
    if (!sq(vp + g_load.ctrl_slot, &cget) || !code_ptr(cget)) { snprintf(j->reason, sizeof j->reason, "the save controller getter is not game code"); jobload_finish(j); return; }
    uint64_t ctrl = (uint64_t)(uintptr_t)((ctrl_fn)(uintptr_t)cget)((void *)(uintptr_t)idler);
    uint64_t fload = g_load.load + (uint64_t)g_slide, fctor = g_load.desc_ctor + (uint64_t)g_slide, fdtor = g_load.desc_dtor + (uint64_t)g_slide;
    if (!ctrl || !code_ptr(fload) || !code_ptr(fctor) || !code_ptr(fdtor)) { snprintf(j->reason, sizeof j->reason, "no save controller, or the load functions are not game code"); jobload_finish(j); return; }
    /* the country the player takes: the request's, else the current player's (as the game's own savecheck does) */
    int32_t t1 = 0, t2 = 0;
    if (!sread(gs + g_load.tag_off, &t1, 4) || !sread(gs + g_load.tag_alt_off, &t2, 4)) { snprintf(j->reason, sizeof j->reason, "player country unreadable"); jobload_finish(j); return; }
    j->tag_used = j->tag_req > 0 ? j->tag_req : (t1 > 0 ? t1 : t2);
    if (j->tag_used <= 0 || j->tag_used >= 4096) { snprintf(j->reason, sizeof j->reason, "no player country (%d)", j->tag_used); jobload_finish(j); return; }
    /* the description, built by the game's own constructor; the name inline (<= 22 bytes: nothing allocated) */
    static uint8_t desc[0x200] __attribute__((aligned(16)));
    memset(desc, 0, sizeof desc);
    ((desc_fn)(uintptr_t)fctor)(desc);
    uint8_t *nm = desc + g_load.name_off;
    if (nm[0] != 0) { snprintf(j->reason, sizeof j->reason, "the description's name is not an empty string after its constructor"); ((desc_fn)(uintptr_t)fdtor)(desc); jobload_finish(j); return; }
    size_t len = strlen(j->name);
    nm[0] = (uint8_t)(len * 2); memcpy(nm + 1, j->name, len); nm[1 + len] = 0;
    logj("\"event\":\"load_save\",\"phase\":\"start\",\"name\":\"%s\",\"tag\":%d,\"date_before\":\"%s\"", j->name, j->tag_used, j->before.date_s);
    long long tl = mono_us();
    char ok = ((load_fn)(uintptr_t)fload)((void *)(uintptr_t)ctrl, desc, &j->tag_used);
    j->main_us = mono_us() - tl;
    nm[0] = 0; /* the destructor frees nothing of ours */
    ((desc_fn)(uintptr_t)fdtor)(desc);
    j->ran = 1; j->loaded = ok != 0;
    /* the step a normal load ends with: the game's own start-game command's execute (it reads only globals). The direct
     * load leaves the session's "started" byte at 0 and the pause key dead until it runs (core/clock.h); run it only then */
    j->start_step = -1; j->started_after = -1;
    if (ok && g_t.clock[2].ok && g_t.clock[3].ok && code_ptr(g_t.clock[3].value + (uint64_t)g_slide)) {
        uint64_t gs2 = 0; uint8_t st = 2;
        if (sq(g_gs_glob + (uint64_t)g_slide, &gs2) && sread(gs2 + g_t.clock[2].value, &st, 1)) {
            j->started_before = st;
            if (st == 0) {
                static uint8_t dummy[0x40] __attribute__((aligned(16)));
                ((void (*)(void *))(uintptr_t)(g_t.clock[3].value + (uint64_t)g_slide))(dummy);
                j->start_step = 1;
            } else j->start_step = 0;
            st = 2;
            if (sq(g_gs_glob + (uint64_t)g_slide, &gs2) && sread(gs2 + g_t.clock[2].value, &st, 1)) j->started_after = st;
        }
    }
    /* what the module keeps from the old game: the armies tracker starts a new epoch at its next read */
    g_armies_track_on = 0;
    if (!do_reads(&j->after) || !j->after.has_date) snprintf(j->reason, sizeof j->reason, "the date and country are unreadable after the load");
    else if (!ok) snprintf(j->reason, sizeof j->reason, "the game's load answered false");
    logj("\"event\":\"load_save\",\"phase\":\"done\",\"ok\":%s,\"main_ms\":%.1f,\"date_after\":\"%s\",\"tag_after\":%d,\"start_step\":%d,\"started_before\":%d,\"started_after\":%d",
         ok ? "true" : "false", j->main_us / 1000.0, j->after.date_s, j->after.tag, j->start_step, j->started_before, j->started_after);
    jobload_finish(j);
}

/* the save folder of this game, from its own arguments */
static int load_save_dir(char *out, size_t n) {
    return testload_save_dir(*_NSGetArgc(), *_NSGetArgv(), getenv("HOME"), out, n);
}

static void settle_ping(void *s) { dispatch_semaphore_signal((dispatch_semaphore_t)s); }

static int be_load_save(const char *name, int64_t tag, char *out, size_t n) {
    if (!g_testbed_lock) { snprintf(out, n, "\"result\":\"refused\",\"reason\":\"the in-session load is off: this game was not launched for a test bed (HOI4_INPROC_ACCEL)\""); return 0; }
    if (!g_policy.build_verified) { snprintf(out, n, "\"result\":\"refused\",\"reason\":\"unsupported_build\""); return 0; }
    if (!g_load.ok) { snprintf(out, n, "\"result\":\"refused\",\"reason\":\"the save load is not resolved on this build\""); return 0; }
    const char *why = testload_name_check(name);
    if (why) { snprintf(out, n, "\"result\":\"refused\",\"reason\":\"%s\"", why); return 0; }
    if (tag < 0 || tag >= 4096) { snprintf(out, n, "\"result\":\"refused\",\"reason\":\"tag: a country tag id 1..4095, or 0 for the current player's\""); return 0; }
    /* the file: a regular file of the game's own save folder, written by the game (its first bytes) */
    char dir[1024], path[1100];
    if (!load_save_dir(dir, sizeof dir)) { snprintf(out, n, "\"result\":\"refused\",\"reason\":\"the game's save folder is unknown\""); return 0; }
    snprintf(path, sizeof path, "%s/%s", dir, name);
    struct stat sst; uint8_t head[8] = {0};
    int fd = open(path, O_RDONLY | O_NOFOLLOW | O_CLOEXEC);
    ssize_t got = fd >= 0 ? read(fd, head, sizeof head) : -1;
    int good = fd >= 0 && !fstat(fd, &sst) && S_ISREG(sst.st_mode) && sst.st_uid == getuid() && sst.st_size > 64 &&
               sst.st_size < (off_t)1 << 30 && got > 0 && testload_magic_ok(head, (size_t)got);
    if (fd >= 0) close(fd);
    if (!good) { snprintf(out, n, "\"result\":\"refused\",\"reason\":\"not a save the game wrote in its own save folder: %s\"", name); return 0; }
    /* the producer's regions and image belong to the old game: stop it before the load (the runtime restarts it) */
    int was_producing = g_prod.on;
    if (was_producing) prod_stop();
    jobload_t *j = (jobload_t *)calloc(1, sizeof *j);
    if (!j) return 0;
    snprintf(j->name, sizeof j->name, "%s", name);
    j->tag_req = (int32_t)tag;
    j->refs = 2; j->done = dispatch_semaphore_create(0);
    j->queued_us = mono_us(); j->deadline_us = j->queued_us + 2000000;
    dispatch_async_f(dispatch_get_main_queue(), j, run_jobload);
    /* a load takes seconds (a 1936 save about 3 to 10 s): wait up to 3 minutes; the job never starts after its deadline */
    if (dispatch_semaphore_wait(j->done, dispatch_time(DISPATCH_TIME_NOW, 180 * NSEC_PER_SEC))) {
        snprintf(out, n, "\"result\":\"not_answered\",\"reason\":\"the load did not finish within 180 s\",\"producer_stopped\":%s", was_producing ? "true" : "false");
        return 0; /* the job keeps its reference */
    }
    int ok = j->ran && j->loaded && j->after.ok && j->after.has_date;
    /* after a load the main thread stays busy for about a second (live: a speed post right after expired at 1059 ms or
     * waited 991 ms): the answer waits until the main thread runs an empty job within one frame again, so the caller's
     * next post finds it free (at most 5 s; settle_ms says how long) */
    double settle_ms = -1;
    if (ok) {
        long long s0 = mono_us();
        while (mono_us() - s0 < 5000000) {
            dispatch_semaphore_t s = dispatch_semaphore_create(0);
            long long q = mono_us();
            dispatch_async_f(dispatch_get_main_queue(), s, settle_ping);
            if (dispatch_semaphore_wait(s, dispatch_time(DISPATCH_TIME_NOW, 5 * NSEC_PER_SEC))) break; /* s leaks: the job still holds it */
            dispatch_release(s);
            if (mono_us() - q < 50000) break;
        }
        settle_ms = (mono_us() - s0) / 1000.0;
    }
    snprintf(out, n, "\"result\":\"%s\",\"name\":\"%s\",\"tag\":%d,\"before\":{\"date\":\"%s\",\"tag\":%d,\"tag_s\":\"%s\"},"
             "\"after\":{\"date\":\"%s\",\"tag\":%d,\"tag_s\":\"%s\",\"paused\":%s},\"main_ms\":%.1f,\"wait_ms\":%.1f,\"requeues\":%d,"
             "\"producer_stopped\":%s,\"start_step\":\"%s\",\"started_before\":%d,\"started_after\":%d,\"settle_ms\":%.1f,\"reason\":\"%s\"",
             ok ? "loaded" : (j->ran ? "load_failed" : "refused"), j->name, j->tag_used, j->before.date_s, j->before.tag, j->before.tag_s,
             j->after.date_s, j->after.tag, j->after.tag_s, j->after.paused ? "true" : "false", j->main_us / 1000.0,
             (mono_us() - j->queued_us) / 1000.0, j->requeues, was_producing ? "true" : "false",
             j->start_step < 0 ? "unresolved" : j->start_step ? "ran" : "not_needed", j->started_before, j->started_after, settle_ms, j->reason);
    jobload_release(j);
    return ok;
}
