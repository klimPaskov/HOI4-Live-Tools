/* bb4c action ABI. Dates are scalar. act_base names the shared SetType,
 * since the base constructor is usually inlined. A default constructor
 * takes only this. The caller must fill the duplicate tags and dates.
 * act_tag_vector distinguishes a range of tags from one tag pointer. */
static int action9926_date(const scan_image *im, uint64_t f) {
    unsigned n;
    uint32_t v[4];
    long p = pfind_at(im, f, 64, "c7 04 24 01 00 00 00 45 31 c0 41 b9 ff ff ff ff e8 D", v, 4, &n);
    if (p >= 0 && n == 1) {
        f += p + 21 + (int64_t)(int32_t)v[0];
        if (!in_text(im, f) || fn_start(im, f) != f) return 0;
    }
    p = pfind_at(im, f, 96, "8b 06 89 47 10 8b 06 89 47 14 8b 02 89 47 18 8b 02 89 47 1c", v, 4, &n);
    if (p >= 0 && n == 1) {
        const uint8_t *d = scan_ptr(im, f + p + 20, 8);
        if (!d) return 0;
        if (cmd_pmatch(d, 8, "89 4f 20 89 4f 24", v, 4)) return 4;
        if (cmd_pmatch(d, 8, "44 89 47 20 44 89 47 24", v, 4)) return 5;
        if (cmd_pmatch(d, 8, "44 89 4f 20 44 89 4f 24", v, 4)) return 6;
    }
    if (pfind_at(im, f, 64, "31 f6 e8 D", v, 4, &n) >= 0 && n == 2 &&
        pfind_at(im, f, 112, "89 43 10 89 43 14 8b 45 ?? 89 43 18 89 43 1c 48 b8 ?? ?? ?? ?? ?? ?? ?? ?? 48 89 43 20", v, 4, &n) >= 0 && n == 1)
        return 1;
    return 0;
}

static int action9926_pool(const scan_image *im, uint64_t f, cmd_type *o) {
    uint32_t v[8]; unsigned n;
    long p = pfind_at(im, f, 110, "4c 8d 73 B 0f 57 c0 0f 11 43 ?? 4c 89 f7 e8 D 4c 8d a3 D 4c 89 e7 e8 D 48 8d bb D e8 D", v, 8, &n);
    if (p < 0 || n != 1 || v[0] >= v[2] || v[2] >= v[4] ||
        v[1] != v[3] + 15 || v[1] != v[5] + 27) return 0;
    /* The dialog independently selects those pools for monthly, percentage, once. */
    uint32_t a[8], b[8];
    long q = pfind_at(im, im->text_addr, im->text_size,
        "83 ff 02 74 0f 83 ff 01 74 10 85 ff 75 ?? 48 8b 7d B eb 0a 48 8b 7d B eb 04 48 8b 7d B 48 89 ca e8 D", a, 8, &n);
    if (q < 0 || n != 1) return 0;
    uint64_t site = im->text_addr + q, start = fn_start(im, site);
    if (!start || pfind_at(im, start, site - start,
        "48 8d 88 D 48 89 4d B 48 8d 88 D 48 89 4d B 48 83 c0 B 48 89 45 B", b, 8, &n) < 0 || n != 1 ||
        b[0] != v[4] || b[2] != v[2] || b[4] != v[0] || b[1] != a[1] || b[3] != a[2] || b[5] != a[0]) return 0;
    uint64_t add = site + 38 + (int64_t)(int32_t)a[3];
    scan_cap vc;
    if (fn_start(im, add) != add || !scan_class_vtable(im, "17CEquipmentVariant", &vc) ||
        !vc.value || !scan_q(im, vc.value - 8, &o->ti_dst)) return 0;
    o->act_units_off = v[0]; o->act_units_inline = v[2]; o->act_units_cap = v[4]; o->act_fill_fn = add;
    return CTOR_DIPLO_LENDLEASE;
}

