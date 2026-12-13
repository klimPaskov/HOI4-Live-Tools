/* seat G (c10, 13 Dec 2026): the seat G rows' argument rules (core/gcmds.c ranges through cmd2_fields_args), offline. */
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
    printf(bad ? "GRANGE FAILED\n" : "GRANGE ALL PASS\n"); return bad != 0;
}
