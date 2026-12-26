/* HOI4 Live Tools in-process module: the player's own armies as one structure (bridge c9 slice 4). See armies.h and
 * the research notes. */
#include "armies.h"
#include <stdio.h>
#include <string.h>

/* ---- scan ---- */

/* match a byte pattern ("55 48 ?? D": hex bytes, ?? any byte, D a 4-byte little-endian capture) at p; caps get the
 * captures in order; returns the pattern's length or 0 */
static size_t pm(const uint8_t *p, size_t avail, const char *pat, uint32_t *caps, int maxcaps) {
    size_t at = 0; int nc = 0;
    for (const char *s = pat; *s;) {
        while (*s == ' ') s++;
        if (!*s) break;
        if (s[0] == 'D') {
            if (at + 4 > avail || nc >= maxcaps) return 0;
            memcpy(&caps[nc++], p + at, 4); at += 4; s++; continue;
        }
        if (s[0] == '?' && s[1] == '?') { if (at + 1 > avail) return 0; at++; s += 2; continue; }
        unsigned v; if (sscanf(s, "%2x", &v) != 1 || at + 1 > avail || p[at] != (uint8_t)v) return 0;
        at++; s += 2;
    }
    return at;
}

static int slot_fn(const scan_image *im, uint64_t vt, unsigned slot, const uint8_t **body) {
    uint64_t fn = 0;
    if (!scan_q(im, vt + 8ull * slot, &fn) || fn < im->text_addr || fn >= im->text_addr + im->text_size) return 0;
    *body = scan_ptr(im, fn, 48);
    return *body != NULL;
}

/* Verified by the country serializer (division vector, token 0x1d7) and CArmy slots
 * +0x18 (owner tag and template) and +0x10 (province). The template name is +0x20
 * (data +0x18, name +0x8). Group handle +0x8, leader +0x88, name +0x160 and parent
 * +0x1b0, and the leader name +0x38, remain common to these verified layouts. */
static const struct { const char *uuid, *name; uint32_t divisions, tag, province, tmpl; } LAYOUT_BUILDS[] = {
    {"ED135FE5-CDA8-38E8-8835-3F7381B79974", "1.20.0.0 ED135FE5", 0x250, 0x1d8, 0x1f0, 0x3b0},
    {"B8BF4554-DC8D-3381-B277-9F4E6230CBA5", "1.20.1.0 B8BF4554", 0x250, 0x1d8, 0x1f0, 0x3b0},
    {"AA9181B3-50A3-3503-86DE-218522A08B7A", "1.20.2.0 AA9181B3", 0x250, 0x1d8, 0x1f0, 0x3b0},
    {"A7252CC4-F9B2-3529-9F4A-48228933AE29", "1.20.3.0 A7252CC4 (open beta)", 0x250, 0x1d8, 0x1f0, 0x3b0},
    {"159A46AC-9085-3693-BBFF-51198B03538C", "1.20.3.0 159A46AC", 0x228, 0x19c, 0x1b0, 0x370},
};

