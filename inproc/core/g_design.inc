/* seat G family `design` (c10, 13 Dec 2026; 1.20.2.0 static analysis, W/c10/commands/COMMANDS.md group 5).
 * obsolete: CSetObsoleteEquipmentVariantCommand 13225 (0x30): the design +0x24 (0x2f4e), obsolete byte +0x2c (0x306c); the
 *           designer / production / equipment list's obsolete toggle (5 UI sites, constructor 0x1011db2c0 (cmd, variant,
 *           bool)). "Can do": the handle casts to CEquipmentVariant.
 * rename:   CRenameEquipmentVariantCommand 12398: the design +0x24 (0x2f4e), the name +0x30 (libc++ std::string, 0x1b);
 *           vals = the name's bytes (G_STR).
 * set_line: CSetProductionLineCommand 12142 (0x38): the production line +0x24 (0x2fb3), the design +0x2c (0x2f4e); the
 *           production view's design picker for an existing line (UI 0x102124630 -> constructor 0x1001f4b20 (cmd, line,
 *           variant)). objs = own lines, obj2 = the design (cast as the "can do" casts it). */
G_FAMILY("design")
G_SPEC({"design", "design.obsolete", "CSetObsoleteEquipmentVariantCommand", 0x30, BUILD_FIELDS, CTOR_NONE, 0, 0x24,
        "17CEquipmentVariant", 2, {{"design", 0x24, FK_REF, 0, 0x2f4e, 0}, {"obsolete", 0x2c, FK_U8, 0, 0x306c, 0, 1}},
        OBJ2_NONE, 0})
G_SPEC({"design", "design.rename", "CRenameEquipmentVariantCommand", 0x48, BUILD_FIELDS, CTOR_NONE, 0, 0x24,
        "17CEquipmentVariant", 2, {{"design", 0x24, FK_REF, 0, 0x2f4e, 0}, {"name", 0x30, FK_STR, 0, 0x1b, 0}}, OBJ2_NONE, 0})
G_STR("design.rename")
G_SPEC({"design", "design.set_line", "CSetProductionLineCommand", 0x38, BUILD_FIELDS, CTOR_NONE, 0, 0x24,
        "24CEquipmentProductionLine", 2, {{"line", 0x24, FK_REF, 0, 0x2fb3, 0}, {"design", 0x2c, FK_REF, 0, 0x2f4e, 0}},
        OBJ2_CAST, 0, AUTH_HANDLE, NULL, "17CEquipmentVariant", 0})
