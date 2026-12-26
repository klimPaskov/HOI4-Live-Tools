/* bb4c has no out-of-line progress getter, country lookup, scope setter
 * or prerequisite test. Require matching instructions in each consumer. */
static int focus_scope_inline(const scan_image *im, uint64_t f, focus_facts *o) {
    uint32_t c[8]; unsigned n; scan_cap vt;
    if (!scan_class_vtable(im, "11CEventScope", &vt) || !vt.value) return 0;
    long k = pfind_at(im, f, 0x200,
        "48 8d 05 D 48 83 c0 10 48 89 85 D 48 89 85 D 48 b8 00 00 00 00 01 00 00 00 "
        "48 89 85 D c7 85 D 9e ba a6 5e", c, 8, &n);
    if (k < 0 || n != 1 || rel_at(f + k, 7, c[0]) + 16 != vt.value || c[3] != c[2]+8 || c[4] != c[2]+16) return 0;
    uint32_t frame = c[2];
    k = pfind_at(im, f, 0x220, "48 8d 1d D 48 8b 03 48 89 85 D 48 89 85 D", c, 8, &n);
    if (k < 0 || n != 1 || c[1] != frame + 0x50 || c[2] != frame + 0x58) return 0;
    uint64_t null_ref = rel_at(f + k, 7, c[0]);
    /* Find the ordinary single-scope ctor. Its vptr, seed and null reference
     * must match the inlined construction. The game then writes just the tag. */
    unsigned hits = 0;
    for (size_t i = 0; i + 1 < im->nfstarts; ++i) {
        uint64_t a = im->fstarts[i];
        if (im->fstarts[i+1] - a != 160) continue;
        const uint8_t *b = scan_ptr(im, a, 160);
        if (!b || b[4] != 0x48 || !cmd_pmatch(b, 160,
             "55 48 89 e5 48 8d 05 D 48 89 07 48 b8 00 00 00 00 01 00 00 00 48 89 47 08 "
             "c7 47 10 9e ba a6 5e 48 89 7f 18 48 89 7f 20 48 89 7f 28 0f 57 c0 0f 11 47 30 0f 11 47 40 "
             "48 8d 05 D 48 8b 00 48 89 47 50 48 89 47 58", c, 8) ||
            rel_at(a, 11, c[0]) != vt.value || rel_at(a, 65, c[1]) != null_ref ||
            !cmd_pmatch(b + 145, 15, "c6 87 ac 00 00 00 01 5d c3", c, 8)) continue;
        o->scope_ctor = a; hits++;
    }
    if (hits != 1 || !scan_q(im, vt.value, &o->scope_dtor) || !in_text(im, o->scope_dtor)) return 0;
    k = pfind_at(im, o->scope_dtor, 0x60, "48 8b bb a0 00 00 00 48 83 c4 08 5b 5d e9 D", c, 8, &n);
    if (k < 0 || n != 1) return 0;
    uint64_t destroy = rel_at(o->scope_dtor + k, 18, c[0]);
    k = pfind_at(im, f, 0x990, "48 8b bd D e8 D", c, 8, &n);
    if (k < 0 || n != 2 || c[0] != frame + 0xa0 || rel_at(f + k, 12, c[1]) != destroy) return 0;
    return pfind_at(im, f, 0x300, "41 8b 44 24 08 89 85 D 4c 89 75 c8 4d 85 f6", c, 8, &n) >= 0
        && n == 1 && c[0] == frame + 8;
}

