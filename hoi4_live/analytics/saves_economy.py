"""Factory counts of every country from plain-text saves, kept while a test game runs (TESTING sessions only).

The game keeps a few autosaves and overwrites them, so a series over a year cannot be read at the end. ``Recorder``
watches the save folder while the server runs in test mode and writes one line per finished save to
``<artifacts>/economy/<game>.jsonl``: the date and, per country, a handful of numbers. A save itself is only read,
never changed, moved or deleted. ``EconomyStore.collect`` reads the rest (saves the recorder did not see) when a graph
is asked for. ``tools/economy_graph_tools.py`` is the caller, ``economy_chart.py`` draws.

What one save gives per country:

  exact (counted from the save)
    civ, mil, dock           levels of industrial_complex, arms_factory and dockyard in the states the country OWNS
                             (not what it controls, occupies or gets from subjects)
    mil_used, dock_used      factories working on its military and naval production lines
  basis of an estimate
    mil_eff, dock_eff        the efficiencies (as fractions) of the first ``active_factories`` slots of each line, summed.
                             ``estimate`` multiplies them with the powered factory speeds of the game's and the mods'
                             defines: an uncalibrated IC estimate without country or equipment modifiers.

The reader streams the file: about one chunk plus the longest country block is in memory. It goes by the tab
indentation of the game's text format and accepts one-line and many-line blocks. A layout it does not know is an
error, never a row of zeros."""

import hashlib
import json
import logging
import os
import re
import sys
import threading

from . import gamehour

log = logging.getLogger("hoi4_live.economy")

CHUNK = 8 << 20
HEAD_BYTES = 400_000
STEADY_HOURS = 45 * 24                 # two saves this close, in order, are one game going on (monthly autosaves)
FIELDS = ("civ", "mil", "dock", "mil_used", "dock_used", "mil_eff", "dock_eff")
BUILDING = {b"industrial_complex": "civ", b"arms_factory": "mil", b"dockyard": "dock"}
SPEED_DEFINES = (("mil", "POWERED_FACTORY_SPEED_MIL"), ("dock", "POWERED_FACTORY_SPEED_NAV"))

_CHILD = re.compile(rb'\n(?:\}|\t"?([^\s={}"]+)"?[ \t]*=[ \t]*\{)')
_LEVEL = re.compile(rb"\b(industrial_complex|arms_factory|dockyard)=\s*\{[^{}]*?\blevel=([0-9.]+)")
_OWNER = re.compile(rb'\n\t\towner="?([A-Za-z0-9_]+)')
_LINE = re.compile(rb"\n\t\t\t(military|naval)_lines=\{")
_ACTIVE = re.compile(rb"\bactive_factories=([0-9.]+)")
_EFFICIENCY = re.compile(rb"\bfactory_efficiencies=\s*\{([^{}]*)\}")


class SaveError(ValueError):
    """A save that cannot be read. The code names the format, layout or session restriction."""

    def __init__(self, message, code):
        super().__init__(message)
        self.code = code


# ---------------------------------------------------------------- one save

def open_shared(path):
    """Open for reading without standing in the game's way: Windows refuses to rename or replace a file another
    program has open, unless that program allowed it (FILE_SHARE_DELETE). The game renames its autosaves."""
    if sys.platform != "win32":
        return open(path, "rb")
    import ctypes
    import msvcrt
    from ctypes import wintypes
    create = ctypes.WinDLL("kernel32", use_last_error=True).CreateFileW
    create.argtypes = [wintypes.LPCWSTR, wintypes.DWORD, wintypes.DWORD, wintypes.LPVOID, wintypes.DWORD,
                       wintypes.DWORD, wintypes.HANDLE]
    create.restype = wintypes.HANDLE
    # GENERIC_READ; share read, write and delete; OPEN_EXISTING; sequential scan
    handle = create(os.path.abspath(path), 0x80000000, 0x1 | 0x2 | 0x4, None, 3, 0x08000000, None)
    if handle is None or handle == wintypes.HANDLE(-1).value:
        raise ctypes.WinError(ctypes.get_last_error())
    return os.fdopen(msvcrt.open_osfhandle(handle, os.O_RDONLY | os.O_BINARY), "rb")


