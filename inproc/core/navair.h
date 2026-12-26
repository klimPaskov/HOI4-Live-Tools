/* HOI4 Live Tools in-process module: read-backs of the `typed_navair` family (seat T2, 10 Dec).
 *
 * Each op's read-back is the field its own command's execution stores the payload into, found in that execution (never a
 * literal). The execution (the command's vtable +0x58) loads the payload (mov / movzx from [cmd + payload_off]) once, or twice on branches
 * proven to converge on the same store offset, and
 * then, within a few instructions, either
 *   a. stores that register into the resolved object (mov [obj + D], reg),
 *   b. clamps it first (cmovg / cmovl other, reg) and stores the result (mov [obj + D], other), or
 *   c. passes it to the object's own setter (call S with the value in esi), whose first instruction is the store
 *      (mov [rdi + D], sil / esi).
 * The object register is either the game's reference base (what the generic lookup returns) or the class start (the
 * execution subtracts the reference base's offset, the command's typed-resolver hint): the read-back's offset from the
 * class start is D, or hint + D when no such subtraction is in the execution. */
#ifndef HOI4LIVE_NAVAIR_H
#define HOI4LIVE_NAVAIR_H
#include <stddef.h>
#include <stdint.h>
#include "scan.h"
#include "typed.h"

#define NAVAIR_RB_MAX 16
typedef struct {
    int n;
    typed_rb rb[NAVAIR_RB_MAX]; /* disp: the field from the class start (the object the post names) */
    char shape[NAVAIR_RB_MAX];  /* 'a' direct, 'b' clamped, 'c' setter, 0 not proven */
} navair_facts;

/* the payload's store in the execution code[0..len) at unslid `fn`; hint = the reference base's offset in the class.
 * Returns the shape ('a', 'b', 'c') or 0; *disp is from the class start. */
int navair_store(const scan_image *im, uint64_t fn, uint32_t payload_off, uint32_t hint, uint32_t *disp, int *width);
/* the same over any byte source (the synthetic test): get(ctx, address, n) gives n bytes or NULL */
typedef const uint8_t *(*navair_get)(const void *ctx, uint64_t a, size_t n);
int navair_store_with(navair_get get, const void *ctx, uint64_t fn, uint32_t payload_off, uint32_t hint, uint32_t *disp,
                      int *width);
/* one entry per op: execs[i] (unslid, 0 = not resolved), payloads[i], hints[i] */
void scan_navair_facts(const scan_image *im, const char *const *ops, const uint64_t *execs, const uint32_t *payloads,
                       const uint32_t *hints, int n, navair_facts *out);
const typed_rb *navair_find(const navair_facts *f, const char *op);
#endif
