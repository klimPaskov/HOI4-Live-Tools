/* HOI4 Live Tools in-process module: command rows (command families of the game's own commands).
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

/* ---- command-row constructors: commands the UI builds from a whole data object, not from fields.
 * G_VLIST("op", max) rows take a list of values the row's builder checks (gcmd_range_check), not a fixed count. */
enum { GCTOR_BASE = 200,
       GCTOR_TEMPLATE_CREATE = 200, /* (cmd, const CDivisionTemplateData *, int64 cost, const tag *, base template) */
       GCTOR_TEMPLATE_UPDATE = 201, /* (cmd, const CDivisionTemplateData *, int64 cost, const tag *, template) */
       GCTOR_FLEET = 202,           /* (cmd, const CPdxArray<CTaskForce *> *, int 0), then the UI's "new fleet" bit */
       GCTOR_AIR_DEPLOY = 203,      /* (cmd, tag *, source tag *, CAirBase *, wing or NULL, equipment amounts *, NULL, byte, NULL) */
       GCTOR_LAST = 203 };
const cmd_spec *gcmd_variant(const scan_image *im, const cmd_spec *s);
int gcmd_is_ctor(int ctor);
int gcmd_is_vlist(const char *op);
/* the division designer's own functions, read from its confirm (the code both Save buttons run), the constructors the
 * confirm calls and the data copy constructor they call; every address unslid */
typedef struct {
    int ok;
    uint64_t confirm, create_ctor, update_ctor;     /* the designer's confirm; the two commands' UI constructors */
    uint64_t copy, dtor, data_vt;                   /* CDivisionTemplateData: copy constructor, destructor, vtable */
    uint64_t cost_grid, cost_support, part, cost_part; /* the experience cost: combat grid, support grid, the third part */
    uint64_t country_of;                            /* tag -> CCountry (the confirm's own call) */
    uint64_t subunit_inst;                          /* TGameItemDatabase<CSubUnitDatabase>::_pInstance (a global) */
    uint32_t list_off, cnt_off, data_off;           /* the country's templates (array, count); a template's data */
    uint32_t part_off; /* bb4c inlines the third part getter */
    uint32_t grid_off[2];                           /* the data's combat and support grids */
    char evidence[320];
} gcmd_tmpl_facts;
/* the new fleet's constructor: the owner the constructor copies from the first task force (tf + owner_off) */
typedef struct { int ok; uint64_t ctor; uint32_t owner_off, flags_off, fleet_off; uint8_t new_bit; char evidence[160]; } gcmd_fleet_facts;
/* fleet_off: a task force's fleet handle (the execution reads it: lea r15,[r12+FLEET]), the read-back */
const gcmd_fleet_facts *gcmd_fleet(void);
/* the air base deploy window's own functions: the command's constructor (through the UI's thunk), the equipment amounts
 * container (constructor through its thunk, its vtable) and its "add amount of a design" (the window's own move) */
typedef struct { int ok; uint64_t ctor, cont_ctor, cont_vt, add; char evidence[200]; } gcmd_deploy_facts;
const gcmd_deploy_facts *gcmd_deploy(void);
/* find_ctor for the GCTOR_* kinds: o->ctor (and the template facts); 1 when found */
int gcmd_find_ctor(const scan_image *im, const cmd_spec *s, cmd_type *o);
const gcmd_tmpl_facts *gcmd_tmpl(void);
/* the auth slot of a GCTOR_* row (AUTH_TAG_PTR with the tag past +0x7f); 1 = C_AUTH */
int gcmd_auth(const scan_image *im, const cmd_spec *s, cmd_type *o);
/* a template edit's value list: quads (grid 1 combat / 2 support, row, column, sub-unit id; 0 = empty) ending at the
 * first grid 0; returns the number of edits or -1 */
int gcmd_tmpl_edits(const int64_t *val, int nv);
/* the request rule of a GCTOR_* row (NULL = accepted) */
const char *gcmd_args(const cmd_spec *s, int n, int nv, const int64_t *val, int64_t flag, int has_obj2, int has_provs, int has_divs);
/* a symbol's value from the image's own symbol table (0: absent) */
uint64_t gcmds_symbol(const scan_image *im, const char *name);
#endif
