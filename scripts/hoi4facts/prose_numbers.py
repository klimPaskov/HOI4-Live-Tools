"""Prose numbers against the plan's rows (rule plan.prose_numbers), run by lint_plan.py (Lint.run) and by
validate_plan.py on every plan.

A plan explains itself in prose (`why`, `intent`, `note` ...), and the prose quotes numbers that the rows own: a
template's combat width and battalions, a production line's factories on a date, an air wing's size. When a row
changes and its prose does not, the plan contradicts itself (one plan said the line template was 20, 21 and 24
wide in three places while its template row was 24). The rows are the one source of truth:

  * `[rows KEY: text]` blocks are rendered from the rows (`regenerate`, scripts/plan_prose.py --write) and
    must equal the rendering (a stale block is an error). KEY is one of
        template:<template name>        battalions by type and the combat width (common/units combat_width)
        line:<equipment family>@<date>  the factories of that family's rows in force on the date
        wings                           the air_plan entries' wing sizes (deploy.wing_size)
  * free prose is read for the claims below; a claim that a row contradicts is an error:
        template width      "width N", "N wide", "N-width" after a template name of `templates`, in that
                            template's own `why`, in a row that names it (`template`), or in "N-width line/tank
                            division" (every plan template of that role)
        battalion counts    "N <battalion>" (infantry, medium, motorised, line artillery, mountaineers ...) in the
                            same places
        an unknown variant  "<template name> (X)" where no template is called that
        factories           "<line> N factories", "<line> N and ...", "the N-factory line" with a date in the
                            clause (from/on/of/by/at) or the row's own from/ready date
        wing size           "wings of N planes", "N-plane wings"

What is not a claim of the current plan is skipped: sections whose top-level key starts with "_" (edit logs,
history, notes), every older segment of a layered why (the text after the first " | ", which records what an
earlier engineer did), citations in square brackets, and a clause that speaks of another subject before its
numbers (the start, old or AI template, a guide's or an enemy's division, what a row "was").

Nothing here names a country, a template or an equipment: the vocabulary maps generic words to the game's own
sub-unit and equipment keys, and the keys themselves are read as written.
"""

import re
from collections import Counter

RULE = "plan.prose_numbers"

# generic words -> sub-unit keys of common/units (a key itself, with or without underscores, also matches)
BATTALION_WORDS = (
    (r"line artillery|artillery battalions?|artillery_brigade|artillery brigades?", "artillery_brigade"),
    (r"infantry(?: battalions?)?", "infantry"),
    (r"mountaineers?", "mountaineers"),
    (r"marines?", "marine"),
    (r"paratroopers?", "paratrooper"),
    (r"medium(?:_armor| tanks?| armou?r)?", "medium_armor"),
    (r"light(?:_armor| tanks?| armou?r)?", "light_armor"),
    (r"heavy(?:_armor| tanks?| armou?r)", "heavy_armor"),
    (r"motori[sz]ed", "motorized"),
    (r"mechani[sz]ed", "mechanized"),
    (r"cavalry", "cavalry"),
)
# words -> equipment family (the equipment key without its trailing _<n>)
LINE_WORDS = (
    (r"naval bombers?", "small_plane_naval_bomber_airframe"),
    (r"CAS", "small_plane_cas_airframe"),
    (r"fighters?", "small_plane_airframe"),
    (r"(?:medium|tactical) bombers?", "medium_plane_airframe"),
    (r"(?:heavy|strategic) bombers?", "large_plane_airframe"),
    (r"rifles", "infantry_equipment"),
    (r"artillery", "artillery_equipment"),
    (r"support equipment|support", "support_equipment"),
    (r"trucks", "motorized_equipment"),
    (r"trains", "train_equipment"),
    (r"medium tanks?|mediums", "medium_tank_chassis"),
    (r"light tanks?", "light_tank_chassis"),
    (r"heavy tanks?", "heavy_tank_chassis"),
    (r"anti-air|AA guns?", "anti_air_equipment"),
    (r"anti-tank|AT guns?", "anti_tank_equipment"),
)
ROLE_WORDS = {"line": "line", "infantry": "line", "attack": "line", "tank": "armour", "panzer": "armour",
              "armour": "armour", "armor": "armour", "armoured": "armour", "armored": "armour"}