int scan_army_facts(const scan_image *im, const orders_facts *of, const fronts_facts *ff, army_facts *f) {
    memset(f, 0, sizeof *f);
    scan_cap c;
    if (!scan_class_vtable(im, "5CArmy", &c) || !c.value) { snprintf(f->evidence, sizeof f->evidence, "CArmy vtable not found"); return 0; }
    f->vt_army = c.value;
    if (ff && ff->ok && ff->vt_group) f->vt_group = ff->vt_group;
    else if (scan_class_vtable(im, "12COrdersGroup", &c) && c.value) f->vt_group = c.value;
    if (!f->vt_group) { snprintf(f->evidence, sizeof f->evidence, "COrdersGroup vtable not found"); return 0; }
    /* an army group is a class of its own: an army's parent at grp_parent_off is one (the group's tag and name at the
     * army's offsets); without it every army's parent was dropped and no army group was listed */
    if (scan_class_vtable(im, "10CArmyGroup", &c) && c.value && c.value != f->vt_group) f->vt_army_group = c.value;
    /* the getter triples: current (a field of the division), a tail-call to that slot, max (a field of the stats
     * object, at least 100) */
    int ntri = 0; uint32_t tri_off[2] = {0}, tri_stats[2] = {0}, tri_max[2] = {0}, tri_slot[2] = {0};
    for (unsigned k = 0; k + 2 < 0x120; k++) {
        const uint8_t *b0, *b1, *b2; uint32_t a[2], t[2], m[3];
        if (!slot_fn(im, f->vt_army, k, &b0) || !pm(b0, 48, "55 48 89 e5 48 8b 87 D 5d c3", a, 1)) continue;
        if (!slot_fn(im, f->vt_army, k + 1, &b1) || !pm(b1, 48, "55 48 89 e5 48 8b 07 5d ff a0 D", t, 1) || t[0] != 8 * k) continue;
        if (!slot_fn(im, f->vt_army, k + 2, &b2) ||
            !pm(b2, 48, "55 48 89 e5 48 8b 87 D 48 8b 88 D 48 83 f9 65 b8 64 00 00 00 48 0f 4d c1 5d c3", m, 2)) continue;
        if (ntri < 2) { tri_off[ntri] = a[0]; tri_stats[ntri] = m[0]; tri_max[ntri] = m[1]; tri_slot[ntri] = 8 * k; }
        ntri++;
    }
    if (ntri != 2 || tri_stats[0] != tri_stats[1]) {
        snprintf(f->evidence, sizeof f->evidence, "strength/organisation getter triples: %d found (2 needed, one stats object)", ntri);
        return 0;
    }
    /* first triple = strength, second = organisation (vtable order; the external runtime's live mapping agrees) */
    f->str_off = tri_off[0]; f->org_off = tri_off[1]; f->stats_off = tri_stats[0];
    f->str_max_off = tri_max[0]; f->org_max_off = tri_max[1]; f->str_slot = tri_slot[0]; f->org_slot = tri_slot[1];
    /* the army pointer: the virtual that loads the stats object and the army first */
    int nar = 0;
    for (unsigned k = 0; k < 0x120; k++) {
        const uint8_t *b; uint32_t g[2];
        if (!slot_fn(im, f->vt_army, k, &b)) continue;
        if ((pm(b, 48, "55 48 89 e5 41 57 41 56 41 54 53 48 89 fb 48 8b 87 D 4c 8b b8 ?? ?? ?? ?? 4c 03 b8 ?? ?? ?? ?? 48 8b bf D", g, 2) ||
             pm(b, 48, "55 48 89 e5 41 57 41 56 41 54 53 48 89 fb 48 8b 8f D 4c 8b b9 ?? ?? ?? ?? 4c 03 b9 ?? ?? ?? ?? 48 8b 87 D", g, 2)) &&
            g[0] == f->stats_off) { f->group_off = g[1]; nar++; }
    }
    if (nar != 1) { snprintf(f->evidence, sizeof f->evidence, "army pointer: %d sites (1 needed)", nar); return 0; }
    if (!of || !of->ok) { snprintf(f->evidence, sizeof f->evidence, "order facts unresolved"); return 0; }
    if (!ff || !ff->ok || !ff->province_id_off || !ff->group_tag_off) { snprintf(f->evidence, sizeof f->evidence, "front facts unresolved"); return 0; }
    f->prov_id_off = ff->province_id_off; f->group_tag_off = ff->group_tag_off;
    const char *lb = NULL;
    for (size_t i = 0; i < sizeof LAYOUT_BUILDS / sizeof LAYOUT_BUILDS[0]; i++)
        if (!strcmp(im->uuid, LAYOUT_BUILDS[i].uuid)) {
            lb = LAYOUT_BUILDS[i].name;
            f->country_divs_off = LAYOUT_BUILDS[i].divisions;
            f->div_tag_off = LAYOUT_BUILDS[i].tag;
            f->div_loc_off = LAYOUT_BUILDS[i].province;
            f->div_tmpl_off = LAYOUT_BUILDS[i].tmpl;
        }
    if (!lb) { snprintf(f->evidence, sizeof f->evidence, "no verified layout for build %.40s (fail closed)", im->uuid); return 0; }
    snprintf(f->layout_build, sizeof f->layout_build, "%s", lb);
    f->div_handle_off = 0x18; f->tmpl_name_off = 0x20;
    f->grp_handle_off = 0x8; /* live F18: +0x18 is an embedded vtable, the same for every group */ f->grp_name_off = 0x160; f->grp_leader_off = 0x88; f->grp_parent_off = 0x1b0; f->leader_name_off = 0x38;
    snprintf(f->evidence, sizeof f->evidence, "scan: CArmy 0x%llx, triples at slots 0x%x/0x%x, army ptr +0x%x; layout %s",
             (unsigned long long)f->vt_army, f->str_slot, f->org_slot, f->group_off, lb);
    f->ok = 1;
    return 1;
}