def signature(path):
    """Keep the identity of a renamed save, even when two files share a size and timestamp."""
    st = os.stat(path)
    return st.st_size, st.st_mtime_ns, st.st_dev, st.st_ino


def read_head(path):
    """{date, hour, player, game, has_id, players} from the start of a plain-text save (SaveError when it is none).

    ``game`` tells one new game from another: the id the game gave it. A save without one is a game of its own: it is
    never joined with another save, because nothing shows that they belong together."""
    sig = signature(path)
    with open_shared(path) as f:
        head = f.read(HEAD_BYTES)
    if head.startswith(b"HOI4bin"):
        raise SaveError("%s is a binary save" % os.path.basename(path), "binary")
    if head.startswith(b"PK"):
        raise SaveError("%s is a compressed save" % os.path.basename(path), "compressed")
    if not head.startswith(b"HOI4txt"):
        raise SaveError("%s is not a HOI4 save" % os.path.basename(path), "not_a_save")

    def value(key):
        m = re.search(rb'^%s="?([^"\r\n]*)' % key, head, re.M)
        return m.group(1).decode("utf-8", "replace").strip() if m else None

    date = value(b"date")
    try:
        hour = gamehour.hour(date)
    except (TypeError, ValueError, AttributeError):
        raise SaveError("%s has no readable date" % os.path.basename(path), "unknown_layout")
    ident = value(b"game_unique_id") or value(b"game_unique_seed")
    block = re.search(rb"^player_countries=\{(.*?)\n\}", head, re.M | re.S)
    players = len(re.findall(rb'\buser\s*=\s*"', block.group(1))) if block else 0
    if players > 1:  # Both the background recorder and a graph request pass through this check.
        raise SaveError("The industry graph is unavailable for multiplayer saves.", "multiplayer")
    return {"date": date, "hour": hour, "player": value(b"player"),
            "game": hashlib.sha1((ident or f"save {sig}").encode("utf-8")).hexdigest()[:16], "has_id": bool(ident),
            "players": players}


def _blocks(f, sections):
    """(section, name, body) of every block directly inside the top-level ``sections``, in file order."""
    buf, pos, section, eof, scanned = b"\n", 0, None, False, 0
    while True:
        if section is None:
            hits = [(i, s) for s in sections for i in (buf.find(b"\n" + s + b"={", pos),) if i >= 0]
            if hits:
                pos, section = min(hits)
                pos += len(section) + 3
                continue
            if eof:
                return
            pos = max(pos, len(buf) - 64)
        else:
            m = _CHILD.search(buf, pos)
            if m and m.group(1) is None:
                pos, section, scanned = m.start(), None, 0
                continue
            line_end = buf.find(b"\n", m.end()) if m else -1
            if line_end >= 0:
                rest = buf[m.end():line_end]
                if rest.count(b"}") > rest.count(b"{"):          # the whole block on one line
                    pos, scanned = line_end, 0
                    yield section, m.group(1), rest
                    continue
                end = buf.find(b"\n\t}", max(line_end, scanned))
                if end >= 0:
                    pos, scanned = end + 3, 0
                    yield section, m.group(1), buf[line_end:end + 1]
                    continue
            if eof:
                raise SaveError("the save ends inside %s" % section.decode(), "truncated")
            pos = m.start() if m else max(pos, len(buf) - 256)
            scanned = max(0, len(buf) - pos - 3) if line_end >= 0 else 0     # searched for this block's end already
        data = f.read(CHUNK)
        eof = not data
        buf = buf[pos:] + data
        pos = 0


