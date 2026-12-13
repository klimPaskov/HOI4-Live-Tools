/* seat G family `plan` (c10, 13 Dec 2026; 1.20.2.0 AA9181B3 static analysis, anchors in W/c10/commands/COMMANDS.md).
 * The battle plan bar and the unit card, each the UI's own post of the same command (new, constructor, CSession::Post):
 * mode:         CSetOrderGroupExecutionTypeCommand 13992 (0x30): group +0x24 (0x3f), execution type +0x2c (0xe1);
 *               the bar's three buttons (careful 0, balanced 1, rush 2; UI 0x1020074e0 refuses > 2, the command does not
 *               check it). "Can do": the group resolves to a COrdersGroup. Execution: group +0x19c = type, and each
 *               child group of an army group.
 * clear:        COrderDeleteAllCommand 13297 (0x30): group +0x24 (0x3f); the bar's delete (UI 0x10200eea0, the plan
 *               editor 0x102147590). Execution: every order of the group is removed (orders list +0x50/+0x5c first).
 * motorization: CSetOrderGroupMotorizationCommand 13571 (0x30): group +0x24 (0x3f), the level byte +0x2c (0x4de7; the
 *               factory leaves it unwritten); the card's button cycles 0 -> 1 -> 2 -> 0 (UI 0x101fb9db0: (old + 1) % 3).
 *               Execution: group +0x38 = level, and each child group.
 * halt:         CCancelMovementCommand 10415 (0x48): the divisions +0x28 / count +0x34 (0x28a3), byte +0x40 (0x368f) the
 *               UI leaves 0 (UI 0x101fbfd30 -> constructor 0x100b33a10 (cmd, const CPdxArray<CUnit *> *)); ONE command for
 *               the selection. Execution: per division the game's own "can cancel" then cancel. */
G_FAMILY("plan")
G_SPEC({"plan", "plan.mode", "CSetOrderGroupExecutionTypeCommand", 0x30, BUILD_FIELDS, CTOR_NONE, 0, 0x24, "12COrdersGroup", 2,
        {{"group", 0x24, FK_REF, 0, 0x3f, 0}, {"mode", 0x2c, FK_I32, 0, 0xe1, 0, 1}}, OBJ2_NONE, 0})
G_RANGE("plan.mode", 1, 0, 2)
G_SPEC({"plan", "plan.clear", "COrderDeleteAllCommand", 0x30, BUILD_FIELDS, CTOR_NONE, 0, 0x24, "12COrdersGroup", 1,
        {{"group", 0x24, FK_REF, 0, 0x3f, 0}}, OBJ2_NONE, 0})
G_SPEC({"plan", "plan.motorization", "CSetOrderGroupMotorizationCommand", 0x30, BUILD_FIELDS, CTOR_NONE, 0, 0x24, "12COrdersGroup", 2,
        {{"group", 0x24, FK_REF, 0, 0x3f, 0}, {"level", 0x2c, FK_U8, 0, 0x4de7, 0, 1, -1}}, OBJ2_NONE, 0})
G_RANGE("plan.motorization", 1, 0, 2)
G_SPEC({"plan", "plan.halt", "CCancelMovementCommand", 0x48, BUILD_FIELDS, CTOR_NONE, 1, 0x28, "5CUnit", 2,
        {{"units", 0x28, FK_REF_ARRAY, 0x34, 0x28a3, 0}, {"reset", 0x40, FK_U8, 0, 0x368f, 0, 0, 1}}, OBJ2_NONE, 1})
G_READ("plan.mode", 0x2c)          /* COrdersGroup +0x19c on 1.20.2 and 1.20.3 */
G_READ("plan.motorization", 0x2c)  /* COrdersGroup +0x38 on 1.20.2 and 1.20.3 */
