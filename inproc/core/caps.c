/* HOI4 Live Tools in-process module: the capability table. See caps.h. */
#include "caps.h"
#include "bindings.h"
#include "clock.h"
#include <stdio.h>
#include <string.h>

/* Object field offsets per build. These are the same values the external runtime uses
 * (native/src/game.rs MACOS layout), so stage 0 can show both routes read the same thing. Deriving them by scan
 * (the game's own getter functions and serializer) is stage-1 work; until then an unknown build has reads off. */
static const caps_fields FIELDS[] = {
    {"DFA875A5-25BA-35E0-9736-627F8A5C4396", "1.19.4.1 f584 macOS", 0x428, 0x47c, 0x4d8, 0x679, 0x103717d50, 24},
    /* 1.20.0.0 0c4f: every field unchanged, the tag array root moved (build migration map, matcher:global, high) */
    {"ED135FE5-CDA8-38E8-8835-3F7381B79974", "1.20.0.0 0c4f macOS", 0x428, 0x47c, 0x4d8, 0x679, 0x10371ced0, 24},
    /* 1.20.1.0 724a: the code of 1.20.0.0 in place (scripts/game_migrate.py same-code: no image value touched) */
    {"B8BF4554-DC8D-3381-B277-9F4E6230CBA5", "1.20.1.0 724a macOS", 0x428, 0x47c, 0x4d8, 0x679, 0x10371ced0, 24},
    /* 1.20.2.0 1ca0: code moved (75 MB, +39 KB); fields unchanged (no field binding changed); the tag array root by the
     * chained migration map (native/layouts/migrations/macos-DFA875A5-to-AA9181B3.json, signature, medium) */
    {"AA9181B3-50A3-3503-86DE-218522A08B7A", "1.20.2.0 1ca0 macOS", 0x428, 0x47c, 0x4d8, 0x679, 0x1037260d0, 24},
    /* 1.20.3.0 open beta e297: code moved, a new linker layout (classic external relocations); fields unchanged (no
     * field binding changed); the tag array root by the chained map (macos-DFA875A5-to-A7252CC4, signature, medium),
     * the same +0x28 from the scanned tactic database as on 1.20.2 */
    {"A7252CC4-F9B2-3529-9F4A-48228933AE29", "1.20.3.0 e297 macOS (open beta)", 0x428, 0x47c, 0x4d8, 0x691, 0x10387ad90, 24},
    /* bb4c: raw date at +0x3dc (0x100f0eb10), speed setter 0x100f37cf0, player gate
     * 0x100db9691, clock toggle, tag lookup 0x100670ab0. The inlined country lookup
     * (0x1004444e0, 0x101eb6250) indexes the two vectors by tag, then by country id. */
    {"159A46AC-9085-3693-BBFF-51198B03538C", "1.20.3.0 bb4c macOS (open beta)",
     0x3dc, 0x410, 0x468, 0x691, 0x1047225a0, 24, 0x10472bce8, 0x10472bce0},
    /* (the idler grew 0x18 bytes before its pause byte on 1.20.3 (+0x679 -> +0x691, as the runtime's layout
     *  table already says); the row said +0x679. The pause byte now comes from the scanned pause toggle
     *  (core/clock.c) when it resolves, this column only when it does not.) */
};

