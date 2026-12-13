/* HOI4 Live Tools in-process module: the coherent image capture (seat H, c10 fast reads).
 *
 * The runtime records which byte ranges of the game its readers touch (native/src/image.rs) and asks the module to
 * copy exactly those ranges inside ONE main-thread job, while the game's thread rule allows game-state access (the
 * simulation does not move during the job), into a shared-memory image the runtime reads without a system call per
 * hop. Each chunk is compared with its bytes of the last capture: a changed chunk is marked dirty, so the runtime
 * knows which sections changed without reading them again. Read-only towards the game: the only writes are into the
 * shared segment the runtime created.
 *
 * Shared segment layout (little-endian, all offsets 8-aligned), created and sized by the runtime:
 *   cap_header
 *   cap_chunk  chunks[max_chunks]          (written by the runtime: the request)
 *   uint8_t    status[max_chunks]          (written by the module: bit 0 read, bit 1 dirty)
 *   uint8_t    data[data_cap]              (written by the module: the chunks back to back, 8-aligned)
 * A capture: the runtime fills chunks + nchunks and bumps req_seq; the module (on request) copies, then sets
 * done_seq = req_seq. `seq` is odd while the module writes: a reader that sees it odd, or changed across its read,
 * discards what it read (torn). Pure C over a read callback; the macOS module supplies the read and the job. */
#ifndef HOI4_INPROC_CAPTURE_H
#define HOI4_INPROC_CAPTURE_H
#include <stddef.h>
#include <stdint.h>

#define CAP_MAGIC 0x31504348u /* "HCP1" */
#define CAP_VERSION 1u
#define CAP_ST_READ 1u
#define CAP_ST_DIRTY 2u

typedef struct {
    uint32_t magic, version;
    uint64_t seq;          /* odd while the module writes the image */
    uint64_t req_seq;      /* bumped by the runtime with a new chunk list */
    uint64_t done_seq;     /* the req_seq of the image now held */
    uint32_t max_chunks;   /* table size (runtime) */
    uint32_t nchunks;      /* chunks requested (runtime) */
    uint64_t data_cap;     /* bytes of the data area (runtime) */
    int32_t hour_before, hour_after; /* the game date (raw, one unit an hour) read before and after the copy */
    uint32_t nread, ndirty, nfailed, capture_us;
    uint64_t data_bytes;   /* bytes written to data */
    uint64_t generation;   /* captures made into this segment */
    uint64_t list_seq;     /* the req_seq whose list the data area's layout follows (dirty is only meaningful then) */
} cap_header;

typedef struct {
    uint64_t addr;
    uint32_t len;
    uint32_t pad;
} cap_chunk;

typedef int (*cap_read_fn)(uint64_t addr, void *buf, size_t n);

/* Offsets of the three areas for a segment of `max_chunks` chunks. */
size_t cap_chunks_off(void);
size_t cap_status_off(uint32_t max_chunks);
size_t cap_data_off(uint32_t max_chunks);
/* The segment's total size for these limits. */
size_t cap_segment_size(uint32_t max_chunks, uint64_t data_cap);

/* Validate a header the runtime wrote against the segment's mapped size; NULL when fine, else why. */
const char *cap_check(const cap_header *h, size_t mapped);

/* Copy every requested chunk with `rd` into the segment (`seg` = the mapped base). `scratch` holds at least the
 * chunks it compares (a larger chunk is read in place and counted changed). Sets status, counts and data_bytes; compares with the previous bytes when the list is unchanged
 * (list_seq == req_seq of the last capture). Returns 0 or -1 (header invalid: nothing written). Does not read the
 * hour stamps (the caller does, around this call). */
int cap_copy(uint8_t *seg, size_t mapped, cap_read_fn rd, uint8_t *scratch, size_t scratch_cap);

/* The event ring (c10, CONTRACT v2 item 3): a second owner-only segment the runtime creates (/hoi4e-...). The module
 * appends one 32-byte event per fact at its safe point (the main thread, between frames) and posts the runtime's named
 * semaphore, so the runtime sleeps until something happened (nothing polls). Entry k holds sequence k (1-based) at
 * index k % cap; an entry whose seq is not the one expected was overwritten (the reader counts it lost). */
#define RING_MAGIC 0x31524548u /* "HER1" */
typedef struct {
    uint32_t magic, version, cap, pad;
    uint64_t write_seq;     /* the last sequence written */
    uint64_t lost_writes;   /* events the module could not append (never: kept for the layout) */
} ring_header;
typedef struct {
    uint64_t seq;
    uint32_t kind;
    int32_t hour;           /* the game date (raw hours) when it happened */
    uint64_t a, b;          /* by kind */
} ring_event;
enum {
    EV_HOUR = 1,            /* a: the previous hour */
    EV_DAY = 2,             /* a: the day number (hour / 24) */
    EV_CAPTURE = 3,         /* a: the capture generation, b: changed chunks (the image is ready for this hour) */
    EV_PAUSED = 4,
    EV_RESUMED = 5,
    EV_SPEED = 6            /* a: the new speed */
};
const char *ring_check(const ring_header *h, size_t mapped);
/* Append one event; returns its sequence, 0 when the ring is invalid. */
uint64_t ring_push(uint8_t *seg, size_t mapped, uint32_t kind, int32_t hour, uint64_t a, uint64_t b);

#endif
