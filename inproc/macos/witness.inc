/* witness.inc: {"op":"witness"} -- what the module knows about the start path from inside the process, for the
 * external runtime's start probe to compare with its own reads (a pure read; nothing is called in the game).
 *
 * Independent of the runtime's per-build tables: the game-state and idler roots are the globals whose objects carry the
 * RTTI-scanned vtables (found at start, module.c), the pointer members of an object are listed with their dynamic type
 * names (Itanium RTTI through the member's vtable), and the clock's pause byte and speed field are the scanned ones. The
 * key window's content size and backing scale come from AppKit in one main-thread job (bounded wait); everything else
 * is read on the channel thread with fault-free reads.
 *
 * Request: optional "objs" (up to WIT_OBJS comma-separated hex addresses the runtime found, e.g. its GUI and graphics
 * objects) whose typed members are listed too; optional "span" (bytes scanned per object, 8..WIT_SPAN_MAX). */
#define WIT_OBJS 4
#define WIT_SPAN_MAX 0x1000
#define WIT_MEMBERS 192

/* The typed pointer members of obj in [0, span): "members":[{"o":"0x..","t":"name","p":"0x.."},...] (bounded). */
static size_t wit_members(const char *key, uint64_t obj, uint64_t span, char *out, size_t n) {
    size_t at = (size_t)snprintf(out, n, "\"%s\":[", key);
    int k = 0;
    for (uint64_t off = 8; off < span && k < WIT_MEMBERS && at < n; off += 8) {
        uint64_t p = 0; char ty[64];
        if (!sq(obj + off, &p) || !plausible(p) || !dyn_type(p, ty, sizeof ty)) continue;
        at += (size_t)snprintf(out + at, n - at, "%s{\"o\":\"0x%llx\",\"t\":\"%s\",\"p\":\"0x%llx\"}", k ? "," : "",
                               (unsigned long long)off, ty, (unsigned long long)p);
        k++;
    }
    if (at < n) at += (size_t)snprintf(out + at, n - at, "]");
    return at < n ? at : n;
}

/* AppKit's key (else main) window: content view size in points and the backing scale (main thread only). */
typedef struct { double x, y, w, h; } wit_rect;
typedef struct {
    int refs, ok;
    double content_w, content_h, frame_w, frame_h, scale;
    char reason[120];
    dispatch_semaphore_t done;
} wit_job;
static void wit_release(wit_job *j) {
    if (__atomic_sub_fetch(&j->refs, 1, __ATOMIC_ACQ_REL) == 0) { dispatch_release(j->done); free(j); }
}
static void wit_window(void *ctx) {
    wit_job *j = (wit_job *)ctx;
    typedef void *(*cls_fn)(const char *);
    typedef void *(*sel_fn)(const char *);
    cls_fn get_class = (cls_fn)dlsym(RTLD_DEFAULT, "objc_getClass");
    sel_fn sel = (sel_fn)dlsym(RTLD_DEFAULT, "sel_registerName");
    void *send = dlsym(RTLD_DEFAULT, "objc_msgSend");
    void *send_stret = dlsym(RTLD_DEFAULT, "objc_msgSend_stret");
    void *app_cls = get_class ? get_class("NSApplication") : NULL;
    if (!sel || !send || !send_stret || !app_cls) snprintf(j->reason, sizeof j->reason, "no Objective-C runtime");
    else {
        void *(*msg)(void *, void *) = (void *(*)(void *, void *))send;
        double (*msg_d)(void *, void *) = (double (*)(void *, void *))send;
        void (*msg_r)(wit_rect *, void *, void *) = (void (*)(wit_rect *, void *, void *))send_stret;
        void *app = msg(app_cls, sel("sharedApplication"));
        void *win = app ? msg(app, sel("keyWindow")) : NULL;
        if (!win && app) win = msg(app, sel("mainWindow"));
        void *view = win ? msg(win, sel("contentView")) : NULL;
        if (!view) snprintf(j->reason, sizeof j->reason, "no key or main window");
        else {
            wit_rect fr = {0, 0, 0, 0}, cr = {0, 0, 0, 0};
            msg_r(&fr, win, sel("frame"));
            msg_r(&cr, view, sel("frame"));
            j->frame_w = fr.w; j->frame_h = fr.h; j->content_w = cr.w; j->content_h = cr.h;
            j->scale = msg_d(win, sel("backingScaleFactor"));
            j->ok = 1;
        }
    }
    dispatch_semaphore_signal(j->done);
    wit_release(j);
}

