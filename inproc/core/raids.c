/* HOI4 Live Tools in-process module: the player's own raid instances (see raids.h). Seat T, 10 Dec. */
#include "raids.h"
#include "cmd.h"
#include "mio.h"
#include <stdio.h>
#include <string.h>

static int in_text(const scan_image *im, uint64_t a) { return a >= im->text_addr && a < im->text_addr + im->text_size; }

/* the first match of pat in [a, a+len); 1 match exactly or -1 */
static long find_one(const scan_image *im, uint64_t a, size_t len, const char *pat, uint32_t *caps, int maxcaps) {
    const uint8_t *b = scan_ptr(im, a, len);
    long first = -1; unsigned c = 0; uint32_t tmp[8];
    if (!b) return -1;
    for (size_t i = 0; i < len; i++)
        if (cmd_pmatch(b + i, len - i, pat, first < 0 ? caps : tmp, maxcaps)) { if (first < 0) first = (long)i; c++; }
    return c == 1 ? first : -1;
}

/* the one match of a pattern in the whole __text (0 = none or more than one); first-byte prefilter */
static uint64_t text_one(const scan_image *im, const char *pat, uint32_t *caps, int maxcaps) {
    const uint8_t *tx = scan_ptr(im, im->text_addr, im->text_size);
    int h = 0;
    for (int k = 0; k < 2; k++) { char ch = pat[k]; h = h * 16 + (ch >= 'a' ? ch - 'a' + 10 : ch - '0'); }
    uint64_t at = 0; unsigned n = 0; uint32_t tmp[8];
    for (const uint8_t *p = tx; tx && p && (uint64_t)(p - tx) + 64 <= im->text_size;) {
        p = memchr(p, h, im->text_size - 64 - (uint64_t)(p - tx));
        if (!p) break;
        if (cmd_pmatch(p, 64, pat, n ? tmp : caps, maxcaps)) { if (!n) at = im->text_addr + (uint64_t)(p - tx); n++; }
        p++;
    }
    return n == 1 ? at : 0;
}

static uint64_t rel(uint64_t at_next, uint32_t d) { return at_next + (uint64_t)(int64_t)(int32_t)d; }

/* The create check and priority setter inline the manager lookup on 9926.
 * Confirm both use the same game state, tag map, records and stride as the
 * standalone (manager, &tag) accessor used by the reader. */