PROSE_KEYS = ("intent", "note", "goal", "decisive", "fallback", "what", "reason")
# another subject: the clause speaks of a template that is not the plan's (start/old/guide/enemy/AI) or of a past
OTHER = re.compile(r"\b(start|old|older|previous|guide'?s?|was|were|AI'?s?|enemy|enemies'?|their|its own cheaper|"
                   r"bookmark|historical|not)\b", re.I)
NEAR = 60  # characters between a template's name and a number said of it ("Name (9 infantry + ..., width 24)")
NUM = r"(\d{1,3}(?:,\d{3})*|\d+)"
DATE = re.compile(r"\b(?:from|on|of|by|at|since|until|in) (\d{4})\.(\d{1,2})(?:\.(\d{1,2}))?\b")
ROWS = re.compile(r"\[rows ([^:\]]+(?::[^:\]]+)?): ([^\]]*)\]")
WIDTH = re.compile(r"\bwidth (?:of )?" + NUM + r"\b|\b" + NUM + r"[- ]wide\b|\b" + NUM + r"-width\b")


def _int(s):
    return int(str(s).replace(",", ""))


def _day(text):
    """(y, m, d) of 'Y.M.D' / 'Y.M' or None."""
    m = re.match(r"^(\d{4})\.(\d{1,2})(?:\.(\d{1,2}))?", str(text or ""))
    return (int(m.group(1)), int(m.group(2)), int(m.group(3) or 1)) if m else None


def _fmt(day):
    return "%d.%d.%d" % day


def family(equipment):
    return re.sub(r"_\d+$", "", str(equipment or ""))


def _columns(t):
    regs = t.get("regiments") or []
    if regs and all(isinstance(c, list) for c in regs):
        return [list(c) for c in regs]
    return [[u] for u in regs if isinstance(u, str)]


# ---------------------------------------------------------------------------------------------- the rows' facts
def row_facts(plan, unit_widths=None):
    """{"templates": {name: {"width", "battalions": Counter, "role"}}, "lines": {family: [(day, factories, eq)]},
    "wing_sizes": set}. unit_widths: {sub-unit: combat_width} from common/units (None: widths unknown)."""
    templates = {}
    for t in plan.get("templates") or []:
        if not isinstance(t, dict) or not t.get("name"):
            continue
        flat = [u for col in _columns(t) for u in col]
        width = None
        if unit_widths is not None and all(u in unit_widths for u in flat):
            width = sum(unit_widths[u] for u in flat)
        templates[str(t["name"])] = {"width": width, "battalions": Counter(flat), "role": t.get("role")}
    return {"templates": templates, "lines": _lines(plan), "wing_sizes": _wing_sizes(plan),
            "known": _known_names(plan) | set(templates)}


def _known_names(plan):
    """Template names the rows use besides `templates` (bases, start templates named by layouts and formations)."""
    out = set()

    def walk(o, key):
        if isinstance(o, dict):
            for k, v in o.items():
                if k in ("base", "template") and isinstance(v, str):
                    out.add(v)
                elif k in ("templates",) and isinstance(v, list):
                    out.update(x for x in v if isinstance(x, str))
                elif k == "divisions" and isinstance(v, dict):
                    out.update(v)
                else:
                    walk(v, k)
        elif isinstance(o, list):
            for v in o:
                walk(v, key)
    for k, v in plan.items():
        if not str(k).startswith("_"):
            walk(v, k)
    return out


