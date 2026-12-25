"""Which country the player is and where a country's capital lies, with or without a save.

The current run's save is asked first (a capital can move during a game), the country's history file after it.
"""

import os
import re

from ..errors import ToolError
from ..gamedata import loc, scriptdb
from ..game import gamemode
from . import assemble
from .savefile import SaveFile


def player_tag(session):
    """The player's tag from the telemetry, else from the way this server started or loaded the game; or None."""
    known = session.telemetry.player() or getattr(session, "started_as", None)
    if not known and getattr(session, "started_country", None):
        known = session.started_as = tag_of_name(session, session.started_country)
    return known


def tag_of_name(session, name):
    """The one tag whose country is called `name` in the game's texts (`GER_fascism: "German Reich"`), or None."""
    rx = re.compile(rb'^[ \t]*([A-Z][A-Z0-9]{2})(?:_[A-Za-z]\w*)?:\d*[ \t]*"' + re.escape(name.strip().encode("utf-8"))
                    + rb'"', re.M | re.I)
    tags = set()
    for path in loc.for_session(session).files():
        try:
            with open(path, "rb") as f:
                tags.update(m.group(1).decode("ascii") for m in rx.finditer(f.read()))
        except OSError:
            continue
    tags = {t for t in tags if t.isupper() and history_file(session, t)}
    return tags.pop() if len(tags) == 1 else None


def history_file(session, tag):
    """The bytes of history/countries/<TAG> - *.txt, the last mod's file first; None without one."""
    for root in reversed(scriptdb.roots(session.cfg.game_dir, scriptdb.mods_for(session))):
        folder = os.path.join(root["path"], "history", "countries")
        if not os.path.isdir(folder):
            continue
        for name in os.listdir(folder):
            if name.upper().startswith((tag + " ", tag + "-")):
                return scriptdb.read_bytes(os.path.join(folder, name))
    return None


def _save(session):
    """Once we started or loaded a game, never borrow a different timeline's player or capital."""
    if getattr(session, "_game_mode_started_wall", None) is not None:
        current = gamemode.current(session, prefer_newer=True)
        if not current.get("known"):
            return None
        if current["source"] == "verified_save_or_load":
            return session._game_mode_save[0][0]
        return os.path.join(session.cfg.saves_dir, current["file"])
    return assemble.find_save(session, None, "latest")[0]


def of(session, tag):
    """Capital from a current save, else the country's history file."""
    try:
        path = _save(session)
        if path:
            with SaveFile(path, use_cache=False) as save:
                found = save.keys(f"countries/{tag}").get("scalars", {}).get("capital")
            if found:
                return int(found)
    except (OSError, ToolError, KeyError, ValueError):
        pass
    found = re.search(rb"^\s*capital\s*=\s*(\d+)", history_file(session, tag) or b"", re.M)
    return int(found.group(1)) if found else None


def of_player(session):
    """Capital state id of the player's country."""
    tag = player_tag(session)
    if not tag:
        try:
            path = _save(session)
            if path:
                with SaveFile(path, use_cache=False) as save:
                    tag = save.header().get("player")
        except (OSError, ToolError):
            pass
    found = of(session, tag) if tag else None
    if not found:
        raise ToolError("capital unknown: " + (f"neither a save nor the history file of {tag} names one" if tag else
                        "the player's country is not known. Pass the state's id or name as target, or start the game "
                        "with hoi4_new_game and its tag or country"), {"field": "target", "player": tag})
    return found
