/* HOI4 Live Tools in-process module, macOS loader. STAGE 0 (read-only) + STAGE 1 (one command, opt-in).
 *
 * Loaded only when the project's own launcher starts the game with DYLD_INSERT_LIBRARIES set (opt-in, default
 * off; the game's files are never changed). What it does, and all it does:
 *   1. In the constructor: stays inert unless the host is the HOI4 executable and HOI4_INPROC_LOG names a log;
 *      removes DYLD_INSERT_LIBRARIES from the environment so programs the game starts do not load it; logs "loaded".
 *   2. On its own thread, after a delay: scans the game's image in memory with the same scanner the offline test
 *      runs on the executable file (core/scan.c, core/cmd.c), writes the capability table to the log and a cache.
 *   3. Waits for a loaded game: finds the game-state and idler roots by their RTTI dynamic type, logs reads (date,
 *      speed and pause, player) for comparison with the external runtime's hoi4_overview.
 *   4. STAGE 1, only when the launcher passes HOI4_INPROC_SOCK (a socket path in the run folder): serves the local
 *      channel (core/ipc.c). Posting is OFF unless the launcher ALSO passes HOI4_INPROC_POST=set_game_speed and every
 *      stage-1 capability resolved on this build. Then, per request, it queues ONE job onto the process main thread
 *      (the thread whose Cocoa event pump delivers the UI's input), where it checks the game's own thread rule
 *      (_ThreadForbidCount == 0), the session (single player), the sender Post will stamp and the authorisation the
 *      command requires, creates the command with the game's exported factory, fills its one field, and hands it to
 *      the game's Post exactly as the UI's speed handler does. The game stamps the sender; the module never writes
 *      game state. Every post is logged with its fields, result and timings.
 * Every read of game memory goes through vm_read_overwrite on its own task, which returns an error instead of
 * faulting. Game functions are called only on the main thread, only at addresses whose code pattern the scan proved,
 * on objects whose dynamic type was checked first. Kill switch: a file named <log>.off makes it inert (no new posts,
 * the channel closes) within about 2 s. */
#include "../core/caps.h"
#include "../core/ipc.h"
#include "../core/policy.h"
#include "../core/mio.h"
#include "../core/focus.h"
#include "../core/gcmds.h" /* ---- command rows */
#include "../core/testload.h" /* test-bed save load */
#include "../core/oready.h" /* order readiness */
#include "../core/capture.h"
#include "../core/clock.h"
#include "../core/mainjob.h" /* the hourly reads in one main-thread job */
#include <sys/mman.h>
#include <semaphore.h>
#include <dispatch/dispatch.h>
#include <dlfcn.h>
#include <fcntl.h>
#include <mach-o/dyld.h>
#include <mach/mach.h>
#include <pthread.h>
#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <ctype.h>
#include <sys/stat.h>
#include <time.h>
#include <unistd.h>

#define MODULE_VERSION "stage2-1"
static int g_log = -1;
static char g_log_path[1024];
static long g_log_bytes;
static pthread_mutex_t g_log_mu = PTHREAD_MUTEX_INITIALIZER;
static char g_sock_env[1024], g_post_env[1024]; /* engineer 159: 1024 (every family named is 288 bytes, the old 256 dropped the whole opt-in); copied and removed from the environment in the constructor */

static long long now_ms(void) {
    struct timespec t; clock_gettime(CLOCK_REALTIME, &t);
    return (long long)t.tv_sec * 1000 + t.tv_nsec / 1000000;
}
static long long mono_us(void) {
    struct timespec t; clock_gettime(CLOCK_MONOTONIC, &t);
    return (long long)t.tv_sec * 1000000 + t.tv_nsec / 1000;
}

static void logj(const char *fmt, ...) {
    if (g_log < 0 || g_log_bytes > (8L << 20)) return; /* bounded: at most 8 MiB per game process */
    char body[40960], line[41100]; /* the capability line carries every stage-2 type (engineer 71: up to 32) */
    va_list ap; va_start(ap, fmt); vsnprintf(body, sizeof body, fmt, ap); va_end(ap);
    int n = snprintf(line, sizeof line, "{\"t\":%lld,%s}\n", now_ms(), body);
    pthread_mutex_lock(&g_log_mu);
    if (n > 0) { ssize_t w = write(g_log, line, (size_t)(n < (int)sizeof line ? n : (int)sizeof line - 1)); if (w > 0) g_log_bytes += w; }
    pthread_mutex_unlock(&g_log_mu);
}

/* Fault-free read of this process's memory. */
static int sread(uint64_t addr, void *buf, size_t n) {
    vm_size_t got = 0;
    if (addr < 0x10000 || addr > 0x7fffffff0000ULL) return 0;
    kern_return_t kr = vm_read_overwrite(mach_task_self(), (vm_address_t)addr, (vm_size_t)n, (vm_address_t)buf, &got);
    return kr == KERN_SUCCESS && got == n;
}
static int sq(uint64_t a, uint64_t *v) { return sread(a, v, 8); }
static int plausible(uint64_t p) { return p >= 0x10000 && p <= 0x7fffffff0000ULL; }

static int killed(void) {
    char p[1100]; struct stat st;
    snprintf(p, sizeof p, "%s.off", g_log_path);
    return stat(p, &st) == 0;
}

/* libc++ std::string (x86_64): short form when bit 0 of the first byte is clear */
static int read_string(uint64_t a, char *out, size_t cap) {
    uint8_t h[24];
    if (!sread(a, h, 24)) return 0;
    size_t size; uint64_t ptr = 0;
    if (!(h[0] & 1)) { size = h[0] >> 1; if (size > 22 || size + 1 > cap) return 0; memcpy(out, h + 1, size); }
    else {
        uint64_t c, s; memcpy(&c, h, 8); memcpy(&s, h + 8, 8); memcpy(&ptr, h + 16, 8);
        if (s + 1 > cap || s > (c & ~1ULL) || !sread(ptr, out, (size_t)s)) return 0;
        size = (size_t)s;
    }
    out[size] = 0;
    return 1;
}

/* Itanium RTTI: the dynamic type name of the object at obj (vptr[-1] = typeinfo, typeinfo+8 = name). */
static int dyn_type(uint64_t obj, char *out, size_t cap) {
    uint64_t vp, ti, nm; char b[64];
    out[0] = 0;
    if (!plausible(obj) || !sq(obj, &vp) || !plausible(vp) || !sq(vp - 8, &ti) || !plausible(ti) || !sq(ti + 8, &nm) ||
        !plausible(nm) || !sread(nm, b, sizeof b))
        return 0;
    b[sizeof b - 1] = 0;
    /* The witness also walks untyped pointer slots. Random readable bytes
       are not a type name and must not corrupt the channel's UTF-8 JSON. */
    if (!b[0]) return 0;
    for (size_t i = 0; b[i]; i++)
        if ((unsigned char)b[i] < 0x20 || (unsigned char)b[i] > 0x7e || b[i] == '"' || b[i] == '\\') return 0;
    snprintf(out, cap, "%s", b);
    return 1;
}

/* the external runtime's calendar (native/src/calendar.rs). Only the engine's own date range (4-digit years) is
   checked here: the module serves testing sessions of mods with their own calendar (a start centuries before 1936, 5 Dec
   2026) as well as campaigns, and the external runtime's date gate judges every date it reads by the session
   (campaign: the verified 1936..2000; testing: the loaded game's calendar). */
static int date_text(int32_t raw, char *out, size_t n) {
    static const int months[12] = {31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31};
    long long hours = (long long)raw - 43800000LL;
    long long year = hours >= 0 ? hours / 8760 : -((-hours + 8759) / 8760);
    if (year < 0 || year > 9999) return 0;
    long long rem = hours - year * 8760, day = rem / 24, hour = rem % 24 + 1;
    int month = 1;
    for (int i = 0; i < 12 && day >= months[i]; i++) { day -= months[i]; month++; }
    snprintf(out, n, "%04lld.%02d.%02lld.%02lld", year, month, day + 1, hour);
    return 1;
}

/* ---- shared state (written by the worker before the channel starts, read by the channel and main-thread jobs) ---- */
static scan_image g_im;
static caps_table g_t;
static int64_t g_slide;
static uint64_t g_vt_gs, g_vt_idler;           /* slid */
static volatile uint64_t g_gs_glob, g_idler_glob; /* unslid globals, found by dynamic type */
static ipc_policy g_policy;

typedef struct {
    int ok, has_date;
    int32_t date, speed, tag;
    uint8_t paused;
    char date_s[24], tag_s[8];
} reads_t;

/* The idler's pause byte from the scanned pause toggle (core/clock.c); the build table's column only
 * when the scan did not resolve (1.20.3's row had the 1.20.2 offset: the idler grew before it). */
static uint64_t paused_off(void) { return g_t.clock[0].ok ? g_t.clock[0].extra : g_t.fields ? g_t.fields->paused : 0; }

/* The game is inside an update that pumps frames from within itself ("frame smoothing" sets the
 * byte the hour clock checks, core/clock.c). A main-thread job run from such a pumped frame would read or post into a
 * half-updated hour: every core job waits for the next pump instead. 0 when the byte is not resolved or unreadable. */
static int mid_update(void) {
    if (!g_t.clock[1].ok || !g_gs_glob) return 0;
    uint64_t gs; uint8_t b = 0;
    if (!sq(g_gs_glob + (uint64_t)g_slide, &gs) || !sread(gs + g_t.clock[1].value, &b, 1)) return 0;
    return b != 0;
}

/* The stage-0 reads, plus the speed through the scanned Execute field when no per-build table exists. */
static int do_reads(reads_t *r) {
    memset(r, 0, sizeof *r);
    uint64_t gs, idler, vp;
    if (!g_gs_glob || !g_idler_glob) return 0;
    if (!sq(g_gs_glob + (uint64_t)g_slide, &gs) || !sq(gs, &vp) || vp != g_vt_gs) return 0;
    if (!sq(g_idler_glob + (uint64_t)g_slide, &idler) || !sq(idler, &vp) || vp != g_vt_idler) return 0;
    const caps_fields *f = g_t.fields;
    uint64_t speed_off = g_t.speed.ok ? g_t.speed.speed_field : (f ? f->speed : 0);
    if (!speed_off || !sread(gs + speed_off, &r->speed, 4) || r->speed < 0 || r->speed > 4) return 0;
    if (f) {
        if (!sread(gs + f->date, &r->date, 4) || !sread(idler + paused_off(), &r->paused, 1) ||
            !sread(gs + f->player_tag, &r->tag, 4) || !date_text(r->date, r->date_s, sizeof r->date_s) || r->paused > 1 ||
            r->tag <= 0 || r->tag >= 4096)
            return 0;
        r->has_date = 1;
        uint64_t db, data; uint8_t hdr[16];
        if (sq(f->tag_db_global + (uint64_t)g_slide, &db) && sread(db, hdr, 16)) {
            int32_t cap, size; memcpy(&data, hdr, 8); memcpy(&cap, hdr + 8, 4); memcpy(&size, hdr + 12, 4);
            if (size >= 0 && size <= cap && r->tag < size && !read_string(data + (uint64_t)r->tag * f->tag_stride, r->tag_s, sizeof r->tag_s))
                r->tag_s[0] = 0;
        }
    }
    r->ok = 1;
    return 1;
}

static int reads_json(const reads_t *r, char *out, size_t n) {
    if (!r->ok) return snprintf(out, n, "\"in_game\":false"), 0;
    if (r->has_date)
        snprintf(out, n, "\"in_game\":true,\"date\":{\"raw\":%d,\"text\":\"%s\"},\"speed\":%d,\"paused\":%s,\"player_tag_id\":%d,\"player\":\"%s\"",
                 r->date, r->date_s, r->speed, r->paused ? "true" : "false", r->tag, r->tag_s);
    else
        snprintf(out, n, "\"in_game\":true,\"speed\":%d,\"date\":null,\"paused\":null,\"player\":null,\"reads\":\"speed only (no field table)\"", r->speed);
    return 1;
}

/* ---- the main-thread job: everything that calls the game happens here ---- */
typedef void *(*factory_fn)(void);
typedef void *(*getq_fn)(void *);
typedef unsigned char (*post_fn)(void *, void *, int);
typedef int *(*tlv_fn)(void);

typedef struct {
    int refs;                 /* 2: the waiting channel thread and the queued job; the last one out frees */
    int probe_only;
    int32_t speed; long id;
    long long queued_us, deadline_us;
    /* results */
    int ran, main_thread, forbid, requeues, posted, post_ret, refused, unexplained;
    int sender; int32_t speed_before;
    int pause_target;          /* -1 a speed job; 0/1 the pause job's target */
    int paused_before, paused_after, pause_called, mid_requeues;
    long long ran_us, post_us;
    char reason[200], queue_type[64], server_type[64];
    dispatch_semaphore_t done;
} job_t;

static void job_release(job_t *j) {
    if (__atomic_sub_fetch(&j->refs, 1, __ATOMIC_ACQ_REL) == 0) { dispatch_release(j->done); free(j); }
}

static void finish(job_t *j) { dispatch_semaphore_signal(j->done); job_release(j); }

static int code_ptr(uint64_t a) { /* inside the game image's __text (slid) */
    return a >= g_im.text_addr + (uint64_t)g_slide && a < g_im.text_addr + g_im.text_size + (uint64_t)g_slide;
}

/* Why the toggle's own gate held (core/clock.h, scanned): the game state's "session started" byte (0: the game's start
 * step has not run, e.g. after a load that skipped it), else the gate's member objects by class (the window that holds the
 * pause key is one of them). Reads only. */
static void gate_reason(uint64_t gs, uint64_t idler, int b, char *out, size_t n) {
    uint8_t st = 2; uint64_t holder = 0;
    if (!g_t.clock[2].ok) { snprintf(out, n, "the game's own pause gate kept it %s (gate not resolved on this build)", b ? "paused" : "running"); return; }
    if (sread(gs + g_t.clock[2].value, &st, 1) && st == 0) {
        snprintf(out, n, "the game's own pause gate kept it %s: the session is not started (game state +0x%llx = 0: the game's start step has not run)",
                 b ? "paused" : "running", (unsigned long long)g_t.clock[2].value);
        return;
    }
    size_t at = (size_t)snprintf(out, n, "the game's own pause gate kept it %s: session started %d; a window of the gate holds it:", b ? "paused" : "running", st);
    char cls[64] = "";
    if (sq(idler + g_t.clock[2].extra, &holder) && dyn_type(holder, cls, sizeof cls) && at < n) at += (size_t)snprintf(out + at, n - at, " %s", cls);
    for (int i = 0; i < g_gate_nmembers && at < n; i++) {
        uint64_t mo = 0; char mc[64] = "";
        if (holder && sq(holder + g_gate_members[i], &mo) && mo && dyn_type(mo, mc, sizeof mc)) at += (size_t)snprintf(out + at, n - at, " +0x%x %s", g_gate_members[i], mc);
    }
}

/* The session's type, read from the server class on the session both module stages post to: the single player
 * dummy server, a hosting server (network or dedicated) or a client's proxy of the remote host. Written on the main
 * thread (each stage's job, each armies read), read by the hello and the armies answer. A multiplayer session never
 * posts (both stages refuse it); the type tells the runtime whether it owns the clock. */
static char g_session_server[48]; /* the class name as read; "" until the first main-thread read */
static const char *session_kind(const char *server) {
    if (!server[0]) return "unknown";
    if (!strcmp(server, "12CDummyServer")) return "single_player";
    if (!strcmp(server, "14CNetworkServer") || !strcmp(server, "16CDedicatedServer")) return "host";
    if (!strcmp(server, "12CProxyServer")) return "client";
    return "unknown";
}
static void session_note(const char *server) {
    if (strcmp(g_session_server, server)) snprintf(g_session_server, sizeof g_session_server, "%s", server);
}
/* main thread only: the same idler -> queue getter -> session -> server read the stages make before a post */
static void session_refresh_main(void) {
    uint64_t idler, vp, getter, q, server;
    char type[48];
    if (!g_idler_glob || !g_t.post.server_off || !sq(g_idler_glob + (uint64_t)g_slide, &idler) || !sq(idler, &vp) ||
        vp != g_vt_idler || !sq(vp + g_t.cap[CAP_QUEUE_ROOT].extra, &getter) || !code_ptr(getter))
        return;
    q = (uint64_t)(uintptr_t)((getq_fn)(uintptr_t)getter)((void *)(uintptr_t)idler);
    if (!dyn_type(q, type, sizeof type) || strcmp(type, "8CSession")) return;
    if (sq(q + g_t.post.server_off, &server) && dyn_type(server, type, sizeof type)) session_note(type);
}

static void run_job(void *ctx) {
    job_t *j = (job_t *)ctx;
    long long now = mono_us();
    j->ran = 1; j->ran_us = now - j->queued_us;
    j->main_thread = pthread_main_np() == 1;
    if (!j->main_thread) { snprintf(j->reason, sizeof j->reason, "job ran off the main thread"); j->unexplained = 1; finish(j); return; }
    if (killed()) { snprintf(j->reason, sizeof j->reason, "kill switch"); finish(j); return; }
    if (now > j->deadline_us) { snprintf(j->reason, sizeof j->reason, "expired before the main thread ran it (%lld ms)", j->ran_us / 1000); finish(j); return; }
    /* the game's own thread rule, read through its own accessor (proven by 6,4xx unanimous call sites) */
    uint64_t acc = g_t.forbid.accessor + (uint64_t)g_slide;
    int *pc = code_ptr(acc) ? ((tlv_fn)(uintptr_t)acc)() : NULL;
    int32_t fc = -1;
    if (!pc || !sread((uint64_t)(uintptr_t)pc, &fc, 4)) { snprintf(j->reason, sizeof j->reason, "thread-forbid count unreadable"); j->unexplained = 1; finish(j); return; }
    j->forbid = fc;
    int mid = fc == 0 && mid_update();
    if (fc != 0 || mid) {
        if (now + 3000 < j->deadline_us) { /* not now: try again at the next pump, until the deadline */
            j->requeues++; j->mid_requeues += mid;
            dispatch_after_f(dispatch_time(DISPATCH_TIME_NOW, 2 * NSEC_PER_MSEC), dispatch_get_main_queue(), j, run_job);
            return;
        }
        if (mid) snprintf(j->reason, sizeof j->reason, "the game stayed inside an update until the deadline");
        else snprintf(j->reason, sizeof j->reason, "game-state access forbidden on the main thread until the deadline (count %d)", fc);
        finish(j); return;
    }
    /* the game is loaded and the roots are what the scan says */
    uint64_t gs, idler, vp, q, server;
    if (!g_gs_glob || !g_idler_glob || !sq(g_gs_glob + (uint64_t)g_slide, &gs) || !sq(gs, &vp) || vp != g_vt_gs ||
        !sq(g_idler_glob + (uint64_t)g_slide, &idler) || !sq(idler, &vp) || vp != g_vt_idler) {
        snprintf(j->reason, sizeof j->reason, "no loaded game"); finish(j); return;
    }
    if (g_gs_glob != g_t.speed.gs_global) { snprintf(j->reason, sizeof j->reason, "Execute's game-state global differs from the root"); j->unexplained = 1; finish(j); return; }
    if (!sread(gs + g_t.speed.speed_field, &j->speed_before, 4)) { snprintf(j->reason, sizeof j->reason, "speed unreadable"); finish(j); return; }
    /* the session the UI posts to: idler->vfunc(queue slot)(), the same call the UI makes */
    uint64_t getter;
    if (!sq(vp + g_t.cap[CAP_QUEUE_ROOT].extra, &getter) || !code_ptr(getter)) { snprintf(j->reason, sizeof j->reason, "queue getter not game code"); j->unexplained = 1; finish(j); return; }
    q = (uint64_t)(uintptr_t)((getq_fn)(uintptr_t)getter)((void *)(uintptr_t)idler);
    if (!dyn_type(q, j->queue_type, sizeof j->queue_type) || strcmp(j->queue_type, "8CSession")) {
        snprintf(j->reason, sizeof j->reason, "the queue is not a CSession"); j->unexplained = 1; finish(j); return;
    }
    if (!sq(q + g_t.post.server_off, &server) || !dyn_type(server, j->server_type, sizeof j->server_type)) {
        snprintf(j->reason, sizeof j->reason, "no server on the session"); j->unexplained = 1; finish(j); return;
    }
    session_note(j->server_type);
    if (strcmp(j->server_type, "12CDummyServer")) { /* stage 1: single player only */
        snprintf(j->reason, sizeof j->reason, "not single player (server %s): stage 1 never posts in multiplayer", j->server_type);
        finish(j); return;
    }
    if (j->pause_target >= 0) { /* the pause: the idler's own toggle, as the pause key and the top bar's button call it */
        uint8_t b = 2;
        uint64_t off = paused_off(), fn = 0;
        if (!g_t.clock[0].ok) { snprintf(j->reason, sizeof j->reason, "the pause toggle did not resolve on this build"); finish(j); return; }
        if (!off || !sread(idler + off, &b, 1) || b > 1) { snprintf(j->reason, sizeof j->reason, "pause byte unreadable"); j->unexplained = 1; finish(j); return; }
        j->paused_before = b;
        if (b == j->pause_target) { snprintf(j->reason, sizeof j->reason, "already %s", b ? "paused" : "running"); finish(j); return; }
        if (j->probe_only) { snprintf(j->reason, sizeof j->reason, "probe: every check passed, nothing called"); finish(j); return; }
        if (!sq(vp + g_t.clock[0].value, &fn) || !code_ptr(fn)) { snprintf(j->reason, sizeof j->reason, "the toggle slot is not game code"); j->unexplained = 1; finish(j); return; }
        long long t0 = mono_us();
        ((void (*)(void *, int))(uintptr_t)fn)((void *)(uintptr_t)idler, 1); /* reason 1: the player's (the key's and button's) */
        j->post_us = mono_us() - t0;
        j->pause_called = 1;
        b = 2;
        sread(idler + off, &b, 1);
        j->paused_after = b;
        if (b != j->pause_target) gate_reason(gs, idler, b, j->reason, sizeof j->reason);
        finish(j); return;
    }
    int32_t snd = -1;
    if (!sread(q + g_t.post.sender_src, &snd, 4)) { snprintf(j->reason, sizeof j->reason, "sender unreadable"); finish(j); return; }
    j->sender = snd;
    if ((uint32_t)snd != g_t.speed.required_sender) {
        snprintf(j->reason, sizeof j->reason, "Post would stamp sender %d; this command requires %u (Post would drop it)", snd, g_t.speed.required_sender);
        finish(j); return;
    }
    if (j->probe_only) { snprintf(j->reason, sizeof j->reason, "probe: every check passed, nothing posted"); finish(j); return; }
    /* create with the game's factory, check what it built, fill the one field the UI fills, post as the UI does */
    uint64_t fac = g_t.speed.factory + (uint64_t)g_slide, post = g_t.post.post + (uint64_t)g_slide;
    if (!code_ptr(fac) || !code_ptr(post)) { snprintf(j->reason, sizeof j->reason, "factory/post not game code"); j->unexplained = 1; finish(j); return; }
    void *cmd = ((factory_fn)(uintptr_t)fac)();
    uint64_t cvp = 0; int32_t csender = 0, cval = -1;
    if (!cmd || !sq((uint64_t)(uintptr_t)cmd, &cvp) || cvp != g_t.speed.vtable + (uint64_t)g_slide ||
        !sread((uint64_t)(uintptr_t)cmd + 0xc, &csender, 4) || csender != -1 ||
        !sread((uint64_t)(uintptr_t)cmd + g_t.speed.payload_off, &cval, 4) || cval != 0) {
        /* never post or call anything on an object we do not recognise; 40 bytes are left unfreed */
        snprintf(j->reason, sizeof j->reason, "the factory built an unexpected object"); j->unexplained = 1; finish(j); return;
    }
    *(int32_t *)((char *)cmd + g_t.speed.payload_off) = j->speed; /* our own fresh command object, not game state */
    long long t0 = mono_us();
    unsigned char r = ((post_fn)(uintptr_t)post)((void *)(uintptr_t)q, cmd, 0); /* Post owns cmd from here */
    j->post_us = mono_us() - t0;
    j->posted = 1; j->post_ret = r != 0;
    if (!r) { snprintf(j->reason, sizeof j->reason, "Post returned false although every check passed"); j->unexplained = 1; }
    finish(j);
}

/* Queue a job on the main thread and wait for it (at most 1.5 s; the job's own deadline is 1 s). */
static job_t *run_on_main_as(int probe_only, int32_t speed, int pause_target, long id) {
    job_t *j = (job_t *)calloc(1, sizeof *j);
    if (!j) return NULL;
    j->refs = 2; j->probe_only = probe_only; j->speed = speed; j->id = id; j->pause_target = pause_target;
    j->paused_before = j->paused_after = -1;
    j->done = dispatch_semaphore_create(0);
    j->queued_us = mono_us(); j->deadline_us = j->queued_us + 1000000;
    dispatch_async_f(dispatch_get_main_queue(), j, run_job);
    if (dispatch_semaphore_wait(j->done, dispatch_time(DISPATCH_TIME_NOW, 1500 * NSEC_PER_MSEC))) {
        snprintf(j->reason, sizeof j->reason, "the main thread did not run the job within 1.5 s");
        /* the job still holds its reference; when it runs it sees its deadline passed and does nothing */
        return j;
    }
    return j;
}
static job_t *run_on_main(int probe_only, int32_t speed, long id) { return run_on_main_as(probe_only, speed, -1, id); }

static int be_hello(char *out, size_t n) {
    size_t at = (size_t)snprintf(out, n, "\"module\":\"%s\",\"uuid\":\"%s\",\"capabilities\":{", MODULE_VERSION, g_im.uuid);
    for (int i = 0; i < CAP_COUNT && at < n; i++)
        at += (size_t)snprintf(out + at, n - at, "%s\"%s\":%s", i ? "," : "", g_t.cap[i].name, g_t.cap[i].ok ? "true" : "false");
    if (at < n)
        snprintf(out + at, n - at, "},\"speed\":{\"type_id\":%u,\"payload_off\":%u,\"range_max\":%u,\"field_id\":%u,\"speed_field\":%u},"
                 "\"game_loaded\":%s,\"armies_read\":%s,\"raids_read\":%s,\"bundle\":true", g_t.speed.type_id, g_t.speed.payload_off, g_t.speed.range_max, g_t.speed.field_id,
                 g_t.speed.speed_field, g_gs_glob && g_idler_glob ? "true" : "false", g_t.st2.army.ok ? "true" : "false",
                 g_t.st2.raids.ok ? "true" : "false");
    /* the clock controls (core/clock.h): the pause the module can set, the byte every job waits out */
    at = strlen(out);
    if (at < n)
        at += (size_t)snprintf(out + at, n - at, ",\"clock\":{\"pause\":%s,\"pause_slot\":%llu,\"pause_byte\":%llu,\"pause_source\":\"%s\","
                               "\"update_guard\":%s,\"update_byte\":%llu}",
                               g_t.clock[0].ok ? "true" : "false", (unsigned long long)g_t.clock[0].value, (unsigned long long)paused_off(),
                               g_t.clock[0].ok ? "scan" : g_t.fields ? "table" : "none", g_t.clock[1].ok ? "true" : "false",
                               (unsigned long long)g_t.clock[1].value);
    /* ---- seat T */
    /* seat T, 10 Dec: which typed read-backs this build proved (optional for the runtime: absent = none) */
    at = strlen(out);
    if (at < n) at += (size_t)snprintf(out + at, n - at, ",\"typed_reads\":{\"crews\":%s", g_t.st2.typed.crews.ok ? "true" : "false");
    for (int i = 0; i < g_t.st2.typed.n && at < n; i++)
        at += (size_t)snprintf(out + at, n - at, ",\"%s\":%s", g_t.st2.typed.rb[i].op, g_t.st2.typed.rb[i].ok ? "true" : "false");
    if (at < n) at += (size_t)snprintf(out + at, n - at, "}");
    /* ---- seat T3 */
    /* seat T3, 10 Dec: which typed_land read-backs this build proved (optional for the runtime: absent = none) */
    at = strlen(out);
    if (at < n) /* advances at: the seat after reads it */
        at += (size_t)snprintf(out + at, n - at, ",\"land_reads\":{\"typed_land.scorched\":%s,\"typed_land.tactic\":%s,\"typed_land.leader_tactic\":%s,\"typed_land.tactics\":%s,\"typed_land.abilities\":%s}",
                 g_t.st2.land.scorched_ok ? "true" : "false", g_t.st2.land.tactic_ok ? "true" : "false",
                 g_t.st2.land.leader_ok ? "true" : "false", g_t.st2.land.db_ok ? "true" : "false", g_t.st2.land.ab_ok ? "true" : "false");
    /* ---- seat T2 */
    /* seat T2, 10 Dec: which typed_navair read-backs this build proved (optional: absent = none) */
    at = strlen(out); /* F92: the seat T3 block above does not advance at; without this land_reads was overwritten */
    if (at < n) at += (size_t)snprintf(out + at, n - at, ",\"navair_reads\":{");
    for (int i = 0; i < g_t.st2.navair.n && at < n; i++)
        at += (size_t)snprintf(out + at, n - at, "%s\"%s\":%s", i ? "," : "", g_t.st2.navair.rb[i].op, g_t.st2.navair.rb[i].ok ? "true" : "false");
    if (at < n) snprintf(out + at, n - at, "}");
    /* ---- end of the seat hello keys */
    /* live round -zp (10 Dec): the runtime matches divisions by the reference handle and refuses without it; every
       path of native/src/launch/macos/hello_fields.txt is emitted here or in ipc.c (tools/hello_fields.py). Absent when stage 2's
       common facts did not resolve: the runtime then refuses (binding_unresolved), never guesses. */
    at = strlen(out);
    if (at < n && g_t.st2.common.ok)
        snprintf(out + at, n - at, ",\"stage2\":{\"common\":{\"handle_off\":%u}}", g_t.st2.common.cref_handle_off);
    /* the session's type as last read on the main thread (unknown before the first read; optional for the runtime) */
    at = strlen(out);
    if (at < n)
        snprintf(out + at, n - at, ",\"session\":{\"type\":\"%s\",\"server\":\"%s\"}", session_kind(g_session_server), g_session_server);
    return 1;
}

/* Post sequence (the read-back judges an order only after the game executed it): every gameplay command the module
 * posts gets the next number, on the main thread, with the game date it went out at. The game runs a posted command at
 * its next command pump, which an hour's update always passes: every post made at a date before the current one has been
 * executed. g_exec_floor = the last number posted before the date of the newest post; executed up to = all of them once
 * the date moved past that newest post's date. Paused, the date stands still: the caller's own wall rule judges then. */
static long long g_post_seq, g_exec_floor;
static int32_t g_post_date = INT32_MIN;
static int32_t post_date_now(void) {
    reads_t r;
    return do_reads(&r) && r.has_date ? r.date : INT32_MIN;
}
/* main thread, right after a Post took a command */
static void seq_note_post(long long *seq, int32_t *date) {
    int32_t d = post_date_now();
    if (d != g_post_date) { __atomic_store_n(&g_exec_floor, __atomic_load_n(&g_post_seq, __ATOMIC_ACQUIRE), __ATOMIC_RELEASE); __atomic_store_n(&g_post_date, d, __ATOMIC_RELEASE); }
    *seq = __atomic_add_fetch(&g_post_seq, 1, __ATOMIC_ACQ_REL); *date = d;
}
/* any thread: the highest number the game has executed for sure, given the current date `now` */
static long long seq_executed(int32_t now) {
    long long posted = __atomic_load_n(&g_post_seq, __ATOMIC_ACQUIRE);
    int32_t d = __atomic_load_n(&g_post_date, __ATOMIC_ACQUIRE);
    if (now != INT32_MIN && d != INT32_MIN && now > d) return posted;
    return __atomic_load_n(&g_exec_floor, __ATOMIC_ACQUIRE);
}

static int be_read(char *out, size_t n) {
    reads_t r; long long t0 = mono_us();
    do_reads(&r);
    char b[400]; reads_json(&r, b, sizeof b);
    snprintf(out, n, "%s,\"post_seq\":%lld,\"exec_seq\":%lld,\"read_us\":%lld", b, __atomic_load_n(&g_post_seq, __ATOMIC_ACQUIRE),
             seq_executed(r.ok && r.has_date ? r.date : INT32_MIN), mono_us() - t0);
    return r.ok;
}

static int be_probe(char *out, size_t n) {
    job_t *j = run_on_main(1, 0, 0);
    if (!j) return 0;
    int ok = j->ran && !j->unexplained && !strncmp(j->reason, "probe:", 6);
    snprintf(out, n, "\"ran\":%s,\"main_thread\":%s,\"forbid\":%d,\"requeues\":%d,\"wait_ms\":%.2f,\"queue_type\":\"%s\","
             "\"server_type\":\"%s\",\"sender\":%d,\"speed\":%d,\"would_post\":%s,\"reason\":\"%s\"",
             j->ran ? "true" : "false", j->main_thread ? "true" : "false", j->forbid, j->requeues, j->ran_us / 1000.0,
             j->queue_type, j->server_type, j->sender, j->speed_before, ok ? "true" : "false", j->reason);
    logj("\"event\":\"probe\",%s", out);
    job_release(j);
    return ok;
}

static int be_post_speed(int64_t value, long id, char *out, size_t n, int *unexplained) {
    if (!g_policy.build_verified) { /* bridge c9: never reached through the channel's gate; kept so no caller can skip it */
        snprintf(out, n, "\"result\":\"refused_by_policy\",\"stage\":\"none\",\"reason\":\"unsupported_build\"");
        return 0;
    }
    long long t0 = mono_us();
    job_t *j = run_on_main(0, (int32_t)value, id);
    if (!j) return 0;
    int ok = 0; long long rb_us = -1; int32_t after = -1;
    reads_t r0; do_reads(&r0);
    if (j->posted && j->post_ret) { /* read back: the game executes the command at its next command step */
        long long start = mono_us();
        while (mono_us() - start < 3000000) {
            reads_t r;
            if (do_reads(&r) && r.speed == (int32_t)value) { rb_us = mono_us() - t0; after = r.speed; break; }
            usleep(1000);
        }
        ok = rb_us >= 0;
        if (!ok) {
            reads_t r; do_reads(&r); after = r.speed;
            snprintf(j->reason, sizeof j->reason, "posted; the game had not executed it after 3 s%s",
                     r.ok && r.has_date && r.paused ? " (game paused)" : "");
            if (!(r.ok && r.has_date && r.paused)) j->unexplained = 1;
        }
    }
    *unexplained = j->unexplained;
    const char *result = !j->ran ? "not_run" : j->posted ? (j->post_ret ? (ok ? "executed" : "posted_not_executed") : "dropped_by_post")
                                                         : "refused";
    /* bridge c9: the stage reached (core/ipc.h): Post took it = queued; the module read the new speed back = executed */
    const char *stage = IPC_STAGE_NAMES[!j->ran || !j->posted ? IPC_STAGE_NONE : !j->post_ret ? IPC_STAGE_ACCEPTED :
                                        ok ? IPC_STAGE_EXECUTED : IPC_STAGE_QUEUED];
    snprintf(out, n, "\"cmd\":\"set_game_speed\",\"type_id\":%u,\"fields\":{\"speed\":%lld},\"result\":\"%s\",\"stage\":\"%s\",\"reason\":\"%s\","
             "\"speed_before\":%d,\"speed_after\":%d,\"main_wait_ms\":%.2f,\"requeues\":%d,\"forbid\":%d,\"post_us\":%lld,"
             "\"readback_ms\":%.2f,\"total_ms\":%.2f,\"paused\":%s",
             g_t.speed.type_id, (long long)value, result, stage, j->reason, j->speed_before, after, j->ran_us / 1000.0, j->requeues,
             j->forbid, j->post_us, rb_us >= 0 ? rb_us / 1000.0 : -1.0, (mono_us() - t0) / 1000.0,
             r0.ok && r0.has_date ? (r0.paused ? "true" : "false") : "null");
    logj("\"event\":\"post\",\"id\":%ld,%s", id, out);
    job_release(j);
    return ok;
}

/* The pause through the game's own toggle (core/clock.h), the clock family's other control. Pausing
 * and running need no command in single player: the toggle flips the idler's byte and refreshes the top bar, and the
 * module reads it back in the same job. A toggle the game's own gate keeps (a blocking window) answers why. */
static int be_post_pause(int64_t paused, long id, char *out, size_t n, int *unexplained) {
    if (!g_policy.build_verified) {
        snprintf(out, n, "\"result\":\"refused_by_policy\",\"stage\":\"none\",\"reason\":\"unsupported_build\"");
        return 0;
    }
    long long t0 = mono_us();
    job_t *j = run_on_main_as(0, 0, (int)paused, id);
    if (!j) return 0;
    int already = j->ran && !j->pause_called && j->paused_before == (int)paused;
    int ok = already || (j->pause_called && j->paused_after == (int)paused);
    *unexplained = j->unexplained;
    const char *result = !j->ran ? "not_run" : already ? "already" : !j->pause_called ? "refused" : ok ? "executed" : "refused_by_game";
    const char *stage = IPC_STAGE_NAMES[ok ? IPC_STAGE_EXECUTED : IPC_STAGE_NONE];
    snprintf(out, n, "\"cmd\":\"set_game_speed\",\"fields\":{\"pause\":%lld},\"result\":\"%s\",\"stage\":\"%s\",\"reason\":\"%s\","
             "\"paused_before\":%d,\"paused_after\":%d,\"main_wait_ms\":%.2f,\"requeues\":%d,\"mid_update_requeues\":%d,"
             "\"forbid\":%d,\"call_us\":%lld,\"total_ms\":%.2f,\"toggle_slot\":%llu,\"pause_byte\":%llu",
             (long long)paused, result, stage, j->reason, j->paused_before, j->pause_called ? j->paused_after : j->paused_before,
             j->ran_us / 1000.0, j->requeues, j->mid_requeues, j->forbid, j->post_us, (mono_us() - t0) / 1000.0,
             (unsigned long long)g_t.clock[0].value, (unsigned long long)paused_off());
    logj("\"event\":\"pause\",\"id\":%ld,%s", id, out);
    job_release(j);
    return ok;
}

/* ======================= STAGE 2: the families, posted the way the UI posts them =======================
 * One request = one family op over up to 32 own objects, run as ONE main-thread job (one command per object, as the
 * UI's helpers do: N wings or N lines = N posts in the same frame, microseconds each). For each object, before
 * anything is created: the object pointer must round-trip through the game's own typed resolver (resolve(handle(obj))
 * == obj: a live object of the command's class) and the game's own owner getter must return the player's tag (the
 * field the game's per-frame command gate compares). The command is made by the game's factory (and, for container
 * payloads, the UI's own constructor), checked, then the game's own "can do" check decides (refused: the module
 * deletes it with the command's own destructor, as the UI does), then Post(session, cmd, 0) exactly as the UI. */
typedef unsigned char (*valid_fn2)(void *, int);
typedef void (*delete_fn2)(void *);
typedef void *(*resolve_fn2)(const void *);
typedef int32_t (*owner_fn2)(void *);
typedef void (*ctor_wing_i32_u8)(void *, void *, int32_t, int);
typedef void (*ctor_wing_i32_ptr)(void *, void *, int32_t, void *);
typedef void (*ctor_obj)(void *, void *);
typedef void (*ctor_tagp_obj)(void *, const int32_t *, void *);
typedef void (*ctor_obj_obj2)(void *, void *, void *);
typedef struct { void **data; int32_t capacity, size; } pdx_array;
typedef void (*ctor_array)(void *, const pdx_array *);
typedef void (*ctor_addline)(void *, const int32_t *, void *, void *, int);
/* engineer 73: battle plans */
typedef struct { int32_t *data; int32_t capacity, size; } pdx_iarray; /* CPdxArray<int> {data, capacity, size} */
typedef void (*ctor_order_path)(void *, void *, const pdx_iarray *, int);
typedef void (*ctor_new_front)(void *, void *, const pdx_iarray *, void *, const pdx_array *, int, int, int, void *);
typedef void *(*order_lookup_fn)(void *, int32_t);
/* engineer 75: army structure */
typedef void (*ctor_divs_theatre)(void *, const pdx_array *, void *, void *);
typedef void (*ctor_leader)(void *, void *, void *, int);
typedef void (*ctor_group_name)(void *, void *, const void *);
typedef void (*ctor_event_option)(void *, int32_t, void *, const int32_t *, const void *, int32_t); /* engineer 76 */
typedef void (*ctor_area_state)(void *, void *, int32_t, int32_t, int32_t); /* engineer 79: (cmd, group, order id, state, settings) */
typedef void (*ctor_research)(void *, const int32_t *, void *, int32_t, int, int, int); /* engineer 79: (cmd, &tag, template, slot, b34, b35, b36) */
typedef void (*ctor_idea)(void *, const int32_t *, void *);           /* engineer 79: AddIdea (cmd, &tag, idea) */
typedef void (*ctor_idea2)(void *, const int32_t *, void *, void *);  /* engineer 79: ReplaceIdea (cmd, &tag, old, new) */
typedef void (*ctor_construction)(void *, int, const int32_t *, const void *, int32_t); /* engineer 82: (cmd, mode, &tag, &reference, count) */
/* engineer 105: (cmd, unit, province, normal, kind, byte, then four bytes the callee reads from its stack slots) */
typedef void (*ctor_unit_province)(void *, void *, int32_t, int, int32_t, int, int, int, int, int);
typedef unsigned char (*option_test_fn)(void *, const void *, unsigned char);
typedef void (*ctor_groups_obj)(void *, const pdx_array *, void *);
typedef void (*ctor_groups_obj_i32)(void *, const pdx_array *, void *, int32_t);
/* engineer 74: a CPdxArray allocator's allocate slot: alloc(allocator, bytes, align) */
typedef void *(*alloc_fn)(void *, uint64_t, uint64_t);
#define J2_PROVS 1024
#define J2_DIVS 512

#define J2_MAX 32
/* engineer 136: the values a request carries. A key travels as its character codes, and the game's keys run longer than
 * 32 (72 of the 156 faction goals of 1.20.1, character keys up to 44): 64 values, a key of up to 63 characters. */
#define J2_VALS 64
/* engineer 106: the order kind COrderSetParadropSourceCommand creates (1.20.0.0 exec 0x10094bba0: CreateOrder(group, 4)) */
#define PARADROP_ORDER_KIND 4
/* F93: the order kind COrderSetInvasionSourceCommand creates (1.20.1.0 exec 0x100948f10: CreateOrder(group, 3)) */
#define INVASION_ORDER_KIND 3
enum { R_NONE = 0, R_POSTED, R_INVALID, R_NOT_OWN, R_BAD_OBJ, R_BAD_OBJ2, R_DROPPED, R_UNEXPECTED, R_SKIPPED, R_CAN_DO };
static const char *const R_NAMES[] = {"none", "posted", "refused_by_game_check", "not_own", "not_a_live_object",
                                      "second_object_invalid", "dropped_by_post", "unexpected_object", "skipped",
                                      "can_do" /* engineer 122: a check-only diplomacy request the game's own check accepts */};

typedef struct {
    int refs;
    const cmd_type *ct;
    int n; uint64_t obj[J2_MAX]; int64_t val[J2_VALS]; uint64_t obj2; int64_t flag; long id;
    long long queued_us, deadline_us;
    int ran, main_thread, forbid, requeues, unexplained, posted, refused, checked; /* checked: engineer 122, check-only answers */
    int32_t player_tag, region_id;
    long long seq; int32_t seq_date; /* the post sequence number of this job's last Post and the game date it went out at */
    int res[J2_MAX]; int32_t before[J2_MAX];
    /* orders (engineer 73): the province list, the order named by id (vals[0]), the divisions a new front gets, the
     * drawing group, and the before-state the read-back compares */
    int32_t provs[J2_PROVS]; int nprov;
    uint64_t order, drawer; int32_t order_id;
    char nf_line[200]; /* NewFront: what the game's line builder will draw the new line from (orders_nf_source) */
    uint64_t divs[J2_DIVS]; int ndiv;
    int32_t before_children; uint8_t before_exec;
    /* orders2 (engineer 74): the divisions named by the request (CUnit pointers, checked) and their handles, the
     * front's raw handle (new_root), the before-state of the read-back, a spearhead's blitz byte */
    uint64_t divh[J2_DIVS]; int ndivh;
    uint64_t hx, theatre; int32_t before_top, before_fallback; int blitz;
    /* review 1210 S1-1: the read-back judges only by a value that differed before the post: the top orders' ids (a
     * new root is one not among them; -1 = the list was unreadable), an edited root's range */
    int32_t before_top_ids[64]; int nbefore_top_ids; int64_t before_range[2];
    /* review 1210 S2-2: set_path: the order's province count and an FNV-1a hash of its provinces before the post */
    int32_t before_pn; uint32_t before_phash; int before_path_ok;
    /* units (engineer 75): each division's army before the post (the read-back compares), a new name (std::string
     * short form: at most 22 bytes), divisions not yet in an army are legal for a new army / a transfer */
    uint64_t grp_before[J2_DIVS]; char name[24]; int nname; int allow_free;
    /* units.leader: the group's commander field before the post; army group ops: each army's parent before (grp_before) */
    uint64_t lead_before; int lead_read, par_read;
    /* engineer 125: justify: the war goal type's key (the game's own key, e.g. take_state) */
    char wgkey[64];
    int rb_batch; /* answered inside a batch: the shorter shared read-back budget */
    /* events (engineer 76): the window's pending id, event, its handle, the country, the option chosen (shown place ->
     * the event's own option index) */
    int32_t ev_id, ev_country, ev_option, ev_closed; uint64_t ev_event, ev_handle;
    /* holds (engineer 79): the area order's settings mask the click carries, the group's area-order ids before a new
     * order is created (the read-back finds the one new id), the new order's id */
    int32_t hold_setting, hold_before[64], new_order_id; int hold_nbefore;
    /* construction (engineer 82): the building reference the click builds (location id, building id) and the kind of
     * location the request names (0 a state, 1 a province) */
    int32_t bld_loc, bld_id, bld_kind;
    uint64_t deploy; /* training (engineer 82): the player's deployment status the Train check reads */
    /* mio (engineer 84): the player's organisation manager, the token the command carries (a trait, a policy or the
     * empty token = detach), the before-state the read-back compares, the organisation's handle (line) */
    uint64_t mio_mgr, mio_h2; int32_t mio_tok, mio_before;
    /* faction (engineer 131): the player's faction as the goal command's "can do" reads it (0: none), for the read-back */
    uint64_t faction;
    /* engineer 134: a volunteer send: the list's places per action and the divisions the one posted action carries (the
     * next group waits until the receiver has taken this one: the game's check counts volunteers only once they left);
     * flag 3: the acceptance the view shows (total, the parts' values and their texts) */
    int vol_places, vol_sent;
    int acc_done, acc_n; int32_t acc_total, acc_val[16]; char acc_txt[16][64];
    /* bridge c9 slice 2: picks.focus: the start button's own answer and the reason the game gives (a JSON object for
     * the receipt), the button's own refusal (1 this focus in progress, 2 another, 3 completed), the player's country
     * and its focus progress */
    char fwhy[640]; int fblock; uint64_t fcountry, fprogress;
    long long ran_us, post_us;
    char reason[200], queue_type[64], server_type[64];
    dispatch_semaphore_t done;
} job2_t;

static void job2_release(job2_t *j) {
    if (__atomic_sub_fetch(&j->refs, 1, __ATOMIC_ACQ_REL) == 0) { dispatch_release(j->done); free(j); }
}
static void finish2(job2_t *j) { dispatch_semaphore_signal(j->done); job2_release(j); }

typedef void *(*dyncast_fn)(const void *, const void *, const void *, long);
static dyncast_fn g_dyncast;

/* engineer 144: write `text` into an EMPTY libc++ std::string of our own fresh command object (never game state). Up to
 * 22 bytes: the short form inline (first byte = size x 2, the bytes, a NUL). Longer: the long form {capacity | 1, size,
 * data}, the buffer taken from the same ::operator new the game links (libc++'s, so the command's own destructor frees
 * it with the matching ::operator delete); capacity = size + 1 rounded up to 16, as libc++ allocates. 0 = not written. */
typedef void *(*op_new_fn)(size_t);
static op_new_fn g_op_new;
static int put_string(char *dst, const char *text) {
    size_t n = strlen(text);
    if (n <= 22) {
        memset(dst, 0, 24);
        dst[0] = (char)(2 * n);
        memcpy(dst + 1, text, n);
        return 1;
    }
    if (n > 4096) return 0;
    if (!g_op_new) g_op_new = (op_new_fn)dlsym(RTLD_DEFAULT, "_Znwm");
    if (!g_op_new) return 0;
    size_t cap = (n + 1 + 15) & ~(size_t)15;
    char *buf = (char *)g_op_new(cap);
    if (!buf) return 0;
    memcpy(buf, text, n);
    buf[n] = 0;
    uint64_t words[3] = {(uint64_t)cap | 1, (uint64_t)n, (uint64_t)(uintptr_t)buf};
    memcpy(dst, words, sizeof words);
    return 1;
}

/* fault-free read of a handle at obj+off; then the game's typed resolver must give back obj. For a type whose
 * authorisation is the country tag (AUTH_TAG), the object is checked the way its "can do" check reads it: the generic
 * lookup gives it back and the C++ cast to the class the check casts to accepts it. */
/* bb4c: the authorisation slot takes the tag from the reference base,
 * with a fallback country chain for wings whose own tag is not positive. */
static int owner_path(uint64_t ref, const uint32_t path[3], int32_t *tag) {
    for (int i = 0; i < 3 && path[i]; i++) {
        if (!plausible(ref)) return 0;
        if (i == 2 || !path[i+1]) return sread(ref + path[i], tag, sizeof *tag);
        if (!sq(ref + path[i], &ref)) return 0;
    }
    return 0;
}

static int owned_by(const cmd_type *ct, uint64_t obj, int32_t player) {
    if (!ct || !ct->ok || !plausible(obj) || player <= 0) return 0;
    if (!ct->owner_path[0]) {
        uint64_t fn = ct->owner_fn + (uint64_t)g_slide;
        return ct->owner_fn && code_ptr(fn) && ((owner_fn2)(uintptr_t)fn)((void *)(uintptr_t)obj) == player;
    }
    int32_t tag;
    uint64_t ref = obj + ct->target_hint;
    if (!owner_path(ref, ct->owner_path, &tag)) return 0;
    if (tag <= 0 && ct->owner_alt[0] && !owner_path(ref, ct->owner_alt, &tag)) return 0;
    return tag == player;
}

static int roundtrip(const cmd_type *ct, uint64_t obj, uint64_t *handle) {
    const stage2_common *c = &g_t.st2.common;
    uint64_t h;
    if (ct->spec->auth_kind == AUTH_EVENT) { /* engineer 76: an open event window, by its exact class */
        uint64_t vt = 0;
        *handle = 0;
        return g_t.st2.events.ok && plausible(obj) && sq(obj, &vt) && vt == g_t.st2.events.vt_window + (uint64_t)g_slide;
    }
    if (ct->spec->auth_kind == AUTH_TAG_PTR) { /* engineer 75: a raw pointer of exactly the class the spec names */
        uint64_t vt = 0;
        *handle = 0;
        return ct->vt_obj && plausible(obj) && sq(obj, &vt) && vt == ct->vt_obj + (uint64_t)g_slide;
    }
    if (ct->spec->auth_kind == AUTH_TAG) {
        uint64_t lk = ct->lookup_fn + (uint64_t)g_slide;
        if (!g_dyncast) g_dyncast = (dyncast_fn)dlsym(RTLD_DEFAULT, "__dynamic_cast");
        if (!g_dyncast || !ct->ti_dst || !plausible(obj) || !sq(obj + c->cref_handle_off, &h) || h == 0 || !code_ptr(lk)) return 0;
        if ((uint64_t)(uintptr_t)((resolve_fn2)(uintptr_t)lk)(&h) != obj) return 0;
        *handle = h;
        return (uint64_t)(uintptr_t)g_dyncast((void *)(uintptr_t)obj, (void *)(uintptr_t)(ct->ti_src + (uint64_t)g_slide),
                                              (void *)(uintptr_t)(ct->ti_dst + (uint64_t)g_slide), -1) == obj;
    }
    if (ct->spec->auth_kind == AUTH_ACTION) {
        /* engineer 105: a division, as the division commands check one: its handle (at its reference base) resolves through
         * the generic lookup to that base, and the C++ cast to CUnit gives the division back */
        uint64_t lk = ct->lookup_fn + (uint64_t)g_slide;
        void *ref = NULL;
        if (!g_dyncast) g_dyncast = (dyncast_fn)dlsym(RTLD_DEFAULT, "__dynamic_cast");
        *handle = 0;
        if (!g_dyncast || !c->ti_unit || ct->target_hint != c->unit_hint || !plausible(obj) ||
            !sq(obj + c->unit_hint + c->cref_handle_off, &h) || !h || !code_ptr(lk) ||
            (ref = ((resolve_fn2)(uintptr_t)lk)(&h)) == NULL || (uint64_t)(uintptr_t)ref != obj + c->unit_hint)
            return 0;
        *handle = h;
        return (uint64_t)(uintptr_t)g_dyncast(ref, (void *)(uintptr_t)(c->ti_reference + (uint64_t)g_slide),
                                              (void *)(uintptr_t)(c->ti_unit + (uint64_t)g_slide), c->unit_hint) == obj;
    }
    if (!plausible(obj) || !sq(obj + ct->target_hint + c->cref_handle_off, &h) || h == 0) return 0;
    if (ct->owner_path[0]) {
        uint64_t lk = ct->lookup_fn + (uint64_t)g_slide;
        if (!g_dyncast) g_dyncast = (dyncast_fn)dlsym(RTLD_DEFAULT, "__dynamic_cast");
        if (!g_dyncast || !ct->ti_src || !ct->ti_dst || !code_ptr(lk)) return 0;
        void *ref = ((resolve_fn2)(uintptr_t)lk)(&h);
        if ((uint64_t)(uintptr_t)ref != obj + ct->target_hint) return 0;
        *handle = h;
        return (uint64_t)(uintptr_t)g_dyncast(ref, (void *)(uintptr_t)(ct->ti_src + (uint64_t)g_slide),
                                              (void *)(uintptr_t)(ct->ti_dst + (uint64_t)g_slide), ct->target_hint) == obj;
    }
    uint64_t rf = ct->resolve_fn + (uint64_t)g_slide;
    if (!code_ptr(rf)) return 0;
    void *back = ((resolve_fn2)(uintptr_t)rf)(&h);
    *handle = h;
    return (uint64_t)(uintptr_t)back == obj;
}

/* engineer 73: the order a battle-plan command names, found with the game's OWN lookup (the function every order
 * command's "can do" check calls: a pure read over the group's three lists), on the main thread after the group passed
 * its resolver and owner checks. Returns NULL when ready, else the reason (nothing is posted). */
typedef void *(*div_get_fn)(void *);
/* NewFront's line source (core/orders.c orders_line_source): the parent's own group's lookup, the game's function */
static uint64_t g_nf_group;
static int nf_in_group(void *ctx, int32_t id) {
    uint64_t lk = (uint64_t)(uintptr_t)ctx;
    return code_ptr(lk) && ((order_lookup_fn)(uintptr_t)lk)((void *)(uintptr_t)g_nf_group, id) != NULL;
}
static int nf_rd(uint64_t a, void *b, size_t n) { return sread(a, b, n); }
static const char *orders_prep(job2_t *j) {
    const orders_facts *of = &g_t.st2.orders;
    const char *op = j->ct->spec->op;
    uint64_t grp = j->obj[0], vt = of->vt_order + (uint64_t)g_slide, v = 0, own = 0;
    static char why[400];
    if (!strcmp(op, "orders.execute") && j->order_id == 0) return NULL; /* 0 = the whole plan (the plan bar's button) */
    int new_front = !strcmp(op, "orders.new_front") || !strcmp(op, "orders2.spearhead");
    /* orders2 ops without an order: nothing to find here (new_root, unassign, fallback; a paradrop source with order 0
     * creates its order) */
    if (!strcmp(op, "orders2.new_root") || !strcmp(op, "orders2.unassign") || !strcmp(op, "orders2.fallback")) return NULL;
    if ((!strcmp(op, "orders2.paradrop_source") || !strcmp(op, "orders2.invasion_source")) && j->order_id == 0) return NULL;
    uint64_t lk = of->lookup_fn + (uint64_t)g_slide;
    if (!code_ptr(lk)) return "the order lookup is not game code";
    uint64_t o = (uint64_t)(uintptr_t)((order_lookup_fn)(uintptr_t)lk)((void *)(uintptr_t)grp, j->order_id);
    if (!o || !sq(o, &v) || v != vt) { snprintf(why, sizeof why, "order %d is not in this group's plan", j->order_id); return why; }
    if (!sq(o + of->owner_off, &own) || own != grp) {
        snprintf(why, sizeof why, "order %d belongs to another orders group (name that group)", j->order_id); return why;
    }
    j->order = o;
    if (!strcmp(op, "orders.execute") && !sread(o + of->exec_off, &j->before_exec, 1)) return "executing byte unreadable";
    if (new_front) {
        int n = orders_free_divisions(of, sread, o, j->divs, J2_DIVS);
        if (n < 0) return "the parent's divisions are unreadable";
        /* engineer 89 (S4 O3, 27 Nov): the list holds each division's membership base, not the division; the front
         * tool hands NewFront the divisions, so each entry goes through its own getter (the UI's call) and the result
         * must be the entry less the base offset */
        if (!of->div_get_slot || !of->div_sub_off) return "the front tool's division getter was not found on this build";
        int k = 0;
        for (int i = 0; i < n; i++) {
            uint64_t e = j->divs[i], evt = 0, fn = 0, d = 0; uint8_t alive = 0;
            if (!plausible(e) || !sq(e, &evt) || !sq(evt + of->div_get_slot, &fn) || !code_ptr(fn))
                { snprintf(why, sizeof why, "division entry %d (0x%llx) has no getter", i, (unsigned long long)e); return why; }
            d = (uint64_t)(uintptr_t)((div_get_fn)(uintptr_t)fn)((void *)(uintptr_t)e);
            if (d != e - of->div_sub_off || !sread(d + of->div_alive_off, &alive, 1))
                { snprintf(why, sizeof why, "division entry %d is not division + 0x%x", i, of->div_sub_off); return why; }
            /* s89a (27 Nov): the byte the front tool tests read 0 for all 24 divisions of a plan root while the mouse's
             * offensive took all 24: it is the tool's selection subset, not life. With no selection the UI hands the
             * parent's free divisions; so does the module */
            (void)alive; j->divs[k++] = d;
        }
        j->ndiv = k;
        if (!sread(o + of->child_cnt[0], &j->before_children, 4)) return "the parent's children are unreadable";
        g_nf_group = grp; /* the main thread only: one job at a time */
        int src = orders_line_source(of, nf_rd, o, nf_in_group, (void *)(uintptr_t)(of->lookup_fn + (uint64_t)g_slide), j->nf_line,
                                     sizeof j->nf_line, why, sizeof why);
        if (src < 0) return "the parent order's line source is unreadable";
        if (src == 0) return why;
        j->drawer = grp;
        if (j->obj2) { /* the drawing group (the UI's selected army or army group): a live own COrdersGroup */
            const cmd_type *dt = stage2_find(&g_t.st2, "orders.delete");
            uint64_t h = 0;
            if (!dt || !dt->ok || !roundtrip(dt, j->obj2, &h) ||
                !owned_by(dt, j->obj2, j->player_tag))
                return "obj2 (the drawing group) is not a live own army or army group";
            j->drawer = j->obj2;
        }
    }
    return NULL;
}

/* engineer 74: every division a request names, checked the way COrderAssignCommand's own check reads it: the handle at
 * the unit's reference base resolves (the game's generic lookup) to it and the C++ cast to CUnit accepts it; its army
 * (the unit's group field) must be a live own COrdersGroup. Fills j->divh with the handles. NULL when all pass. */
static const char *orders2_divisions(job2_t *j) {
    const stage2_common *c = &g_t.st2.common;
    const cmd_type *dt = stage2_find(&g_t.st2, "orders.delete");
    static char why[160];
    if (!g_dyncast) g_dyncast = (dyncast_fn)dlsym(RTLD_DEFAULT, "__dynamic_cast");
    uint64_t lk = dt ? dt->lookup_fn + (uint64_t)g_slide : 0;
    if (!dt || !dt->ok || !g_dyncast || !code_ptr(lk) || !c->ti_unit) return "division facts unresolved";
    for (int i = 0; i < j->ndiv; i++) {
        uint64_t d = j->divs[i], h = 0, grp = 0, hg = 0;
        void *ref = NULL;
        if (!plausible(d) || !sq(d + c->unit_hint + c->cref_handle_off, &h) || !h ||
            (ref = ((resolve_fn2)(uintptr_t)lk)(&h)) == NULL || (uint64_t)(uintptr_t)ref != d + c->unit_hint ||
            (uint64_t)(uintptr_t)g_dyncast(ref, (void *)(uintptr_t)(c->ti_reference + (uint64_t)g_slide),
                                           (void *)(uintptr_t)(c->ti_unit + (uint64_t)g_slide), c->unit_hint) != d) {
            snprintf(why, sizeof why, "division %d (0x%llx) is not a live division", i, (unsigned long long)d); return why;
        }
        if (!sq(d + c->unit_group_off, &grp)) { snprintf(why, sizeof why, "division %d is unreadable", i); return why; }
        j->grp_before[i] = grp;
        /* units: a division in no army yet (its group 0) is legal: the game's own filter keeps only the country's */
        if (!(grp == 0 && j->allow_free) && (!roundtrip(dt, grp, &hg) ||
            !owned_by(dt, grp, j->player_tag))) {
            snprintf(why, sizeof why, "division %d is not in an own army", i); return why;
        }
        for (int k = 0; k < i; k++) if (j->divh[k] == h) { snprintf(why, sizeof why, "division %d listed twice", i); return why; }
        j->divh[i] = h;
    }
    j->ndivh = j->ndiv;
    return NULL;
}

/* engineer 74: new_root's front: an exact CFront of the group's own theatre with the named section (provinces > 0); the
 * front's own handle (at its reference base) must resolve to it. */
static const char *orders2_front(job2_t *j) {
    const fronts_facts *ff = &g_t.st2.fronts;
    const stage2_common *c = &g_t.st2.common;
    const cmd_type *dt = stage2_find(&g_t.st2, "orders.delete");
    uint64_t v = 0, h = 0, lk = dt ? dt->lookup_fn + (uint64_t)g_slide : 0;
    if (!ff->ok || !dt || !code_ptr(lk)) return "front facts unresolved";
    if (!plausible(j->obj2) || !sq(j->obj2, &v) || v != ff->vt_front + (uint64_t)g_slide) return "obj2 is not a live CFront";
    j->theatre = fronts_theatre_of(ff, sread, ff->vt_group + (uint64_t)g_slide, ff->vt_theatre + (uint64_t)g_slide, j->obj[0]);
    if (!j->theatre) return "the group has no theatre (no front to bind a root to)";
    if (!fronts_has_section(ff, sread, ff->vt_front + (uint64_t)g_slide, ff->vt_section + (uint64_t)g_slide, j->theatre, j->obj2,
                            (int32_t)j->val[0]))
        return "the front is not in the group's theatre or has no such section";
    if (!sq(j->obj2 + c->cref_handle_off, &h) || !h || (uint64_t)(uintptr_t)((resolve_fn2)(uintptr_t)lk)(&h) != j->obj2)
        return "the front's handle does not resolve to it";
    j->hx = h;
    return NULL;
}

/* engineer 75: the theatre a new army or army group is made in, the way the UI finds it. new_army: the first named
 * division's theatre (the getter the new-army card calls on the first selected division), which must be an exact
 * CTheatre; army_group_new: the armies (live own orders groups, checked like every order command's group) must share one
 * theatre (their plain parents up to the CTheatre), and their handles become the command's list. The theatre replaces
 * obj[0], so the type's own resolver and owner checks then run on it. NULL when ready. */
static const char *units_theatre(job2_t *j) {
    const fronts_facts *ff = &g_t.st2.fronts;
    const stage2_common *c = &g_t.st2.common;
    const cmd_type *dt = stage2_find(&g_t.st2, "orders.delete");
    uint64_t vth = ff->vt_theatre + (uint64_t)g_slide, v = 0, th = 0;
    static char why[160];
    if (!ff->ok || !dt || !dt->ok) return "front/order facts unresolved";
    if (!strcmp(j->ct->spec->op, "units.new_army")) {
        j->allow_free = 1;
        const char *w = orders2_divisions(j); /* every division a live CUnit (in an own army or in none) */
        if (w) return w;
        if (!sq(j->divs[0] + c->unit_theatre_off, &th) || !plausible(th) || !sq(th, &v) || v != vth)
            return "the first division has no theatre (an exact CTheatre)";
    } else {
        uint64_t h = 0;
        for (int i = 0; i < j->ndiv; i++) {
            if (!roundtrip(dt, j->divs[i], &h) || !owned_by(dt, j->divs[i], j->player_tag)) {
                snprintf(why, sizeof why, "army %d (0x%llx) is not a live own army", i, (unsigned long long)j->divs[i]); return why;
            }
            uint64_t t2 = fronts_theatre_of(ff, sread, ff->vt_group + (uint64_t)g_slide, vth, j->divs[i]);
            if (!t2) { snprintf(why, sizeof why, "army %d has no theatre", i); return why; }
            if (i && t2 != th) return "the armies stand in different theatres (one army group per theatre)";
            th = t2; j->divh[i] = h;
        }
        j->ndivh = j->ndiv;
    }
    j->theatre = th; j->obj[0] = th; j->n = 1;
    return NULL;
}

/* engineer 75: the order the UI's transfer (a right click on an army's card with divisions selected, 1.20 0x100d28480)
 * names: walk the army and its parent groups for the first with top orders; take its first top order; unless that
 * order's kind is 3, descend through first children while there are any; its id. 0 when no group has a plan. */
static int32_t units_transfer_order(uint64_t grp) {
    const orders_facts *of = &g_t.st2.orders;
    uint32_t par = g_t.st2.common.group_parent_ptr_off;
    for (int depth = 0; grp && depth < 8; depth++) {
        int32_t cnt = 0; uint64_t data = 0, o = 0;
        if (!sread(grp + of->list_cnt[0], &cnt, 4)) return -1;
        if (cnt > 0) {
            int32_t kind = 0, cc = 0, id = 0;
            if (!sq(grp + of->list_off[0], &data) || !sq(data, &o) || !plausible(o) || !sread(o + of->kind_off, &kind, 4)) return -1;
            for (int k = 0; kind != 3 && k < 64; k++) {
                uint64_t cd = 0;
                if (!sread(o + of->child_cnt[0], &cc, 4)) return -1;
                if (cc <= 0) break;
                if (!sq(o + of->child_off[0], &cd) || !sq(cd, &o) || !plausible(o)) return -1;
            }
            return sread(o + of->id_off, &id, 4) ? id : -1;
        }
        if (!sq(grp + par, &grp)) return -1;
    }
    return 0;
}

/* engineer 75: what the UI's constructor built must be exactly what was asked (units). Sets *filtered when the game's
 * own selection filter (the new-army constructor keeps only divisions it may move) dropped some: a refusal, not a fault. */
static const char *units_payload(job2_t *j, char *cmd, uint64_t h, uint64_t h2, uint64_t nullref, int *filtered) {
    const cmd_type *ct = j->ct;
    const cmd_field *f = ct->spec->f;
    uint64_t a = (uint64_t)(uintptr_t)cmd, d = 0, x = 0, y = 0, z = 0;
    int32_t n = -1, iv = 0; uint8_t b = 9;
    const uint64_t *want = NULL; int nwant = 0;
    switch (ct->spec->ctor) {
    case CTOR_DIVS_THEATRE:
        if (!sq(a + f[1].off, &x) || x != h || !sq(a + 0x48, &y) || y != nullref || !sq(a + 0x50, &z) || z != nullref ||
            !sread(a + 0x24, &b, 1) || b != 0)
            return "new army: theatre / theater group / army group / flag not as asked";
        want = j->divh; nwant = j->ndivh; break;
    case CTOR_LEADER:
        if (!sq(a + f[0].off, &x) || x != (j->obj2 ? h2 : nullref) || !sq(a + f[1].off, &y) || y != h || !sread(a + f[2].off, &b, 1) || b != 0)
            return "leader: leader / group / flag not as asked";
        return NULL;
    case CTOR_GROUP_NAME: {
        uint8_t got[24];
        if (!sq(a + f[0].off, &x) || x != h || !sread(a + f[1].off, got, 24) || got[0] != (uint8_t)(2 * j->nname) ||
            memcmp(got + 1, j->name, (size_t)j->nname) || got[1 + j->nname] != 0)
            return "rename: group / name not as asked";
        return NULL;
    }
    case CTOR_GROUPS_OBJ:
        if (!sq(a + f[1].off, &x) || x != h) return "army group: theatre not as asked";
        want = j->divh; nwant = j->ndivh; break;
    case CTOR_GROUPS_OBJ_I32:
        if (!sq(a + f[1].off, &x) || x != h2 || !sread(a + f[2].off, &iv, 4) || iv != -1) return "into army group: target / index not as asked";
        /* fall through: the list = the armies */
    case CTOR_GROUPS:
        want = NULL; nwant = j->n; break;
    default: return "unknown units constructor";
    }
    if (!sq(a + f[0].off, &d) || !sread(a + f[0].count_off, &n, 4) || n < 0 || n > nwant) return "list not as asked";
    if (n < nwant) { *filtered = nwant - n; return NULL; }
    for (int e = 0; e < n; e++) {
        uint64_t got = 0, w = 0;
        if (want) w = want[e]; else { uint64_t hh = 0; if (!sq(j->obj[e] + ct->target_hint + g_t.st2.common.cref_handle_off, &hh)) return "list unreadable"; w = hh; }
        if (!sq(d + 8 * (uint64_t)e, &got) || got != w) return "list not in the asked order";
    }
    return NULL;
}

/* engineer 74: fill one CPdxArray field of the fresh command through the allocator the factory put there */
static int fill_array(char *cmd, const cmd_field *f, const void *src, int n, int esize) {
    uint64_t data = 1, al = 0, avt = 0, afn = 0; int32_t cap = -1, size = -1;
    uint32_t aoff = f->count_off + 4; /* {data, capacity, size, allocator} */
    if (f->count_off != f->off + 0xc || !sq((uint64_t)(uintptr_t)cmd + f->off, &data) || data != 0 ||
        !sread((uint64_t)(uintptr_t)cmd + f->off + 8, &cap, 4) || cap != 0 || !sread((uint64_t)(uintptr_t)cmd + f->count_off, &size, 4) ||
        size != 0 || !sq((uint64_t)(uintptr_t)cmd + aoff, &al) || !plausible(al) || !sq(al, &avt) || !plausible(avt) ||
        !sq(avt + g_t.st2.common.alloc_slot, &afn) || !code_ptr(afn))
        return 0;
    if (n == 0) return 1;
    void *mem = ((alloc_fn)(uintptr_t)afn)((void *)(uintptr_t)al, (uint64_t)n * (uint64_t)esize, 8);
    if (!mem) return 0;
    memcpy(mem, src, (size_t)n * (size_t)esize);
    *(void **)(cmd + f->off) = mem;
    *(int32_t *)(cmd + f->off + 8) = n;
    *(int32_t *)(cmd + f->count_off) = n;
    return 1;
}

/* engineer 125: fill an action's empty list ({data, capacity, size} + its allocator at +0x10) with n elements through
 * that allocator's own allocate slot, as fill_array does for a command's field */
static int fill_list(char *obj, uint32_t off, const void *src, int n, int esize) {
    cmd_field f;
    memset(&f, 0, sizeof f);
    f.off = off; f.count_off = off + 0xc;
    return fill_array(obj, &f, src, n, esize);
}

/* engineer 76: an event answer, everything taken from the open window as its own option click takes it. The window
 * must accept a click now (its gate byte), name the player's country, hold an event that resolves (generic lookup, the
 * auth slot's cast to CEvent) and has a pending record of the window's id in the game state (the record holds that
 * event). The option: vals[0] = its place among the shown options, vals[1] = how many the window shows; the module
 * walks the event's options with the game's own option test (the window's own per-frame test) and refuses (GUI path)
 * when its count differs from the shown count. Returns NULL when ready; *unavailable = 1 when the game's test says no,
 * 2 when the window is another country's. */
static const char *events_prep(job2_t *j, uint64_t gs, int *unavailable) {
    const events_facts *e = &g_t.st2.events;
    uint64_t w = j->obj[0], ev = 0, h = 0, lk = j->ct->lookup_fn + (uint64_t)g_slide, arr = 0;
    uint8_t open = 0, flag = 0; int32_t cnt = 0, nopt = 0;
    *unavailable = 0;
    if (!sread(w + e->win_open_off, &open, 1) || !open) return "the event window does not accept a click now";
    if (!sread(w + e->win_id_off, &j->ev_id, 4) || !sq(w + e->win_event_off, &ev) || !plausible(ev) ||
        !sread(w + e->win_country_off, &j->ev_country, 4) || !sread(w + e->win_flag_off, &flag, 1)) return "the window is unreadable";
    /* bridge c9 (the research notes, Q3): the window's country field is FROM (the firing country: another country for news
     * and for events others fire), the recipient is the country of the window's scope. s6v (24 Nov) refused news.184
     * here because the old rule compared FROM with the player. Now: recipient == player, FROM == the record's FROM */
    int32_t recipient = 0, record_from = 0;
    if (!sread(w + e->win_recipient_off, &recipient, 4)) return "the window's recipient is unreadable";
    if (!g_dyncast) g_dyncast = (dyncast_fn)dlsym(RTLD_DEFAULT, "__dynamic_cast");
    if (!g_dyncast || !code_ptr(lk) || !sq(ev + g_t.st2.common.cref_handle_off, &h) || !h || (uint64_t)(uintptr_t)((resolve_fn2)(uintptr_t)lk)(&h) != ev ||
        (uint64_t)(uintptr_t)g_dyncast((void *)(uintptr_t)ev, (void *)(uintptr_t)(e->ti_reference + (uint64_t)g_slide),
                                       (void *)(uintptr_t)(e->ti_event + (uint64_t)g_slide), -1) != ev)
        return "the window's event is not a live CEvent";
    if (!sread(gs + e->pend_cnt_off, &cnt, 4) || cnt < 0 || cnt > 4096 || !sq(gs + e->pend_arr_off, &arr) || (cnt && !plausible(arr)))
        return "the pending events are unreadable";
    int found = 0;
    for (int32_t i = 0; i < cnt && !found; i++) {
        int32_t id = 0; uint64_t pe = 0, rec = arr + (uint64_t)i * e->pend_size;
        if (sread(rec, &id, 4) && id == j->ev_id && sq(rec + e->pend_event_off, &pe) && pe == ev &&
            sread(rec + e->pend_from_off, &record_from, 4)) found = 1;
    }
    if (!found) return "no pending record of this event (already answered?)";
    if (policy_event_owner(recipient, j->ev_country, record_from, j->player_tag, j->reason, sizeof j->reason)) {
        /* live F14 (9 Dec): another country's window is answered by nobody here: R_NOT_OWN, which the MCP never
         * hands to the mouse (a count mismatch or a state-scoped event still may go there) */
        if (recipient > 0 && j->player_tag > 0 && recipient != j->player_tag) *unavailable = 2;
        return j->reason;
    }
    if (!sread(ev + e->ev_nopts_off, &nopt, 4) || nopt < 1 || nopt > 64 || !sq(ev + e->ev_opts_off, &arr) || !plausible(arr))
        return "the event's options are unreadable";
    uint64_t tf = e->avail_fn + (uint64_t)g_slide;
    if (!code_ptr(tf)) return "the option test is not game code";
    int shown = 0, pick = -1;
    for (int32_t i = 0; i < nopt; i++) {
        uint64_t opt = 0; int32_t idx = -1;
        if (!sq(arr + 8 * (uint64_t)i, &opt) || !plausible(opt) || !sread(opt + e->opt_index_off, &idx, 4) || idx != i)
            return "an option's own index differs from its place";
        if (e->opt_trigger_off) {
            typedef unsigned char (*embedded_trigger_fn)(void *, const void *);
            uint8_t guarded, required;
            if (!sread(opt + e->opt_guard_off, &guarded, 1) || !sread(opt + e->opt_flag_off, &required, 1))
                return "the option guard is unreadable";
            if (guarded && required != flag) continue;
            if (!((embedded_trigger_fn)(uintptr_t)tf)((void *)(uintptr_t)(opt + e->opt_trigger_off),
                                                      (const void *)(uintptr_t)(w + e->win_scope_off))) continue;
        } else if (!((option_test_fn)(uintptr_t)tf)((void *)(uintptr_t)opt, (const void *)(uintptr_t)(w + e->win_scope_off), flag)) continue;
        if (shown == (int)j->val[0]) pick = i;
        shown++;
    }
    if (shown != (int)j->val[1]) { snprintf(j->reason, sizeof j->reason, "the game's option test passes %d options, the window shows %d", shown, (int)j->val[1]); return j->reason; }
    if (pick < 0) { *unavailable = 1; return "the option is not available"; }
    j->ev_option = pick; j->ev_event = ev; j->ev_handle = h;
    return NULL;
}


/* engineer 78: a diplomatic action, as the diplomacy view sends it. j->val[0] = the receiving country's tag id. The
 * module builds the action with the action class's own constructor (sender = the player, receiver = the target, the
 * game date; declare war: one of the player's own war goals against the target, as the declare-war dialog lists them),
 * hands it to the game's own command maker, asks the command's own "can do" (the action's legality virtual) and posts.
 * Only the module's fresh objects are written; refused = the game's own destructor frees both. */
/* engineer 132: the designs a licence request names, checked as the action's own validity reads its list: the handle at
 * the reference base (+handle) resolves through the game's generic lookup to the object itself and the C++ cast
 * CReferenceObject -> CEquipmentVariant (hint 0, as the validity casts) accepts it. Whose design it is (the licensor's)
 * and whether it may be licensed is the game's own check. Fills j->divh with the handles. NULL when all pass. */
static const char *licence_variants(job2_t *j, const cmd_type *ct) {
    const stage2_common *c = &g_t.st2.common;
    static char why[160];
    if (!g_dyncast) g_dyncast = (dyncast_fn)dlsym(RTLD_DEFAULT, "__dynamic_cast");
    uint64_t lk = ct->lookup_fn + (uint64_t)g_slide;
    if (!g_dyncast || !code_ptr(lk) || !ct->ti_dst || !c->ti_reference) return "design facts unresolved";
    for (int i = 0; i < j->ndiv; i++) {
        uint64_t v = j->divs[i], h = 0;
        if (!plausible(v) || !sq(v + c->cref_handle_off, &h) || !h || (uint64_t)(uintptr_t)((resolve_fn2)(uintptr_t)lk)(&h) != v ||
            (uint64_t)(uintptr_t)g_dyncast((void *)(uintptr_t)v, (void *)(uintptr_t)(c->ti_reference + (uint64_t)g_slide),
                                           (void *)(uintptr_t)(ct->ti_dst + (uint64_t)g_slide), 0) != v) {
            snprintf(why, sizeof why, "design %d (0x%llx) is not a live equipment design", i, (unsigned long long)v); return why;
        }
        for (int k = 0; k < i; k++) if (j->divh[k] == h) { snprintf(why, sizeof why, "design %d listed twice", i); return why; }
        j->divh[i] = h;
    }
    j->ndivh = j->ndiv;
    return NULL;
}

typedef void *(*country_of_fn)(const int32_t *);
static int country_lookup_ok(uint64_t fn) {
    return (g_t.fields && g_t.fields->country_index && g_t.fields->countries) || code_ptr(fn);
}

/* bb4c inlines the same tag->index lookup in the country, intelligence
 * and naval dominance paths. Check the bounds of both CPdxArrays before
 * exposing an index to a game getter or using it to access a country. */
static int country_index_for_tag(int32_t tag, int32_t *id, uint64_t *countries) {
    const caps_fields *f = g_t.fields;
    uint64_t idx, arr, data;
    int32_t n;
    if (tag <= 0 || !f || !f->country_index || !f->countries ||
        !sq(f->country_index + (uint64_t)g_slide, &idx) || !plausible(idx) ||
        !sread(idx + 12, &n, 4) || tag >= n || !sq(idx, &data) || !plausible(data) ||
        !sread(data + 4ull * (uint32_t)tag, id, 4) || *id < 0 ||
        !sq(f->countries + (uint64_t)g_slide, &arr) || !plausible(arr) ||
        !sread(arr + 12, &n, 4) || *id >= n || !sq(arr, &data) || !plausible(data)) return 0;
    if (countries) *countries = data;
    return 1;
}

static void *country_for_tag(uint64_t fn, int32_t tag) {
    if (tag <= 0) return NULL;
    const caps_fields *f = g_t.fields;
    if (!f || !f->country_index || !f->countries)
        return code_ptr(fn) ? ((country_of_fn)(uintptr_t)fn)(&tag) : NULL;
    uint64_t data, country;
    int32_t id;
    if (!country_index_for_tag(tag, &id, &data) ||
        !sq(data + 8ull * (uint32_t)id, &country) || !plausible(country)) return NULL;
    return (void *)(uintptr_t)country;
}

typedef void (*act_simple_fn)(void *, const int32_t *, const int32_t *, const void *);
/* engineer 145: the equipment pool's add (pool, CEquipmentVariant *, amount as a fixed point of 100000) */
typedef void (*pool_add_fn)(void *, void *, int64_t);
typedef void (*act_war_fn)(void *, const int32_t *, const int32_t *, const void *, int, const void *);
/* engineer 125: justify's constructor (action, sender, receiver, war goal type, date) */
typedef void (*act_justify_fn)(void *, const int32_t *, const int32_t *, const void *, const void *);
static uint64_t mio_name_cb(void *ctx, int32_t tok);
static int mio_rd_cb(uint64_t a, void *b, size_t n);
/* engineer 125: the war goal type of that key from the game's own database (entry 0 is the lookup's fallback, never a
 * match): each type's token named by the game's token-to-name function; 0 = no such type */
/* engineer 127: the item of that key in a token database (GOT slot -> database pointer; list +arr, count +cnt, entry 0
 * the lookup's fallback, never a match; an item's token +tok named by the game's token-to-name function); 0 = none */
static uint64_t db_item_by_key(uint64_t got, uint32_t arr_off, uint32_t cnt_off, uint32_t tok_off, const char *key) {
    uint64_t slot = 0, db = 0, arr = 0; int32_t cnt = 0;
    if (!got || !g_t.st2.mio.tok2str || !sq(got + (uint64_t)g_slide, &slot) || !plausible(slot) || !sq(slot, &db) ||
        !plausible(db) || !sread(db + cnt_off, &cnt, 4) || cnt < 2 || cnt > 4096 || !sq(db + arr_off, &arr) || !plausible(arr))
        return 0;
    for (int32_t i = 1; i < cnt; i++) {
        uint64_t ty = 0; int32_t tok = 0; char nm[64];
        if (!sq(arr + 8 * (uint64_t)i, &ty) || !plausible(ty) || !sread(ty + tok_off, &tok, 4)) continue;
        if (mio_str(mio_rd_cb, mio_name_cb(NULL, tok), nm, sizeof nm) && !strcmp(nm, key)) return ty;
    }
    return 0;
}
/* engineer 131: an item of a token hash database (the faction goals) by its key: every filled entry (probe distance byte
 * not 0) is named through the game's own token names; the value is the item. Bounded by the table's own mask and extra
 * probe count. */
static uint64_t hashdb_item_by_key(const stage2_table *t, const char *key) {
    uint64_t slot = 0, db = 0, data = 0; uint32_t mask = 0; uint8_t extra = 0;
    if (!t->fg_got || !g_t.st2.mio.tok2str || !sq(t->fg_got + (uint64_t)g_slide, &slot) || !plausible(slot) || !sq(slot, &db) ||
        !plausible(db) || !sread(db + t->fg_mask_off, &mask, 4) || mask == 0 || mask > 0xffff || ((mask + 1) & mask) ||
        !sread(db + t->fg_probe_off, &extra, 1) || !sq(db + t->fg_data_off, &data) || !plausible(data))
        return 0;
    for (uint32_t i = 0; i <= mask + (uint32_t)extra; i++) {
        uint64_t e = data + (uint64_t)i * t->fg_stride, val = 0; uint8_t dist = 0; int32_t tok = 0; char nm[64];
        if (!sread(e + t->fg_dist_off, &dist, 1) || !dist || !sread(e + t->fg_tok_off, &tok, 4) || !sq(e + t->fg_val_off, &val) ||
            !plausible(val))
            continue;
        if (mio_str(mio_rd_cb, mio_name_cb(NULL, tok), nm, sizeof nm) && !strcmp(nm, key)) return val;
    }
    return 0;
}
/* engineer 133: a continuous focus by its name, as the set command's own reader resolves it: the database's pointer
 * array, each item's FNV-1a name hash first, then its name. Bounded by the database's own count. */
static uint64_t cfocus_by_key(const stage2_table *t, const char *key) {
    uint64_t slot = 0, db = 0, arr = 0; int32_t cnt = 0;
    if (!t->cf_got || !sq(t->cf_got + (uint64_t)g_slide, &slot) || !plausible(slot) || !sq(slot, &db) || !plausible(db) ||
        !sread(db + t->cf_cnt_off, &cnt, 4) || cnt <= 0 || cnt > 4096 || !sq(db + t->cf_arr_off, &arr) || !plausible(arr))
        return 0;
    uint32_t want = 0x811c9dc5u;
    for (const char *c = key; *c; c++) want = (want ^ (uint8_t)*c) * 0x1000193u;
    for (int32_t i = 0; i < cnt; i++) {
        uint64_t it = 0; uint32_t hash = 0; char nm[64];
        if (!sq(arr + 8 * (uint64_t)i, &it) || !plausible(it) || !sread(it + t->cf_hash_off, &hash, 4) || hash != want) continue;
        if (read_string(it + t->cf_name_off, nm, sizeof nm) && !strcmp(nm, key)) return it;
    }
    return 0;
}
/* engineer 136: the player's own political advisor whose character's key is `key`, walked as the intelligence slot
 * command's own reader walks it (country +chars -> list: data, count; a CAdvisor's character +char, its token +tok; the
 * advisor's slot string +slot = "political_advisor"). Bounded by the list's own count (<= 1024). */
static uint64_t f2_advisor_by_key(uint64_t country, const char *key) {
    const stage2_table *t = &g_t.st2;
    uint64_t chars = 0, data = 0; int32_t cnt = 0;
    if (!t->f2_slot_ok || !sq(country + t->f2_chars_off, &chars) || !plausible(chars) ||
        !sq(chars + t->f2_adv_list_off, &data) || !plausible(data) ||
        !sread(chars + t->f2_adv_list_off + t->f2_adv_cnt_off, &cnt, 4) || cnt <= 0 || cnt > 1024)
        return 0;
    for (int32_t i = 0; i < cnt; i++) {
        uint64_t a = 0, ch = 0; int32_t tok = 0; char nm[64], slot[32];
        if (!sq(data + 8 * (uint64_t)i, &a) || !plausible(a) || !sq(a + t->f2_adv_char_off, &ch) || !plausible(ch) ||
            !sread(ch + t->f2_char_tok_off, &tok, 4) || tok <= 0)
            continue;
        if (!read_string(a + t->f2_adv_slot_off, slot, sizeof slot) || strcmp(slot, "political_advisor")) continue;
        if (mio_str(mio_rd_cb, mio_name_cb(NULL, tok), nm, sizeof nm) && !strcmp(nm, key)) return a;
    }
    return 0;
}
/* engineer 136: the player's faction (country +holder -> +faction, the faction family's facts), 0 without one */
static uint64_t f2_faction_of(uint64_t country) {
    uint64_t hold = 0, f = 0;
    if (!g_t.st2.fg_holder_off || !sq(country + g_t.st2.fg_holder_off, &hold) || !plausible(hold) ||
        !sq(hold + g_t.st2.fg_faction_off, &f) || !plausible(f))
        return 0;
    return f;
}
static uint64_t war_goal_type(const char *key) {
    const diplo_facts *d = &g_t.st2.diplo;
    return db_item_by_key(d->wgt_got, d->wgt_arr_off, d->wgt_cnt_off, d->wgt_tok_off, key);
}
typedef void **(*make_cmd_fn)(void **, void **);
typedef void *(*new_fn)(size_t);
/* engineer 134: the acceptance of one built action, as the diplomacy view computes it for its red cross and tooltip (the
 * receiver's AI takes the request when the total is above 0): the game's wrapper (action, list, with_text 1, flag 1).
 * The list is the module's own: 64 places on the stack, so the game's add never grows it (it grows only when the count
 * reaches the capacity) and no allocator is needed; the parts' texts (libc++ strings) are copied printable-only and
 * freed by the game's own operator delete. Main thread, between frames, like every post. */
typedef int32_t (*accept_fn)(void *, void *, int32_t, int32_t);
typedef void (*opdel_fn)(void *);
static void diplo_acceptance(job2_t *j, void *act) {
    const diplo_facts *d = &g_t.st2.diplo;
    uint64_t f = d->accept_fn + (uint64_t)g_slide;
    if (!d->accept_ok || !code_ptr(f)) return;
    enum { PLACES = 64, ESZ = 0x20 };
    _Alignas(16) uint8_t places[PLACES * ESZ];
    _Alignas(16) uint8_t list[0x40];
    memset(places, 0, sizeof places); memset(list, 0, sizeof list);
    uint64_t data = (uint64_t)(uintptr_t)places; int32_t cap = PLACES;
    memcpy(list, &data, 8); memcpy(list + 8, &cap, 4); /* count +0xc = 0, allocator +0x10 = none (never used) */
    int32_t total = ((accept_fn)(uintptr_t)f)(act, list, 1, 1);
    int32_t cnt = 0; uint64_t data2 = 0;
    memcpy(&cnt, list + 0xc, 4); memcpy(&data2, list, 8);
    j->acc_done = 1; j->acc_total = total;
    if (data2 != data || cnt < 0 || cnt > PLACES) { j->acc_n = -1; return; } /* the game grew it: nothing to read safely */
    static opdel_fn del;
    if (!del) del = (opdel_fn)dlsym(RTLD_DEFAULT, "_ZdlPv");
    for (int32_t e = 0; e < cnt; e++) {
        uint8_t *en = places + (size_t)e * ESZ;
        int lng = en[0] & 1;
        const char *txt = lng ? *(const char **)(void *)(en + 0x10) : (const char *)(en + 1);
        size_t len = lng ? *(const size_t *)(void *)(en + 8) : (size_t)(en[0] >> 1);
        if (e < 16) {
            int32_t v = 0; memcpy(&v, en + 0x18, 4);
            j->acc_val[e] = v;
            size_t o = 0;
            for (size_t i = 0; txt && i < len && o + 1 < sizeof j->acc_txt[e]; i++) {
                unsigned char ch = (unsigned char)txt[i];
                if (ch == 0xc2 && i + 2 < len && (unsigned char)txt[i + 1] == 0xa7) { i += 2; continue; } /* a colour code and its letter */
                if (ch >= 32 && ch < 127 && ch != '"' && ch != '\\') j->acc_txt[e][o++] = (char)ch;
            }
            j->acc_txt[e][o] = 0;
            j->acc_n = e + 1;
        }
        if (lng && del) del(*(void **)(void *)(en + 0x10));
    }
}

static const char *diplo_build(job2_t *j, const cmd_type *ct, uint64_t gs, uint64_t q, uint64_t post) {
    const diplo_facts *d = &g_t.st2.diplo;
    const stage2_common *c = &g_t.st2.common;
    uint64_t sl = (uint64_t)g_slide;
    int32_t target = (int32_t)j->val[0], date = 0;
    static new_fn nw;
    if (!nw) nw = (new_fn)dlsym(RTLD_DEFAULT, "_Znwm");
    if (!nw || !country_lookup_ok(d->country_of + sl) || !code_ptr(d->make_cmd + sl) || !code_ptr(ct->act_ctor + sl) || !code_ptr(post)) { j->unexplained = 1; return "diplomacy facts are not game code"; }
    if (target == j->player_tag) { j->res[0] = R_BAD_OBJ; return "the target is the player's own country"; }
    void *tc = country_for_tag((d->country_of + sl), target);
    if (!tc) { j->res[0] = R_BAD_OBJ; return "the target tag is not a live country"; }
    if (!sread(gs + d->date_off, &date, 4) || date <= 0) { j->unexplained = 1; return "the game date is unreadable"; }
    uint64_t goal = 0;
    if (ct->spec->ctor == CTOR_DIPLO_WAR) { /* the player's own war goals whose target is the receiver: the first one */
        void *pc = country_for_tag((d->country_of + sl), j->player_tag);
        uint64_t holder = 0, data = 0; int32_t cnt = -1;
        if (!pc || !sq((uint64_t)(uintptr_t)pc + d->wg_holder_off, &holder) || !plausible(holder) ||
            !sread(holder + d->wg_count_off, &cnt, 4) || cnt < 0 || cnt > 4096 || (cnt && (!sq(holder + d->wg_list_off, &data) || !plausible(data)))) {
            j->unexplained = 1; return "the player's war goals are unreadable";
        }
        for (int32_t k = 0; k < cnt && !goal; k++) {
            uint64_t g = 0, h = 0; int32_t t = 0;
            if (!sq(data + 8 * (uint64_t)k, &g) || !plausible(g) || !sread(g + d->wg_target_off, &t, 4) || t != target) continue;
            uint64_t lk = ct->lookup_fn + sl;
            if (!sq(g + c->cref_handle_off, &h) || !h || !code_ptr(lk) || (uint64_t)(uintptr_t)((resolve_fn2)(uintptr_t)lk)(&h) != g) continue;
            goal = g; j->hx = h;
        }
        if (!goal) { j->res[0] = R_INVALID; j->refused++; return "no war goal of the player's against the target (justify one first)"; }
    }
    /* the date object the constructors read (+8), laid out as they build their own: two vtables of the CDate group */
    uint64_t dobj[3] = {d->date_vt + sl + 0x10, (uint64_t)(uint32_t)date, d->date_vt + sl + 0x60};
    /* engineer 118: volunteers carry divisions; one action per group of at most the list's inline places (j->res[k] per
     * action); every other action is one post */
    /* engineer 125: justify needs its war goal type (by key) before anything is built */
    uint64_t wgt = 0;
    if (ct->spec->ctor == CTOR_DIPLO_JUSTIFY) {
        wgt = war_goal_type(j->wgkey);
        if (!wgt) { j->res[0] = R_BAD_OBJ; return "no war goal type of that key in the game's database"; }
    }
    int vol = ct->spec->ctor == CTOR_VOLUNTEER, nact = 1, per = 1;
    if (vol) {
        per = (int)ct->act_units_cap;
        if (per < 1 || j->ndivh < 1) { j->res[0] = R_BAD_OBJ; return "no division to send or recall"; }
        nact = (j->ndivh + per - 1) / per;
        if (nact > J2_MAX) { j->res[0] = R_BAD_OBJ; return "too many divisions for one request"; }
        j->n = nact;
        j->vol_places = per;
    }
    /* engineer 134 (s129e V3/V4): the game's check passes every action of one request against the same state and the
     * volunteer count rises only once the receiver has taken a group, so a send posts its FIRST group only; the rest are
     * skipped and the tool sends them after this group left the army, each checked against the new count. A recall
     * posts every group (no cap) */
    /* builder 241: flag 4 = post with the dialog's "Send Air Volunteers" box ticked (the permission to rebase air wings to
     * the receiver's bases asked with the land send; 1.20.1 interface/countrydiplomacyview.gui checkbox_ask_for_air) */
    int air = vol && !strcmp(ct->spec->op, "diplomacy.send_volunteers") && j->flag == 4;
    if (air && !ct->act_air_off) { j->res[0] = R_BAD_OBJ; return "the air volunteers box was not found on this build"; }
    int send_once = vol && !strcmp(ct->spec->op, "diplomacy.send_volunteers") && (j->flag == 0 || air);
    for (int k = 0; k < nact; k++) {
    if (send_once && j->posted > 0) { j->res[k] = R_SKIPPED; continue; }
    char *act = (char *)nw(ct->act_size);
    if (!act) { j->unexplained = 1; return "allocation failed"; }
    memset(act, 0, ct->act_size);
    int32_t enemy = (int32_t)j->val[1];
    if (!d->date_vt) {
        /* bb4c passes the day by value. JoinAlly and GenerateWarGoal copy
         * a CPdxArray range, CallAlly still takes a single tag. */
        typedef void (*simple)(void *, const int32_t *, const int32_t *, int32_t);
        typedef void (*tags)(void *, const int32_t *, const int32_t *, const void *, int32_t);
        typedef void (*justify)(void *, const int32_t *, const int32_t *, const void *, const void *, int32_t);
        typedef void (*war)(void *, const int32_t *, const int32_t *, const void *, int, int32_t);
        struct { const int32_t *data; int32_t capacity, count; void *allocator; } range = {0};
        uintptr_t ctor = (uintptr_t)(ct->act_ctor + sl);
        if (ct->act_default) {
            /* The default constructor has no tag or day arguments. Mirror
             * the paired stores in the common initializer (0x101aac530). */
            ((void (*)(void *))ctor)(act);
            int32_t values[] = {j->player_tag, j->player_tag, target, target, date, date};
            memcpy(act + ct->act_sender_off, values, sizeof values);
        } else if (ct->spec->ctor == CTOR_DIPLO_TAGLIST) {
            range.data = &enemy;
            range.capacity = range.count = 1;
            ((tags)ctor)(act, &j->player_tag, &target, ct->act_tag_vector ? (const void *)&range : &enemy, date);
        } else if (ct->spec->ctor == CTOR_DIPLO_JUSTIFY)
            ((justify)ctor)(act, &j->player_tag, &target, (const void *)(uintptr_t)wgt, &range, date);
        else if (ct->spec->ctor == CTOR_DIPLO_WAR)
            ((war)ctor)(act, &j->player_tag, &target, (const void *)(uintptr_t)goal, 0, date);
        else ((simple)ctor)(act, &j->player_tag, &target, date);
    } else if (ct->spec->ctor == CTOR_DIPLO_SIMPLE || vol || ct->spec->ctor == CTOR_DIPLO_DIVLIST || ct->spec->ctor == CTOR_DIPLO_LICENCE ||
        ct->spec->ctor == CTOR_DIPLO_LENDLEASE)
        ((act_simple_fn)(uintptr_t)(ct->act_ctor + sl))(act, &j->player_tag, &target, dobj);
    else if (ct->spec->ctor == CTOR_DIPLO_TAGLIST) /* engineer 132: (action, sender, receiver, const int *enemy tag, date) */
        ((act_justify_fn)(uintptr_t)(ct->act_ctor + sl))(act, &j->player_tag, &target, &enemy, dobj);
    else if (ct->spec->ctor == CTOR_DIPLO_JUSTIFY)
        ((act_justify_fn)(uintptr_t)(ct->act_ctor + sl))(act, &j->player_tag, &target, (const void *)(uintptr_t)wgt, dobj);
    else ((act_war_fn)(uintptr_t)(ct->act_ctor + sl))(act, &j->player_tag, &target, (const void *)(uintptr_t)goal, 0, dobj);
    /* what the game built must be exactly what was asked */
    uint64_t av = 0, ah = 0; int32_t at = -1, as = -1, ar = -1;
    int ok = sq((uint64_t)(uintptr_t)act, &av) && av == ct->vt_obj + sl && sread((uint64_t)(uintptr_t)act + 8, &at, 4) &&
             at == (int32_t)ct->act_type && sread((uint64_t)(uintptr_t)act + ct->act_sender_off, &as, 4) && as == j->player_tag &&
             sread((uint64_t)(uintptr_t)act + ct->act_sender_off + 8, &ar, 4) && ar == target;
    if (ok && ct->spec->ctor == CTOR_DIPLO_WAR) {
        uint8_t fl = 9;
        ok = sq((uint64_t)(uintptr_t)act + ct->act_goal_off, &ah) && ah == j->hx && sread((uint64_t)(uintptr_t)act + ct->act_flag_off, &fl, 1) && fl == 0;
    }
    if (ok && vol) {
        /* the empty list the constructor built: data -> its inline places, capacity = the places, count 0; the module
         * writes this group's division handles into those places, as the action's own setter stores them */
        uint64_t data = 0; int32_t cap = -1, cnt = -1;
        uint64_t a0 = (uint64_t)(uintptr_t)act;
        ok = sq(a0 + ct->act_units_off, &data) && data == a0 + ct->act_units_inline && sread(a0 + ct->act_units_off + 8, &cap, 4) &&
             cap == (int32_t)ct->act_units_cap && sread(a0 + ct->act_units_off + 0xc, &cnt, 4) && cnt == 0;
        if (ok) {
            int first = k * per, m = j->ndivh - first < per ? j->ndivh - first : per;
            memcpy(act + ct->act_units_inline, &j->divh[first], (size_t)m * 8);
            *(int32_t *)(act + ct->act_units_off + 0xc) = m;
        }
        if (ok && air) { /* builder 241: the box as the constructor left it (0), then ticked */
            uint8_t box = 9;
            ok = ct->act_air_off < ct->act_size && sread(a0 + ct->act_air_off, &box, 1) && box == 0;
            if (ok) act[ct->act_air_off] = 1;
        }
    }
    if (ok && ct->spec->ctor == CTOR_DIPLO_JUSTIFY) { /* the type as given, then the states (take-state goals) */
        uint64_t ty = 0;
        ok = sq((uint64_t)(uintptr_t)act + ct->act_goal_off, &ty) && ty == wgt;
        if (ok && j->nprov) ok = fill_list(act, ct->act_units_off, j->provs, j->nprov, 4);
    }
    if (ok && ct->spec->ctor == CTOR_DIPLO_DIVLIST) ok = fill_list(act, ct->act_units_off, j->divh, j->ndivh, 8);
    if (ok && ct->spec->ctor == CTOR_DIPLO_TAGLIST) { /* engineer 132: the constructor stored exactly the one tag asked */
        uint64_t data = 0; int32_t cnt = -1, e0 = 0;
        ok = sq((uint64_t)(uintptr_t)act + ct->act_units_off, &data) && plausible(data) &&
             sread((uint64_t)(uintptr_t)act + ct->act_units_off + 0xc, &cnt, 4) && cnt == 1 && sread(data, &e0, 4) && e0 == enemy;
    }
    if (ok && ct->spec->ctor == CTOR_DIPLO_LICENCE) {
        /* engineer 132: both lists empty and the byte clear as the constructor left them; the designs go into the first
         * list through its own allocator (the action's validity casts each to a design of the receiver) */
        int32_t c1 = -1, c2 = -1; uint8_t fl = 9;
        uint64_t a0 = (uint64_t)(uintptr_t)act;
        ok = sread(a0 + ct->act_units_off + 0xc, &c1, 4) && c1 == 0 && sread(a0 + ct->act_goal_off + 0xc, &c2, 4) && c2 == 0 &&
             sread(a0 + ct->act_flag_off, &fl, 1) && fl == 0;
        if (ok) ok = fill_list(act, ct->act_units_off, j->divh, j->ndivh, 8);
    }
    if (ok && ct->spec->ctor == CTOR_DIPLO_LENDLEASE) {
        /* engineer 145: the three pools empty and the fuel amounts clear as the constructor left them; each design goes
         * into the pool of its kind through the pool's own add (as the dialog's Send fills them); each add must grow its
         * pool by exactly one entry (the designs are distinct) */
        uint64_t a0 = (uint64_t)(uintptr_t)act, fuel1 = 1, fuel2 = 1;
        uint32_t pool[3] = {ct->act_units_off, ct->act_units_inline, ct->act_units_cap};
        int32_t cnt[3] = {-1, -1, -1};
        uint64_t add = ct->act_fill_fn + sl;
        ok = code_ptr(add) && pool[0] >= 16 && sq(a0 + pool[0] - 16, &fuel1) && fuel1 == 0 && sq(a0 + pool[0] - 8, &fuel2) && fuel2 == 0;
        for (int q = 0; ok && q < 3; q++) ok = sread(a0 + pool[q] + 0x14, &cnt[q], 4) && cnt[q] == 0;
        for (int i = 0; ok && i < j->ndiv; i++) {
            int kind = (int)j->val[1 + 2 * i];
            int32_t now = -1;
            ((pool_add_fn)(uintptr_t)add)(act + pool[kind], (void *)(uintptr_t)j->divs[i], j->val[2 + 2 * i]);
            ok = sread(a0 + pool[kind] + 0x14, &now, 4) && now == cnt[kind] + 1;
            if (ok) cnt[kind] = now;
        }
    }
    if (!ok) { void **vt0 = *(void ***)act; ((delete_fn2)vt0[1])(act); j->res[k] = R_UNEXPECTED; j->unexplained = 1; return "the action constructor built an unexpected object"; }
    void *up = act, *cmd = NULL;
    ((make_cmd_fn)(uintptr_t)(d->make_cmd + sl))(&cmd, &up); /* moves the action into a fresh command, stamps the date */
    if (!cmd) { if (up) { void **vt0 = *(void ***)up; ((delete_fn2)vt0[1])(up); } j->res[k] = R_UNEXPECTED; j->unexplained = 1; return "the command maker built nothing"; }
    uint64_t cv = 0, ca = 0; int32_t ad = 0;
    if (!sq((uint64_t)(uintptr_t)cmd, &cv) || cv != ct->vtable + sl || !sq((uint64_t)(uintptr_t)cmd + ct->spec->auth_off, &ca) ||
        ca != (uint64_t)(uintptr_t)act || !sread((uint64_t)(uintptr_t)act + d->act_date_off, &ad, 4) || ad != date) {
        j->res[k] = R_UNEXPECTED; j->unexplained = 1; return "the command maker built an unexpected command"; /* not posted; leaked rather than freed blind */
    }
    void **vt = *(void ***)cmd;
    if (!((valid_fn2)vt[c->valid_slot / 8])(cmd, 0)) { ((delete_fn2)vt[c->delete_slot / 8])(cmd); j->res[k] = R_INVALID; j->refused++; continue; }
    /* engineer 134: flag 3: the acceptance the view shows, by the game's own wrapper (the action's acceptance slot plus
     * the scripted modifiers), on the action the command holds; asked once, nothing is posted */
    if (j->flag == 3 && !j->acc_done) diplo_acceptance(j, act);
    /* engineer 122: check only (flag 2): the game's own answer is the result; the command and its action are freed by the
     * game's own destructor, nothing is posted */
    if (j->flag == 2 || j->flag == 3) { ((delete_fn2)vt[c->delete_slot / 8])(cmd); j->res[k] = R_CAN_DO; j->checked++; continue; }
    long long t0 = mono_us();
    /* review 1210 S3-1: the channel answers not_run 0.5 s after the deadline: past it nothing more is posted */
    if (t0 > j->deadline_us) { ((delete_fn2)vt[c->delete_slot / 8])(cmd); j->res[k] = R_SKIPPED; return "the job's deadline passed before this post: not posted"; }
    unsigned char r = ((post_fn)(uintptr_t)post)((void *)(uintptr_t)q, cmd, 0);
    j->post_us += mono_us() - t0;
    if (!r) { j->res[k] = R_DROPPED; j->unexplained = 1; return "Post dropped a command every check passed"; }
    j->res[k] = R_POSTED; j->posted++; seq_note_post(&j->seq, &j->seq_date);
    if (vol) { int first = k * per; j->vol_sent += j->ndivh - first < per ? j->ndivh - first : per; }
    }
    return NULL;
}

/* review 1210 S2-2: an order's province count and the FNV-1a hash of its provinces (bounded 4096); 0 on a read fault */
static int path_hash(uint64_t order, int32_t *n, uint32_t *h) {
    const orders_facts *of = &g_t.st2.orders;
    uint64_t pd = 0; int32_t pn = -1;
    if (!sq(order + of->provs_off, &pd) || !sread(order + of->provs_cnt, &pn, 4) || pn < 0 || pn > 4096) return 0;
    uint32_t x = 0x811c9dc5u;
    for (int32_t e = 0; e < pn; e++) {
        int32_t p = 0;
        if (!sread(pd + 4 * (uint64_t)e, &p, 4)) return 0;
        for (int b = 0; b < 4; b++) x = (x ^ (uint8_t)(p >> (8 * b))) * 0x1000193u;
    }
    *n = pn; *h = x;
    return 1;
}

/* engineer 79: the ids of the group's area-defence orders (the kind the state click's execution creates), from the
 * group's own order lists (top, fallback, area); -1 on a read fault */
static int hold_area_ids(uint64_t grp, int32_t *ids, int max) {
    const orders_facts *of = &g_t.st2.orders;
    uint64_t vt = of->vt_order + (uint64_t)g_slide;
    int n = 0;
    for (int l = 0; l < 3; l++) {
        uint64_t d = 0; int32_t cnt = 0;
        if (!sq(grp + of->list_off[l], &d) || !sread(grp + of->list_cnt[l], &cnt, 4) || cnt < 0 || cnt > 512) return -1;
        for (int32_t e = 0; e < cnt; e++) {
            uint64_t o = 0, v = 0; int32_t k = 0, id = 0;
            if (!sq(d + 8 * (uint64_t)e, &o) || !sq(o, &v) || v != vt) return -1;
            if (!sread(o + of->kind_off, &k, 4) || !sread(o + of->id_off, &id, 4)) return -1;
            if ((uint32_t)k != g_t.st2.holds.kind_area) continue;
            if (n >= max) return -1; /* review 1210 S3-3: past the cap an old order would read as new: refuse, never cut */
            ids[n++] = id;
        }
    }
    return n;
}
/* 1 when the area order holds this state id (its own list, the one the click toggles), 0 when not, -1 on a fault */
static int hold_has_state(uint64_t order, int32_t state) {
    const holds_facts *hf = &g_t.st2.holds;
    uint64_t d = 0; int32_t cnt = 0;
    if (!sq(order + hf->area_off, &d) || !sread(order + hf->area_cnt, &cnt, 4) || cnt < 0 || cnt > 4096) return -1;
    for (int32_t e = 0; e < cnt; e++) { int32_t x = 0; if (!sread(d + 4 * (uint64_t)e, &x, 4)) return -1; if (x == state) return 1; }
    return 0;
}
/* engineer 79: an area-defence click. A NEW order (id 0): the tool's fresh settings (0) and the group's area orders
 * before (the read-back finds the new one). An existing order: the game's own order lookup finds it in THIS group, it is
 * of the area kind, and the state is not in it yet (the click toggles: a state already there would be REMOVED); the
 * click carries the order's own settings mask, as the tool does. NULL when ready. */
/* engineer 84: the organisations. The game's own functions, called on the main thread: tok2str (the name of a token),
 * can_unlock (the unlock command's own check), the policy item's click gate (cooldown, political power, allowed) */
typedef const void *(*tok2str_fn)(int32_t);
typedef unsigned char (*can_unlock_fn)(void *, const void *, const void *, int32_t, void *);
typedef unsigned char (*policy_gate_fn)(void *);
static int mio_rd_cb(uint64_t a, void *b, size_t n) { return sread(a, b, n); }
static uint64_t mio_name_cb(void *ctx, int32_t tok) {
    (void)ctx;
    uint64_t f = g_t.st2.mio.tok2str + (uint64_t)g_slide;
    return code_ptr(f) ? (uint64_t)(uintptr_t)((tok2str_fn)(uintptr_t)f)(tok) : 0;
}
static int mio_can_cb(void *ctx, uint64_t org, uint64_t trait) {
    (void)ctx;
    uint64_t f = g_t.st2.mio.can_unlock + (uint64_t)g_slide;
    return code_ptr(f) && ((can_unlock_fn)(uintptr_t)f)((void *)(uintptr_t)org, (const void *)(uintptr_t)trait,
                                                        (const void *)(uintptr_t)(org + g_t.st2.mio.unlocked_off), 1, NULL) != 0;
}
/* the policy window's item as its click reads it: the policy token and the organisation's handle; the gate reads
 * nothing else of the item (1.20 0x101ed8bf0: +0x70 and +0x74 only) */
static int mio_policy_cb(void *ctx, uint64_t org, uint64_t handle, int32_t policy) {
    (void)ctx; (void)org;
    const mio_facts *f = &g_t.st2.mio;
    uint64_t g = f->policy_gate + (uint64_t)g_slide;
    _Alignas(16) uint8_t item[0x200];
    if (!code_ptr(g) || f->gate_policy_off + 4 > sizeof item || f->gate_org_off + 8 > sizeof item) return 0;
    memset(item, 0, sizeof item);
    memcpy(item + f->gate_policy_off, &policy, 4);
    memcpy(item + f->gate_org_off, &handle, 8);
    return ((policy_gate_fn)(uintptr_t)g)(item) != 0;
}
/* the player's organisation manager: country_of(tag) -> +mgr_off */
static uint64_t mio_manager(int32_t tag) {
    const mio_facts *f = &g_t.st2.mio;
    uint64_t cf = f->country_of + (uint64_t)g_slide, mgr = 0;
    if (!f->ok || !country_lookup_ok(cf)) return 0;
    void *pc = country_for_tag(cf, tag);
    if (!pc || !sq((uint64_t)(uintptr_t)pc + f->mgr_off, &mgr) || !plausible(mgr)) return 0;
    return mgr;
}
/* an organisation of the player's own list, of its exact class, its owner tag the player's */
static int mio_own_org(uint64_t mgr, uint64_t org, int32_t tag) {
    const mio_facts *f = &g_t.st2.mio;
    uint64_t vt = 0; int32_t t = 0;
    return plausible(org) && sq(org, &vt) && vt == f->vt_org + (uint64_t)g_slide && sread(org + f->tag_off, &t, 4) && t == tag &&
           mio_in_list(f, mio_rd_cb, mgr, org);
}
/* per object, after its round trip: what the organisation views allow before the click (the type's own "can do" runs
 * again before the post) */
static const char *mio_prep(job2_t *j, int i, int *invalid) {
    const mio_facts *f = &g_t.st2.mio;
    const char *op = j->ct->spec->op;
    static char why[200];
    *invalid = 0;
    if (!j->mio_mgr && !(j->mio_mgr = mio_manager(j->player_tag))) return "the player's organisation manager is unreadable";
    if (!strcmp(op, "mio.line")) { /* the line passed its resolver and owner; the organisation (if named) is own */
        if (j->obj2 && !mio_own_org(j->mio_mgr, j->obj2, j->player_tag)) return "obj2 is not one of the player's own organisations";
        if (j->obj2 && !sq(j->obj2 + g_t.st2.common.cref_handle_off, &j->mio_h2)) return "the organisation's handle is unreadable";
        if (!j->obj2 && !sq(g_t.st2.common.null_ref_global + (uint64_t)g_slide, &j->mio_h2)) return "the empty handle is unreadable";
        return NULL;
    }
    uint64_t org = j->obj[i], h = 0;
    if (!mio_own_org(j->mio_mgr, org, j->player_tag)) return "not one of the player's own organisations";
    if (!sq(org + g_t.st2.common.cref_handle_off, &h)) return "the organisation's handle is unreadable";
    int32_t tok = (int32_t)j->val[0];
    if (!strcmp(op, "mio.policy")) {
        int32_t cur = 0;
        if (!sread(org + f->policy_off, &cur, 4)) return "the attached policy is unreadable";
        /* the gate's cost routine reads the policy object unchecked: only a policy of the country's own list */
        if (!mio_policy(f, mio_rd_cb, j->mio_mgr, tok)) { snprintf(why, sizeof why, "policy %d is not one of the country's policies", tok); *invalid = 1; return why; }
        if (!mio_policy_cb(NULL, org, h, tok)) {
            *invalid = 1;
            return cur == tok ? "the policy window refuses to detach (its cooldown)" : "the policy window refuses (cooldown, political power or not allowed)";
        }
        j->mio_tok = cur == tok ? f->empty_tok : tok; /* the attached policy's item detaches (the UI sends the empty token) */
        j->val[0] = j->mio_tok;
        j->mio_before = cur;
        return NULL;
    }
    if (!mio_trait(f, mio_rd_cb, org, tok)) { snprintf(why, sizeof why, "trait %d is not in this organisation's tree", tok); *invalid = 1; return why; }
    j->mio_tok = tok;
    if (!strcmp(op, "mio.queue_trait")) {
        if (mio_queued(f, mio_rd_cb, org, tok) == 1) { *invalid = 1; return "the trait is queued already"; }
    } else {
        int u = mio_unlocked(f, mio_rd_cb, org, tok);
        if (u == 1) { *invalid = 1; return "the trait is unlocked already"; }
        if (u < 0) return "the unlocked traits are unreadable";
    }
    return NULL;
}

static const char *holds_prep(job2_t *j, int i) {
    const orders_facts *of = &g_t.st2.orders;
    const holds_facts *hf = &g_t.st2.holds;
    static char why[160];
    uint64_t grp = j->obj[i];
    if (!j->order_id) {
        if (i == 0) { j->hold_setting = 0; j->hold_nbefore = hold_area_ids(grp, j->hold_before, 64); if (j->hold_nbefore < 0) return "the army's orders are unreadable"; }
        return NULL;
    }
    if (!j->order) {
        uint64_t lk = of->lookup_fn + (uint64_t)g_slide, v = 0, own = 0; int32_t k = 0;
        if (!code_ptr(lk)) return "the order lookup is not game code";
        uint64_t o = (uint64_t)(uintptr_t)((order_lookup_fn)(uintptr_t)lk)((void *)(uintptr_t)grp, j->order_id);
        if (!o || !sq(o, &v) || v != of->vt_order + (uint64_t)g_slide) { snprintf(why, sizeof why, "order %d is not in this army's plan", j->order_id); return why; }
        if (!sq(o + of->owner_off, &own) || own != grp) { snprintf(why, sizeof why, "order %d belongs to another orders group", j->order_id); return why; }
        if (!sread(o + of->kind_off, &k, 4) || (uint32_t)k != hf->kind_area) { snprintf(why, sizeof why, "order %d is not an area-defence order (kind %d)", j->order_id, k); return why; }
        if (!sread(o + hf->setting_off, &j->hold_setting, 4)) return "the order's settings are unreadable";
        j->order = o;
    }
    int has = hold_has_state(j->order, j->provs[i]);
    if (has < 0) return "the order's states are unreadable";
    if (has) { snprintf(why, sizeof why, "state %d is already in area order %d (a click would remove it)", j->provs[i], j->order_id); return why; }
    return NULL;
}

/* engineer 85: the task forces a navy.assign names (request divs): each must be a live CTaskForce (the navy.mission type's
 * typed resolver gives it back from its handle) owned by the player (that type's owner getter), as the command's own
 * authorisation asks for every task force. Their handles become the command's list. */
static const char *navy_task_forces(job2_t *j) {
    const cmd_type *tt = stage2_find(&g_t.st2, "navy.mission");
    if (!tt || !tt->ok) return "the task force resolver is not resolved on this build";
    for (int k = 0; k < j->ndiv; k++) {
        uint64_t h = 0;
        if (!roundtrip(tt, j->divs[k], &h)) return "a task force is not a live CTaskForce";
        if (!owned_by(tt, j->divs[k], j->player_tag)) return "a task force is not the player's";
        j->divh[k] = h;
    }
    j->ndivh = j->ndiv;
    return NULL;
}

/* bridge c9 slice 2 (the research notes, focus_facts in core/cmd2.h): why the game says no to
 * a national focus. Everything here only evaluates: the module reads, and calls the game's own predicates (the scope's
 * constructor / setter / destructor on the module's own buffer, the prerequisite and exclusivity group tests, the
 * allow-branch test and the available trigger's evaluation) with a cache the module owns and frees the way the
 * command's own check does. None of them writes game state (read whole in the binary; the trigger evaluators are the
 * ones the focus tree's UI calls every frame). */
typedef void (*scope_ctor_fn)(void *);
typedef void (*scope_set_fn)(void *, const void *, int32_t);
typedef unsigned char (*focus_grp_fn)(void *, void *, void *, void *);
typedef unsigned char (*focus_allowed_fn)(void *, void *, void *);
typedef unsigned char (*focus_trig_fn)(void *, void *);
typedef void (*del_arr_fn)(void *);

static int focus_key(uint64_t focus, char *out, size_t n) { return focus_key_read(&g_t.st2.focus, sread, focus, out, n); }
static int focus_done(uint64_t progress, uint64_t focus) { return focus_done_probe(&g_t.st2.focus, sread, progress, focus); }

/* a group's focuses as keys, JSON array members (at most 6) */
static void focus_group_keys(uint64_t grp, int only_done, uint64_t progress, char *out, size_t n) {
    const focus_facts *ff = &g_t.st2.focus;
    uint64_t arr = 0; int32_t cnt = 0; size_t at = 0; int shown = 0;
    out[0] = 0;
    if (!sq(grp + ff->grp_arr_off, &arr) || !sread(grp + ff->grp_cnt_off, &cnt, 4) || cnt < 0 || cnt > 64) return;
    for (int32_t i = 0; i < cnt && shown < 6 && at + 2 < n; i++) {
        uint64_t f = 0; char k[128];
        if (!sq(arr + 8 * (uint64_t)i, &f) || !plausible(f)) continue;
        if (only_done && focus_done(progress, f) != 1) continue;
        if (!focus_key(f, k, sizeof k)) continue;
        at += (size_t)snprintf(out + at, n - at, "%s\"%s\"", shown ? "," : "", k);
        shown++;
    }
}

/* the start button's own rules before "can start" (its tooltip routine's order): a focus in progress (this one or
 * another), the focus completed. Sets j->fblock; NULL, or why the module could not read it (nothing is guessed). */
static const char *focus_pre(job2_t *j, uint64_t focus) {
    const focus_facts *ff = &g_t.st2.focus;
    uint64_t cf = ff->country_of ? ff->country_of + (uint64_t)g_slide : 0, cur = 0;
    if (!cf && (!g_t.fields || ff->country_index != g_t.fields->country_index || ff->countries != g_t.fields->countries))
        return "the two focus country lookups disagree";
    if (!ff->ok || !country_lookup_ok(cf)) return "the focus facts are unresolved on this build";
    void *pcn = country_for_tag(cf, j->player_tag);
    j->fcountry = (uint64_t)(uintptr_t)pcn;
    if (!pcn || !sq(j->fcountry + ff->progress_off, &j->fprogress) || !plausible(j->fprogress) ||
        !sq(j->fprogress + ff->cur_off, &cur)) return "the player's focus progress is unreadable";
    char other[128] = "";
    int done = focus_done(j->fprogress, focus);
    if (done < 0) return "the completed focuses are unreadable";
    if (cur == focus) j->fblock = 1;
    else if (cur) { j->fblock = 2; if (!focus_key(cur, other, sizeof other)) snprintf(other, sizeof other, "?"); }
    else if (done) j->fblock = 3;
    if (j->fblock)
        snprintf(j->fwhy, sizeof j->fwhy, "{\"key\":\"%s\"%s%s%s}",
                 j->fblock == 1 ? "FOCUS_IN_PROGRESS" : j->fblock == 2 ? "FOCUS_OTHER_IN_PROGRESS" : "FOCUS_ALREADY_COMPLETE",
                 j->fblock == 2 ? ",\"other\":\"" : "", j->fblock == 2 ? other : "", j->fblock == 2 ? "\"" : "");
    return NULL;
}

/* "can start" taken apart, in its own order, when the game's check said no (or a check-only request asks): the first
 * part that fails is the reason. Fills j->fwhy (unless the button's own rule already did) */
static int dec_take_gate(uint64_t d, int32_t tag, char *why, size_t n); /* decisions.inc */
/* The inlined group test first filters by allow_branch, then looks for
 * any completed member. This only explains a refusal, never authorises it. */
static int focus_prerequisite(const focus_facts *ff, uint64_t group, uint64_t progress, void *scope, void *cache) {
    uint64_t sl = (uint64_t)g_slide, arr;
    if (ff->prereq_fn)
        return ((focus_grp_fn)(uintptr_t)(ff->prereq_fn + sl))((void *)(uintptr_t)group, (void *)(uintptr_t)progress, scope, cache);
    int32_t count;
    if (!sread(group + ff->grp_cnt_off, &count, 4) || count < 0 || count > 64 ||
        !sq(group + ff->grp_arr_off, &arr) || (count && !plausible(arr))) return -1;
    for (int32_t i = 0; i < count; ++i) {
        uint64_t member;
        if (!sq(arr + 8ull * i, &member) || !plausible(member)) return -1;
        if (!((focus_allowed_fn)(uintptr_t)(ff->allowed_fn + sl))((void *)(uintptr_t)member, scope, cache)) continue;
        int done = focus_done(progress, member);
        if (done) return done;
    }
    return 0;
}

static void focus_parts(job2_t *j, uint64_t focus, int valid) {
    const focus_facts *ff = &g_t.st2.focus;
    const uint64_t sl = (uint64_t)g_slide;
    if (j->fblock) { /* the button's own answer comes first; add the game's check */
        size_t at = strlen(j->fwhy);
        if (at > 1) snprintf(j->fwhy + at - 1, sizeof j->fwhy - at + 1, ",\"game_check\":%s}", valid ? "true" : "false");
        return;
    }
    if (valid) { snprintf(j->fwhy, sizeof j->fwhy, "{\"key\":\"FOCUS_CAN_START\",\"game_check\":true}"); return; }
    uint64_t tree = 0, ctree = 0, capobj = 0; uint8_t capok = 1, capped = 0;
    const char *part = NULL; char detail[400] = "";
    if (sq(focus + ff->tree_off, &tree) && tree && sq(j->fcountry + ff->country_tree_off, &ctree) && ctree != tree) part = "not_in_tree";
    sread(focus + ff->cap_ok_off, &capok, 1);
    if (sq(j->fcountry + ff->cap_obj_off, &capobj) && plausible(capobj)) sread(capobj + ff->cap_flag_off, &capped, 1);
    uint8_t skip_prereq = 0, skip_cap = 0;
    if (ff->skip_prereq && (!sread(ff->skip_prereq + sl, &skip_prereq, 1) || !sread(ff->skip_cap + sl, &skip_cap, 1)))
        part = "unread";
    int capitulated = !capok && capped && !skip_cap;
    if (!part) {
        /* the game's scope of the player's country and a cache of the module's own, as the command's check builds them */
        uint64_t *scope = (uint64_t *)calloc(1, 0x400), *cache = (uint64_t *)calloc(1, 0x40), sentinel = 0;
        uint32_t lf = ff->cache_lf;
        if (!scope || !cache || !sq(ff->sentinel_got + sl, &sentinel)) { free(scope); free(cache); snprintf(j->fwhy, sizeof j->fwhy, "{\"key\":\"FOCUS_CANNOT_START\",\"game_check\":false,\"part\":\"unread\"}"); return; }
        cache[0] = sentinel; memcpy((char *)cache + 0x14, &lf, 4);
        ((scope_ctor_fn)(uintptr_t)(ff->scope_ctor + sl))(scope);
        if (ff->scope_set) ((scope_set_fn)(uintptr_t)(ff->scope_set + sl))(scope, (const void *)(uintptr_t)(j->fcountry + 8), 1);
        else if (!sread(j->fcountry + 8, (char *)scope + 8, 4)) part = "unread";
        uint64_t garr = 0; int32_t gcnt = 0;
        if (!part && !skip_prereq && sq(focus + ff->prereq_arr_off, &garr) && sread(focus + ff->prereq_cnt_off, &gcnt, 4) && gcnt >= 0 && gcnt <= 64)
            for (int32_t g = 0; g < gcnt && !part; g++) {
                uint64_t grp = 0;
                if (!sq(garr + 8 * (uint64_t)g, &grp) || !plausible(grp)) continue;
                int met = focus_prerequisite(ff, grp, j->fprogress, scope, cache);
                if (met < 0) part = "unread";
                else if (!met) {
                    char keys[300]; focus_group_keys(grp, 0, j->fprogress, keys, sizeof keys);
                    part = "prerequisites"; snprintf(detail, sizeof detail, ",\"group\":%d,\"needs_one_of\":[%s]", g, keys);
                }
            }
        if (!part && sq(focus + ff->mutex_arr_off, &garr) && sread(focus + ff->mutex_cnt_off, &gcnt, 4) && gcnt >= 0 && gcnt <= 64)
            for (int32_t g = 0; g < gcnt && !part; g++) {
                uint64_t grp = 0;
                if (!sq(garr + 8 * (uint64_t)g, &grp) || !plausible(grp)) continue;
                if (((focus_grp_fn)(uintptr_t)(ff->mutex_fn + sl))((void *)(uintptr_t)grp, (void *)(uintptr_t)j->fprogress, scope, cache)) {
                    char keys[300]; focus_group_keys(grp, 1, j->fprogress, keys, sizeof keys);
                    part = "mutually_exclusive"; snprintf(detail, sizeof detail, ",\"group\":%d,\"completed\":[%s]", g, keys);
                }
            }
        if (!part && capitulated) part = "capitulated";
        if (!part && !((focus_allowed_fn)(uintptr_t)(ff->allowed_fn + sl))((void *)(uintptr_t)focus, scope, cache)) part = "branch_not_allowed";
        if (!part && !((focus_trig_fn)(uintptr_t)(ff->trigger_fn + sl))((void *)(uintptr_t)(focus + ff->trigger_off), scope)) part = "not_available";
        if (!part) part = "unexplained_by_parts"; /* the check said no and every part said yes: reported, never guessed */
        ((scope_ctor_fn)(uintptr_t)(ff->scope_dtor + sl))(scope);
        if (cache[0] && cache[0] != sentinel) ((del_arr_fn)(uintptr_t)(ff->del_arr + sl))((void *)(uintptr_t)cache[0]);
        free(scope); free(cache);
    }
    snprintf(j->fwhy, sizeof j->fwhy, "{\"key\":\"%s\",\"game_check\":false,\"part\":\"%s\"%s}",
             capitulated ? "FOCUS_CANNOT_START_CAPITULATED" : "FOCUS_CANNOT_START", part, detail);
}

/* the reason text of a refused focus: the key and the part, for the receipt's reason */
static void focus_reason(job2_t *j) { focus_reason_text(j->fwhy, j->reason, sizeof j->reason); }

#include "g_module.inc" /* command-row constructors: the GCTOR_* builders and their read-back */
static void run_job2(void *ctx) {
    job2_t *j = (job2_t *)ctx;
    const stage2_common *c = &g_t.st2.common;
    const cmd_type *ct = j->ct;
    long long now = mono_us();
    j->ran = 1; j->ran_us = now - j->queued_us;
    j->main_thread = pthread_main_np() == 1;
    if (!j->main_thread) { snprintf(j->reason, sizeof j->reason, "job ran off the main thread"); j->unexplained = 1; finish2(j); return; }
    if (killed()) { snprintf(j->reason, sizeof j->reason, "kill switch"); finish2(j); return; }
    if (now > j->deadline_us) { snprintf(j->reason, sizeof j->reason, "expired before the main thread ran it"); finish2(j); return; }
    uint64_t acc = g_t.forbid.accessor + (uint64_t)g_slide;
    int *pc = code_ptr(acc) ? ((tlv_fn)(uintptr_t)acc)() : NULL;
    int32_t fc = -1;
    if (!pc || !sread((uint64_t)(uintptr_t)pc, &fc, 4)) { snprintf(j->reason, sizeof j->reason, "thread-forbid count unreadable"); j->unexplained = 1; finish2(j); return; }
    j->forbid = fc;
    uint64_t gs, idler, vp, q, server;
    if (!g_gs_glob || !g_idler_glob || !sq(g_gs_glob + (uint64_t)g_slide, &gs) || !sq(gs, &vp) || vp != g_vt_gs ||
        !sq(g_idler_glob + (uint64_t)g_slide, &idler) || !sq(idler, &vp) || vp != g_vt_idler) {
        snprintf(j->reason, sizeof j->reason, "no loaded game"); finish2(j); return;
    }
    uint64_t getter;
    if (!sq(vp + g_t.cap[CAP_QUEUE_ROOT].extra, &getter) || !code_ptr(getter)) { snprintf(j->reason, sizeof j->reason, "queue getter not game code"); j->unexplained = 1; finish2(j); return; }
    q = (uint64_t)(uintptr_t)((getq_fn)(uintptr_t)getter)((void *)(uintptr_t)idler);
    if (!dyn_type(q, j->queue_type, sizeof j->queue_type) || strcmp(j->queue_type, "8CSession")) { snprintf(j->reason, sizeof j->reason, "the queue is not a CSession"); j->unexplained = 1; finish2(j); return; }
    uint8_t gate = 0, executing = 1;
    if (!sread(q + c->gate_flag_off, &gate, 1) || !sread(q + c->exec_flag_off, &executing, 1)) { snprintf(j->reason, sizeof j->reason, "session flags unreadable"); finish2(j); return; }
    int mid = !fc && !executing && mid_update();
    if (fc != 0 || executing || mid) { /* not a point where the UI could post: try again at the next pump, until the deadline */
        if (now + 3000 < j->deadline_us) { j->requeues++; dispatch_after_f(dispatch_time(DISPATCH_TIME_NOW, 2 * NSEC_PER_MSEC), dispatch_get_main_queue(), j, run_job2); return; }
        snprintf(j->reason, sizeof j->reason, "%s until the deadline", fc ? "game-state access forbidden" : executing ? "the session was executing commands"
                                                                         : "the game stayed inside an update");
        finish2(j); return;
    }
    if (!sq(q + g_t.post.server_off, &server) || !dyn_type(server, j->server_type, sizeof j->server_type)) { snprintf(j->reason, sizeof j->reason, "no server on the session"); j->unexplained = 1; finish2(j); return; }
    session_note(j->server_type);
    if (strcmp(j->server_type, "12CDummyServer")) { snprintf(j->reason, sizeof j->reason, "not single player (server %s): stage 2 never posts in multiplayer", j->server_type); finish2(j); return; }
    if (!gate) { snprintf(j->reason, sizeof j->reason, "the session's command gate is closed (no country played): Post would drop"); finish2(j); return; }
    if (!sread(gs + c->player_tag_off, &j->player_tag, 4) || j->player_tag <= 0) { snprintf(j->reason, sizeof j->reason, "no player country"); finish2(j); return; }
    if (!strncmp(ct->spec->op, "faction.", 8)) {
        /* engineer 131: spymaster: the object is the player's own country; goal: the player's faction (country +holder ->
         * +faction, as the goal command's "can do" reads it) for the read-back. No faction: the game's own check refuses. */
        uint64_t cf = g_t.st2.diplo.country_of + (uint64_t)g_slide, hold = 0;
        void *pcn = country_lookup_ok(cf) ? country_for_tag(cf, j->player_tag) : NULL;
        if (!pcn) { j->res[0] = R_BAD_OBJ; snprintf(j->reason, sizeof j->reason, "the player's country is unreadable"); finish2(j); return; }
        if (!strcmp(ct->spec->op, "faction.spymaster")) j->obj[0] = (uint64_t)(uintptr_t)pcn;
        else if (g_t.st2.fg_got && sq((uint64_t)(uintptr_t)pcn + g_t.st2.fg_holder_off, &hold) && plausible(hold) &&
                 !(sq(hold + g_t.st2.fg_faction_off, &j->faction) && plausible(j->faction)))
            j->faction = 0;
    }
    if (!strncmp(ct->spec->op, "faction2.", 9)) {
        /* engineer 136: the player's faction for the read-back; intel_slot: the object is the player's own political
         * advisor whose character's key the request names (taken on the main thread from the country's own list) */
        uint64_t cf = g_t.st2.diplo.country_of + (uint64_t)g_slide;
        void *pcn = country_lookup_ok(cf) ? country_for_tag(cf, j->player_tag) : NULL;
        if (!pcn) { j->res[0] = R_BAD_OBJ; snprintf(j->reason, sizeof j->reason, "the player's country is unreadable"); finish2(j); return; }
        j->faction = f2_faction_of((uint64_t)(uintptr_t)pcn);
        if (!strcmp(ct->spec->op, "faction2.intel_slot")) {
            j->obj[0] = f2_advisor_by_key((uint64_t)(uintptr_t)pcn, j->wgkey);
            if (!j->obj[0]) { j->res[0] = R_BAD_OBJ; snprintf(j->reason, sizeof j->reason, "no political advisor of character %s in the player's advisors", j->wgkey); finish2(j); return; }
        }
    }
    if (!strncmp(ct->spec->op, "occupation.", 11) || !strcmp(ct->spec->op, "railway.build")) {
        /* engineer 159: railway.build too: the command carries only the tag and the path */
        /* engineer 144: the object is the player's own country (the command carries only the tag) */
        uint64_t cf = g_t.st2.diplo.country_of + (uint64_t)g_slide;
        void *pcn = country_lookup_ok(cf) ? country_for_tag(cf, j->player_tag) : NULL;
        if (!pcn) { j->res[0] = R_BAD_OBJ; snprintf(j->reason, sizeof j->reason, "the player's country is unreadable"); finish2(j); return; }
        j->obj[0] = (uint64_t)(uintptr_t)pcn;
    }
    if (!strcmp(ct->spec->op, "cfocus.drop")) {
        /* engineer 133: the object is the player's own country (the command carries only the tag) */
        uint64_t cf = g_t.st2.diplo.country_of + (uint64_t)g_slide;
        void *pcn = country_lookup_ok(cf) ? country_for_tag(cf, j->player_tag) : NULL;
        if (!pcn) { j->res[0] = R_BAD_OBJ; snprintf(j->reason, sizeof j->reason, "the player's country is unreadable"); finish2(j); return; }
        j->obj[0] = (uint64_t)(uintptr_t)pcn;
    }
    if (!strncmp(ct->spec->op, "decrypt.", 8)) {
        /* engineer 133: the object is the TARGET country (exactly a CCountry, the class the type's check names), taken from
         * the target's tag (vals[0]) on the main thread; not ourselves (the game's own check refuses that too) */
        int32_t tt = (int32_t)j->val[0];
        uint64_t cf = g_t.st2.diplo.country_of + (uint64_t)g_slide;
        void *tc = tt > 0 && tt != j->player_tag && country_lookup_ok(cf) ? country_for_tag(cf, tt) : NULL;
        if (!tc) { j->res[0] = R_BAD_OBJ; snprintf(j->reason, sizeof j->reason, "the target country %d is not another live country", tt); finish2(j); return; }
        j->obj[0] = (uint64_t)(uintptr_t)tc;
    }
    int32_t snd = -1;
    if (!sread(q + g_t.post.sender_src, &snd, 4) || snd < 0) { snprintf(j->reason, sizeof j->reason, "sender unreadable"); finish2(j); return; }
    /* the second object, by the spec's kind: an air base (transfer) or a strategic region (enable_mission) checked by
     * its exact vtable; a region given by id (no object: a region with no own base, or 0 = hold) looked up the way the
     * command's own check reads it; an army (attach) whose handle must resolve to it and which the game's own cast
     * must accept as a COrdersGroup */
    const char *op = ct->spec->op;
    uint64_t h2 = 0;
    int k2 = ct->spec->obj2;
    if (k2 == OBJ2_AIR_BASE || k2 == OBJ2_REGION) {
        int is_base = k2 == OBJ2_AIR_BASE;
        uint64_t want = (is_base ? c->vt_base : c->vt_region) + (uint64_t)g_slide, v2 = 0;
        if (!plausible(j->obj2) || !sq(j->obj2, &v2) || v2 != want) { for (int i = 0; i < j->n; i++) j->res[i] = R_BAD_OBJ2; snprintf(j->reason, sizeof j->reason, "obj2 is not a live %s", is_base ? "CAirBase" : "CStrategicRegion"); finish2(j); return; }
        if (is_base) {
            uint64_t lk = ct->lookup_fn + (uint64_t)g_slide;
            if (!sq(j->obj2 + c->cref_handle_off, &h2) || !code_ptr(lk) || (uint64_t)(uintptr_t)((resolve_fn2)(uintptr_t)lk)(&h2) != j->obj2) {
                for (int i = 0; i < j->n; i++) j->res[i] = R_BAD_OBJ2; snprintf(j->reason, sizeof j->reason, "the base's handle does not resolve to it"); finish2(j); return;
            }
        } else if (!sread(j->obj2 + c->region_id_off, &j->region_id, 4) || j->region_id < 0) {
            for (int i = 0; i < j->n; i++) j->res[i] = R_BAD_OBJ2; snprintf(j->reason, sizeof j->reason, "region id unreadable"); finish2(j); return;
        }
    } else if (k2 == OBJ2_REGION_ID) { /* by id: j->region_id was set from the request (0 = hold: no region) */
        if (j->region_id > 0) {
            int32_t cnt = 0; uint64_t arr = 0, reg = 0, v2 = 0; int32_t rid = -1;
            if (!c->regions_arr_off || !sread(gs + c->regions_cnt_off, &cnt, 4) || j->region_id >= cnt ||
                !sq(gs + c->regions_arr_off, &arr) || !plausible(arr) || !sq(arr + 8 * (uint64_t)j->region_id, &reg) ||
                !plausible(reg) || !sq(reg, &v2) || v2 != c->vt_region + (uint64_t)g_slide ||
                !sread(reg + c->region_id_off, &rid, 4) || rid != j->region_id) {
                for (int i = 0; i < j->n; i++) j->res[i] = R_BAD_OBJ2;
                snprintf(j->reason, sizeof j->reason, "region %d is not a live strategic region (%d regions)", j->region_id, cnt);
                finish2(j); return;
            }
        }
    } else if (k2 == OBJ2_ORDERS_GROUP) {
        typedef void *(*dyncast_fn)(const void *, const void *, const void *, long);
        static dyncast_fn dc;
        if (!dc) dc = (dyncast_fn)dlsym(RTLD_DEFAULT, "__dynamic_cast");
        uint64_t lk = ct->lookup_fn + (uint64_t)g_slide;
        if (!dc || !plausible(j->obj2) || !sq(j->obj2 + c->cref_handle_off, &h2) || !h2 || !code_ptr(lk) ||
            (uint64_t)(uintptr_t)((resolve_fn2)(uintptr_t)lk)(&h2) != j->obj2 ||
            (uint64_t)(uintptr_t)dc((void *)(uintptr_t)j->obj2, (void *)(uintptr_t)(c->ti_reference + (uint64_t)g_slide),
                                    (void *)(uintptr_t)(c->ti_orders_group + (uint64_t)g_slide), -1) != j->obj2) {
            for (int i = 0; i < j->n; i++) j->res[i] = R_BAD_OBJ2;
            snprintf(j->reason, sizeof j->reason, "obj2 is not a live army (COrdersGroup)"); finish2(j); return;
        }
    } else if (k2 == OBJ2_SAME_PTR) { /* engineer 79: exactly the first object's class (the idea a law replaces) */
        uint64_t v2 = 0;
        if (!ct->vt_obj || !plausible(j->obj2) || !sq(j->obj2, &v2) || v2 != ct->vt_obj + (uint64_t)g_slide || j->obj2 == j->obj[0]) {
            for (int i = 0; i < j->n; i++) j->res[i] = R_BAD_OBJ2;
            snprintf(j->reason, sizeof j->reason, "obj2 is not another live %s", ct->spec->obj_cast); finish2(j); return;
        }
    } else if (k2 == OBJ2_PTR_EXACT) { /* engineer 85: a raw pointer of exactly the named class (a doctrine folder template) */
        uint64_t v2 = 0;
        if (!ct->vt_obj2 || !plausible(j->obj2) || !sq(j->obj2, &v2) || v2 != ct->vt_obj2 + (uint64_t)g_slide) {
            for (int i = 0; i < j->n; i++) j->res[i] = R_BAD_OBJ2;
            snprintf(j->reason, sizeof j->reason, "obj2 is not a live %s", ct->spec->obj2_cast); finish2(j); return;
        }
    } else if (k2 == OBJ2_CAST) { /* engineer 75: a leader / an army group, as the type's own check casts it */
        uint64_t nr = 0, ref = j->obj2 + ct->hint2, lk = ct->lookup_fn + (uint64_t)g_slide;
        if (!g_dyncast) g_dyncast = (dyncast_fn)dlsym(RTLD_DEFAULT, "__dynamic_cast");
        if (!j->obj2) {
            if (!ct->spec->obj2_optional || !sq(c->null_ref_global + (uint64_t)g_slide, &nr)) {
                for (int i = 0; i < j->n; i++) j->res[i] = R_BAD_OBJ2;
                snprintf(j->reason, sizeof j->reason, "obj2 (a %s) is required", ct->spec->obj2_cast); finish2(j); return;
            }
            h2 = nr;
        } else if (!g_dyncast || !ct->ti2 || !plausible(j->obj2) || !sq(ref + c->cref_handle_off, &h2) || !h2 || !code_ptr(lk) ||
                   (uint64_t)(uintptr_t)((resolve_fn2)(uintptr_t)lk)(&h2) != ref ||
                   (uint64_t)(uintptr_t)g_dyncast((void *)(uintptr_t)ref, (void *)(uintptr_t)(c->ti_reference + (uint64_t)g_slide),
                                                  (void *)(uintptr_t)(ct->ti2 + (uint64_t)g_slide), -1) != j->obj2) {
            for (int i = 0; i < j->n; i++) j->res[i] = R_BAD_OBJ2;
            snprintf(j->reason, sizeof j->reason, "obj2 is not a live %s", ct->spec->obj2_cast); finish2(j); return;
        }
    }
    if (ct->spec->auth_kind == AUTH_DIPLO) { /* engineer 78: no object handles; the action is built and checked whole */
        uint64_t post2 = g_t.post.post + (uint64_t)g_slide;
        if (ct->spec->ctor == CTOR_DIPLO_LICENCE || ct->spec->ctor == CTOR_DIPLO_LENDLEASE) { /* engineer 132: every design checked as the action's own validity reads it (145: lend-lease's designs too) */
            const char *w = licence_variants(j, ct);
            if (w) { j->res[0] = R_BAD_OBJ; snprintf(j->reason, sizeof j->reason, "%s", w); finish2(j); return; }
        }
        if (ct->spec->ctor == CTOR_VOLUNTEER || ct->spec->ctor == CTOR_DIPLO_DIVLIST) { /* engineer 118: every division checked as the division commands check one */
            const char *w = orders2_divisions(j);
            if (w) { j->res[0] = R_BAD_OBJ; snprintf(j->reason, sizeof j->reason, "%s", w); finish2(j); return; }
        }
        const char *why = diplo_build(j, ct, gs, q, post2);
        if (why) { if (j->res[0] == R_NONE) j->res[0] = R_UNEXPECTED; snprintf(j->reason, sizeof j->reason, "%s", why); }
        finish2(j); return;
    }
    if (!strcmp(op, "units.new_army") || !strcmp(op, "units.army_group_new")) {
        const char *w = units_theatre(j);
        if (w) { for (int i = 0; i < j->n; i++) j->res[i] = R_BAD_OBJ2; snprintf(j->reason, sizeof j->reason, "%s", w); finish2(j); return; }
    }
    if (!strcmp(op, "training.create")) { /* engineer 82: the Train button's own check, can_train(deployment, body, 1, 0) */
        const training_facts *tf = &g_t.st2.train;
        uint64_t sl = (uint64_t)g_slide;
        if (!tf->ok || !code_ptr(tf->can_train + sl) || !country_lookup_ok(tf->country_of + sl)) {
            j->unexplained = 1; snprintf(j->reason, sizeof j->reason, "training facts are not game code"); finish2(j); return;
        }
        void *pc = country_for_tag((tf->country_of + sl), j->player_tag);
        uint64_t dep = 0;
        if (!pc || !sq((uint64_t)(uintptr_t)pc + tf->deploy_off, &dep) || !plausible(dep)) {
            j->unexplained = 1; snprintf(j->reason, sizeof j->reason, "the player's deployment status is unreadable"); finish2(j); return;
        }
        j->deploy = dep; /* the check itself runs per template after its round trip */
    }
    if (!strcmp(op, "construction.add")) { /* engineer 82: the template as the game's reference constructors read it */
        const construction_facts *bf = &g_t.st2.build;
        uint8_t real = 0; int32_t prov = 0, bid = 0; uint64_t vt = 0;
        const char *w = NULL;
        if (!bf->ok || !plausible(j->obj[0]) || !sq(j->obj[0], &vt) || vt != ct->vt_obj + (uint64_t)g_slide ||
            !sread(j->obj[0] + bf->tmpl_real_off, &real, 1) || !sread(j->obj[0] + bf->tmpl_prov_off, &prov, 4) ||
            !sread(j->obj[0] + bf->tmpl_id_off, &bid, 4))
            w = "the building template is not a live CBuildingTemplate";
        else if (!real) w = "the building template is not a real one (the game's reference constructors refuse it)";
        else if ((prov > 0) != (j->bld_kind == 1))
            w = prov > 0 ? "this building is placed on a province: name a province id" : "this building is placed in a state: name a state id";
        if (w) { for (int i = 0; i < j->n; i++) j->res[i] = R_BAD_OBJ2; snprintf(j->reason, sizeof j->reason, "%s", w); finish2(j); return; }
        j->bld_id = bid;
    }
    uint64_t fac = ct->factory + (uint64_t)g_slide, post = g_t.post.post + (uint64_t)g_slide, nullref = 0;
    if (!code_ptr(fac) || !code_ptr(post) || !sq(c->null_ref_global + (uint64_t)g_slide, &nullref)) { snprintf(j->reason, sizeof j->reason, "factory/post not game code"); j->unexplained = 1; finish2(j); return; }
    long long tp = 0;
    /* every object first: a live object of the command's class (the game's typed resolver gives it back) owned by the
     * player's country (the game's owner getter) */
    uint64_t hs[J2_MAX] = {0};
    int good = 0;
    for (int i = 0; i < j->n; i++) {
        if (!roundtrip(ct, j->obj[i], &hs[i])) { j->res[i] = R_BAD_OBJ; j->refused++; continue; }
        /* AUTH_TAG: the command names the player's own tag; whether the country may use the object is the game's check */
        if ((ct->spec->auth_kind == AUTH_HANDLE || ct->spec->auth_kind == AUTH_ACTION) &&
            (!owned_by(ct, j->obj[i], j->player_tag))) { j->res[i] = R_NOT_OWN; j->refused++; continue; }
        if (!strcmp(op, "training.create")) { /* engineer 82: a live own template: the Train button's can_train(deployment, body, 1, 0) */
            typedef unsigned char (*can_train_fn2)(void *, const void *, int32_t, int32_t);
            const training_facts *tf = &g_t.st2.train;
            if (!((can_train_fn2)(uintptr_t)(tf->can_train + (uint64_t)g_slide))((void *)(uintptr_t)j->deploy,
                                                                               (const void *)(uintptr_t)(j->obj[i] + tf->tmpl_body_off), 1, 0)) {
                j->res[i] = R_INVALID; j->refused++; continue;
            }
        }
        if (!strcmp(op, "picks.focus")) { /* bridge c9 slice 2: the start button's own rules first */
            const char *why = focus_pre(j, j->obj[i]);
            if (why) { j->res[i] = R_BAD_OBJ2; j->refused++; snprintf(j->reason, sizeof j->reason, "%s", why); continue; }
            if (j->fblock && j->flag == 0) { /* the button never posts here: a focus in progress or completed */
                j->res[i] = R_INVALID; j->refused++; focus_reason(j); continue;
            }
        }
        if (!strcmp(op, "units.transfer")) { /* the divisions (in an army or in none), then the order the UI would name */
            j->allow_free = 1;
            const char *why = orders2_divisions(j);
            int32_t oid = why ? 0 : units_transfer_order(j->obj[0]);
            if (!why && oid < 0) why = "the army's plan is unreadable";
            if (why) { j->res[i] = R_BAD_OBJ2; j->refused++; snprintf(j->reason, sizeof j->reason, "%s", why); continue; }
            j->order_id = oid; j->val[0] = oid;
        }
        if (ct->spec->auth_kind == AUTH_EVENT) {
            int unavailable = 0;
            const char *why = events_prep(j, gs, &unavailable);
            if (why) {
                j->res[i] = unavailable == 1 ? R_INVALID : unavailable == 2 ? R_NOT_OWN : R_BAD_OBJ2; j->refused++;
                if (why != j->reason) snprintf(j->reason, sizeof j->reason, "%s", why);
                continue;
            }
        }
        if (!strcmp(op, "navy.assign")) { /* engineer 85: the task forces, by the task force type's own resolver and owner */
            const char *why = navy_task_forces(j);
            if (why) { j->res[i] = R_BAD_OBJ2; j->refused++; snprintf(j->reason, sizeof j->reason, "%s", why); continue; }
        }
        if (!strcmp(ct->spec->family, "mio")) { /* engineer 84: the player's own organisation, the tree, the policy gate */
            int inv = 0;
            const char *why = mio_prep(j, i, &inv);
            if (why) { j->res[i] = inv ? R_INVALID : R_BAD_OBJ2; j->refused++; snprintf(j->reason, sizeof j->reason, "%s", why); continue; }
        }
        if (!strcmp(ct->spec->family, "holds")) { /* engineer 79: the area order and the state's place in it */
            const char *why = holds_prep(j, i);
            if (why) { j->res[i] = R_BAD_OBJ2; j->refused++; snprintf(j->reason, sizeof j->reason, "%s", why); continue; }
        }
        if (!strcmp(ct->spec->family, "orders") || !strcmp(ct->spec->family, "orders2")) {
            const char *why = orders_prep(j);
            if (!why && !strcmp(ct->spec->family, "orders2") && j->ndiv && strcmp(op, "orders2.spearhead")) why = orders2_divisions(j);
            if (!why && ct->spec->obj2 == OBJ2_FRONT) why = orders2_front(j);
            if (why) { j->res[i] = R_BAD_OBJ2; j->refused++; snprintf(j->reason, sizeof j->reason, "%s", why); continue; }
            /* the before-state of the read-back */
            const orders_facts *of = &g_t.st2.orders;
            sread(j->obj[i] + of->list_cnt[0], &j->before_top, 4);
            sread(j->obj[i] + of->list_cnt[1], &j->before_fallback, 4);
            j->nbefore_top_ids = orders_top_ids(of, sread, of->vt_order + (uint64_t)g_slide, j->obj[i], j->before_top_ids, 64);
            j->before_range[0] = j->before_range[1] = -1;
            if (j->order && !strcmp(op, "orders2.edit_root")) sread(j->order + g_t.st2.fronts.root_range_off, j->before_range, 16);
            j->before_path_ok = j->order && !strcmp(op, "orders.set_path") && path_hash(j->order, &j->before_pn, &j->before_phash);
        }
        good++;
    }
    /* one command for the whole group (merge) only when every object passed: a group is never posted in part */
    if (ct->spec->one_cmd && good != j->n) {
        for (int i = 0; i < j->n; i++) if (j->res[i] == R_NONE) { j->res[i] = R_SKIPPED; }
        snprintf(j->reason, sizeof j->reason, "a group command is posted whole or not at all");
        j->post_us = 0; finish2(j); return;
    }
    /* F92b (live J3): the field families' one-command rows too (typed_navair engagement, underway, auto_reinforce
     * posted an empty task force list, which the game's own check refuses) */
    if (cmd2_selection_array(ct->spec)) {
        /* engineer 85: the selection's handles (each passed its resolver and owner above) are the command's list
         * (engineer 144: the leaders of a commander ability the same way) */
        for (int i = 0; i < j->n; i++) j->divh[i] = hs[i];
        j->ndivh = j->n;
    }
    int ncmd = ct->spec->one_cmd ? 1 : j->n;
    for (int ci = 0; ci < ncmd; ci++) {
        int i = ci; /* the object this command is for (the first of the group for one_cmd) */
        if (!ct->spec->one_cmd && j->res[i] != R_NONE) continue;
        uint64_t h = hs[i];
        if (!strcmp(op, "production.add_factories")) sread(j->obj[i] + c->line_factories_off, &j->before[i], 4);
        char *cmd = (char *)((factory_fn)(uintptr_t)fac)();
        uint64_t cvp = 0; int32_t cs = 0;
        if (!cmd || !sq((uint64_t)(uintptr_t)cmd, &cvp) || cvp != ct->vtable + (uint64_t)g_slide || !sread((uint64_t)(uintptr_t)cmd + 0xc, &cs, 4) || cs != -1) {
            j->res[i] = R_UNEXPECTED; j->unexplained = 1; snprintf(j->reason, sizeof j->reason, "the factory built an unexpected object"); break;
        }
        int ok = 1;
        if (ct->spec->build == BUILD_FIELDS) {
            for (int k = 0; k < ct->spec->nf && ok; k++) { /* every field still holds the factory's default */
                const cmd_field *f = &ct->spec->f[k];
                uint64_t cur = 0;
                if (f->keep < 0) continue; /* engineer 85: the factory leaves it unwritten (the UI's constructor fills it) */
                if (f->kind == FK_REF || f->kind == FK_HANDLE) ok = sq((uint64_t)(uintptr_t)cmd + f->off, &cur) && cur == nullref;
                else if (f->kind == FK_I32 || f->kind == FK_TAG) { int32_t v = 1; ok = sread((uint64_t)(uintptr_t)cmd + f->off, &v, 4) && v == f->def; }
                else if (f->kind == FK_PTR || f->kind == FK_PTR2) ok = sq((uint64_t)(uintptr_t)cmd + f->off, &cur) && cur == 0;
                else if (f->kind == FK_I64) { int64_t v = 1; ok = sread((uint64_t)(uintptr_t)cmd + f->off, &v, 8) && v == (int64_t)f->def; }
                else if (f->kind == FK_U8) { uint8_t v = 9; ok = sread((uint64_t)(uintptr_t)cmd + f->off, &v, 1) && v == (uint8_t)f->def; }
                else if (f->kind == FK_REF_ARRAY || f->kind == FK_I32_ARRAY) ok = 1; /* checked empty by fill_array */
                else if (f->kind == FK_STR) { /* engineer 144: an empty libc++ std::string: its 24 bytes zero */
                    uint8_t b[24]; ok = sread((uint64_t)(uintptr_t)cmd + f->off, b, sizeof b);
                    for (size_t z = 0; ok && z < sizeof b; z++) ok = b[z] == 0;
                }
                else ok = 0;
            }
            if (ok) { /* fill: our own fresh command object, never game state */
                for (int k = 0; k < ct->spec->nf && ok; k++) {
                    const cmd_field *f = &ct->spec->f[k];
                    int64_t val = f->vi > 0 ? j->val[f->vi - 1] : j->val[i];
                    if (f->keep > 0) continue;
                    if (f->kind == FK_REF) *(uint64_t *)(cmd + f->off) = k == 0 ? h : h2;
                    else if (f->kind == FK_HANDLE) *(uint64_t *)(cmd + f->off) = j->hx;
                    else if (f->kind == FK_TAG) *(int32_t *)(cmd + f->off) = j->player_tag; /* picks: the player's own tag */
                    else if (f->kind == FK_PTR) *(uint64_t *)(cmd + f->off) = j->obj[i];    /* picks: the checked object */
                    else if (f->kind == FK_PTR2) *(uint64_t *)(cmd + f->off) = j->obj2;     /* engineer 85: the checked second object */
                    else if (f->kind == FK_I64) *(int64_t *)(cmd + f->off) = val;
                    else if (f->kind == FK_REF_ARRAY) ok = fill_array(cmd, f, j->divh, j->ndivh, 8);
                    else if (f->kind == FK_I32_ARRAY) ok = fill_array(cmd, f, j->provs, j->nprov, 4);
                    else if (f->kind == FK_STR) ok = put_string(cmd + f->off, j->wgkey);
                    else if (f->kind == FK_U8) *(uint8_t *)(cmd + f->off) = f->vi > 0 ? (uint8_t)val : (j->flag ? 1 : 0); /* orders.execute: 1 execute, 0 stop */
                    else *(int32_t *)(cmd + f->off) = (int32_t)val;
                }
                if (!ok) { /* a partly filled object: the game's own destructor frees what was allocated */
                    void **vt0 = *(void ***)cmd; ((delete_fn2)vt0[c->delete_slot / 8])(cmd);
                    j->res[i] = R_UNEXPECTED; j->unexplained = 1; snprintf(j->reason, sizeof j->reason, "an array field of the fresh command is not empty or its allocator is not game code");
                    break;
                }
            }
        } else { /* the UI's own constructor, on the fresh object whose containers are still empty */
            uint64_t data = 1; int32_t size = 1;
            if (ct->spec->ctor == CTOR_ADDLINE) /* no list: the variant's handle field still holds the empty handle */
                ok = sq((uint64_t)(uintptr_t)cmd + ct->spec->f[1].off, &data) && data == nullref;
            else if (ct->spec->ctor == CTOR_UNIT_PROVINCE) { /* engineer 105: the factory's default action: both arrays empty */
                uint64_t a = (uint64_t)(uintptr_t)cmd + ct->spec->auth_off, d1 = 1, d2 = 1; int32_t n1 = 1, n2 = 1;
                ok = sq(a + ct->act_path_off, &d1) && d1 == 0 && sread(a + ct->act_path_cnt_off, &n1, 4) && n1 == 0 &&
                     sq(a + ct->act_path2_off, &d2) && d2 == 0 &&
                     sread(a + ct->act_path2_off + (ct->act_path_cnt_off - ct->act_path_off), &n2, 4) && n2 == 0;
            } else if (ct->spec->ctor == CTOR_LEADER || ct->spec->ctor == CTOR_GROUP_NAME || ct->spec->ctor == CTOR_EVENT_OPTION ||
                     ct->spec->ctor == CTOR_RESEARCH || ct->spec->ctor == CTOR_IDEA_ADD || ct->spec->ctor == CTOR_IDEA_REPLACE ||
                     ct->spec->ctor == CTOR_CONSTRUCTION) {
                /* no list: every handle still empty */
                for (int k = 0; k < ct->spec->nf && ok; k++)
                    if (ct->spec->f[k].kind == FK_REF) ok = sq((uint64_t)(uintptr_t)cmd + ct->spec->f[k].off, &data) && data == nullref;
            } else if (gcmd_is_ctor(ct->spec->ctor)) { /* command-row constructors: what the factory leaves (g_module.inc g_fresh) */
                ok = g_fresh(ct, cmd);
            } else
                ok = sq((uint64_t)(uintptr_t)cmd + ct->spec->f[0].off, &data) && data == 0 &&
                     sread((uint64_t)(uintptr_t)cmd + ct->spec->f[0].count_off, &size, 4) && size == 0;
            uint64_t ctor = ct->ctor + (uint64_t)g_slide;
            void *obj = (void *)(uintptr_t)j->obj[i];
            if (ok && code_ptr(ctor)) {
                switch (ct->spec->ctor) {
                case CTOR_WING_I32_U8: ((ctor_wing_i32_u8)(uintptr_t)ctor)(cmd, obj, (int32_t)j->val[i], j->flag ? 1 : 0); break;
                case CTOR_WING_I32_NULL: ((ctor_wing_i32_ptr)(uintptr_t)ctor)(cmd, obj, j->region_id, NULL); break;
                case CTOR_OBJ: ((ctor_obj)(uintptr_t)ctor)(cmd, obj); break;
                case CTOR_TAGP_OBJ: ((ctor_tagp_obj)(uintptr_t)ctor)(cmd, &j->player_tag, obj); break;
                case CTOR_OBJ_OBJ2: ((ctor_obj_obj2)(uintptr_t)ctor)(cmd, obj, (void *)(uintptr_t)j->obj2); break;
                case CTOR_ADDLINE: ((ctor_addline)(uintptr_t)ctor)(cmd, &j->player_tag, obj, NULL, j->flag ? 1 : 0); break;
                case CTOR_ORDER_PATH: { /* the order found by id; 1 = the UI's own edit (the AI passes 0) */
                    pdx_iarray pa = {j->provs, j->nprov, j->nprov};
                    ((ctor_order_path)(uintptr_t)ctor)(cmd, (void *)(uintptr_t)j->order, &pa, 1); break;
                }
                case CTOR_NEW_FRONT: { /* group, provinces, parent, the divisions the UI hands over, no flags, the drawer */
                    pdx_iarray pa = {j->provs, j->nprov, j->nprov};
                    pdx_array da = {(void **)(uintptr_t)j->divs, j->ndiv, j->ndiv};
                    ((ctor_new_front)(uintptr_t)ctor)(cmd, obj, &pa, (void *)(uintptr_t)j->order, &da, 0, j->blitz, 0, (void *)(uintptr_t)j->drawer);
                    break;
                }
                case CTOR_DIVS_THEATRE: { /* the selected divisions, the first one's theatre, no theater group (the UI's call) */
                    pdx_array da = {(void **)(uintptr_t)j->divs, j->ndiv, j->ndiv};
                    ((ctor_divs_theatre)(uintptr_t)ctor)(cmd, &da, obj, NULL); break;
                }
                case CTOR_LEADER: ((ctor_leader)(uintptr_t)ctor)(cmd, (void *)(uintptr_t)j->obj2, obj, 0); break;
                case CTOR_IDEA_ADD: ((ctor_idea)(uintptr_t)ctor)(cmd, &j->player_tag, obj); break;
                case CTOR_IDEA_REPLACE: ((ctor_idea2)(uintptr_t)ctor)(cmd, &j->player_tag, (void *)(uintptr_t)j->obj2, obj); break;
                case CTOR_RESEARCH: /* engineer 79: the research view's call: own tag, the template, the slot, (0, 1, 0) */
                    ((ctor_research)(uintptr_t)ctor)(cmd, &j->player_tag, obj, (int32_t)j->val[0], 0, 1, 0); break;
                case CTOR_CONSTRUCTION: { /* engineer 82: the click's call: mode 2, own tag, the reference, count 1 */
                    uint8_t ref[24] = {0};
                    uint64_t rv = g_t.st2.build.ref_vt + (uint64_t)g_slide;
                    memcpy(ref, &rv, 8); memcpy(ref + 8, &j->bld_loc, 4); memcpy(ref + 12, &j->bld_id, 4); /* tag +0x10 stays 0 */
                    ((ctor_construction)(uintptr_t)ctor)(cmd, 2, &j->player_tag, ref, 1); break;
                }
                case CTOR_UNIT_PROVINCE: /* engineer 105: the right click's own call for a reachable province */
                    ((ctor_unit_province)(uintptr_t)ctor)(cmd, obj, (int32_t)j->val[i], 1, 2, 1, 0, 0, 0, 0); break;
                case CTOR_AREA_STATE: /* engineer 79: the map tool's click: group, order id (0 = new), the state, settings */
                    ((ctor_area_state)(uintptr_t)ctor)(cmd, obj, j->order_id, j->provs[i], j->hold_setting); break;
                case CTOR_EVENT_OPTION: /* the window's own fields, as its option click passes them */
                    ((ctor_event_option)(uintptr_t)ctor)(cmd, j->ev_id, (void *)(uintptr_t)j->ev_event,
                                                         (const int32_t *)(uintptr_t)(j->obj[i] + g_t.st2.events.win_country_off),
                                                         (const void *)(uintptr_t)(j->obj[i] + g_t.st2.events.win_scope_off), j->ev_option);
                    break;
                case CTOR_GROUP_NAME: { /* a libc++ std::string in its short form, on our stack; the constructor copies it */
                    uint8_t sso[24] = {0};
                    sso[0] = (uint8_t)(2 * j->nname); memcpy(sso + 1, j->name, (size_t)j->nname);
                    ((ctor_group_name)(uintptr_t)ctor)(cmd, obj, sso); break;
                }
                case CTOR_GROUPS_OBJ: { /* the armies (checked, in j->divs), the shared theatre */
                    pdx_array ga = {(void **)(uintptr_t)j->divs, j->ndiv, j->ndiv};
                    ((ctor_groups_obj)(uintptr_t)ctor)(cmd, &ga, obj); break;
                }
                case CTOR_GROUPS_OBJ_I32: {
                    pdx_array ga = {(void **)(uintptr_t)j->obj, j->n, j->n};
                    ((ctor_groups_obj_i32)(uintptr_t)ctor)(cmd, &ga, (void *)(uintptr_t)j->obj2, -1); break;
                }
                case CTOR_GROUPS: {
                    pdx_array ga = {(void **)(uintptr_t)j->obj, j->n, j->n};
                    ((ctor_array)(uintptr_t)ctor)(cmd, &ga); break;
                }
                case CTOR_ARRAY: {
                    pdx_array a = {(void **)(uintptr_t)j->obj, j->n, j->n}; /* the game's CPdxArray<T *> {data, capacity, size} */
                    ((ctor_array)(uintptr_t)ctor)(cmd, &a); break;
                }
                default:
                    if (!gcmd_is_ctor(ct->spec->ctor)) { ok = 0; break; }
                    { /* command-row constructors: a refusal of the request is a refusal, not an unexplained one */
                        int r = g_build(j, ct, cmd, obj, nullref);
                        if (r < 0) {
                            void **vt0 = *(void ***)cmd; ((delete_fn2)vt0[c->delete_slot / 8])(cmd);
                            j->res[i] = R_INVALID; j->refused++; cmd = NULL;
                        }
                        ok = r > 0;
                    }
                }
                if (!cmd) continue; /* command-row constructors: refused above, the object freed */
            } else ok = 0;
            if (ok && ct->spec->ctor == CTOR_ADDLINE) { /* tag = player, variant = this object's handle, no organisation, the flag */
                int32_t tg = 0; uint64_t hv = 0, ho = 0; uint8_t top = 9;
                ok = sq((uint64_t)(uintptr_t)cmd, &cvp) && cvp == ct->vtable + (uint64_t)g_slide &&
                     sread((uint64_t)(uintptr_t)cmd + 0x24, &tg, 4) && tg == j->player_tag &&
                     sq((uint64_t)(uintptr_t)cmd + ct->spec->f[1].off, &hv) && hv == h &&
                     sq((uint64_t)(uintptr_t)cmd + 0x30, &ho) && ho == nullref &&
                     sread((uint64_t)(uintptr_t)cmd + 0x38, &top, 1) && top == (j->flag ? 1 : 0);
                if (!ok) { j->res[i] = R_UNEXPECTED; j->unexplained = 1; snprintf(j->reason, sizeof j->reason, "the constructor built an unexpected payload"); break; }
            } else if (ok && (ct->spec->ctor == CTOR_ORDER_PATH || ct->spec->ctor == CTOR_NEW_FRONT)) {
                /* the group's handle, the order id, the provinces in order (and for a front: the divisions, no flags) */
                int nf = ct->spec->ctor == CTOR_NEW_FRONT;
                uint64_t hg = 0, pd = 0; int32_t pn = -1, idv = -1; uint8_t fl[3] = {9, 9, 9}, top = 9;
                ok = sq((uint64_t)(uintptr_t)cmd, &cvp) && cvp == ct->vtable + (uint64_t)g_slide &&
                     sq((uint64_t)(uintptr_t)cmd + ct->spec->f[1].off, &hg) && hg == h &&
                     sread((uint64_t)(uintptr_t)cmd + ct->spec->f[2].off, &idv, 4) && idv == j->order_id &&
                     sq((uint64_t)(uintptr_t)cmd + ct->spec->f[0].off, &pd) && sread((uint64_t)(uintptr_t)cmd + ct->spec->f[0].count_off, &pn, 4) &&
                     pn == j->nprov;
                for (int e = 0; ok && e < j->nprov; e++) { int32_t x = 0; ok = sread(pd + 4 * (uint64_t)e, &x, 4) && x == j->provs[e]; }
                if (ok && nf) {
                    uint64_t dd = 0; int32_t dn = -1;
                    ok = sq((uint64_t)(uintptr_t)cmd + ct->spec->f[3].off, &dd) && sread((uint64_t)(uintptr_t)cmd + ct->spec->f[3].count_off, &dn, 4) &&
                         dn == j->ndiv && sread((uint64_t)(uintptr_t)cmd + 0x6c, fl, 3) && !fl[0] && fl[1] == (j->blitz ? 1 : 0) && !fl[2];
                } else if (ok) ok = sread((uint64_t)(uintptr_t)cmd + 0x48, &top, 1) && top == 1;
                if (!ok) {
                    /* what differed, for the session notes (s45b, 27 Nov 2026: a new front was refused here) */
                    uint64_t dd2 = 0; int32_t dn2 = -1, pn2 = -1, id2 = -1; uint64_t hg2 = 0; uint8_t f2[3] = {9, 9, 9};
                    sq((uint64_t)(uintptr_t)cmd + ct->spec->f[1].off, &hg2); sread((uint64_t)(uintptr_t)cmd + ct->spec->f[2].off, &id2, 4);
                    sread((uint64_t)(uintptr_t)cmd + ct->spec->f[0].count_off, &pn2, 4);
                    if (nf) { sq((uint64_t)(uintptr_t)cmd + ct->spec->f[3].off, &dd2); sread((uint64_t)(uintptr_t)cmd + ct->spec->f[3].count_off, &dn2, 4); sread((uint64_t)(uintptr_t)cmd + 0x6c, f2, 3); }
                    j->res[i] = R_UNEXPECTED; j->unexplained = 1;
                    snprintf(j->reason, sizeof j->reason, "the constructor built an unexpected payload (group %s, id %d of %d, provinces %d of %d, divisions %d of %d, flags %u/%u/%u)",
                             hg2 == h ? "ok" : "differs", id2, j->order_id, pn2, j->nprov, dn2, j->ndiv, f2[0], f2[1], f2[2]);
                    break;
                }
            } else if (ok && ct->spec->ctor == CTOR_EVENT_OPTION) { /* engineer 76: id, event handle, country, option */
                const events_facts *e = &g_t.st2.events;
                int32_t a = 0, b = 0, d = -1; uint64_t hv = 0;
                ok = sq((uint64_t)(uintptr_t)cmd, &cvp) && cvp == ct->vtable + (uint64_t)g_slide &&
                     sread((uint64_t)(uintptr_t)cmd + e->cmd_id_off, &a, 4) && a == j->ev_id &&
                     sq((uint64_t)(uintptr_t)cmd + e->ev_handle_off, &hv) && hv == j->ev_handle &&
                     sread((uint64_t)(uintptr_t)cmd + e->cmd_country_off, &b, 4) && b == j->ev_country && /* FROM, as the click */
                     sread((uint64_t)(uintptr_t)cmd + e->cmd_option_off, &d, 4) && d == j->ev_option;
                if (!ok) { j->res[i] = R_UNEXPECTED; j->unexplained = 1; snprintf(j->reason, sizeof j->reason, "the constructor built an unexpected payload"); break; }
            } else if (ok && (ct->spec->ctor == CTOR_IDEA_ADD || ct->spec->ctor == CTOR_IDEA_REPLACE)) { /* engineer 79 */
                int32_t tg = 0; uint64_t a = 0, b = 0; int rep = ct->spec->ctor == CTOR_IDEA_REPLACE;
                ok = sq((uint64_t)(uintptr_t)cmd, &cvp) && cvp == ct->vtable + (uint64_t)g_slide &&
                     sread((uint64_t)(uintptr_t)cmd + 0x24, &tg, 4) && tg == j->player_tag &&
                     sq((uint64_t)(uintptr_t)cmd + 0x28, &a) && a == (rep ? j->obj2 : j->obj[i]) &&
                     (!rep || (sq((uint64_t)(uintptr_t)cmd + 0x30, &b) && b == j->obj[i]));
                if (!ok) { j->res[i] = R_UNEXPECTED; j->unexplained = 1; snprintf(j->reason, sizeof j->reason, "the constructor built an unexpected payload"); break; }
            } else if (ok && ct->spec->ctor == CTOR_CONSTRUCTION) { /* engineer 82: tag, the reference, count 1, mode 2 */
                int32_t tg = 0, loc = 0, bid = 0, rt = -1, cnt = 0; uint64_t rv = 0; uint8_t md = 9;
                ok = sq((uint64_t)(uintptr_t)cmd, &cvp) && cvp == ct->vtable + (uint64_t)g_slide &&
                     sread((uint64_t)(uintptr_t)cmd + 0x24, &tg, 4) && tg == j->player_tag &&
                     sq((uint64_t)(uintptr_t)cmd + 0x28, &rv) && rv == g_t.st2.build.ref_vt + (uint64_t)g_slide &&
                     sread((uint64_t)(uintptr_t)cmd + 0x30, &loc, 4) && loc == j->bld_loc &&
                     sread((uint64_t)(uintptr_t)cmd + 0x34, &bid, 4) && bid == j->bld_id &&
                     sread((uint64_t)(uintptr_t)cmd + 0x38, &rt, 4) && rt == 0 &&
                     sread((uint64_t)(uintptr_t)cmd + 0x40, &cnt, 4) && cnt == 1 &&
                     sread((uint64_t)(uintptr_t)cmd + 0x44, &md, 1) && md == 2;
                if (!ok) { j->res[i] = R_UNEXPECTED; j->unexplained = 1; snprintf(j->reason, sizeof j->reason, "the constructor built an unexpected payload"); break; }
            } else if (ok && ct->spec->ctor == CTOR_RESEARCH) { /* engineer 79: tag, template, slot, bytes 0/1/0 */
                int32_t tg = 0, sl = -1; uint64_t tp = 0; uint8_t b[3] = {9, 9, 9};
                ok = sq((uint64_t)(uintptr_t)cmd, &cvp) && cvp == ct->vtable + (uint64_t)g_slide &&
                     sread((uint64_t)(uintptr_t)cmd + 0x24, &tg, 4) && tg == j->player_tag &&
                     sq((uint64_t)(uintptr_t)cmd + 0x28, &tp) && tp == j->obj[i] &&
                     sread((uint64_t)(uintptr_t)cmd + 0x30, &sl, 4) && sl == (int32_t)j->val[0] &&
                     sread((uint64_t)(uintptr_t)cmd + 0x34, b, 3) && b[0] == 0 && b[1] == 1 && b[2] == 0;
                if (!ok) { j->res[i] = R_UNEXPECTED; j->unexplained = 1; snprintf(j->reason, sizeof j->reason, "the constructor built an unexpected payload"); break; }
            } else if (ok && ct->spec->ctor == CTOR_UNIT_PROVINCE) { /* engineer 105: the division's handle, one province, the bytes */
                uint64_t a = (uint64_t)(uintptr_t)cmd + ct->spec->auth_off, hv = 0, pd = 0;
                int32_t pn = -1, x = 0, kind = -1; uint8_t fl[6] = {9, 9, 9, 9, 9, 9}, last = 9;
                ok = sq((uint64_t)(uintptr_t)cmd, &cvp) && cvp == ct->vtable + (uint64_t)g_slide &&
                     sq(a + ct->act_handle_off, &hv) && hv == h &&
                     sq(a + ct->act_path_off, &pd) && sread(a + ct->act_path_cnt_off, &pn, 4) && pn == 1 &&
                     sread(pd, &x, 4) && x == (int32_t)j->val[i] &&
                     sread(a + ct->act_flag_off, fl, 6) && fl[0] == 1 && !fl[1] && !fl[2] && !fl[3] && !fl[4] && !fl[5] &&
                     sread(a + ct->act_flag_off + 8, &kind, 4) && kind == 2 && sread(a + ct->act_flag_off + 0xc, &last, 1) && last == 1;
                if (!ok) {
                    j->res[i] = R_UNEXPECTED; j->unexplained = 1;
                    snprintf(j->reason, sizeof j->reason, "the constructor built an unexpected payload (handle %s, path %d of 1 to %d, flags %u/%u/%u/%u/%u/%u, kind %d, byte %u)",
                             hv == h ? "ok" : "differs", pn, x, fl[0], fl[1], fl[2], fl[3], fl[4], fl[5], kind, last);
                    break;
                }
            } else if (ok && ct->spec->ctor == CTOR_AREA_STATE) { /* engineer 79: exactly one click's payload */
                uint64_t hg = 0, d = 0; int32_t oid = -1, cnt = -1, x = 0, st = -1; uint8_t b[2] = {9, 9};
                ok = sq((uint64_t)(uintptr_t)cmd, &cvp) && cvp == ct->vtable + (uint64_t)g_slide &&
                     sq((uint64_t)(uintptr_t)cmd + ct->spec->f[1].off, &hg) && hg == h &&
                     sread((uint64_t)(uintptr_t)cmd + ct->spec->f[2].off, &oid, 4) && oid == j->order_id &&
                     sq((uint64_t)(uintptr_t)cmd + ct->spec->f[0].off, &d) && sread((uint64_t)(uintptr_t)cmd + ct->spec->f[0].count_off, &cnt, 4) &&
                     cnt == 1 && sread(d, &x, 4) && x == j->provs[i] &&
                     sread((uint64_t)(uintptr_t)cmd + ct->spec->f[4].off, b, 2) && b[0] == 0 && b[1] == 1 &&
                     sread((uint64_t)(uintptr_t)cmd + ct->spec->f[3].off, &st, 4) && st == j->hold_setting;
                if (!ok) { j->res[i] = R_UNEXPECTED; j->unexplained = 1; snprintf(j->reason, sizeof j->reason, "the constructor built an unexpected payload"); break; }
            } else if (ok && gcmd_is_ctor(ct->spec->ctor)) { /* command-row constructors: g_build checked the payload itself */
            } else if (ok && ct->spec->ctor >= CTOR_DIVS_THEATRE) { /* engineer 75: army structure */
                int filtered = 0;
                const char *bad = sq((uint64_t)(uintptr_t)cmd, &cvp) && cvp == ct->vtable + (uint64_t)g_slide
                                      ? units_payload(j, cmd, h, h2, nullref, &filtered) : "vtable changed";
                if (bad) { j->res[i] = R_UNEXPECTED; j->unexplained = 1; snprintf(j->reason, sizeof j->reason, "the constructor built an unexpected payload: %s", bad); break; }
                if (filtered) { /* the game's own filter: refused like a failed check, nothing posted */
                    void **vt0 = *(void ***)cmd; ((delete_fn2)vt0[c->delete_slot / 8])(cmd);
                    j->res[i] = R_INVALID; j->refused++;
                    snprintf(j->reason, sizeof j->reason, "the game's own selection filter dropped %d division(s) (not movable now)", filtered);
                    continue;
                }
            } else if (ok) { /* what the game built must be exactly what was asked: the handles in order, then the second field */
                uint64_t d2 = 0; int32_t s2 = 0;
                int want_n = ct->spec->one_cmd ? j->n : 1;
                ok = sq((uint64_t)(uintptr_t)cmd, &cvp) && cvp == ct->vtable + (uint64_t)g_slide &&
                     sq((uint64_t)(uintptr_t)cmd + ct->spec->f[0].off, &d2) && sread((uint64_t)(uintptr_t)cmd + ct->spec->f[0].count_off, &s2, 4) &&
                     s2 == want_n;
                for (int e = 0; ok && e < want_n; e++) { uint64_t ee = 0; ok = sq(d2 + 8 * (uint64_t)e, &ee) && ee == hs[ct->spec->one_cmd ? e : i]; }
                if (ok && ct->spec->nf > 1) {
                    const cmd_field *f1 = &ct->spec->f[1];
                    int32_t v2 = 0; uint64_t r2 = 0;
                    switch (ct->spec->ctor) {
                    case CTOR_WING_I32_U8: ok = sread((uint64_t)(uintptr_t)cmd + f1->off, &v2, 4) && v2 == (int32_t)j->val[i]; break;
                    case CTOR_WING_I32_NULL: ok = sread((uint64_t)(uintptr_t)cmd + f1->off, &v2, 4) && v2 == j->region_id; break;
                    case CTOR_TAGP_OBJ: ok = sread((uint64_t)(uintptr_t)cmd + f1->off, &v2, 4) && v2 == j->player_tag; break;
                    case CTOR_OBJ_OBJ2: ok = sq((uint64_t)(uintptr_t)cmd + f1->off, &r2) && r2 == h2; break;
                    default: ok = 0;
                    }
                }
                if (!ok) { j->res[i] = R_UNEXPECTED; j->unexplained = 1; snprintf(j->reason, sizeof j->reason, "the constructor built an unexpected payload"); break; }
            }
        }
        if (!ok) { j->res[i] = R_UNEXPECTED; j->unexplained = 1; snprintf(j->reason, sizeof j->reason, "the factory's defaults differ from the scan"); break; }
        void **vt = *(void ***)cmd;
        unsigned char valid = ((valid_fn2)vt[c->valid_slot / 8])(cmd, 0); /* the game's own "can do" check, as the UI */
        if (valid && !strcmp(op, "decisions.take")) { /* the panel's filter the command's own check lacks (decisions.inc) */
            char dwhy[160];
            if (!dec_take_gate(j->obj[i], *(int32_t *)(cmd + ct->spec->f[0].off), dwhy, sizeof dwhy)) {
                valid = 0; if (!j->reason[0]) snprintf(j->reason, sizeof j->reason, "%s", dwhy);
            }
        }
        int first = ct->spec->one_cmd ? 0 : i, last = ct->spec->one_cmd ? j->n - 1 : i;
        if (!strcmp(op, "picks.focus")) { /* bridge c9 slice 2: the reason the game gives; a check posts nothing */
            focus_parts(j, j->obj[i], valid);
            if (!valid || j->fblock) focus_reason(j);
            if (j->flag == 2) {
                ((delete_fn2)vt[c->delete_slot / 8])(cmd);
                if (valid && !j->fblock) { j->res[i] = R_CAN_DO; j->checked++; } else { j->res[i] = R_INVALID; j->refused++; }
                continue;
            }
        }
        if (!valid) {
            ((delete_fn2)vt[c->delete_slot / 8])(cmd); for (int e = first; e <= last; e++) { j->res[e] = R_INVALID; j->refused++; }
            /* F92b: a refusal is named: whose check said no (the command class's own "can do", the UI's button test) */
            if (!j->reason[0]) snprintf(j->reason, sizeof j->reason, "the game's own check refused: %s \"can do\" (vtable +0x%x) returned false", ct->spec->cls, (unsigned)c->valid_slot);
            continue;
        }
        /* engineer 144: faction.goal check only (flag 2, live 141 S32): the game's own answer for each goal is the list's
         * "available"; the command is freed by its own destructor, nothing is posted */
        if (j->flag == 2 && (!strcmp(op, "faction.goal") || !strcmp(op, "decisions.take"))) {
            ((delete_fn2)vt[c->delete_slot / 8])(cmd);
            for (int e = first; e <= last; e++) { j->res[e] = R_CAN_DO; j->checked++; }
            continue;
        }
        long long t0 = mono_us();
        /* review 1210 S3-1: the channel answers not_run 0.5 s after the deadline: past it nothing more is posted */
        if (t0 > j->deadline_us) {
            ((delete_fn2)vt[c->delete_slot / 8])(cmd);
            for (int e = first; e <= last; e++) j->res[e] = R_SKIPPED;
            snprintf(j->reason, sizeof j->reason, "the job's deadline passed before a post: the rest was not posted");
            break;
        }
        unsigned char r = ((post_fn)(uintptr_t)post)((void *)(uintptr_t)q, cmd, 0); /* Post owns cmd from here */
        tp += mono_us() - t0;
        if (r) { for (int e = first; e <= last; e++) { j->res[e] = R_POSTED; j->posted++; } seq_note_post(&j->seq, &j->seq_date); }
        if (r && ct->spec->auth_kind == AUTH_EVENT) {
            /* engineer 142: the option click clears the window's gate byte right after its Post (the scan proved that
             * store at the click site); the window's next update then closes it. Same main-thread moment as the click.
             * bridge c9 (the research notes, Q2, route B): the game's own answering code makes this store in both places it
             * answers a window (the click 1.20 0x101a91d60 and the timeout answer in the update 0x101a94bb0, each right
             * after its Post); it fakes no result: executed is still read back from the pending record. Route A (call
             * the click handler itself) waits for a live bed (BED-events.md). */
            /* coordinator 9 (10 Dec, review 1210 S2-5): THE SINGLE EXCEPTION to "no store into game memory"
             * (docs/dev/BRIDGE_WRITE_EXCEPTION.md). Route A was read and is not safe from the module: the click
             * (1.20.1 0x101a91d60) takes (window, args) and reads args+8 as the clicked option BUTTON (its index +0x1c0,
             * its text +0x158 through 0x101a95120); the module has no proven way to find that GUI object. So the store
             * stays, bounded: (a) the window must still be the exact CEventWindow (its vtable) whose answer was just
             * posted, its gate byte still set; (b) only that byte, the one the click itself clears after its Post (a UI
             * flag, never game state); (c) tools/no_game_writes.py fails the build on any other store through a game
             * pointer. Unresolved facts fail closed (no store; the window's own update answers nothing more). */
            uint64_t wvt = 0; uint8_t gate = 0;
            uint64_t w = j->obj[i];
            if (g_t.st2.events.ok && g_t.st2.events.win_open_off && sq(w, &wvt) && wvt == g_t.st2.events.vt_window + (uint64_t)g_slide &&
                sread(w + g_t.st2.events.win_open_off, &gate, 1) && gate == 1) {
                *(volatile uint8_t *)(uintptr_t)(w + g_t.st2.events.win_open_off) = 0; /* GAME_UI_WRITE_EXCEPTION */
                j->ev_closed = 1;
            }
        }
        if (!r) { j->res[i] = R_DROPPED; j->unexplained = 1; snprintf(j->reason, sizeof j->reason, "Post dropped a command every check passed"); break; }
    }
    j->post_us = tp;
    finish2(j);
}

static int parse_list_u64(const char *s, uint64_t *out, int max) {
    int n = 0;
    while (*s && n < max) {
        char *e; unsigned long long v = strtoull(s, &e, 16);
        if (e == s) return -1;
        out[n++] = (uint64_t)v;
        if (*e == ',') e++; else if (*e) return -1;
        s = e;
    }
    return *s ? -1 : n;
}
static int parse_list_i64(const char *s, int64_t *out, int max) {
    int n = 0;
    while (*s && n < max) {
        char *e; long long v = strtoll(s, &e, 10);
        if (e == s) return -1;
        out[n++] = v;
        if (*e == ',') e++; else if (*e) return -1;
        s = e;
    }
    return *s ? -1 : n;
}

static int parse_list_i32(const char *s, int32_t *out, int max) {
    int n = 0;
    while (*s && n < max) {
        char *e; long v = strtol(s, &e, 10);
        if (e == s || v <= 0 || v > 1000000) return -1;
        out[n++] = (int32_t)v;
        if (*e == ',') e++; else if (*e) return -1;
        s = e;
    }
    return *s ? -1 : n;
}

/* bridge c9: the furthest stage one object of the request reached: the game's own check said no = constructed; yes
 * without a post (a check-only request, or Post dropped it) = accepted; Post took it = queued; the module's own
 * read-back saw the effect = executed. "verified" is the MCP side's own read-back (launch/macos/inproc.rs). */
static const char *stage2_stage(const job2_t *j, int executed) {
    int s = IPC_STAGE_NONE;
    for (int i = 0; i < j->n && i < J2_MAX; i++) {
        int r = j->res[i];
        int v = r == R_POSTED ? IPC_STAGE_QUEUED : (r == R_CAN_DO || r == R_DROPPED) ? IPC_STAGE_ACCEPTED :
                r == R_INVALID ? IPC_STAGE_CONSTRUCTED : IPC_STAGE_NONE;
        if (v > s) s = v;
    }
    if (s == IPC_STAGE_QUEUED && executed > 0) s = IPC_STAGE_EXECUTED;
    return IPC_STAGE_NAMES[s];
}

/* c10 seat H: a stage-2 request in three parts, so a batch (post_many) can prepare many, run them all in ONE main-thread
 * job (one frame: the game executes them together at its next command pump) and answer each: post2_prepare validates and
 * builds the job (NULL: `out` holds the refusal), run_job2 posts on the main thread, post2_finish reads back and answers. */
static job2_t *post2_prepare(const char *op, const char *objs, const char *vals, const char *obj2, const char *provs, const char *divs,
                             int64_t flag, long id, char *out, size_t n) {
    if (!g_policy.build_verified) { /* bridge c9: never reached through the channel's gate; kept so no caller can skip it */
        snprintf(out, n, "\"op\":\"%s\",\"result\":\"refused_by_policy\",\"stage\":\"none\",\"reason\":\"unsupported_build\"", op);
        return NULL;
    }
    const cmd_type *ct = stage2_find(&g_t.st2, op);
    if (!ct || !ct->ok) { snprintf(out, n, "\"op\":\"%s\",\"result\":\"refused\",\"stage\":\"none\",\"reason\":\"type not resolved on this build\"", op); logj("\"event\":\"post2\",\"id\":%ld,%s", id, out); return NULL; }
    job2_t *j = (job2_t *)calloc(1, sizeof *j);
    if (!j) return NULL;
    j->refs = 2; j->ct = ct; j->id = id; j->flag = flag;
    j->n = parse_list_u64(objs, j->obj, J2_MAX);
    int nv = vals && *vals ? parse_list_i64(vals, j->val, J2_VALS) : 0;
    const char *why = NULL;
    if (ct->spec->auth_kind == AUTH_DIPLO) {
        /* engineer 78 / 118 / 122: every diplomatic action, hand-written (diplomacy.*) or from the catalog (diplomacy2.*):
         * no object (objs = 0, the channel's one placeholder); vals = the receiving country's tag id (the shown country of
         * the diplomacy view); a division-list action (send / recall volunteers) also names the divisions (divs: hex
         * addresses, at most 64); flag 0 = post, 2 = check only (the action is built and the game's own "can do" asked,
         * then destroyed: nothing is posted; the answer of the view's Send button for the diplomacy read) */
        int wants_divs = ct->spec->ctor == CTOR_VOLUNTEER || ct->spec->ctor == CTOR_DIPLO_DIVLIST;
        /* engineer 125: justify also takes the war goal type's key as character codes after the tag (vals[1..], as a
         * rename passes its name) and, for a goal on states, their ids in provs (1..64) */
        int jus = ct->spec->ctor == CTOR_DIPLO_JUSTIFY;
        /* engineer 132: a licence request names the licensor's designs (divs: their CEquipmentVariant addresses, 1..16); a
         * call to arms / join the ally's war names the enemy after the receiver (vals: receiver tag id, enemy tag id) */
        int lic = ct->spec->ctor == CTOR_DIPLO_LICENCE, tgl = ct->spec->ctor == CTOR_DIPLO_TAGLIST;
        /* engineer 145: lend-lease names the designs to send (divs: CEquipmentVariant addresses, 1..16) and after the
         * receiver's tag id one pair per design (vals): the pool kind (0 units per period, 1 a share of production, 2
         * once) and the amount as a fixed point of 100000 (a share: 1% = 1000) */
        int ll = ct->spec->ctor == CTOR_DIPLO_LENDLEASE;
        if (lic || ll) wants_divs = 1;
        if (j->n != 1 || j->obj[0] != 0) why = "diplomacy ops name no object: objs = 0 (vals: the receiving country's tag id)";
        else if (tgl && (nv != 2 || j->val[0] < 1 || j->val[0] > 100000 || j->val[1] < 1 || j->val[1] > 100000 || j->val[0] == j->val[1]))
            why = "vals: the receiving country's tag id, then the enemy's tag id (another country)";
        else if (ll && (nv < 3 || nv > 33 || (nv - 1) % 2 || j->val[0] < 1 || j->val[0] > 100000))
            why = "vals: the receiving country's tag id, then per design its pool kind (0, 1, 2) and amount (fixed point of 100000)";
        else if (!jus && !tgl && !ll && (nv != 1 || j->val[0] < 1 || j->val[0] > 100000)) why = "vals: the receiving country's tag id";
        else if (jus && (nv < 2 || nv - 1 >= (int)sizeof j->wgkey || j->val[0] < 1 || j->val[0] > 100000))
            why = "vals: the receiving country's tag id, then the war goal type's key as character codes (1..63)";
        /* builder 271: flag 4 (post with the "Send Air Volunteers" box ticked, builder 241) is a send's flag too; refused
         * here before, every air send of pr6a/pr6b stopped at this line and no legion left */
        else if ((flag != 0 && flag != 2 && flag != 3 && !(flag == 4 && !strcmp(op, "diplomacy.send_volunteers"))) || (obj2 && *obj2) ||
                 (!jus && provs && *provs))
            why = "diplomacy ops take flag 0 (post), 2 (check only) or 3 (check and the acceptance), send_volunteers also 4 (post asking air volunteers), and no obj2 or provs";
        else if (flag == 3 && !g_t.st2.diplo.accept_ok) why = "the acceptance function was not found on this build";
        else if (!wants_divs && divs && *divs) why = "this diplomatic action takes no divs";
        else if (lic && ((j->ndiv = parse_list_u64(divs ? divs : "", j->divs, 16)) < 1)) why = "divs: 1 to 16 comma-separated design (CEquipmentVariant) addresses of the licensor";
        else if (ll && ((j->ndiv = parse_list_u64(divs ? divs : "", j->divs, 16)) < 1 || 1 + 2 * j->ndiv != nv))
            why = "divs: 1 to 16 comma-separated design (CEquipmentVariant) addresses, one kind and amount pair each in vals";
        else if (!lic && !ll && wants_divs && ((j->ndiv = parse_list_u64(divs ? divs : "", j->divs, 64)) < 1)) why = "divs: 1 to 64 comma-separated division addresses";
        for (int a = 0; !why && ll && a < j->ndiv; a++) {
            int64_t kind = j->val[1 + 2 * a], amt = j->val[2 + 2 * a];
            if (kind < 0 || kind > 2) why = "a lend-lease pool kind is 0 (units per period), 1 (a share of production) or 2 (once)";
            else if (amt < 1 || amt > (kind == 1 ? 100000 : (int64_t)100000 * 1000000)) why = "a lend-lease amount is out of range";
        }
        for (int a = 0; !why && a < j->ndiv; a++) for (int b = a + 1; b < j->ndiv; b++) if (j->divs[a] == j->divs[b]) why = "a division is listed twice";
        if (!why && jus) {
            for (int k = 1; k < nv && !why; k++) {
                int64_t ch = j->val[k];
                if (!((ch >= 'a' && ch <= 'z') || (ch >= 'A' && ch <= 'Z') || (ch >= '0' && ch <= '9') || ch == '_')) why = "the war goal key is letters, digits and _ only";
                else j->wgkey[k - 1] = (char)ch;
            }
            j->wgkey[nv - 1] = 0;
            if (!why && provs && *provs && ((j->nprov = parse_list_i32(provs, j->provs, 64)) < 1)) why = "provs: 1 to 64 state ids";
            for (int a = 0; !why && a < j->nprov; a++) if (j->provs[a] < 1 || j->provs[a] > 100000) why = "a state id is outside 1..100000";
            nv = 1; /* the tag only stays in vals[0] */
        }
        if (!why && tgl) nv = 1; /* the receiver stays in vals[0], the enemy in vals[1] */
        if (!why) { j->n = 1; j->obj[0] = 0; if (wants_divs && !lic) j->allow_free = 1; }
        if (why) { snprintf(out, n, "\"op\":\"%s\",\"result\":\"refused_by_policy\",\"stage\":\"none\",\"reason\":\"%s\"", op, why); free(j); logj("\"event\":\"post2\",\"id\":%ld,%s", id, out); return NULL; }
        nv = 0; /* consumed */
    } else if (j->n < 1) why = "objs: comma-separated hex addresses";
    else if (!strcmp(op, "production.add_factories")) {
        if (nv != j->n) why = "vals: one factory delta per line";
        else for (int i = 0; i < j->n; i++) if (j->val[i] == 0 || j->val[i] < -150 || j->val[i] > 150) why = "a delta is 0 or outside -150..150";
    } else if (!strcmp(op, "air.set_mission")) {
        if (nv != 1 || j->val[0] <= 0 || j->val[0] > 0x40000000 || (j->val[0] & (j->val[0] - 1))) why = "vals: one mission mask with exactly one bit";
        else { for (int i = 1; i < j->n; i++) j->val[i] = j->val[0]; if (flag != 0 && flag != 1) why = "flag: 1 enable, 0 disable"; }
    } else if (!strcmp(op, "production2.priority")) {
        if (nv != j->n) why = "vals: one target place per line (0 = top)";
        else for (int i = 0; i < j->n; i++) if (j->val[i] < 0 || j->val[i] > 2047) why = "a place is outside 0..2047";
    } else if (!strcmp(op, "production2.add_line")) {
        if (nv) why = "add_line takes no vals (flag 1 = at the top)";
        else if (flag != 0 && flag != 1) why = "flag: 1 at the top, 0 at the bottom";
    } else if (!strcmp(op, "airwing.split")) {
        if (nv != j->n) why = "vals: one aircraft count per wing (the aircraft that leave for the new wing)";
        else for (int i = 0; i < j->n; i++) if (j->val[i] < 1 || j->val[i] > 1000) why = "an aircraft count is outside 1..1000";
    } else if (!strcmp(op, "airwing.region")) {
        /* a region by id (no own base there) or 0 = hold: the UI's region click and its Hold button post this command */
        if (nv != 1 || j->val[0] < 0 || j->val[0] > 100000) why = "vals: one strategic region id (0 = hold)";
        else { j->region_id = (int32_t)j->val[0]; for (int i = 1; i < j->n; i++) j->val[i] = j->val[0]; }
    } else if (!strncmp(op, "orders.", 7)) {
        /* battle plans: ONE orders group, vals = the order id (orders.execute: 0 = the whole plan), flag = execute 1 /
         * stop 0 (orders.execute only), provs = the province ids in drawing order (set_path, new_front), obj2 = the
         * drawing group (new_front, optional) */
        int wants_provs = !strcmp(op, "orders.set_path") || !strcmp(op, "orders.new_front");
        if (j->n != 1) why = "orders: exactly one orders group per request";
        else if (nv != 1 || j->val[0] < (strcmp(op, "orders.execute") ? 1 : 0) || j->val[0] > 100000000) why = "vals: one order id";
        else if (strcmp(op, "orders.execute") && flag) why = "flag is for orders.execute only (1 execute, 0 stop)";
        else if (flag != 0 && flag != 1) why = "flag: 1 execute, 0 stop";
        else if (wants_provs && (j->nprov = parse_list_i32(provs ? provs : "", j->provs, J2_PROVS)) < 1)
            why = "provs: 1 to 1024 comma-separated province ids in drawing order";
        else if (!wants_provs && provs && *provs) why = "this op takes no provs";
        else {
            j->order_id = (int32_t)j->val[0];
            for (int a = 0; !why && a < j->nprov; a++) for (int b = a + 1; b < j->nprov; b++) if (j->provs[a] == j->provs[b]) why = "a province is listed twice";
        }
        if (!why && obj2 && *obj2) {
            uint64_t o2[1];
            if (strcmp(op, "orders.new_front")) why = "obj2 is for orders.new_front only (the drawing group)";
            else if (parse_list_u64(obj2, o2, 1) != 1) why = "obj2: one hex address"; else j->obj2 = o2[0];
        }
    } else if (!strncmp(op, "orders2.", 8)) {
        /* engineer 74: the rest of the battle plan. ONE orders group. vals by op:
         *   new_root: section id, from, to (0..100000), split (0/1); obj2 = the CFront; divs = the divisions to assign
         *   assign: order id; divs (1..)      unassign: 0, 1 (ungroup, parents: the plan bar's flags); divs (1..)
         *   fallback: no vals; provs (the line, drawing order); divs (0..)
         *   edit_root: order id, from, to     invasion_target / paradrop_target: order id, province id
         *   paradrop_source (engineer 106): order id (0 = a new paradrop order), the departure province id; divs (1.. with
         *   order 0: the paratroopers the new order takes)
         *   invasion_source (F93): order id (0 = a new naval invasion order), the departure province id, use a port
         *   (0/1); divs (1.. with order 0: the divisions the invasion takes, by id, no box selection)
         *   spearhead: parent order id; provs (as orders.new_front; the parent's free divisions are handed over) */
        int64_t lim_hi = 100000;
        int want = !strcmp(op, "orders2.new_root") ? 4 : (!strcmp(op, "orders2.edit_root") || !strcmp(op, "orders2.invasion_source")) ? 3 :
                   (!strcmp(op, "orders2.invasion_target") || !strcmp(op, "orders2.paradrop_target") ||
                    !strcmp(op, "orders2.paradrop_source") || !strcmp(op, "orders2.unassign")) ? 2 :
                   (!strcmp(op, "orders2.assign") || !strcmp(op, "orders2.spearhead")) ? 1 : 0;
        int wants_provs = !strcmp(op, "orders2.fallback") || !strcmp(op, "orders2.spearhead");
        int wants_divs = !strcmp(op, "orders2.assign") || !strcmp(op, "orders2.unassign");
        int source = !strcmp(op, "orders2.paradrop_source") || !strcmp(op, "orders2.invasion_source");
        int invasion = !strcmp(op, "orders2.invasion_source");
        int may_divs = wants_divs || !strcmp(op, "orders2.new_root") || !strcmp(op, "orders2.fallback") || source;
        if (j->n != 1) why = "orders2: exactly one orders group per request";
        else if (nv != want) why = "vals: the wrong number of values for this op";
        else if (flag) why = "orders2 ops take no flag";
        else if (!strcmp(op, "orders2.unassign") && (j->val[0] != 0 || j->val[1] != 1))
            why = "unassign vals: 0,1 (the plan bar's flags: off the orders, still in the army; the army group's orders too)";
        else if (want >= 1 && strcmp(op, "orders2.new_root") && strcmp(op, "orders2.unassign") && (j->val[0] < (source ? 0 : 1) || j->val[0] > 100000000))
            why = source ? "vals[0]: an order id (0 = a new order)" : "vals[0]: an order id";
        else if (!strcmp(op, "orders2.new_root") && (j->val[0] < 0 || j->val[0] > 100000000 || j->val[1] < 0 || j->val[1] > lim_hi ||
                                                    j->val[2] < 0 || j->val[2] > lim_hi || j->val[1] >= j->val[2] || (j->val[3] != 0 && j->val[3] != 1)))
            why = "new_root vals: section id, from < to within 0..100000, split 0/1";
        else if (!strcmp(op, "orders2.edit_root") && (j->val[1] < 0 || j->val[1] > lim_hi || j->val[2] < 0 || j->val[2] > lim_hi || j->val[1] >= j->val[2]))
            why = "edit_root vals: order id, from < to within 0..100000";
        else if ((want == 2 || invasion) && strcmp(op, "orders2.unassign") && (j->val[1] < 1 || j->val[1] > 1000000)) why = "vals[1]: a province id";
        else if (invasion && j->val[2] != 0 && j->val[2] != 1) why = "vals[2]: use a port, 0 or 1";
        else if (wants_provs && (j->nprov = parse_list_i32(provs ? provs : "", j->provs, J2_PROVS)) < 1)
            why = "provs: 1 to 1024 comma-separated province ids in drawing order";
        else if (!wants_provs && provs && *provs) why = "this op takes no provs";
        else if (divs && *divs && !may_divs) why = "this op takes no divs";
        else if (may_divs && divs && *divs && (j->ndiv = parse_list_u64(divs, j->divs, J2_DIVS)) < 1) why = "divs: comma-separated hex division addresses";
        else if (wants_divs && j->ndiv < 1) why = "divs: at least one division";
        else if (source && j->val[0] == 0 && j->ndiv < 1) why = "divs: a new order needs its divisions";
        else if (source && j->val[0] != 0 && j->ndiv) why = "divs: only a new order (order 0) takes divisions";
        else {
            j->order_id = want >= 1 && strcmp(op, "orders2.new_root") && strcmp(op, "orders2.unassign") ? (int32_t)j->val[0] : 0;
            j->blitz = !strcmp(op, "orders2.spearhead");
            for (int a = 0; !why && a < j->nprov; a++) for (int b = a + 1; b < j->nprov; b++) if (j->provs[a] == j->provs[b]) why = "a province is listed twice";
        }
        if (!why && obj2 && *obj2 && strcmp(op, "orders2.new_root")) why = "obj2 is for orders2.new_root only (the CFront)";
        if (!why && !strcmp(op, "orders2.new_root")) { uint64_t o2[1]; if (parse_list_u64(obj2 ? obj2 : "", o2, 1) != 1) why = "obj2: the CFront's hex address"; else j->obj2 = o2[0]; }
    } else if (!strncmp(op, "units.", 6)) {
        /* engineer 75: army structure. objs / divs / vals / obj2 by op:
         *   new_army: objs = the first division (whose theatre the UI reads), divs = all divisions (the first = objs)
         *   transfer: objs = the target army, divs = the divisions (1..512)
         *   leader: objs = the army / army group, obj2 = the leader (absent = unassign)
         *   rename: objs = the army / army group, vals = the new name's character codes (1..22, printable ASCII)
         *   army_group_new: objs = the armies (2..32); to_army_group: objs = armies, obj2 = the army group;
         *   from_army_group: objs = armies; delete_group: objs = groups (one command each) */
        int is = 0;
        if (provs && *provs) why = "units ops take no provs";
        else if (flag) why = "units ops take no flag";
        else if (!strcmp(op, "units.new_army") || !strcmp(op, "units.transfer")) {
            is = 1;
            if (j->n != 1) why = "exactly one object (the first division / the target army)";
            else if (nv) why = "this op takes no vals";
            else if ((j->ndiv = parse_list_u64(divs ? divs : "", j->divs, J2_DIVS)) < 1) why = "divs: 1 to 512 comma-separated division addresses";
            else if (!strcmp(op, "units.new_army") && j->divs[0] != j->obj[0]) why = "new_army: objs names the first of divs";
            for (int a = 0; !why && a < j->ndiv; a++) for (int b = a + 1; b < j->ndiv; b++) if (j->divs[a] == j->divs[b]) why = "a division is listed twice";
        } else if (!strcmp(op, "units.leader")) {
            is = 1;
            if (j->n != 1 || nv) why = "leader: one army or army group, no vals";
        } else if (!strcmp(op, "units.rename")) {
            is = 1;
            if (j->n != 1) why = "rename: one army or army group";
            else if (nv < 1 || nv > 22) why = "vals: the new name's 1..22 character codes";
            else for (int k = 0; k < nv; k++) {
                /* engineer 144: the game keeps names as UTF-8 (a general's "Günther" reads back so): printable ASCII
                 * or the bytes of well-formed UTF-8 ("Armee Süd"; g141b sent it 5 times by mouse and failed) */
                int64_t b = j->val[k];
                if (b < 32 || b == 127 || b > 0xf4 || b == '"' || b == '\\') { why = "a name byte outside printable ASCII and UTF-8"; break; }
                if (b >= 0x80) {
                    int more = b >= 0xf0 ? 3 : b >= 0xe0 ? 2 : b >= 0xc2 ? 1 : -1;
                    if (more < 0 || k + more >= nv) { why = "a name that is not well-formed UTF-8"; break; }
                    for (int m = 1; m <= more; m++) if ((j->val[k + m] & 0xc0) != 0x80 || j->val[k + m] > 0xbf) { more = -1; break; }
                    if (more < 0) { why = "a name that is not well-formed UTF-8"; break; }
                    for (int m = 0; m <= more; m++) j->name[k + m] = (char)j->val[k + m];
                    k += more;
                    continue;
                }
                j->name[k] = (char)b;
            }
            j->nname = nv;
        } else if (!strcmp(op, "units.army_group_new")) {
            is = 1;
            if (j->n < 2 || nv) why = "army_group_new: 2..32 armies, no vals";
            else { for (int k = 0; k < j->n; k++) j->divs[k] = j->obj[k]; j->ndiv = j->n; } /* the job resolves the theatre */
        } else if (!strcmp(op, "units.to_army_group") || !strcmp(op, "units.from_army_group") || !strcmp(op, "units.delete_group")) {
            is = 1;
            if (nv) why = "this op takes no vals";
        }
        if (!is && !why) why = "unknown units op";
        if (!why && divs && *divs && strcmp(op, "units.new_army") && strcmp(op, "units.transfer")) why = "this op takes no divs";
        if (!why && obj2 && *obj2) {
            uint64_t o2[1];
            if (strcmp(op, "units.leader") && strcmp(op, "units.to_army_group")) why = "obj2 is for units.leader / units.to_army_group";
            else if (parse_list_u64(obj2, o2, 1) != 1) why = "obj2: one hex address"; else j->obj2 = o2[0];
        }
        if (!why && !strcmp(op, "units.to_army_group") && !j->obj2) why = "obj2: the army group";
        /* the before-state the module's own read-back compares (a leader: the group's commander field; an army group op:
         * each army's parent group) */
        if (!why && !strcmp(op, "units.leader") && g_t.st2.army.ok && g_t.st2.army.grp_leader_off)
            j->lead_read = sq(j->obj[0] + g_t.st2.army.grp_leader_off, &j->lead_before);
        if (!why && (!strcmp(op, "units.army_group_new") || !strcmp(op, "units.to_army_group") || !strcmp(op, "units.from_army_group")) &&
            g_t.st2.common.ok && g_t.st2.common.group_parent_ptr_off) {
            /* the army's army group is the field AssignToArmyGroup's own execution compares and the transfer rule walks
             * (common group_parent_ptr_off, +0x1b0 on 1.20.2); the orders group constructor's parent argument (fronts
             * group_parent_off, +0x40) is not it: every army-group post read "not changed" with it */
            j->par_read = 1;
            for (int k = 0; k < j->n && k < J2_DIVS; k++) if (!sq(j->obj[k] + g_t.st2.common.group_parent_ptr_off, &j->grp_before[k])) j->par_read = 0;
        }
    } else if (!strncmp(op, "politics.", 9)) {
        /* engineer 79: objs = ONE idea (exact CIdea); replace: obj2 = the slot's current idea (same class) */
        int rep = !strcmp(op, "politics.replace");
        if (j->n != 1) why = "politics: exactly one idea";
        else if (nv || flag || (provs && *provs) || (divs && *divs)) why = "politics ops take no vals, flag, provs or divs";
        else if (!rep && obj2 && *obj2) why = "politics.add takes no obj2";
        else if (rep) { uint64_t o2[1]; if (parse_list_u64(obj2 ? obj2 : "", o2, 1) != 1) why = "obj2: the current idea's hex address"; else j->obj2 = o2[0]; }
    } else if (!strncmp(op, "research.", 9)) {
        /* engineer 79: objs = ONE technology template (exact class); vals = the research slot (0..31: the game's own check
         * reads the country's slot count) */
        if (j->n != 1) why = "research.start: exactly one technology";
        else if (nv != 1 || j->val[0] < 0 || j->val[0] > 31) why = "vals: one research slot index (0..31)";
        else if (flag || (obj2 && *obj2) || (provs && *provs) || (divs && *divs)) why = "research.start takes no flag, obj2, provs or divs";
    } else if (!strncmp(op, "training.", 9)) {
        /* engineer 82: training (the deployment view).
         *   create:    objs = own division templates (1..8, exact CReferencedDivisionTemplate); no vals
         *   series:    objs = own training queues; vals = the series amount each (0 = forever .. 1000)
         *   add_lines: objs = ONE own training queue; vals = the lines to add (1..24: Shift-clicks of at most 5 each)
         *   location:  objs = own training queues (1..32); vals = ONE province id (1..65535) for all
         *   deploy, remove: objs = own training queues (1..32); no vals */
        if (flag || (obj2 && *obj2) || (provs && *provs) || (divs && *divs)) why = "training ops take no flag, obj2, provs or divs";
        else if (!strcmp(op, "training.create")) { if (j->n > 8) why = "training.create: 1..8 templates"; else if (nv) why = "training.create takes no vals"; }
        else if (!strcmp(op, "training.series")) {
            if (nv != j->n) why = "vals: the series amount for each queue";
            else for (int k = 0; k < j->n; k++) if (j->val[k] < 0 || j->val[k] > 1000) why = "series amount outside 0..1000";
        } else if (!strcmp(op, "training.add_lines")) {
            if (j->n != 1) why = "training.add_lines: exactly one queue";
            else if (nv != 1 || j->val[0] < 1 || j->val[0] > 24) why = "vals: the lines to add (1..24)";
            else {
                uint64_t q = j->obj[0]; int64_t left = j->val[0]; int k = 0;
                for (; left > 0 && k < 5; k++) { j->obj[k] = q; j->val[k] = left > 5 ? 5 : left; left -= j->val[k]; }
                j->n = k;
            }
        } else if (!strcmp(op, "training.location")) {
            if (nv != 1 || j->val[0] < 1 || j->val[0] > 65535) why = "vals: one province id (1..65535)";
        } else if (!strcmp(op, "training.deploy") || !strcmp(op, "training.remove")) { if (nv) why = "this op takes no vals"; }
        else why = "unknown training op";
        nv = 0;
    } else if (!strncmp(op, "construction.", 13)) {
        /* engineer 82: construction.
         *   add:    objs = ONE building template (exact CBuildingTemplate); vals = the location id, its kind (0 a state id, 1 a
         *           province id: the module checks it against the template as the game's reference constructors decide),
         *           the clicks (1..10: one command each, count 1)
         *   remove: objs = own construction lines (1..32); vals = the levels each loses (1..1000: the line's own amount
         *           takes the whole line)
         *   move:   objs = ONE own construction line; vals = the new index (0..2047), the "placed by hand" byte (0/1) */
        if (flag || (obj2 && *obj2) || (provs && *provs) || (divs && *divs)) why = "construction ops take no flag, obj2, provs or divs";
        else if (!strcmp(op, "construction.add")) {
            if (j->n != 1) why = "construction.add: exactly one building template";
            else if (nv != 3 || j->val[0] < 1 || j->val[0] > 1000000 || (j->val[1] != 0 && j->val[1] != 1) || j->val[2] < 1 || j->val[2] > 10)
                why = "vals: the location id, its kind (0 state, 1 province), the clicks (1..10)";
            else {
                uint64_t t0 = j->obj[0];
                j->bld_loc = (int32_t)j->val[0]; j->bld_kind = (int32_t)j->val[1];
                j->n = (int)j->val[2];
                for (int k = 0; k < j->n; k++) j->obj[k] = t0; /* one click each, the same building */
            }
        } else if (!strcmp(op, "construction.remove")) {
            if (nv != j->n) why = "vals: the levels each line loses";
            else for (int k = 0; k < j->n; k++) if (j->val[k] < 1 || j->val[k] > 1000) why = "levels outside 1..1000";
        } else if (!strcmp(op, "construction.move")) {
            if (j->n != 1) why = "construction.move: exactly one line";
            else if (nv != 2 || j->val[0] < 0 || j->val[0] > 2047 || (j->val[1] != 0 && j->val[1] != 1)) why = "vals: the new index (0..2047), the placed-by-hand byte (0/1)";
        } else why = "unknown construction op";
        nv = 0;
    } else if (!strncmp(op, "holds.", 6)) {
        /* engineer 79: an area-defence order, one map click per state. objs = ONE army (or army group); vals = the area
         * order's id (0 = a new area-defence order: exactly one state, its first click) then the state ids (one command
         * each, in order). The states are the MCP's own-controlled reads; the module checks the army, the order and that
         * no state is in the order already (the click toggles) */
        if (j->n != 1) why = "holds.area_defense: exactly one army";
        else if (nv < 2 || nv > 9) why = "vals: the area order's id (0 = new) then 1..8 state ids";
        else if (j->val[0] < 0 || j->val[0] > 100000000) why = "vals[0]: an area order's id or 0 (a new order)";
        else if (j->val[0] == 0 && nv != 2) why = "a new area order takes exactly one state (its first click): add the others to its id";
        else if (flag || (obj2 && *obj2) || (provs && *provs) || (divs && *divs)) why = "holds ops take no flag, obj2, provs or divs";
        else {
            uint64_t g = j->obj[0];
            j->order_id = (int32_t)j->val[0];
            j->nprov = nv - 1;
            for (int k = 0; k < j->nprov && !why; k++) {
                if (j->val[k + 1] < 1 || j->val[k + 1] > 100000) why = "a state id is outside 1..100000";
                j->provs[k] = (int32_t)j->val[k + 1];
                for (int e = 0; e < k && !why; e++) if (j->provs[e] == j->provs[k]) why = "a state is listed twice (a second click would remove it)";
            }
            j->n = j->nprov; /* one command per state, each for the same army */
            for (int k = 0; k < j->n; k++) j->obj[k] = g;
        }
    } else if (!strncmp(op, "mio.", 4)) {
        /* engineer 84: the organisations.
         *   queue_trait / unlock_trait: objs = ONE own organisation; vals = the trait's token (from the mios read)
         *   policy:      objs = ONE own organisation; vals = the policy item's token (the attached policy's own item detaches)
         *   line:        objs = own equipment production lines (1..32); obj2 = ONE own organisation, or none (produce without) */
        if (flag || (provs && *provs) || (divs && *divs)) why = "mio ops take no flag, provs or divs";
        else if (!strcmp(op, "mio.line")) {
            uint64_t o2[1];
            if (nv) why = "mio.line takes no vals";
            else if (obj2 && *obj2 && parse_list_u64(obj2, o2, 1) != 1) why = "obj2: one hex address (an own organisation) or none";
            else j->obj2 = obj2 && *obj2 ? o2[0] : 0;
        } else if (!strcmp(op, "mio.queue_trait") || !strcmp(op, "mio.unlock_trait") || !strcmp(op, "mio.policy")) {
            if (j->n != 1) why = "exactly one organisation";
            else if (obj2 && *obj2) why = "this op takes no obj2";
            else if (nv != 1 || j->val[0] <= 0 || j->val[0] > 0x7fffffff) why = "vals: one token from the organisations read";
        } else why = "unknown mio op";
        nv = 0;
    } else if (!strncmp(op, "navy.", 5)) {
        /* engineer 85: task forces and fleets, as the navy view posts them.
         *   mission:       objs = own task forces (1..32, ONE command, the mission bar's selection); vals = the mission
         *                  code of a mission button (0 hold, 1 patrol, 2 strike force, 3 convoy raiding, 4 convoy escort,
         *                  9 invasion support; 8 = the reserve: no button; 5/6 mines and 7 training: refused, see below)
         *   merge:         objs = own task forces (2..32, ONE command: the toolbar's merge of the selection)
         *   add_region / remove_region: objs = ONE own fleet; vals = the strategic region id
         *   leader:        objs = ONE own fleet; obj2 = the admiral (CNavyLeader) or none (unassign)
         *   assign:        objs = ONE own fleet (the receiving card); divs = own task forces (1..32) */
        uint64_t o2[1];
        if (flag || (provs && *provs)) why = "navy ops take no flag or provs";
        else if (divs && *divs && strcmp(op, "navy.assign")) why = "only navy.assign takes divs (the task forces)";
        else if (obj2 && *obj2 && strcmp(op, "navy.leader")) why = "only navy.leader takes obj2 (the admiral)";
        else if (!strcmp(op, "navy.mission")) {
            if (nv != 1 || j->val[0] < 0 || j->val[0] > 9 || j->val[0] == 8) why = "vals: one mission code of a mission button (0..7, 9)";
            /* the mine buttons are enabled by technology, a UI rule the command's own "can do" (code <= 9) does not
             * repeat: the module never posts them (FAIR: only what the UI offers); the mouse path serves them */
            else if (j->val[0] == 5 || j->val[0] == 6) why = "mine missions stay on the mouse path (their button's technology rule is the UI's)";
            /* training: the button sets +0x44 under a game-state setting (1.20 0x101dc9a48: gamestate +0x4d0, its slot
             * 0x30) the module does not read: the mouse path serves it */
            else if (j->val[0] == 7) why = "training stays on the mouse path (the button's +0x44 depends on a game setting)";
            else for (int i = 1; i < j->n; i++) j->val[i] = j->val[0];
        } else if (!strcmp(op, "navy.merge")) {
            if (nv) why = "navy.merge takes no vals";
            else if (j->n < 2) why = "a merge takes at least two task forces";
        } else if (!strcmp(op, "navy.add_region") || !strcmp(op, "navy.remove_region")) {
            if (j->n != 1) why = "exactly one fleet";
            else if (nv != 1 || j->val[0] < 1 || j->val[0] > 100000) why = "vals: one strategic region id";
            else if (!strcmp(op, "navy.remove_region")) { j->provs[0] = (int32_t)j->val[0]; j->nprov = 1; }
        } else if (!strcmp(op, "navy.leader")) {
            if (j->n != 1) why = "exactly one fleet";
            else if (nv) why = "navy.leader takes no vals";
            else if (obj2 && *obj2 && parse_list_u64(obj2, o2, 1) != 1) why = "obj2: one hex address (an own admiral) or none";
            else j->obj2 = obj2 && *obj2 ? o2[0] : 0;
        } else if (!strcmp(op, "navy.assign")) {
            if (j->n != 1) why = "exactly one receiving fleet";
            else if (nv) why = "navy.assign takes no vals";
            else if ((j->ndiv = parse_list_u64(divs ? divs : "", j->divs, J2_MAX)) < 1) why = "divs: 1..32 comma-separated hex task force addresses";
            else for (int a = 0; !why && a < j->ndiv; a++) for (int b = a + 1; b < j->ndiv; b++) if (j->divs[a] == j->divs[b]) why = "a task force is listed twice";
        } else why = "unknown navy op";
        nv = 0;
    } else if (!strncmp(op, "raids.", 6)) {
        /* engineer 118: a prepared raid's Launch / Cancel: objs = the own raid instances (NRaids::CRaidInstance, its handle
         * resolves to it and the owner is the player; the game's own "can do" decides), one command each. No read gives a
         * raid instance's address yet: off until S23-RAID */
        /* seat T (10 Dec): risk / auto_launch / auto_complete take ONE value for every named instance: the risk level
         * (0..2, the planning view's three steps), the auto-launch option (0..4, the game's own check refuses >= 5),
         * auto-complete 0/1 */
        int risk = !strcmp(op, "raids.risk"), al = !strcmp(op, "raids.auto_launch"), ac = !strcmp(op, "raids.auto_complete");
        if (flag || (obj2 && *obj2) || (provs && *provs) || (divs && *divs)) why = "raids ops take no flag, obj2, provs or divs";
        else if (!risk && !al && !ac && nv) why = "raids.execute / raids.cancel take no vals";
        else if ((risk || al || ac) && nv != 1) why = "vals: exactly one value for every named raid";
        else if (risk && (j->val[0] < 0 || j->val[0] > 2)) why = "vals: the risk level 0..2";
        else if (al && (j->val[0] < 0 || j->val[0] > 4)) why = "vals: the auto-launch option 0..4";
        else if (ac && (j->val[0] < 0 || j->val[0] > 1)) why = "vals: auto-complete 0 or 1";
        else if (strcmp(op, "raids.execute") && strcmp(op, "raids.cancel") && !risk && !al && !ac) why = "unknown raids op";
        nv = 0;
    } else if (!strcmp(op, "promote.leader")) {
        /* engineer 131 / 149: a general promoted to field marshal (CPromoteUnitLeaderCommand; family `promote`, split
         * from `leader` on 29 Nov): objs = ONE own unit leader; nothing else; the game's own can-promote decides (a
         * general, not yet a field marshal, command power for the cost) */
        if (j->n != 1) why = "exactly one leader";
        else if (nv || flag || (obj2 && *obj2) || (provs && *provs) || (divs && *divs)) why = "promote.leader takes no vals, flag, obj2, provs or divs";
    } else if (!strncmp(op, "leader.", 7)) {
        /* engineer 127: a general's assignable trait, the trait tree's own command (CLearnTraitCommand).
         *   learn_trait: objs = ONE own unit leader (CUnitLeader, the auth object); vals = the trait's key as character
         *                codes (1..32, as justify passes its war goal key); the trait comes from the game's own leader
         *                trait database by that key and must be exactly a CUnitLeaderTrait; the game's own "can do"
         *                decides the rest (not owned yet, prerequisites, slots, command power) */
        {
            if (strcmp(op, "leader.learn_trait")) why = "unknown leader op";
            else if (j->n != 1) why = "exactly one leader";
            else if (flag || (obj2 && *obj2) || (provs && *provs) || (divs && *divs)) why = "leader.learn_trait takes no flag, obj2, provs or divs";
            else if (nv < 1 || nv >= (int)sizeof j->wgkey) why = "vals: the trait's key as character codes (1..63)";
            for (int k = 0; !why && k < nv; k++) {
                int64_t ch = j->val[k];
                if (!((ch >= 'a' && ch <= 'z') || (ch >= 'A' && ch <= 'Z') || (ch >= '0' && ch <= '9') || ch == '_')) why = "the trait key is letters, digits and _ only";
                else j->wgkey[k] = (char)ch;
            }
            if (!why) {
                j->wgkey[nv] = 0;
                j->obj2 = db_item_by_key(g_t.st2.trait_got, g_t.st2.trait_arr_off, g_t.st2.trait_cnt_off, g_t.st2.trait_tok_off, j->wgkey);
                if (!j->obj2) why = "no unit-leader trait of that key in the game's trait database";
            }
        }
        nv = 0;
    } else if (!strncmp(op, "faction.", 8)) {
        /* engineer 131: the faction leader's own choices.
         *   goal:      objs = 0 (one placeholder); vals = the goal's key as character codes (1..63, as justify passes its war
         *              goal key); the goal comes from the game's own faction goal database by that key and must be exactly
         *              a CFactionGoal; a free slot of its category only (no replaced goal); the game's own "can do"
         *              decides the rest (a faction, the goal available for it, the slot, the initiative)
         *   spymaster: objs = 0 (one placeholder); nothing else: the module takes the player's own country (the command
         *              carries only the tag); the game's own "can do" decides (a faction whose spymaster slot is empty) */
        int goal = !strcmp(op, "faction.goal");
        if (!goal && strcmp(op, "faction.spymaster")) why = "unknown faction op";
        else if (j->n != 1 || j->obj[0] != 0) why = "faction ops name no object: objs = 0";
        else if ((flag && !(goal && flag == 2)) || (obj2 && *obj2) || (provs && *provs) || (divs && *divs))
            why = "faction ops take no obj2, provs or divs, and no flag but 2 on faction.goal (check only)";
        else if (!goal && nv) why = "faction.spymaster takes no vals";
        else if (goal && (nv < 1 || nv >= (int)sizeof j->wgkey)) why = "vals: the goal's key as character codes (1..63)";
        for (int k = 0; goal && !why && k < nv; k++) {
            int64_t ch = j->val[k];
            if (!((ch >= 'a' && ch <= 'z') || (ch >= 'A' && ch <= 'Z') || (ch >= '0' && ch <= '9') || ch == '_')) why = "the goal key is letters, digits and _ only";
            else j->wgkey[k] = (char)ch;
        }
        if (goal && !why) {
            j->wgkey[nv] = 0;
            j->obj[0] = hashdb_item_by_key(&g_t.st2, j->wgkey);
            if (!j->obj[0]) why = "no faction goal of that key in the game's goal database";
        }
        nv = 0;
    } else if (!strncmp(op, "decrypt.", 8)) {
        /* engineer 133: the agency's cipher work.
         *   start:    objs = 0 (one placeholder); vals = the target country's tag id, then 1 (start) or 0 (stop)
         *   activate: objs = 0; vals = the target country's tag id
         * The module takes the target country itself (main thread); the game's own "can do" decides the rest (a valid
         * target not decrypted yet / being decrypted; a broken cipher whose bonus is not active) */
        int act = !strcmp(op, "decrypt.activate");
        if (!act && strcmp(op, "decrypt.start")) why = "unknown decrypt op";
        else if (j->n != 1 || j->obj[0] != 0) why = "decrypt ops name no object: objs = 0 (vals: the target's tag id)";
        else if (flag || (obj2 && *obj2) || (provs && *provs) || (divs && *divs)) why = "decrypt ops take no flag, obj2, provs or divs";
        else if (act ? nv != 1 : nv != 2) why = act ? "vals: the target country's tag id" : "vals: the target country's tag id, then 1 (start) or 0 (stop)";
        else if (j->val[0] < 1 || j->val[0] > 100000) why = "the target's tag id is outside 1..100000";
        else if (!act && j->val[1] != 0 && j->val[1] != 1) why = "start is 1, stop is 0";
    } else if (!strncmp(op, "cfocus.", 7)) {
        /* engineer 133: the continuous focus.
         *   set:  objs = 0 (one placeholder); vals = the focus's name as character codes (1..63); the focus comes from the
         *         game's own continuous focus database by that name and must be exactly a CContinuousNationalFocus; the
         *         game's own "can do" decides the rest (the palette unlocked, the focus allowed and available)
         *   drop: objs = 0; nothing else: the module takes the player's own country (the command carries only the tag) */
        int set = !strcmp(op, "cfocus.set");
        if (!set && strcmp(op, "cfocus.drop")) why = "unknown cfocus op";
        else if (j->n != 1 || j->obj[0] != 0) why = "cfocus ops name no object: objs = 0";
        else if (flag || (obj2 && *obj2) || (provs && *provs) || (divs && *divs)) why = "cfocus ops take no flag, obj2, provs or divs";
        else if (!set && nv) why = "cfocus.drop takes no vals";
        else if (set && (nv < 1 || nv >= (int)sizeof j->wgkey)) why = "vals: the focus's name as character codes (1..63)";
        for (int k = 0; set && !why && k < nv; k++) {
            int64_t ch = j->val[k];
            if (!((ch >= 'a' && ch <= 'z') || (ch >= 'A' && ch <= 'Z') || (ch >= '0' && ch <= '9') || ch == '_')) why = "the focus name is letters, digits and _ only";
            else j->wgkey[k] = (char)ch;
        }
        if (set && !why) {
            j->wgkey[nv] = 0;
            j->obj[0] = cfocus_by_key(&g_t.st2, j->wgkey);
            if (!j->obj[0]) why = "no continuous focus of that name in the game's continuous focus database";
        }
        nv = 0;
    } else if (!strncmp(op, "occupation.", 11)) {
        /* engineer 144: the occupation law of one occupied state. objs = 0 (one placeholder: the module takes the player's
         * own country, the command carries its tag); vals = the state id, then the law's key as character codes (1..63;
         * keys pass 22 characters, so the command's std::string takes the long form); the game's own "can do" decides
         * the rest (the state controlled by us or an ally, its occupation record, the law in the game's database) */
        if (strcmp(op, "occupation.state_law")) why = "unknown occupation op";
        else if (j->n != 1 || j->obj[0] != 0) why = "occupation ops name no object: objs = 0";
        else if (flag || (obj2 && *obj2) || (provs && *provs) || (divs && *divs)) why = "occupation ops take no flag, obj2, provs or divs";
        else if (nv < 2 || nv - 1 >= (int)sizeof j->wgkey) why = "vals: the state id, then the law's key as character codes (1..63)";
        else if (j->val[0] < 1 || j->val[0] > 100000) why = "the state id is outside 1..100000";
        for (int k = 1; !why && k < nv; k++) {
            int64_t ch = j->val[k];
            if (!((ch >= 'a' && ch <= 'z') || (ch >= 'A' && ch <= 'Z') || (ch >= '0' && ch <= '9') || ch == '_')) why = "the law key is letters, digits and _ only";
            else j->wgkey[k - 1] = (char)ch;
        }
        if (!why) j->wgkey[nv - 1] = 0;
        nv = 1;
    } else if (!strncmp(op, "railway.", 8)) {
        /* engineer 159: a railway along a province path (the construction view's railway tool).
         *   build: objs = 0 (one placeholder: the module takes the player's own country, the command carries its tag);
         *          vals = the target level (1..100: the MCP caps it at the game's NSupply.MAX_RAILWAY_LEVEL as the tool
         *          does); provs = the path, 2..1024 distinct province ids, one end a railway node; the game's own "can
         *          do" decides the rest (the node end, every province one the player may build in, each step to a
         *          neighbour) and empties nothing: a refused path is not posted */
        if (strcmp(op, "railway.build")) why = "unknown railway op";
        else if (j->n != 1 || j->obj[0] != 0) why = "railway ops name no object: objs = 0";
        else if (flag || (obj2 && *obj2) || (divs && *divs)) why = "railway.build takes no flag, obj2 or divs";
        else if (nv != 1 || j->val[0] < 1 || j->val[0] > 100) why = "vals: the target level (1..100)";
        else if ((j->nprov = parse_list_i32(provs ? provs : "", j->provs, J2_PROVS)) < 2)
            why = "provs: 2 to 1024 comma-separated province ids, the path in order";
        for (int a = 0; !why && a < j->nprov; a++) {
            if (j->provs[a] < 1 || j->provs[a] > 100000) why = "a province id is outside 1..100000";
            for (int b = a + 1; !why && b < j->nprov; b++) if (j->provs[a] == j->provs[b]) why = "a province is listed twice";
        }
    } else if (!strncmp(op, "ability.", 8)) {
        /* engineer 144: a commander ability. objs = own leaders (generals or field marshals, 1..32, ONE command: the
         * army card's selection); vals = the ability's key as character codes (1..63; the command's std::string takes the
         * long form past 22). Each leader passes its resolver and owner; the game's own "can do" decides the rest. */
        if (strcmp(op, "ability.trigger")) why = "unknown ability op";
        else if (j->n < 1) why = "ability: 1..32 own leaders";
        else if (flag || (obj2 && *obj2) || (provs && *provs) || (divs && *divs)) why = "ability takes no flag, obj2, provs or divs";
        else if (nv < 1 || nv >= (int)sizeof j->wgkey) why = "vals: the ability key as character codes (1..63)";
        for (int k = 0; !why && k < nv; k++) {
            int64_t ch = j->val[k];
            if (!((ch >= 'a' && ch <= 'z') || (ch >= 'A' && ch <= 'Z') || (ch >= '0' && ch <= '9') || ch == '_')) why = "the ability key is letters, digits and _ only";
            else j->wgkey[k] = (char)ch;
        }
        if (!why) j->wgkey[nv] = 0;
        nv = 0;
    } else if (!strncmp(op, "exercise.", 9)) {
        /* engineer 136: the exercise of own orders groups (armies or army groups; 1..32, one command each); vals = start
         * 1 / stop 0, then stop at the training maximum 1 / 0 (stop: 0). The game's own check decides the rest. */
        if (strcmp(op, "exercise.set")) why = "unknown exercise op";
        else if (j->n < 1) why = "exercise: 1..32 own armies or army groups";
        else if (nv != 2 || (j->val[0] != 0 && j->val[0] != 1) || (j->val[1] != 0 && j->val[1] != 1)) why = "vals: start 1 / stop 0, then stop at the maximum 1 / 0";
        else if (j->val[0] == 0 && j->val[1] != 0) why = "a stop takes stop at the maximum 0";
        else if (flag || (obj2 && *obj2) || (provs && *provs) || (divs && *divs)) why = "exercise takes no flag, obj2, provs or divs";
        nv = 0;
    } else if (!strncmp(op, "faction2.", 9)) {
        /* engineer 136: the faction's intelligence slots and joint research.
         *   intel_slot:       objs = 0 (one placeholder); vals = the slot (0 spymaster, 1 head of cryptology, 2 head of
         *                     counter intelligence, 3 head of operations; below the slot count the game's getter reads), then
         *                     the advisor's character key as character codes (1..63); the module takes that political
         *                     advisor from the player's own advisors (main thread); the game's own "can do" decides the rest
         *                     (a faction, the slot free or ours, the faction initiative)
         *   program:          objs = ONE own facility (NProject::CProgram); nothing else
         *   attach_scientist: objs = ONE own scientist (CCharacter); obj2 = a facility of the faction's joint research */
        int is = !strcmp(op, "faction2.intel_slot"), pg = !strcmp(op, "faction2.program"), as = !strcmp(op, "faction2.attach_scientist");
        if (!is && !pg && !as) why = "unknown faction2 op";
        else if (flag || (provs && *provs) || (divs && *divs)) why = "faction2 ops take no flag, provs or divs";
        else if (is && (j->n != 1 || j->obj[0] != 0)) why = "faction2.intel_slot names no object: objs = 0";
        else if (is && (obj2 && *obj2)) why = "faction2.intel_slot takes no obj2";
        else if (is && (nv < 2 || nv > (int)sizeof j->wgkey)) why = "vals: the slot, then the advisor's character key as character codes (1..63)";
        else if (is && (j->val[0] < 0 || (int64_t)j->val[0] >= (int64_t)g_t.st2.f2_nslots)) why = "the slot is outside the game's slot count";
        else if (!is && j->n != 1) why = "faction2: exactly one object";
        else if (!is && nv) why = "this op takes no vals";
        else if (pg && obj2 && *obj2) why = "faction2.program takes no obj2";
        else if (as) { uint64_t o2[1]; if (parse_list_u64(obj2 ? obj2 : "", o2, 1) != 1) why = "obj2: one hex address (the facility)"; else j->obj2 = o2[0]; }
        for (int k = 1; is && !why && k < nv; k++) {
            int64_t ch = j->val[k];
            if (!((ch >= 'a' && ch <= 'z') || (ch >= 'A' && ch <= 'Z') || (ch >= '0' && ch <= '9') || ch == '_')) why = "the character key is letters, digits and _ only";
            else j->wgkey[k - 1] = (char)ch;
        }
        if (is && !why) j->wgkey[nv - 1] = 0;
    } else if (!strncmp(op, "navyhq.", 7)) {
        /* engineer 102: a naval headquarters' admiral, as the game's own command (its AI and two UI sites build it).
         *   admiral: objs = ONE own admiral (CUnitLeader, the auth object); obj2 = the headquarters building item
         *            (CCustomizableBuildingItem). No read gives a headquarters' address yet: off until S20-NAVYHQ */
        uint64_t o2[1];
        if (strcmp(op, "navyhq.admiral")) why = "unknown navyhq op";
        else if (j->n != 1) why = "exactly one admiral";
        else if (nv || flag || (provs && *provs) || (divs && *divs)) why = "navyhq.admiral takes no vals, flag, provs or divs";
        else if (parse_list_u64(obj2 ? obj2 : "", o2, 1) != 1) why = "obj2: one hex address (the headquarters)";
        else j->obj2 = o2[0];
    } else if (!strncmp(op, "projects.", 9)) {
        /* engineer 85: the experimental facilities tab.
         *   start:    objs = ONE own facility (NProject::CProgram); obj2 = the project (NProject::CProject)
         *   stop:     objs = ONE own project
         *   attach:   objs = ONE own facility; obj2 = the scientist (CCharacter); the flag is the UI's 1
         *   unattach: objs = ONE own scientist (CCharacter); obj2 = the facility */
        int stop = !strcmp(op, "projects.stop");
        if (j->n != 1) why = "projects: exactly one object";
        else if (nv || flag || (provs && *provs) || (divs && *divs)) why = "projects ops take no vals, flag, provs or divs";
        else if (stop && obj2 && *obj2) why = "projects.stop takes no obj2";
        else if (!stop) { uint64_t o2[1]; if (parse_list_u64(obj2 ? obj2 : "", o2, 1) != 1) why = "obj2: one hex address"; else j->obj2 = o2[0]; }
        if (!why && !strcmp(op, "projects.attach")) j->flag = 1;
    } else if (!strncmp(op, "doctrine.", 9)) {
        /* engineer 85: the officer corps view's doctrine picks.
         *   grand: objs = ONE grand doctrine template (exact class); no vals, no obj2
         *   sub:   objs = ONE subdoctrine template (exact class); obj2 = the folder template (exact class); vals = the
         *          track's place in the folder's grand doctrine (0..31: the game's own check reads the track count) */
        int sub = !strcmp(op, "doctrine.sub");
        if (j->n != 1) why = "doctrine: exactly one doctrine";
        else if (flag || (provs && *provs) || (divs && *divs)) why = "doctrine ops take no flag, provs or divs";
        else if (!sub && (nv || (obj2 && *obj2))) why = "doctrine.grand takes no vals or obj2";
        else if (sub && (nv != 1 || j->val[0] < 0 || j->val[0] > 31)) why = "vals: the track's place (0..31)";
        else if (sub) { uint64_t o2[1]; if (parse_list_u64(obj2 ? obj2 : "", o2, 1) != 1) why = "obj2: the folder template's hex address"; else j->obj2 = o2[0]; }
    } else if (!strncmp(op, "picks.", 6)) {
        /* engineer 75: the player's own picks. focus: objs = ONE CNationalFocus of the own tree (exact vtable; the game's
         * own "can start" with the player's country decides) */
        if (nv) why = "this op takes no vals";
        else if (j->n != 1) why = "picks.focus: exactly one focus";
        else if (obj2 && *obj2) why = "this op takes no obj2";
        else if (flag != 0 && flag != 2) why = "picks.focus takes flag 0 (post) or 2 (check only: the game's answer and reason, nothing posted)";
    } else if (!strncmp(op, "decisions.", 10)) {
        /* engineer 76: objs = ONE CDecision (exact vtable; the game's own "can do" with the player's country decides) */
        if (nv) why = "this op takes no vals";
        else if (j->n != 1) why = "decisions.take: exactly one decision";
        else if ((flag != 0 && flag != 2) || (obj2 && *obj2) || (provs && *provs))
            why = "decisions.take takes flag 0 (post) or 2 (check only: the game's own \"can do\", nothing posted), no obj2 or provs";
    } else if (!strncmp(op, "move.", 5)) {
        /* engineer 105: a division's move order, as the right click on a province posts it (CMoveCommand, one per division).
         *   division: objs = own divisions (1..32, each a live CUnit); vals = ONE province id (1..100000) for all of them.
         * The game's own "can do" decides whether the province is a legal destination now (refused = deleted, never posted) */
        if (flag || (obj2 && *obj2) || (provs && *provs) || (divs && *divs)) why = "move ops take no flag, obj2, provs or divs";
        else if (strcmp(op, "move.division")) why = "unknown move op";
        else if (nv != 1 || j->val[0] < 1 || j->val[0] > 100000) why = "vals: one province id (1..100000)";
        else for (int k = 1; k < j->n; k++) j->val[k] = j->val[0];
        nv = 0;
    } else if (!strncmp(op, "events.", 7)) {
        /* engineer 76: an event answer. objs = ONE open event window (CEventWindow); vals = the option's place among the
         * shown options (0..7) and how many the window shows (1..8: the module's option test must agree) */
        if (j->n != 1) why = "events.answer: exactly one event window";
        else if (nv != 2 || j->val[0] < 0 || j->val[0] > 7 || j->val[1] < 1 || j->val[1] > 8 || j->val[0] >= j->val[1])
            why = "vals: the option's shown place (0..7) and the shown option count (1..8)";
        else if (flag || (obj2 && *obj2) || (provs && *provs)) why = "events.answer takes no flag, obj2 or provs";
    } else if (cmd2_fields_family(ct->spec)) {
        /* F92 (live J1, 10 Dec): the field-built families of seats T, T3 and T2 (typed, typed_land, typed_navair) fell to
         * the rule below and every act with a value was refused ("this op takes no vals"); their rule is the row's own
         * value fields (core/cmd2.c cmd2_fields_args, the same function the offline gate test runs) */
        why = cmd2_fields_args(ct->spec, j->n, nv, j->val, flag, obj2 && *obj2, provs && *provs, divs && *divs);
        if (!why) gcmd_str_copy(ct->spec, nv, j->val, j->wgkey, sizeof j->wgkey); /* command rows: a G_STR row's name */
        if (!why && ct->spec->obj2 != OBJ2_NONE) { uint64_t o2[1]; if (parse_list_u64(obj2, o2, 1) != 1) why = "obj2: one hex address"; else j->obj2 = o2[0]; }
    } else if (gcmd_is_ctor(ct->spec->ctor)) { /* command-row constructors: the GCTOR_* rows' own rule (core/gcmds.c gcmd_args) */
        why = gcmd_args(ct->spec, j->n, nv, j->val, flag, obj2 && *obj2, provs && *provs, divs && *divs);
    } else if (nv) why = "this op takes no vals";
    /* engineer 125 (live 126, S25 V1): the diplomatic division lists (send / recall volunteers, expeditionary force) are
     * checked in the diplomacy branch above (its own allow-list by constructor); this generic rule refused them */
    if (!why && divs && *divs && ct->spec->auth_kind != AUTH_DIPLO && strncmp(op, "orders2.", 8) && strncmp(op, "units.", 6) && strcmp(op, "navy.assign")) why = "only orders2, units, navy.assign and the diplomatic division lists take divs";
    if (!why && !strcmp(op, "airwing.merge") && j->n < 2) why = "a merge takes at least two wings";
    if (!why && (!strcmp(op, "air.transfer") || !strcmp(op, "air.enable_mission") || !strcmp(op, "airwing.attach"))) {
        uint64_t o2[1];
        if (parse_list_u64(obj2 ? obj2 : "", o2, 1) != 1) why = "obj2: one hex address"; else j->obj2 = o2[0];
    }
    for (int a = 0; !why && strncmp(op, "holds.", 6) && strcmp(op, "construction.add") && strcmp(op, "training.add_lines") && a < j->n; a++) for (int b = a + 1; b < j->n; b++) if (j->obj[a] == j->obj[b]) why = "an object is listed twice (no duplicate orders)";
    if (why) { snprintf(out, n, "\"op\":\"%s\",\"result\":\"refused_by_policy\",\"reason\":\"%s\"", op, why); free(j); logj("\"event\":\"post2\",\"id\":%ld,%s", id, out); return NULL; }
    return j;
}

/* the read-back budget from the request's start: a request alone 300 ms, a batch 60 ms shared by all its orders (they
 * ran in one frame); measured read-backs that succeed: 5-125 ms for most kinds (one transfer 597 ms) */
#define RB_BUDGET_US 300000LL
#define RB_BUDGET_BATCH_US 60000LL
#define RB_LATER "the caller's read-back judges it on a later picture"
static int post2_finish(job2_t *j, const char *op, long id, long long t0, char *out, size_t n, int *unexplained) {
    const cmd_type *ct = j->ct;
    /* read-back the module can do itself: a line's factories (field proven by the game's own add-factories check) */
    int executed = 0, pending = 0; long long rb_us = -1;
    /* the read-back looks for the effect for at most RB_BUDGET_US after the request (a batch shares one budget: its posts
     * ran in one frame) and always once; an effect not seen by then is answered "posted" at once: the caller's own
     * read-back judges it on a later picture (an order never holds its caller for seconds) */
    const long long rb_until = t0 + (j->rb_batch ? RB_BUDGET_BATCH_US : RB_BUDGET_US);
    if (!strcmp(op, "production.add_factories") && j->posted) {
        int first = 1;
        while ((first-- > 0 || mono_us() < rb_until)) {
            executed = 0; pending = 0;
            for (int i = 0; i < j->n; i++) {
                if (j->res[i] != R_POSTED) continue;
                int32_t now_f = -1;
                if (sread(j->obj[i] + g_t.st2.common.line_factories_off, &now_f, 4) && now_f == j->before[i] + (int32_t)j->val[i]) executed++; else pending++;
            }
            if (!pending) { rb_us = mono_us() - t0; break; }
            usleep(1000);
        }
        if (pending) {
            reads_t r; do_reads(&r);
            if (!(r.ok && r.has_date && r.paused)) snprintf(j->reason, sizeof j->reason, "posted; %d of %d not seen executed yet: " RB_LATER, pending, j->posted);
            else snprintf(j->reason, sizeof j->reason, "posted; %d not executed yet (game paused)", pending);
        }
    }
    /* orders: the module reads back the order tree itself (the same facts as the reader), within 3 s, paused-aware */
    char rbx[2000] = "";
    /* review 1210 S1-1: "orders." never matched "orders2.*" (index 6), so no orders2 read-back ever ran */
    int no_read = 0; /* the module has no read that differs from before for this request: the MCP's read-back judges */
    if ((!strncmp(op, "orders.", 7) || !strncmp(op, "orders2.", 8)) && j->posted) {
        const orders_facts *of = &g_t.st2.orders;
        uint64_t vt = of->vt_order + (uint64_t)g_slide;
        int first = 1;
        pending = 1;
        while (pending && !no_read && (first-- > 0 || mono_us() < rb_until)) {
            if (!strcmp(op, "orders.delete")) pending = orders_find(of, sread, vt, j->obj[0], j->order_id) != 0;
            else if (!strcmp(op, "orders.execute")) {
                uint8_t ex = 9;
                if (!j->order) {
                    /* the whole plan: every top order of the group carries the executing byte as asked (the game's
                     * execute of a plan sets it on each root); an empty plan has nothing to read */
                    int32_t cnt = -1, same = 0; uint64_t d = 0;
                    if (!sread(j->obj[0] + of->list_cnt[0], &cnt, 4) || cnt <= 0 || cnt > 256 || !sq(j->obj[0] + of->list_off[0], &d)) no_read = 1;
                    for (int32_t e = 0; !no_read && e < cnt; e++) {
                        uint64_t o = 0, v = 0;
                        if (sq(d + 8 * (uint64_t)e, &o) && sq(o, &v) && v == vt && sread(o + of->exec_off, &ex, 1) && ex == (j->flag ? 1 : 0)) same++;
                    }
                    pending = no_read || same != cnt;
                    if (!no_read && !pending) snprintf(rbx, sizeof rbx, ",\"plan_orders\":%d,\"executing\":%s", cnt, j->flag ? "true" : "false");
                } else if (j->before_exec == (j->flag ? 1 : 0)) no_read = 1; /* a byte already as asked: nothing differs */
                else pending = !(sread(j->order + of->exec_off, &ex, 1) && ex == (j->flag ? 1 : 0));
            } else if (!strcmp(op, "orders.set_path")) {
                uint64_t pd = 0; int32_t pn = -1, x = 0; int same = 1;
                if (orders_find(of, sread, vt, j->obj[0], j->order_id) != j->order || !sq(j->order + of->provs_off, &pd) ||
                    !sread(j->order + of->provs_cnt, &pn, 4)) same = 0;
                /* executed = the order now holds the provinces the country controls, in the order given: the game keeps
                 * a subsequence of the request (it drops what the country does not control) */
                int k = 0;
                for (int32_t e = 0; same && e < pn; e++) {
                    if (!sread(pd + 4 * (uint64_t)e, &x, 4)) { same = 0; break; }
                    while (k < j->nprov && j->provs[k] != x) k++;
                    if (k == j->nprov) same = 0; else k++;
                }
                /* review 1210 S2-2: the old path may already be a subsequence of the request: it must also differ */
                int32_t hn = -1; uint32_t hh = 0;
                if (!j->before_path_ok) no_read = 1;
                else if (same && pn > 0 && path_hash(j->order, &hn, &hh) && hn == j->before_pn && hh == j->before_phash) same = 0;
                pending = !(same && pn > 0);
                if (!pending) snprintf(rbx, sizeof rbx, ",\"provinces_after\":%d", pn);
            } else if (!strncmp(op, "orders2.", 8) && strcmp(op, "orders2.spearhead")) {
                /* engineer 74 */
                const fronts_facts *ff = &g_t.st2.fronts;
                uint64_t g = j->obj[0];
                pending = 1;
                if (!strcmp(op, "orders2.new_root")) {
                    if (j->nbefore_top_ids < 0) no_read = 1; /* the ids before were not read: nothing to compare with */
                    int32_t rid = no_read ? 0 : orders_root_on(of, ff, sread, vt, g, j->hx, (int32_t)j->val[0], j->before_top_ids, j->nbefore_top_ids);
                    if (rid > 0) { pending = 0; snprintf(rbx, sizeof rbx, ",\"root_id\":%d", rid); }
                } else if (!strcmp(op, "orders2.assign") || !strcmp(op, "orders2.unassign")) {
                    int held = 0, ok_all = 1;
                    uint64_t od = 0; int32_t on = 0;
                    int as = !strcmp(op, "orders2.assign");
                    /* an order's list holds each division's membership base (division + div_sub_off, F55), never the
                     * division itself: without the offset nothing is compared */
                    if (!of->div_sub_off) { no_read = 1; ok_all = 0; }
                    if (as && (orders_find(of, sread, vt, g, j->order_id) != j->order || !sq(j->order + of->divs_off, &od) ||
                               !sread(j->order + of->divs_cnt, &on, 4))) ok_all = 0;
                    for (int d = 0; ok_all && d < j->ndiv; d++) {
                        if (as) { /* the named order's own list now holds the division */
                            for (int32_t e = 0; e < on && e < 1024; e++) { uint64_t x = 0; if (sq(od + 8 * (uint64_t)e, &x) && x == j->divs[d] + of->div_sub_off) { held++; break; } }
                        } else { /* no order of the group holds it any more */
                            int32_t hid = orders_holder(of, sread, vt, g, j->divs[d] + of->div_sub_off);
                            if (hid < 0) { ok_all = 0; break; }
                            if (hid == 0) held++;
                        }
                    }
                    pending = !(ok_all && held == j->ndiv);
                    if (!pending) snprintf(rbx, sizeof rbx, ",\"divisions_moved\":%d", held);
                } else if (!strcmp(op, "orders2.fallback")) {
                    int32_t cnt = -1;
                    pending = !(sread(g + of->list_cnt[1], &cnt, 4) && cnt > j->before_fallback);
                    if (!pending) snprintf(rbx, sizeof rbx, ",\"fallback_orders\":%d", cnt);
                } else if (!strcmp(op, "orders2.edit_root")) {
                    int64_t rg[2] = {-1, -1};
                    if (j->before_range[0] == j->val[1] && j->before_range[1] == j->val[2]) no_read = 1; /* already so */
                    pending = !(orders_find(of, sread, vt, g, j->order_id) == j->order && sread(j->order + ff->root_range_off, rg, 16) &&
                                rg[0] == j->val[1] && rg[1] == j->val[2]);
                    if (!pending) snprintf(rbx, sizeof rbx, ",\"range\":[%lld,%lld]", (long long)rg[0], (long long)rg[1]);
                } else if ((!strcmp(op, "orders2.paradrop_source") || !strcmp(op, "orders2.invasion_source")) && j->order_id == 0) {
                    /* engineer 106: a new paradrop order: the group's top orders grew and the newest is of the paradrop
                     * kind (4 on 1.20.0.0); its id is what paradrop_target and orders.execute name next */
                    int32_t cnt = -1, kind = -1, nid = 0; uint64_t d = 0, o = 0, v = 0;
                    if (sread(g + of->list_cnt[0], &cnt, 4) && cnt > j->before_top && sq(g + of->list_off[0], &d) &&
                        sq(d + 8 * (uint64_t)(cnt - 1), &o) && sq(o, &v) && v == vt && sread(o + of->kind_off, &kind, 4) &&
                        sread(o + of->id_off, &nid, 4) &&
                        kind == (!strcmp(op, "orders2.invasion_source") ? INVASION_ORDER_KIND : PARADROP_ORDER_KIND)) {
                        pending = 0;
                        snprintf(rbx, sizeof rbx, ",\"order_id\":%d,\"order_kind\":%d,\"source_read\":\"not mapped (order +0xb8 on 1.20.0.0)\"", nid, kind);
                    }
                } else {
                    /* invasion/paradrop target and an existing paradrop source: the module has no read of the province
                     * field yet; the order must still be there and the MCP side reads the plan */
                    no_read = 1;
                    snprintf(rbx, sizeof rbx, ",\"target_read\":\"not mapped\"");
                }
            } else if (!strcmp(op, "orders.new_front") || !strcmp(op, "orders2.spearhead")) {
                int32_t cn = -1;
                pending = !(orders_find(of, sread, vt, j->obj[0], j->order_id) == j->order && sread(j->order + of->child_cnt[0], &cn, 4) &&
                            cn > j->before_children);
                if (!pending && j->blitz) {
                    uint64_t cd = 0, sp = 0; uint8_t bz = 0;
                    if (sq(j->order + of->child_off[0], &cd) && sq(cd + 8 * (uint64_t)(cn - 1), &sp)) {
                        /* the spearhead's line is the new child's own child (NewFront: arrow -> line) or the child itself */
                        pending = !(sread(sp + of->blitz_off, &bz, 1) && bz == 1);
                        if (pending) { uint64_t sd = 0, s2 = 0; int32_t sn = 0;
                            if (sq(sp + of->child_off[0], &sd) && sread(sp + of->child_cnt[0], &sn, 4) && sn > 0 && sq(sd, &s2) &&
                                sread(s2 + of->blitz_off, &bz, 1) && bz == 1) pending = 0; }
                    }
                }
                if (!pending) {
                    uint64_t cd = 0; int32_t nid = 0;
                    if (sq(j->order + of->child_off[0], &cd) && sread(cd + 8 * (uint64_t)(cn - 1), &cd, 8) && sread(cd + of->id_off, &nid, 4))
                        snprintf(rbx, sizeof rbx, ",\"new_children\":%d,\"last_child_id\":%d,\"divisions_handed\":%d%s", cn - j->before_children, nid, j->ndiv, j->nf_line);
                }
            }
            if (pending) usleep(2000);
        }
        if (no_read) { executed = 0; pending = 0; snprintf(j->reason, sizeof j->reason, "posted; the module reads nothing that differs from before for this request: the MCP's read-back judges"); }
        else if (!pending) { executed = j->posted; rb_us = mono_us() - t0; }
        else {
            reads_t r; do_reads(&r);
            if (!(r.ok && r.has_date && r.paused)) snprintf(j->reason, sizeof j->reason, "posted; not seen executed yet: " RB_LATER);
            else snprintf(j->reason, sizeof j->reason, "posted; not executed yet (game paused)");
            /* what the arrow was given, so a miss can be told apart (no free divisions to hand over, children unchanged) */
            if (!strcmp(op, "orders.new_front") || !strcmp(op, "orders2.spearhead"))
                snprintf(rbx, sizeof rbx, ",\"children_before\":%d,\"divisions_handed\":%d%s", j->before_children, j->ndiv, j->nf_line);
        }
    }
    /* units (engineer 75): the divisions' own army field (the one Assign's check reads): a new army = every division in
     * ONE group that none of them was in before; a transfer = every division in the target army. Within 3 s,
     * paused-aware; the other units ops are judged by the MCP's read-back (the external roster) */
    if ((!strcmp(op, "units.new_army") || !strcmp(op, "units.transfer")) && j->posted) {
        uint32_t go = g_t.st2.common.unit_group_off;
        int first = 1;
        uint64_t g0 = 0;
        pending = 1;
        while (pending && (first-- > 0 || mono_us() < rb_until)) {
            int same = 1; g0 = 0;
            for (int d = 0; same && d < j->ndiv; d++) {
                uint64_t g = 0;
                if (!sq(j->divs[d] + go, &g) || !g) { same = 0; break; }
                if (!d) g0 = g; else if (g != g0) same = 0;
                if (!strcmp(op, "units.new_army")) { for (int e = 0; same && e < j->ndiv; e++) if (j->grp_before[e] == g) same = 0; }
                else if (g != j->obj[0]) same = 0;
            }
            pending = !same;
            if (pending) usleep(2000);
        }
        if (!pending) { executed = j->posted; rb_us = mono_us() - t0; snprintf(rbx, sizeof rbx, ",\"army\":\"0x%llx\",\"divisions\":%d", (unsigned long long)g0, j->ndiv); }
        else {
            reads_t r; do_reads(&r);
            if (!(r.ok && r.has_date && r.paused)) snprintf(j->reason, sizeof j->reason, "posted; not seen executed yet: " RB_LATER);
            else snprintf(j->reason, sizeof j->reason, "posted; not executed yet (game paused)");
        }
    }
    /* units.leader: the group's own commander field holds the leader sent (NULL = unassigned); units.army_group_new /
     * to_army_group / from_army_group: every army's parent group changed from before (new: to ONE common group that none
     * of them had; to: to the named army group). 3 s, paused-aware. The armies list of army_group_new was moved into divs */
    if ((!strcmp(op, "units.leader") && j->lead_read) && j->posted) {
        uint64_t cur = 0;
        int first = 1;
        pending = 1;
        if (j->lead_before == j->obj2) { pending = 0; snprintf(rbx, sizeof rbx, ",\"leader\":\"0x%llx\",\"already\":true", (unsigned long long)j->obj2); }
        while (pending && (first-- > 0 || mono_us() < rb_until)) {
            pending = !(sq(j->obj[0] + g_t.st2.army.grp_leader_off, &cur) && cur == j->obj2);
            if (pending) usleep(2000);
        }
        if (!pending) { executed = j->posted; rb_us = mono_us() - t0; if (!rbx[0]) snprintf(rbx, sizeof rbx, ",\"leader\":\"0x%llx\",\"leader_before\":\"0x%llx\"", (unsigned long long)j->obj2, (unsigned long long)j->lead_before); }
        else {
            reads_t r; do_reads(&r);
            if (!(r.ok && r.has_date && r.paused)) snprintf(j->reason, sizeof j->reason, "posted; the group's commander is not the leader sent yet (it holds 0x%llx): " RB_LATER, (unsigned long long)cur);
            else snprintf(j->reason, sizeof j->reason, "posted; not executed yet (game paused)");
        }
    }
    if ((!strcmp(op, "units.army_group_new") || !strcmp(op, "units.to_army_group") || !strcmp(op, "units.from_army_group")) && j->posted && j->par_read) {
        const uint32_t po = g_t.st2.common.group_parent_ptr_off;
        int na = !strcmp(op, "units.army_group_new") ? j->ndiv : j->n;
        const uint64_t *arm = !strcmp(op, "units.army_group_new") ? j->divs : j->obj;
        uint64_t p0 = 0;
        int first = 1;
        pending = 1;
        int kind = !strcmp(op, "units.army_group_new") ? UNITS_RB_GROUP_NEW : !strcmp(op, "units.to_army_group") ? UNITS_RB_TO_GROUP : UNITS_RB_FROM_GROUP;
        uint64_t after[J2_DIVS];
        if (na > J2_DIVS) na = J2_DIVS;
        while (pending && (first-- > 0 || mono_us() < rb_until)) {
            for (int a = 0; a < na; a++) if (!sq(arm[a] + po, &after[a])) after[a] = 0;
            pending = !units_parents_moved(kind, na, j->grp_before, after, j->obj2, &p0);
            if (pending) usleep(2000);
        }
        if (!pending) { executed = j->posted; rb_us = mono_us() - t0; snprintf(rbx, sizeof rbx, ",\"parent\":\"0x%llx\",\"armies\":%d", (unsigned long long)p0, na); }
        else {
            reads_t r; do_reads(&r);
            if (!(r.ok && r.has_date && r.paused)) snprintf(j->reason, sizeof j->reason, "posted; the armies' parent group did not change as asked yet: " RB_LATER);
            else snprintf(j->reason, sizeof j->reason, "posted; not executed yet (game paused)");
        }
    }
    /* holds (engineer 79): every posted state is in the area order (an existing order: its own list; a new order: the
     * one area order of the army that was not there before holds the state, and its id is returned). 3 s, paused-aware */
    if (!strncmp(op, "holds.", 6) && j->posted) {
        const orders_facts *of = &g_t.st2.orders;
        uint64_t vt = of->vt_order + (uint64_t)g_slide, g = j->obj[0];
        int first = 1;
        pending = 1;
        while (pending && (first-- > 0 || mono_us() < rb_until)) {
            if (j->order_id) {
                int all = orders_find(of, sread, vt, g, j->order_id) == j->order;
                for (int i = 0; all && i < j->n; i++) if (j->res[i] == R_POSTED && hold_has_state(j->order, j->provs[i]) != 1) all = 0;
                pending = !all;
            } else {
                int32_t ids[64]; int n2 = hold_area_ids(g, ids, 64);
                for (int a = 0; a < n2 && pending; a++) {
                    int old = 0;
                    for (int b = 0; b < j->hold_nbefore; b++) if (j->hold_before[b] == ids[a]) old = 1;
                    uint64_t o = old ? 0 : orders_find(of, sread, vt, g, ids[a]);
                    if (o && hold_has_state(o, j->provs[0]) == 1) { pending = 0; j->new_order_id = ids[a]; }
                }
            }
            if (pending) usleep(2000);
        }
        if (!pending) {
            executed = j->posted; rb_us = mono_us() - t0;
            snprintf(rbx, sizeof rbx, ",\"area_order_id\":%d,\"states_added\":%d", j->order_id ? j->order_id : j->new_order_id, j->posted);
        } else {
            reads_t r; do_reads(&r);
            if (!(r.ok && r.has_date && r.paused)) snprintf(j->reason, sizeof j->reason, "posted; the states are not in the area order yet: " RB_LATER);
            else snprintf(j->reason, sizeof j->reason, "posted; not executed yet (game paused)");
        }
    }
    /* events (engineer 76): executed = the game state no longer holds the pending record of the window's id with that
     * event (the answer's own "can do" reads the same records). Within 3 s, paused-aware */
    if (!strcmp(op, "events.answer") && j->posted) {
        const events_facts *e = &g_t.st2.events;
        int first = 1;
        pending = 1;
        while (pending && (first-- > 0 || mono_us() < rb_until)) {
            uint64_t gs = 0, arr = 0; int32_t cnt = 0; int still = 0;
            if (sq(g_gs_glob + (uint64_t)g_slide, &gs) && sread(gs + e->pend_cnt_off, &cnt, 4) && cnt >= 0 && cnt <= 4096 &&
                sq(gs + e->pend_arr_off, &arr)) {
                for (int32_t i = 0; i < cnt && !still; i++) {
                    int32_t id = 0; uint64_t pe = 0, rec = arr + (uint64_t)i * e->pend_size;
                    if (sread(rec, &id, 4) && id == j->ev_id && sq(rec + e->pend_event_off, &pe) && pe == j->ev_event) still = 1;
                }
                pending = still;
            }
            if (pending) usleep(2000);
        }
        if (!pending) { executed = j->posted; rb_us = mono_us() - t0; snprintf(rbx, sizeof rbx, ",\"pending_id\":%d,\"option_index\":%d,\"from\":%d,\"window_gate_cleared\":%s,\"gate_store\":\"the game's own answer step (click after Post; timeout answer after Post)\"", j->ev_id, j->ev_option, j->ev_country, j->ev_closed ? "true" : "false"); }
        else {
            reads_t r; do_reads(&r);
            if (!(r.ok && r.has_date && r.paused)) snprintf(j->reason, sizeof j->reason, "posted; the event is still pending: " RB_LATER);
            else snprintf(j->reason, sizeof j->reason, "posted; not executed yet (game paused)");
        }
    }
    /* mio (engineer 84): the organisation's own fields: the queue holds the trait, the unlocked set holds it, the attached
     * policy is the token sent, each line's organisation handle is the one sent. 3 s, paused-aware */
    if (!strncmp(op, "mio.", 4) && j->posted) {
        const mio_facts *f = &g_t.st2.mio;
        int first = 1;
        pending = 1;
        while (pending && (first-- > 0 || mono_us() < rb_until)) {
            if (!strcmp(op, "mio.queue_trait")) pending = mio_queued(f, mio_rd_cb, j->obj[0], j->mio_tok) != 1;
            else if (!strcmp(op, "mio.unlock_trait")) pending = mio_unlocked(f, mio_rd_cb, j->obj[0], j->mio_tok) != 1;
            else if (!strcmp(op, "mio.policy")) { int32_t cur = 0; pending = !(sread(j->obj[0] + f->policy_off, &cur, 4) && cur == j->mio_tok); }
            else {
                int all = 1;
                for (int i = 0; i < j->n && all; i++) {
                    uint64_t hh = 0;
                    if (j->res[i] == R_POSTED && !(sq(j->obj[i] + f->line_org_off, &hh) && hh == j->mio_h2)) all = 0;
                }
                pending = !all;
            }
            if (pending) usleep(2000);
        }
        if (!pending) {
            executed = j->posted; rb_us = mono_us() - t0;
            if (!strcmp(op, "mio.policy"))
                snprintf(rbx, sizeof rbx, ",\"policy\":%d,\"policy_before\":%d,\"detached\":%s", j->mio_tok, j->mio_before,
                         j->mio_tok == f->empty_tok ? "true" : "false");
            else if (strcmp(op, "mio.line")) snprintf(rbx, sizeof rbx, ",\"trait\":%d", j->mio_tok);
            else snprintf(rbx, sizeof rbx, ",\"organisation\":\"0x%llx\"", (unsigned long long)j->obj2);
        } else {
            reads_t r; do_reads(&r);
            if (!(r.ok && r.has_date && r.paused)) snprintf(j->reason, sizeof j->reason, "posted; the organisation does not show it yet: " RB_LATER);
            else snprintf(j->reason, sizeof j->reason, "posted; not executed yet (game paused)");
        }
    }
    /* faction goal (engineer 131): the faction's goal list holds the goal sent. 3 s, paused-aware */
    if (!strcmp(op, "faction.goal") && j->posted && j->faction) {
        const stage2_table *t = &g_t.st2;
        int first = 1;
        pending = 1;
        while (pending && (first-- > 0 || mono_us() < rb_until)) {
            int32_t cnt = 0; uint64_t data = 0;
            if (sread(j->faction + t->fg_goals_cnt_off, &cnt, 4) && cnt > 0 && cnt <= 64 && sq(j->faction + t->fg_goals_off, &data) && plausible(data))
                for (int32_t i = 0; pending && i < cnt; i++) { uint64_t g = 0; if (sq(data + (uint64_t)i * t->fg_goal_stride, &g) && g == j->obj[0]) pending = 0; }
            if (pending) usleep(2000);
        }
        if (!pending) { executed = j->posted; rb_us = mono_us() - t0; snprintf(rbx, sizeof rbx, ",\"goal\":\"%s\"", j->wgkey); }
        else {
            reads_t r; do_reads(&r);
            if (!(r.ok && r.has_date && r.paused)) snprintf(j->reason, sizeof j->reason, "posted; the faction's goal list does not hold the goal yet: " RB_LATER);
            else snprintf(j->reason, sizeof j->reason, "posted; not executed yet (game paused)");
        }
    }
    /* faction2 (engineer 136): intel_slot: the slot record holds our advisor and our tag; program: the faction's joint
     * research list holds the facility's own handle. 3 s, paused-aware. attach_scientist has no module read-back (the
     * facility may be an ally's): posted after the game's own check, the MCP tool reads the scientist back. */
    if ((!strcmp(op, "faction2.intel_slot") || !strcmp(op, "faction2.program")) && j->posted && j->faction) {
        const stage2_table *t = &g_t.st2;
        int slot = !strcmp(op, "faction2.intel_slot");
        uint64_t want = 0;
        if (!slot) sq(j->obj[0] + t->f2_prog_handle_off, &want);
        int first = 1;
        pending = 1;
        while (pending && (first-- > 0 || mono_us() < rb_until)) {
            if (slot) {
                uint64_t recs = 0, adv = 0; int32_t tag = 0;
                uint64_t rec = 0;
                if (sq(j->faction + t->f2_slots_off + t->f2_recs_off, &recs) && plausible(recs)) {
                    rec = recs + (uint64_t)j->val[0] * t->f2_rec_stride;
                    if (sq(rec, &adv) && sread(rec + t->f2_rec_tag_off, &tag, 4) && adv == j->obj[0] && tag == j->player_tag) pending = 0;
                }
            } else if (want) {
                int32_t cnt = 0; uint64_t data = 0;
                if (sread(j->faction + t->f2_prog_off + t->f2_prog_cnt_off, &cnt, 4) && cnt > 0 && cnt <= 256 &&
                    sq(j->faction + t->f2_prog_off + t->f2_prog_data_off, &data) && plausible(data))
                    for (int32_t i = 0; pending && i < cnt; i++) { uint64_t h = 0; if (sq(data + 8 * (uint64_t)i, &h) && h == want) pending = 0; }
            }
            if (pending) usleep(2000);
        }
        if (!pending) {
            executed = j->posted; rb_us = mono_us() - t0;
            if (slot) snprintf(rbx, sizeof rbx, ",\"slot\":%lld,\"advisor\":\"%s\"", (long long)j->val[0], j->wgkey);
            else snprintf(rbx, sizeof rbx, ",\"joint_research\":true");
        } else {
            reads_t r; do_reads(&r);
            if (!(r.ok && r.has_date && r.paused)) snprintf(j->reason, sizeof j->reason, slot ? "posted; the faction's slot does not hold our advisor yet: " RB_LATER : "posted; the faction's joint research does not list the facility yet: " RB_LATER);
            else snprintf(j->reason, sizeof j->reason, "posted; not executed yet (game paused)");
        }
    }
    /* every posted request ends in a named outcome: a request the module has no read-back for says so (the MCP tool's
     * own read-back is then the judge; its verdict reaches the snapshot's orders section) instead of an empty reason */
    if (j->ran && j->posted && !executed && rb_us < 0 && !j->reason[0] && j->flag != 2 && j->flag != 3) {
        snprintf(j->reason, sizeof j->reason, "posted; the module has no read-back of this effect: the MCP tool's read-back judges");
        size_t r0 = strlen(rbx);
        if (r0 < sizeof rbx) snprintf(rbx + r0, sizeof rbx - r0, ",\"module_readback\":false");
    }
    *unexplained = j->unexplained;
    if (!strcmp(op, "picks.focus") && j->fwhy[0]) { /* bridge c9 slice 2: the game's own answer and reason */
        size_t r0 = strlen(rbx);
        if (r0 < sizeof rbx) snprintf(rbx + r0, sizeof rbx - r0, ",\"why\":%s", j->fwhy);
    }
    if (ct->spec->auth_kind == AUTH_DIPLO) { /* engineer 134: a volunteer send's group, the acceptance parts */
        size_t r0 = strlen(rbx);
        if (j->vol_places && r0 < sizeof rbx)
            r0 += (size_t)snprintf(rbx + r0, sizeof rbx - r0, ",\"places\":%d,\"divisions_posted\":%d", j->vol_places, j->vol_sent);
        if (j->acc_done && r0 < sizeof rbx) {
            r0 += (size_t)snprintf(rbx + r0, sizeof rbx - r0, ",\"acceptance\":%d,\"acceptance_parts\":[", j->acc_total);
            for (int e = 0; e < j->acc_n && r0 < sizeof rbx; e++)
                r0 += (size_t)snprintf(rbx + r0, sizeof rbx - r0, "%s{\"value\":%d,\"text\":\"%s\"}", e ? "," : "", j->acc_val[e], j->acc_txt[e]);
            if (r0 < sizeof rbx) snprintf(rbx + r0, sizeof rbx - r0, "]");
        }
    }
    /* the reason goes into a JSON string as it is: a quote or a backslash in it (a check's "can do") is made a plain
     * apostrophe, so the reply and the log line stay valid JSON */
    for (char *q = j->reason; *q; q++) if (*q == '"' || *q == '\\' || (unsigned char)*q < 0x20) *q = '\'';
    /* a checks-only request (flag 2 or 3) posts nothing: marked, so a log reader never counts its refusals as refused orders */
    size_t at = (size_t)snprintf(out, n, "\"op\":\"%s\",\"check\":%s,\"type_id\":%u,\"objects\":%d,\"posted\":%d,\"refused\":%d,\"executed\":%d,"
                                 "\"result\":\"%s\",\"stage\":\"%s\",\"reason\":\"%s\",\"main_wait_ms\":%.2f,\"requeues\":%d,\"forbid\":%d,"
                                 "\"post_us_total\":%lld,\"readback_ms\":%.2f,\"total_ms\":%.2f,\"player_tag_id\":%d,\"per_object\":[",
                                 op, (j->flag == 2 || j->flag == 3) ? "true" : "false", ct->type_id, j->n, j->posted, j->refused, executed,
                                 !j->ran ? "not_run" : j->unexplained ? "unexplained" : (j->checked && !j->refused) ? "can_do" :
                                 j->refused ? (j->posted ? "partly_refused" : "refused") : "posted",
                                 !j->ran ? IPC_STAGE_NAMES[IPC_STAGE_NONE] : stage2_stage(j, executed), j->reason, j->ran_us / 1000.0, j->requeues, j->forbid, j->post_us, rb_us >= 0 ? rb_us / 1000.0 : -1.0,
                                 (mono_us() - t0) / 1000.0, j->player_tag);
    for (int i = 0; i < j->n && at < n; i++)
        at += (size_t)snprintf(out + at, n - at, "%s{\"obj\":\"0x%llx\",\"result\":\"%s\"%s}", i ? "," : "", (unsigned long long)j->obj[i],
                               R_NAMES[j->res[i]], "");
    if (at < n) at += (size_t)snprintf(out + at, n - at, "]%s", rbx);
    /* the post sequence: this request's last number, its date, and what the game has executed for sure now */
    if (at < n && j->seq) at += (size_t)snprintf(out + at, n - at, ",\"seq\":%lld,\"seq_date\":%d,\"exec_seq\":%lld", j->seq, j->seq_date, seq_executed(post_date_now()));
    logj("\"event\":\"post2\",\"id\":%ld,%s", id, out);
    /* a posted request whose effect is not seen yet is still posted (the caller's read-back judges it later); only a refusal
     * or an unexplained step is not ok */
    int ok = j->ran && !j->unexplained && j->refused == 0 && j->posted == j->n;
    (void)pending;
    if ((j->flag == 2 || j->flag == 3) && ct->spec->auth_kind == AUTH_DIPLO) ok = j->ran && !j->unexplained; /* a check's answer, either way */
    if (j->flag == 2 && !strcmp(op, "picks.focus")) ok = j->ran && !j->unexplained && j->fwhy[0]; /* bridge c9 slice 2 */
    job2_release(j);
    return ok;
}

static int be_post2(const char *op, const char *objs, const char *vals, const char *obj2, const char *provs, const char *divs,
                    int64_t flag, long id, char *out, size_t n, int *unexplained) {
    job2_t *j = post2_prepare(op, objs, vals, obj2, provs, divs, flag, id, out, n);
    if (!j) return 0;
    long long t0 = mono_us();
    j->done = dispatch_semaphore_create(0);
    j->queued_us = t0; j->deadline_us = t0 + 1000000;
    dispatch_async_f(dispatch_get_main_queue(), j, run_job2);
    if (dispatch_semaphore_wait(j->done, dispatch_time(DISPATCH_TIME_NOW, 1500 * NSEC_PER_MSEC))) {
        snprintf(out, n, "\"op\":\"%s\",\"result\":\"not_run\",\"stage\":\"none\",\"reason\":\"the main thread did not run the job within 1.5 s\"", op);
        logj("\"event\":\"post2\",\"id\":%ld,%s", id, out);
        return 0; /* the job keeps its reference; it expires by its deadline and posts nothing */
    }
    j->rb_batch = ipc_rb_once; /* the caller judges later: the short read-back */
    return post2_finish(j, op, id, t0, out, n, unexplained);
}

/* engineer 73: the order-tree read. A main-thread job (between frames: a consistent snapshot, nothing changes while it
 * reads), on an own group only: the group must round-trip through the game's COrdersGroup resolver and its owner must
 * be the player's tag (the same checks the order commands make). Then a pure read (core/orders.c). */
typedef struct {
    int refs; uint64_t group; int ok, n; char reason[160]; char *out; size_t cap;
    int fronts; /* engineer 74: 1 = the group's theatre fronts instead of its order tree */
    dispatch_semaphore_t done;
} jobo_t;
static void jobo_release(jobo_t *j) {
    if (__atomic_sub_fetch(&j->refs, 1, __ATOMIC_ACQ_REL) == 0) { dispatch_release(j->done); free(j->out); free(j); }
}
static void run_jobo(void *ctx) {
    jobo_t *j = (jobo_t *)ctx;
    const cmd_type *dt = stage2_find(&g_t.st2, "orders.delete");
    uint64_t gs = 0, vp = 0, h = 0; int32_t tag = 0;
    if (killed()) snprintf(j->reason, sizeof j->reason, "kill switch");
    else if (!g_t.st2.orders.ok || !dt || !dt->ok) snprintf(j->reason, sizeof j->reason, "order facts unresolved on this build");
    else if (!g_gs_glob || !sq(g_gs_glob + (uint64_t)g_slide, &gs) || !sq(gs, &vp) || vp != g_vt_gs ||
             !sread(gs + g_t.st2.common.player_tag_off, &tag, 4) || tag <= 0)
        snprintf(j->reason, sizeof j->reason, "no loaded game with a player country");
    else if (!roundtrip(dt, j->group, &h)) snprintf(j->reason, sizeof j->reason, "not a live army or army group");
    else if (!owned_by(dt, j->group, tag))
        snprintf(j->reason, sizeof j->reason, "not an own army or army group");
    else if (j->fronts) {
        const fronts_facts *ff = &g_t.st2.fronts;
        uint64_t th = ff->ok ? fronts_theatre_of(ff, sread, ff->vt_group + (uint64_t)g_slide, ff->vt_theatre + (uint64_t)g_slide, j->group) : 0;
        if (!ff->ok) snprintf(j->reason, sizeof j->reason, "front facts unresolved on this build");
        else if (!th) snprintf(j->reason, sizeof j->reason, "the group has no theatre");
        else {
            j->n = fronts_json(ff, sread, ff->vt_front + (uint64_t)g_slide, ff->vt_section + (uint64_t)g_slide, th, j->out, j->cap);
            j->ok = j->n >= 0;
            if (!j->ok) snprintf(j->reason, sizeof j->reason, "a front is not what the facts say (nothing guessed)");
        }
    } else {
        j->n = orders_tree_json(&g_t.st2.orders, sread, g_t.st2.orders.vt_order + (uint64_t)g_slide, j->group, j->out, j->cap);
        j->ok = j->n >= 0;
        if (!j->ok) snprintf(j->reason, sizeof j->reason, "an order is not what the facts say (nothing guessed)");
    }
    dispatch_semaphore_signal(j->done);
    jobo_release(j);
}
static int be_tree(const char *group, char *out, size_t n, int fronts) {
    uint64_t g[1];
    if (parse_list_u64(group, g, 1) != 1) { snprintf(out, n, "\"reason\":\"group: one hex address\""); return 0; }
    jobo_t *j = (jobo_t *)calloc(1, sizeof *j);
    if (!j || !(j->out = (char *)malloc(n))) { free(j); return 0; }
    j->refs = 2; j->group = g[0]; j->cap = n; j->fronts = fronts; j->done = dispatch_semaphore_create(0);
    long long t0 = mono_us();
    dispatch_async_f(dispatch_get_main_queue(), j, run_jobo);
    if (dispatch_semaphore_wait(j->done, dispatch_time(DISPATCH_TIME_NOW, 1500 * NSEC_PER_MSEC))) {
        snprintf(out, n, "\"reason\":\"the main thread did not run the read within 1.5 s\"");
        jobo_release(j); return 0;
    }
    int ok = j->ok;
    if (ok) { snprintf(out, n, "%s,\"read_ms\":%.2f", j->out, (mono_us() - t0) / 1000.0); }
    else snprintf(out, n, "\"reason\":\"%s\"", j->reason);
    logj("\"event\":\"%s\",\"group\":\"0x%llx\",\"ok\":%s,\"n\":%d,\"ms\":%.2f", fronts ? "fronts_read" : "orders_read",
         (unsigned long long)g[0], ok ? "true" : "false", j->n, (mono_us() - t0) / 1000.0);
    jobo_release(j);
    return ok;
}

/* engineer 84: the organisations read. A main-thread job (a consistent snapshot between frames) over the player's OWN
 * organisation list only; the game's own functions name the tokens and decide "can be unlocked now" and "the policy
 * window allows this item" (core/mio.c). Served whenever the organisation facts resolved, no opt-in: it reads only the
 * player's own country and posts nothing. */
typedef struct { int refs, ok, n; char reason[160]; char *out; size_t cap; dispatch_semaphore_t done; } jobm_t;
static void jobm_release(jobm_t *j) {
    if (__atomic_sub_fetch(&j->refs, 1, __ATOMIC_ACQ_REL) == 0) { dispatch_release(j->done); free(j->out); free(j); }
}
static void run_jobm(void *ctx) {
    jobm_t *j = (jobm_t *)ctx;
    uint64_t gs = 0, vp = 0, mgr = 0; int32_t tag = 0;
    if (killed()) snprintf(j->reason, sizeof j->reason, "kill switch");
    else if (!g_t.st2.mio.ok) snprintf(j->reason, sizeof j->reason, "organisation facts unresolved on this build");
    else if (!g_gs_glob || !sq(g_gs_glob + (uint64_t)g_slide, &gs) || !sq(gs, &vp) || vp != g_vt_gs ||
             !sread(gs + g_t.st2.common.player_tag_off, &tag, 4) || tag <= 0)
        snprintf(j->reason, sizeof j->reason, "no loaded game with a player country");
    else if (!(mgr = mio_manager(tag))) snprintf(j->reason, sizeof j->reason, "the player's organisation manager is unreadable");
    else {
        mio_env e = {mio_rd_cb, mio_name_cb, mio_can_cb, mio_policy_cb, NULL, g_t.st2.mio.vt_org + (uint64_t)g_slide};
        j->n = mio_json(&g_t.st2.mio, &e, mgr, tag, j->out, j->cap);
        j->ok = j->n >= 0;
        if (!j->ok) snprintf(j->reason, sizeof j->reason, "an organisation is not what the facts say (nothing guessed)");
    }
    dispatch_semaphore_signal(j->done);
    jobm_release(j);
}
static int be_mios(char *out, size_t n) {
    jobm_t *j = (jobm_t *)calloc(1, sizeof *j);
    if (!j || !(j->out = (char *)malloc(n))) { free(j); return 0; }
    j->refs = 2; j->cap = n - 64; j->done = dispatch_semaphore_create(0);
    long long t0 = mono_us();
    dispatch_async_f(dispatch_get_main_queue(), j, run_jobm);
    if (dispatch_semaphore_wait(j->done, dispatch_time(DISPATCH_TIME_NOW, 1500 * NSEC_PER_MSEC))) {
        snprintf(out, n, "\"reason\":\"the main thread did not run the read within 1.5 s\"");
        jobm_release(j); return 0;
    }
    int ok = j->ok;
    if (ok) snprintf(out, n, "%s,\"read_ms\":%.2f", j->out, (mono_us() - t0) / 1000.0);
    else snprintf(out, n, "\"reason\":\"%s\"", j->reason);
    logj("\"event\":\"mios_read\",\"ok\":%s,\"n\":%d,\"ms\":%.2f", ok ? "true" : "false", j->n, (mono_us() - t0) / 1000.0);
    jobm_release(j);
    return ok;
}

/* ---- seat T */
/* seat T, 10 Dec: the player's own raid instances (core/raids.c). A main-thread job (one consistent moment between frames)
 * over the player's OWN raid record only, found by the game's own per-country lookup on the raid manager; the raid type
 * is named by the game's token names. Served whenever the raid facts resolved, no opt-in: it reads only the player's
 * own country and posts nothing. */
typedef void *(*raid_record_fn)(void *mgr, const int32_t *tag);
static uint64_t raid_name_cb(int32_t tok) { return mio_name_cb(NULL, tok); }
static void run_jobr(void *ctx) {
    jobm_t *j = (jobm_t *)ctx;
    const raid_facts *f = &g_t.st2.raids;
    uint64_t gs = 0, vp = 0, mgr = 0, rec = 0, pcf = f->per_country + (uint64_t)g_slide; int32_t tag = 0;
    if (killed()) snprintf(j->reason, sizeof j->reason, "kill switch");
    else if (!f->ok) snprintf(j->reason, sizeof j->reason, "raid facts unresolved on this build");
    else if (!g_gs_glob || !sq(g_gs_glob + (uint64_t)g_slide, &gs) || !sq(gs, &vp) || vp != g_vt_gs ||
             !sread(gs + g_t.st2.common.player_tag_off, &tag, 4) || tag <= 0)
        snprintf(j->reason, sizeof j->reason, "no loaded game with a player country");
    else if (!sq(gs + f->mgr_off, &mgr) || !plausible(mgr) || !code_ptr(pcf) ||
             !plausible(rec = (uint64_t)(uintptr_t)((raid_record_fn)(uintptr_t)pcf)((void *)(uintptr_t)mgr, &tag)))
        snprintf(j->reason, sizeof j->reason, "the player's raid record is unreadable");
    else {
        j->n = raids_json(f, sread, raid_name_cb, f->vt_inst + (uint64_t)g_slide, rec, j->out, j->cap);
        j->ok = j->n >= 0;
        if (!j->ok) snprintf(j->reason, sizeof j->reason, "a raid is not what the facts say (nothing guessed)");
    }
    dispatch_semaphore_signal(j->done);
    jobm_release(j);
}
static int be_raids(char *out, size_t n) {
    jobm_t *j = (jobm_t *)calloc(1, sizeof *j);
    if (!j || !(j->out = (char *)malloc(n))) { free(j); return 0; }
    j->refs = 2; j->cap = n - 64; j->done = dispatch_semaphore_create(0);
    long long t0 = mono_us();
    dispatch_async_f(dispatch_get_main_queue(), j, run_jobr);
    if (dispatch_semaphore_wait(j->done, dispatch_time(DISPATCH_TIME_NOW, 1500 * NSEC_PER_MSEC))) {
        snprintf(out, n, "\"reason\":\"the main thread did not run the read within 1.5 s\"");
        jobm_release(j); return 0;
    }
    int ok = j->ok;
    if (ok) snprintf(out, n, "%s,\"read_ms\":%.2f", j->out, (mono_us() - t0) / 1000.0);
    else snprintf(out, n, "\"reason\":\"%s\"", j->reason);
    logj("\"event\":\"raids_read\",\"ok\":%s,\"n\":%d,\"ms\":%.2f", ok ? "true" : "false", j->n, (mono_us() - t0) / 1000.0);
    jobm_release(j);
    return ok;
}

/* seat T, 10 Dec: the typed family's read-back (core/typed.c): the field each op's own execution stores, read from the
 * player's own objects only (each checked as the post checks it: the game's typed resolver gives it back, the game's
 * owner getter names the player). A pure read between frames; posts nothing. */
#define TR_MAX 32
typedef struct { int refs, ok, n; char reason[160]; const cmd_type *ct; const typed_rb *rb; uint64_t obj[TR_MAX];
                 int64_t val[TR_MAX]; int got[TR_MAX]; dispatch_semaphore_t done; } jobt_t;
static void jobt_release(jobt_t *j) {
    if (__atomic_sub_fetch(&j->refs, 1, __ATOMIC_ACQ_REL) == 0) { dispatch_release(j->done); free(j); }
}
static void run_jobt(void *ctx) {
    jobt_t *j = (jobt_t *)ctx;
    uint64_t gs = 0, vp = 0; int32_t tag = 0;
    if (killed()) snprintf(j->reason, sizeof j->reason, "kill switch");
    else if (!g_gs_glob || !sq(g_gs_glob + (uint64_t)g_slide, &gs) || !sq(gs, &vp) || vp != g_vt_gs ||
             !sread(gs + g_t.st2.common.player_tag_off, &tag, 4) || tag <= 0)
        snprintf(j->reason, sizeof j->reason, "no loaded game with a player country");
    else {
        for (int i = 0; i < j->n; i++) {
            uint64_t h = 0;
            if (!roundtrip(j->ct, j->obj[i], &h) ||
                !owned_by(j->ct, j->obj[i], tag))
                continue; /* not one of the player's own objects of this class: no value */
            uint32_t v4 = 0; uint8_t v1 = 0;
            if (j->rb->width == 4 && sread(j->obj[i] + j->rb->disp, &v4, 4)) { j->val[i] = (int32_t)v4; j->got[i] = 1; }
            else if (j->rb->width == 1 && sread(j->obj[i] + j->rb->disp, &v1, 1)) { j->val[i] = v1; j->got[i] = 1; }
        }
        j->ok = 1;
    }
    dispatch_semaphore_signal(j->done);
    jobt_release(j);
}
static int be_typed_read(const char *cmd, const char *objs, char *out, size_t n) {
    const cmd_type *ct = stage2_find(&g_t.st2, cmd);
    const typed_rb *rb = typed_find(&g_t.st2.typed, cmd);
    if (!rb) rb = gcmd_find(cmd); /* command rows: the G_READ rows (core/gcmds.c) */
    if (ct && ct->ok && gcmd_is_ctor(ct->spec->ctor)) /* ---- command rows */
        return ct->spec->ctor == GCTOR_FLEET ? g_fleet_read(cmd, objs, out, n) :
               ct->spec->ctor == GCTOR_AIR_DEPLOY ? (snprintf(out, n, "\"reason\":\"no typed read for air.deploy: read the air bases (a new wing at the base)\""), 0) :
               g_tmpl_read(cmd, objs, out, n);
    if (!ct || !ct->ok || ct->spec->auth_kind != AUTH_HANDLE) { snprintf(out, n, "\"reason\":\"%s: no typed read-back on this build\"", cmd); return 0; }
    if (!rb || !rb->ok) { snprintf(out, n, "\"reason\":\"%s: its execution's store was not proven on this build\"", cmd); return 0; }
    jobt_t *j = (jobt_t *)calloc(1, sizeof *j);
    if (!j) return 0;
    j->n = parse_list_u64(objs, j->obj, TR_MAX);
    if (j->n <= 0) { free(j); snprintf(out, n, "\"reason\":\"objs: 1..32 hex addresses\""); return 0; }
    j->refs = 2; j->ct = ct; j->rb = rb; j->done = dispatch_semaphore_create(0);
    long long t0 = mono_us();
    dispatch_async_f(dispatch_get_main_queue(), j, run_jobt);
    if (dispatch_semaphore_wait(j->done, dispatch_time(DISPATCH_TIME_NOW, 1500 * NSEC_PER_MSEC))) {
        snprintf(out, n, "\"reason\":\"the main thread did not run the read within 1.5 s\"");
        jobt_release(j); return 0;
    }
    int ok = j->ok;
    if (!ok) snprintf(out, n, "\"reason\":\"%s\"", j->reason);
    else {
        size_t at = (size_t)snprintf(out, n, "\"cmd\":\"%s\",\"field\":\"+0x%x\",\"values\":[", cmd, rb->disp);
        for (int i = 0; i < j->n && at < n; i++)
            at += j->got[i] ? (size_t)snprintf(out + at, n - at, "%s%lld", i ? "," : "", (long long)j->val[i])
                            : (size_t)snprintf(out + at, n - at, "%snull", i ? "," : "");
        if (at < n) snprintf(out + at, n - at, "],\"read_ms\":%.2f", (mono_us() - t0) / 1000.0);
    }
    logj("\"event\":\"typed_read\",\"cmd\":\"%s\",\"ok\":%s,\"n\":%d,\"ms\":%.2f", cmd, ok ? "true" : "false", j->n, (mono_us() - t0) / 1000.0);
    jobt_release(j);
    return ok;
}

/* ---- seat T3 */
/* seat T3, 10 Dec: the typed_land read-backs (core/landspec.c), read between frames from the player's own country and
 * own generals only (a general is checked as the post checks it: its handle resolves back, its owner is the player);
 * the tactic list is the game's own tactic database, by name. Nothing written, nothing posted. */
#define LR_MAX 32
#define LR_TACTICS 96
#define LR_AB 8
typedef struct { int refs, ok, n, kind; char reason[160]; const cmd_type *ct; uint64_t obj[LR_MAX]; int got[LR_MAX];
                 int nab[LR_MAX]; uint64_t ab[LR_MAX][LR_AB]; int nall; uint64_t all[LR_TACTICS][2]; int tnull;
                 int64_t val[LR_MAX]; uint64_t ptr[LR_MAX]; char name[LR_MAX][64]; int nt; uint64_t tp[LR_TACTICS];
                 char tn[LR_TACTICS][64]; dispatch_semaphore_t done; } jobl_t;
static void jobl_release(jobl_t *j) {
    if (__atomic_sub_fetch(&j->refs, 1, __ATOMIC_ACQ_REL) == 0) { dispatch_release(j->done); free(j); }
}
static void land_name(uint64_t tactic, char *out, size_t cap) {
    out[0] = 0;
    if (!tactic || !read_string(tactic + g_t.st2.land.name_off, out, cap)) { out[0] = 0; return; }
    for (char *c = out; *c; c++) if (!(isalnum((unsigned char)*c) || *c == '_' || *c == '-' || *c == '.')) *c = '?';
}
static void run_jobl(void *ctx) {
    jobl_t *j = (jobl_t *)ctx;
    const land_facts *f = &g_t.st2.land;
    uint64_t gs = 0, vp = 0, t2c = f->tag2country + (uint64_t)g_slide; int32_t tag = 0;
    if (killed()) snprintf(j->reason, sizeof j->reason, "kill switch");
    else if (!g_gs_glob || !sq(g_gs_glob + (uint64_t)g_slide, &gs) || !sq(gs, &vp) || vp != g_vt_gs ||
             !sread(gs + g_t.st2.common.player_tag_off, &tag, 4) || tag <= 0 || !country_lookup_ok(t2c))
        snprintf(j->reason, sizeof j->reason, "no loaded game with a player country");
    else {
        uint64_t country = (uint64_t)(uintptr_t)country_for_tag(t2c, tag);
        if (!plausible(country)) snprintf(j->reason, sizeof j->reason, "the player's country did not resolve");
        else if (j->kind == 0) { /* scorched: is each state in the player's scorched list */
            uint64_t data = 0; int32_t cnt = 0;
            if (!sq(country + f->sc_data_off, &data) || !sread(country + f->sc_cnt_off, &cnt, 4) || cnt < 0 || cnt > 4096)
                snprintf(j->reason, sizeof j->reason, "the scorched list did not read");
            else {
                for (int i = 0; i < j->n; i++) {
                    uint64_t vt = 0;
                    if (!plausible(j->obj[i]) || !sq(j->obj[i], &vt) || vt != j->ct->vt_obj + (uint64_t)g_slide) continue;
                    int has = 0;
                    for (int k = 0; k < cnt && !has; k++) { uint64_t e = 0; if (sq(data + 8ULL * (uint64_t)k, &e) && e == j->obj[i]) has = 1; }
                    j->val[i] = has; j->got[i] = 1;
                }
                j->ok = 1;
            }
        } else if (j->kind == 1) { /* the country's preferred tactic */
            uint64_t tp = 0;
            if (sq(country + f->tactic_off, &tp)) { j->ptr[0] = tp; land_name(tp, j->name[0], 64); j->got[0] = 1; j->n = 1; j->ok = 1; }
            else snprintf(j->reason, sizeof j->reason, "the country's tactic did not read");
        } else if (j->kind == 2) { /* generals' preferred tactics, own generals only */
            uint64_t lk = j->ct->lookup_fn + (uint64_t)g_slide;
            for (int i = 0; i < j->n; i++) {
                uint64_t h = 0, tp = 0;
                if (!roundtrip(j->ct, j->obj[i], &h) || !code_ptr(lk) ||
                    !owned_by(j->ct, j->obj[i], tag))
                    continue;
                uint64_t ref = (uint64_t)(uintptr_t)((resolve_fn2)(uintptr_t)lk)(&h); /* the object the execution stores into */
                if (!plausible(ref) || !sq(ref + f->leader_tactic_off, &tp)) continue;
                j->ptr[i] = tp; land_name(tp, j->name[i], 64); j->got[i] = 1;
            }
            j->ok = 1;
        } else if (j->kind == 4) { /* the abilities each own leader runs: the country's list, entries naming the leader */
            uint64_t data = 0; int32_t cnt = 0;
            if (!sq(country + f->ab_data_off, &data) || !sread(country + f->ab_cnt_off, &cnt, 4) || cnt < 0 || cnt > 4096 ||
                (cnt && !plausible(data)))
                snprintf(j->reason, sizeof j->reason, "the running abilities did not read");
            else {
                /* every running entry of the country (ability, the object its scope named): the runtime diffs it around
                 * its own post, so the read-back stands even where the entry names the leader by another object */
                for (int k = 0; k < cnt && j->nall < LR_TACTICS; k++) {
                    uint64_t e = data + (uint64_t)f->ab_stride * (uint64_t)k, abp = 0, ld = 0;
                    if (sq(e, &abp) && plausible(abp) && sq(e + 0x10, &ld)) { j->all[j->nall][0] = abp; j->all[j->nall][1] = ld; j->nall++; }
                }
                for (int i = 0; i < j->n; i++) {
                    uint64_t h = 0;
                    if (!roundtrip(j->ct, j->obj[i], &h) ||
                        !owned_by(j->ct, j->obj[i], tag))
                        continue;
                    for (int k = 0; k < cnt; k++) {
                        uint64_t e = data + (uint64_t)f->ab_stride * (uint64_t)k, abp = 0, ld = 0;
                        if (!sq(e + 0x10, &ld) || ld != j->obj[i] || !sq(e, &abp) || !plausible(abp)) continue;
                        if (j->nab[i] < LR_AB) j->ab[i][j->nab[i]++] = abp;
                    }
                    j->got[i] = 1;
                }
                j->ok = 1;
            }
        } else { /* the tactic database */
            uint64_t db = 0, data = 0; int32_t cnt = 0;
            uint64_t vt = j->ct->vt_obj + (uint64_t)g_slide;
            if (!sq(f->db_glob + (uint64_t)g_slide, &db) || !plausible(db) || !sq(db + f->db_data_off, &data) ||
                !sread(db + f->db_cnt_off, &cnt, 4) || cnt < 0 || cnt > 4096)
                snprintf(j->reason, sizeof j->reason, "the tactic database did not read");
            else {
                for (int k = 0; k < cnt && j->nt < LR_TACTICS; k++) {
                    uint64_t e = 0, v = 0;
                    if (!sq(data + 8ULL * (uint64_t)k, &e) || !plausible(e) || !sq(e, &v) || v != vt) continue;
                    j->tp[j->nt] = e; land_name(e, j->tn[j->nt], 64); j->nt++;
                }
                /* the null tactic (no preferred tactic: what clears the country's), named by its own name field */
                uint64_t nul = 0;
                if (f->null_glob && j->nt < LR_TACTICS && sq(f->null_glob + (uint64_t)g_slide, &nul) && plausible(nul)) {
                    j->tp[j->nt] = nul; land_name(nul, j->tn[j->nt], 64); if (j->tn[j->nt][0]) j->tnull = ++j->nt;
                }
                j->ok = 1;
            }
        }
    }
    dispatch_semaphore_signal(j->done);
    jobl_release(j);
}
static int be_land_read(const char *cmd, const char *objs, char *out, size_t n) {
    const land_facts *f = &g_t.st2.land;
    int kind = !strcmp(cmd, "typed_land.scorched") ? 0 : !strcmp(cmd, "typed_land.tactic") ? 1 :
               !strcmp(cmd, "typed_land.leader_tactic") ? 2 : !strcmp(cmd, "typed_land.tactics") ? 3 :
               !strcmp(cmd, "typed_land.abilities") ? 4 : -1;
    const cmd_type *ct = stage2_find(&g_t.st2, kind == 4 ? "ability.trigger" : kind == 2 ? "typed_land.leader_tactic" :
                                               kind == 0 ? "typed_land.scorched" : "typed_land.tactic");
    int proven = kind == 0 ? f->scorched_ok : kind == 1 ? f->tactic_ok : kind == 2 ? f->leader_ok : kind == 3 ? f->db_ok :
                 kind == 4 ? f->ab_ok : 0;
    if (kind < 0) { snprintf(out, n, "\"reason\":\"cmd: typed_land.scorched, typed_land.tactic, typed_land.leader_tactic, typed_land.tactics or typed_land.abilities\""); return 0; }
    if (!ct || !ct->ok || !proven) { snprintf(out, n, "\"reason\":\"%s: its read-back was not proven on this build\"", cmd); return 0; }
    jobl_t *j = (jobl_t *)calloc(1, sizeof *j);
    if (!j) return 0;
    j->kind = kind; j->ct = ct;
    if (kind == 0 || kind == 2 || kind == 4) {
        j->n = parse_list_u64(objs, j->obj, LR_MAX);
        if (j->n <= 0) { free(j); snprintf(out, n, "\"reason\":\"objs: 1..32 hex addresses\""); return 0; }
    }
    j->refs = 2; j->done = dispatch_semaphore_create(0);
    long long t0 = mono_us();
    dispatch_async_f(dispatch_get_main_queue(), j, run_jobl);
    if (dispatch_semaphore_wait(j->done, dispatch_time(DISPATCH_TIME_NOW, 1500 * NSEC_PER_MSEC))) {
        snprintf(out, n, "\"reason\":\"the main thread did not run the read within 1.5 s\"");
        jobl_release(j); return 0;
    }
    int ok = j->ok;
    if (!ok) snprintf(out, n, "\"reason\":\"%s\"", j->reason);
    else {
        size_t at = (size_t)snprintf(out, n, "\"cmd\":\"%s\",\"values\":[", cmd);
        if (kind == 3)
            for (int i = 0; i < j->nt && at < n; i++)
                at += (size_t)snprintf(out + at, n - at, "%s{\"name\":\"%s\",\"addr\":\"0x%llx\"%s}", i ? "," : "", j->tn[i], (unsigned long long)j->tp[i],
                                       i + 1 == j->tnull ? ",\"none\":true" : "");
        else
            for (int i = 0; i < j->n && at < n; i++) {
                if (!j->got[i]) at += (size_t)snprintf(out + at, n - at, "%snull", i ? "," : "");
                else if (kind == 0) at += (size_t)snprintf(out + at, n - at, "%s%lld", i ? "," : "", (long long)j->val[i]);
                else if (kind == 4) {
                    at += (size_t)snprintf(out + at, n - at, "%s[", i ? "," : "");
                    for (int k = 0; k < j->nab[i] && at < n; k++)
                        at += (size_t)snprintf(out + at, n - at, "%s\"0x%llx\"", k ? "," : "", (unsigned long long)j->ab[i][k]);
                    if (at < n) at += (size_t)snprintf(out + at, n - at, "]");
                }
                else at += (size_t)snprintf(out + at, n - at, "%s{\"name\":%s%s%s,\"addr\":\"0x%llx\"}", i ? "," : "",
                                            j->ptr[i] ? "\"" : "", j->ptr[i] ? j->name[i] : "null", j->ptr[i] ? "\"" : "", (unsigned long long)j->ptr[i]);
            }
        if (at < n && kind == 4) {
            at += (size_t)snprintf(out + at, n - at, "],\"running\":[");
            for (int k = 0; k < j->nall && at < n; k++)
                at += (size_t)snprintf(out + at, n - at, "%s[\"0x%llx\",\"0x%llx\"]", k ? "," : "", (unsigned long long)j->all[k][0], (unsigned long long)j->all[k][1]);
        }
        if (at < n) snprintf(out + at, n - at, "],\"read_ms\":%.2f", (mono_us() - t0) / 1000.0);
    }
    logj("\"event\":\"land_read\",\"cmd\":\"%s\",\"ok\":%s,\"ms\":%.2f", cmd, ok ? "true" : "false", (mono_us() - t0) / 1000.0);
    jobl_release(j);
    return ok;
}

/* ---- seat T2 */
/* seat T2, 10 Dec: the typed_navair family's read-back (core/navair.c): the field each op's own execution stores, read from
 * the player's own task forces and air wings only, each checked as the post checks it (run_jobt). Posts nothing. */
static int be_navair_read(const char *cmd, const char *objs, char *out, size_t n) {
    const cmd_type *ct = stage2_find(&g_t.st2, cmd);
    const typed_rb *rb = navair_find(&g_t.st2.navair, cmd);
    if (!ct || !ct->ok || ct->spec->auth_kind != AUTH_HANDLE) { snprintf(out, n, "\"reason\":\"%s: no navair read-back on this build\"", cmd); return 0; }
    if (!rb || !rb->ok) { snprintf(out, n, "\"reason\":\"%s: its execution's store was not proven on this build\"", cmd); return 0; }
    jobt_t *j = (jobt_t *)calloc(1, sizeof *j);
    if (!j) return 0;
    j->n = parse_list_u64(objs, j->obj, TR_MAX);
    if (j->n <= 0) { free(j); snprintf(out, n, "\"reason\":\"objs: 1..32 hex addresses\""); return 0; }
    j->refs = 2; j->ct = ct; j->rb = rb; j->done = dispatch_semaphore_create(0);
    long long t0 = mono_us();
    dispatch_async_f(dispatch_get_main_queue(), j, run_jobt);
    if (dispatch_semaphore_wait(j->done, dispatch_time(DISPATCH_TIME_NOW, 1500 * NSEC_PER_MSEC))) {
        snprintf(out, n, "\"reason\":\"the main thread did not run the read within 1.5 s\"");
        jobt_release(j); return 0;
    }
    int ok = j->ok;
    if (!ok) snprintf(out, n, "\"reason\":\"%s\"", j->reason);
    else {
        size_t at = (size_t)snprintf(out, n, "\"cmd\":\"%s\",\"field\":\"+0x%x\",\"values\":[", cmd, rb->disp);
        for (int i = 0; i < j->n && at < n; i++)
            at += j->got[i] ? (size_t)snprintf(out + at, n - at, "%s%lld", i ? "," : "", (long long)j->val[i])
                            : (size_t)snprintf(out + at, n - at, "%snull", i ? "," : "");
        if (at < n) snprintf(out + at, n - at, "],\"read_ms\":%.2f", (mono_us() - t0) / 1000.0);
    }
    logj("\"event\":\"navair_read\",\"cmd\":\"%s\",\"ok\":%s,\"n\":%d,\"ms\":%.2f", cmd, ok ? "true" : "false", j->n, (mono_us() - t0) / 1000.0);
    jobt_release(j);
    return ok;
}

/* seat T, 10 Dec: the ground-crew read-back: for each strategic region id, whether the PLAYER keeps More Ground Crews
 * there, by the game's own lookup that the command's "can do" calls (core/typed.c). Only the player's country is asked. */
typedef struct { int refs, ok, n; char reason[120]; int32_t st[TR_MAX]; int got[TR_MAX], has[TR_MAX]; dispatch_semaphore_t done; } jobc_t;
static void jobc_release(jobc_t *j) {
    if (__atomic_sub_fetch(&j->refs, 1, __ATOMIC_ACQ_REL) == 0) { dispatch_release(j->done); free(j); }
}
static void run_jobc(void *ctx) {
    jobc_t *j = (jobc_t *)ctx;
    const crews_facts *g = &g_t.st2.typed.crews;
    uint64_t gs = 0, vp = 0, arr = 0; int32_t tag = 0, cnt = 0;
    uint64_t cf = g->country_of ? g->country_of + (uint64_t)g_slide : 0, hf = g->has_crews + (uint64_t)g_slide;
    if (killed()) snprintf(j->reason, sizeof j->reason, "kill switch");
    else if (!cf && (!g_t.fields || g->country_index != g_t.fields->country_index || g->countries != g_t.fields->countries))
        snprintf(j->reason, sizeof j->reason, "the ground-crew country lookup disagrees with the build table");
    else if (!g_gs_glob || g->gs_glob != g_gs_glob || !sq(g_gs_glob + (uint64_t)g_slide, &gs) || !sq(gs, &vp) || vp != g_vt_gs ||
             !sread(gs + g_t.st2.common.player_tag_off, &tag, 4) || tag <= 0 || !country_lookup_ok(cf) || !code_ptr(hf) ||
             !sread(gs + g->states_cnt_off, &cnt, 4) || !sq(gs + g->states_off, &arr) || cnt <= 0 || cnt > 100000)
        snprintf(j->reason, sizeof j->reason, "no loaded game with a player country and regions");
    else {
        typedef unsigned char (*has_fn)(void *, void *);
        void *pc = country_for_tag(cf, tag);
        if (!pc) snprintf(j->reason, sizeof j->reason, "the player's country did not resolve");
        else {
            for (int i = 0; i < j->n; i++) {
                uint64_t sp = 0;
                if (j->st[i] <= 0 || j->st[i] >= cnt || !sq(arr + (uint64_t)j->st[i] * 8, &sp) || !sp) continue;
                j->has[i] = ((has_fn)(uintptr_t)hf)(pc, (void *)(uintptr_t)sp) & 1; j->got[i] = 1;
            }
            j->ok = 1;
        }
    }
    dispatch_semaphore_signal(j->done);
    jobc_release(j);
}
static int be_typed_crews(const char *regions, char *out, size_t n) {
    if (!g_t.st2.typed.crews.ok) { snprintf(out, n, "\"reason\":\"the ground-crew lookup was not proven on this build\""); return 0; }
    jobc_t *j = (jobc_t *)calloc(1, sizeof *j);
    if (!j) return 0;
    j->n = parse_list_i32(regions, j->st, TR_MAX);
    if (j->n <= 0) { free(j); snprintf(out, n, "\"reason\":\"regions: 1..32 strategic region ids\""); return 0; }
    j->refs = 2; j->done = dispatch_semaphore_create(0);
    long long t0 = mono_us();
    dispatch_async_f(dispatch_get_main_queue(), j, run_jobc);
    if (dispatch_semaphore_wait(j->done, dispatch_time(DISPATCH_TIME_NOW, 1500 * NSEC_PER_MSEC))) {
        snprintf(out, n, "\"reason\":\"the main thread did not run the read within 1.5 s\"");
        jobc_release(j); return 0;
    }
    int ok = j->ok;
    if (!ok) snprintf(out, n, "\"reason\":\"%s\"", j->reason);
    else {
        size_t at = (size_t)snprintf(out, n, "\"crews\":[");
        for (int i = 0; i < j->n && at < n; i++)
            at += (size_t)snprintf(out + at, n - at, "%s{\"region\":%d,\"ground_crews\":%s}", i ? "," : "", j->st[i],
                                   !j->got[i] ? "null" : j->has[i] ? "true" : "false");
        if (at < n) snprintf(out + at, n - at, "],\"read_ms\":%.2f", (mono_us() - t0) / 1000.0);
    }
    jobc_release(j);
    return ok;
}

/* ---- end of the seat jobs */
/* bridge c9 slice 4: the player's own armies as one structure (core/armies.c). The reads run as one main-thread job
 * (between frames: one consistent moment, nothing changes while it reads); the change tracker and the JSON run on the
 * channel's thread afterwards, so the main thread only reads. Served whenever the army facts resolved: it reads only
 * the player's own divisions and groups and posts nothing. */
typedef struct { int refs, ok, n; int32_t tag; char reason[160]; army_read *r; long long main_us; dispatch_semaphore_t done; } joba_t;
static void joba_release(joba_t *j) {
    if (__atomic_sub_fetch(&j->refs, 1, __ATOMIC_ACQ_REL) == 0) { dispatch_release(j->done); free(j->r); free(j); }
}
static void run_joba(void *ctx) {
    joba_t *j = (joba_t *)ctx;
    long long t0 = mono_us();
    uint64_t gs = 0, vp = 0;
    const army_facts *af = &g_t.st2.army;
    uint64_t cf = g_t.st2.diplo.country_of + (uint64_t)g_slide;
    if (killed()) snprintf(j->reason, sizeof j->reason, "kill switch");
    else if (!af->ok) snprintf(j->reason, sizeof j->reason, "army facts unresolved on this build: %.100s", af->evidence);
    else if (!g_gs_glob || !sq(g_gs_glob + (uint64_t)g_slide, &gs) || !sq(gs, &vp) || vp != g_vt_gs ||
             !sread(gs + g_t.st2.common.player_tag_off, &j->tag, 4) || j->tag <= 0)
        snprintf(j->reason, sizeof j->reason, "no loaded game with a player country");
    else if (!country_lookup_ok(cf)) snprintf(j->reason, sizeof j->reason, "the country lookup is unresolved");
    else {
        void *pcn = country_for_tag(cf, j->tag);
        army_vts vt = {af->vt_army + (uint64_t)g_slide, af->vt_group + (uint64_t)g_slide, g_t.st2.orders.vt_order + (uint64_t)g_slide,
                       af->vt_army_group ? af->vt_army_group + (uint64_t)g_slide : 0};
        j->n = pcn ? armies_read(af, &g_t.st2.orders, sread, vt, (uint64_t)(uintptr_t)pcn, j->tag, j->r) : -1;
        j->ok = j->n >= 0;
        if (!j->ok) snprintf(j->reason, sizeof j->reason, "the player's division list is unreadable");
    }
    session_refresh_main();
    j->main_us = mono_us() - t0;
    dispatch_semaphore_signal(j->done);
    joba_release(j);
}
static armies_track g_armies_track;
static int g_armies_track_on;
static int be_armies(const char *epoch, int64_t since, char *out, size_t n) {
    joba_t *j = (joba_t *)calloc(1, sizeof *j);
    if (!j || !(j->r = (army_read *)calloc(1, sizeof *j->r))) { if (j) free(j); return 0; }
    j->refs = 2; j->done = dispatch_semaphore_create(0);
    long long t0 = mono_us();
    mj_async(j, run_joba);
    if (dispatch_semaphore_wait(j->done, dispatch_time(DISPATCH_TIME_NOW, 1500 * NSEC_PER_MSEC))) {
        snprintf(out, n, "\"reason\":\"the main thread did not run the read within 1.5 s\"");
        joba_release(j); return 0;
    }
    int ok = j->ok, w = -1;
    if (ok) {
        if (!g_armies_track_on || g_armies_track.tag != j->tag) {
            armies_track_reset(&g_armies_track, ((uint64_t)mono_us() << 16) ^ (uint64_t)getpid(), j->tag);
            g_armies_track_on = 1;
        }
        armies_track_update(&g_armies_track, j->r);
        uint64_t ep = epoch && *epoch ? strtoull(epoch, NULL, 16) : 0;
        char facts[1200]; army_facts_json(&g_t.st2.army, facts, sizeof facts);
        int head = snprintf(out, n, "\"facts\":%s,\"player_tag_id\":%d,\"main_ms\":%.2f,\"session\":\"%s\",", facts, j->tag, j->main_us / 1000.0,
                            session_kind(g_session_server));
        if (head > 0 && (size_t)head < n) w = armies_json(&g_t.st2.army, &g_armies_track, j->r, ep, since, out + head, n - (size_t)head - 32);
        if (w < 0) { ok = 0; snprintf(out, n, "\"reason\":\"the answer does not fit the channel (%d divisions): ask with since\"", j->r->nd); }
        else snprintf(out + head + w, n - (size_t)(head + w), ",\"read_ms\":%.2f", (mono_us() - t0) / 1000.0);
    } else snprintf(out, n, "\"reason\":\"%s\"", j->reason);
    logj("\"event\":\"armies_read\",\"ok\":%s,\"n\":%d,\"gen\":%u,\"since\":%lld,\"main_ms\":%.2f,\"ms\":%.2f", ok ? "true" : "false", j->n,
         g_armies_track.gen, (long long)since, j->main_us / 1000.0, (mono_us() - t0) / 1000.0);
    joba_release(j);
    return ok;
}

/* bridge c9 F73 (10 Dec): the intelligence ledger's own view of one country for the player, through the game's own
 * functions on the main thread (they assert the game-state thread): the army line's getter (1.20.1 0x10023a400:
 * observer tag, target tag, 0, &has_intel -> the printed range lo | hi << 32; has_intel 0 prints NO_INTEL) and the intel
 * level the ledger rests on (0x100238820: &{tag, index} twice, kind 0 civilian, 1 army, 2 navy, 3 air -> 0..100000, or
 * 0xffffffff when undefined). Both are pure computations over the game state (the ledger calls them every frame; the
 * noise is a hash of the date and the value, no random state is drawn). The observer is always the player. */
typedef uint64_t (*intel_army_fn)(const int32_t *obs, const int32_t *tgt, int32_t zero, uint8_t *has);
typedef uint64_t (*intel_level_fn)(const int32_t *obs, const int32_t *tgt, int32_t kind);
typedef int32_t (*intel_index_fn)(const int32_t *tag);

/* An inlined lookup is data, never a callable address. Match it to the
 * independently verified country table before using its index. */
static int tag_lookup_ok(const scan_cap *cap, uint64_t stride) {
    if (!cap->ok) return 0;
    if (!cap->extra) return code_ptr(cap->value + (uint64_t)g_slide);
    return cap->extra == stride && g_t.fields && cap->value && cap->value == g_t.fields->country_index;
}

static int ledger_values(uint64_t army, uint64_t level, int32_t tag, int32_t other,
                         uint8_t *has, int32_t *lo, int32_t *hi, int64_t levels[4]) {
    const scan_cap *cap = &g_t.intel[2];
    int32_t obs[2] = {tag, 0}, tgt[2] = {other, 0};
    if (cap->extra) {
        if (!country_index_for_tag(tag, obs + 1, NULL) || !country_index_for_tag(other, tgt + 1, NULL)) return 0;
    } else {
        intel_index_fn index = (intel_index_fn)(uintptr_t)(cap->value + (uint64_t)g_slide);
        obs[1] = index(obs);
        tgt[1] = index(tgt);
    }
    uint64_t r = ((intel_army_fn)(uintptr_t)army)(obs, tgt, 0, has);
    *lo = (int32_t)(uint32_t)r; *hi = (int32_t)(uint32_t)(r >> 32);
    for (int k = 0; k < 4; k++) {
        uint64_t v = ((intel_level_fn)(uintptr_t)level)(obs, tgt, k);
        levels[k] = v == 0xffffffffull ? -1 : (int64_t)v;
    }
    return 1;
}
typedef struct { int refs, ok; int32_t tag, target; uint8_t has; int32_t lo, hi; int64_t level[4]; char reason[160];
                 dispatch_semaphore_t done; } jobi_t;
static void jobi_release(jobi_t *j) { if (__atomic_sub_fetch(&j->refs, 1, __ATOMIC_ACQ_REL) == 0) { dispatch_release(j->done); free(j); } }
static void run_jobi(void *ctx) {
    jobi_t *j = (jobi_t *)ctx;
    uint64_t gs = 0, vp = 0, a = g_t.intel[0].value + (uint64_t)g_slide, l = g_t.intel[1].value + (uint64_t)g_slide;
    if (killed()) snprintf(j->reason, sizeof j->reason, "kill switch");
    else if (!g_t.intel[0].ok || !code_ptr(a) || !code_ptr(l) || !tag_lookup_ok(&g_t.intel[2], 4))
        snprintf(j->reason, sizeof j->reason, "the intelligence ledger's functions are unresolved on this build: %.100s", g_t.intel[0].evidence);
    else if (!g_gs_glob || !sq(g_gs_glob + (uint64_t)g_slide, &gs) || !sq(gs, &vp) || vp != g_vt_gs ||
             !g_t.st2.common.ok || !sread(gs + g_t.st2.common.player_tag_off, &j->tag, 4) || j->tag <= 0)
        snprintf(j->reason, sizeof j->reason, "no loaded game with a player country");
    else if (!(j->ok = ledger_values(a, l, j->tag, j->target, &j->has, &j->lo, &j->hi, j->level)))
        snprintf(j->reason, sizeof j->reason, "invalid intelligence country index");
    dispatch_semaphore_signal(j->done);
    jobi_release(j);
}
static int be_intel(int64_t target, char *out, size_t n) {
    jobi_t *j = (jobi_t *)calloc(1, sizeof *j);
    if (!j) return 0;
    j->refs = 2; j->target = (int32_t)target; j->done = dispatch_semaphore_create(0);
    long long t0 = mono_us();
    dispatch_async_f(dispatch_get_main_queue(), j, run_jobi);
    if (dispatch_semaphore_wait(j->done, dispatch_time(DISPATCH_TIME_NOW, 1500 * NSEC_PER_MSEC))) {
        snprintf(out, n, "\"reason\":\"the main thread did not run the read within 1.5 s\"");
        jobi_release(j); return 0;
    }
    int ok = j->ok;
    if (ok)
        snprintf(out, n, "\"player_tag_id\":%d,\"target\":%d,\"army_estimate\":{\"has_intel\":%s,\"lo\":%d,\"hi\":%d},"
                 "\"intel_level\":[%lld,%lld,%lld,%lld],\"read_ms\":%.2f", j->tag, j->target, j->has ? "true" : "false", j->lo, j->hi,
                 (long long)j->level[0], (long long)j->level[1], (long long)j->level[2], (long long)j->level[3], (mono_us() - t0) / 1000.0);
    else snprintf(out, n, "\"reason\":\"%s\"", j->reason);
    logj("\"event\":\"intel_read\",\"ok\":%s,\"target\":%d,\"ms\":%.2f", ok ? "true" : "false", j->target, (mono_us() - t0) / 1000.0);
    jobi_release(j);
    return ok;
}

/* The same ledger read for many countries in ONE main-thread job (the picture's border rows asked one job each: 13 to
 * 27 ms a country, one frame apiece). Every target runs exactly the one-target computation above. */
#define INTEL_MAX 64
typedef struct { int refs, ok, n; int32_t tag, target[INTEL_MAX]; uint8_t has[INTEL_MAX]; int32_t lo[INTEL_MAX], hi[INTEL_MAX];
                 int64_t level[INTEL_MAX][4]; char reason[160]; dispatch_semaphore_t done; } jobim_t;
static void jobim_release(jobim_t *j) { if (__atomic_sub_fetch(&j->refs, 1, __ATOMIC_ACQ_REL) == 0) { dispatch_release(j->done); free(j); } }
static void run_jobim(void *ctx) {
    jobim_t *j = (jobim_t *)ctx;
    uint64_t gs = 0, vp = 0, a = g_t.intel[0].value + (uint64_t)g_slide, l = g_t.intel[1].value + (uint64_t)g_slide;
    if (killed()) snprintf(j->reason, sizeof j->reason, "kill switch");
    else if (!g_t.intel[0].ok || !code_ptr(a) || !code_ptr(l) || !tag_lookup_ok(&g_t.intel[2], 4))
        snprintf(j->reason, sizeof j->reason, "the intelligence ledger's functions are unresolved on this build: %.100s", g_t.intel[0].evidence);
    else if (!g_gs_glob || !sq(g_gs_glob + (uint64_t)g_slide, &gs) || !sq(gs, &vp) || vp != g_vt_gs ||
             !g_t.st2.common.ok || !sread(gs + g_t.st2.common.player_tag_off, &j->tag, 4) || j->tag <= 0)
        snprintf(j->reason, sizeof j->reason, "no loaded game with a player country");
    else {
        j->ok = 1;
        for (int i = 0; i < j->n; i++)
            if (!ledger_values(a, l, j->tag, j->target[i], &j->has[i], &j->lo[i], &j->hi[i], j->level[i])) {
                j->ok = 0;
                snprintf(j->reason, sizeof j->reason, "invalid intelligence country index");
                break;
            }
    }
    dispatch_semaphore_signal(j->done);
    jobim_release(j);
}
static int be_intel_many(const char *targets, char *out, size_t n) {
    jobim_t *j = (jobim_t *)calloc(1, sizeof *j);
    if (!j) return 0;
    for (const char *s = targets; *s;) {
        char *e; long v = strtol(s, &e, 10);
        if (e == s || v <= 0 || v > 100000 || (*e && *e != ',') || j->n >= INTEL_MAX) {
            free(j); snprintf(out, n, "\"reason\":\"targets: 1..64 comma-separated tag ids\""); return 0;
        }
        j->target[j->n++] = (int32_t)v; s = *e == ',' ? e + 1 : e;
    }
    if (!j->n) { free(j); snprintf(out, n, "\"reason\":\"targets: 1..64 comma-separated tag ids\""); return 0; }
    j->refs = 2; j->done = dispatch_semaphore_create(0);
    long long t0 = mono_us();
    mj_async(j, run_jobim);
    if (dispatch_semaphore_wait(j->done, dispatch_time(DISPATCH_TIME_NOW, 1500 * NSEC_PER_MSEC))) {
        snprintf(out, n, "\"reason\":\"the main thread did not run the read within 1.5 s\"");
        jobim_release(j); return 0;
    }
    int ok = j->ok;
    if (ok) {
        size_t at = (size_t)snprintf(out, n, "\"player_tag_id\":%d,\"rows\":[", j->tag);
        for (int i = 0; i < j->n && at < n; i++)
            at += (size_t)snprintf(out + at, n - at, "%s{\"target\":%d,\"army_estimate\":{\"has_intel\":%s,\"lo\":%d,\"hi\":%d},"
                                   "\"intel_level\":[%lld,%lld,%lld,%lld]}", i ? "," : "", j->target[i], j->has[i] ? "true" : "false",
                                   j->lo[i], j->hi[i], (long long)j->level[i][0], (long long)j->level[i][1],
                                   (long long)j->level[i][2], (long long)j->level[i][3]);
        if (at < n) snprintf(out + at, n - at, "],\"read_ms\":%.2f", (mono_us() - t0) / 1000.0);
    } else snprintf(out, n, "\"reason\":\"%s\"", j->reason);
    logj("\"event\":\"intel_read\",\"ok\":%s,\"targets\":%d,\"ms\":%.2f", ok ? "true" : "false", j->n, (mono_us() - t0) / 1000.0);
    jobim_release(j);
    return ok;
}

/* surrender progress and limit as the war view shows them (coordinator 13:29): on the main thread, per tag id, the
 * country by the diplomacy family's own tag lookup (1.20.1 0x10127b0c0; its vtable must be the player's country's), then
 * the game's progress P(country) (0x10123f8a0, used by SWarBlob::GetProgress: 0..100000 of the limit) and limit
 * L(country) (0x1012639e0). Pure computations; nothing posted, nothing written. */
typedef int64_t (*sur_fn)(uint64_t country);
#define SUR_MAX 64
typedef struct { int refs, ok, n; int32_t tag, tags[SUR_MAX]; int live[SUR_MAX]; int64_t prog[SUR_MAX], lim[SUR_MAX], pprog, plim; char reason[160];
                 dispatch_semaphore_t done; } jobs_t;
static void jobs_release(jobs_t *j) { if (__atomic_sub_fetch(&j->refs, 1, __ATOMIC_ACQ_REL) == 0) { dispatch_release(j->done); free(j); } }
static void run_jobs(void *ctx) {
    jobs_t *j = (jobs_t *)ctx;
    uint64_t sl = (uint64_t)g_slide, gs = 0, vp = 0, fp = g_t.surrender[0].value + sl, fl = g_t.surrender[1].value + sl,
             fc = g_t.st2.diplo.country_of + sl, pvt = 0;
    void *pc = NULL;
    if (killed()) snprintf(j->reason, sizeof j->reason, "kill switch");
    else if (!g_t.surrender[0].ok || !code_ptr(fp) || !code_ptr(fl) || !country_lookup_ok(fc))
        snprintf(j->reason, sizeof j->reason, "the surrender functions are unresolved on this build: %.100s", g_t.surrender[0].evidence);
    else if (!g_gs_glob || !sq(g_gs_glob + sl, &gs) || !sq(gs, &vp) || vp != g_vt_gs || !g_t.st2.common.ok ||
             !sread(gs + g_t.st2.common.player_tag_off, &j->tag, 4) || j->tag <= 0 ||
             !(pc = country_for_tag(fc, j->tag)) || !sq((uint64_t)(uintptr_t)pc, &pvt))
        snprintf(j->reason, sizeof j->reason, "no loaded game with a player country");
    else {
        j->pprog = ((sur_fn)(uintptr_t)fp)((uint64_t)(uintptr_t)pc);
        j->plim = ((sur_fn)(uintptr_t)fl)((uint64_t)(uintptr_t)pc);
        for (int i = 0; i < j->n; i++) {
            void *c = country_for_tag(fc, j->tags[i]);
            uint64_t v = 0;
            if (!c || !sq((uint64_t)(uintptr_t)c, &v) || v != pvt) continue;
            j->live[i] = 1;
            j->prog[i] = ((sur_fn)(uintptr_t)fp)((uint64_t)(uintptr_t)c);
            j->lim[i] = ((sur_fn)(uintptr_t)fl)((uint64_t)(uintptr_t)c);
        }
        j->ok = 1;
    }
    dispatch_semaphore_signal(j->done);
    jobs_release(j);
}
static int be_surrender(const char *tags, char *out, size_t n) {
    jobs_t *j = (jobs_t *)calloc(1, sizeof *j);
    if (!j) return 0;
    for (const char *s = tags; *s && j->n < SUR_MAX;) {
        char *e; long v = strtol(s, &e, 10);
        if (e == s || v <= 0 || v > 100000 || (*e && *e != ',')) { free(j); snprintf(out, n, "\"reason\":\"tags: comma-separated tag ids\""); return 0; }
        j->tags[j->n++] = (int32_t)v; s = *e == ',' ? e + 1 : e;
    }
    j->refs = 2; j->done = dispatch_semaphore_create(0);
    long long t0 = mono_us();
    mj_async(j, run_jobs);
    if (dispatch_semaphore_wait(j->done, dispatch_time(DISPATCH_TIME_NOW, 1500 * NSEC_PER_MSEC))) {
        snprintf(out, n, "\"reason\":\"the main thread did not run the read within 1.5 s\"");
        jobs_release(j); return 0;
    }
    int ok = j->ok;
    if (ok) {
        size_t w = (size_t)snprintf(out, n, "\"player_tag_id\":%d,\"player\":{\"progress\":%lld,\"limit\":%lld},\"countries\":[",
                                    j->tag, (long long)j->pprog, (long long)j->plim);
        for (int i = 0; i < j->n && w < n; i++)
            w += (size_t)snprintf(out + w, n - w, "%s{\"tag_id\":%d,\"live\":%s,\"progress\":%lld,\"limit\":%lld}", i ? "," : "",
                                  j->tags[i], j->live[i] ? "true" : "false", (long long)j->prog[i], (long long)j->lim[i]);
        if (w < n) snprintf(out + w, n - w, "],\"read_ms\":%.2f", (mono_us() - t0) / 1000.0);
    } else snprintf(out, n, "\"reason\":\"%s\"", j->reason);
    logj("\"event\":\"surrender_read\",\"ok\":%s,\"n\":%d,\"ms\":%.2f", ok ? "true" : "false", j->n, (mono_us() - t0) / 1000.0);
    jobs_release(j);
    return ok;
}

/* naval dominance per strategic region (coordinator 12:36, Sealion's launch gate): the region tooltip's own functions on
 * the main thread, for the player: dom = *(region + 0xe0) (its back link dom + 8 must name the region, else the region is
 * skipped as not naval), own side 0x1025f1ac0(dom, &tag, 0), enemy side 0x1025f1bd0(dom, &tag) (value; flag in dl), the
 * player's record 0x1025f1380(dom + 0x28, &tag) (+0x18 current, +0x28 target). Values are the game's fixed point (1e5). */
typedef int64_t (*dom_own_fn)(uint64_t dom, const int32_t *tag, int32_t zero);
typedef int64_t (*dom_enemy_fn)(uint64_t dom, const int32_t *tag);
typedef uint64_t (*dom_lookup_fn)(uint64_t map, const int32_t *tag);
/* The bb4c region tooltip probes a robin-hood table by canonical country
 * index. +4 is the one-based probe distance, +8 the tag, +0x10 the record.
 * The last bucket is followed by spill entries, then the end sentinel. */
static uint64_t dominance_record(uint64_t dom, int32_t tag) {
    const scan_cap *cap = &g_t.dominance[2];
    if (!cap->extra)
        return ((dom_lookup_fn)(uintptr_t)(cap->value + (uint64_t)g_slide))(dom + 0x28, &tag);
    uint64_t buckets;
    int32_t id, mask;
    uint8_t spill;
    if (!country_index_for_tag(tag, &id, NULL) || !sq(dom + 0x28, &buckets) || !plausible(buckets) ||
        !sread(dom + 0x34, &mask, 4) || mask < 0 || !sread(dom + 0x38, &spill, 1)) return 0;
    uint64_t start = (uint32_t)(id & mask), end = (uint64_t)mask + 1 + spill;
    for (uint64_t i = start; i < end && i - start < 255; i++) {
        uint64_t row = buckets + i * cap->extra;
        int32_t key, alias;
        uint8_t distance;
        if (!sread(row + 4, &distance, 1) || distance <= i - start || !sread(row + 8, &key, 4)) break;
        if (key == tag || (country_index_for_tag(key, &alias, NULL) && alias == id)) return row + 0x10;
    }
    return 0;
}
#define DOM_MAX 64
typedef struct { int refs, ok, n; int32_t tag; uint64_t obj[DOM_MAX]; int st[DOM_MAX]; int64_t own[DOM_MAX], en[DOM_MAX], cur[DOM_MAX], tgt[DOM_MAX];
                 int rec[DOM_MAX]; char reason[160]; dispatch_semaphore_t done; } jobd_t;
static void jobd_release(jobd_t *j) { if (__atomic_sub_fetch(&j->refs, 1, __ATOMIC_ACQ_REL) == 0) { dispatch_release(j->done); free(j); } }
static void run_jobd(void *ctx) {
    jobd_t *j = (jobd_t *)ctx;
    uint64_t gs = 0, vp = 0, fo = g_t.dominance[0].value + (uint64_t)g_slide, fe = g_t.dominance[1].value + (uint64_t)g_slide;
    if (killed()) snprintf(j->reason, sizeof j->reason, "kill switch");
    else if (!g_t.dominance[0].ok || !code_ptr(fo) || !code_ptr(fe) || !tag_lookup_ok(&g_t.dominance[2], 0x58))
        snprintf(j->reason, sizeof j->reason, "the dominance tooltip's functions are unresolved on this build: %.100s", g_t.dominance[0].evidence);
    else if (!g_gs_glob || !sq(g_gs_glob + (uint64_t)g_slide, &gs) || !sq(gs, &vp) || vp != g_vt_gs ||
             !g_t.st2.common.ok || !sread(gs + g_t.st2.common.player_tag_off, &j->tag, 4) || j->tag <= 0)
        snprintf(j->reason, sizeof j->reason, "no loaded game with a player country");
    else {
        for (int i = 0; i < j->n; i++) {
            /* the region's dominance object: +0xe0 on 1.19.4.1-1.20.1, +0xe8 on 1.20.2 and later (CStrategicRegion grew by
               8 before it, JV1f 11 Dec); the slot whose object links back to the region is the one, on any build */
            static const uint64_t dom_offs[] = {0xe0, 0xe8};
            uint64_t dom = 0, back = 0; int any = 0, found = 0;
            for (size_t k = 0; k < sizeof dom_offs / sizeof dom_offs[0] && !found; k++) {
                uint64_t d = 0, b = 0;
                if (!sq(j->obj[i] + dom_offs[k], &d) || !d) continue;
                any = 1;
                if (sq(d + 8, &b) && b == j->obj[i]) { dom = d; back = b; found = 1; }
            }
            (void)back;
            if (!any) { j->st[i] = 1; continue; }                                             /* no dominance object: not naval */
            if (!found) { j->st[i] = 2; continue; }                                           /* no slot links back */
            j->own[i] = ((dom_own_fn)(uintptr_t)fo)(dom, &j->tag, 0);
            j->en[i] = ((dom_enemy_fn)(uintptr_t)fe)(dom, &j->tag);
            uint64_t rec = dominance_record(dom, j->tag);
            int64_t c = 0, g = 0;
            j->rec[i] = rec && sread(rec + 0x18, &c, 8) && sread(rec + 0x28, &g, 8);
            j->cur[i] = c; j->tgt[i] = g;
        }
        j->ok = 1;
    }
    dispatch_semaphore_signal(j->done);
    jobd_release(j);
}
static int be_dominance(const char *objs, char *out, size_t n) {
    jobd_t *j = (jobd_t *)calloc(1, sizeof *j);
    if (!j) return 0;
    for (const char *s = objs; *s && j->n < DOM_MAX;) {
        char *e; unsigned long long v = strtoull(s, &e, 16);
        if (e == s || !v) { free(j); snprintf(out, n, "\"reason\":\"objs: comma-separated hex addresses\""); return 0; }
        j->obj[j->n++] = v; s = *e == ',' ? e + 1 : e;
        if (*e && *e != ',') { free(j); snprintf(out, n, "\"reason\":\"objs: comma-separated hex addresses\""); return 0; }
    }
    j->refs = 2; j->done = dispatch_semaphore_create(0);
    long long t0 = mono_us();
    dispatch_async_f(dispatch_get_main_queue(), j, run_jobd);
    if (dispatch_semaphore_wait(j->done, dispatch_time(DISPATCH_TIME_NOW, 1500 * NSEC_PER_MSEC))) {
        snprintf(out, n, "\"reason\":\"the main thread did not run the read within 1.5 s\"");
        jobd_release(j); return 0;
    }
    int ok = j->ok;
    if (ok) {
        size_t w = (size_t)snprintf(out, n, "\"player_tag_id\":%d,\"regions\":[", j->tag);
        for (int i = 0; i < j->n && w < n; i++)
            w += (size_t)snprintf(out + w, n - w, "%s{\"obj\":\"0x%llx\",\"naval\":%s%s,\"own\":%lld,\"enemy\":%lld,\"record\":%s,\"current\":%lld,\"target\":%lld}",
                                  i ? "," : "", (unsigned long long)j->obj[i], j->st[i] ? "false" : "true",
                                  j->st[i] == 2 ? ",\"back_link\":false" : "", (long long)j->own[i], (long long)j->en[i],
                                  j->rec[i] ? "true" : "false", (long long)j->cur[i], (long long)j->tgt[i]);
        if (w < n) snprintf(out + w, n - w, "],\"read_ms\":%.2f", (mono_us() - t0) / 1000.0);
    } else snprintf(out, n, "\"reason\":\"%s\"", j->reason);
    logj("\"event\":\"dominance_read\",\"ok\":%s,\"n\":%d,\"ms\":%.2f", ok ? "true" : "false", j->n, (mono_us() - t0) / 1000.0);
    jobd_release(j);
    return ok;
}

static int be_orders(const char *group, char *out, size_t n) { return be_tree(group, out, n, 0); }
/* engineer 122: the diplomacy catalog (scan facts only; no game state is read, so no main-thread job) */
static int be_diplomacy_actions(char *out, size_t n) {
    if (!g_t.st2.common.ok) { snprintf(out, n, "\"classes\":0,\"buildable\":0,\"actions\":[],\"reason\":\"stage-2 common facts unresolved\""); return 0; }
    stage2_diplo_json(&g_t.st2, out, n);
    return 1;
}
static int be_fronts(const char *group, char *out, size_t n) { return be_tree(group, out, n, 1); }
static void be_log(const char *members) { logj("%s", members); }

/* ---- c10 seat H: post_many. Every order prepared as one stage-2 post (post2_prepare: the same rules), then ONE
 * main-thread job runs them all back to back (run_job2 each: the game's own check, then CSession::Post), so they enter
 * the game's command queue in the same frame and execute at its next command pump; then each is read back and answered
 * (post2_finish). A job the main thread did not reach in time posts nothing (its deadline) and is answered not_run. */
typedef struct {
    int refs; dispatch_semaphore_t done;
    long long queued_us, deadline_us;
    int n, requeues; job2_t **jobs;
    char reason[160];
} jobmany_t;
static void jobmany_release(jobmany_t *m) { if (__atomic_sub_fetch(&m->refs, 1, __ATOMIC_ACQ_REL) == 0) { dispatch_release(m->done); free(m->jobs); free(m); } }

static void run_jobmany(void *ctx) {
    jobmany_t *m = (jobmany_t *)ctx;
    long long now = mono_us();
    int32_t fc = -1;
    uint64_t acc = g_t.forbid.accessor + (uint64_t)g_slide;
    int *pc = code_ptr(acc) ? ((tlv_fn)(uintptr_t)acc)() : NULL;
    if (pc && sread((uint64_t)(uintptr_t)pc, &fc, 4) && (fc != 0 || mid_update()) && now + 3000 < m->deadline_us) {
        m->requeues++; /* not a point where the UI could post: the next pump */
        dispatch_after_f(dispatch_time(DISPATCH_TIME_NOW, 1 * NSEC_PER_MSEC), dispatch_get_main_queue(), m, run_jobmany);
        return;
    }
    /* each job checks everything again itself (and answers why it did not post) */
    for (int k = 0; k < m->n; k++) if (m->jobs[k]) run_job2(m->jobs[k]);
    dispatch_semaphore_signal(m->done);
    jobmany_release(m);
}

static int be_post_many(int n, const ipc_order *orders, char *frags, size_t fragcap, int *oks, int *unexplained, long id,
                        char *out, size_t outn) {
    jobmany_t *m = (jobmany_t *)calloc(1, sizeof *m);
    if (!m) return 0;
    m->jobs = (job2_t **)calloc((size_t)n, sizeof *m->jobs);
    if (!m->jobs) { free(m); return 0; }
    long long t0 = mono_us();
    int prepared = 0;
    for (int k = 0; k < n; k++) {
        const ipc_order *o = &orders[k];
        job2_t *j = post2_prepare(o->op, o->objs, o->vals, o->obj2, o->provs, o->divs, o->flag, id, frags + (size_t)k * fragcap, fragcap);
        if (!j) { oks[k] = 0; continue; }
        j->done = dispatch_semaphore_create(0);
        j->queued_us = t0; j->deadline_us = t0 + 1000000;
        m->jobs[k] = j; prepared++;
    }
    m->n = n; m->refs = 2; m->done = dispatch_semaphore_create(0);
    m->queued_us = t0; m->deadline_us = t0 + 1000000;
    if (prepared) dispatch_async_f(dispatch_get_main_queue(), m, run_jobmany);
    else { dispatch_semaphore_signal(m->done); m->refs = 1; }
    int ran = !dispatch_semaphore_wait(m->done, dispatch_time(DISPATCH_TIME_NOW, 1500 * NSEC_PER_MSEC));
    long long main_us = mono_us() - t0;
    int posted_whole = 0;
    for (int k = 0; k < n; k++) {
        job2_t *j = m->jobs[k];
        if (!j) continue;
        char *f = frags + (size_t)k * fragcap;
        /* a job run_job2 put back to the next pump (the session was executing) may still finish: wait for it until 1.5 s
         * after the start; its own deadline (1 s) is past by then, so a job answered not_run can never post later */
        long long left_us = t0 + 1500000 - mono_us();
        if (!ran || dispatch_semaphore_wait(j->done, dispatch_time(DISPATCH_TIME_NOW, (left_us > 0 ? left_us : 0) * NSEC_PER_USEC))) {
            /* not run: the job keeps its references; its deadline stops it from posting later */
            snprintf(f, fragcap, "\"op\":\"%s\",\"result\":\"not_run\",\"stage\":\"none\",\"reason\":\"the main thread did not run the batch within 1.5 s\"", orders[k].op);
            oks[k] = 0;
            continue;
        }
        j->rb_batch = 1;
        oks[k] = post2_finish(j, orders[k].op, id, t0, f, fragcap, &unexplained[k]);
        posted_whole += oks[k];
    }
    snprintf(out, outn, "\"main_ms\":%.2f,\"requeues\":%d,\"prepared\":%d,\"posted_whole\":%d,\"total_ms\":%.2f",
             main_us / 1000.0, m->requeues, prepared, posted_whole, (mono_us() - t0) / 1000.0);
    int checks = 0;
    for (int k = 0; k < n; k++) if (m->jobs[k] && (m->jobs[k]->flag == 2 || m->jobs[k]->flag == 3)) checks++;
    /* the order kinds the batch carried, each once with its count, in first-seen order (log only) */
    char kinds[512];
    size_t kl = 0;
    kinds[0] = 0;
    for (int k = 0; k < n; k++) {
        const char *op = orders[k].op;
        int seen = 0, count = 0;
        for (int q = 0; q < k && !seen; q++) seen = strcmp(orders[q].op, op) == 0;
        if (seen) continue;
        for (int q = k; q < n; q++) count += strcmp(orders[q].op, op) == 0;
        int safe = op[0] != 0;
        for (const char *c = op; *c && safe; c++) safe = (*c >= 'a' && *c <= 'z') || (*c >= '0' && *c <= '9') || *c == '.' || *c == '_';
        if (!safe) continue;
        int w = snprintf(kinds + kl, sizeof kinds - kl, "%s%s:%d", kl ? "," : "", op, count);
        if (w < 0 || (size_t)w >= sizeof kinds - kl) break;
        kl += (size_t)w;
    }
    logj("\"event\":\"post_many\",\"id\":%ld,\"orders\":%d,\"checks\":%d,\"prepared\":%d,\"posted_whole\":%d,\"main_ms\":%.2f,\"ran\":%s,\"kinds\":\"%s\"", id, n, checks,
         prepared, posted_whole, main_us / 1000.0, ran ? "true" : "false", kinds);
    jobmany_release(m);
    return ran;
}

/* ---- c10 seat H: the coherent image capture (core/capture.h). The runtime creates a POSIX shared-memory segment
 * (owner-only, named /hoi4c-<pid>-<hex>), writes the chunk list (chunk 0 = the game date, the hour stamp) and asks
 * "capture" with the segment's name. ONE main-thread job, run only while the engine's forbid counter is 0 (the
 * simulation is not running), copies every chunk into the segment and marks the ones that changed. Reads only; the
 * only bytes written are in the runtime's own segment. Fast copy: a chunk inside a readable region of the process
 * (checked once per region per capture with vm_region) is copied with memcpy, but only with HOI4_CAPTURE_MEMCPY=1:
 * another game thread could unmap a region between the check and the copy, and a fault would end the game; the
 * default reads every chunk with sread (vm_read_overwrite: a vanished page is an error, never a crash). */
static struct { char name[40]; uint8_t *base; size_t size; } g_cap;
static struct { uint64_t lo, hi; } g_cap_region;
static int g_cap_memcpy = -1;

static int cap_region_readable(uint64_t a, size_t n) {
    if (a >= g_cap_region.lo && a + n <= g_cap_region.hi) return 1;
    vm_address_t addr = (vm_address_t)a; vm_size_t size = 0;
    vm_region_basic_info_data_64_t info; mach_msg_type_number_t cnt = VM_REGION_BASIC_INFO_COUNT_64; mach_port_t obj = 0;
    if (vm_region_64(mach_task_self(), &addr, &size, VM_REGION_BASIC_INFO_64, (vm_region_info_t)&info, &cnt, &obj) != KERN_SUCCESS)
        return 0;
    if (addr > a || !(info.protection & VM_PROT_READ)) return 0;
    g_cap_region.lo = addr; g_cap_region.hi = addr + size;
    return a + n <= g_cap_region.hi;
}

static int cap_read(uint64_t a, void *buf, size_t n) {
    if (!plausible(a) || !plausible(a + n)) return 0;
    if (g_cap_memcpy && cap_region_readable(a, n)) { memcpy(buf, (const void *)(uintptr_t)a, n); return 1; }
    return sread(a, buf, n);
}

/* One capture into a mapped segment, on the main thread at a safe point (the caller checked the forbid count). */
static const char *cap_do(uint8_t *base, size_t size, uint32_t *us) {
    cap_header *h = (cap_header *)base;
    const char *bad = cap_check(h, size);
    if (bad) return bad;
    const cap_chunk *c = (const cap_chunk *)(base + cap_chunks_off());
    int32_t hb = 0, ha = 0;
    if (h->nchunks == 0 || c[0].len < 4 || !cap_read(c[0].addr, &hb, 4)) return "chunk 0 (the hour stamp) unreadable";
    static uint8_t scratch[1 << 20];
    if (g_cap_memcpy < 0) { const char *e = getenv("HOI4_CAPTURE_MEMCPY"); g_cap_memcpy = e && !strcmp(e, "1"); }
    g_cap_region.lo = g_cap_region.hi = 0; /* regions checked again every capture */
    long long t0 = mono_us();
    if (cap_copy(base, size, cap_read, scratch, sizeof scratch)) return "the copy refused the segment";
    cap_read(c[0].addr, &ha, 4);
    *us = (uint32_t)(mono_us() - t0);
    h->hour_before = hb; h->hour_after = ha; h->capture_us = *us;
    return NULL;
}

typedef struct {
    int refs; dispatch_semaphore_t done;
    long long queued_us, deadline_us;
    int ok, requeues; int32_t forbid;
    char reason[200];
    uint32_t capture_us;
} jobcap_t;
static void jobcap_release(jobcap_t *j) { if (__atomic_sub_fetch(&j->refs, 1, __ATOMIC_ACQ_REL) == 0) { dispatch_release(j->done); free(j); } }

static void run_jobc_capture(void *ctx) {
    jobcap_t *j = (jobcap_t *)ctx;
    long long now = mono_us();
    if (killed()) { snprintf(j->reason, sizeof j->reason, "kill switch"); goto out; }
    if (now > j->deadline_us) { snprintf(j->reason, sizeof j->reason, "expired before the main thread ran it"); goto out; }
    {
        uint64_t acc = g_t.forbid.accessor + (uint64_t)g_slide;
        int *pc = code_ptr(acc) ? ((tlv_fn)(uintptr_t)acc)() : NULL;
        int32_t fc = -1;
        if (!pc || !sread((uint64_t)(uintptr_t)pc, &fc, 4)) { snprintf(j->reason, sizeof j->reason, "thread-forbid count unreadable"); goto out; }
        j->forbid = fc;
        int mid = fc == 0 && mid_update();
        if (fc != 0 || mid) {
            if (now + 3000 < j->deadline_us) {
                j->requeues++;
                dispatch_after_f(dispatch_time(DISPATCH_TIME_NOW, 1 * NSEC_PER_MSEC), dispatch_get_main_queue(), j, run_jobc_capture);
                return;
            }
            snprintf(j->reason, sizeof j->reason, mid ? "the game stayed inside an update until the deadline"
                                                      : "game-state access forbidden on the main thread until the deadline");
            goto out;
        }
    }
    {
        const char *bad = cap_do(g_cap.base, g_cap.size, &j->capture_us);
        if (bad) { snprintf(j->reason, sizeof j->reason, "%s", bad); goto out; }
        j->ok = 1;
    }
out:
    dispatch_semaphore_signal(j->done);
    jobcap_release(j);
}

/* ---- c10 seat H: the producer and the event ring (CONTRACT v2 items 1 and 3). A main-queue timer (no hook: the main
 * queue runs between frames) reads the date every `every_ms`; at a safe point (forbid count 0) a new game hour appends
 * EV_HOUR (and EV_DAY at a new day) to the runtime's event ring, captures the runtime's segment when one is given
 * (EV_CAPTURE: the image of this hour is ready) and posts the runtime's named semaphore, so the runtime sleeps until
 * the game moved. Pause and speed changes are events too. Reads only; writes only the runtime's two segments. */
typedef struct {
    int on;
    dispatch_source_t timer;
    uint8_t *ring; size_t ring_size;
    uint8_t *cap; size_t cap_size;
    sem_t *wake;
    int32_t last_hour; int last_paused, last_speed, primed;
    uint64_t ticks, unsafe_ticks, mid_update_ticks, captures, events; uint32_t cap_us_max; uint64_t cap_us_sum;
    char why[120];
} producer_t;
static producer_t g_prod;

static void prod_event(uint32_t kind, int32_t hour, uint64_t a, uint64_t b) {
    if (g_prod.ring && ring_push(g_prod.ring, g_prod.ring_size, kind, hour, a, b)) g_prod.events++;
}

/* A new game hour reached (main thread, safe point): the hour and day events, the capture of the runtime's segment and
 * the wake. The producer's timer calls it; so must any op that advances hours itself (seat A's lockstep clock calls it
 * once per request, after its last hour, with the request's sequence in `lockstep`, so the reply to "advance K
 * hours" is this one capture and its events). */
static void prod_hour(int32_t hour) {
    if (!g_prod.on) return;
    int32_t was = g_prod.last_hour;
    g_prod.last_hour = hour;
    prod_event(EV_HOUR, hour, (uint64_t)(int64_t)was, 0);
    if (hour / 24 != was / 24) prod_event(EV_DAY, hour, (uint64_t)(hour / 24), 0);
    if (g_prod.cap) {
        uint32_t us = 0;
        const char *bad = cap_do(g_prod.cap, g_prod.cap_size, &us);
        if (!bad) {
            const cap_header *h = (const cap_header *)g_prod.cap;
            g_prod.captures++; g_prod.cap_us_sum += us; if (us > g_prod.cap_us_max) g_prod.cap_us_max = us;
            prod_event(EV_CAPTURE, hour, h->generation, h->ndirty);
        } else snprintf(g_prod.why, sizeof g_prod.why, "capture: %s", bad);
    }
    if (g_prod.wake) sem_post(g_prod.wake);
    ipc_bundle_hour(hour); /* starts the hour's bundle off this handler when a core asks bundles; never waits */
}

static void prod_tick(void *ctx) {
    (void)ctx;
    if (!g_prod.on) return;
    if (killed()) { g_prod.on = 0; snprintf(g_prod.why, sizeof g_prod.why, "kill switch"); return; }
    g_prod.ticks++;
    uint64_t acc = g_t.forbid.accessor + (uint64_t)g_slide;
    int *pc = code_ptr(acc) ? ((tlv_fn)(uintptr_t)acc)() : NULL;
    int32_t fc = -1;
    if (!pc || !sread((uint64_t)(uintptr_t)pc, &fc, 4) || fc != 0) { g_prod.unsafe_ticks++; return; }
    if (mid_update()) { g_prod.mid_update_ticks++; return; } /* a pumped frame inside an update: the next tick */
    reads_t r;
    if (!do_reads(&r) || !r.has_date) return;
    int woke = 0;
    if (!g_prod.primed) { g_prod.primed = 1; g_prod.last_hour = r.date; g_prod.last_paused = r.paused; g_prod.last_speed = r.speed; return; }
    if (r.paused != g_prod.last_paused) { prod_event(r.paused ? EV_PAUSED : EV_RESUMED, r.date, 0, 0); g_prod.last_paused = r.paused; woke = 1; }
    if (r.speed != g_prod.last_speed) { prod_event(EV_SPEED, r.date, (uint64_t)r.speed, 0); g_prod.last_speed = r.speed; woke = 1; }
    if (r.date != g_prod.last_hour) { prod_hour(r.date); woke = 0; }
    if (woke && g_prod.wake) sem_post(g_prod.wake);
}

static void prod_cancelled(void *ctx) { dispatch_semaphore_signal((dispatch_semaphore_t)ctx); }

static void prod_stop(void) {
    g_prod.on = 0; /* a tick already queued returns at once */
    if (g_prod.timer) {
        dispatch_source_t t = g_prod.timer;
        g_prod.timer = NULL;
        dispatch_semaphore_t gone = dispatch_semaphore_create(0);
        dispatch_set_context(t, gone);
        dispatch_source_set_cancel_handler_f(t, prod_cancelled);
        dispatch_source_cancel(t);
        /* the handler runs on the main queue: wait for it, so no tick uses a mapping we unmap below */
        if (dispatch_semaphore_wait(gone, dispatch_time(DISPATCH_TIME_NOW, 2000 * NSEC_PER_MSEC))) {
            /* the main thread did not get to it (a long frame, a load): keep the mappings (a small leak) rather
             * than unmap what a late tick might still touch; the next produce maps new ones */
            g_prod.ring = NULL; g_prod.cap = NULL; g_prod.wake = NULL;
            logj("\"event\":\"produce_stop_late\"");
            return;
        }
        dispatch_release(t);
        dispatch_release(gone);
    }
    g_prod.on = 0;
    if (g_prod.ring) { munmap(g_prod.ring, g_prod.ring_size); g_prod.ring = NULL; }
    if (g_prod.cap) { munmap(g_prod.cap, g_prod.cap_size); g_prod.cap = NULL; }
    if (g_prod.wake) { sem_close(g_prod.wake); g_prod.wake = NULL; }
}

/* map one of the runtime's owner-only segments named /<prefix>... */
static uint8_t *map_own_segment(const char *name, const char *prefix, size_t *size) {
    size_t len = strlen(name), pl = strlen(prefix);
    int good = len > pl && len < 40 && !strncmp(name, prefix, pl);
    for (size_t i = 1; good && i < len; i++) good = isalnum((unsigned char)name[i]) || name[i] == '-';
    if (!good) return NULL;
    int fd = shm_open(name, O_RDWR, 0);
    struct stat st;
    if (fd < 0 || fstat(fd, &st) || st.st_uid != getuid() || (st.st_mode & 077) || st.st_size < 32 || st.st_size > (off_t)256 << 20) {
        if (fd >= 0) close(fd);
        return NULL;
    }
    void *m = mmap(NULL, (size_t)st.st_size, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
    close(fd);
    if (m == MAP_FAILED) return NULL;
    *size = (size_t)st.st_size;
    return (uint8_t *)m;
}

static int be_produce(int on, const char *ring, const char *wake, const char *segment, int64_t every_ms, char *out, size_t n) {
    prod_stop();
    if (!on) { snprintf(out, n, "\"producing\":false"); return 1; }
    memset(&g_prod, 0, sizeof g_prod);
    g_prod.ring = map_own_segment(ring, "/hoi4e-", &g_prod.ring_size);
    if (!g_prod.ring || ring_check((const ring_header *)g_prod.ring, g_prod.ring_size)) {
        prod_stop(); snprintf(out, n, "\"reason\":\"ring: not the user's own owner-only /hoi4e- segment, or not a ring\""); return 0;
    }
    if (segment && *segment) {
        g_prod.cap = map_own_segment(segment, "/hoi4c-", &g_prod.cap_size);
        if (!g_prod.cap || cap_check((const cap_header *)g_prod.cap, g_prod.cap_size)) {
            prod_stop(); snprintf(out, n, "\"reason\":\"segment: not the user's own owner-only /hoi4c- capture segment\""); return 0;
        }
    }
    if (wake && *wake) {
        if (strncmp(wake, "/hoi4w-", 7) || strlen(wake) > 30) { prod_stop(); snprintf(out, n, "\"reason\":\"wake: a semaphore named /hoi4w-...\""); return 0; }
        g_prod.wake = sem_open(wake, 0);
        if (g_prod.wake == SEM_FAILED) { g_prod.wake = NULL; prod_stop(); snprintf(out, n, "\"reason\":\"wake: the semaphore does not exist\""); return 0; }
    }
    if (every_ms < 2 || every_ms > 1000) every_ms = 5;
    g_prod.timer = dispatch_source_create(DISPATCH_SOURCE_TYPE_TIMER, 0, 0, dispatch_get_main_queue());
    if (!g_prod.timer) { prod_stop(); snprintf(out, n, "\"reason\":\"no timer\""); return 0; }
    dispatch_source_set_event_handler_f(g_prod.timer, prod_tick);
    dispatch_source_set_timer(g_prod.timer, dispatch_time(DISPATCH_TIME_NOW, 0), (uint64_t)every_ms * NSEC_PER_MSEC, NSEC_PER_MSEC);
    g_prod.on = 1;
    dispatch_resume(g_prod.timer);
    snprintf(out, n, "\"producing\":true,\"every_ms\":%lld,\"capture\":%s,\"wake\":%s", (long long)every_ms,
             g_prod.cap ? "true" : "false", g_prod.wake ? "true" : "false");
    logj("\"event\":\"produce\",\"on\":true,\"every_ms\":%lld,\"capture\":%s", (long long)every_ms, g_prod.cap ? "true" : "false");
    return 1;
}

/* the producer's counters (hello-free diagnostics for the bed) */
static int be_produce_stats(char *out, size_t n) {
    snprintf(out, n, "\"producing\":%s,\"ticks\":%llu,\"unsafe_ticks\":%llu,\"captures\":%llu,\"events\":%llu,\"capture_us_max\":%u,"
             "\"capture_us_mean\":%.1f,\"why\":\"%s\",\"mid_update_ticks\":%llu", g_prod.on ? "true" : "false", (unsigned long long)g_prod.ticks,
             (unsigned long long)g_prod.unsafe_ticks, (unsigned long long)g_prod.captures, (unsigned long long)g_prod.events,
             g_prod.cap_us_max, g_prod.captures ? (double)g_prod.cap_us_sum / (double)g_prod.captures : 0.0, g_prod.why,
             (unsigned long long)g_prod.mid_update_ticks);
    return 1;
}

static int be_capture(const char *name, char *out, size_t n) {
    size_t len = strlen(name);
    int good = len > 7 && len < sizeof g_cap.name && !strncmp(name, "/hoi4c-", 7);
    for (size_t i = 1; good && i < len; i++) good = isalnum((unsigned char)name[i]) || name[i] == '-';
    if (!good) { snprintf(out, n, "\"reason\":\"segment: a name /hoi4c-<letters, digits, dashes>\""); return 0; }
    if (strcmp(g_cap.name, name)) {
        if (g_cap.base) { munmap(g_cap.base, g_cap.size); g_cap.base = NULL; g_cap.name[0] = 0; }
        int fd = shm_open(name, O_RDWR, 0);
        struct stat st;
        if (fd < 0 || fstat(fd, &st) || st.st_uid != getuid() || (st.st_mode & 077) || st.st_size < (off_t)sizeof(cap_header)) {
            if (fd >= 0) close(fd);
            snprintf(out, n, "\"reason\":\"segment: not found, not the user's own, not owner-only or too small\""); return 0;
        }
        void *m = mmap(NULL, (size_t)st.st_size, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
        close(fd);
        if (m == MAP_FAILED) { snprintf(out, n, "\"reason\":\"segment: mmap failed\""); return 0; }
        g_cap.base = (uint8_t *)m; g_cap.size = (size_t)st.st_size; snprintf(g_cap.name, sizeof g_cap.name, "%s", name);
    }
    jobcap_t *j = (jobcap_t *)calloc(1, sizeof *j);
    if (!j) return 0;
    j->refs = 2; j->done = dispatch_semaphore_create(0);
    j->queued_us = mono_us(); j->deadline_us = j->queued_us + 1000000;
    dispatch_async_f(dispatch_get_main_queue(), j, run_jobc_capture);
    if (dispatch_semaphore_wait(j->done, dispatch_time(DISPATCH_TIME_NOW, 1500 * NSEC_PER_MSEC))) {
        snprintf(out, n, "\"reason\":\"the main thread did not run the capture within 1.5 s\"");
        jobcap_release(j); return 0;
    }
    cap_header *h = (cap_header *)g_cap.base;
    int ok = j->ok;
    if (ok)
        snprintf(out, n, "\"generation\":%llu,\"nread\":%u,\"ndirty\":%u,\"nfailed\":%u,\"capture_us\":%u,\"hour_before\":%d,\"hour_after\":%d,\"bytes\":%llu,\"wait_us\":%lld,\"requeues\":%d,\"memcpy\":%s",
                 (unsigned long long)h->generation, h->nread, h->ndirty, h->nfailed, h->capture_us, h->hour_before, h->hour_after,
                 (unsigned long long)h->data_bytes, mono_us() - j->queued_us - j->capture_us, j->requeues, g_cap_memcpy ? "true" : "false");
    else snprintf(out, n, "\"reason\":\"%s\"", j->reason);
    logj("\"event\":\"capture\",\"ok\":%s,\"us\":%u,\"requeues\":%d", ok ? "true" : "false", j->capture_us, j->requeues);
    jobcap_release(j);
    return ok;
}

#include "testload.inc" /* test-bed save load */
#include "orderready.inc" /* order readiness */
#include "witness.inc" /* the start probe's witness */
#include "decisions.inc" /* the decisions read without the view */

/* the main thread of the game: every main-thread read queues through mj_async (core/mainjob.h) */
static void mj_main(void *ctx, mj_fn fn) { dispatch_async_f(dispatch_get_main_queue(), ctx, fn); }
static void *ipc_thread(void *arg) {
    pthread_setname_np("hoi4-live-inproc-ipc");
    static const ipc_backend be = {be_hello, be_read, be_probe, be_post_speed, be_post2, be_orders, be_fronts, be_mios, be_diplomacy_actions, killed, be_log, be_armies, be_intel, be_dominance, be_surrender,
        /* ---- seat T */
        be_raids, be_typed_read, be_typed_crews,
        /* ---- seat T3 */
        be_land_read,
        /* ---- seat T2 */
        be_navair_read,
        /* ---- c10 seat H */
        be_capture, be_post_many, be_produce, be_produce_stats,
        /* ---- test-bed save load */
        be_load_save,
        /* ---- order readiness */
        be_order_ready,
        /* ---- the clock's pause */
        be_post_pause, be_intel_many,
        /* ---- the decisions read */
        be_decisions,
        /* ---- the start probe's witness */
        be_witness};
    mj_set_dispatch(mj_main);
    ipc_serve((const char *)arg, &be, &g_policy);
    return NULL;
}

/* The main executable's dyld image index: the image whose header is MH_EXECUTE, never index 0 by assumption. dyld4
 * lists an inserted library ahead of a main executable built for macOS 13 or later (1.20.3.0, minos 13.0: image 0 is
 * this module, image 1 the game); a minos 10.14 game (1.20.2.0 and earlier) is still image 0. -1: none found. */
static int main_image(void) {
    uint32_t n = _dyld_image_count();
    for (uint32_t i = 0; i < n; i++) {
        const struct mach_header *h = _dyld_get_image_header(i);
        if (h && h->filetype == MH_EXECUTE) return (int)i;
    }
    return -1;
}

static int factory_matches(const char *symbol, uint64_t slot, uint64_t factory, const char *what) {
    uint64_t expected = factory + (uint64_t)g_slide, observed = 0;
    void *exported = dlsym(RTLD_DEFAULT, symbol);
    int match = exported ? (uint64_t)(uintptr_t)exported == expected :
                slot && sq(slot + (uint64_t)g_slide, &observed) && observed == expected;
    logj("\"event\":\"%s\",\"what\":\"%s\",\"match\":%s",
         !exported && slot ? "registration_check" : "dlsym_check", what, match ? "true" : "false");
    return match;
}

static void *worker(void *arg) {
    (void)arg;
    pthread_setname_np("hoi4-live-inproc");
    const char *d = getenv("HOI4_INPROC_DELAY_S");
    unsigned delay = d ? (unsigned)atoi(d) : 20;
    sleep(delay); /* let the game finish starting before any work */
    if (killed()) { logj("\"event\":\"inert\",\"reason\":\"kill switch\""); return NULL; }

    caps_table *t = &g_t;
    long long t0 = now_ms();
    int mi = main_image();
    if (mi < 0) { logj("\"event\":\"inert\",\"reason\":\"no main executable image\""); return NULL; }
    g_slide = _dyld_get_image_vmaddr_slide((uint32_t)mi);
    if (!scan_image_open_process(&g_im, _dyld_get_image_header((uint32_t)mi), g_slide)) {
        logj("\"event\":\"inert\",\"reason\":\"main image is not an x86_64 Mach-O the scanner can read\"");
        return NULL;
    }
    int resolved = caps_resolve(&g_im, t);
    /* ---- test-bed save load */
    testload_scan(&g_im, &g_load);
    /* ---- order readiness */
    oready_scan(&g_im, &g_oready);
    logj("\"event\":\"order_ready_scan\",\"ok\":%s,\"evidence\":\"%s\"", g_oready.ok ? "true" : "false", g_oready.evidence);
    logj("\"event\":\"order_caps_scan\",\"ok\":%s,\"evidence\":\"%s\"", g_oready.caps_ok ? "true" : "false", g_oready.cap_evidence);
    logj("\"event\":\"load_save_scan\",\"ok\":%s,\"lock\":%s,\"evidence\":\"%s\"", g_load.ok ? "true" : "false", g_testbed_lock ? "true" : "false", g_load.evidence);
    long long t1 = now_ms();
    static char js[65536];
    logj("\"event\":\"capabilities\",\"resolved\":%d,\"of\":%d,\"scan_ms\":%lld,\"slide\":\"0x%llx\",\"table\":%s",
         resolved, CAP_COUNT, t1 - t0, (unsigned long long)g_slide, caps_json(&g_im, t, js, sizeof js));
    { /* per-build cache, read by `doctor`; the module rescans every start (the scan is cheap), so a stale cache is harmless */
        char p[1200], dir[1024];
        const char *c = getenv("HOI4_INPROC_CACHE");
        snprintf(dir, sizeof dir, "%s", c ? c : g_log_path);
        if (!c) { char *s = strrchr(dir, '/'); if (s) *s = 0; }
        snprintf(p, sizeof p, "%s/inproc-caps-%s.json", dir, g_im.uuid);
        int fd = open(p, O_WRONLY | O_CREAT | O_TRUNC, 0600);
        if (fd >= 0) { ssize_t w = write(fd, js, strlen(js)); (void)w; close(fd); }
    }
    /* bb4c hides Create. Compare the scanned factory with the live registry entry
     * written by that class's initializer. Exported factories still require dlsym. */
    if (t->cap[CAP_RESEARCH_FACTORY].ok) {
        const scan_cap *f = &t->cap[CAP_RESEARCH_FACTORY];
        int m = factory_matches("_ZN14CCommandHelperI19CSetResearchCommandE18CommandRegistrator6CreateEv",
                                f->registration, f->value, "research_factory");
        if (!m) t->cap[CAP_RESEARCH_FACTORY].ok = 0;
    }
    if (t->speed.ok) {
        int m = factory_matches("_ZN14CCommandHelperI20CSetGameSpeedCommandE18CommandRegistrator6CreateEv",
                                t->speed.registration, t->speed.factory, "speed_factory");
        if (!m) { t->speed.ok = 0; t->cap[CAP_SPEED_CMD].ok = 0; }
    }
    if (!t->cap[CAP_GAMESTATE_VTABLE].ok || !t->cap[CAP_IDLER_VTABLE].ok) {
        logj("\"event\":\"inert\",\"reason\":\"roots unresolved: reads off\"");
        return NULL;
    }
    /* STAGE 1 policy: posting needs the launcher's explicit opt-in AND every stage-1 capability on this build */
    const char *sock = g_sock_env[0] ? g_sock_env : NULL, *optin = g_post_env[0] ? g_post_env : NULL;
    /* bridge c9: the build gate, the opt-in and the stage-1 capabilities decide posting, in that order (core/policy.c) */
    policy_init(&g_policy, t, g_im.uuid, optin);
    { const char *fast = getenv("HOI4_INPROC_FAST"); if (fast && !strcmp(fast, "1")) policy_fast(&g_policy); }
    { const char *rb = getenv("HOI4_INPROC_READS_BESIDE_POSTS"); g_policy.reads_beside_posts = !(rb && !strcmp(rb, "0"));
      logj("\"event\":\"locks\",\"reads_beside_posts\":%s", g_policy.reads_beside_posts ? "true" : "false"); }
    logj("\"event\":\"post_policy\",\"build_verified\":%s,\"build\":\"%s\",\"enabled\":%s,\"reason\":\"%s\",\"speed\":%s,\"production\":\"%s\",\"air\":\"%s\",\"min_interval_ms\":%ld,\"max_per_minute\":%d",
         g_policy.build_verified ? "true" : "false", g_policy.build, g_policy.post_enabled ? "true" : "false", g_policy.post_off_reason, g_policy.fam_on[0] ? "true" : "false",
         g_policy.fam_reason[1], g_policy.fam_reason[2], g_policy.min_interval_ms, g_policy.max_per_minute);

    uint64_t *cand; unsigned *refs;
    size_t nc = scan_global_candidates(&g_im, 200, &cand, &refs);
    g_vt_gs = t->cap[CAP_GAMESTATE_VTABLE].value + (uint64_t)g_slide;
    g_vt_idler = t->cap[CAP_IDLER_VTABLE].value + (uint64_t)g_slide;
    int loaded = 0, polls = 0, ipc_started = 0;
    static char sockp[1024];
    reads_t last; memset(&last, 0, sizeof last);
    long long last_log = 0;
    logj("\"event\":\"waiting\",\"global_candidates\":%zu", nc);
    for (;;) {
        sleep(2);
        polls++;
        if (killed()) { logj("\"event\":\"inert\",\"reason\":\"kill switch\""); break; }
        if (!g_gs_glob || !g_idler_glob) { /* roots by dynamic type: the global whose object's vtable is the RTTI-found one */
            uint64_t ggs = 0, gid = 0;
            for (size_t i = 0; i < nc; i++) {
                uint64_t p, vp;
                if (!sq(cand[i] + (uint64_t)g_slide, &p) || !plausible(p) || !sq(p, &vp)) continue;
                if (vp == g_vt_gs && !ggs) ggs = cand[i];
                if (vp == g_vt_idler && !gid) gid = cand[i];
            }
            if (ggs && gid) {
                g_gs_glob = ggs; g_idler_glob = gid;
                logj("\"event\":\"roots\",\"gamestate_global\":\"0x%llx\",\"idler_global\":\"0x%llx\","
                     "\"idler_is_queue_root\":%s,\"gamestate_is_execute_global\":%s,\"polls\":%d",
                     (unsigned long long)ggs, (unsigned long long)gid, gid == t->cap[CAP_QUEUE_ROOT].value ? "true" : "false",
                     ggs == t->speed.gs_global ? "true" : "false", polls);
                if (gid != t->cap[CAP_QUEUE_ROOT].value || ggs != t->speed.gs_global) {
                    g_policy.post_enabled = 0;
                    snprintf(g_policy.post_off_reason, sizeof g_policy.post_off_reason, "roots by dynamic type differ from the scanned globals");
                }
            }
            continue;
        }
        if (sock && *sock && !ipc_started && strlen(sock) < sizeof sockp) { /* the channel starts once a game is loaded */
            snprintf(sockp, sizeof sockp, "%s", sock);
            pthread_t th; pthread_attr_t a;
            pthread_attr_init(&a); pthread_attr_setdetachstate(&a, PTHREAD_CREATE_DETACHED);
            if (pthread_create(&th, &a, ipc_thread, sockp)) logj("\"event\":\"ipc_off\",\"reason\":\"no thread\"");
            pthread_attr_destroy(&a);
            ipc_started = 1;
        }
        reads_t r;
        if (!do_reads(&r)) { if (loaded == 1) { logj("\"event\":\"not_in_game\""); loaded = 0; } continue; }
        if (!g_t.fields && !loaded) logj("\"event\":\"reads_partial\",\"reason\":\"no field table for this build: speed only\"");
        long long now = now_ms();
        int changed = r.speed != last.speed || r.paused != last.paused || r.tag != last.tag;
        long long every = polls < 300 ? 10000 : 60000; /* every 10 s for the first 10 minutes, then every minute */
        if (loaded != 1 || changed || now - last_log >= every) {
            char b[400]; reads_json(&r, b, sizeof b);
            logj("\"event\":\"%s\",%s", loaded != 1 ? "game_loaded" : "read", b);
            last_log = now;
        }
        loaded = 1;
        last = r;
    }
    free(cand); free(refs);
    return NULL;
}

__attribute__((constructor)) static void inproc_load(void) {
    int mi = main_image(); /* not image 0: see main_image() */
    const char *exe = mi < 0 ? NULL : _dyld_get_image_name((uint32_t)mi);
    size_t n = exe ? strlen(exe) : 0;
    const char *tail = "/Contents/MacOS/hoi4";
    if (n < strlen(tail) || strcmp(exe + n - strlen(tail), tail)) return; /* not the game: inert */
    unsetenv("DYLD_INSERT_LIBRARIES"); /* programs the game starts do not inherit the module */
    const char *lp = getenv("HOI4_INPROC_LOG");
    if (!lp || !*lp || strlen(lp) >= sizeof g_log_path) return;
    snprintf(g_log_path, sizeof g_log_path, "%s", lp);
    g_log = open(g_log_path, O_WRONLY | O_CREAT | O_APPEND | O_CLOEXEC, 0600);
    if (g_log < 0) return;
    /* stage-1 switches: copied now (single-threaded) and removed so the game and its children never see them */
    const char *sp = getenv("HOI4_INPROC_SOCK"), *pp = getenv("HOI4_INPROC_POST");
    if (sp && strlen(sp) < sizeof g_sock_env) snprintf(g_sock_env, sizeof g_sock_env, "%s", sp);
    if (pp && strlen(pp) < sizeof g_post_env) snprintf(g_post_env, sizeof g_post_env, "%s", pp);
    unsetenv("HOI4_INPROC_SOCK"); unsetenv("HOI4_INPROC_POST");
    /* ---- test-bed save load: the launcher's test-bed lock (the accelerated clock's variable; one read for both) */
    { const char *tl = getenv("HOI4_INPROC_ACCEL"); g_testbed_lock = tl && !strcmp(tl, "1"); unsetenv("HOI4_INPROC_ACCEL"); }
    logj("\"event\":\"loaded\",\"module\":\"%s\",\"pid\":%d,\"exe\":\"%s\",\"post_opt_in\":%s,\"channel\":%s", MODULE_VERSION,
         (int)getpid(), exe, g_post_env[0] ? "true" : "false", g_sock_env[0] ? "true" : "false");
    if (killed()) { logj("\"event\":\"inert\",\"reason\":\"kill switch\""); return; }
    pthread_t th; pthread_attr_t a;
    pthread_attr_init(&a);
    pthread_attr_setdetachstate(&a, PTHREAD_CREATE_DETACHED);
    if (pthread_create(&th, &a, worker, NULL)) logj("\"event\":\"inert\",\"reason\":\"no thread\"");
    pthread_attr_destroy(&a);
}

__attribute__((destructor)) static void inproc_unload(void) {
    logj("\"event\":\"unload\"");
}
