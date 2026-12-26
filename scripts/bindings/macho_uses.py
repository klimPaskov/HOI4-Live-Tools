"""x86-64 Mach-O anchors for builds that inline event, TLS and casualty checks."""
import re
import struct


class MachOUses:
    def a_define_argument(self, a):
        # Lua reader: lea rsi, [name]; lea rdx, [destination]; lea rdi, [result]; call.
        # Both failure diagnostics must belong to that same function.
        out = set()
        for name in self.ix.string_addrs(a["text"], whole=False):
            for site in self.ix.rip_refs_to(name):
                fn = self.ix.function_containing(site)
                code = self.img.read(site - 3, 23)
                if not fn or not code or not re.fullmatch(
                        rb'\x48\x8d\x35....\x48\x8d\x15....\x48\x8d\x7d.\xe8....', code, re.S):
                    continue
                if all(self.p_references_string_contains({"text": s}, fn) for s in a["errors"]):
                    out.add(site + 11 + struct.unpack_from("<i", code, 10)[0])
        return sorted(out)

    def a_shared_globals(self, a):
        # Reference proximity by itself can select an unrelated loading status.
        sets = []
        for text in a["texts"]:
            targets = set()
            for sa in self.ix.string_addrs(text, whole=False):
                for site in self.ix.rip_refs_to(sa):
                    fn = self.ix.function_containing(site)
                    if fn:
                        targets.update(t for s, t in self.ix.rip_targets_in(fn)
                                       if abs(s - site) <= a["distance"] and self._target_ok(t, False, a))
            sets.append(targets)
        return sorted(set.intersection(*sets))

    def a_inline_tlv(self, a):
        # Both sites call the descriptor and compare *rax with zero. Return the
        # standalone accessor of that very descriptor (never the descriptor itself).
        descriptors = []
        for ident in a["functions"]:
            refs = {t for s, t in self.ix.rip_targets_in(self.dep(ident))
                    if self.img.read(s - 3, 3) == b'\x48\x8d\x3d'
                    and self.img.read(s + 4, 5) == b'\xff\x17\x83\x38\x00'
                    and self.p_in_section({"section": "__thread_vars"}, t)}
            if len(refs) != 1:
                return []
            descriptors.append(refs.pop())
        if len(set(descriptors)) != 1:
            return []
        return [s - 7 for s in self.ix.rip_refs_to(descriptors[0])
                if self.img.read(s - 7, 7) == b'\x55\x48\x89\xe5\x48\x8d\x3d'
                and self.img.read(s + 4, 4) == b'\xff\x17\x5d\xc3']

    def a_casualty_loop(self, a):
        # Both trigger overrides inline sum(combat) + max(extra). Find the
        # standalone two-call copy by its war-type check, getter pair and reduction.
        common = set(self.a_common_callee(a))
        out = set()
        for combat in common:
            if not self._filter(combat, {"function_start": True, "max_size": 512}):
                continue
            for fn in self.ix.callers_of(combat):
                if self.ix.function_end(fn) - fn > 512:
                    continue
                sites = self.ix.call_sites_in(fn)
                if len(sites) != 2 or sites[0][1] != combat or sites[1][1] not in common - {combat}:
                    continue
                if (b'\x41\x81\x7f\x08\x0a\x38\x00\x00' in self.img.read(fn, sites[0][0] - fn)
                        and self.img.read(sites[1][0] + 5, 20) ==
                        bytes.fromhex("48 8b 75 c8 4c 03 75 d0 48 39 c6 48 0f 4e f0 eb a4 49 01 f6")):
                    out.add(fn)
        return sorted(out)

    def a_option_trigger(self, a):
        # The window checks the optional flag before calling the embedded trigger.
        # Independently require the AI to call the same trigger with the same offset.
        layout, fire = map(self.dep, a["functions"])
        out = set()
        for site, target, _ in self.ix.call_sites_in(layout):
            b = self.img.read(site - 42, 49)
            if not b or not re.fullmatch(
                    rb'\x80\xbf....\x00\x74\x13\x0f\xb6\x87....\x48\x8b\x4d.\x3a\x81....'
                    rb'\x75.\x48\x81\xc7....\x48\x8b\xb5....\xe8....\x84\xc0', b, re.S):
                continue
            for other, callee, _ in self.ix.call_sites_in(fire):
                if callee == target and self.img.read(other - 7, 4) == b[31:35] and self.img.read(other + 5, 2) == b'\x84\xc0':
                    out.add(target)
        return sorted(out)

    def a_inline_close(self, a):
        fn = self.dep(a["function"])
        if self._filter(fn, {"references_typeinfos": ["16CGraphicalObject", "20CFrameAnimatedSprite"]}):
            return [fn]
        return []