const char *army_facts_json(const army_facts *f, char *buf, size_t n) {
    snprintf(buf, n,
             "{\"ok\":%s,\"scan\":{\"vt_army\":\"0x%llx\",\"vt_group\":\"0x%llx\",\"vt_army_group\":\"0x%llx\",\"strength\":\"+0x%x (slot 0x%x)\",\"organisation\":\"+0x%x (slot 0x%x)\","
             "\"stats\":\"+0x%x\",\"strength_max\":\"stats+0x%x\",\"organisation_max\":\"stats+0x%x\",\"army\":\"+0x%x\",\"province_id\":\"+0x%x\",\"group_tag\":\"+0x%x\"},"
             "\"layout\":{\"build\":\"%s\",\"country_divisions\":\"+0x%x\",\"handle\":\"+0x%x\",\"tag\":\"+0x%x\",\"province\":\"+0x%x\",\"template\":\"+0x%x\","
             "\"template_name\":\"+0x%x\",\"group_handle\":\"+0x%x\",\"group_name\":\"+0x%x\",\"commander\":\"+0x%x\",\"army_group\":\"+0x%x\",\"commander_name\":\"+0x%x\"}}",
             f->ok ? "true" : "false", (unsigned long long)f->vt_army, (unsigned long long)f->vt_group, (unsigned long long)f->vt_army_group, f->str_off, f->str_slot, f->org_off,
             f->org_slot, f->stats_off, f->str_max_off, f->org_max_off, f->group_off, f->prov_id_off, f->group_tag_off, f->layout_build,
             f->country_divs_off, f->div_handle_off, f->div_tag_off, f->div_loc_off, f->div_tmpl_off, f->tmpl_name_off, f->grp_handle_off,
             f->grp_name_off, f->grp_leader_off, f->grp_parent_off, f->leader_name_off);
    return buf;
}

/* ---- read ---- */

static int plaus(uint64_t p) { return p >= 0x10000 && p <= 0x7fffffff0000ULL && !(p & 7); }

/* a libc++ std::string, JSON-safe characters only (others become '?') */
static void rstr(orders_rd rd, uint64_t s, char *out, size_t n) {
    uint8_t raw[24]; uint64_t len = 0, data = 0;
    out[0] = 0;
    if (!rd(s, raw, sizeof raw)) return;
    if (raw[0] & 1) { memcpy(&len, raw + 8, 8); memcpy(&data, raw + 16, 8); }
    else { len = raw[0] >> 1; data = s + 1; if (len > 22) return; }
    int cut = len >= n;
    if (cut) len = n - 1;
    if (!len || !rd(data, out, (size_t)len)) { out[0] = 0; return; }
    /* a name cut inside a UTF-8 sequence would make the whole answer invalid UTF-8: drop the partial character */
    if (cut) {
        uint64_t k = len;
        while (k > 0 && ((unsigned char)out[k - 1] & 0xC0) == 0x80) k--;
        if (k > 0 && (unsigned char)out[k - 1] >= 0xC0) {
            unsigned char lead = (unsigned char)out[k - 1];
            uint64_t need = lead >= 0xF0 ? 4 : lead >= 0xE0 ? 3 : 2;
            if (len - (k - 1) < need) len = k - 1;
        }
    }
    out[len] = 0;
    for (uint64_t i = 0; i < len; i++) {
        unsigned char ch = (unsigned char)out[i];
        if (ch < 0x20 || ch == '"' || ch == '\\') out[i] = '?';
    }
}

