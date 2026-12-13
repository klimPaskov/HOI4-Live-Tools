/* seat G family `peace` (c10, 13 Dec 2026; 1.20.2.0 static analysis, W/c10/commands/COMMANDS.md group 8).
 * pass: CPassPeaceConferenceCommand 12566 (0x28): the player's tag +0x24 (0x30e6); the conference's Pass button
 *       (UI 0x101ea8b90, constructor 0x10136dfd0).
 * done: CDonePeaceConferenceCommand 13830 (0x28): the player's tag +0x24 (0x30e6); the conference's Done/exit button
 *       (UI 0x101ea9fc0, constructor 0x10136e370). Both: the object is the player's own CCountry. */
G_FAMILY("peace")
G_SPEC({"peace", "peace.pass", "CPassPeaceConferenceCommand", 0x28, BUILD_FIELDS, CTOR_NONE, 0, 0x24, "8CCountry", 1,
        {{"tag", 0x24, FK_TAG, 0, 0x30e6, 0}}, OBJ2_NONE, 0, AUTH_TAG_PTR, "8CCountry"})
/* NOT a row: the module scan leaves it off (conf 0x7: its slots/authorisation differ from Pass) -- see COMMANDS.md
   G_SPEC({"peace", "peace.done", "CDonePeaceConferenceCommand", 0x28, BUILD_FIELDS, CTOR_NONE, 0, 0x24, "8CCountry", 1,
        {{"tag", 0x24, FK_TAG, 0, 0x30e6, 0}}, OBJ2_NONE, 0, AUTH_TAG_PTR, "8CCountry"})
 */
