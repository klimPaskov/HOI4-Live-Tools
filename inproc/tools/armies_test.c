/* bridge c9 slice 4: the own armies reader and its change tracker (core/armies.c) on a synthetic image laid out with
 * the 1.20.1.0 facts. Checks: own divisions only (a foreign division in the list and a foreign group are skipped and
 * counted, never printed), a wrong vtable skipped, every field, the army group as a parent, the theatre parent dropped,
 * the plan order holding a division, the generation counter (no change -> same generation), a delta with one changed
 * division, a gone division, a stale or foreign epoch -> full, a buffer too small -> -1. */
#include "../core/armies.h"
#include "../core/ipc.h"
#include <stdio.h>
#include <string.h>

#define BASE 0x200000000ull
static uint8_t mem[0x40000];
static uint64_t top = BASE + 0x10;
static int fails;
static int rd(uint64_t a, void *b, size_t n) {
    if (a < BASE || a + n > BASE + sizeof mem) return 0;
    memcpy(b, mem + (a - BASE), n); return 1;
}
static uint64_t alloc(size_t n) { uint64_t a = top; top += (n + 15) & ~(size_t)15; return a; }
static void w64(uint64_t a, uint64_t v) { memcpy(mem + (a - BASE), &v, 8); }
static void w32(uint64_t a, uint32_t v) { memcpy(mem + (a - BASE), &v, 4); }
static void wstr(uint64_t a, const char *s) {
    size_t n = strlen(s);
    if (n <= 22) { mem[a - BASE] = (uint8_t)(n << 1); memcpy(mem + (a + 1 - BASE), s, n); }
    else { uint64_t d = alloc(n + 1); memcpy(mem + (d - BASE), s, n); mem[a - BASE] = 1; w64(a + 8, n); w64(a + 16, d); }
}
static void check(const char *what, int ok) { printf("%s %s\n", ok ? "ok  " : "FAIL", what); if (!ok) fails++; }

enum { VT_ARMY = 0x1034b0eb0, VT_GROUP = 0x10351b520, VT_ORDER = 0x103519000, TAG = 7 };

static uint64_t group(const char *name, uint32_t h, uint64_t parent, int32_t tag, const char *leader) {
    uint64_t g = alloc(0x300);
    /* live F18 (9 Dec): the group's handle is at +0x8 (the MCP's army cards match on it); +0x18 holds an embedded
     * vtable pointer, identical for every group, which collapsed 9 armies into one */
    w64(g, VT_GROUP); w32(g + 0x8, 0x10); w32(g + 0xc, h); w64(g + 0x18, 0x10351b5c0); w32(g + 0x3c, (uint32_t)tag); wstr(g + 0x160, name);
    w64(g + 0x1b0, parent);
    if (leader) { uint64_t l = alloc(0x80); wstr(l + 0x38, leader); w64(g + 0x88, l); }
    return g;
}
static uint64_t stats;
static uint64_t division(uint32_t h, uint64_t g, int32_t tag, uint64_t prov, uint64_t tmpl, int64_t str, int64_t org) {
    uint64_t d = alloc(0x500);
    w64(d, VT_ARMY); w32(d + 0x18, 0x20); w32(d + 0x1c, h); w32(d + 0x1d8, (uint32_t)tag);
    w64(d + 0x1f0, prov); w64(d + 0x3b0, tmpl); w64(d + 0xc0, g); w64(d + 0x138, stats);
    w64(d + 0x418, (uint64_t)str); w64(d + 0x420, (uint64_t)org);
    return d;
}

