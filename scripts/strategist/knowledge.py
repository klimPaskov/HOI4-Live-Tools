"""Route stage D9: the knowledge input. Reads claim registers (one JSON object a line) and ties every plan row the
route writes to the claims it rests on.

Inputs: any number of JSONL files in the claims shape (id, claim, detail, scope, domain, status, mode, kind,
game_version, source). The register (claims.jsonl), the intake (intake.jsonl) and the post-mortem's knowledge lines
all use it, so a run's lessons reach the next plan by appearing in one of these files; nothing here is edited by
hand. Paths come from --knowledge (repeatable) or HOI4_KNOWLEDGE (os.pathsep-separated).

Rules (general; nothing names a country):
  K1 contradicted, obsolete, and in FAIR the META and BAN claims are never used; "needs re-check" claims are listed apart on
     the row (`_claims_recheck`) and never count as support.
  K2 ranking: scope (our tag or the row's enemies 3, general 1, another country 0 = skipped), domain of the row 2,
     status confirmed on the loaded version 2 / unverified 0, words shared with the row's terms 1 each (max 4),
     source from a run (post-mortem) +1, play mode match +1.
  K3 every row gets up to N claim ids with a short reason; a row with none says so (`_claims: []`), which is the
     route telling the researcher where knowledge is missing.
  K4 phase and decision: each row has a phase (peace before its war, opening, war, sea) and a decision (declare,
     demand, offensive, hold, landing, goal). A claim's own `phase` / `decision` fields scope it when present;
     otherwise they are read from its words. A claim scoped to another phase or decision is skipped; a match
     scores +2 (decision) and +1 (phase).
The register (claims.jsonl) is the only input by default: seat N ingests run lessons into it, so a separate
post-mortem file is never read.
"""
import json
import os
import re

DROP = ("contradicted", "obsolete", "changed since written")
WORD = re.compile(r"[a-z][a-z]{3,}")
STOP = set("with that this from they their there when then than into over each only also more must have will "
           "your what which where while about after before under every other same these those been being".split())


def _words(text):
    return {w for w in WORD.findall((text or "").lower()) if w not in STOP}


def load(paths):
    rows, per = [], {}
    for p in paths:
        if not p or not os.path.exists(p):
            per[p] = "missing"
            continue
        n = 0
        with open(p, encoding="utf-8") as fh:
            for line in fh:
                line = line.strip()
                if not line:
                    continue
                try:
                    r = json.loads(line)
                except ValueError:
                    continue
                if not isinstance(r, dict) or not r.get("id"):
                    continue
                r["_file"] = os.path.basename(p)
                r["_w"] = _words((r.get("claim") or "") + " " + (r.get("detail") or "")[:400])
                rows.append(r)
                n += 1
        per[p] = n
    return rows, per


def _scope_tags(r):
    s = str(r.get("scope") or "general")
    if s == "general":
        return None
    m = re.match(r"(?:country|general):(.*)", s)
    return set(t.strip() for t in (m.group(1) if m else s).split(",") if t.strip())


def score(r, tag, enemies, domains, terms, mode, version):
    st = str(r.get("status") or "unverified")
    if any(d in st for d in DROP):
        return None, "dropped: " + st
    if str(r.get("mode")) in ("BAN", "META") and mode.upper() == "FAIR":
        return None, "META or banned: not in FAIR"
    tags = _scope_tags(r)
    if tags is None:
        s, why = 1, ["general"]
    elif tag in tags or tags & set(enemies):
        s, why = 3, ["scope " + ",".join(sorted(tags & ({tag} | set(enemies))))]
    else:
        return None, "other country"
    if r.get("domain") in domains:
        s += 2
        why.append("domain " + str(r.get("domain")))
    if st.startswith("confirmed") and version in st:
        s += 2
        why.append(st)
    shared = r["_w"] & terms
    if shared:
        s += min(4, len(shared))
        why.append("terms " + ",".join(sorted(shared)[:4]))
    if (r.get("source") or {}).get("kind") in ("postmortem", "run"):
        s += 1
        why.append("from a run")
    if str(r.get("mode")) == mode.upper():
        s += 1
    return s, "; ".join(why)


PHASE_WORDS = {
    "peace": "peace peacetime prewar build buildup before justify tension",
    "opening": "opening first days declare declaration border start initial",
    "war": "war wartime offensive encircle encirclement pocket breakthrough front attrition",
    "sea": "naval invasion landing beach convoy transport dominance crossing",
}
DECISION_WORDS = {
    "declare": "declare declaration justify wargoal tension guarantee",
    "demand": "demand annex cede refuse accept",
    "offensive": "offensive encircle encirclement breakthrough attack pocket spearhead",
    "hold": "hold defend defensive line fort entrench",
    "landing": "invasion landing beach port naval",
    "goal": "capitulate capitulation surrender victory peace conference",
}
ROW_DECISION = {"diplomacy": ("declare", "opening"), "operations": ("offensive", "war"), "holds": ("hold", "war"),
                "invasions": ("landing", "sea"), "goals": ("goal", "war")}


