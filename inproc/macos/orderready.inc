/* HOI4 Live Tools in-process module: why the game will not run an own order yet (core/oready.h). Included by module.c
 * after the orders read (it uses its checks: roundtrip, the owner function, the game's own order lookup). A pure read:
 * served whenever the facts resolved, no opt-in. */
#include <dlfcn.h>

static oready_facts g_oready;
typedef char (*ready_fn)(void *order, void *why);
typedef void (*opdel_fn)(void *);
typedef void *(*rdy_country_fn)(const int32_t *tag);
typedef int (*rdy_cap_fn)(void *country);
typedef char (*rdy_full_fn)(void *country);

typedef struct {
    int refs, ok, ready, kind, executing;
    int caps, assigned, div_cap, plan_cap, plan_full; /* caps: 1 when read (invasions) */
    uint64_t group; int32_t order_id;
    char reason[160];
    char *text; size_t cap;
    dispatch_semaphore_t done;
} jobrdy_t;
static void jobrdy_release(jobrdy_t *j) { if (__atomic_sub_fetch(&j->refs, 1, __ATOMIC_ACQ_REL) == 0) { dispatch_release(j->done); free(j->text); free(j); } }

static void run_jobrdy(void *ctx) {
    jobrdy_t *j = (jobrdy_t *)ctx;
    const cmd_type *dt = stage2_find(&g_t.st2, "orders.delete");
    const orders_facts *of = &g_t.st2.orders;
    uint64_t gs = 0, vp = 0, h = 0, o = 0, v = 0, own = 0; int32_t tag = 0, kind = 0; uint8_t ex = 0;
    int32_t fc = -1;
    uint64_t acc = g_t.forbid.accessor + (uint64_t)g_slide;
    int *pc = code_ptr(acc) ? ((tlv_fn)(uintptr_t)acc)() : NULL;
    static opdel_fn opdel;
    if (!opdel) opdel = (opdel_fn)dlsym(RTLD_DEFAULT, "_ZdlPv"); /* the game's operator delete: it imports libc++'s */
    if (killed()) snprintf(j->reason, sizeof j->reason, "kill switch");
    else if (!g_oready.ok || !of->ok || !dt || !dt->ok) snprintf(j->reason, sizeof j->reason, "order readiness facts unresolved on this build");
    else if (!opdel) snprintf(j->reason, sizeof j->reason, "operator delete not found");
    else if (!pc || !sread((uint64_t)(uintptr_t)pc, &fc, 4) || fc != 0) snprintf(j->reason, sizeof j->reason, "game-state access forbidden now (count %d): ask again", fc);
    else if (!g_gs_glob || !sq(g_gs_glob + (uint64_t)g_slide, &gs) || !sq(gs, &vp) || vp != g_vt_gs ||
             !sread(gs + g_t.st2.common.player_tag_off, &tag, 4) || tag <= 0)
        snprintf(j->reason, sizeof j->reason, "no loaded game with a player country");
    else if (!roundtrip(dt, j->group, &h)) snprintf(j->reason, sizeof j->reason, "not a live army or army group");
    else if (!code_ptr(dt->owner_fn + (uint64_t)g_slide) ||
             ((owner_fn2)(uintptr_t)(dt->owner_fn + (uint64_t)g_slide))((void *)(uintptr_t)j->group) != tag)
        snprintf(j->reason, sizeof j->reason, "not an own army or army group");
    else if (!code_ptr(of->lookup_fn + (uint64_t)g_slide) || !code_ptr(g_oready.ready + (uint64_t)g_slide))
        snprintf(j->reason, sizeof j->reason, "the order lookup or the readiness check is not game code");
    else if (!(o = (uint64_t)(uintptr_t)((order_lookup_fn)(uintptr_t)(of->lookup_fn + (uint64_t)g_slide))((void *)(uintptr_t)j->group, j->order_id)) ||
             !sq(o, &v) || v != of->vt_order + (uint64_t)g_slide)
        snprintf(j->reason, sizeof j->reason, "order %d is not in this group's plan", j->order_id);
    else if (!sq(o + of->owner_off, &own) || own != j->group || !sread(o + g_oready.kind_off, &kind, 4) || !sread(o + of->exec_off, &ex, 1))
        snprintf(j->reason, sizeof j->reason, "order %d belongs to another orders group, or is unreadable", j->order_id);
    else {
        /* the game's own check with a libc++ string for its reasons (empty: 24 zero bytes) */
        uint8_t s[24] __attribute__((aligned(8)));
        memset(s, 0, sizeof s);
        j->ready = ((ready_fn)(uintptr_t)(g_oready.ready + (uint64_t)g_slide))((void *)(uintptr_t)o, s) != 0;
        const char *txt; size_t len; void *heap = NULL;
        if (s[0] & 1) { uint64_t sz, ptr; memcpy(&sz, s + 8, 8); memcpy(&ptr, s + 16, 8); txt = (const char *)(uintptr_t)ptr; len = (size_t)sz; heap = (void *)(uintptr_t)ptr; }
        else { txt = (const char *)s + 1; len = s[0] >> 1; }
        oready_plain_json(txt, len, j->text, j->cap);
        if (heap) opdel(heap);
        j->kind = kind; j->executing = ex; j->ok = 1;
        /* the capacities, by the game's own getters on the order's country (a pure computation) */
        uint64_t sl = (uint64_t)g_slide, grp = 0; int32_t as = -1;
        if (kind == 3 && g_oready.caps_ok && code_ptr(g_oready.country_of + sl) && code_ptr(g_oready.div_cap + sl) &&
            code_ptr(g_oready.plan_cap + sl) && code_ptr(g_oready.plan_full + sl) && sq(o + g_oready.group_off, &grp) && grp == j->group &&
            sread(o + g_oready.assigned_off, &as, 4) && as >= 0) {
            void *c = ((rdy_country_fn)(uintptr_t)(g_oready.country_of + sl))((const int32_t *)(uintptr_t)(grp + g_oready.tag_off));
            if (c) {
                j->assigned = as;
                j->div_cap = ((rdy_cap_fn)(uintptr_t)(g_oready.div_cap + sl))(c);
                j->plan_cap = ((rdy_cap_fn)(uintptr_t)(g_oready.plan_cap + sl))(c);
                j->plan_full = ((rdy_full_fn)(uintptr_t)(g_oready.plan_full + sl))(c) != 0;
                j->caps = 1;
            }
        }
    }
    dispatch_semaphore_signal(j->done);
    jobrdy_release(j);
}