static int raid_9926(const scan_image *im, uint64_t risk, uint64_t launch, uint64_t complete,
                     uint64_t valid, raid_facts *o) {
    scan_cap vt;
    uint64_t create, priority;
    uint32_t c[8], p[8], h[4];
    if (!scan_class_vtable(im, "N6NRaids4NNet18CCreateRaidCommandE", &vt) ||
        !scan_q(im, vt.value + 0x50, &create) || !in_text(im, create) ||
        !scan_class_vtable(im, "31CSetCountryRaidsPriorityCommand", &vt) ||
        !scan_q(im, vt.value + 0x58, &priority) || !in_text(im, priority)) return 0;
    const uint8_t *a = scan_ptr(im, create + 0x6ad, 80), *b = scan_ptr(im, priority + 0x1af, 75);
    if (!a || !b || !cmd_pmatch(a, 80,
        "48 8d 05 D 48 8b 00 48 8b 80 D 48 63 0a 48 85 c9 74 17 48 8d 15 D "
        "48 8b 12 48 85 d2 74 0a 48 8b 12 8b 0c 8a eb 02 31 c9 48 63 c9 4c 69 e1 D "
        "4c 03 a0 D 4c 89 e7 4c 89 fe e8 D 84 c0", c, 6) ||
        !cmd_pmatch(b, 75,
        "48 8d 05 D 48 8b 00 48 8b 80 D 48 63 4b 24 48 85 c9 74 17 48 8d 15 D "
        "48 8b 12 48 85 d2 74 0a 48 8b 12 8b 0c 8a eb 02 31 c9 48 8b 80 D "
        "48 63 c9 8b 53 28 48 69 c9 D 89 54 08 B", p, 6)) return 0;
    uint64_t state = rel(create + 0x6b4, c[0]), map = rel(create + 0x6cd, c[2]);
    if (state != 0x10472abd0 || state != rel(priority + 0x1b6, p[0]) ||
        map != 0x10472bce8 || map != rel(priority + 0x1d0, p[2]) ||
        c[1] != p[1] || c[3] != p[4] || c[4] != p[3] || p[5] + 4 > c[3]) return 0;
    o->per_country = 0x102284a00;
    if (find_one(im, o->per_country, 55,
        "55 48 89 e5 48 63 06 48 85 c0 74 17 48 8d 0d D 48 8b 09 48 85 c9 74 0a "
        "48 8b 09 8b 04 81 eb 02 31 c0 48 98 48 69 c0 D 48 03 87 D 5d c3", h, 3) != 0 ||
        rel(o->per_country + 19, h[0]) != map || h[1] != c[3] || h[2] != c[4]) return 0;
    uint64_t against = rel(create + 0x6fb, c[5]);
    if (!in_text(im, against) || find_one(im, against, 23, "48 63 87 D 48 85 c0 74 6e 48 8b 8f D", h, 2) != 4 ||
        h[0] != h[1] + 12 || h[0] + 4 > c[3]) return 0;
    o->mgr_off = c[1]; o->prio_off = p[5]; o->cnt_off = h[0]; o->list_off = h[1];

    /* All three setters and the phase check resolve the same instance handle. */
    const char *store = "e8 D 48 85 c0 74 07 41 8b 4e 2c 89 48 B";
    if (!risk || !launch || !complete || !valid ||
        find_one(im, risk, 0x40, store, c, 2) != 0x21 ||
        find_one(im, launch, 0x40, store, c + 2, 2) != 0x21 ||
        find_one(im, complete, 0x40, "e8 D 48 85 c0 74 14 41 0f b6 4e 2c 88 48 B 84 c9", c + 4, 2) != 0x21 ||
        find_one(im, valid, 0x30, "e8 D 83 78 B 04 0f 92 c0", c + 6, 2) != 0x19) return 0;
    uint64_t lookup = rel(risk + 0x26, c[0]);
    if (!in_text(im, lookup) || lookup != rel(launch + 0x26, c[2]) ||
        lookup != rel(complete + 0x26, c[4]) || lookup != rel(valid + 0x1e, c[6])) return 0;
    o->risk_off = c[1]; o->al_off = c[3]; o->ac_off = c[5]; o->phase_off = c[7];
    if (!scan_class_vtable(im, "N6NRaids13CRaidInstanceE", &vt) ||
        !scan_q(im, vt.value + 0x18, &o->writer) || !in_text(im, o->writer)) return 0;
    o->vt_inst = vt.value;
    long k = find_one(im, o->writer, 0x400, "49 8b 86 D 48 85 c0 74 1a 8b 78 B e8 D 48 89 df be e1 00 00 00", c, 3);
    if (k < 0) return 0;
    o->type_off = c[0]; o->tok_off = c[1]; o->tok2str = rel(o->writer + (uint64_t)k + 20, c[2]);
    return o->tok2str == 0x103bcec30;
}