/* a CPdxArray header: data +0, count +0xc */
static int arr(orders_rd rd, uint64_t at, uint64_t *data, int32_t *cnt, int32_t max) {
    if (!rd(at, data, 8) || !rd(at + 0xc, cnt, 4) || *cnt < 0 || *cnt > max) return 0;
    return *cnt == 0 || plaus(*data);
}

static int find_group(army_read *o, uint64_t g) {
    for (int i = 0; i < o->ng; i++) if (o->g[i].addr == g) return i;
    return -1;
}

static int add_group(const army_facts *f, orders_rd rd, army_vts vt, int32_t tag, army_read *o, uint64_t g) {
    int i = find_group(o, g);
    if (i >= 0) return i;
    uint64_t v = 0; int32_t gt = 0;
    if (!plaus(g) || !rd(g, &v, 8) || (v != vt.group && !(vt.army_group && v == vt.army_group))) { o->skipped_type++; return -1; }
    if (!rd(g + f->group_tag_off, &gt, 4) || gt != tag) { o->skipped_foreign++; return -1; }
    if (o->ng >= ARMIES_MAX_GROUPS) { o->truncated = 1; return -1; }
    army_group *x = &o->g[o->ng];
    memset(x, 0, sizeof *x);
    x->addr = g;
    rd(g + f->grp_handle_off, &x->h0, 4); rd(g + f->grp_handle_off + 4, &x->h1, 4);
    rstr(rd, g + f->grp_name_off, x->name, sizeof x->name);
    if (rd(g + f->grp_leader_off, &x->leader, 8) && plaus(x->leader)) rstr(rd, x->leader + f->leader_name_off, x->leader_name, sizeof x->leader_name);
    else x->leader = 0;
    if (!rd(g + f->grp_parent_off, &x->parent, 8)) x->parent = 0;
    return o->ng++;
}

/* the plan orders of a group: the top-list ids, and every division an order holds -> the deepest such order's id */
static void walk_order(const orders_facts *of, orders_rd rd, uint64_t vt_order, uint64_t order, int depth, army_read *o) {
    uint64_t v = 0, data = 0; int32_t id = 0, cnt = 0;
    if (depth > 4 || !plaus(order) || !rd(order, &v, 8) || v != vt_order || !rd(order + of->id_off, &id, 4)) return;
    if (of->div_sub_off && arr(rd, order + of->divs_off, &data, &cnt, 2048))
        for (int32_t k = 0; k < cnt; k++) {
            uint64_t e = 0;
            if (!rd(data + 8ull * (uint64_t)k, &e, 8) || !e) continue;
            uint64_t div = e - of->div_sub_off;
            for (int i = 0; i < o->nd; i++) if (o->d[i].addr == div) { o->d[i].order = id; break; }
        }
    for (int c = 0; c < 2; c++)
        if (arr(rd, order + of->child_off[c], &data, &cnt, 512))
            for (int32_t k = 0; k < cnt; k++) {
                uint64_t ch = 0;
                if (rd(data + 8ull * (uint64_t)k, &ch, 8)) walk_order(of, rd, vt_order, ch, depth + 1, o);
            }
}

