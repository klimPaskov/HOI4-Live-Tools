/* Several main-thread reads in one main-thread job. See mainjob.h. */
#include "mainjob.h"
#include <errno.h>
#include <pthread.h>
#include <stdlib.h>
#include <time.h>

static mj_dispatch_fn g_dispatch;
void mj_set_dispatch(mj_dispatch_fn d) { g_dispatch = d; }

static long long mj_us(void) {
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return t.tv_sec * 1000000LL + t.tv_nsec / 1000;
}

typedef struct {
    pthread_mutex_t mu;
    pthread_cond_t cv;
    int refs, expect, arrived, n, sent, ran;
    void *ctx[MJ_MAX];
    mj_fn fn[MJ_MAX];
    long long main_us;
} mj_bundle_t;

static __thread mj_bundle_t *t_bundle; /* the bundle of the part this thread runs, if any */
static __thread int t_queued;          /* whether this part queued a job into its bundle */

static void mj_release(mj_bundle_t *b) {
    pthread_mutex_lock(&b->mu);
    int last = --b->refs == 0;
    pthread_mutex_unlock(&b->mu);
    if (last) {
        pthread_mutex_destroy(&b->mu);
        pthread_cond_destroy(&b->cv);
        free(b);
    }
}

static void mj_go(void *ctx, mj_fn fn) {
    if (g_dispatch) g_dispatch(ctx, fn);
    else fn(ctx); /* no main thread named (a stand-alone test of a part): run in place */
}

/* the bundle's one job: every held job, in part order */
static void mj_run(void *ctx) {
    mj_bundle_t *b = (mj_bundle_t *)ctx;
    long long t0 = mj_us();
    int n;
    pthread_mutex_lock(&b->mu);
    n = b->n;
    pthread_mutex_unlock(&b->mu);
    for (int i = 0; i < n; i++) b->fn[i](b->ctx[i]);
    pthread_mutex_lock(&b->mu);
    b->main_us = mj_us() - t0;
    b->ran = 1;
    pthread_mutex_unlock(&b->mu);
    mj_release(b);
}

void mj_async(void *ctx, mj_fn fn) {
    mj_bundle_t *b = t_bundle;
    if (b) {
        pthread_mutex_lock(&b->mu);
        if (!b->sent && b->n < MJ_MAX) {
            b->ctx[b->n] = ctx;
            b->fn[b->n] = fn;
            b->n++;
            if (!t_queued) { t_queued = 1; b->arrived++; }
            pthread_cond_broadcast(&b->cv);
            pthread_mutex_unlock(&b->mu);
            return;
        }
        pthread_mutex_unlock(&b->mu);
    }
    mj_go(ctx, fn); /* outside a bundle, or its job already left: alone */
}

typedef struct {
    mj_bundle_t *b;
    int i;
    void (*part)(int, void *);
    void *arg;
} mj_thread_arg;

static void *mj_thread(void *a) {
    mj_thread_arg *t = (mj_thread_arg *)a;
    t_bundle = t->b;
    t_queued = 0;
    t->part(t->i, t->arg);
    if (!t_queued) { /* returned without a job (a refused argument, no memory): it no longer holds the bundle up */
        pthread_mutex_lock(&t->b->mu);
        t->b->arrived++;
        pthread_cond_broadcast(&t->b->cv);
        pthread_mutex_unlock(&t->b->mu);
    }
    t_bundle = NULL;
    return NULL;
}

int mj_bundle(int n, void (*part)(int i, void *arg), void *arg, int gather_timeout_ms, mj_stats *st) {
    mj_stats z = {0, 0, 0, 0, 0, 0};
    if (st) *st = z;
    if (n < 1 || n > MJ_MAX || !part) return 0;
    mj_bundle_t *b = (mj_bundle_t *)calloc(1, sizeof *b);
    if (!b) return 0;
    pthread_mutex_init(&b->mu, NULL);
    pthread_cond_init(&b->cv, NULL);
    b->refs = 1;
    b->expect = n;
    pthread_t th[MJ_MAX];
    mj_thread_arg ta[MJ_MAX];
    int started[MJ_MAX] = {0}, all = 1;
    long long t0 = mj_us();
    /* a part runs the read its own op runs on the channel's thread: give it that thread's stack, not the 512 KiB default */
    pthread_attr_t at;
    int have_at = pthread_attr_init(&at) == 0 && pthread_attr_setstacksize(&at, (size_t)8 << 20) == 0;
    for (int i = 0; i < n; i++) {
        ta[i].b = b; ta[i].i = i; ta[i].part = part; ta[i].arg = arg;
        started[i] = pthread_create(&th[i], have_at ? &at : NULL, mj_thread, &ta[i]) == 0;
        if (!started[i]) {
            all = 0;
            pthread_mutex_lock(&b->mu);
            b->arrived++;
            pthread_mutex_unlock(&b->mu);
        }
    }
    pthread_attr_destroy(&at);
    struct timespec dl;
    clock_gettime(CLOCK_REALTIME, &dl);
    long long ns = dl.tv_nsec + (long long)(gather_timeout_ms > 0 ? gather_timeout_ms : 0) * 1000000LL;
    dl.tv_sec += (time_t)(ns / 1000000000LL);
    dl.tv_nsec = (long)(ns % 1000000000LL);
    pthread_mutex_lock(&b->mu);
    while (b->arrived < b->expect)
        if (pthread_cond_timedwait(&b->cv, &b->mu, &dl) == ETIMEDOUT) break;
    b->sent = 1; /* from here a part's job goes alone */
    int queued = b->n;
    if (queued) b->refs++;
    pthread_mutex_unlock(&b->mu);
    double gather_ms = (mj_us() - t0) / 1000.0;
    if (queued) mj_go(b, mj_run);
    for (int i = 0; i < n; i++)
        if (started[i]) pthread_join(th[i], NULL);
    if (st) {
        pthread_mutex_lock(&b->mu);
        st->parts = n;
        st->queued = queued;
        st->jobs = queued ? 1 : 0;
        st->ran = b->ran;
        st->gather_ms = gather_ms;
        st->main_ms = b->main_us / 1000.0;
        pthread_mutex_unlock(&b->mu);
    }
    mj_release(b);
    return all;
}
