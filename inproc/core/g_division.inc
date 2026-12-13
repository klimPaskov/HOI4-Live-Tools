/* seat G family `division` (c10, 13 Dec 2026; 1.20.2.0 static analysis).
 * disband: CDeleteUnitCommand 12448 (0x38): the division +0x24 (0x28a3), the "check the owner may disband" byte +0x2c
 *          (0x29ca) the disband dialog sets 1, the player's tag +0x30 (0x289a). UI 0x102499070 -> constructor
 *          0x100b35890 (cmd, const tag *, CUnit *, 1), one command per division. "Can do": the division resolves (cast
 *          hint 0x10) and, with the byte set, the division's own virtual +0x1d8 (tag) agrees. */
G_FAMILY("division")
G_SPEC({"division", "division.disband", "CDeleteUnitCommand", 0x38, BUILD_FIELDS, CTOR_NONE, 0, 0x24, "5CUnit", 3,
        {{"unit", 0x24, FK_REF, 0, 0x28a3, 0}, {"check", 0x2c, FK_U8, 0, 0x29ca, 0, 1}, {"tag", 0x30, FK_TAG, 0, 0x289a, 0}},
        OBJ2_NONE, 0})
G_RANGE("division.disband", 1, 1, 1)