int armies_read(const army_facts *f, const orders_facts *of, orders_rd rd, army_vts vt, uint64_t country, int32_t tag,
                army_read *o) {
    memset(o, 0, sizeof *o);
    uint64_t data = 0; int32_t cnt = 0;
    if (!f->ok || !arr(rd, country + f->country_divs_off, &data, &cnt, 20000)) return -1;
    for (int32_t i = 0; i < cnt; i++) {
        uint64_t d = 0, v = 0, p = 0; int32_t dt = 0;
        if (!rd(data + 8ull * (uint64_t)i, &d, 8) || !plaus(d) || !rd(d, &v, 8) || v != vt.army) { o->skipped_type++; continue; }
        if (!rd(d + f->div_tag_off, &dt, 4) || dt != tag) { o->skipped_foreign++; continue; }
        if (o->nd >= ARMIES_MAX_DIVS) { o->truncated = 1; break; }
        army_div *x = &o->d[o->nd];
        memset(x, 0, sizeof *x);
        x->addr = d; x->prov = -1;
        rd(d + f->div_handle_off, &x->h0, 4); rd(d + f->div_handle_off + 4, &x->h1, 4);
        if (rd(d + f->div_loc_off, &p, 8) && plaus(p)) rd(p + f->prov_id_off, &x->prov, 4);
        rd(d + f->str_off, &x->str, 8); rd(d + f->org_off, &x->org, 8);
        uint64_t st = 0;
        if (rd(d + f->stats_off, &st, 8) && plaus(st)) {
            rd(st + f->str_max_off, &x->str_max, 8); rd(st + f->org_max_off, &x->org_max, 8);
            if (x->str_max < 100) x->str_max = 100;
            if (x->org_max < 100) x->org_max = 100;
        }
        if (rd(d + f->div_tmpl_off, &x->tmpl, 8) && plaus(x->tmpl)) rstr(rd, x->tmpl + f->tmpl_name_off, x->tname, sizeof x->tname);
        uint64_t g = 0;
        if (rd(d + f->group_off, &g, 8) && g) {
            int gi = add_group(f, rd, vt, tag, o, g);
            x->group = gi >= 0 ? g : 0;
            if (gi >= 0 && o->g[gi].parent) add_group(f, rd, vt, tag, o, o->g[gi].parent);
        }
        o->nd++;
    }
    /* army groups found as parents are groups too; the parent of an army group is the theatre (not a group): drop it */
    for (int i = 0; i < o->ng; i++)
        if (o->g[i].parent && find_group(o, o->g[i].parent) < 0) o->g[i].parent = 0;
    if (of && of->ok)
        for (int i = 0; i < o->ng; i++)
            for (int l = 0; l < 3; l++) {
                if (!of->list_off[l] || !arr(rd, o->g[i].addr + of->list_off[l], &data, &cnt, 512)) continue;
                for (int32_t k = 0; k < cnt; k++) {
                    uint64_t ord = 0; int32_t id = 0, v32 = 0; uint64_t v = 0;
                    if (!rd(data + 8ull * (uint64_t)k, &ord, 8) || !plaus(ord) || !rd(ord, &v, 8) || v != vt.order) continue;
                    if (rd(ord + of->id_off, &id, 4) && l == 0 && o->g[i].norders < ARMIES_MAX_ORDERS) o->g[i].orders[o->g[i].norders++] = id;
                    (void)v32;
                    walk_order(of, rd, vt.order, ord, 0, o);
                }
            }
    return o->nd;
}

/* ---- the change tracker ---- */

