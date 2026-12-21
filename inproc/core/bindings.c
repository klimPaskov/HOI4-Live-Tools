/* HOI4 Live Tools in-process module: the resolved binding ids per build. See bindings.h. */
#include "bindings.h"
#include <stdio.h>
#include <string.h>

const bind_build *bind_build_for(const char *uuid) {
    for (int i = 0; uuid && *uuid && i < BIND_BUILDS_COUNT; i++)
        if (!strcmp(BIND_BUILDS[i].uuid, uuid)) return &BIND_BUILDS[i];
    return NULL;
}

int bind_auth_slot(const char *uuid, uint32_t scanned, char *why, size_t n) {
    const bind_build *b = bind_build_for(uuid);
    if (!b || !b->auth_slot) {
        snprintf(why, n, "binding_unresolved: slot.command.auth for build %.40s", uuid && *uuid ? uuid : "(no identity)");
        return 0;
    }
    if (b->auth_slot != scanned) {
        snprintf(why, n, "binding_disagrees: slot.command.auth scan 0x%x, resolved 0x%x (%s)", scanned, b->auth_slot, b->label);
        return 0;
    }
    snprintf(why, n, "slot.command.auth 0x%x (%s)", b->auth_slot, b->label);
    return 1;
}

int bind_type_id(const char *uuid, const char *cls, uint32_t scanned, char *why, size_t n) {
    const bind_build *b = bind_build_for(uuid);
    for (int i = 0; b && i < b->ntids; i++)
        if (!strcmp(b->tids[i].cls, cls)) {
            if (b->tids[i].type_id == scanned) { snprintf(why, n, "cmd.%s.type_id %u", cls, scanned); return 1; }
            snprintf(why, n, "binding_disagrees: cmd.%.80s.type_id scan %u, resolved %u", cls, scanned, b->tids[i].type_id);
            return 0;
        }
    snprintf(why, n, "binding_unresolved: cmd.%.80s.type_id for build %.40s", cls, uuid && *uuid ? uuid : "(no identity)");
    return 0;
}
