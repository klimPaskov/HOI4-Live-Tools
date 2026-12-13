/* seat G family `template` (c10, 13 Dec 2026; 1.20.2.0 static analysis, W/c10/commands/COMMANDS.md group 4).
 * delete:   CRemoveDivisionTemplateCommand 13574 (0x30): the template +0x24 (0x3142). The designer's delete (UI 0x10245bf50:
 *           new, constructor 0x1005e6020 (cmd, template), then the confirmation dialog posts it). "Can do": the handle
 *           resolves and casts to CReferencedDivisionTemplate.
 * obsolete: CSetObsoleteDivisionTemplateCommand 19730 (0x30): the template +0x24 (0x3142), obsolete byte +0x2c (0x306c);
 *           the template list's checkbox (UI 0x102457e40, 0x10245bc70: constructor 0x1005e66e0 (cmd, template, bool)). */
G_FAMILY("template")
G_SPEC({"template", "template.delete", "CRemoveDivisionTemplateCommand", 0x30, BUILD_FIELDS, CTOR_NONE, 0, 0x24,
        "27CReferencedDivisionTemplate", 1, {{"template", 0x24, FK_REF, 0, 0x3142, 0}}, OBJ2_NONE, 0})
G_SPEC({"template", "template.obsolete", "CSetObsoleteDivisionTemplateCommand", 0x30, BUILD_FIELDS, CTOR_NONE, 0, 0x24,
        "27CReferencedDivisionTemplate", 2, {{"template", 0x24, FK_REF, 0, 0x3142, 0}, {"obsolete", 0x2c, FK_U8, 0, 0x306c, 0, 1}},
        OBJ2_NONE, 0})
