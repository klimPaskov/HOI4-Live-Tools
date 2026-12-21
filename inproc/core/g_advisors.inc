/* family `advisors` (1.20.2.0 static analysis; every fact below is the stage-2 scan's own, per build).
 * The officer corps / politics view's appoint button (CCountryArmyOfficerCorpViewExtensions::AppointAdvisors, its item
 * lambda): an empty slot posts AddAdvisor(character, the role's slot key) at once; an occupied one posts
 * ReplaceAdvisor(old, new, slot key) behind the replace popup. The view takes the slot key from the role (the CAdvisor's
 * own slot string); so does the request (vals = that key's bytes, G_STR).
 * add:     CAddAdvisorCommand (0x48): the character's handle +0x24 (0x4c16), the slot key +0x30 (libc++ std::string,
 *          0x3442). Auth: the character resolves (typed resolver to CCharacter) and the sender controls its owner. "Can
 *          do" (vtable +0x50): the character has the role of that slot key and the country's own CanHire(role, check
 *          costs, not replacing) says yes: political power and command power, the role's allowed trigger, the role among
 *          the country's advisors and not hired, a free slot of that key.
 * replace: CReplaceAdvisorCommand (0x50): old +0x24 (0x4c6d), new +0x2c (0x4c6e), the slot key +0x38 (0x3442). Auth:
 *          the sender controls both characters' owners. "Can do": both roles of the slot key, the old one removable
 *          (dismissal cost), then CanHire(new, replacing). objs = the hired character(s), obj2 = the new one.
 * A check (flag 2) runs the "can do" and posts nothing: the whole candidate list in one batch. */
G_FAMILY("advisors")
G_SPEC({"advisors", "advisors.add", "CAddAdvisorCommand", 0x48, BUILD_FIELDS, CTOR_NONE, 0, 0x24, "10CCharacter", 2,
        {{"character", 0x24, FK_REF, 0, 0x4c16, 0}, {"slot", 0x30, FK_STR, 0, 0x3442, 0}}, OBJ2_NONE, 0})
G_STR("advisors.add")
G_SPEC({"advisors", "advisors.replace", "CReplaceAdvisorCommand", 0x50, BUILD_FIELDS, CTOR_NONE, 0, 0x24, "10CCharacter", 3,
        {{"old", 0x24, FK_REF, 0, 0x4c6d, 0}, {"new", 0x2c, FK_REF, 0, 0x4c6e, 0}, {"slot", 0x38, FK_STR, 0, 0x3442, 0}},
        OBJ2_CAST, 0, AUTH_HANDLE, NULL, "10CCharacter", 0})
G_STR("advisors.replace")
