/* HOI4 Live Tools in-process module: STAGE 2, the generic command builder and the command families.
 *
 * Pure computation over an image view, like scan.c and cmd.c. Stage 1 proved ONE command (game speed). Stage 2 posts
 * the commands that carry real play, the way the game's own UI posts them. Read from the binary (1.19.4.1, the same on
 * 1.20.0.0):
 *   - The UI's post helpers do: cmd = new T; T's constructor (or the factory plus the fields); ok = cmd->vfunc(VALID)(cmd, 0);
 *     ok ? Post(session, cmd, 0) : cmd->vfunc(8)(cmd) (the deleting destructor). VALID is the game's own "can do"
 *     check (the one that greys the UI's buttons); the module calls it before every post and refuses when it says no.
 *     The slot is read from the game's AI post helper (the function that logs "AI tried to post an invalid command"),
 *     which makes the same call, so it is never assumed.
 *   - Every gameplay command references game objects by an 8-byte handle (CRef: {type, id}) that a game resolver maps
 *     back to the object. Each command's authorisation slot (the one Post asks: "sender not authorized") has one
 *     shape: resolve the handle with a typed resolver, take the object's owner tag with an owner getter, ask whether
 *     the sender controls that country. The scan reads the typed resolver, the owner getter and the handle offsets
 *     from that slot, so the module can check BEFORE posting, with the game's own functions, that each object the
 *     client named is a live object of the right class (resolve(handle(obj)) == obj) and belongs to the player's
 *     country (owner(obj) == the player tag, the field the game's own per-frame code compares to set the session's
 *     command gate).
 *   - Post drops a gameplay command (its "may be posted anywhere" slot is false) when the session gate byte is clear
 *     (no country played: observer) or while the session is executing commands. The module's job runs on the main
 *     thread inside the Cocoa event pump, outside command execution (the session's executor runs from the idler's
 *     frame update on the same thread); it still reads both bytes, found in Post's own code, and refuses if either
 *     says Post would drop.
 * A command type is ON only when every check of its spec resolved on the running build (its "confidence" is a bitmask
 * of the checks; all must pass); otherwise that type stays off and the GUI path serves it. */
#ifndef HOI4_INPROC_CMD2_H
#define HOI4_INPROC_CMD2_H
#include "cmd.h"
#include "orders.h"
#include "armies.h"
/* ---- seat T */
#include "raids.h" /* seat T, 10 Dec */
#include "typed.h" /* seat T, 10 Dec */
/* ---- seat T3 */
#include "landspec.h" /* seat T3, 10 Dec */
/* ---- seat T2 */
#include "navair.h" /* seat T2, 10 Dec */

enum { FK_I32 = 1, FK_U8, FK_REF, FK_REF_ARRAY, FK_I32_ARRAY /* a CPdxArray<int> (province ids) */,
       /* engineer 74 (24 Nov): a 64-bit scalar (a fixed-point range end) and a raw handle the module took from a checked
        * object of another class (a CFront's own handle: the front a plan root is bound to) */
       FK_I64, FK_HANDLE,
       /* engineer 75 (24 Nov): a libc++ std::string held inline (the UI constructor copies a short string; names <= 22 bytes) */
       FK_STR,
       /* engineer 75 (picks): the player's own country tag; a raw object pointer (a focus: no handle, an exact vtable) */
       FK_TAG, FK_PTR,
       /* engineer 85: the second object as a raw pointer (OBJ2_PTR_EXACT: a doctrine folder template) */
       FK_PTR2 };
/* How the module builds the command:
 *   BUILD_FIELDS: the game's factory makes the default object; the module writes the spec's scalar and handle fields
 *                 into that fresh object (each field's default and serializer entry checked first).
 *   BUILD_CTOR:   payloads with containers: the module calls the UI's own constructor of the type (found by scan, the
 *                 one whose argument stores hit the serializer's offsets) on the factory's fresh object, so the game's
 *                 code allocates and fills its own containers. */
