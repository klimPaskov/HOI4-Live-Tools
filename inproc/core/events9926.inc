/* bb4c inlines the pending lookup, option guard and answer thunk. The old
 * standalone option test and the embedded trigger have different ABIs. */
static int event_inline_build(const scan_image *im) {
    return !strcmp(im->uuid, "159A46AC-9085-3693-BBFF-51198B03538C");
}

static int event_direct_ctor(const scan_image *im, uint64_t f, const uint8_t *pre, const uint8_t *body) {
    uint32_t c[8]; unsigned n;
    /* r9d -> r14d -> option; cmd -> r13, scope -> r12, country -> r15. */
    return cmd_pmatch(pre, 0x40, "55 48 89 e5 41 57 41 56 41 55 41 54 53 48 83 ec 18 45 89 ce 4d 89 c4 49 89 cf 89 f3 49 89 fd", c, 8)
        && cmd_pmatch(body, 0x60, "48 8d 05 D 48 89 07 89 77 24 48 8d 35 D 48 8b 06 48 89 47 28 48 89 55 ?? 48 8b 42 08 48 89 47 28", c, 8)
        && pfind_at(im, f, 0x300, "4c 89 e6 e8 D 45 89 b5 e8 00 00 00", c, 8, &n) >= 0 && n == 1;
}

static int event_pending_inline(const scan_image *im, uint64_t a, uint64_t gs, uint64_t lookup, events_facts *o) {
    uint32_t c[8]; unsigned n;
    /* r13 points 16 bytes into the pending record. Search id at -16 with a
     * 32-byte stride, then compare event at -8 and FROM at +8. */
    long k = pfind_at(im, a, 0x400,
        "48 8d 05 D 48 8b 10 48 63 82 D 48 85 c0 0f 84 D 41 8b 4f B 4c 8b aa D "
        "49 83 c5 10 48 c1 e0 05 41 39 4d f0 74 0f 49 83 c5 20 48 83 c0 e0 75 f0 e9 D "
        "48 8b 7d ?? 83 3f 00 75 07 41 83 7f 2c 00 74 ?? e8 D 49 3b 45 f8 74", c, 8, &n);
    if (k < 0 || n != 1 || a + k + 7 + (int32_t)c[0] != gs || a + k + 87 + (int32_t)c[6] != lookup ||
        c[1] > 0x4000 || c[4] + 12 != c[1]) return 0;
    o->pend_cnt_off = c[1]; o->cmd_id_off = c[3]; o->pend_arr_off = c[4];
    o->pend_size = 32; o->pend_event_off = 8;
    if (pfind_at(im, a, 0x400, "49 63 04 24 49 63 4d 08 39 c8 75 ?? 49 83 c7 38 4c 89 ef e8", c, 8, &n) < 0 || n != 1) return 0;
    o->pend_from_off = 24;
    return 1;
}

static int event_update_inline(const scan_image *im, uint64_t f, events_facts *o) {
    uint32_t c[8]; unsigned n;
    /* Count and list from CEvent, scope from CEventWindow. Branch to the
     * trigger only when !guard or the option flag equals the window flag. */
    long k = pfind_at(im, f, 0x800,
        "49 8b 44 24 B 4c 63 b0 D 4d 85 f6 74 61 4c 8b a8 D 49 83 c4 B 49 c1 e6 03 "
        "31 c0 48 89 45 d0 31 db eb 23 0f 1f 00 49 8d bf D 4c 89 e6 e8 D 84 c0 0f 85 ?? ?? ?? ?? "
        "48 83 c3 08 49 39 de 74 2b 4d 8b 7c 1d 00 41 80 bf D 00 74 d1 41 0f b6 87 D "
        "48 8b 4d c8 3a 81 ?? ?? ?? ?? 74 bd eb d2", c, 8, &n);
    if (k < 0 || n != 1 || fn_start(im, f + k) != f || c[0] != o->win_event_off ||
        c[1] != o->ev_nopts_off || c[2] + 12 != c[1] || c[3] != o->win_scope_off ||
        !c[4] || c[4] >= o->opt_index_off || c[6] != c[7] + 1 || c[7] != o->opt_index_off + 4) return 0;
    uint64_t test = f + k + 60 + (int32_t)c[5];
    const uint8_t *flag = scan_ptr(im, f + k + 106, 4);
    if (!flag || rd32(flag) > 0x4000 || !in_text(im, test) || fn_start(im, test) != test) return 0;
    o->ev_opts_off = c[2]; o->win_flag_off = rd32(flag);
    o->opt_trigger_off = c[4]; o->opt_guard_off = c[6]; o->opt_flag_off = c[7];
    o->avail_fn = test;
    return 1;
}