void scan_raid_facts(const scan_image *im, uint64_t risk_exec, uint64_t al_exec, uint64_t ac_exec, uint64_t risk_valid,
                     raid_facts *o) {
    memset(o, 0, sizeof *o);
    uint32_t c[8];
    long k;
    char miss[160] = "";
    int bad = 0;
#define RMISS(w) do { bad++; size_t l_ = strlen(miss); snprintf(miss + l_, sizeof miss - l_, "%s ", w); } while (0)
    if (!strcmp(im->uuid, "159A46AC-9085-3693-BBFF-51198B03538C")) {
        if (!raid_9926(im, risk_exec, al_exec, ac_exec, risk_valid, o)) RMISS("9926 raid code mismatch");
        goto checked;
    }
    /* (1) the raid-create "can do": mov rdi,[rax+MGR]; mov rsi,[rbp-X]; call PER_COUNTRY; mov r12,rax; mov rdi,rax;
     *     mov rsi,r15; call AGAINST; test al,al */
    uint64_t a = text_one(im, "48 8b b8 D 48 8b 75 ?? e8 D 49 89 c4 48 89 c7 4c 89 fe e8 D 84 c0", c, 8);
    uint64_t against = 0;
    if (a) { o->mgr_off = c[0]; o->per_country = rel(a + 16, c[1]); against = rel(a + 30, c[2]); } else RMISS("create-check");
    /* (2) AGAINST walks the record: movsxd rax,[rdi+CNT]; test rax,rax; je; mov rbx,rsi; mov r14,[rdi+LIST] */
    if (against && in_text(im, against) && (k = find_one(im, against, 0x40, "48 63 87 D 48 85 c0 74 ?? 48 89 f3 4c 8b b7 D", c, 8)) >= 0) {
        o->cnt_off = c[0]; o->list_off = c[1];
    } else RMISS("record");
    /* (3) the executions: mov ecx,[rbx+0x2c]; mov [rax+OFF],ecx (risk, auto-launch) */
    if (risk_exec && (k = find_one(im, risk_exec, 0x40, "8b 4b 2c 89 48 B", c, 8)) >= 0) o->risk_off = c[0]; else RMISS("risk");
    if (al_exec && (k = find_one(im, al_exec, 0x40, "8b 4b 2c 89 48 B", c, 8)) >= 0) o->al_off = c[0]; else RMISS("auto-launch");
    /* auto-complete: movzx esi,byte [rbx+0x2c]; mov rdi,rax; call SET; SET: push rbp; mov rbp,rsp; mov [rdi+OFF],sil */
    if (ac_exec && (k = find_one(im, ac_exec, 0x40, "0f b6 73 2c 48 89 c7 e8 D", c, 8)) >= 0) {
        uint64_t set = rel(ac_exec + (uint64_t)k + 12, c[0]);
        if (in_text(im, set) && find_one(im, set, 8, "55 48 89 e5 40 88 77 B", c, 8) == 0) o->ac_off = c[0]; else RMISS("auto-complete-set");
    } else RMISS("auto-complete");
    /* (4) the risk "can do" ends in a tail call to "may change": cmp dword [rdi+PHASE],4; setb al */
    if (risk_valid && (k = find_one(im, risk_valid, 0x50, "48 89 c7 48 83 c4 08 5b 5d e9 D", c, 8)) >= 0) {
        uint64_t may = rel(risk_valid + (uint64_t)k + 14, c[0]);
        if (in_text(im, may) && find_one(im, may, 12, "55 48 89 e5 83 7f B 04 0f 92 c0", c, 8) == 0) o->phase_off = c[0]; else RMISS("phase-check");
    } else RMISS("phase");
    /* (5) the instance class and its save writer (vtable slot 3): mov rdi,[rbx+TYPE]; test rdi,rdi; je; call GETTER;
     *     GETTER: push rbp; mov rbp,rsp; mov edi,[rdi+TOK]; pop rbp; jmp TOK2STR */
    scan_cap vc;
    memset(&vc, 0, sizeof vc);
    if (scan_class_vtable(im, "N6NRaids13CRaidInstanceE", &vc) && vc.value) o->vt_inst = vc.value; else RMISS("vtable");
    if (o->vt_inst && scan_q(im, o->vt_inst + 0x18, &o->writer) && in_text(im, o->writer) &&
        (k = find_one(im, o->writer, 0x400, "48 8b bb D 48 85 ff 74 ?? e8 D", c, 8)) >= 0) {
        uint64_t get = rel(o->writer + (uint64_t)k + 17, c[1]);
        o->type_off = c[0];
        uint32_t g[2];
        if (in_text(im, get) && find_one(im, get, 16, "55 48 89 e5 8b 7f B 5d e9 D", g, 2) == 0) {
            o->tok_off = g[0]; o->tok2str = rel(get + 13, g[1]);
        } else RMISS("type-getter");
    } else RMISS("writer");
#undef RMISS
checked:
    o->ok = !bad && o->mgr_off && o->list_off && o->cnt_off && o->phase_off && o->risk_off && o->al_off && o->ac_off &&
            o->type_off && in_text(im, o->per_country) && in_text(im, o->tok2str);
    snprintf(o->evidence, sizeof o->evidence,
             "gs +0x%x per_country 0x%llx list +0x%x cnt +0x%x; inst vt 0x%llx phase +0x%x risk +0x%x auto_launch +0x%x "
             "auto_complete +0x%x type +0x%x tok +0x%x tok2str 0x%llx%s%s",
             o->mgr_off, (unsigned long long)o->per_country, o->list_off, o->cnt_off, (unsigned long long)o->vt_inst,
             o->phase_off, o->risk_off, o->al_off, o->ac_off, o->type_off, o->tok_off, (unsigned long long)o->tok2str,
             bad ? "; missing: " : "", bad ? miss : "");
}