enum { BUILD_FIELDS = 1, BUILD_CTOR };
enum { CTOR_NONE = 0, CTOR_WING_I32_U8 = 1, CTOR_WING_I32_NULL = 2,
       /* engineer 71 (24 Nov): the rest of the air family, each the UI's own constructor read from its argument stores */
       CTOR_OBJ = 3,          /* (cmd, obj): one handle appended to the list (detach a wing from its army) */
       CTOR_TAGP_OBJ = 4,     /* (cmd, const tag *, obj): the country tag then one handle (disband a wing) */
       CTOR_OBJ_OBJ2 = 5,     /* (cmd, obj, obj2): one handle in the list, obj2's handle in its own field (attach) */
       CTOR_ARRAY = 6,        /* (cmd, const CPdxArray<T *> *): ONE command for every object (merge wings) */
       CTOR_ADDLINE = 7,      /* (cmd, const tag *, variant, organisation or NULL, at_top): a new production line */
       /* engineer 73 (24 Nov): battle plans */
       CTOR_ORDER_PATH = 8,   /* (cmd, COrderInstance *, const CPdxArray<int> *provinces, bool ui): a new path for an order */
       CTOR_NEW_FRONT = 9,    /* (cmd, group, const CPdxArray<int> *provinces, parent order, const CPdxArray<CArmy *> *
                               *  divisions, bool, bool blitz, bool withdraw, drawing group): a new front under a parent */
       /* engineer 75 (24 Nov): army structure (family `units`), each the UI's own constructor read from its argument stores */
       CTOR_DIVS_THEATRE = 10, /* (cmd, const CPdxArray<CUnit *> *, theatre, theater group NULL): a new army of these divisions */
       CTOR_LEADER = 11,       /* (cmd, CArmyLeader * or NULL, group, 0): a general / field marshal for an army / army group */
       CTOR_GROUP_NAME = 12,   /* (cmd, group, const std::string *): rename an army or army group */
       CTOR_GROUPS_OBJ = 13,   /* (cmd, const CPdxArray<COrdersGroup *> *, theatre): a new army group of these armies */
       CTOR_GROUPS_OBJ_I32 = 14, /* (cmd, const CPdxArray<COrdersGroup *> *, army group, -1): armies into an army group */
       CTOR_GROUPS = 15,       /* (cmd, const CPdxArray<COrdersGroup *> *): armies out of their army group */
       /* engineer 76 (24 Nov): an event answer, the event window's own call (cmd, pending id, CEvent *, const int *country,
        * const scope *, option index): the scope is copied by the game's own copy routine */
       CTOR_EVENT_OPTION = 16,
       /* engineer 78 (24 Nov): diplomacy. The command carries a CDiplomaticAction the module builds with the ACTION
        * class's own constructor, then wraps with the game's own command maker (it stamps the game date and moves the
        * action into a CDiplomaticActionCommand):
        *   SIMPLE (action, const tag *sender, const tag *receiver, const CDate *): guarantee, access, pact, relations;
        *   WAR    (action, const tag *sender, const tag *receiver, war goal object, flag byte, const CDate *) */
       CTOR_DIPLO_SIMPLE = 17, CTOR_DIPLO_WAR = 18,
       /* engineer 79 (24 Nov): an area-defence state click, the map tool's own constructor (cmd, group, order id or 0 =
        * a new area-defence order, state id, the order's settings mask): ONE state toggled into the order */
       CTOR_AREA_STATE = 19,
       /* engineer 79: research in a slot, the research view's own constructor (cmd, const tag *, technology template,
        * slot, XP boost byte, b35, UI byte on the stack) */
       CTOR_RESEARCH = 20,
       /* engineer 79: laws (ideas): the politics view's own constructors (cmd, const tag *, idea) and
        * (cmd, const tag *, the slot's current idea, the new idea) */
       CTOR_IDEA_ADD = 21, CTOR_IDEA_REPLACE = 22,
       /* engineer 82: construction: the map click's own constructor (cmd, mode byte, const tag *, const CBuildingReference *,
        * count); the reference {vptr, location id, building id, tag} is built by the module the way the game's reference
        * constructors build it (a state id for a state building, a province id for a province building) */
       CTOR_CONSTRUCTION = 23,
       /* engineer 105: a division's move (CMoveCommand): (cmd, CUnit *, province id, normal 1, kind 2, 1, four stack bytes
        * 0), the constants of the right click's own call for a reachable province (the province helper of the division's
        * move virtual); the constructor builds the unit action at +auth_off with a one-province path */
       CTOR_UNIT_PROVINCE = 24,
       /* engineer 118 (28 Nov): volunteers. The action's own constructor has the SIMPLE signature (action, const tag *sender,
        * const tag *receiver, const CDate *) and also builds a division handle list (CPdxArray with an inline buffer:
        * {data -> inline, capacity, count} and its allocator) that the diplomacy view's dialog fills with the chosen
        * divisions: send (CSendVolunteerAction) and recall (CRecallVolunteerAction) */
       CTOR_VOLUNTEER = 25,
       /* engineer 125 (28 Nov): justify a war goal (CGenerateWarGoalAction). Its player constructor is (action, const tag
        * *sender, const tag *receiver, CWarGoalType *, const CDate *): the type pointer is stored at act_goal_off, an empty
        * state id list (CPdxArray<int> {data, capacity, size} and its allocator) at act_units_off, and the constructor
        * sets byte +0xe. The type comes from the game's war goal type database by its key (each type's token named
        * through the game's own token-to-name function); the states (for take-state goals) are filled through the
        * list's own allocator, as the battle-plan province lists are */
       CTOR_DIPLO_JUSTIFY = 26,
       /* engineer 125: an action with the SIMPLE signature whose division handle list has NO inline places (the
        * expeditionary force: CSendExpeditionaryForceAction, list +0x70, allocator +0x80); the divisions are filled
        * through the list's own allocator */
       CTOR_DIPLO_DIVLIST = 27,
       /* engineer 132 (28 Nov): a licence request (CRequestLicensedProductionAction). Its player constructor has the SIMPLE
        * signature and builds two EMPTY handle lists without inline places ({data, capacity, size} and an allocator each:
        * act_units_off and act_goal_off) and one byte (act_flag_off) set to 0. The action's own validity casts every
        * element of the first list to CEquipmentVariant and asks that its owner is the RECEIVER (the licensor): the
        * licensor's designs the player asks to produce. The module fills that list with the variants' handles through its
        * own allocator; the second list and the byte stay as the constructor left them (C-LICENCE confirms the dialog
        * leaves them so) */
       CTOR_DIPLO_LICENCE = 28,
       /* engineer 132: an action whose player constructor is (action, const tag *sender, const tag *receiver, const int
        * *tag, const CDate *) and stores the ONE tag at *tag into an int list (act_units_off, allocator after it): call to
        * arms (CCallAllyAction) and join the ally's war (CJoinAllyAction). The game's own automatic call (the declare-war
        * path) passes the ENEMY's tag (the declared-on country) and the actions' validity reads each element as a country
        * tag: the list names the enemy whose war the ally is called into / joins */
       CTOR_DIPLO_TAGLIST = 29,
       /* engineer 145 (29 Nov): lend-lease (CLendLeaseAction). Its player constructor has the SIMPLE signature but calls the
        * lend-lease base constructor (which calls the common one with (0, -1, 1) and builds three empty equipment
        * pools); the dialog's Send fills the pools through the pool's own add (pool, CEquipmentVariant *, amount as a
        * fixed point of 100000), one pool per row kind as the dialog's fill picks it: kind 0 = units per period, 1 = a
        * share of production, 2 = once. act_units_off / act_units_inline / act_units_cap hold the three pools' offsets
        * (kind 0, 1, 2), act_fill_fn the pool add, ti_dst CEquipmentVariant's typeinfo */
       CTOR_DIPLO_LENDLEASE = 30 };
