/* capture_test: the pure image capture (core/capture.c) over a synthetic heap: layout, read, dirty marks, a failed
 * chunk, a changed list, a refused header, and the cost of a large capture (12 000 scattered chunks). */
#include "../core/capture.h"
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <mach/mach.h>

static uint8_t heap[16 << 20];
static int fails = 0;
#define CHECK(c, what) do { if (!(c)) { printf("FAIL %s\n", what); fails++; } else printf("ok   %s\n", what); } while (0)

static int rd(uint64_t a, void *buf, size_t n) {
    if (a < (uint64_t)(uintptr_t)heap || a + n > (uint64_t)(uintptr_t)heap + sizeof heap) return 0;
    memcpy(buf, (void *)(uintptr_t)a, n);
    return 1;
}

/* the module's own read (macos/module.c sread): one vm_read_overwrite on the own task per chunk */
static int rd_mach(uint64_t a, void *buf, size_t n) {
    vm_size_t got = 0;
    return vm_read_overwrite(mach_task_self(), (vm_address_t)a, (vm_size_t)n, (vm_address_t)buf, &got) == KERN_SUCCESS && got == n;
}

static long long now_us(void) {
    struct timespec t; clock_gettime(CLOCK_MONOTONIC, &t);
    return (long long)t.tv_sec * 1000000 + t.tv_nsec / 1000;
}

int main(void) {
    for (size_t i = 0; i < sizeof heap; i++) heap[i] = (uint8_t)(i * 7);
    uint32_t maxc = 16384; uint64_t cap = 8 << 20;
    size_t size = cap_segment_size(maxc, cap);
    uint8_t *seg = calloc(1, size), scratch[4096];
    cap_header *h = (cap_header *)seg;
    h->magic = CAP_MAGIC; h->version = CAP_VERSION; h->max_chunks = maxc; h->data_cap = cap;
    cap_chunk *c = (cap_chunk *)(seg + cap_chunks_off());
    uint64_t base = (uint64_t)(uintptr_t)heap;
    c[0] = (cap_chunk){base + 100, 64, 0};
    c[1] = (cap_chunk){base + 9000, 8, 0};
    c[2] = (cap_chunk){8, 8, 0}; /* unreadable */
    h->nchunks = 3; h->req_seq = 1;
    CHECK(cap_copy(seg, size, rd, scratch, sizeof scratch) == 0, "a capture runs");
    uint8_t *st = seg + cap_status_off(maxc), *data = seg + cap_data_off(maxc);
    CHECK(h->nread == 2 && h->nfailed == 1 && h->done_seq == 1 && (h->seq & 1) == 0, "two read, one failed, done, seq even");
    CHECK(!memcmp(data, heap + 100, 64) && !memcmp(data + 64, heap + 9000, 8), "the bytes in order, 8-aligned");
    CHECK(st[0] == (CAP_ST_READ | CAP_ST_DIRTY) && st[2] == 0, "first capture: every read chunk dirty, the failed one 0");
    heap[9001] ^= 0xff;
    CHECK(cap_copy(seg, size, rd, scratch, sizeof scratch) == 0 && h->ndirty == 1 && st[0] == CAP_ST_READ &&
          st[1] == (CAP_ST_READ | CAP_ST_DIRTY), "same list: only the changed chunk is dirty");
    c[1] = (cap_chunk){base + 20000, 8, 0}; h->req_seq = 2;
    CHECK(cap_copy(seg, size, rd, scratch, sizeof scratch) == 0 && h->ndirty == 2, "a new list: every chunk dirty");
    c[2] = (cap_chunk){base + 40000, 8192, 0}; h->req_seq = 5; /* larger than the scratch: read in place */
    CHECK(cap_copy(seg, size, rd, scratch, sizeof scratch) == 0 && h->nread == 3 && st[2] == (CAP_ST_READ | CAP_ST_DIRTY) &&
          !memcmp(data + 72, heap + 40000, 8192), "a chunk larger than the scratch is read in place, marked changed");
    h->nchunks = maxc + 1;
    CHECK(cap_copy(seg, size, rd, scratch, sizeof scratch) == -1, "a header beyond its table is refused");
    CHECK(cap_check(h, size) != NULL, "cap_check names it");
    /* a large state: 12 000 scattered 64-byte chunks */
    uint32_t n = 12000;
    for (uint32_t i = 0; i < n; i++) c[i] = (cap_chunk){base + 1024ull * i, 64, 0};
    h->nchunks = n; h->req_seq = 3;
    long long t = now_us();
    cap_copy(seg, size, rd, scratch, sizeof scratch);
    long long first = now_us() - t;
    t = now_us();
    cap_copy(seg, size, rd, scratch, sizeof scratch);
    long long again = now_us() - t;
    printf("[bench] capture of %u chunks (%llu bytes): first %lld us, unchanged %lld us, dirty %u\n", n,
           (unsigned long long)h->data_bytes, first, again, h->ndirty);
    CHECK(h->nread == n && h->ndirty == 0, "a large unchanged capture: all read, none dirty");
    t = now_us();
    cap_copy(seg, size, rd_mach, scratch, sizeof scratch);
    printf("[bench] the same capture through vm_read_overwrite per chunk (the module's sread): %lld us\n", now_us() - t);
    CHECK(h->nread == n, "the mach read path reads them all");
    free(seg);
    /* the event ring */
    size_t rsz = sizeof(ring_header) + 16 * sizeof(ring_event);
    uint8_t *ring = calloc(1, rsz);
    ring_header *rh = (ring_header *)ring;
    CHECK(ring_push(ring, rsz, EV_HOUR, 5, 4, 0) == 0, "an unset ring refuses an event");
    rh->magic = RING_MAGIC; rh->version = 1; rh->cap = 16;
    for (int k = 0; k < 20; k++) ring_push(ring, rsz, EV_HOUR, 100 + k, 99 + k, 0);
    ring_event *ev = (ring_event *)(ring + sizeof(ring_header));
    CHECK(rh->write_seq == 20 && ev[20 % 16].seq == 20 && ev[20 % 16].hour == 119 && ev[4 % 16].seq == 20 - 16 + 4 + 12,
          "the ring keeps the last 16 events at seq % cap");
    CHECK(ev[1].seq == 17 && ev[1].hour == 116 && ev[5].seq == 5, "an old slot was overwritten by its newer sequence, the others kept");
    free(ring);
    printf(fails ? "capture_test: %d FAILED\n" : "capture_test: ALL PASS\n", fails);
    return fails != 0;
}