def _lines(plan):
    per_eq = {}
    for r in plan.get("production") or []:
        if not isinstance(r, dict) or not r.get("equipment") or r.get("replace") is not None:
            continue
        day = _day(r.get("from") or "1936.1.1")
        if day is None:
            continue
        if r.get("remove"):
            n = 0
        elif isinstance(r.get("factories"), int):
            n = r["factories"]
        else:
            continue
        per_eq.setdefault(r["equipment"], []).append((day, n))
    lines = {}
    for eq, rows in per_eq.items():
        rows.sort(key=lambda x: x[0])
        lines.setdefault(family(eq), []).append((eq, rows))
    return lines


def _wing_sizes(plan):
    sizes = set()
    for a in plan.get("air_plan") or []:
        d = a.get("deploy") if isinstance(a, dict) else None
        if isinstance(d, dict) and isinstance(d.get("wing_size"), (int, float)):
            sizes.add(int(d["wing_size"]))
    return sizes


def factories_on(facts, fam, day):
    """The factories of an equipment family's rows in force on day (each equipment's latest row on or before it,
    summed over the family's equipment; 0 before the family's first row); None when the plan has no row of it."""
    if fam not in facts["lines"]:
        return None
    total = 0
    for _eq, rows in facts["lines"][fam]:
        cur = 0
        for d, n in rows:
            if d <= day:
                cur = n
        total += cur
    return total


def _unit_label(u):
    return u


def render(key, facts):
    """The text of a [rows KEY: ...] block, or None when KEY names nothing in the rows."""
    if key.startswith("template:"):
        t = facts["templates"].get(key[len("template:"):])
        if t is None:
            return None
        bats = " + ".join("%d %s" % (n, _unit_label(u)) for u, n in
                          sorted(t["battalions"].items(), key=lambda x: (-x[1], x[0])))
        width = ", width %g" % t["width"] if t["width"] is not None else ""
        return bats + width
    if key.startswith("line:"):
        fam, _, date = key[len("line:"):].partition("@")
        day = _day(date)
        if day is None:
            return None
        n = factories_on(facts, fam, day)
        return None if n is None else "%s %d factories on %s" % (fam, n, _fmt(day))
    if key == "wings":
        return "wings of %s planes" % "/".join(str(s) for s in sorted(facts["wing_sizes"])) \
            if facts["wing_sizes"] else None
    return None


def regenerate(plan, unit_widths=None):
    """Rewrite every [rows KEY: ...] block of the plan's prose from its rows; returns the blocks rewritten."""
    facts = row_facts(plan, unit_widths)
    changed = [0]

    def fix(text):
        def one(m):
            r = render(m.group(1).strip(), facts)
            if r is None or r == m.group(2):
                return m.group(0)
            changed[0] += 1
            return "[rows %s: %s]" % (m.group(1).strip(), r)
        return ROWS.sub(one, text)

    def walk(o):
        if isinstance(o, dict):
            for k, v in o.items():
                if isinstance(v, str):
                    o[k] = fix(v)
                else:
                    walk(v)
        elif isinstance(o, list):
            for i, v in enumerate(o):
                if isinstance(v, str):
                    o[i] = fix(v)
                else:
                    walk(v)
    walk(plan)
    return changed[0]


# ---------------------------------------------------------------------------------------------- the prose's claims
def _prose_fields(plan):
    """(where, text, row) of every prose string of the current plan: keys ending in 'why' or in PROSE_KEYS, list
    items under them, outside top-level '_' sections. row: the dict that holds the text."""
    out = []

    def walk(o, where, key, row):
        if isinstance(o, dict):
            for k, v in o.items():
                walk(v, "%s.%s" % (where, k) if where else k, k, o)
        elif isinstance(o, list):
            for i, v in enumerate(o):
                walk(v, "%s[%d]" % (where, i), key, row)
        elif isinstance(o, str) and key and (str(key).endswith("why") or key in PROSE_KEYS):
            out.append((where, o, row))
    for k, v in plan.items():
        if not str(k).startswith("_"):
            walk(v, k, k, plan)
    return out


