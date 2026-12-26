/* HOI4 Live Tools in-process module: loading a save inside the running session, for test beds only (see testload.h). */
#include "testload.h"
#include "cmd.h"
#include <string.h>
#include <stdio.h>

static uint32_t t_rd32(const uint8_t *p) { uint32_t v; memcpy(&v, p, 4); return v; }
static uint64_t t_rel(uint64_t a, uint32_t disp) { return a + 4 + (uint64_t)(int64_t)(int32_t)disp; }

/* every match of pat in __text: the count, the first address and its captures */
static unsigned t_find_all(const scan_image *im, const char *pat, uint64_t *first, uint32_t *caps, int maxcaps) {
    const uint8_t *t = scan_ptr(im, im->text_addr, im->text_size);
    unsigned hits = 0; uint32_t tmp[8];
    for (uint64_t i = 0; t && i + 0x40 < im->text_size; i++)
        if (cmd_pmatch(t + i, 0x40, pat, hits ? tmp : caps, maxcaps)) { if (!hits) *first = im->text_addr + i; hits++; }
    return hits;
}

int testload_scan(const scan_image *im, testload_facts *f) {
    memset(f, 0, sizeof *f);
    uint32_t a[6], b[4], w[4];
    uint64_t sa = 0, sb = 0, sw = 0;
    /* savecheck's load: controller = idler->vfunc(slot)(); rdx = &gs[+tag] if gs[+tag] > 0 else &gs[+alt]; load(ctrl, &desc, rdx) */
    unsigned na = t_find_all(im, "48 8b 07 ff 90 D 49 8d ?? D 49 8d ?? D 41 83 ?? D 00 48 0f 4f ?? 48 8d ?? D 48 89 c7 e8 D", &sa, a, 6);
    /* savecheck's description: lea rdi,[rbp+desc]; call ctor; the inline literal "Test_01." */
    unsigned nb = t_find_all(im, "48 8d bd D e8 D c6 85 ?? ?? ?? ?? 18 48 b8 54 65 73 74 5f 30 31 2e", &sb, b, 2);
    /* the load window's confirm: if (desc[+0x44]) { ctrl = window->idler->vfunc(slot)(); ok = load(ctrl, desc, desc + 0x48) } */
    unsigned nw = t_find_all(im, "80 7e 44 00 74 ?? 49 89 f6 48 89 fb 48 8b bf ?? ?? ?? ?? 48 8b 07 ff 90 D 49 8d 56 48 48 89 c7 4c 89 f6 e8 D", &sw, w, 2);
    if (na != 1 || nb != 1 || nw != 1) {
        snprintf(f->evidence, sizeof f->evidence, "save load anchors: savecheck load %u, savecheck description %u, load window %u (want 1 each)", na, nb, nw);
        return 0;
    }
    uint64_t load_a = t_rel(sa + 46, a[5]), load_w = t_rel(sw + 39, w[1]);
    if (load_a != load_w || a[0] != w[0] || a[1] != a[3] || a[2] != a[1] + 4 || (int32_t)a[4] != (int32_t)b[0]) {
        snprintf(f->evidence, sizeof f->evidence, "save load anchors disagree: load 0x%llx / 0x%llx, slot 0x%x / 0x%x, tag +0x%x/+0x%x (cmp +0x%x), desc %d / %d",
                 (unsigned long long)load_a, (unsigned long long)load_w, a[0], w[0], a[1], a[2], a[3], (int32_t)a[4], (int32_t)b[0]);
        return 0;
    }
    int32_t desc = (int32_t)b[0];
    /* the name string: the first lea rdi,[rbp+desc+N] between the constructor and the load (N small: the folder string is at +0) */
    const uint8_t *p = scan_ptr(im, sb, sa > sb && sa - sb < 0x200 ? (size_t)(sa - sb) : 0);
    uint32_t name = 0;
    for (uint64_t i = 16; p && i + 7 <= sa - sb && !name; i++)
        if (p[i] == 0x48 && p[i + 1] == 0x8d && p[i + 2] == 0xbd) {
            int32_t d = (int32_t)t_rd32(p + i + 3);
            if (d > desc && d - desc <= 0x40) name = (uint32_t)(d - desc);
        }
    /* the destructor: lea rdi,[rbp+desc]; call D, the first after the load */
    uint64_t dtor = 0; uint32_t dd[2];
    const uint8_t *q = scan_ptr(im, sa, 0x300);
    for (uint64_t i = 0; q && i + 12 < 0x300 && !dtor; i++)
        if (cmd_pmatch(q + i, 12, "48 8d bd D e8 D", dd, 2) && (int32_t)dd[0] == desc) dtor = t_rel(sa + i + 8, dd[1]);
    int optimized = !strcmp(im->uuid, "159A46AC-9085-3693-BBFF-51198B03538C");
    if (optimized) {
        /* savecheck destroys Test_02, the loaded Test_01, then the original Test_01.
         * All three calls must agree and their stack slots must be consecutive. */
        uint32_t v[6];
        const uint8_t *tail = scan_ptr(im, sa + 0x36c, 36);
        if (!tail || !cmd_pmatch(tail, 36, "48 8d bd D e8 D 48 8d bd D e8 D 48 8d bd D e8 D", v, 6) ||
            v[2] != b[0] || v[4] - v[2] != 0xb8 || v[0] - v[4] != 0xb8 ||
            v[1] != v[3] + 12 || v[3] != v[5] + 12) {
            snprintf(f->evidence, sizeof f->evidence, "savecheck description cleanup mismatch");
            return 0;
        }
        dtor = t_rel(sa + 0x36c + 20, v[3]);
    }
    if (!name || !dtor) {
        snprintf(f->evidence, sizeof f->evidence, "savecheck at 0x%llx: the description's name (+0x%x) or destructor (0x%llx) not found",
                 (unsigned long long)sa, name, (unsigned long long)dtor);
        return 0;
    }
    f->load = load_a; f->desc_ctor = t_rel(sb + 8, b[1]); f->desc_dtor = dtor;
    f->ctrl_slot = a[0]; f->tag_off = a[1]; f->tag_alt_off = a[2]; f->name_off = name;
    f->desc_size = optimized ? 0xb8 : 0xc8; /* final allocator at +0xb0 or +0xc0 */
    f->ok = f->ctrl_slot && f->ctrl_slot < 0x1000 && f->tag_off < 0x2000 && f->name_off == 0x18;
    snprintf(f->evidence, sizeof f->evidence, "savecheck 0x%llx and load window 0x%llx agree: load 0x%llx, controller slot 0x%x, player tag +0x%x/+0x%x, "
             "description ctor 0x%llx dtor 0x%llx name +0x%x", (unsigned long long)sa, (unsigned long long)sw, (unsigned long long)f->load,
             f->ctrl_slot, f->tag_off, f->tag_alt_off, (unsigned long long)f->desc_ctor, (unsigned long long)f->desc_dtor, f->name_off);
    return f->ok;
}

