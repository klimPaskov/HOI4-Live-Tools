"""All-country economy rows from plain-text saves, for TESTING sessions (mod testing and balancing).

A plain-text autosave (``save_as_binary`` off) holds every country's production lines and every state's buildings.
``parse_save(path)`` streams one save once (about 6 s for 90 MB) and returns one row per country; ``SaveEconomy``
keeps those rows (a few hundred bytes per country and month) in a JSON-lines file and ``ingest`` deletes the save
after its rows are written, so a ten-year test run costs megabytes, never the 90 MB per save.

Series, per country and month (``month`` = first day of the save's month, ``YYYY.MM.01``):

  exact (plain fields of the save)
    fac.mil / fac.nav          active factories on military / naval lines
    fac.mil.req / fac.nav.req  requested factories on those lines
    fac.mil.eff / fac.nav.eff  efficiency-weighted factories: the efficiencies (as fractions) of the first
                               ``active_factories`` slots of each line, summed
    fac.civ / fac.arms / fac.dock   civilian factories (industrial_complex), military factories (arms_factory)
                                    and dockyards: building levels of the states the country owns
    lines.mil / lines.nav      number of lines
  estimate, uncalibrated (marked so in ``kind``)
    ic.mil / ic.nav            fac.*.eff x the game's powered factory speed (``common/defines``), country output
                               modifiers ignored. Present only when ``game_dir`` is given. Not compared with the
                               live own-country read yet (one day with a save and the live read side by side).

Per line, the equipment it makes comes from the save's ``equipments`` id table (``lines`` list of the row).
A save shows hidden information, so ``ingest`` refuses a campaign (fair or meta) session."""

import json
import os
import re

from . import gamehour

CAMPAIGN_MODES = ("fair", "meta", "campaign")
SERIES = ("fac.mil", "fac.nav", "fac.mil.req", "fac.nav.req", "fac.mil.eff", "fac.nav.eff",
          "fac.civ", "fac.arms", "fac.dock", "lines.mil", "lines.nav")
ESTIMATES = ("ic.mil", "ic.nav")
_BUILDINGS = {"industrial_complex": "civ", "arms_factory": "arms", "dockyard": "dock"}
_ID_RE = re.compile(r"id=(\d+)")


class SaveError(ValueError):
    pass


def factory_speeds(game_dir):
    """The powered factory speeds of the game's own defines: {"mil": 4.5, "nav": 2.5} or None when unreadable."""
    path = os.path.join(game_dir or "", "common", "defines", "00_defines.lua")
    try:
        with open(path, "r", encoding="utf-8", errors="replace") as f:
            text = f.read()
    except OSError:
        return None
    out = {}
    for key, name in (("mil", "POWERED_FACTORY_SPEED_MIL"), ("nav", "POWERED_FACTORY_SPEED_NAV")):
        m = re.search(r"\b%s\s*=\s*([0-9.]+)" % name, text)
        if not m:
            return None
        out[key] = float(m.group(1))
    return out


def _head(path):
    with open(path, "rb") as f:
        return f.read(256)