def _inner(body, key, tabs):
    """The text of ``key={...}`` at an indentation of ``tabs`` inside a block, or b""."""
    indent = b"\n" + b"\t" * tabs
    start = body.find(indent + key + b"={")
    if start < 0:
        return b""
    start += len(indent) + len(key) + 2
    line_end = body.find(b"\n", start)
    first = body[start:line_end]
    if line_end < 0 or first.count(b"}") > first.count(b"{"):
        return first
    end = body.find(indent + b"}", line_end - 1)
    return body[start:end if end >= 0 else len(body)]


def _text(body, key):
    i = body.find(key + b"=")
    m = re.match(rb'"?([A-Za-z0-9_]+)', body[i + len(key) + 1:i + len(key) + 80]) if i >= 0 else None
    return m.group(1).decode("ascii") if m else None


def _country(body):
    """({field: number} of the production lines, {ideology, cosmetic, original})."""
    row = {}
    production = _inner(body, b"production", 2)
    starts = [m for m in _LINE.finditer(production)]
    for m in starts:
        end = production.find(b"\n\t\t\t}", m.end())
        line = production[m.end():end if end >= 0 else len(production)]
        side = "mil" if m.group(1) == b"military" else "dock"
        active = _ACTIVE.search(line)
        active = float(active.group(1)) if active else 0.0
        slots = _EFFICIENCY.search(line)
        # the list holds every slot of the line; the working factories are taken to be its first ``active`` ones
        slots = [float(x) for x in slots.group(1).split()][:int(round(active))] if slots else []
        row[side + "_used"] = row.get(side + "_used", 0) + active
        row[side + "_eff"] = row.get(side + "_eff", 0) + sum(slots) / 100.0
    about = {"ideology": _text(body, b"ruling_party"), "cosmetic": _text(body, b"\n\t\tcosmetic_tag"),
             "original": _text(body, b"\n\t\toriginal_tag")}
    return row, {k: v for k, v in about.items() if v}


def parse_save(path):
    """One plain-text save -> {date, hour, player, game, countries: {TAG: {field: number}}, about: {TAG: {...}}}.

    Only countries with a factory or a production line are listed."""
    out = read_head(path)
    rows, about, states, countries = {}, {}, 0, 0
    with open_shared(path) as f:
        for section, name, body in _blocks(f, (b"states", b"countries")):
            if section == b"states":
                owner = _OWNER.search(body)
                states += 1
                if not owner:
                    continue
                row = rows.setdefault(owner.group(1).decode("ascii"), {})
                for m in _LEVEL.finditer(_inner(body, b"buildings", 2)):
                    key = BUILDING[m.group(1)]
                    row[key] = row.get(key, 0) + int(float(m.group(2)))
            else:
                tag = name.decode("utf-8", "replace")
                countries += 1
                lines, info = _country(body)
                rows.setdefault(tag, {}).update(lines)
                if info:
                    about[tag] = info
    if not states or not countries or not any(rows.values()):
        raise SaveError("%s: %d states, %d countries and no factory found; the save's layout is not the known one"
                        % (os.path.basename(path), states, countries), "unknown_layout")
    out["countries"] = {t: {k: round(v, 3) for k, v in r.items()} for t, r in rows.items() if any(r.values())}
    out["about"] = {t: a for t, a in about.items() if t in out["countries"]}
    return out


# ---------------------------------------------------------------- the estimate

def factory_speeds(game_dir, mods=()):
    """The powered factory speeds of the defines the game loads: {"mil": 4.5, "dock": 2.5}, or None."""
    from ..gamedata import scriptdb
    out = {}
    if not game_dir:
        return None
    for path in scriptdb.effective_files("common/defines", game_dir, list(mods), ext=(".lua",)):
        try:
            with open(path, encoding="utf-8", errors="replace") as f:
                text = re.sub(r"--[^\n]*", "", f.read())
        except OSError:
            continue
        for key, name in SPEED_DEFINES:
            for m in re.finditer(r"\b%s\s*=\s*([0-9.]+)" % name, text):
                out[key] = float(m.group(1))                    # a later file (a mod's) overrides
    return out if len(out) == len(SPEED_DEFINES) else None


