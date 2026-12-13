/* HOI4 Live Tools in-process module: seat G (c10, 13 Dec 2026) command families.
 *
 * Each family is ONE row file core/g_<family>.inc listed in core/gcmd_all.inc. A row file holds three kinds of lines,
 * expanded by the file that includes it:
 *   G_FAMILY("name")                 the allow-list unit (core/ipc.c IPC_ALLOWED, starts OFF in IPC_LIVE_PASSED) and a
 *                                    field-built family (core/cmd2.c FIELD_FAMILIES: the generic BUILD_FIELDS route)
 *   G_SPEC({...cmd_spec row...})     one row of CMD2_SPECS (each check of the row's spec is the stage-2 scan's own)
 *   G_RANGE("op", vi, lo, hi)        the value the request's vals[vi-1] may take: the range the game's own UI gives
 *                                    (the command's "can do" does not check it), checked before anything is posted
 * A family whose row file is absent adds nothing anywhere (__has_include), so each family lands without touching any
 * shared line. Only ordinary player actions (the UI's own post of the same command) are rows. */
#ifndef HOI4LIVE_GCMDS_H
#define HOI4LIVE_GCMDS_H
#include <stdint.h>

/* 1 when op has a stated range for vals[vi-1] (a byte that is not on/off) */
int gcmd_has_range(const char *op, int vi);
/* NULL when every stated range of op holds for the request's vals; else the refusal reason */
const char *gcmd_range_check(const char *op, int nv, const int64_t *val);
#endif
