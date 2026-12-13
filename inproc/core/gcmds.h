/* HOI4 Live Tools in-process module: seat G (c10, 13 Dec 2026) command families.
 *
 * Each family is ONE row file core/g_<family>.inc listed in core/gcmd_all.inc. A row file holds three kinds of lines,
 * expanded by the file that includes it:
 *   G_FAMILY("name")                 the allow-list unit (core/ipc.c IPC_ALLOWED, starts OFF in IPC_LIVE_PASSED) and a
 *                                    field-built family (core/cmd2.c FIELD_FAMILIES: the generic BUILD_FIELDS route)
 *   G_SPEC({...cmd_spec row...})     one row of CMD2_SPECS (each check of the row's spec is the stage-2 scan's own)
 *   G_RANGE("op", vi, lo, hi)        the value the request's vals[vi-1] may take: the range the game's own UI gives
 *                                    (the command's "can do" does not check it), checked before anything is posted
 *   G_STR("op")                      the op's FK_STR field takes the request's vals after its numeric values: the
 *                                    string's bytes (1..63, each 32..255: printable ASCII or UTF-8), as units.rename
 *   G_READ("op", payload_off)        a read-back: the field the op's own execution (vtable +0x58) stores the payload
 *                                    field at payload_off into, found per build (core/typed.c typed_store_after_load) and
 *                                    read with the `typed_read` IPC op on the player's own objects
 * A family whose row file is absent adds nothing anywhere (__has_include), so each family lands without touching any
 * shared line. Only ordinary player actions (the UI's own post of the same command) are rows. */
#ifndef HOI4LIVE_GCMDS_H
#define HOI4LIVE_GCMDS_H
#include <stdint.h>
#include <stddef.h>
#include "scan.h"
#include "cmd2.h"
#include "typed.h"

/* 1 when op has a stated range for vals[vi-1] (a byte that is not on/off) */
int gcmd_has_range(const char *op, int vi);
/* NULL when every stated range of the row holds for the request's vals (and a G_STR row's bytes are a valid name);
 * else the refusal reason */
const char *gcmd_range_check(const cmd_spec *s, int nv, const int64_t *val);
/* 1 when the op's FK_STR field takes its bytes from vals (G_STR) */
int gcmd_is_str(const char *op);
/* a G_STR row: the bytes after the row's numeric values into dst (NUL-terminated); 0 when not a G_STR row */
int gcmd_str_copy(const cmd_spec *s, int nv, const int64_t *val, char *dst, size_t n);
/* the read-backs of every G_READ row, from the scanned table (called once at the end of the stage-2 scan) */
void gcmd_scan(const scan_image *im, const stage2_table *t);
/* the proven read-back of op, or NULL */
const typed_rb *gcmd_find(const char *op);
#endif