def _current(text):
    """The current claim of a layered why: the text before the first ' | ', without [..] citations (the
    [rows ...] blocks are checked on their own)."""
    head = text.split(" | ")[0]
    head = ROWS.sub(" ", head)
    prev = None
    while prev != head:
        prev = head
        head = re.sub(r"\[[^\[\]]*\]", " ", head)
    return head


def _clauses(text):
    return [c for c in re.split(r";|\. (?=[A-Z0-9])|\n", text) if c.strip()]


def _subject_template(where, row, names):
    """The template a prose field speaks of by its place: a template's own why, or a row naming it."""
    if not isinstance(row, dict):
        return None
    if re.match(r"^templates\[\d+\]\.why$", where) and row.get("name") in names:
        return row["name"]
    t = row.get("template")
    return t if isinstance(t, str) and t in names else None


def _battalion_re():
    alts = "|".join("(?P<b%d>%s)" % (i, w) for i, (w, _) in enumerate(BATTALION_WORDS))
    return re.compile(r"\b" + NUM + r" (?:" + alts + r")\b", re.I)


BAT = _battalion_re()


def _line_re():
    alts = "|".join("(?P<l%d>%s)" % (i, w) for i, (w, _) in enumerate(LINE_WORDS))
    return alts


LINE_ALTS = _line_re()
SMALL = r"(\d+)(?![,.]?\d)"  # a count, not a stock written with thousands separators
FACT_A = re.compile(r"\b(?:" + LINE_ALTS + r") (?:line )?" + SMALL + r" (?:military )?factor(?:y|ies)\b")
FACT_B = re.compile(r"\b(?:" + LINE_ALTS + r") (?:line )?" + SMALL + r"(?= and\b| on the\b|, )")
FACT_C = re.compile(r"\bthe " + NUM + r"-factory (?:(?:" + LINE_ALTS + r") )?line\b")
WING = re.compile(r"\bwings? of " + NUM + r" planes\b|\b" + NUM + r"-plane wings?\b")


def _which(m, prefix, table):
    for i, (_, key) in enumerate(table):
        if m.groupdict().get("%s%d" % (prefix, i)):
            return key
    return None


def _row_day(row):
    if not isinstance(row, dict):
        return None
    for k in ("from", "ready", "date"):
        d = _day(row.get(k))
        if d:
            return d
    return None


def _row_family(row):
    if isinstance(row, dict) and isinstance(row.get("equipment"), str):
        return family(row["equipment"])
    return None


