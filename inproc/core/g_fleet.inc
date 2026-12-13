/* seat G family `fleet` (c10, 13 Dec 2026; 1.20.2.0 static analysis, W/c10/commands/COMMANDS.md group 3).
 * navy.new_fleet: CCreateFleetCommand 15158 (0x88): tag +0x24 (0x289a; the first task force's owner), the naval base
 * handle +0x28 (0x35d1; the constructor takes it from the task forces' base), task force handles +0x30 (count +0x3c,
 * 0x3b35), flags +0x64 (bit 8: a new fleet). The navy view's "new fleet from the selected task forces" (UI 0x1021f9700):
 * constructor 0x100881d20 (cmd, CPdxArray<CTaskForce *> *, 0), then 0x100883cf0 (flags |= 8), "can do", Post. ONE
 * command for the selection. Auth: controls(cmd + 0x24) then the base and each task force's owner. */
G_FAMILY("fleet")
G_SPEC({"fleet", "navy.new_fleet", "CCreateFleetCommand", 0x88, BUILD_CTOR, GCTOR_FLEET, 0, 0x24, "10CTaskForce", 2,
        {{"tag", 0x24, FK_TAG, 0, 0x289a, 0}, {"task_forces", 0x30, FK_REF_ARRAY, 0x3c, 0x3b35, 0}}, OBJ2_NONE, 1, AUTH_TAG_PTR,
        "10CTaskForce"})
