"""Recognise command registration and inlined authorisation on x86-64 Mach-O."""
import re
import struct


def _rel(buf, base, end):
    return base + end + struct.unpack_from("<i", buf, end - 4)[0]


def factories(r, name):
    """The class guard explicitly guards the assignment of Create to the registry."""
    guards = r.ix.symbols().get("__ZGVN14CCommandHelperI%sE15_InternalDetailE" % name, [])
    out = []
    for guard in guards:
        for slot in r.ix.pointers_to(guard):
            for f in r.ix.functions_referencing(slot):
                buf = r.ix.function_bytes(f)
                if (buf.startswith(bytes.fromhex("554889e5488b05"))
                        and buf[11:21] == bytes.fromhex("80380074025dc3488d0d")
                        and buf[25:28] == bytes.fromhex("48890d")
                        and buf[32:37] == bytes.fromhex("c600015dc3")
                        and _rel(buf, f, 11) == slot and r.img.is_data(_rel(buf, f, 32))):
                    out.append(_rel(buf, f, 25))
    return out


def _loads(buf):
    """Follow mov rax,[rax+d] up to the final mov reg32,[rax+d]."""
    path = []
    while buf.startswith((b"\x48\x8b\x40", b"\x48\x8b\x80")):
        size = 1 if buf[2] == 0x40 else 4
        if len(buf) < 3 + size:
            return [], None, buf
        path.append(int.from_bytes(buf[3:3+size], "little", signed=True))
        buf = buf[3+size:]
        if buf.startswith(b"\x48\x85\xc0\x74"):
            buf = buf[5:]
    m = re.match(rb"(\x44?)\x8b([\x40\x58\x60\x70\x80\x98\xa0\xb0])", buf)
    if not m:
        return [], None, buf
    reg = (m[2][0] >> 3 & 7) + (8 if m[1] else 0)
    size = 1 if m[2][0] < 128 else 4
    buf = buf[m.end():]
    if len(buf) < size:
        return [], None, buf
    path.append(int.from_bytes(buf[:size], "little", signed=True))
    return path, reg, buf[size:]


def _owner(buf):
    if len(buf) < 5 or not buf.startswith(b"\x48\x85\xc0\x74"):
        return
    path, reg, tail = _loads(buf[5:])
    if not path:
        return
    fallback = []
    # Air wings use the direct tag when positive and otherwise follow a
    # pointer chain. Both branches must feed the very same owner argument.
    if tail.startswith(b"\x45\x85"):
        if (len(tail) < 5 or reg < 8 or tail[2:4] != bytes([0xc0 + (reg % 8) * 9, 0x7f])
                or len(buf) - len(tail) + tail[4] != buf[4]):
            return
        fallback, other, tail = _loads(tail[5:])
        if not fallback or other != reg:
            return
    store = (b"\x44" if reg >= 8 else b"") + bytes([0x89, 0x45 + (reg % 8) * 8])
    if reg == 0:
        if not tail.startswith(bytes.fromhex("eb0231c0")):
            return
        tail = tail[4:]
    pos = 5 + buf[4] + (2 if reg == 0 else 0)
    pad = pos - (len(buf) - len(tail))
    if pad < 0 or not buf.startswith(store, pos) or pos + len(store) >= len(buf):
        return
    if pad and not re.fullmatch(rb"\x66*\x2e?\x0f\x1f(?:\x84|\x80)\0{4,5}", tail[:pad]):
        return
    if b"\x48\x8d\x75" + buf[pos+len(store):pos+len(store)+1] not in buf[pos:]:
        return
    return path, fallback


def _cast(r, site, prev, target):
    """lookup(handle) -> nonnull -> dynamic_cast(rax, source, target, hint)."""
    buf = r.img.read(prev + 5, site - prev - 5)
    if len(buf) < 5 or not buf.startswith(b"\x48\x85\xc0\x74"):
        return
    p = buf.find(b"\x48\x8d\x35")
    if p < 5 or len(buf) < p + 14 or buf[p+7:p+10] != b"\x48\x8d\x15":
        return
    if (_rel(buf, prev + 5, p + 7) not in r.typeinfos("16CReferenceObject")
            or _rel(buf, prev + 5, p + 14) not in r.typeinfos(target)):
        return
    args = buf[5:p] + buf[p+14:]
    args = re.sub(rb"^(?:\x45\x31[\xe4\xf6]|\x31\xdb)", b"", args)
    if args == bytes.fromhex("4889c731c9"):
        return 0
    if re.fullmatch(rb"\xb9....\x48\x89\xc7", args, re.S):
        return struct.unpack_from("<i", args, 1)[0]


