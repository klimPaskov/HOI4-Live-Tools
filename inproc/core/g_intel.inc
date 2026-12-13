/* seat G family `intel` (c10, 13 Dec 2026; 1.20.2.0 static analysis, W/c10/commands/COMMANDS.md group 7).
 * agency_create:     CIntelligenceAgencyCreationCommand 15670 (0x28): the player's tag +0x24 (0x289a); the agency
 *                    button (UI 0x101e3f680, constructor 0x1008ea0c0). The object is the player's own CCountry.
 * recruit_operative: CRecruitOperativeCommand 19266: tag +0x24 (0x289a), the candidate operative +0x28 (0x3d13); the
 *                    recruit list (UI 0x1024c5970, constructor 0x1008ef650).
 * dismiss_operative: CDismissOperativeCommand 15637: the operative +0x24 (0x3d13), tag +0x2c (0x283e) (UI 0x101e7d590,
 *                    constructor 0x1008e9730). "Can do": the handle casts to COperativeLeader.
 * recruit_scientist: CRecruitScientistCommand 17327 (0x30): the character +0x24 (0x4005), tag +0x2c (0x289a); the
 *                    special projects' scientist list (UI 0x1016db880, 0x1017081d0, constructor 0x10169c840). */
G_FAMILY("intel")
G_SPEC({"intel", "intel.agency_create", "CIntelligenceAgencyCreationCommand", 0x28, BUILD_FIELDS, CTOR_NONE, 0, 0x24, "8CCountry", 1,
        {{"tag", 0x24, FK_TAG, 0, 0x289a, 0}}, OBJ2_NONE, 0, AUTH_TAG_PTR, "8CCountry"})
/* NOT a row: the module scan leaves it off on 1.20.2 and 1.20.3 (conf 0x4f: its authorisation is not the
 * generic tag shape: it also checks the candidate's owner) -- see COMMANDS.md
   G_SPEC({"intel", "intel.recruit_operative", "CRecruitOperativeCommand", 0x30, BUILD_FIELDS, CTOR_NONE, 0, 0x24, "16COperativeLeader", 2,
        {{"operative", 0x28, FK_REF, 0, 0x3d13, 0}, {"tag", 0x24, FK_TAG, 0, 0x289a, 0}}, OBJ2_NONE, 0, AUTH_TAG, "16COperativeLeader"})
 */
G_SPEC({"intel", "intel.dismiss_operative", "CDismissOperativeCommand", 0x30, BUILD_FIELDS, CTOR_NONE, 0, 0x24, "16COperativeLeader", 2,
        {{"operative", 0x24, FK_REF, 0, 0x3d13, 0}, {"tag", 0x2c, FK_TAG, 0, 0x283e, 0}}, OBJ2_NONE, 0})
/* NOT a row: the module scan leaves it off on 1.20.2 and 1.20.3 (conf 0x4f: its authorisation is not the
 * generic tag shape: it also checks the candidate's owner) -- see COMMANDS.md
   G_SPEC({"intel", "intel.recruit_scientist", "CRecruitScientistCommand", 0x30, BUILD_FIELDS, CTOR_NONE, 0, 0x2c, "10CCharacter", 2,
        {{"scientist", 0x24, FK_REF, 0, 0x4005, 0}, {"tag", 0x2c, FK_TAG, 0, 0x289a, 0}}, OBJ2_NONE, 0, AUTH_TAG, "10CCharacter"})
 */