static int be_witness(const char *objs, int64_t span, char *out, size_t n) {
    long long t0 = mono_us();
    if (span <= 0) span = 0x800;
    if (span < 8 || span > WIT_SPAN_MAX) { snprintf(out, n, "\"reason\":\"span: 8..%d bytes\"", WIT_SPAN_MAX); return 0; }
    uint64_t list[WIT_OBJS]; int nl = 0;
    for (const char *s = objs ? objs : ""; *s && nl < WIT_OBJS;) {
        char *e; unsigned long long v = strtoull(s, &e, 16);
        if (e == s || (*e && *e != ',')) { snprintf(out, n, "\"reason\":\"objs: up to %d comma-separated hex addresses\"", WIT_OBJS); return 0; }
        list[nl++] = (uint64_t)v; s = *e == ',' ? e + 1 : e;
    }
    uint64_t gs = 0, idler = 0, gvt = 0, ivt = 0;
    int gs_ok = g_gs_glob && sq(g_gs_glob + (uint64_t)g_slide, &gs) && sq(gs, &gvt) && gvt == g_vt_gs;
    int id_ok = g_idler_glob && sq(g_idler_glob + (uint64_t)g_slide, &idler) && sq(idler, &ivt) && ivt == g_vt_idler;
    char ity[64] = "";
    if (id_ok) dyn_type(idler, ity, sizeof ity);
    size_t at = (size_t)snprintf(out, n,
        "\"slide\":\"0x%llx\",\"gamestate\":{\"global\":\"0x%llx\",\"object\":\"0x%llx\",\"vtable\":\"0x%llx\",\"ok\":%s},"
        "\"idler\":{\"global\":\"0x%llx\",\"object\":\"0x%llx\",\"vtable\":\"0x%llx\",\"type\":\"%s\",\"ok\":%s},"
        "\"clock\":{\"pause_byte\":%llu,\"pause_source\":\"%s\",\"speed_field\":%llu,\"speed_source\":\"%s\"}",
        (unsigned long long)g_slide, (unsigned long long)(g_gs_glob ? g_gs_glob + (uint64_t)g_slide : 0), (unsigned long long)gs,
        (unsigned long long)g_vt_gs, gs_ok ? "true" : "false",
        (unsigned long long)(g_idler_glob ? g_idler_glob + (uint64_t)g_slide : 0), (unsigned long long)idler,
        (unsigned long long)g_vt_idler, ity, id_ok ? "true" : "false",
        (unsigned long long)paused_off(), g_t.clock[0].ok ? "scan" : g_t.fields ? "table" : "none",
        (unsigned long long)(g_t.speed.ok ? g_t.speed.speed_field : g_t.fields ? g_t.fields->speed : 0),
        g_t.speed.ok ? "scan" : g_t.fields ? "table" : "none");
    if (id_ok && at < n) {
        at += (size_t)snprintf(out + at, n - at, ",");
        if (at < n) at += wit_members("idler_members", idler, (uint64_t)span, out + at, n - at);
    }
    if (at < n) at += (size_t)snprintf(out + at, n - at, ",\"objects\":[");
    for (int i = 0; i < nl && at < n; i++) {
        char ty[64] = "";
        int typed = dyn_type(list[i], ty, sizeof ty);
        at += (size_t)snprintf(out + at, n - at, "%s{\"object\":\"0x%llx\",\"type\":%s%s%s,", i ? "," : "",
                               (unsigned long long)list[i], typed ? "\"" : "", typed ? ty : "null", typed ? "\"" : "");
        if (at < n) at += wit_members("members", list[i], (uint64_t)span, out + at, n - at);
        if (at < n) at += (size_t)snprintf(out + at, n - at, "}");
    }
    if (at < n) at += (size_t)snprintf(out + at, n - at, "]");
    /* the window: one main-thread job, waited at most 1 s (a busy main thread leaves the facts out, not the answer) */
    wit_job *j = (wit_job *)calloc(1, sizeof *j);
    if (j && at < n) {
        j->refs = 2; j->done = dispatch_semaphore_create(0);
        mj_async(j, wit_window);
        if (dispatch_semaphore_wait(j->done, dispatch_time(DISPATCH_TIME_NOW, 1000 * NSEC_PER_MSEC)))
            at += (size_t)snprintf(out + at, n - at, ",\"window\":{\"ok\":false,\"reason\":\"the main thread did not run it within 1 s\"}");
        else if (j->ok)
            at += (size_t)snprintf(out + at, n - at, ",\"window\":{\"ok\":true,\"content_points\":[%.1f,%.1f],\"frame_points\":[%.1f,%.1f],\"backing_scale\":%.3f}",
                                   j->content_w, j->content_h, j->frame_w, j->frame_h, j->scale);
        else
            at += (size_t)snprintf(out + at, n - at, ",\"window\":{\"ok\":false,\"reason\":\"%s\"}", j->reason);
        wit_release(j);
    } else if (j) free(j);
    if (at < n) snprintf(out + at, n - at, ",\"read_ms\":%.2f", (mono_us() - t0) / 1000.0);
    logj("\"event\":\"witness\",\"objs\":%d,\"ms\":%.2f", nl, (mono_us() - t0) / 1000.0);
    return 1;
}