def claim_scope(r):
    """(phases, decisions) a claim applies to: its own fields, else read from its words; empty = any."""
    def field(k):
        v = r.get(k)
        return set(v) if isinstance(v, list) else ({v} if v else set())
    ph, de = field("phase"), field("decision")
    if not ph:
        ph = {p for p, ws in PHASE_WORDS.items() if len(r["_w"] & set(ws.split())) >= 2}
    if not de:
        de = {d for d, ws in DECISION_WORDS.items() if len(r["_w"] & set(ws.split())) >= 2}
    return ph, de


ROW_DOMAINS = {
    "diplomacy": {"diplomacy", "politics", "general"},
    "operations": {"land_ops", "supply", "templates", "air", "general"},
    "invasions": {"naval", "land_ops", "supply", "air"},
    "goals": {"land_ops", "general", "diplomacy"},
    "focus": {"politics", "research", "production", "construction", "general"},
}
ROW_TERMS = {
    "diplomacy": "declare war justify wargoal guarantee faction join ally",
    "operations": "encircle encirclement breakthrough armour tank front line offensive attack hold supply pocket",
    "invasions": "naval invasion landing beach port convoy transport navy dominance",
    "goals": "capitulate surrender capitulation victory points",
    "focus": "focus national political research",
}


def attach(route, paths, mode="FAIR", version="1.20.2", per_row=6):
    """Adds `_claims` and `_claims_recheck` to every row in route['rows'] and returns a summary for `sources`."""
    claims, per = load(paths)
    if not claims:
        return {"knowledge": False, "files": per, "d": "no claim register found: rows carry no claim ids"}
    tag = route["tag"]
    used = set()
    names = {}
    for w in route.get("wars", []):
        for t in w["targets"]:
            names[t] = w.get("focus_name") or ""
    for kind, rows in route.get("rows", {}).items():
        if not isinstance(rows, list) or kind.startswith("_"):
            continue
        dom = ROW_DOMAINS.get(kind, {"general"})
        for row in rows:
            enemies = set(row.get("enemies") or []) | ({row["target"]} if row.get("target") else set())
            for m in re.findall(r"[A-Z][A-Z0-9]{2}", json.dumps(row.get("when", ""))):
                enemies.add(m)
            terms = _words(ROW_TERMS.get(kind, "") + " " + " ".join(names.get(e, "") for e in enemies)
                           + " " + str(row.get("_note", "")))
            ranked, recheck = [], []
            r_dec, r_ph = ROW_DECISION.get(kind, (None, None))
            if kind == "diplomacy" and row.get("action") not in (None, "declare", "justify"):
                r_dec = "demand" if row.get("action") == "demand" else r_dec
            for c in claims:
                s, why = score(c, tag, enemies, dom, terms, mode, version)
                if s is None:
                    continue
                if r_dec:
                    c_ph, c_de = c.setdefault("_scope", claim_scope(c))
                    if c_de and r_dec not in c_de or c_ph and r_ph not in c_ph:
                        continue
                    if r_dec in c_de:
                        s += 2
                        why += "; decision " + r_dec
                    if r_ph in c_ph:
                        s += 1
                        why += "; phase " + r_ph
                if "re-check" in str(c.get("status")):
                    if s >= 3 and (c["_w"] & terms or "scope" in why):
                        recheck.append({"id": c["id"], "why": why})
                    continue
                if s >= 4:
                    ranked.append((s, c["id"], why))
            ranked.sort(key=lambda x: (-x[0], x[1]))
            row["_claims"] = [{"id": i, "score": s, "why": why} for s, i, why in ranked[:per_row]]
            row["_claims_recheck"] = recheck[:per_row]
            used.update(i for _s, i, _w in ranked[:per_row])
    return {"knowledge": True, "files": per, "claims_loaded": len(claims), "claims_cited": len(used),
            "rules": "K1-K4 in scripts/strategist/knowledge.py"}


def default_paths():
    """HOI4_KNOWLEDGE (os.pathsep-separated), else nothing; the register is the one file to pass."""
    env = os.environ.get("HOI4_KNOWLEDGE")
    return [p for p in env.split(os.pathsep) if p] if env else []