def inline_auth(r, f, target):
    calls = [(s, t) for s, t, k in r.ix.call_sites_in(f) if k == "call"]
    proofs, sizes = [], []
    for j in range(len(calls)-1):
        site, lookup = calls[j]
        end, controls = calls[j+1]
        if (lookup not in r.ix.fn_set or controls not in r.ix.fn_set or not 5 < end - site <= 96
                or not r.ix.function_bytes(lookup).startswith(bytes.fromhex("554889e58b07483d"))):
            continue
        if target:
            if j < 3 or calls[j-3][1] != lookup or calls[j-2][1] != lookup:
                continue
            cast, stub = calls[j-1]
            if r.img.stub_names.get(stub) != "___dynamic_cast" or not r.img.read(cast+5, 4) == bytes.fromhex("4885c074"):
                continue
            hint = _cast(r, cast, calls[j-2][0], target)
            if hint is None:
                continue
        else:
            if len(calls) != 2 or r.img.read(site-4, 3) != bytes.fromhex("498d7e"):
                continue
            hint = 0
        owner = _owner(r.img.read(site+5, end-site-5))
        if not owner or not r.p_references_string_contains({"text": " controls "}, controls):
            continue
        sizes.append(end - site - 5)
        proofs.append(dict(lookup=hex(lookup), controls=hex(controls), target=target, hint=hint,
                           owner=owner[0], fallback=owner[1]))
    if proofs and all(p == proofs[0] for p in proofs):
        return dict(proofs[0], owner_bytes=max(sizes))

# A command constructor initializes the common header on *its first argument*,
# then writes the exact class address point to [rdi]. Overloads of the same
# class are distinguished by how they preserve or consume the payload arguments.
_HEADER = bytes.fromhex("c6470800c7470cffffffff48c747100000000066c74718ffff48c7471a0000000066c747220000")
_ARGS = {
    "air.enable_mission": "4989cf4889fb488975d048894dd8",  # both wing and region pointers
    "airwing.attach": "4989f64889fb",
    "airwing.detach": "4154534883ec104889fb",
    "airwing.disband": "4154534883ec104889fb",
    "holds.area_defense": "4589c74189ce4189d54989f44889fb",  # ecx is scalar
    "units.army_group_new": "4883ec184989f64889fb",
    "units.new_army": "4989cc4989d64989f74889fb",
}


def _command(r, f, vt, op):
    data = r.ix.function_bytes(f)
    at = data.find(_HEADER, 0, 96)
    if at < 0 or not data[:at].endswith(bytes.fromhex(_ARGS.get(op, ""))):
        return False
    i = at + len(_HEADER)
    if len(data) < i + 10 or _rel(data, f, i + 7) != vt:
        return False
    if data[i:i+3] + data[i+7:i+10] not in (
            bytes.fromhex("488d05488907"), bytes.fromhex("4c8d154c8917"), bytes.fromhex("4c8d354c8937")):
        return False
    if op == "air.set_mission":
        return bytes.fromhex("895740884f4466c747450000") in data[i:i+48]
    return True


_TAGS = bytes.fromhex("8b068947108b068947148b028947188b0289471c")
_DATES = {"ecx": "894f20894f24", "r8d": "4489472044894724", "r9d": "44894f2044894f24"}


