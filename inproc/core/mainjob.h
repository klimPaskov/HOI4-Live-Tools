/* HOI4 Live Tools in-process module: several main-thread reads in ONE main-thread job.
 *
 * Every read that must run on the game's main thread queues its job and waits for it; each job waits for the main
 * thread's next turn (about a frame: 15 to 50 ms at speed, against 0.3 to 5 ms of reading). A picture of one game hour
 * asks several such reads (the armies, the intelligence rows, surrender progress, the decisions), one frame each.
 *
 * mj_bundle runs the reads ("parts") side by side on their own threads; each part queues its job through mj_async as
 * it would alone, and the bundle holds those jobs until every part has queued one (or returned without one), then
 * queues ONE job on the main thread that runs them in part order. So the parts cost one wait for the main thread, and
 * each part's own preparation, timeout, answer and logging stay exactly as they are when it runs alone. A job queued
 * outside a bundle, or after the bundle's job was queued, goes to the main thread alone. POSIX threads only. */
#ifndef HOI4_INPROC_MAINJOB_H
#define HOI4_INPROC_MAINJOB_H

typedef void (*mj_fn)(void *ctx);
/* queues fn(ctx) on the game's main thread (macOS: the main dispatch queue); set once by the module at start */
typedef void (*mj_dispatch_fn)(void *ctx, mj_fn fn);
void mj_set_dispatch(mj_dispatch_fn d);

/* every main-thread read queues its job through this: alone, or held for its bundle's one job */
void mj_async(void *ctx, mj_fn fn);

#define MJ_MAX 8
typedef struct {
    int parts;      /* parts run */
    int queued;     /* main-thread jobs the parts queued into the bundle */
    int jobs;       /* main-thread jobs the bundle queued: 1 when any part queued one, else 0 */
    int ran;        /* whether the bundle's job ran before every part returned */
    double gather_ms, main_ms; /* until every part queued (or returned); the bundle's job on the main thread */
} mj_stats;

/* runs part(i, arg) for i in 0..n-1 (1..MJ_MAX), each on its own thread; the jobs they queue through mj_async run in
 * one main-thread job. gather_timeout_ms bounds the wait for every part to queue (a part's own wait for its job is
 * its own). Returns 1 when every part ran and returned, 0 when a thread could not start (that part did not run). */
int mj_bundle(int n, void (*part)(int i, void *arg), void *arg, int gather_timeout_ms, mj_stats *st);

#endif