def claims(where, text, row, facts):
    """[(where, message)] of the claims in one prose field that the rows contradict."""
    out = []
    names = sorted(facts["templates"], key=len, reverse=True)
    subj0 = _subject_template(where, row, facts["templates"])
    cur = _current(text)
    for clause in _clauses(cur):
        # template mentions in order, and the unknown variants "<name> (X)"
        marks = []
        taken = []
        for n in names:
            for m in re.finditer(re.escape(n), clause):
                if any(a <= m.start() < b for a, b in taken):
                    continue
                taken.append((m.start(), m.end()))
                var = re.match(r" \(([A-Za-z.]{1,4})\)", clause[m.end():])
                if var and ("%s (%s)" % (n, var.group(1))) not in facts["known"]:
                    out.append((where, "names template '%s (%s)', which the plan does not have (its templates: %s)"
                                % (n, var.group(1), ", ".join(sorted(facts["templates"])))))
                    marks.append((m.start(), m.end() + var.end(), None))
                else:
                    marks.append((m.start(), m.end(), n))
        for m in OTHER.finditer(clause):
            marks.append((m.start(), m.end(), None))
        marks.sort()

        def subject_at(pos):
            """the row's own template, or a template named just before (NEAR characters), unless another
            subject came in between"""
            s = subj0
            for a, b, n in marks:
                if b <= pos:
                    s = n if (n is None or pos - b <= NEAR) else None
            return s

        # widths
        for m in WIDTH.finditer(clause):
            v = _int(next(g for g in m.groups() if g))
            role = re.search(r"\b" + str(v) + r"-width (\w+) divisions?\b", clause[m.start():m.end() + 30])
            if role and ROLE_WORDS.get(role.group(1).lower()):
                want = ROLE_WORDS[role.group(1).lower()]
                widths = sorted({t["width"] for t in facts["templates"].values()
                                 if t["role"] == want and t["width"] is not None})
                if widths and v not in widths:
                    out.append((where, "'%s': the plan's %s templates are %s wide" % (
                        m.group(0) + " " + role.group(1) + " divisions", want, "/".join("%g" % w for w in widths))))
                continue
            s = subject_at(m.start())
            t = facts["templates"].get(s) if s else None
            if t and t["width"] is not None and v != t["width"]:
                out.append((where, "'%s' for %s: its row is %g wide" % (m.group(0), s, t["width"])))
        # battalion counts
        for m in BAT.finditer(clause):
            s = subject_at(m.start())
            t = facts["templates"].get(s) if s else None
            if not t:
                continue
            unit = _which(m, "b", BATTALION_WORDS)
            v = _int(m.group(1))
            have = t["battalions"].get(unit, 0)
            if v != have:
                out.append((where, "'%s' for %s: its row has %d %s" % (m.group(0), s, have, unit)))
        # factories
        if "factor" in clause:
            found = []
            for rx in (FACT_A, FACT_B):
                for m in rx.finditer(clause):
                    if any(a <= m.start() < b for a, b, _ in found):
                        continue
                    found.append((m.start(), m.end(), (_which(m, "l", LINE_WORDS), _int(m.group(m.lastindex)))))
            for m in FACT_C.finditer(clause):
                fam = _which(m, "l", LINE_WORDS) or _row_family(row)
                found.append((m.start(), m.end(), (fam, _int(m.group(1)))))
            for a, b, (fam, v) in found:
                if not fam:
                    continue
                dm = DATE.search(clause, b)
                day = (int(dm.group(1)), int(dm.group(2)), int(dm.group(3) or 1)) if dm else _row_day(row)
                if day is None:
                    dm = DATE.search(clause)
                    day = (int(dm.group(1)), int(dm.group(2)), int(dm.group(3) or 1)) if dm else None
                if day is None:
                    continue
                have = factories_on(facts, fam, day)
                if have is not None and have != v:
                    out.append((where, "'%s' on %s: the %s rows give %d" % (clause[a:b], _fmt(day), fam, have)))
        # wing sizes
        if facts["wing_sizes"]:
            for m in WING.finditer(clause):
                v = _int(next(g for g in m.groups() if g))
                if v not in facts["wing_sizes"]:
                    out.append((where, "'%s': the air_plan wings are %s planes" % (
                        m.group(0), "/".join(str(s) for s in sorted(facts["wing_sizes"])))))
    # stale [rows ...] blocks
    for m in ROWS.finditer(text):
        r = render(m.group(1).strip(), facts)
        if r is None:
            out.append((where, "[rows %s] names nothing in the rows" % m.group(1).strip()))
        elif r != m.group(2):
            out.append((where, "[rows %s] says '%s', the rows '%s' (scripts/plan_prose.py --write)"
                        % (m.group(1).strip(), m.group(2), r)))
    return out


def findings(plan, unit_widths=None):
    """[(where, message)] of every prose number of the plan that a row contradicts."""
    facts = row_facts(plan, unit_widths)
    out = []
    for where, text, row in _prose_fields(plan):
        out.extend(claims(where, text, row, facts))
    return out


def unit_widths_of(game):
    """{sub-unit: combat_width} from the game's common/units, or None without a game."""
    if game is None:
        return None
    try:
        from . import derive
        return {k: v["width"] for k, v in derive.unit_types(game).items()}
    except Exception:  # noqa: BLE001 - no unit files: widths are not checked
        return None


def check(lint):
    for where, msg in findings(lint.plan, unit_widths_of(getattr(lint, "game", None))):
        lint.add("error", RULE, where, msg)
    return lint