int caps_resolve(const scan_image *im, caps_table *t) {
    memset(t, 0, sizeof *t);
    int ok = 0;
    scan_intel_ledger(im, &t->intel[0], &t->intel[1], &t->intel[2]);
    scan_surrender(im, &t->surrender[0], &t->surrender[1]);
    scan_naval_dominance(im, &t->dominance[0], &t->dominance[1], &t->dominance[2]); /* F73: optional, never counted in resolved */
    ok += scan_post_function(im, &t->cap[CAP_POST]);
    ok += scan_queue_root(im, t->cap[CAP_POST].ok ? t->cap[CAP_POST].value : 0, &t->cap[CAP_QUEUE_ROOT]);
    scan_command_factory(im, "CSetResearchCommand", &t->cap[CAP_RESEARCH_FACTORY], &t->cap[CAP_RESEARCH_VTABLE],
                         &t->cap[CAP_RESEARCH_TYPE_ID]);
    ok += t->cap[CAP_RESEARCH_FACTORY].ok + t->cap[CAP_RESEARCH_VTABLE].ok + t->cap[CAP_RESEARCH_TYPE_ID].ok;
    t->cap[CAP_RESEARCH_FACTORY].name = "research_factory";
    t->cap[CAP_RESEARCH_VTABLE].name = "research_vtable";
    t->cap[CAP_RESEARCH_TYPE_ID].name = "research_type_id";
    /* bindings: every scanned type id must equal the resolved id for this build (bindings.h); else it is off */
    if (t->cap[CAP_RESEARCH_TYPE_ID].ok &&
        !bind_type_id(im->uuid, "CSetResearchCommand", (uint32_t)t->cap[CAP_RESEARCH_TYPE_ID].value,
                      t->cap[CAP_RESEARCH_TYPE_ID].evidence, sizeof t->cap[CAP_RESEARCH_TYPE_ID].evidence)) {
        t->cap[CAP_RESEARCH_TYPE_ID].ok = 0; ok--;
    }
    ok += scan_class_vtable(im, "17CCurrentGameState", &t->cap[CAP_GAMESTATE_VTABLE]);
    t->cap[CAP_GAMESTATE_VTABLE].name = "gamestate_vtable";
    ok += scan_class_vtable(im, "12CInGameIdler", &t->cap[CAP_IDLER_VTABLE]);
    t->cap[CAP_IDLER_VTABLE].name = "idler_vtable";
    scan_cap *f = &t->cap[CAP_FIELDS];
    f->name = "fields";
    snprintf(f->source, sizeof f->source, "table");
    for (size_t i = 0; i < sizeof FIELDS / sizeof FIELDS[0]; i++)
        if (!strcmp(FIELDS[i].uuid, im->uuid)) t->fields = &FIELDS[i];
    f->ok = t->fields != NULL;
    snprintf(f->evidence, sizeof f->evidence, "%s", f->ok ? t->fields->version : "no field table for this build: reads off");
    ok += f->ok;
    scan_cap *c = &t->cap[CAP_POST_LAYOUT];
    c->name = "post_layout"; snprintf(c->source, sizeof c->source, "scan");
    c->ok = scan_post_layout(im, t->cap[CAP_POST].ok ? t->cap[CAP_POST].value : 0, &t->post);
    if (c->ok) { /* the authorisation slot every command type is read through: the resolved id for this build, or off */
        char why[120];
        if (!bind_auth_slot(im->uuid, t->post.auth_slot, why, sizeof why)) {
            c->ok = t->post.ok = 0;
            snprintf(t->post.evidence, sizeof t->post.evidence, "%s", why);
        }
    }
    c->value = t->post.auth_slot; c->extra = t->post.sender_src;
    snprintf(c->evidence, sizeof c->evidence, "%.159s", t->post.evidence);
    ok += c->ok;
    c = &t->cap[CAP_SPEED_CMD];
    c->name = "speed_command"; snprintf(c->source, sizeof c->source, "export+rtti+scan");
    c->ok = scan_speed_command(im, &t->post, &t->speed);
    if (c->ok && !bind_type_id(im->uuid, "CSetGameSpeedCommand", t->speed.type_id, t->speed.evidence, sizeof t->speed.evidence))
        c->ok = t->speed.ok = 0;
    if (t->speed.registration) snprintf(c->source, sizeof c->source, "registration+rtti+scan");
    c->value = t->speed.type_id; c->extra = t->speed.payload_off;
    snprintf(c->evidence, sizeof c->evidence, "%.159s", t->speed.evidence);
    ok += c->ok;
    c = &t->cap[CAP_FORBID_TLV];
    c->name = "forbid_tlv"; snprintf(c->source, sizeof c->source, "scan");
    c->ok = scan_forbid_tlv(im, &t->forbid);
    c->value = t->forbid.accessor; c->extra = t->forbid.desc;
    snprintf(c->evidence, sizeof c->evidence, "%.159s", t->forbid.evidence);
    ok += c->ok;
    c = &t->cap[CAP_STAGE2_COMMON];
    c->name = "stage2_common"; snprintf(c->source, sizeof c->source, "scan");
    int on = scan_stage2(im, &t->post, t->speed.ok ? t->speed.gs_global : 0, &t->st2);
    for (int i = 0; i < t->st2.n; i++) { /* each stage-2 type's id against the resolved one */
        cmd_type *ct = &t->st2.t[i];
        char why[200];
        if (!(ct->conf & C_TYPEID) || bind_type_id(im->uuid, ct->spec->cls, ct->type_id, why, sizeof why)) continue;
        ct->conf &= ~(unsigned)C_TYPEID;
        /* review 1210 S3-5: the catalog rows (the last ndyn) are not in scan_stage2's count: only hand-written rows count */
        if (ct->ok) { ct->ok = 0; if (i < t->st2.n - t->st2.ndyn) on--; }
        snprintf(ct->evidence, sizeof ct->evidence, "%s", why);
    }
    c->ok = t->st2.common.ok; c->value = (uint64_t)on; c->extra = (uint64_t)t->st2.n;
    snprintf(c->evidence, sizeof c->evidence, "%.159s", t->st2.common.evidence);
    ok += c->ok;
    /* the clock controls (optional, never counted in resolved) */
    scan_pause_toggle(im, t->cap[CAP_IDLER_VTABLE].ok ? t->cap[CAP_IDLER_VTABLE].value : 0, &t->clock[0]);
    scan_update_flag(im, t->speed.ok ? t->speed.speed_field : 0, &t->clock[1]);
    {
        uint64_t toggle = 0;
        if (t->clock[0].ok) scan_q(im, t->cap[CAP_IDLER_VTABLE].value + t->clock[0].value, &toggle);
        scan_pause_gate(im, toggle, &t->clock[2], &t->gate_fn, &t->gate_gs_global);
        scan_start_step(im, t->gate_gs_global, &t->clock[3]);
    }
    { /* the decisions read (optional, never counted in resolved) */
        scan_cap sv;
        scan_decisions(im, scan_class_vtable(im, "22CSelectDecisionCommand", &sv) ? sv.value : 0, t->st2.common.valid_slot, &t->dec);
    }
    return ok;
}