def estimate(row, speeds):
    """The IC estimate of one country row (see the module text: uncalibrated)."""
    return round(sum(row.get(side + "_eff", 0) * speeds[side] for side in ("mil", "dock")), 1)


# ---------------------------------------------------------------- the rows of a game

class EconomyStore:
    """``<folder>/<game>.jsonl``: one line per save."""

    def __init__(self, folder):
        self.folder = folder
        self.lock = threading.Lock()

    def _path(self, game):
        return os.path.join(self.folder, game + ".jsonl")

    def _read(self, game):
        """The recorded saves of one game by signature (a cut line, or one written twice, is dropped)."""
        out = {}
        try:
            with open(self._path(game), encoding="utf-8") as f:
                for line in f:
                    try:
                        row = json.loads(line)
                        if isinstance(row, dict) and row.get("players", 0) <= 1:
                            out[tuple(row["sig"])] = row
                    except (ValueError, KeyError, TypeError):
                        continue
        except OSError:
            pass
        return out

    def ingest(self, path):
        """Read one save and keep its numbers. The save stays as it is. -> its row, or None when the game was
        writing the file meanwhile."""
        before = signature(path)
        known = self._read(read_head(path)["game"]).get(before)
        if known:
            return known
        row = parse_save(path)
        try:
            if signature(path) != before:
                return None
        except OSError:
            pass                                               # renamed while it was read: the same content
        row.update(sig=list(before), file=os.path.basename(path))
        with self.lock:
            if before not in self._read(row["game"]):
                os.makedirs(self.folder, exist_ok=True)
                line = json.dumps(row, separators=(",", ":"), ensure_ascii=False) + "\n"
                with open(self._path(row["game"]), "ab", buffering=0) as f:     # one write: a second server may record too
                    f.write(line.encode("utf-8"))
        return row

    def copies(self, folder, game):
        """The rows of the saves of ``game`` that lie in ``folder``, by date. The file times of copies say nothing about
        the order they were played in, so the dates give it."""
        have, out = self._read(game), {}
        for path in saves_in(folder):
            try:
                row = have.get(signature(path))
            except OSError:
                continue
            if row:
                out[row["hour"]] = row
        return [row for _h, row in sorted(out.items())]

    def collect(self, folder, game, progress=None):
        """Read the saves of ``game`` in ``folder`` that are not recorded yet. -> ([(file, reason)] left out, {game:
        the newest save's head} of the other games there)."""
        have, problems, todo, others = self._read(game), [], [], {}
        for path in saves_in(folder):
            try:
                if signature(path) in have:
                    continue
                head = read_head(path)
            except (OSError, SaveError):
                continue
            if head["game"] == game:
                todo.append(path)
            else:
                others[head["game"]] = dict(head, file=os.path.basename(path))
        for i, path in enumerate(todo):
            if progress:
                progress("reading %s" % os.path.basename(path), i + 1, len(todo))
            try:
                if self.ingest(path) is None:
                    problems.append((os.path.basename(path), "the game was writing it"))
            except (OSError, SaveError) as exc:
                problems.append((os.path.basename(path), str(exc)))
        return problems, others

    def history(self, game):
        """(the rows of the history the game is in now, by date; the dates recorded in histories it left).

        The game goes on from the save before, or an older one was loaded: a save that does not follow its predecessor
        within ``STEADY_HOURS`` continues the latest one dated before it. Walking back from the save written last gives
        the one history without a month from another."""
        rows, seen = [], set()
        for row in sorted(self._read(game).values(), key=lambda r: (r["sig"][1], r["hour"])):
            same = (row["hour"], json.dumps(row["countries"], sort_keys=True))
            if same not in seen:                               # a copy of a save under another name is not a reload
                seen.add(same)
                rows.append(row)
        if not rows:
            return [], []
        before = {}
        for i, row in enumerate(rows[1:], 1):
            if 0 < row["hour"] - rows[i - 1]["hour"] <= STEADY_HOURS:
                before[i] = i - 1
            else:
                earlier = [(r["hour"], k) for k, r in enumerate(rows[:i]) if r["hour"] < row["hour"]]
                before[i] = max(earlier)[1] if earlier else None
        kept, i = [], len(rows) - 1
        while i is not None:
            kept.append(rows[i])
            i = before.get(i)
        dates = {r["date"] for r in kept}
        return kept[::-1], [d for _h, d in sorted({(r["hour"], r["date"]) for r in rows}) if d not in dates]