const char *testload_name_check(const char *name) {
    size_t n = name ? strlen(name) : 0;
    if (n < 6 || n > TESTLOAD_NAME_MAX) return "name: 6..22 bytes, ending in .hoi4 (a file of the game's own save folder)";
    if (name[0] == '.') return "name: must not start with a dot";
    for (size_t i = 0; i < n; i++) {
        char c = name[i];
        if (!((c >= 'A' && c <= 'Z') || (c >= 'a' && c <= 'z') || (c >= '0' && c <= '9') || c == '_' || c == '-' || c == '.'))
            return "name: only A-Z a-z 0-9 _ - . (no folder, no path)";
    }
    if (strcmp(name + n - 5, ".hoi4")) return "name: must end in .hoi4";
    return NULL;
}

int testload_save_dir(int argc, char *const *argv, const char *home, char *out, size_t n) {
    const char *ud = NULL;
    for (int i = 1; i < argc && argv; i++)
        if (argv[i] && !strncmp(argv[i], "-userdir=", 9) && argv[i][9]) ud = argv[i] + 9;
    int w;
    if (ud) w = snprintf(out, n, "%s%ssave games", ud, ud[strlen(ud) - 1] == '/' ? "" : "/");
    else if (home && *home) w = snprintf(out, n, "%s/Documents/Paradox Interactive/Hearts of Iron IV/save games", home);
    else return 0;
    return w > 0 && (size_t)w < n;
}

int testload_magic_ok(const uint8_t *b, size_t n) {
    if (n >= 7 && (!memcmp(b, "HOI4txt", 7) || !memcmp(b, "HOI4bin", 7))) return 1;
    return n >= 4 && !memcmp(b, "PK\3\4", 4);
}