/* engineer 74: BUILD_FIELDS also fills CPdxArray fields (a division handle list, a province list): the fresh object's
 * array is empty ({data 0, capacity 0, size 0} and its allocator set by the factory); the module allocates the
 * elements through THAT allocator's own allocate slot (read from the game's array growth code), so the command's
 * destructor frees them the game's way. Only the module's fresh command object is written, never game state. */
/* how the command's authorisation slot names the objects: through a typed resolver of a handle (the default), or as
 * "the sender controls the country tag at +auth_off" (the objects are then checked by the cast the "can do" makes) */
enum { AUTH_HANDLE = 0, AUTH_TAG = 1,
       /* engineer 75: the sender must control the tag (as AUTH_TAG); the object is a raw pointer of exactly the class
        * obj_cast names (its RTTI vtable), e.g. a national focus the command carries by pointer and writes by name */
       AUTH_TAG_PTR = 2,
       /* engineer 76: an event answer (CSelectEventOptionCommand): the sender must control the country at +auth_off, the
        * event handle resolves to a CEvent with options, and the game state's pending-event record of the command's id
        * holds that event. The object the request names is the open event WINDOW (exact vtable of obj_cast); the
        * module takes every field from it, as the window's own option click does */
       AUTH_EVENT = 3,
       /* engineer 78: a diplomatic action (CDiplomaticActionCommand): the command holds the action by pointer at
        * +auth_off and the sender must control the action's sender tag. obj_cast = the ACTION class (exact vtable); the
        * game's own "can do" is the command's check, which asks the action's own legality virtual (the one that greys the
        * diplomacy view's button) */
       AUTH_DIPLO = 4,
       /* engineer 105: the command holds a unit action at +auth_off (CMoveCommand). The auth slot has the generic shape
        * (the action's resolver, the owner getter, "sender controls"); the resolver reads the action's unit handle through
        * the generic lookup and steps back over the reference base (target_hint): the object is a CUnit, checked as the
        * division commands check one (the lookup gives it back, the C++ cast to CUnit accepts it) */
       AUTH_ACTION = 5 };
/* the second object a type takes, checked before posting */
enum { OBJ2_NONE = 0, OBJ2_AIR_BASE, OBJ2_REGION, OBJ2_ORDERS_GROUP,
       OBJ2_REGION_ID, /* a strategic region given by id in vals (0 = none: hold), looked up as the game's check does */
       OBJ2_FRONT,       /* engineer 74: a CFront of the group's own theatre (exact vtable, its handle resolves to it) */
       OBJ2_CAST,
       OBJ2_SAME_PTR,
       OBJ2_PTR_EXACT }; /* engineer 85: a raw pointer of exactly the class obj2_cast names (its RTTI vtable), written by FK_PTR2 */  /* engineer 79: a raw pointer of exactly the class of the first object (the idea a law replaces) */      /* engineer 75: an object the type's own "can do" casts to spec->obj2_cast (its handle resolves to it,
                          * the C++ cast with the check's own typeinfo accepts it); optional where the spec says so */

/* def: the factory's default for an FK_I32 / FK_U8 / FK_I64 field (checked before the module writes the field; 0 unless
 * given). vi (engineer 74): 1-based index of the request's vals that fills this scalar; 0 = the older rule (the value of
 * the object's own row). keep: 1 = the field keeps the factory's default (checked, not written); -1 (engineer 85) = the
 * factory leaves the field unwritten (the UI's constructor fills it): not checked, written by the module. */
typedef struct { const char *name; uint16_t off; uint8_t kind; uint16_t count_off; uint32_t field_id; int32_t def; int8_t vi; int8_t keep; } cmd_field;

