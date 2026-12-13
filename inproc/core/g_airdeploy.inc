/* family `air_deploy` (1.20.2.0 static analysis).
 * air.deploy: CDeployAirWingCommand 13091 (0xa8): tag +0x24 (0x289a), source tag +0x28 (0x3aba: 0 = the own
 * stockpile), the air base handle +0x2c (0x2fd9), the equipment amounts +0x38..+0x78 (0x2f4e), the existing wing +0x88
 * (NULL: a new wing), the byte +0xa0 (0x4bd7; the deploy window's flag, 1 when the window opens). The air base's deploy
 * window (UI 0x101c38a80): one command per entry: constructor thunk 0x100203f70 (cmd, &tag, &source, base, NULL, entry,
 * target or NULL, entry byte, NULL), Post. The entry is an equipment amounts container the window fills with its own
 * add (0x1011eae20: container, design, planes x 1e5). "Can do": the sum is not zero, the tag, the base (a CAirBase), the
 * design's sub-unit, the planes per wing cap. Read-back: the air read (a new wing at the base, the stockpile down). */
G_FAMILY("air_deploy")
G_SPEC({"air_deploy", "air.deploy", "CDeployAirWingCommand", 0xa8, BUILD_CTOR, GCTOR_AIR_DEPLOY, 0, 0x24, "8CAirBase", 2,
        {{"tag", 0x24, FK_TAG, 0, 0x289a, 0}, {"base", 0x2c, FK_REF, 0, 0x2fd9, 0}}, OBJ2_NONE, 0, AUTH_TAG_PTR, "8CAirBase"})
G_RANGE("air.deploy", 1, 1, 1000) /* planes: the window moves at most one wing's cap; the game's own check caps it */