const char *caps_json(const scan_image *im, const caps_table *t, char *buf, size_t n) {
    size_t at = (size_t)snprintf(buf, n, "{\"uuid\":\"%s\",\"capabilities\":[", im->uuid);
    for (int i = 0; i < CAP_COUNT && at < n; i++) {
        char one[512];
        at += (size_t)snprintf(buf + at, n - at, "%s%s", i ? "," : "", scan_cap_json(&t->cap[i], one, sizeof one));
    }
    if (at < n)
        at += (size_t)snprintf(buf + at, n - at,
                 "],\"speed_command\":{\"ok\":%s,\"factory\":\"0x%llx\",\"vtable\":\"0x%llx\",\"type_id\":%u,"
                 "\"size\":%u,\"slots\":%u,\"payload_off\":%u,\"range_max\":%u,\"field_id\":%u,\"required_sender\":%u,"
                 "\"speed_field\":%u,\"gs_global\":\"0x%llx\"},\"post_layout\":{\"ok\":%s,\"gate_flag_off\":%u,"
                 "\"gate_slot\":%u,\"sender_src\":%u,\"server_off\":%u,\"send_slot\":%u,\"auth_slot\":%u}}",
                 t->speed.ok ? "true" : "false", (unsigned long long)t->speed.factory,
                 (unsigned long long)t->speed.vtable, t->speed.type_id, t->speed.size, t->speed.slots,
                 t->speed.payload_off, t->speed.range_max, t->speed.field_id, t->speed.required_sender,
                 t->speed.speed_field, (unsigned long long)t->speed.gs_global, t->post.ok ? "true" : "false",
                 t->post.gate_flag_off, t->post.gate_slot, t->post.sender_src, t->post.server_off, t->post.send_slot,
                 t->post.auth_slot);
    if (at < n - 1 && buf[at - 1] == '}') { /* append the stage-2 table inside the object */
        at--;
        at += (size_t)snprintf(buf + at, n - at, ",\"stage2\":");
        if (at < n) { stage2_json(&t->st2, buf + at, n - at); at += strlen(buf + at); }
        if (at < n) snprintf(buf + at, n - at, "}");
    }
    return buf;
}