typedef struct {
    const char *family;      /* allow-list unit: "production", "air", "airwing" (a family = one live pass) */
    const char *op;          /* the request name: "production.add_factories" */
    const char *cls;         /* RTTI class name without the length prefix */
    uint32_t size;           /* object size the factory allocates */
    int build, ctor;         /* BUILD_*, CTOR_* */
    int auth_array;          /* 0: one handle at auth_off; 1: handle array(s) starting at auth_off */
    uint16_t auth_off;
    const char *target;      /* Itanium name of the class the typed resolver casts to ("8CAirWing") */
    int nf; cmd_field f[8];  /* BUILD_CTOR: f[0] is the container the fresh object must hold empty */
    int obj2;                /* OBJ2_* */
    int one_cmd;             /* 1: all objects go in ONE command (CTOR_ARRAY); 0: one command per object */
    int auth_kind;           /* AUTH_* */
    const char *obj_cast;    /* AUTH_TAG: the class the "can do" check casts the objects to ("17CEquipmentVariant") */
    const char *obj2_cast;   /* OBJ2_CAST: the class the "can do" check casts the second object to ("11CArmyLeader") */
    int obj2_optional;       /* OBJ2_CAST: 1 = no second object is legal (a general unassigned) */
} cmd_spec;

enum { /* confidence bits: a type is on only when all are set */
    C_FACTORY = 1, C_SIZE = 2, C_TYPEID = 4, C_SLOTS = 8, C_AUTH = 16, C_RESOLVER = 32, C_SERIAL = 64, C_CTOR = 128,
    C_ALL_FIELDS = C_FACTORY | C_SIZE | C_TYPEID | C_SLOTS | C_AUTH | C_RESOLVER | C_SERIAL
};

typedef struct {
    int ok;
    const cmd_spec *spec;
    uint64_t factory, vtable, valid_fn, auth_fn, write_fn, ctor;   /* unslid */
    uint64_t resolve_fn, owner_fn, controls_fn, lookup_fn;        /* from the auth slot / the typed resolver */
    uint32_t owner_path[3], owner_alt[3]; /* inline loads from the reference base, zero-terminated */
    uint32_t type_id, size, slots, target_hint;                   /* hint: offset of the reference base in the object */
    uint64_t ti_src, ti_dst;                                      /* AUTH_TAG: CReferenceObject -> obj_cast typeinfos */
    uint64_t vt_obj;                                              /* AUTH_TAG_PTR: the object's exact vtable */
    uint64_t ti2; uint32_t hint2;                                 /* OBJ2_CAST: the check's typeinfo and hint */
    uint64_t vt_obj2;                                             /* OBJ2_PTR_EXACT: the second object's exact vtable */
    /* engineer 78, AUTH_DIPLO: the action class's constructor, object size (from its own Clone), type id (its SetType),
     * the base constructor it calls, the sender field (from the command's auth slot); WAR: the war goal handle field and
     * the flag byte the constructor writes */
    int act_default, act_tag_vector; /* bb4c: default-only action or vector of tags */
    uint64_t act_ctor, act_base; uint32_t act_size, act_type, act_sender_off, act_goal_off, act_flag_off;
    /* engineer 105, AUTH_ACTION: inside the unit action (at +auth_off): the unit handle the resolver reads, the path
     * (data, count) the province constructor fills, the second path array (data) that must be empty too, and the first
     * of its flag bytes (act_flag_off: +0 normal, +1, +2, +3, +4, +5, +8 kind (i32), +0xc), each read from the action's
     * own constructors; act_ctor = that province constructor */
    uint32_t act_handle_off, act_path_off, act_path_cnt_off, act_path2_off;
    /* engineer 118, CTOR_VOLUNTEER: the action's division handle list: data pointer offset, the inline buffer it points to
     * after construction, and the inline capacity (the list's count is at +0xc of the list), each from the constructor */
    uint32_t act_units_off, act_units_inline, act_units_cap;
    uint64_t act_fill_fn; /* engineer 145, CTOR_DIPLO_LENDLEASE: the equipment pool's add (from the dialog's fill) */
    /* builder 241, diplomacy.send_volunteers: the byte of the dialog's "Send Air Volunteers" check box (the action's own
     * serializer writes it as key 0x3866; 1.20.1: +0xa8), found in the class's vtable; 0 = not found (no air request) */
    uint32_t act_air_off;
    unsigned conf, need;
    char evidence[300];
} cmd_type;