static int focus_groups_inline(const scan_image *im, uint64_t f, focus_facts *o) {
    uint32_t c[8]; unsigned n;
    long k = pfind_at(im, f, 0x300,
        "44 8b b0 D 45 85 f6 0f 8e D 48 8d 0d D 80 b9 D 00 0f 85", c, 8, &n);
    if (k < 0 || n != 1) return 0;
    o->prereq_cnt_off = c[0];
    o->skip_prereq = rel_at(f + k, 23, c[2]) + c[3];
    if (pfind_at(im, f, 0x340, "48 8b 45 d0 48 8b 80 D 48 89 b5 D 48 8b 1c f0", c, 8, &n) < 0 ||
        n != 1 || c[0]+12 != o->prereq_cnt_off) return 0;
    o->prereq_arr_off = c[0];
    if (pfind_at(im, f, 0x380, "48 63 43 B 48 85 c0 0f 84 D 48 8b 4b B", c, 8, &n) < 0 ||
        n != 1 || c[2]+12 != c[0]) return 0;
    o->grp_cnt_off = c[0]; o->grp_arr_off = c[2];
    k = pfind_at(im, f, 0x400, "48 89 df 48 8d b5 D 4c 89 ea e8 D 84 c0 74", c, 8, &n);
    if (k < 0 || n != 1) return 0;
    o->allowed_fn = rel_at(f + k, 18, c[1]);
    uint32_t frame = c[0];
    /* The allowed members are tested against the same completed-focus set.
     * An empty filtered list takes the failure branch. */
    if (pfind_at(im, f, 0x500, "48 63 45 8c 48 85 c0 0f 84 D 48 8d 04 c6 41 8b 4f B 49 8b 57 B", c, 8, &n) < 0 ||
        n != 1 || c[1] != o->done_mask_off || c[2] != o->done_data_off) return 0;
    k = pfind_at(im, f, 0x780,
        "44 8b b0 D 45 85 f6 7e 39 45 31 ff 48 8d 9d D 90 48 8b 45 d0 48 8b 80 D 4a 8b 3c f8 "
        "48 8b 75 c8 48 89 da 4c 89 e9 e8 D 84 c0 0f 85", c, 8, &n);
    if (k < 0 || n != 1 || c[0] != c[2]+12 || c[1] != frame) return 0;
    o->mutex_cnt_off = c[0]; o->mutex_arr_off = c[2]; o->mutex_fn = rel_at(f + k, 53, c[3]);
    if (pfind_at(im, o->mutex_fn, 0xa0, "4d 63 74 24 B 4d 85 f6 0f 84 D 4c 89 7d 88 49 8b 44 24 B", c, 8, &n) < 0 ||
        n != 1 || c[0] != o->grp_cnt_off || c[2] != o->grp_arr_off) return 0;
    if (pfind_at(im, f, 0x800, "48 8b 45 d0 80 b8 D 00 0f 84", c, 8, &n) < 0 || n != 1) return 0;
    o->cap_ok_off = c[0];
    k = pfind_at(im, f, 0x800, "49 8b 84 24 D 80 b8 D 00 0f 84 D 48 8d 05 D 80 b8 D 00 0f 85", c, 8, &n);
    if (k < 0 || n != 1) return 0;
    o->cap_obj_off = c[0]; o->cap_flag_off = c[1]; o->skip_cap = rel_at(f + k, 28, c[3]) + c[4];
    k = pfind_at(im, f, 0x900,
        "48 8d b5 D 48 8b 7d d0 4c 89 ea e8 D 84 c0 74 ?? 48 8b 7d d0 48 81 c7 D 48 8d b5 D e8 D", c, 8, &n);
    if (k < 0 || n != 1 || c[0] != frame || c[3] != frame || rel_at(f + k, 19, c[1]) != o->allowed_fn) return 0;
    o->trigger_off = c[2]; o->trigger_fn = rel_at(f + k, 46, c[4]);
    return in_text(im, o->mutex_fn) && in_text(im, o->trigger_fn) && in_text(im, o->allowed_fn);
}

static int focus_execution_inline(const scan_image *im, const cmd_type *ft, focus_facts *o) {
    uint32_t c[8]; unsigned n, hits = 0;
    uint64_t ex = 0;
    for (unsigned sl = 0; sl <= 0x100; sl += 8) {
        uint64_t x;
        if (!scan_q(im, ft->vtable + sl, &x) || !in_text(im, x)) continue;
        const uint8_t *b = scan_ptr(im, x, 70);
        if (!b || !cmd_pmatch(b, 70,
            "55 48 89 e5 48 63 47 B 48 85 c0 74 17 48 8d 0d D 48 8b 09 48 85 c9 74 0a 48 8b 09 "
            "8b 04 81 eb 02 31 c0 48 8d 0d D 48 8b 09 48 8b 09 48 98 48 8b 04 c1 48 8b 77 B 48 89 c7 5d e9 D", c, 8)
            || c[0] != o->tag_off || c[3] != ft->spec->f[1].off ||
            rel_at(x, 20, c[1]) != o->country_index || rel_at(x, 45, c[2]) != o->countries) continue;
        ex = rel_at(x, 70, c[4]); o->exec_fn = x; hits++;
    }
    if (hits != 1 || !in_text(im, ex)) return 0;
    long k = pfind_at(im, ex, 0x200,
        "49 8b be D 48 83 7f B 00 74 ?? 48 83 7f B 00 74 ?? 4c 89 f7 31 f6 e8 D 49 8b be D", c, 8, &n);
    if (k < 0 || n != 1 || c[0] != o->progress_off || c[4] != o->progress_off || rel_at(ex+k, 31, c[3]) != ex) return 0;
    o->cf_off = c[1]; o->cur_off = c[2];
    k = pfind_at(im, ex, 0x200, "49 8b be D 48 89 de e8 D", c, 8, &n);
    if (k < 0 || n != 1 || c[0] != o->progress_off) return 0;
    o->setter_fn = rel_at(ex+k, 15, c[1]);
    return in_text(im, o->setter_fn) &&
        pfind_at(im, o->setter_fn, 0x30, "49 89 fd 48 89 77 B 48 c7 47 B 00 00 00 00", c, 8, &n) >= 0 &&
        n == 1 && c[0] == o->cur_off && c[1] == o->cf_off;
}