static int be_order_ready(const char *group, int64_t order_id, char *out, size_t n) {
    uint64_t g[1];
    if (parse_list_u64(group, g, 1) != 1) { snprintf(out, n, "\"reason\":\"group: one hex address\""); return 0; }
    jobrdy_t *j = (jobrdy_t *)calloc(1, sizeof *j);
    if (!j || !(j->text = (char *)malloc(16384))) { free(j); return 0; }
    j->cap = 16384; j->refs = 2; j->group = g[0]; j->order_id = (int32_t)order_id; j->done = dispatch_semaphore_create(0);
    long long t0 = mono_us();
    dispatch_async_f(dispatch_get_main_queue(), j, run_jobrdy);
    if (dispatch_semaphore_wait(j->done, dispatch_time(DISPATCH_TIME_NOW, 1500 * NSEC_PER_MSEC))) {
        snprintf(out, n, "\"reason\":\"the main thread did not run the read within 1.5 s\""); jobrdy_release(j); return 0;
    }
    int ok = j->ok;
    if (ok) {
        char caps[200] = "";
        if (j->caps) snprintf(caps, sizeof caps, "\"divisions_assigned\":%d,\"division_cap\":%d,\"plan_cap\":%d,\"plan_cap_reached\":%s,",
                              j->assigned, j->div_cap, j->plan_cap, j->plan_full ? "true" : "false");
        snprintf(out, n, "\"group\":\"0x%llx\",\"order_id\":%d,\"kind\":%d,\"kind_name\":\"%s\",\"executing\":%s,\"ready\":%s,%s\"why\":\"%s\",\"read_ms\":%.2f",
                 (unsigned long long)g[0], j->order_id, j->kind, j->kind == 3 ? "naval_invasion" : j->kind == 4 ? "paradrop" : "other",
                 j->executing ? "true" : "false", j->ready ? "true" : "false", caps, j->text, (mono_us() - t0) / 1000.0);
    }
    else snprintf(out, n, "\"reason\":\"%s\"", j->reason);
    logj("\"event\":\"order_ready\",\"group\":\"0x%llx\",\"order\":%d,\"ok\":%s,\"ready\":%s,\"ms\":%.2f", (unsigned long long)g[0],
         j->order_id, ok ? "true" : "false", j->ready ? "true" : "false", (mono_us() - t0) / 1000.0);
    jobrdy_release(j);
    return ok;
}