/* What every stage-2 post needs besides the per-type facts, each read from the game's code. */
typedef struct {
    int ok;
    uint32_t valid_slot;      /* vtable byte offset of the "can do" check, from the AI post helper (0x50) */
    uint32_t delete_slot;     /* deleting destructor slot used on a refused command (0x8) */
    uint32_t exec_flag_off;   /* session byte set while it executes commands (0x624), from Post */
    uint32_t allow_flag_off;  /* session byte that lets nested posts through (0x66e), from Post */
    uint32_t player_tag_off;  /* game-state field the per-frame gate compares (> 0: a country is played) (0x4d8) */
    uint32_t gate_flag_off;   /* the session gate byte it sets (0x66d; equals post_layout.gate_flag_off) */
    uint64_t null_ref_global; /* the empty handle the factories copy (unslid) */
    uint32_t cref_handle_off; /* handle offset inside a CReferenceObject (8) */
    /* family facts */
    uint32_t line_factories_off;  /* CEquipmentProductionLine: assigned factories (read by the add-factories check) */
    uint32_t region_id_off;       /* CStrategicRegion: the id the air commands carry (transfer ctor) */
    uint64_t vt_region, vt_base;  /* RTTI primary vtables of CStrategicRegion and CAirBase (unslid) */
    /* engineer 71: a strategic region by id, the way the game's own region check reads it (EnableMission's "can
     * do": gamestate[+regions_arr][id] for 0 < id < gamestate[+regions_cnt]): a mission over a region with no own
     * base, and hold (region 0) */
    uint32_t regions_arr_off, regions_cnt_off;
    /* typeinfo objects for a checked cast of a second object (attach: the army is a COrdersGroup) */
    uint64_t ti_reference, ti_orders_group;
    /* engineer 74: the CPdxArray allocator's allocate slot (alloc(allocator, bytes, align)), by consensus of the game's
     * array growth sites; a division (CUnit) as Assign's own check reads it: the cast's typeinfo and hint, its group */
    uint32_t alloc_slot;
    uint64_t ti_unit; uint32_t unit_hint, unit_group_off;
    /* engineer 75: army structure. A division's theatre as the UI reads it before it builds a new army (the getter the
     * new-army button calls on the first selected division); an orders group's parent group, as COrderAssignCommand's
     * execution and the UI's transfer rule walk it */
    uint32_t unit_theatre_off, group_parent_ptr_off;
    char evidence[300];
} stage2_common;


/* engineer 76: the event window and the pending-event records, each read from the code that uses it:
 *   - the option click of the event window (the only caller of the answer's constructor thunk): the window's pending id,
 *     event, country, scope, the "accepts a click" byte, and the option's own index field;
 *   - the window's per-frame update (a virtual of the window's class): the event's options array and count, the
 *     window's flag byte and the game's own option test it calls for every option (the same function decides what the
 *     window shows);
 *   - the answer's authorisation slot: the event's typeinfo, the pending-event lookup over the game state (array, count,
 *     record size, the record's event pointer) */
typedef struct {
    int ok;
    uint64_t vt_window;                 /* CEventWindow primary vtable (unslid) */
    uint64_t thunk, avail_fn;           /* the constructor's thunk; option test (option, scope *, flag) (unslid) */
    uint64_t ti_reference, ti_event;    /* the auth slot's cast CReferenceObject -> CEvent */
    uint32_t win_id_off, win_event_off, win_country_off, win_scope_off, win_open_off, win_flag_off;
    uint32_t opt_trigger_off, opt_guard_off, opt_flag_off; /* embedded trigger only when opt_trigger_off != 0 */
    uint32_t ev_handle_off, ev_opts_off, ev_nopts_off, opt_index_off;
    uint32_t pend_arr_off, pend_cnt_off, pend_size, pend_event_off;
    uint32_t cmd_id_off, cmd_country_off, cmd_option_off;
    /* bridge c9 (9 Dec, the research notes, Q3): the record's FROM tag (the auth slot compares the command's country
     * with it: mov eax,[r12]; mov esi,[rdi+FROM]; cmp eax,esi, r12 = lea [cmd+COUNTRY]) and the window's recipient, the
     * country of the window's scope (scope + 8; decompiler-inferred, ghidra-static). The window's country field is FROM,
     * not the player, for news and for events another country fires */
    uint32_t pend_from_off, win_recipient_off;
    char evidence[300];
} events_facts;

/* engineer 78: what every diplomatic action needs, each read from the code that uses it:
 *   - the command maker the diplomacy UI calls with the new action (it writes the game date into the action and moves the
 *     action into a fresh CDiplomaticActionCommand: its make-unique helper holds the command's vtable): make_cmd, the game
 *     state's date field and the action's date field;
 *   - the CDate object layout the action constructors build (two vtables: the primary +0x10 and the secondary +0x60 of
 *     the class's vtable group), read from an action constructor;
 *   - the player's war goals as the declare-war dialog lists them (its selection handler): the country of a tag, the
 *     country's war-goal holder, its list (data, count), a war goal's target tag; the handler writes the chosen goal's
 *     handle into the action at the war constructor's handle field */
typedef struct {
    int ok, war_ok;
    uint64_t make_cmd, make_unique, date_vt;
    uint32_t date_off, act_date_off;
    uint64_t country_of;
    uint32_t wg_holder_off, wg_list_off, wg_count_off, wg_target_off;
    /* engineer 125: the war goal type database the justify action's own reader resolves a type through (its slot +0x28:
     * mov rax,[rip+GOT]; mov rdi,[rax]; ...; call lookup; mov [rbx+TYPE],rax): the GOT slot holding the database
     * pointer's address, and from the lookup function the type list (data +wgt_arr_off, count +wgt_cnt_off; entry 0 is
     * the default the lookup falls back to) and a type's token (+wgt_tok_off) */
    uint64_t wgt_got;
    uint32_t wgt_arr_off, wgt_cnt_off, wgt_tok_off;
    /* engineer 134: the acceptance the diplomacy view shows (its red cross and tooltip) and the receiver's AI answers by:
     * the common wrapper (action, acceptance list, with_text, flag) that calls the action's own acceptance slot and adds
     * the scripted modifiers; it returns the total (the AI accepts above 0). The list is {data, capacity, count, allocator}
     * of 0x20-byte entries {CString text, int value +0x18, flags +0x1c}. accept_ok = 0 when the wrapper is not unique. */
    int accept_ok;
    uint64_t accept_fn;
    uint32_t accept_slot;
    char evidence[300];
} diplo_facts;