static uint64_t fnv(uint64_t h, const void *p, size_t n) {
    const uint8_t *b = (const uint8_t *)p;
    for (size_t i = 0; i < n; i++) h = (h ^ b[i]) * 1099511628211ull;
    return h;
}
static uint64_t div_hash(const army_div *d, const army_read *r) {
    uint64_t h = 1469598103934665603ull, gh = 0;
    for (int i = 0; i < r->ng; i++) if (r->g[i].addr == d->group) { gh = ((uint64_t)r->g[i].h0 << 32) | r->g[i].h1; break; }
    h = fnv(h, &gh, 8); h = fnv(h, &d->prov, 4); h = fnv(h, &d->order, 4);
    h = fnv(h, &d->str, 8); h = fnv(h, &d->str_max, 8); h = fnv(h, &d->org, 8); h = fnv(h, &d->org_max, 8);
    return fnv(h, d->tname, strlen(d->tname));
}
static uint64_t grp_hash(const army_group *g, const army_read *r) {
    uint64_t h = 1469598103934665603ull, ph = 0;
    for (int i = 0; i < r->ng; i++) if (r->g[i].addr == g->parent) { ph = ((uint64_t)r->g[i].h0 << 32) | r->g[i].h1; break; }
    h = fnv(h, &ph, 8); h = fnv(h, g->orders, sizeof(int32_t) * (size_t)g->norders); h = fnv(h, &g->norders, 4);
    h = fnv(h, g->name, strlen(g->name));
    return fnv(h, g->leader_name, strlen(g->leader_name));
}

void armies_track_reset(armies_track *t, uint64_t epoch, int32_t tag) {
    memset(t, 0, sizeof *t);
    t->epoch = epoch; t->tag = tag;
}

static int slot_of(armies_track *t, uint64_t key, uint8_t kind) {
    for (int i = 0; i < t->n; i++) if (t->s[i].key == key && t->s[i].kind == kind) return i;
    return -1;
}

uint32_t armies_track_update(armies_track *t, const army_read *r) {
    uint32_t next = t->gen + 1; int changed = 0;
    for (int i = 0; i < t->n; i++) t->s[i].seen = 0;
    for (int pass = 0; pass < 2; pass++) {
        int cnt = pass ? r->ng : r->nd;
        for (int i = 0; i < cnt; i++) {
            uint64_t key = pass ? (((uint64_t)r->g[i].h0 << 32) | r->g[i].h1) : (((uint64_t)r->d[i].h0 << 32) | r->d[i].h1);
            uint64_t h = pass ? grp_hash(&r->g[i], r) : div_hash(&r->d[i], r);
            int s = slot_of(t, key, (uint8_t)pass);
            if (s < 0) {
                if (t->n >= ARMIES_TRACK_SLOTS) continue;
                s = t->n++;
                t->s[s].key = key; t->s[s].kind = (uint8_t)pass; t->s[s].hash = h; t->s[s].gen = next; changed = 1;
            } else if (t->s[s].hash != h) { t->s[s].hash = h; t->s[s].gen = next; changed = 1; }
            t->s[s].seen = 1;
        }
    }
    for (int i = 0; i < t->n;) {
        if (t->s[i].seen) { i++; continue; }
        if (t->ngone >= ARMIES_TRACK_GONE) { /* forget the oldest half; older sinces get a full answer */
            int keep = ARMIES_TRACK_GONE / 2;
            memmove(t->gone, t->gone + (t->ngone - keep), sizeof t->gone[0] * (size_t)keep);
            t->ngone = keep; t->gone_floor = t->gone[0].gen;
        }
        t->gone[t->ngone].key = t->s[i].key; t->gone[t->ngone].kind = t->s[i].kind; t->gone[t->ngone].gen = next; t->ngone++;
        t->s[i] = t->s[--t->n]; changed = 1;
    }
    if (changed) t->gen = next;
    return t->gen;
}

/* ---- JSON ---- */

#define PUT(...) do { int w_ = snprintf(out + at, n - at, __VA_ARGS__); if (w_ < 0 || (size_t)w_ >= n - at) return -1; at += (size_t)w_; } while (0)

static uint32_t gen_of(const armies_track *t, uint64_t key, uint8_t kind) {
    for (int i = 0; i < t->n; i++) if (t->s[i].key == key && t->s[i].kind == kind) return t->s[i].gen;
    return UINT32_MAX;
}

