/* HOI4 Live Tools in-process module: the national focus's readers (bridge c9 slice 2). See focus.h. */
#include "focus.h"
#include <stdio.h>
#include <string.h>

static int plausible(uint64_t p) { return p >= 0x10000 && p <= 0x7fffffff0000ULL; }

/* "can start" (1.20.1 0x1013f8530, discoveries/slice2-focus-reason.md) probes a robin-hood table inline: hash = FNV-1a over
 * the pointer's 8 bytes, slot = hash & mask, entries of 16 bytes {hash, distance byte +4 (0 = empty), key +8}; it walks
 * while the next entry's distance is at least the probe count; a miss lands on the end slot whose byte +4 is 0xff */
int focus_done_probe(const focus_facts *ff, focus_reader rd, uint64_t progress, uint64_t focus) {
    uint64_t data = 0; uint32_t mask = 0;
    if (!rd(progress + ff->done_data_off, &data, 8) || !rd(progress + ff->done_mask_off, &mask, 4) || !plausible(data) ||
        mask > (1u << 24)) return -1;
    uint32_t h = 0x811c9dc5u;
    for (int k = 0; k < 8; k++) h = (h ^ (uint8_t)(focus >> (8 * k))) * 0x1000193u;
    uint64_t e = data + 16 * (uint64_t)(int32_t)(h & mask);
    uint8_t dist = 0;
    if (!rd(e + 4, &dist, 1)) return -1;
    if (!dist) return 0;
    for (unsigned b = 1; b < 300; b++) {
        uint64_t key = 0; uint8_t nd = 0;
        if (!rd(e + 8, &key, 8)) return -1;
        if (key == focus) return 1;
        if (!rd(e + 0x14, &nd, 1)) return -1;
        if (b + 1 > nd) return 0;
        e += 16;
    }
    return -1;
}

int focus_key_read(const focus_facts *ff, focus_reader rd, uint64_t focus, char *out, size_t n) {
    uint8_t b[24]; uint64_t len = 0, data = 0;
    if (!n) return 0;
    out[0] = 0;
    if (!rd(focus + ff->name_off, b, sizeof b)) return 0;
    if (b[0] & 1) { memcpy(&len, b + 8, 8); memcpy(&data, b + 16, 8); } else { len = b[0] >> 1; data = focus + ff->name_off + 1; }
    if (!len || len >= n || len > 127 || !rd(data, out, (size_t)len)) { out[0] = 0; return 0; }
    out[len] = 0;
    for (uint64_t i = 0; i < len; i++) {
        char ch = out[i];
        if (!((ch >= 'a' && ch <= 'z') || (ch >= 'A' && ch <= 'Z') || (ch >= '0' && ch <= '9') || ch == '_' || ch == '-' || ch == '.')) {
            out[0] = 0; return 0;
        }
    }
    return 1;
}

void focus_reason_text(const char *why, char *out, size_t n) {
    const char *k = why ? strstr(why, "\"key\":\"") : NULL, *p = why ? strstr(why, "\"part\":\"") : NULL;
    char key[48] = "", part[48] = "";
    if (!n) return;
    if (k) sscanf(k + 7, "%47[A-Z_]", key);
    if (p) sscanf(p + 8, "%47[a-z_]", part);
    snprintf(out, n, "%s%s%s", key, *key && *part ? ": " : "", *key ? part : "");
}