static const char *const PHASES[] = {"NONE", "ASSEMBLING", "PREPARING", "PREPARED", "IN_PROGRESS", "ENDED"};
static const char *const RISKS[] = {"LOW", "MEDIUM", "HIGH"};
static const char *const AUTO[] = {"VERY_LOW", "LOW", "MEDIUM", "HIGH", "VERY_HIGH"};
const char *raid_phase_name(int32_t v) { return v >= 0 && v < 6 ? PHASES[v] : NULL; }
const char *raid_risk_name(int32_t v) { return v >= 0 && v < 3 ? RISKS[v] : NULL; }
const char *raid_auto_launch_name(int32_t v) { return v >= 0 && v < 5 ? AUTO[v] : NULL; }

#define RAIDS_MAX 256
int raids_json(const raid_facts *f, raid_rd rd, raid_name nm, uint64_t vt, uint64_t record, char *out, size_t cap) {
    uint64_t list = 0; int32_t cnt = 0;
    if (!f->ok || !rd(record + f->cnt_off, &cnt, 4) || cnt < 0 || cnt > RAIDS_MAX) return -1;
    if (cnt && (!rd(record + f->list_off, &list, 8) || !list)) return -1;
    size_t at = (size_t)snprintf(out, cap, "\"raids\":[");
    for (int32_t i = 0; i < cnt; i++) {
        uint64_t inst = 0, ivt = 0, type = 0; int32_t ph = -1, risk = -1, al = -1, tok = 0; uint8_t ac = 0;
        if (!rd(list + 8 * (uint64_t)i, &inst, 8) || !inst || !rd(inst, &ivt, 8) || ivt != vt) return -1;
        if (!rd(inst + f->phase_off, &ph, 4) || !rd(inst + f->risk_off, &risk, 4) || !rd(inst + f->al_off, &al, 4) ||
            !rd(inst + f->ac_off, &ac, 1) || !rd(inst + f->type_off, &type, 8))
            return -1;
        const char *pn = raid_phase_name(ph), *rn = raid_risk_name(risk), *an = raid_auto_launch_name(al);
        if (!pn || !rn || !an || ac > 1) return -1;
        char tn[96] = "";
        if (type && rd(type + f->tok_off, &tok, 4)) {
            uint64_t s = nm ? nm(tok) : 0;
            if (!s || !mio_str((mio_rd)rd, s, tn, sizeof tn)) tn[0] = 0;
        }
        if (at >= cap) return -1;
        at += (size_t)snprintf(out + at, cap - at,
                               "%s{\"id\":\"0x%llx\",\"type\":\"%s\",\"phase\":\"%s\",\"risk\":\"%s\",\"auto_launch\":\"%s\",\"auto_complete\":%s}",
                               i ? "," : "", (unsigned long long)inst, tn, pn, rn, an, ac ? "true" : "false");
    }
    if (at >= cap) return -1;
    at += (size_t)snprintf(out + at, cap - at, "],\"n\":%d", cnt);
    int32_t prio = -1; /* the country's raid priority (0..2), when its field is proven on this build */
    if (f->prio_off && at < cap && rd(record + f->prio_off, &prio, 4) && prio >= 0 && prio < 3)
        at += (size_t)snprintf(out + at, cap - at, ",\"priority\":%d", prio);
    return at < cap ? cnt : -1;
}