/* engineer 79: an area-defence order (COrderInstance of the area kind), each fact from the code that uses it: the
 * state-click command's execution creates the order with "create order of kind K" (mov esi,K), walks the order's state
 * list (+area_off data, +area_cnt count: toggles each named state) and stores the settings through a one-store setter
 * (+setting_off) */
typedef struct {
    int ok;
    uint32_t kind_area, area_off, area_cnt, setting_off;
    char evidence[200];
} holds_facts;

/* engineer 82: a building reference as the game's own reference constructors build it from (template, state) and
 * (template, province), read from both (identical on 1.19.4.1 and 1.20.0.0): the template must be a real one (its byte
 * +tmpl_real_off set), its province-level count +tmpl_prov_off decides the location kind (> 0: a province id, else a
 * state id), its id +tmpl_id_off goes into the reference. The reference's own class vtable (18CBuildingReference) is the
 * one the command's constructor stores */
/* engineer 82: training: the "can train" check the deployment view makes before its Train click (the add-line command's
 * own "can do" calls it with the line count): can_train(country deployment, template body, count, 0); the country from
 * the tag (country_of), its deployment status at +deploy_off, the template's body at +tmpl_body_off */
typedef struct {
    int ok;
    uint64_t can_train, country_of, template_of;
    uint32_t deploy_off, tmpl_body_off;
    char evidence[200];
} training_facts;

typedef struct {
    int ok;
    uint32_t tmpl_real_off, tmpl_prov_off, tmpl_id_off, state_id_off, prov_id_off;
    uint64_t ref_vt;            /* CBuildingReference primary vtable (unslid; the address the ctor stores) */
    char evidence[200];
} construction_facts;

/* engineer 84: military-industrial organisations, each fact read from the code that uses it (identical on 1.20.0.0 and
 * 1.19.4.1):
 *   - the country's organisation list as the "any/every organisation" trigger collects it: country_of(tag) -> country
 *     +mgr_off (the organisation manager) -> organisations +orgs_off (COrganisation *), count +orgs_cnt;
 *   - the country's policies as the attach command's execution finds one: manager +pol_off (CPolicy *), count +pol_cnt,
 *     a policy's token +8;
 *   - COrganisation (exact class): owner tag +tag_off and attached policy token +policy_off (the attach execution), the
 *     key token +key_off (the unlock check names it), funds +funds_off (int64, the add-funds routine), size +size_off and
 *     unspent trait points +points_off (the size-up and unlock routines), the unlocked-trait set +unlocked_off (a libc++
 *     std::set of STraitId: begin, end node, size), the unlock queue +queue_off / +queue_cnt (STraitId 0x10: token +8),
 *     the trait tree +tree_off (array +tree_arr / +tree_cnt of trait templates of stride trait_stride, token +8);
 *   - the game's own functions: tok2str(token) -> const std::string * (the unlock check's name), can_unlock(org, trait,
 *     &unlocked, 1, NULL) (the unlock command's "can do"), the policy list item's click gate (the UI's legality of attaching
 *     or detaching: item +gate_policy_off policy token, +gate_org_off organisation handle);
 *   - a production line's organisation handle +line_org_off (the line's organisation setter) */
typedef struct {
    int ok;
    uint64_t country_of, tok2str, can_unlock, policy_gate, vt_org;
    uint32_t mgr_off, orgs_off, orgs_cnt, pol_off, pol_cnt;
    uint32_t tag_off, policy_off, key_off, funds_off, size_off, points_off, unlocked_off, queue_off, queue_cnt;
    uint32_t tree_off, tree_arr, tree_cnt, trait_stride, gate_policy_off, gate_org_off, line_org_off;
    int32_t empty_tok; /* the factory's "no trait / no policy" token (the command fields' default; detach sends it) */
    char evidence[400];
} mio_facts;

