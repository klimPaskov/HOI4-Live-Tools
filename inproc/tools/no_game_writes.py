#!/usr/bin/env python3
"""Review 1210 S2-5 (coordinator 9, 10 Dec): the module stores into game memory in exactly one place.

The module reads the game through integer addresses (uint64_t) and turns one into a pointer only with a
`(uintptr_t)` cast. A store through such a cast (assignment, compound assignment, memcpy/memset/memmove/strcpy into
it, or a member store through it) is a store into game memory. Exactly one is allowed: the line marked
GAME_UI_WRITE_EXCEPTION (the event window's gate byte, docs/dev/BRIDGE_WRITE_EXCEPTION.md). Objects the module builds
itself (commands, actions, stack and heap buffers) are char/void pointers and never pass through (uintptr_t) on the
left of a store. Usage: no_game_writes.py SRC_DIR... ; exit 1 on any other store or a missing/duplicated exception."""
import re
import sys
from pathlib import Path

ASSIGN = re.compile(r"\(uintptr_t\)[^;=]*?(\)|\])\s*(->\s*\w+\s*)?([-+*/|&^]|<<|>>)?=(?!=)")
COPY = re.compile(r"\b(memcpy|memset|memmove|strcpy|strncpy|snprintf)\s*\(\s*\(?[^,]*\(uintptr_t\)")


def stores(text):
    for n, line in enumerate(text.splitlines(), 1):
        code = re.sub(r"/\*.*?\*/|//.*$", "", line)
        for stmt in code.split(";"):
            s = stmt.strip()
            if not s or s.startswith(("if", "for", "while", "return", "#")) and "=" not in s:
                continue
            lhs_store = False
            m = ASSIGN.search(s)
            if m and s.lstrip().startswith("*") or (m and "->" in (m.group(2) or "")):
                lhs_store = True
            if lhs_store or COPY.search(s):
                yield n, line.strip()


def main(dirs):
    found = []
    for d in dirs:
        for p in sorted(Path(d).glob("*.c")):
            for n, line in stores(p.read_text()):
                found.append((f"{p}:{n}", line))
    allowed = [f for f in found if "GAME_UI_WRITE_EXCEPTION" in f[1]]
    other = [f for f in found if "GAME_UI_WRITE_EXCEPTION" not in f[1]]
    for where, line in other:
        print(f"FAIL store into game memory: {where}: {line}")
    if len(allowed) != 1:
        print(f"FAIL expected exactly one GAME_UI_WRITE_EXCEPTION store, found {len(allowed)}")
    ok = not other and len(allowed) == 1
    print("NO-GAME-WRITES ALL PASS" if ok else "NO-GAME-WRITES FAILED")
    return 0 if ok else 1


def selftest():
    bad = [
        "*(int32_t *)(uintptr_t)(obj + 0x10) = 5;",
        "*(volatile uint8_t *)(uintptr_t)(w + off) |= 1;",
        "memcpy((void *)(uintptr_t)(addr + 8), &v, 4);",
        "((struct x *)(uintptr_t)p)->field = 3;",
    ]
    good = [
        "*(int32_t *)(cmd + f->off) = n;",
        "if (*(int32_t *)(uintptr_t)(a) == 3) x = 1;",
        "memcpy(&v, (const void *)(uintptr_t)a, 4);",
        "uint64_t z = (uint64_t)(uintptr_t)p;",
    ]
    ok = all(list(stores(s)) for s in bad) and not any(list(stores(s)) for s in good)
    print("NO-GAME-WRITES SELFTEST " + ("PASS" if ok else "FAIL"))
    return ok


if __name__ == "__main__":
    if not selftest():
        sys.exit(1)
    sys.exit(main(sys.argv[1:] or ["macos", "core"]))