def saves_in(folder):
    """The *.hoi4 files of a folder, oldest first."""
    found = []
    try:
        names = os.listdir(folder)
    except OSError:
        return []
    for name in names:
        path = os.path.join(folder, name)
        if name.lower().endswith(".hoi4"):
            try:
                found.append((os.path.getmtime(path), path))
            except OSError:
                pass
    return [p for _t, p in sorted(found)]


def missing_months(dates):
    """["1936.03", ...]: the calendar months without a save between the first and the last date."""
    have = {tuple(int(x) for x in d.split(".")[:2]) for d in dates}
    if not have:
        return []
    (y, m), last, out = min(have), max(have), []
    while (y, m) < last:
        if (y, m) not in have:
            out.append("%d.%02d" % (y, m))
        y, m = (y + 1, 1) if m == 12 else (y, m + 1)
    return out


# ---------------------------------------------------------------- while the game runs

class Recorder(threading.Thread):
    """Keeps the numbers of each new save while the server runs in test mode."""

    def __init__(self, session, store, poll=2.0):
        super().__init__(name="economy-recorder", daemon=True)
        self.session, self.store, self.poll = session, store, poll
        self.stopped = threading.Event()
        self.done, self.pending = set(), {}
        for path in saves_in(session.cfg.saves_dir):
            if "autosave" in os.path.basename(path).lower():   # the game overwrites these; other saves can wait for a graph
                continue
            try:
                self.done.add(signature(path))
            except OSError:
                pass

    def run(self):
        while not self.stopped.wait(self.poll):
            if getattr(self.session, "mode", None) != "test":  # a campaign began: hidden information stays unread
                return
            try:
                self.tick()
            except Exception:                                  # never a reason to disturb the server
                log.exception("economy recorder")

    def tick(self):
        """A save counts as written when its size and time are the same on two looks. -> the rows added."""
        rows, pending = [], {}
        for path in saves_in(self.session.cfg.saves_dir):
            try:
                sig = signature(path)
                if sig in self.done:
                    continue
                if self.pending.get(path) != sig:
                    pending[path] = sig
                    continue
                row = self.store.ingest(path)
                if row is not None:
                    self.done.add(sig)
                    rows.append(row)
            except SaveError as exc:
                self.done.add(sig)
                log.info("economy recorder: %s", exc)
            except OSError:
                continue
        self.pending = pending
        return rows


def store_for(session, folder=None):
    """The record of the game's save folder. Saves of another ``folder`` are copies and get a record of their own: their
    file times would break the order in which the game wrote its saves."""
    path = os.path.join(session.cfg.artifacts_dir, "economy")
    own = folder is None or os.path.realpath(folder) == os.path.realpath(session.cfg.saves_dir)
    return EconomyStore(path if own else os.path.join(path, "copies"))


def start_recorder(session):
    """Start recording for a server process in test mode (HOI4_LIVE_ECONOMY=0 turns it off). -> Recorder or None."""
    if getattr(session, "mode", None) != "test" or os.environ.get("HOI4_LIVE_ECONOMY", "1") == "0":
        return None
    try:
        recorder = Recorder(session, store_for(session))
        recorder.start()
        return recorder
    except Exception:                                          # never a reason for the server not to start
        log.exception("economy recorder not started")
        return None