/* bridge c9 slice 2 (the research notes): why the game says no to a national focus, from the
 * code that decides it. The command's "can do" (CSetNationalFocusCommand, slot valid_slot) builds a 0x18-byte cache
 * {sentinel pointer, 0, 0 byte, load factor} on its stack, resolves the country from the tag (country_of) and calls the
 * focus's virtual "can start" (slot start_slot) with (focus, country, &cache, 0); it frees the cache's table with the
 * libc++ delete[] stub when the table left the sentinel. "Can start" (read whole, ghidra-static, checked in the
 * disassembly) answers no, in this order, when:
 *   tree     focus +tree_off is set and differs from country +country_tree_off;
 *   done     the focus is in the completed set: progress = country +progress_off (the getter's own load); a robin-hood
 *            table {data +done_data_off, mask +done_mask_off, extra probes byte +done_probe_off}, entries 16 bytes:
 *            distance byte +4 (0 empty), key +8; FNV-1a of the pointer's 8 bytes; the miss slot's byte +4 is 0xff;
 *   prereq   any group of focus +prereq_arr_off (count +prereq_cnt_off) for which prereq_fn(group, progress, scope,
 *            &cache) is false (a group: focus list data +grp_arr_off, count +grp_cnt_off; passes when an allowed member
 *            is completed);
 *   mutex    any group of focus +mutex_arr_off (count +mutex_cnt_off) for which mutex_fn(...) is true;
 *   capit.   focus byte +cap_ok_off is 0 and country +cap_obj_off -> byte +cap_flag_off is set (debug override aside);
 *   allowed  allowed_fn(focus, scope, &cache) false (the branch's allow_branch triggers, the focus's and its ancestors');
 *   avail.   trigger_fn(focus + trigger_off, scope) false (the focus's available trigger).
 * The scope is the game's own: scope_ctor(scope), scope_set(scope, &country +8 (its tag), 1), scope_dtor(scope); can
 * start keeps it in 0xb0 bytes of its frame. The UI's start button (its tooltip routine) asks, before "can start":
 * progress +cur_off is the focus (FOCUS_IN_PROGRESS) or another one (FOCUS_OTHER_IN_PROGRESS); the focus is done
 * (FOCUS_ALREADY_COMPLETE); then "can start" (FOCUS_CAN_START / FOCUS_CANNOT_START(_CAPITULATED)). The command's
 * execution (exec -> the setter) REPLACES a focus in progress, which the start button never offers: cur_off and cf_off
 * (the continuous focus the setter clears) come from that setter. A focus's name: the command's serializer writes it
 * from focus +name_off (a libc++ std::string). */
typedef struct {
    int ok;
    uint64_t country_index, countries, skip_prereq, skip_cap; /* inlined country lookup and rules */
    uint64_t can_start, country_of, progress_get, scope_ctor, scope_set, scope_dtor;
    uint64_t prereq_fn, mutex_fn, allowed_fn, trigger_fn, del_arr, sentinel_got, exec_fn, setter_fn;
    uint32_t start_slot, cache_lf, tag_off;
    uint32_t tree_off, country_tree_off, progress_off, done_data_off, done_mask_off, done_probe_off;
    uint32_t prereq_arr_off, prereq_cnt_off, mutex_arr_off, mutex_cnt_off, grp_arr_off, grp_cnt_off;
    uint32_t cap_ok_off, cap_obj_off, cap_flag_off, trigger_off, cur_off, cf_off, name_off;
    char evidence[400];
} focus_facts;

#define CMD2_MAX 160
/* engineer 122: every diplomatic action class the game has (the RTTI subclasses of CDiplomaticAction, two levels), with
 * the shape its player constructor has. A buildable shape becomes one row of the table, family `diplomacy2`, op
 * "diplomacy2.<key>" (key = the class name in snake case without C and Action), built through the same spec machinery
 * as the hand-written diplomacy rows; a class a hand-written row already covers is listed with that row's op; any other
 * class is listed "unsupported:<shape>" with its evidence, never hidden. A new game version's new action class appears
 * without a code change when its constructor has a known shape. */
#define DIPLO_CAT_MAX 64
typedef struct {
    char cls[72];        /* the Itanium name ("16CGuaranteeAction") */
    char key[64];        /* "guarantee" */
    char op[80];         /* the op that posts it ("diplomacy.guarantee" or "diplomacy2.embargo"); empty = unsupported */
    char shape[48];      /* simple | divisions | war_goal | unsupported:<why> */
    uint32_t act_type;   /* the type id its constructor stamps (0 when not read) */
    int on;              /* the op resolved on this build */
} diplo_class;

