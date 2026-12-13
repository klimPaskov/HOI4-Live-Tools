/* seat G family `template_build` (c10, 13 Dec 2026; 1.20.2.0 static analysis, W/c10/commands/COMMANDS.md group 4).
 * A new template or an edited one, from the nearest existing template of the player's own: the module copies that
 * template's data with the game's own copy constructor, sets the asked cells (sub-unit by id from the game's sub-unit
 * database), prices the change with the designer's own cost functions and builds the command with the designer's own
 * constructor (core/gcmds.c scan_tmpl, macos/g_module.inc). The object: the player's own template (exact class).
 * create: CCreateDivisionTemplateCommand (0x278): data +0x28 (0x2f50), tag +0x258 (0x289a), base template +0x25c (0x87),
 *         experience cost +0x268 (0x2853); the designer's Save as new (confirm 0x1005e8d70, constructor 0x1005e4d30).
 *         With no edits: the template list's Duplicate (UI 0x10245bd50: cost 0).
 * update: CUpdateDivisionTemplateCommand (0x270): template +0x258 (0x3142), tag +0x260 (0x289a), cost +0x268 (0x2853);
 *         the designer's Save (constructor 0x1005e3b00). At least one edit.
 * The tag is the row's auth offset (the auth slot's own controls(cmd + tag) call is checked by the scan).
 * vals: cell edits, quads (grid 1 combat / 2 support, row, column, sub-unit id; 0 = empty), at most 8. */
G_FAMILY("template_build")
G_SPEC({"template_build", "template.create", "CCreateDivisionTemplateCommand", 0x278, BUILD_CTOR, GCTOR_TEMPLATE_CREATE, 0, 0x258,
        "27CReferencedDivisionTemplate", 2,
        {{"base", 0x25c, FK_REF, 0, 0x87, 0}, {"cost", 0x268, FK_I64, 0, 0x2853, 0}},
        OBJ2_NONE, 0, AUTH_TAG_PTR, "27CReferencedDivisionTemplate"})
G_SPEC({"template_build", "template.edit", "CUpdateDivisionTemplateCommand", 0x270, BUILD_CTOR, GCTOR_TEMPLATE_UPDATE, 0, 0x260,
        "27CReferencedDivisionTemplate", 3,
        {{"template", 0x258, FK_REF, 0, 0x3142, 0}, {"tag", 0x260, FK_TAG, 0, 0x289a, 0}, {"cost", 0x268, FK_I64, 0, 0x2853, 0}},
        OBJ2_NONE, 0, AUTH_TAG_PTR, "27CReferencedDivisionTemplate"})
G_VLIST("template.create", 32)
G_VLIST("template.edit", 32)