/* site is the RIP-relative LEA of the derived action's address point. */
static int action9926_variant(const scan_image *im, uint64_t site, cmd_type *o) {
    uint64_t f = fn_start(im, site), at = site + 7;
    if (!f || at - f > 512) return 0;
    const uint8_t *z = scan_ptr(im, at, 320);
    uint32_t v[8]; unsigned n;
    if (!z || !(cmd_pmatch(z, 3, "48 89 03", v, 8) || cmd_pmatch(z, 3, "49 89 0e", v, 8))) return 0;
    int date = action9926_date(im, f);
    if (!date) return 0;
    o->act_default = date == 1;
    o->act_tag_vector = 0;
    o->act_ctor = f;
    for (unsigned i = 3; i < 300 && fn_start(im, at + i) == f; ++i) {
        if (!cmd_pmatch(z+i, 8, "48 89 df be D", v, 8) && !cmd_pmatch(z+i, 8, "4c 89 f7 be D", v, 8)) continue;
        unsigned j = i + 8;
        if (cmd_pmatch(z+j, 7, "48 83 c4 08 5b 5d e9", v, 8)) j += 6;
        if (z[j] != 0xe8 && z[j] != 0xe9) continue;
        uint64_t set = at + j + 5 + (int64_t)rds32(z+j+1);
        const uint8_t *sb = scan_ptr(im, set, 24);
        if (!sb || fn_start(im, set) != set || !cmd_pmatch(sb, 24,
            "55 48 89 e5 41 57 41 56 41 54 53 48 83 ec 10 41 89 f6 48 89 fb 89 77 08", v, 8)) continue;
        o->act_base = set; o->act_type = rd32(z+i+4);
        if (!o->act_type || o->act_type > 65535) return 0;
        if (date == 6 && cmd_pmatch(z, 3, "49 89 0e", v, 8) && i >= 4 &&
            cmd_pmatch(z+i-4, 4, "41 88 5e B", v, 8)) {
            o->act_flag_off = v[0];
            if (pfind_at(im, at, i, "49 8b 4f 08 49 89 4e B", v, 8, &n) < 0 || n != 1) return 0;
            o->act_goal_off = v[0]; return CTOR_DIPLO_WAR;
        }
        if (date == 4 && cmd_pmatch(z+j+5, 4, "c6 43 0c 01", v, 8))
            return action9926_pool(im, f, o);
        if ((date == 4 || date == 1) && (i == 3 || (i == 7 && cmd_pmatch(z+3, 4, "c6 43 0c 01", v, 8))))
            return CTOR_DIPLO_SIMPLE;
        if ((date == 4 || date == 1) && cmd_pmatch(z+3, 20, "4c 8d 7b B 48 8d 43 ?? 0f 57 c0 0f 11 43 B", v, 8) && v[0] == v[1]) {
            o->act_units_off = v[0];
            if (pfind_at(im, at, i, "48 8d 43 B 48 89 43 B c7 43 B D", v, 8, &n) < 0 || n != 1 ||
                v[1] != o->act_units_off || v[2] != v[1]+8 || !v[3] || v[3]>8) return 0;
            o->act_units_inline = v[0]; o->act_units_cap = v[3];
            return CTOR_VOLUNTEER;
        }
        if (!cmd_pmatch(z+3, 24, "4c 8d ?? B 0f 57 c0 0f 11 43 B 48 8b 05 D 48 89 43 B", v, 8) ||
            v[0] != v[1] || v[3] != v[0]+16) return 0;
        o->act_units_off = v[0];
        if (date == 4 && i == 25) return CTOR_DIPLO_DIVLIST;
        if (date == 5 && cmd_pmatch(z+25, 16, "49 8b 16 41 8b 4e 0c 4c 89 ff 31 f6 e8", v, 8)) {
            o->act_tag_vector = 1; return CTOR_DIPLO_TAGLIST;
        }
        if (date == 5 && pfind_at(im, at+j, 60, "48 8b 43 B 41 8b 0e", v, 8, &n) >= 0 && n == 1 &&
            v[0] == o->act_units_off) return CTOR_DIPLO_TAGLIST;
        if (date == 6 && cmd_pmatch(z+25, 21, "49 8b 17 41 8b 4f 0c 4c 89 e7 31 f6 e8 D 4c 89 73 B", v, 8) &&
            cmd_pmatch(z+j+5, 4, "c6 43 0e 01", v+2, 6)) {
            o->act_goal_off = v[1]; return CTOR_DIPLO_JUSTIFY;
        }
        if (date == 4 && cmd_pmatch(z+25, 16, "4c 8d 63 B 0f 11 43 B 48 89 43 B c6 43 B 00", v, 8) &&
            v[0] == v[1] && v[2] == v[0]+16 && v[3] == v[0]+24) {
            o->act_goal_off = v[0]; o->act_flag_off = v[3];
            uint64_t fn;
            if (!scan_q(im, o->vt_obj + 0x1e8, &fn) || !in_text(im, fn)) return 0;
            long p = pfind_at(im, fn, 0x300, "48 8b 5b B 49 c1 e5 03 4c 8d 3d D 4c 8d 25 D", v, 8, &n);
            if (p < 0 || n != 1 || v[0] != o->act_goal_off) return 0;
            o->ti_dst = fn + p + 22 + (int64_t)(int32_t)v[2];
            char name[64];
            if (ti_name(im, o->ti_dst, name, sizeof name) && !strcmp(name, "17CEquipmentVariant")) return CTOR_DIPLO_LICENCE;
        }
        return 0;
    }
    return 0;
}