typedef struct {
    stage2_common common;
    orders_facts orders;      /* engineer 73: the battle-plan order tree (core/orders.c) */
    fronts_facts fronts;      /* engineer 74: the theatre fronts a plan root binds to (core/orders.c) */
    events_facts events;      /* engineer 76: the event window and the pending-event records */
    diplo_facts diplo;        /* engineer 78: the command maker, the date, the war goals */
    holds_facts holds;        /* engineer 79: the area-defence order */
    construction_facts build; /* engineer 82: the building reference */
    training_facts train;     /* engineer 82: the Train click's "can train" */
    mio_facts mio;            /* engineer 84: the organisations */
    focus_facts focus;
    army_facts army;          /* bridge c9 slice 4: the own armies read (core/armies.c) */
    /* ---- seat T */
    raid_facts raids;         /* seat T, 10 Dec: the own raid instances (core/raids.c) */
    typed_facts typed;        /* seat T, 10 Dec: the typed family's read-backs (core/typed.c) */        /* bridge c9 slice 2: why a national focus cannot start */
    /* ---- seat T3 */
    land_facts land; /* the typed_land read-backs (core/landspec.c) */
    /* ---- seat T2 */
    navair_facts navair; /* the typed_navair read-backs (core/navair.c) */
    /* engineer 127: the leader trait database (CLearnTraitCommand's reader): the GOT slot holding the database pointer's
     * address, the trait list (data, count; entry 0 is the lookup's fallback) and a trait's token */
    uint64_t trait_got;
    uint32_t trait_arr_off, trait_cnt_off, trait_tok_off;
    /* engineer 131: the faction goals. The goal database the goal command's own reader resolves a goal through (a token
     * hash table: the GOT slot holding the database pointer; entries +fg_data_off, mask +fg_mask_off, extra probe count
     * byte +fg_probe_off; an entry fg_stride bytes with its probe distance byte +fg_dist_off (0 = empty), token
     * +fg_tok_off and goal +fg_val_off), and the faction's goal list as the command's "can do" reads it (country
     * +fg_holder_off -> +fg_faction_off -> list data +fg_goals_off, count +fg_goals_cnt_off, entry fg_goal_stride bytes
     * with the goal pointer first) */
    uint64_t fg_got;
    uint32_t fg_data_off, fg_mask_off, fg_probe_off, fg_stride, fg_dist_off, fg_tok_off, fg_val_off;
    uint32_t fg_holder_off, fg_faction_off, fg_goals_off, fg_goals_cnt_off, fg_goal_stride;
    /* engineer 133: the continuous focus database the continuous focus command's own reader resolves a focus through by
     * its name (the GOT slot holding the database pointer; a pointer array +cf_arr_off, count +cf_cnt_off; an item's
     * FNV-1a name hash +cf_hash_off and its name (a std::string) +cf_name_off) */
    uint64_t cf_got;
    uint32_t cf_arr_off, cf_cnt_off, cf_hash_off, cf_name_off;
    /* engineer 136: faction2. The player's political advisors as the intelligence slot command's own reader walks them
     * (country +f2_chars_off -> the characters; +f2_adv_list_off a list: data +0, count +f2_adv_cnt_off; a CAdvisor's
     * character +f2_adv_char_off, the character's token +f2_char_tok_off, the advisor's slot string +f2_adv_slot_off);
     * the faction's intelligence slots as its "can do" and execution read them (faction +f2_slots_off; records
     * +f2_recs_off, f2_rec_stride bytes, f2_nslots of them: advisor pointer +0, holder tag +f2_rec_tag_off); the
     * faction's joint research as the program command's execution adds to it (faction +f2_prog_off: handles
     * +f2_prog_data_off, count +f2_prog_cnt_off; a facility's own handle +f2_prog_handle_off). The faction itself is
     * country +fg_holder_off -> +fg_faction_off (the faction family's facts). */
    int f2_slot_ok, f2_prog_ok;
    uint32_t f2_chars_off, f2_adv_list_off, f2_adv_cnt_off, f2_adv_char_off, f2_char_tok_off, f2_adv_slot_off;
    uint32_t f2_slots_off, f2_recs_off, f2_rec_stride, f2_nslots, f2_rec_tag_off;
    uint32_t f2_prog_off, f2_prog_data_off, f2_prog_cnt_off, f2_prog_handle_off;
    int n;
    cmd_type t[CMD2_MAX];
    /* engineer 122: the diplomatic action catalog and the specs of its rows (the rows are t[n - ndyn .. n - 1]) */
    diplo_class dcat[DIPLO_CAT_MAX];
    cmd_spec dspec[DIPLO_CAT_MAX];
    int ndcat, ndyn;
} stage2_table;

extern const cmd_spec CMD2_SPECS[];
extern const int CMD2_NSPECS;
/* F92 (10 Dec): the request rule of the field-built families that have no branch of their own in the module's post
 * (typed, typed_land, typed_navair): vals are exactly the row's value fields (FK_I32 / FK_I64 / FK_U8 with vi > 0, the
 * highest vi = the count; FK_U8 0 or 1, FK_I32 within int32), no flag, provs or divs, obj2 exactly when the row has a
 * second object. cmd2_fields_family: 1 when the row's family takes this rule. cmd2_fields_args: NULL = accepted, else the
 * reason. Both the module's post (macos/module.c be_post2) and the offline gate test call these. */
int cmd2_fields_family(const cmd_spec *s);
/* F92b (live J3): 1 when ONE command carries the whole selection in its handle array (FK_REF_ARRAY): the checked objects'
 * handles fill the array (navy, ability, and the field families' one-command rows such as typed_navair.engagement) */
int cmd2_selection_array(const cmd_spec *s);
int cmd2_fields_nvals(const cmd_spec *s);
const char *cmd2_fields_args(const cmd_spec *s, int n, int nv, const int64_t *val, int64_t flag, int has_obj2, int has_provs,
                             int has_divs);

int scan_stage2_common(const scan_image *im, const post_layout *pl, uint64_t gs_global, stage2_common *out);
int scan_cmd_type(const scan_image *im, const post_layout *pl, const stage2_common *c, const cmd_spec *s, cmd_type *out);
/* Resolve every spec; returns the number of types on. */
int scan_stage2(const scan_image *im, const post_layout *pl, uint64_t gs_global, stage2_table *t);
const cmd_type *stage2_find(const stage2_table *t, const char *op);
/* engineer 122: the catalog as JSON members ("actions":[...]) for the module's diplomacy_actions read */
const char *stage2_diplo_json(const stage2_table *t, char *buf, size_t n);
/* 1 if every type of the family is on */
int stage2_family_on(const stage2_table *t, const char *family);
const char *stage2_json(const stage2_table *t, char *buf, size_t n);
#endif
