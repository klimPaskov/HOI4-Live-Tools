/* mainjob_test: several main-thread reads in one main-thread job (core/mainjob.c), against a stand-in main thread that
 * runs its queue once per 20 ms frame (no game). Checks: a bundle of parts queues exactly one job, which runs every
 * part's job in part order; a part that returns without a job does not hold the bundle up; a job queued after the
 * bundle's job left runs alone; outside a bundle every job runs alone. Prints the serial and the bundled time. */
#include "../core/mainjob.h"
#include <pthread.h>
#include <stdio.h>
#include <string.h>
#include <time.h>
#include <unistd.h>

static int fails;
static void check(const char *name, int ok) { printf("%s %s\n", ok ? "PASS" : "FAIL", name); if (!ok) fails++; }
static long long us(void) { struct timespec t; clock_gettime(CLOCK_MONOTONIC, &t); return t.tv_sec * 1000000LL + t.tv_nsec / 1000; }

/* the stand-in main thread: a queue drained once a frame */
#define QMAX 64
static pthread_mutex_t qmu = PTHREAD_MUTEX_INITIALIZER;
static void *qctx[QMAX]; static mj_fn qfn[QMAX]; static int qn, dispatched, frames_with_work, stop;
static void fake_dispatch(void *ctx, mj_fn fn) {
    pthread_mutex_lock(&qmu);
    if (qn < QMAX) { qctx[qn] = ctx; qfn[qn] = fn; qn++; }
    dispatched++;
    pthread_mutex_unlock(&qmu);
}
static void *main_loop(void *a) {
    (void)a;
    while (!stop) {
        usleep(20000); /* the frame: simulation, UI, render */
        void *c[QMAX]; mj_fn f[QMAX]; int n;
        pthread_mutex_lock(&qmu);
        n = qn; memcpy(c, qctx, sizeof c); memcpy(f, qfn, sizeof f); qn = 0;
        pthread_mutex_unlock(&qmu);
        if (n) frames_with_work++;
        for (int i = 0; i < n; i++) f[i](c[i]);
    }
    return NULL;
}

/* a read: queue a job, wait for it (as the module's be_* reads do) */
typedef struct { pthread_mutex_t mu; pthread_cond_t cv; int done, part; } job;
static int order[16], norder;
static pthread_mutex_t omu = PTHREAD_MUTEX_INITIALIZER;
static void run(void *c) {
    job *j = (job *)c;
    pthread_mutex_lock(&omu); order[norder++] = j->part; pthread_mutex_unlock(&omu);
    pthread_mutex_lock(&j->mu); j->done = 1; pthread_cond_signal(&j->cv); pthread_mutex_unlock(&j->mu);
}
static void read_once(int part) {
    job j; pthread_mutex_init(&j.mu, NULL); pthread_cond_init(&j.cv, NULL); j.done = 0; j.part = part;
    mj_async(&j, run);
    pthread_mutex_lock(&j.mu); while (!j.done) pthread_cond_wait(&j.cv, &j.mu); pthread_mutex_unlock(&j.mu);
}
static void part_fn(int i, void *arg) {
    (void)arg;
    if (i == 2) return;            /* a refused argument: no job */
    if (i == 3) usleep(30000);     /* a slow preparation */
    read_once(i);
    if (i == 1) read_once(10 + i); /* a second job after the bundle's left: alone */
}
static void fast(int i, void *a) { (void)a; read_once(i); }

int main(void) {
    pthread_t m; pthread_create(&m, NULL, main_loop, NULL);
    mj_set_dispatch(fake_dispatch);
    /* alone */
    long long t0 = us();
    for (int i = 0; i < 4; i++) read_once(100 + i);
    double serial_ms = (us() - t0) / 1000.0;
    check("outside a bundle every read is its own job", dispatched == 4 && norder == 4);
    /* bundled */
    dispatched = 0; norder = 0;
    mj_stats st;
    t0 = us();
    int all = mj_bundle(4, part_fn, NULL, 1500, &st);
    double bundle_ms = (us() - t0) / 1000.0;
    check("every part ran and returned", all == 1 && st.parts == 4);
    check("the parts' first jobs were held for ONE main-thread job (plus the late job alone)", st.jobs == 1 && st.queued == 3 && dispatched == 2);
    check("the bundle's job ran every held job in part order, the late job after it", norder == 4 && order[0] == 0 && order[1] == 1 &&
          order[2] == 3 && order[3] == 11);
    check("the bundle's job ran", st.ran == 1);
    check("a part without a job (part 2) and a slow part (part 3, 30 ms) did not stop the bundle", st.gather_ms >= 25 && st.gather_ms < 1000);
    /* four reads, one job each: the bundle costs one frame instead of four */
    dispatched = 0; norder = 0;
    t0 = us();
    mj_stats st2;
    mj_bundle(4, fast, NULL, 1500, &st2);
    double four_ms = (us() - t0) / 1000.0;
    check("four reads in one bundle: one main-thread job", dispatched == 1 && st2.jobs == 1 && st2.queued == 4 && norder == 4);
    check("four reads in one bundle cost about one frame, not four", four_ms < serial_ms * 0.6);
    printf("  serial four reads %.1f ms; bundle of four %.1f ms; bundle with a 30 ms part %.1f ms\n", serial_ms, four_ms, bundle_ms);
    stop = 1; pthread_join(m, NULL);
    printf(fails ? "MAINJOB FAILED\n" : "MAINJOB ALL PASS\n");
    return fails ? 1 : 0;
}