def _action(r, f, vt, op):
    data = r.ix.function_bytes(f)
    if len(data) > 1024:
        return
    stores = [p + 4 - f for p, t in r.ix.rip_targets_in(f) if t == vt and
              r.img.read(p+4, 3) in (b"\x48\x89\x03", b"\x49\x89\x0e")]
    if len(stores) != 1:
        return
    # Match SetType by the store of its second argument and its use after the vptr.
    types = []
    for site, dest, kind in r.ix.call_sites_in(f):
        if site < f + stores[0] or dest not in r.ix.fn_set:
            continue
        if not r.ix.function_bytes(dest).startswith(bytes.fromhex("554889e5415741564154534883ec104189f64889fb897708")):
            continue
        m = re.search(rb"(?:\x48\x89\xdf|\x4c\x89\xf7)\xbe(....)", data[stores[0]:site-f], re.S)
        if m:
            types.append((struct.unpack("<I", m[1])[0], dest))
    if len(types) != 1 or not 0 < types[0][0] <= 65535:
        return
    base = re.search(rb"\xc7\x04\x24\x01\0\0\0\x45\x31\xc0\x41\xb9\xff{4}\xe8....", data[:64], re.S)
    code = data
    if base:
        code = r.ix.function_bytes(_rel(data, f, base.end())) or b""
    date = next((reg for reg, sig in _DATES.items() if _TAGS + bytes.fromhex(sig) in code[:128]), None)
    if not date:
        # Some actions now export only a default constructor. It must build
        # two zero tags and initialize both dates. Never advertise the old ABI.
        if (data[:64].count(bytes.fromhex("31f6e8")) != 2 or
                bytes.fromhex("894310894314") not in data[:100] or
                bytes.fromhex("89431889431c") not in data[:100] or
                bytes.fromhex("48894320") not in data[:110]):
            return
        date = "default"
    if op == "diplomacy2.call_ally" and bytes.fromhex("488b4348418b0e") not in data:
        return
    return dict(date=date, type_id=types[0][0], set_type=hex(types[0][1]))


def constructor(r, anchor, op):
    vt = r.dep(anchor["target"])
    refs = r.a_referrers({k: v for k, v in anchor.items() if k != "pick"})
    if anchor["target"].startswith("vt.action."):
        actions = {f: _action(r, f, vt, op) for f in refs}
        usable = {f: x for f, x in actions.items() if x and x["date"] != "default"}
        if not usable:
            usable = {f: x for f, x in actions.items() if x}
        return usable
    op = {"airwing.region": "air.enable_mission"}.get(op, op)
    hits = {f: {} for f in refs if _command(r, f, vt, op)}
    if op == "airwing.merge" and len(hits) == 2:
        # ABI aliases: require byte identity after replacing relative
        # operands with their absolute targets, including both direct calls.
        def canonical(f):
            data = bytearray(r.ix.function_bytes(f))
            for p, target in r.ix.rip_targets_in(f):
                data[p-f:p-f+4] = struct.pack("<I", target - r.img.base)
            for s, target, _ in r.ix.call_sites_in(f):
                data[s-f+1:s-f+5] = struct.pack("<I", target - r.img.base)
            return bytes(data)
        if len({canonical(f) for f in hits}) == 1:
            return {min(hits): {}}
    return hits


def command_anchor(r, b, results):
    """Only for the verified compiler variant. Other builds keep their original anchors."""
    if getattr(r.img, "sha", None) != "d4d12111890aa79b311fbfbe1a3ce2a97bf3e801a352edf69e5d0f57393ab0a0":
        return
    op, suffix = b["id"][4:].rsplit(".", 1)
    if suffix == "factory":
        name = b["anchors"][0]["name"].split("HelperI")[1].split("E18CommandRegistrator")[0]
        candidates = factories(r, name)
        if candidates:
            return candidates, "class guard -> factory registry store", {}
    if suffix == "ctor":
        hits = constructor(r, b["anchors"][0], op)
        meta = {}
        if len(hits) == 1 and next(iter(hits.values())):
            info = next(iter(hits.values()))
            meta = {"action": info, "contract": "action_default" if info["date"] == "default" else "action_raw_date"}
        return list(hits), "constructor arguments and vptr store", meta
    if suffix in ("resolver", "owner"):
        auth = r.dep(b["anchors"][0]["function"])
        if suffix == "resolver":
            target = next((p["name"] for p in b["pins"] if p["kind"] == "references_typeinfo"
                           and p["name"] != "16CReferenceObject"), "")
            info = inline_auth(r, auth, target)
        else:
            resolver = results[b["anchors"][0]["after"]]
            info = resolver.get("inline") if resolver.get("value") == hex(auth) else None
        if not info:
            return [], "no complete inline authorization path", {}
        return [auth], "inline lookup, checked owner load and sender control", {
            "inline": info, "contract": "inline_auth_" + suffix}