int armies_json(const army_facts *f, const armies_track *t, const army_read *r, uint64_t since_epoch, int64_t since,
                char *out, size_t n) {
    size_t at = 0;
    int full = since < 0 || since_epoch != t->epoch || since > (int64_t)t->gen || (t->gone_floor && since < (int64_t)t->gone_floor);
    (void)f;
    PUT("\"epoch\":\"%llx\",\"gen\":%u,\"full\":%s,\"divisions_total\":%d,\"groups_total\":%d,\"skipped_foreign\":%d,\"skipped_type\":%d,"
        "\"truncated\":%s,\"groups\":[",
        (unsigned long long)t->epoch, t->gen, full ? "true" : "false", r->nd, r->ng, r->skipped_foreign, r->skipped_type,
        r->truncated ? "true" : "false");
    int first = 1;
    for (int i = 0; i < r->ng; i++) {
        const army_group *g = &r->g[i];
        uint64_t key = ((uint64_t)g->h0 << 32) | g->h1;
        if (!full && gen_of(t, key, 1) <= (uint32_t)since) continue;
        const army_group *p = NULL;
        for (int k = 0; k < r->ng; k++) if (r->g[k].addr == g->parent) p = &r->g[k];
        PUT("%s{\"id\":\"%08x:%08x\",\"addr\":\"0x%llx\",\"name\":\"%s\",\"parent\":", first ? "" : ",", g->h0, g->h1,
            (unsigned long long)g->addr, g->name);
        if (p) PUT("\"%08x:%08x\"", p->h0, p->h1); else PUT("null");
        PUT(",\"commander\":");
        if (g->leader_name[0]) PUT("\"%s\"", g->leader_name); else PUT("null");
        PUT(",\"orders\":[");
        for (int k = 0; k < g->norders; k++) PUT("%s%d", k ? "," : "", g->orders[k]);
        PUT("]}");
        first = 0;
    }
    PUT("],\"divisions\":[");
    first = 1;
    for (int i = 0; i < r->nd; i++) {
        const army_div *d = &r->d[i];
        uint64_t key = ((uint64_t)d->h0 << 32) | d->h1;
        if (!full && gen_of(t, key, 0) <= (uint32_t)since) continue;
        const army_group *g = NULL;
        for (int k = 0; k < r->ng; k++) if (r->g[k].addr == d->group) g = &r->g[k];
        PUT("%s{\"id\":\"%08x:%08x\",\"army\":", first ? "" : ",", d->h0, d->h1);
        if (g) PUT("\"%08x:%08x\"", g->h0, g->h1); else PUT("null");
        PUT(",\"province\":%d,\"strength\":[%lld,%lld],\"organisation\":[%lld,%lld],\"template\":\"%s\",\"order\":",
            d->prov, (long long)d->str, (long long)d->str_max, (long long)d->org, (long long)d->org_max, d->tname);
        if (d->order) PUT("%d}", d->order); else PUT("null}");
        first = 0;
    }
    PUT("],\"gone\":[");
    first = 1;
    if (!full)
        for (int i = 0; i < t->ngone; i++) {
            if (t->gone[i].gen <= (uint32_t)since) continue;
            PUT("%s{\"id\":\"%08x:%08x\",\"kind\":\"%s\"}", first ? "" : ",", (uint32_t)(t->gone[i].key >> 32), (uint32_t)t->gone[i].key,
                t->gone[i].kind ? "group" : "division");
            first = 0;
        }
    PUT("]");
    return (int)at;
}

int units_parents_moved(int op, int n, const uint64_t *before, const uint64_t *after, uint64_t target, uint64_t *common) {
    uint64_t p0 = 0;
    if (n < 1) return 0;
    for (int a = 0; a < n; a++) {
        uint64_t p = after[a];
        if (!p || p == before[a]) return 0;
        if (!a) p0 = p;
        else if (op != UNITS_RB_FROM_GROUP && p != p0) return 0;
        if (op == UNITS_RB_GROUP_NEW) for (int e = 0; e < n; e++) if (before[e] == p) return 0;
        if (op == UNITS_RB_TO_GROUP && p != target) return 0;
    }
    if (common) *common = op == UNITS_RB_FROM_GROUP ? 0 : p0;
    return 1;
}
