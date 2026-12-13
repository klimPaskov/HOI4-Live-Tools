/* HOI4 Live Tools in-process module: the coherent image capture (seat H, c10). See capture.h. */
#include "capture.h"
#include <string.h>

#define ALIGN8(x) (((x) + 7u) & ~(size_t)7u)

size_t cap_chunks_off(void) { return ALIGN8(sizeof(cap_header)); }
size_t cap_status_off(uint32_t max_chunks) { return cap_chunks_off() + (size_t)max_chunks * sizeof(cap_chunk); }
size_t cap_data_off(uint32_t max_chunks) { return ALIGN8(cap_status_off(max_chunks) + max_chunks); }
size_t cap_segment_size(uint32_t max_chunks, uint64_t data_cap) { return cap_data_off(max_chunks) + (size_t)data_cap; }

const char *cap_check(const cap_header *h, size_t mapped) {
    if (mapped < sizeof(cap_header)) return "segment smaller than its header";
    if (h->magic != CAP_MAGIC || h->version != CAP_VERSION) return "not a capture segment of this version";
    if (h->max_chunks == 0 || h->max_chunks > (1u << 22)) return "max_chunks out of bounds";
    if (h->nchunks > h->max_chunks) return "more chunks than the table holds";
    if (h->data_cap > ((uint64_t)1 << 32)) return "data area out of bounds";
    if (cap_segment_size(h->max_chunks, h->data_cap) > mapped) return "the segment is smaller than its declared areas";
    return NULL;
}

int cap_copy(uint8_t *seg, size_t mapped, cap_read_fn rd, uint8_t *scratch, size_t scratch_cap) {
    cap_header *h = (cap_header *)seg;
    if (cap_check(h, mapped)) return -1;
    const cap_chunk *c = (const cap_chunk *)(seg + cap_chunks_off());
    uint8_t *status = seg + cap_status_off(h->max_chunks);
    uint8_t *data = seg + cap_data_off(h->max_chunks);
    uint64_t req = __atomic_load_n(&h->req_seq, __ATOMIC_ACQUIRE);
    int same_list = h->generation > 0 && h->list_seq == req;
    __atomic_add_fetch(&h->seq, 1, __ATOMIC_ACQ_REL); /* odd: writing */
    uint64_t at = 0;
    uint32_t nread = 0, ndirty = 0, nfailed = 0, n = h->nchunks;
    for (uint32_t i = 0; i < n; i++) {
        uint32_t len = c[i].len;
        if (len == 0 || at + len > h->data_cap) { status[i] = 0; nfailed++; continue; }
        if (len > scratch_cap) { /* too large to compare: read in place, counted as changed */
            if (!rd(c[i].addr, data + at, len)) { status[i] = 0; nfailed++; at += ALIGN8(len); continue; }
            status[i] = CAP_ST_READ | CAP_ST_DIRTY; nread++; ndirty++; at += ALIGN8(len);
            continue;
        }
        if (!rd(c[i].addr, scratch, len)) { status[i] = 0; nfailed++; at += ALIGN8(len); continue; }
        int dirty = !same_list || memcmp(data + at, scratch, len) != 0;
        if (dirty) { memcpy(data + at, scratch, len); ndirty++; }
        status[i] = (uint8_t)(CAP_ST_READ | (dirty ? CAP_ST_DIRTY : 0));
        nread++;
        at += ALIGN8(len);
    }
    h->nread = nread; h->ndirty = ndirty; h->nfailed = nfailed; h->data_bytes = at;
    h->list_seq = req; h->generation++;
    __atomic_store_n(&h->done_seq, req, __ATOMIC_RELEASE);
    __atomic_add_fetch(&h->seq, 1, __ATOMIC_ACQ_REL); /* even: done */
    return 0;
}

const char *ring_check(const ring_header *h, size_t mapped) {
    if (mapped < sizeof(ring_header)) return "ring smaller than its header";
    if (h->magic != RING_MAGIC || h->version != 1) return "not an event ring of this version";
    if (h->cap < 16 || h->cap > (1u << 20)) return "ring capacity out of bounds";
    if (sizeof(ring_header) + (size_t)h->cap * sizeof(ring_event) > mapped) return "the ring is smaller than its capacity";
    return NULL;
}

uint64_t ring_push(uint8_t *seg, size_t mapped, uint32_t kind, int32_t hour, uint64_t a, uint64_t b) {
    ring_header *h = (ring_header *)seg;
    if (ring_check(h, mapped)) return 0;
    ring_event *e = (ring_event *)(seg + sizeof(ring_header));
    uint64_t seq = __atomic_load_n(&h->write_seq, __ATOMIC_RELAXED) + 1;
    ring_event *slot = &e[seq % h->cap];
    __atomic_store_n(&slot->seq, 0, __ATOMIC_RELAXED); /* invalid while written */
    __atomic_thread_fence(__ATOMIC_RELEASE);
    slot->kind = kind; slot->hour = hour; slot->a = a; slot->b = b;
    __atomic_store_n(&slot->seq, seq, __ATOMIC_RELEASE);
    __atomic_store_n(&h->write_seq, seq, __ATOMIC_RELEASE);
    return seq;
}