static int focus_inline(const scan_image *im, const cmd_type *ft, focus_facts *o) {
    uint32_t c[8]; unsigned n;
    uint64_t v = ft->valid_fn;
    const uint8_t *b = scan_ptr(im, v, 144);
    if (!b || !cmd_pmatch(b, 119,
        "55 48 89 e5 53 48 83 ec 18 48 89 f8 48 8b 7f B 31 db 48 85 ff 74 79 48 8b 0d D 48 89 4d e0 "
        "48 c7 45 e8 00 00 00 00 c6 45 f0 00 c7 45 f4 66 66 66 3f 48 63 40 B 48 85 c0 74 19 "
        "48 8d 0d D 48 8b 09 48 85 c9 74 08 48 8b 09 8b 1c 81 eb 02 89 c3 48 8d 05 D 48 8b 00 "
        "48 8b 00 48 63 cb 48 8b 34 c8 48 8b 07 48 8d 55 e0 31 c9 ff 50 B", c, 8) ||
        c[0] != ft->spec->f[1].off || c[2] != ft->spec->f[0].off || c[5] % 8) return 0;
    o->sentinel_got = rel_at(v, 30, c[1]); o->tag_off = c[2]; o->cache_lf = 0x3f666666;
    o->country_index = rel_at(v, 69, c[3]); o->countries = rel_at(v, 94, c[4]); o->start_slot = c[5];
    if (!cmd_pmatch(b+119, 25, "89 c3 48 8b 7d e0 48 3b 3d D 74 0a 48 85 ff 74 05 e8 D", c, 8) ||
        rel_at(v, 132, c[0]) != o->sentinel_got) return 0;
    o->del_arr = rel_at(v, 144, c[1]);
    if (!in_text_seg(im, o->del_arr) || !scan_q(im, ft->vt_obj + o->start_slot, &o->can_start) ||
        !in_text(im, o->can_start)) return 0;
    uint64_t f = o->can_start;
    if (pfind_at(im, f, 0x60,
        "48 8b 87 D 48 85 c0 74 0e 49 39 84 24 D 0f 85 D 4d 8b b4 24 D 4d 85 f6 0f 84", c, 8, &n) < 0 || n != 1) return 0;
    o->tree_off = c[0]; o->country_tree_off = c[1]; o->progress_off = c[3];
    /* The completed-focus reader still matches the eight-byte FNV-1a key,
     * 16-byte bucket, displacement byte, and terminal 0xff sentinel. */
    if (pfind_at(im, f, 0x140, "35 c5 9d 1c 81 69 c0 93 01 00 01", c, 8, &n) < 0 || n != 1 ||
        pfind_at(im, f, 0x140, "41 8b 4e B 21 ca 49 8b 46 B 48 63 d2 48 c1 e2 04 80 7c 10 04 00", c, 8, &n) < 0 || n != 1) return 0;
    o->done_mask_off = c[0]; o->done_data_off = c[1];
    if (pfind_at(im, f, 0x140, "48 39 7a 08 74 26 40 fe c6 48 8d 7a 10 40 3a 72 14 48 89 fa 76 e6 "
            "41 0f b6 56 B 01 d1 ff c1 48 63 c9 48 c1 e1 04 48 01 c8 48 89 c2 80 7a 04 ff 0f 85", c, 8, &n) < 0 || n != 1) return 0;
    o->done_probe_off = c[0];
    return focus_scope_inline(im, f, o) && focus_groups_inline(im, f, o) && focus_execution_inline(im, ft, o);
}