static int diplo_shape_9926(const scan_image *im, uint64_t f, uint64_t vt) {
    const uint8_t *b = scan_ptr(im, f, 512);
    if (!b) return 0;
    for (unsigned i = 0; i + 7 <= 512 && fn_start(im, f+i) == f; ++i) {
        if (b[i] != 0x48 || b[i+1] != 0x8d || (b[i+2] & 0xc7) != 0x05 ||
            f+i+7+(int64_t)rds32(b+i+3) != vt) continue;
        cmd_type row = {0}; row.vt_obj = vt;
        int shape = action9926_variant(im, f+i, &row);
        if (!row.act_default) return shape;
    }
    return 0;
}

static void diplo_action_facts_9926(const scan_image *im, const cmd_spec *s, cmd_type *o) {
    uint64_t sites[32], clone;
    unsigned count = lea_sites(im, o->vt_obj, sites, 32);
    if (count > 32 || !scan_q(im, o->vt_obj + 0xd0, &clone) || !in_text(im, clone)) return;
    cmd_type best = {0};
    for (unsigned i = 0; i < count; ++i) {
        cmd_type row = *o;
        int kind = action9926_variant(im, sites[i], &row);
        if (!kind || kind != s->ctor) continue;
        if (best.act_ctor && !best.act_default && row.act_default) continue;
        if (best.act_ctor && row.act_default == best.act_default) return;
        best = row;
    }
    if (!best.act_ctor) return;
    unsigned n; uint32_t v[4];
    if (pfind_at(im, clone, 32, "bf D e8 D", v, 4, &n) < 0 || n != 1 || v[0] < 0x48 || v[0] >= 0x400) return;
    best.act_size = v[0];
    if (s->ctor == CTOR_VOLUNTEER) {
        if (best.act_units_inline + best.act_units_cap * 8 > best.act_size) return;
        uint64_t ser;
        if (scan_q(im, o->vt_obj + 0x18, &ser) && in_text(im, ser) &&
            pfind_at(im, ser, 0x200, "41 0f b6 96 D 48 89 df be 66 38 00 00", v, 4, &n) >= 0 &&
            n == 1 && v[0] >= best.act_units_inline + best.act_units_cap * 8 && v[0] < best.act_size)
            best.act_air_off = v[0];
    }
    best.conf |= C_RESOLVER | C_CTOR;
    best.ctor = best.act_ctor;
    *o = best;
}