int main(void) {
    army_facts f = {0};
    f.ok = 1; f.vt_army = VT_ARMY; f.vt_group = VT_GROUP;
    f.str_off = 0x418; f.org_off = 0x420; f.stats_off = 0x138; f.str_max_off = 0x270; f.org_max_off = 0x268;
    f.group_off = 0xc0; f.prov_id_off = 0x9c; f.group_tag_off = 0x3c;
    f.country_divs_off = 0x250; f.div_handle_off = 0x18; f.div_tag_off = 0x1d8; f.div_loc_off = 0x1f0; f.div_tmpl_off = 0x3b0;
    f.tmpl_name_off = 0x20; f.grp_handle_off = 0x8; f.grp_name_off = 0x160; f.grp_leader_off = 0x88; f.grp_parent_off = 0x1b0;
    f.leader_name_off = 0x38;
    orders_facts of = {0};
    of.ok = 1; of.id_off = 0x214; of.list_off[0] = 0x98; of.list_off[1] = 0xb0; of.list_off[2] = 0xc8;
    of.child_off[0] = 0x1c8; of.child_off[1] = 0x2a0; of.divs_off = 0x1e0; of.div_sub_off = 0x10;
    army_vts vt = {VT_ARMY, VT_GROUP, VT_ORDER};

    stats = alloc(0x300); w64(stats + 0x270, 1000); w64(stats + 0x268, 60000);
    uint64_t theatre = alloc(0x80); w64(theatre, 0x103000000);
    uint64_t ag = group("Heeresgruppe Nord", 1, theatre, TAG, "von Bock");
    uint64_t a1 = group("1. Armee", 2, ag, TAG, NULL);
    uint64_t foreign = group("Armia Krakow", 3, 0, 9, "Szylling");
    uint64_t prov = alloc(0x100); w32(prov + 0x9c, 6521);
    uint64_t tmpl = alloc(0x80); wstr(tmpl + 0x20, "Infanterie-Division");
    uint64_t d1 = division(101, a1, TAG, prov, tmpl, 950, 52000);
    uint64_t d2 = division(102, a1, TAG, prov, tmpl, 1000, 60000);
    uint64_t d3 = division(103, foreign, 9, prov, tmpl, 1000, 60000);   /* another country's, in the list */
    uint64_t d4 = division(104, foreign, TAG, prov, tmpl, 1000, 60000); /* own division under a foreign group */
    uint64_t junk = alloc(0x500); w64(junk, 0x1234560);                 /* not a CArmy */
    /* a front order of the army holding d2 (membership base = division + 0x10), a child arrow holding d1 */
    uint64_t root = alloc(0x400), arrow = alloc(0x400);
    w64(root, VT_ORDER); w32(root + 0x214, 77); w64(arrow, VT_ORDER); w32(arrow + 0x214, 78);
    uint64_t rd_divs = alloc(16), ar_divs = alloc(16), kids = alloc(16), top_list = alloc(16);
    w64(rd_divs, d2 + 0x10); w64(root + 0x1e0, rd_divs); w32(root + 0x1ec, 1);
    w64(ar_divs, d1 + 0x10); w64(arrow + 0x1e0, ar_divs); w32(arrow + 0x1ec, 1);
    w64(kids, arrow); w64(root + 0x1c8, kids); w32(root + 0x1d4, 1);
    w64(top_list, root); w64(a1 + 0x98, top_list); w32(a1 + 0xa4, 1);
    uint64_t country = alloc(0x400), list = alloc(64);
    w64(list, d1); w64(list + 8, d2); w64(list + 16, d3); w64(list + 24, d4); w64(list + 32, junk);
    w64(country + 0x250, list); w32(country + 0x25c, 5);

    static army_read r; static armies_track t; static char out[65536];
    check("reads the own divisions", armies_read(&f, &of, rd, vt, country, TAG, &r) == 3);
    check("a foreign division in the list is skipped and counted", r.skipped_foreign >= 2);
    check("a wrong vtable is skipped and counted", r.skipped_type >= 1);
    check("two own groups (army + army group), no foreign group", r.ng == 2);
    check("each group keeps its own handle (live F18)", r.ng == 2 && r.g[0].h1 != r.g[1].h1);
    armies_track_reset(&t, 0xabc, TAG);
    uint32_t g1 = armies_track_update(&t, &r);
    int w = armies_json(&f, &t, &r, 0, -1, out, sizeof out);
    check("full answer written", w > 0 && strstr(out, "\"full\":true"));
    check("no foreign name or id printed", !strstr(out, "Krakow") && !strstr(out, "Szylling") && !strstr(out, "00000067"));
    check("division fields", strstr(out, "{\"id\":\"00000020:00000065\",\"army\":\"00000010:00000002\",\"province\":6521,"
                                          "\"strength\":[950,1000],\"organisation\":[52000,60000],\"template\":\"Infanterie-Division\",\"order\":78}") != NULL);
    check("the deepest order holds a division", strstr(out, "\"id\":\"00000020:00000066\",\"army\":\"00000010:00000002\"") && strstr(out, "\"order\":77}"));
    check("an own division under a foreign group has no army", strstr(out, "{\"id\":\"00000020:00000068\",\"army\":null") != NULL);
    check("army -> army group, commander, top orders",
          strstr(out, "\"name\":\"1. Armee\",\"parent\":\"00000010:00000001\",\"commander\":null,\"orders\":[77]}") != NULL);
    check("the army group's theatre parent is dropped",
          strstr(out, "\"name\":\"Heeresgruppe Nord\",\"parent\":null,\"commander\":\"von Bock\",\"orders\":[]}") != NULL);
    /* an army group is a class of its own in the game (10CArmyGroup): read with the army class only, every army's
     * parent was dropped and no army group listed (a live group of 7 armies: parent null on every army, 48 skipped) */
    {
        static army_read r2; static armies_track t2; static char o2[65536];
        w64(ag, 0x10351b600);
        armies_read(&f, &of, rd, vt, country, TAG, &r2);
        armies_track_reset(&t2, 0xabd, TAG); armies_track_update(&t2, &r2);
        armies_json(&f, &t2, &r2, 0, -1, o2, sizeof o2);
        check("without the army-group class the army's parent is lost (the live fault)",
              r2.ng == 1 && strstr(o2, "\"name\":\"1. Armee\",\"parent\":null") != NULL);
        army_vts vt2 = vt; vt2.army_group = 0x10351b600;
        armies_read(&f, &of, rd, vt2, country, TAG, &r2);
        armies_track_reset(&t2, 0xabe, TAG); armies_track_update(&t2, &r2);
        armies_json(&f, &t2, &r2, 0, -1, o2, sizeof o2);
        check("with the army-group class: army -> army group, and the group listed",
              r2.ng == 2 && strstr(o2, "\"name\":\"1. Armee\",\"parent\":\"00000010:00000001\"") &&
                  strstr(o2, "\"name\":\"Heeresgruppe Nord\",\"parent\":null"));
        w64(ag, VT_GROUP);
    }

    armies_read(&f, &of, rd, vt, country, TAG, &r);
    check("an unchanged read keeps the generation", armies_track_update(&t, &r) == g1);
    w64(d1 + 0x420, 40000); /* d1 loses organisation */
    armies_read(&f, &of, rd, vt, country, TAG, &r);
    uint32_t g2 = armies_track_update(&t, &r);
    w = armies_json(&f, &t, &r, 0xabc, g1, out, sizeof out);
    check("a change bumps the generation once", g2 == g1 + 1);
    check("the delta holds only the changed division", w > 0 && strstr(out, "\"full\":false") && strstr(out, "00000020:00000065") &&
                                                         !strstr(out, "00000020:00000066") && strstr(out, "\"groups\":[]"));
    w32(country + 0x25c, 1); /* only d1 left */
    armies_read(&f, &of, rd, vt, country, TAG, &r);
    uint32_t g3 = armies_track_update(&t, &r);
    w = armies_json(&f, &t, &r, 0xabc, g2, out, sizeof out);
    check("gone divisions are listed", g3 == g2 + 1 && strstr(out, "{\"id\":\"00000020:00000066\",\"kind\":\"division\"}"));
    w = armies_json(&f, &t, &r, 0xdef, g2, out, sizeof out);
    check("another epoch gets a full answer", w > 0 && strstr(out, "\"full\":true") && strstr(out, "\"gone\":[]"));
    w = armies_json(&f, &t, &r, 0xabc, g3 + 5, out, sizeof out);
    check("a generation from the future gets a full answer", w > 0 && strstr(out, "\"full\":true"));
    check("a buffer too small is refused", armies_json(&f, &t, &r, 0, -1, out, 40) == -1);

    /* the worst case fits one IPC answer: every slot full, the longest names and order lists, the largest numbers */
    {
        static army_read big; static armies_track bt; static char bout[4 * IPC_FRAG_MAX];
        memset(&big, 0, sizeof big);
        big.nd = ARMIES_MAX_DIVS; big.ng = ARMIES_MAX_GROUPS;
        for (int i = 0; i < big.ng; i++) {
            army_group *g = &big.g[i];
            g->addr = 0x7fffffff0000ull + (uint64_t)i * 0x1000; g->parent = i ? big.g[0].addr : 0; g->h0 = 0xffffffffu; g->h1 = (uint32_t)i;
            memset(g->name, 'N', 63); memset(g->leader_name, 'L', 63); g->leader = 1;
            g->norders = ARMIES_MAX_ORDERS; for (int k = 0; k < ARMIES_MAX_ORDERS; k++) g->orders[k] = -2147483647;
        }
        for (int i = 0; i < big.nd; i++) {
            army_div *d = &big.d[i];
            d->group = big.g[i % big.ng].addr; d->h0 = 0xffffffffu; d->h1 = (uint32_t)i; d->prov = -2147483647; d->order = -2147483647;
            d->str = d->str_max = d->org = d->org_max = INT64_MIN + 1; memset(d->tname, 'T', 63);
        }
        armies_track_reset(&bt, 0xffffffffffffull, TAG); armies_track_update(&bt, &big);
        int bw = armies_json(&f, &bt, &big, 0, -1, bout, sizeof bout);
        printf("  worst-case full answer: %d bytes of %d\n", bw, IPC_FRAG_MAX);
        check("the worst-case full answer fits one IPC answer (facts and envelope: 2 KiB)", bw > 0 && bw + 2048 <= IPC_FRAG_MAX);
    }

    /* a name cut inside a UTF-8 character is cut before it (the answer stays valid UTF-8) */
    {
        char longname[80]; memset(longname, 'x', 62); memcpy(longname + 62, "\xc3\x9f-Division", 12);
        uint64_t t2 = alloc(0x80); wstr(t2 + 0x20, longname); w64(d1 + 0x3b0, t2);
        armies_read(&f, &of, rd, vt, country, TAG, &r);
        int found = 0;
        for (int i = 0; i < r.nd; i++)
            if (r.d[i].h1 == 101) found = strlen(r.d[i].tname) == 62 && r.d[i].tname[61] == 'x';
        check("a template name cut inside a UTF-8 character drops the partial character", found);
        w64(d1 + 0x3b0, tmpl);
    }
    /* the module's read-back of army-group commands: a new group is ONE parent none had; into a named group; out of it */
    {
        uint64_t b[3] = {0x100, 0x100, 0x200}, a[3] = {0x900, 0x900, 0x900}, cm = 0;
        check("a new army group: every army under one parent none had before", units_parents_moved(UNITS_RB_GROUP_NEW, 3, b, a, 0, &cm) == 1 && cm == 0x900);
        uint64_t a2[3] = {0x900, 0x900, 0x200};
        check("a new army group: an army still under its old parent is not executed", units_parents_moved(UNITS_RB_GROUP_NEW, 3, b, a2, 0, &cm) == 0);
        uint64_t a3[3] = {0x900, 0x901, 0x900};
        check("a new army group: two different new parents is not one group", units_parents_moved(UNITS_RB_GROUP_NEW, 3, b, a3, 0, &cm) == 0);
        uint64_t b4[2] = {0x100, 0x200}, a4[2] = {0x200, 0x200};
        check("a new army group: a parent one army already had is not new", units_parents_moved(UNITS_RB_GROUP_NEW, 2, b4, a4, 0, &cm) == 0);
        check("into a named army group: the target is the parent", units_parents_moved(UNITS_RB_TO_GROUP, 3, b, a, 0x900, &cm) == 1);
        check("into a named army group: another parent is not executed", units_parents_moved(UNITS_RB_TO_GROUP, 3, b, a, 0x901, &cm) == 0);
        uint64_t a5[3] = {0x50, 0x51, 0x52};
        check("out of an army group: each parent changed", units_parents_moved(UNITS_RB_FROM_GROUP, 3, b, a5, 0, &cm) == 1);
        check("out of an army group: an unreadable (0) parent is not executed", units_parents_moved(UNITS_RB_FROM_GROUP, 1, b, (uint64_t[]){0}, 0, &cm) == 0);
        check("no armies: nothing executed", units_parents_moved(UNITS_RB_GROUP_NEW, 0, b, a, 0, &cm) == 0);
    }
    army_facts off = f; off.ok = 0;
    check("unresolved facts read nothing", armies_read(&off, &of, rd, vt, country, TAG, &r) == -1);
    printf("%s\n", fails ? "ARMIES FAIL" : "ARMIES ALL PASS");
    return fails != 0;
}
