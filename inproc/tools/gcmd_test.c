/* the command-row argument rules (core/gcmds.c ranges through cmd2_fields_args), offline. */
#include "../core/cmd2.h"
#include "../core/gcmds.h"
#include <stdio.h>
#include <string.h>
extern const cmd_spec CMD2_SPECS[]; extern const int CMD2_NSPECS;
static const cmd_spec *find(const char *op) { for (int i = 0; i < CMD2_NSPECS; i++) if (!strcmp(CMD2_SPECS[i].op, op)) return &CMD2_SPECS[i]; return NULL; }
int main(void) {
    struct { const char *op; int nv; int64_t v; int want_ok; } c[] = {
        {"plan.mode", 1, 0, 1}, {"plan.mode", 1, 2, 1}, {"plan.mode", 1, 3, 0}, {"plan.mode", 1, -1, 0}, {"plan.mode", 0, 0, 0},
        {"plan.motorization", 1, 2, 1}, {"plan.motorization", 1, 3, 0}, {"plan.clear", 0, 0, 1}, {"plan.clear", 1, 0, 0},
        {"plan.halt", 0, 0, 1}, {"division.disband", 1, 1, 1}, {"division.disband", 1, 0, 0},
        {"template.obsolete", 1, 1, 1}, {"template.obsolete", 1, 2, 0}, {"design.rename", 1, 65, 1}, {"design.rename", 1, 10, 0},
        {"design.rename", 0, 0, 0}, {"peace.pass", 0, 0, 1}};
    int bad = 0;
    for (size_t i = 0; i < sizeof c / sizeof c[0]; i++) {
        const cmd_spec *s = find(c[i].op); int64_t v[1] = {c[i].v};
        if (!s) { printf("skip %s (its family file is absent)\n", c[i].op); continue; }
        const char *r = s ? cmd2_fields_args(s, 1, c[i].nv, v, 0, 0, 0, 0) : "no spec";
        int ok = r == NULL; if (ok != c[i].want_ok) bad++;
        printf("%s %s nv=%d v=%lld -> %s\n", ok == c[i].want_ok ? "ok  " : "FAIL", c[i].op, c[i].nv, (long long)c[i].v, r ? r : "accepted");
    }
    { /* a G_STR row: the bytes after the numbers become the name */
        const cmd_spec *s = find("design.rename"); int64_t v[3] = {'A', 'b', 'c'}; char nm[64];
        if (s) {
        const char *r = cmd2_fields_args(s, 1, 3, v, 0, 0, 0, 0);
        int ok = !r && gcmd_str_copy(s, 3, v, nm, sizeof nm) && !strcmp(nm, "Abc");
        if (!ok) bad++;
        printf("%s design.rename \"Abc\" -> %s\n", ok ? "ok  " : "FAIL", r ? r : nm);
        int64_t lng[64]; for (int k = 0; k < 64; k++) lng[k] = 'x';
        r = cmd2_fields_args(s, 1, 64, lng, 0, 0, 0, 0);
        if (!r) bad++;
        printf("%s design.rename 64 bytes -> %s\n", r ? "ok  " : "FAIL", r ? r : "accepted");
        }
    }
    { /* the template builders' cell edits (G_VLIST): quads, grid 1..2, each cell once; an edit changes a cell */
        struct { const char *op; int nv; int64_t v[12]; int want_ok; } t[] = {
            {"template.create", 0, {0}, 1}, {"template.create", 4, {1, 0, 0, 5}, 1}, {"template.create", 8, {1, 0, 0, 5, 2, 0, 3, 0}, 1},
            {"template.create", 4, {3, 0, 0, 5}, 0}, {"template.create", 3, {1, 0, 0}, 0}, {"template.create", 8, {1, 0, 0, 5, 1, 0, 0, 6}, 0},
            {"template.create", 4, {1, 32, 0, 5}, 0}, {"template.create", 4, {1, 0, 0, -1}, 0}, {"template.create", 8, {0, 0, 0, 0, 1, 0, 0, 5}, 0},
            {"template.edit", 0, {0}, 0}, {"template.edit", 4, {2, 1, 0, 7}, 1}};
        for (size_t i = 0; i < sizeof t / sizeof t[0]; i++) {
            const cmd_spec *s = find(t[i].op);
            if (!s) { printf("skip %s (its family file is absent)\n", t[i].op); continue; }
            const char *r = gcmd_args(s, 1, t[i].nv, t[i].v, 0, 0, 0, 0);
            int ok = r == NULL; if (ok != t[i].want_ok) bad++;
            printf("%s %s nv=%d -> %s\n", ok == t[i].want_ok ? "ok  " : "FAIL", t[i].op, t[i].nv, r ? r : "accepted");
        }
        int64_t many[36] = {0}; for (int k = 0; k < 36; k += 4) { many[k] = 1; many[k + 1] = k / 4; }
        const cmd_spec *s = find("template.create");
        if (s) { const char *r = gcmd_args(s, 1, 36, many, 0, 0, 0, 0); if (!r) bad++; printf("%s template.create 9 edits -> %s\n", r ? "ok  " : "FAIL", r ? r : "accepted"); }
    }
    { /* air.deploy: one air base, the design as obj2, the number of planes */
        const cmd_spec *s = find("air.deploy");
        if (s) {
            struct { int n, nv; int64_t v; int obj2, flag, want; const char *what; } t[] = {
                {1, 1, 50, 1, 0, 1, "50 planes of a design"}, {1, 1, 0, 1, 0, 0, "0 planes"}, {1, 1, 1001, 1, 0, 0, "1001 planes"},
                {1, 1, 50, 0, 0, 0, "no design"}, {2, 1, 50, 1, 0, 0, "two bases"}, {1, 0, 0, 1, 0, 0, "no number"},
                {1, 1, 50, 1, 1, 0, "a flag"}};
            for (unsigned i = 0; i < sizeof t / sizeof t[0]; i++) {
                const char *r = gcmd_args(s, t[i].n, t[i].nv, &t[i].v, t[i].flag, t[i].obj2, 0, 0);
                int okk = (r == NULL) == t[i].want; if (!okk) bad++;
                printf("%s air.deploy %s -> %s\n", okk ? "ok  " : "FAIL", t[i].what, r ? r : "accepted");
            }
        }
    }
    printf(bad ? "GRANGE FAILED\n" : "GRANGE ALL PASS\n"); return bad != 0;
}