def parse_save(path, game_dir=None):
    """-> {"hour": game hour, "date": "Y.M.D.H", "countries": {TAG: row}} from one plain-text save."""
    head = _head(path)
    if head.startswith(b"PK") or head.startswith(b"HOI4bin"):
        raise SaveError("save is binary or compressed; turn save_as_binary off for the testing session")
    if not head.startswith(b"HOI4txt"):
        raise SaveError("not a plain-text HOI4 save")
    speeds = factory_speeds(game_dir) if game_dir else None
    depth, date, section = 0, None, None
    equip_names, equip_cur = {}, None
    countries, tag, cur, line = {}, None, None, None
    state_owner, state_cur, seen = {}, None, set()
    bld, bld_depth = None, None
    prev_eff = False
    with open(path, "r", encoding="utf-8", errors="replace") as f:
        for raw in f:
            s = raw.strip()
            o, c = s.count("{"), s.count("}")
            if depth == 0:
                if s.startswith("date=") and date is None:
                    date = s[5:].strip('"')
                elif s.endswith("={"):
                    section = s[:-2]
            elif section == "equipments":
                if depth == 1 and s.endswith("={"):
                    equip_cur = s[:-2]
                elif depth == 2 and equip_cur and s.startswith("id={"):
                    m = _ID_RE.search(s)
                    if m:
                        equip_names[int(m.group(1))] = equip_cur
            elif section == "states":
                if depth == 1 and s.endswith("={"):
                    state_cur = {"owner": None, "civ": 0, "arms": 0, "dock": 0}
                    seen = set()
                elif state_cur is not None:
                    if depth == 2 and s.startswith("owner="):
                        state_cur["owner"] = s[6:].strip('"')
                    elif depth == 2 and s == "buildings={":
                        bld = True
                    elif bld and depth == 3 and s.endswith("={"):
                        bld_depth = _BUILDINGS.get(s[:-2])
                    elif bld and bld_depth and depth == 4 and s.startswith("level=") and bld_depth not in seen:
                        try:
                            state_cur[bld_depth] += int(float(s[6:]))
                            seen.add(bld_depth)
                        except ValueError:
                            pass
            elif section == "countries":
                if depth == 1 and s.endswith("={") and tag is None:
                    tag = s[:-2]
                    countries[tag] = {"mil": [0.0, 0.0, 0.0, 0], "nav": [0.0, 0.0, 0.0, 0], "lines": []}
                elif tag and depth == 3 and s in ("military_lines={", "naval_lines={"):
                    cur = "mil" if s[0] == "m" else "nav"
                    line = {"active": 0.0, "req": 0.0, "eff": 0.0, "equip": None}
                elif cur and depth == 4:
                    m = re.match(r"(active_factories|requested_factories)=([-0-9.]+)", s)
                    if m:
                        line["active" if m.group(1)[0] == "a" else "req"] = float(m.group(2))
                    elif s.startswith("equipment_variant_index={"):
                        m = _ID_RE.search(s)
                        if m:
                            line["equip"] = int(m.group(1))
                    prev_eff = s == "factory_efficiencies={"
                elif cur and depth == 5 and prev_eff and s and s[0] in "0123456789-":
                    line["slots"] = [float(x) for x in s.split()]
                    prev_eff = False
            depth += o - c
            if section == "states" and depth == 1 and state_cur is not None and c:
                if state_cur["owner"]:
                    state_owner.setdefault(state_cur["owner"], {"civ": 0, "arms": 0, "dock": 0})
                    for k in ("civ", "arms", "dock"):
                        state_owner[state_cur["owner"]][k] += state_cur[k]
                state_cur, bld, bld_depth = None, None, None
            if section == "countries" and cur and depth == 3 and c:
                a = countries[tag][cur]
                # the efficiency list holds every slot of the line; the working factories are its first
                # ``active_factories`` entries (an assumption to calibrate against the live read)
                line["eff"] = sum(line.get("slots", [])[:int(round(line["active"]))]) / 100.0
                a[0] += line["active"]
                a[1] += line["req"]
                a[2] += line["eff"]
                a[3] += 1
                countries[tag]["lines"].append([cur, line["equip"], line["active"], line["req"]])
                cur = None
            if section == "countries" and tag and depth == 1 and c:
                tag = None
            if depth == 0 and c and section:
                section = None
    if not date:
        raise SaveError("save has no date")
    hour = gamehour.hour(date)
    rows = {}
    for t, v in countries.items():
        if not v["mil"][3] and not v["nav"][3] and t not in state_owner:
            continue
        b = state_owner.get(t, {"civ": 0, "arms": 0, "dock": 0})
        r = {"fac.mil": v["mil"][0], "fac.nav": v["nav"][0], "fac.mil.req": v["mil"][1], "fac.nav.req": v["nav"][1],
             "fac.mil.eff": round(v["mil"][2], 4), "fac.nav.eff": round(v["nav"][2], 4), "fac.civ": b["civ"],
             "fac.arms": b["arms"], "fac.dock": b["dock"], "lines.mil": v["mil"][3], "lines.nav": v["nav"][3],
             "lines": [[k, equip_names.get(e), a, q] for k, e, a, q in v["lines"]]}
        if speeds:
            r["ic.mil"] = round(r["fac.mil.eff"] * speeds["mil"], 3)
            r["ic.nav"] = round(r["fac.nav.eff"] * speeds["nav"], 3)
        rows[t] = r
    return {"hour": hour, "date": date, "countries": rows}


def month_key(date_text):
    y, m = date_text.split(".")[:2]
    return "%04d.%02d.01" % (int(y), int(m))


class SaveEconomy:
    """The rows of one testing run, in a JSON-lines file (one line per country and save)."""

    def __init__(self, path):
        self.path = path

    def ingest(self, save_path, mode="testing", game_dir=None, delete=True):
        if str(mode).lower() in CAMPAIGN_MODES:
            raise SaveError("a save shows hidden information: not read in a %s session" % mode)
        parsed = parse_save(save_path, game_dir)
        month = month_key(parsed["date"])
        with open(self.path, "a", encoding="utf-8", newline="\n") as f:
            for tag, row in sorted(parsed["countries"].items()):
                f.write(json.dumps({"month": month, "date": parsed["date"], "hour": parsed["hour"], "tag": tag,
                                    "row": row}, separators=(",", ":")) + "\n")
        if delete:
            os.remove(save_path)
        return {"month": month, "countries": len(parsed["countries"]), "deleted": bool(delete)}

    def _rows(self):
        try:
            with open(self.path, "r", encoding="utf-8") as f:
                for ln in f:
                    if ln.strip():
                        yield json.loads(ln)
        except OSError:
            return

    # the economy call's reader interface (see economy.py); the record is this run's file, so it is ignored
    def countries(self, record=None):
        return sorted({r["tag"] for r in self._rows()})

    def daily(self, record, country, name):
        out = {}
        for r in self._rows():
            if r["tag"] == country and name in r["row"]:
                out[r["month"]] = r["row"][name]     # a later save of the month replaces an earlier one
        return out

    def source(self, record, country, name):
        return "save"

    def kind(self, record, country, name):
        return "estimate_uncalibrated" if name in ESTIMATES else "exact"
