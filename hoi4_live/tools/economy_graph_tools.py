"""hoi4_economy_graph: the industry of several countries over a test run, as a picture and a CSV (test mode).

One call. The numbers come from the game's plain-text saves: the ones in the save folder now, plus those the server
recorded while it ran (``analytics/saves_economy.py``, ``Recorder``). Nothing on screen is touched and no save is changed."""

import csv
import os
import re
import time
import uuid

from ..analytics import economy_chart as chart, gamehour, saves_economy as eco
from ..errors import ToolError
from .registry import ToolResult, tool

DEFAULT_COUNTRIES = 6
METRICS = {
    "factories": ("Factories per country", "civilian + military + dockyards in owned states"),
    "civilian": ("Civilian factories per country", "in owned states"),
    "military": ("Military factories per country", "in owned states"),
    "dockyards": ("Dockyards per country", "in owned states"),
    "ic": ("Industrial capacity (IC) per country", "working factories \u00d7 line efficiency \u00d7 factory speed, per day"),
}
EXACT = "Building levels in owned states. Trade or subjects can make the game's own factory count differ."
ESTIMATE = ("estimate, NOT calibrated: working factories x the efficiency of their lines x the powered factory speed of the "
            "defines; country and equipment modifiers are left out")


def _value(row, metric, speeds):
    if metric == "ic":
        return eco.estimate(row, speeds)
    return sum(row.get(k, 0) for k in {"factories": ("civ", "mil", "dock"), "civilian": ("civ",),
                                       "military": ("mil",), "dockyards": ("dock",)}[metric])


def _settings(session):
    """{key: value} of the lines of settings.txt that decide whether a readable save is written."""
    try:
        with open(session.cfg.settings_path, encoding="utf-8", errors="replace") as f:
            text = f.read()
    except OSError:
        return {}
    return dict(re.findall(r'^\s*(save_as_binary|autosave)\s*=\s*"?(\w+)', text, re.M))


def _how_to(session, settings):
    """What the user sets to get readable saves (the server never edits settings.txt itself)."""
    todo = []
    if settings.get("save_as_binary", "yes") != "no":
        todo.append("close the game, set save_as_binary=no in %s and start the game again" % session.cfg.settings_path)
    if settings.get("autosave", "MONTHLY").upper() != "MONTHLY":
        todo.append('set the autosave to monthly in the game\'s options (now "%s")' % settings["autosave"])
    return "; ".join(todo) + (". This server does not edit settings.txt." if todo else "")


def _unreadable(session, exc):
    if exc.code == "multiplayer":
        return ToolError(str(exc), {"error": exc.code})
    settings = _settings(session)
    if exc.code in ("binary", "compressed"):
        how = _how_to(session, settings) if settings.get("save_as_binary", "yes") != "no" else (
            "settings.txt already says save_as_binary=no: this save is older than that setting, or the game is an Ironman "
            "game (always binary). Let the next autosave pass, or save with hoi4_save")
        return ToolError("%s; the graph needs a plain-text save. %s" % (exc, how),
                         {"error": "binary_save", "settings": session.cfg.settings_path, "how_to": how})
    return ToolError(str(exc), {"error": exc.code})


def _choose(session, wanted):
    """(folder, head of the save that names the game). Default: the newest save."""
    folder = session.cfg.saves_dir
    path = None
    if wanted and wanted != "latest":
        path = wanted if os.path.isabs(wanted) else os.path.join(folder, wanted)
        if not os.path.exists(path) and not path.lower().endswith(".hoi4"):
            path += ".hoi4"
        if not os.path.exists(path):
            raise ToolError("no save or folder %s" % path, {"field": "save"})
        folder = path if os.path.isdir(path) else os.path.dirname(path)
    if path is None or os.path.isdir(path):
        found = eco.saves_in(folder)
        path = found[-1] if found else None
    if path is None:
        how = _how_to(session, _settings(session))
        raise ToolError("no save in %s. Let one autosave pass or save with hoi4_save. %s" % (folder, how),
                        {"error": "no_save", "how_to": how})
    try:
        head = eco.read_head(path)
    except eco.SaveError as exc:
        raise _unreadable(session, exc)
    return folder, head


def _names(session, tags, about, given):
    """{tag: name}: the caller's name, the country's current name in the game and the mods, or the tag."""
    keys = {}
    for t in tags:
        a = about.get(t, {})
        bases = [b for b in (a.get("cosmetic"), t) if b]
        keys[t] = [k for b in bases for k in ("%s_%s" % (b, a["ideology"]) if a.get("ideology") else None, b) if k]
        if a.get("original") and a["original"] != t:
            keys[t] += [k for k in ("%s_%s" % (a["original"], a.get("ideology")), a["original"])]
    try:
        from ..gamedata import loc
        found = loc.for_session(session).get_many([k for ks in keys.values() for k in ks])
    except Exception:                                          # a name is never worth the graph
        found = {}
    out = {}
    for t in tags:
        key = next((k for k in keys[t] if found.get(k)), None)
        name = found.get(key, t)
        if key and about.get(t, {}).get("original") not in (None, t) and key.startswith(about[t]["original"]):
            name = "%s (%s)" % (name, t)                       # a civil-war side has its parent's name
        out[t] = given.get(t) or name
    return out


def _csv_text(value):
    """Keep a name from a mod or caller literal when a spreadsheet opens the CSV."""
    if value.lstrip().startswith(("=", "+", "-", "@", "＝", "＋", "－", "＠")) or value.startswith(("\t", "\r", "\n")):
        return "'" + value
    return value


def _write_csv(path, saves, tags, names, speeds):
    head = ["date", "tag", "country", "factories", "civilian_factories", "military_factories", "dockyards",
            "military_factories_working", "dockyards_working", "ic_estimate_uncalibrated"]
    with open(path, "w", encoding="utf-8-sig", newline="") as f:      # with the mark Excel needs for accents
        w = csv.writer(f)
        w.writerow(head)
        for s in saves:
            for t in tags:
                r = s["countries"].get(t, {})
                w.writerow([_iso(s["hour"]), _csv_text(t), _csv_text(names[t]), _value(r, "factories", None),
                            r.get("civ", 0), r.get("mil", 0),
                            r.get("dock", 0), "%g" % r.get("mil_used", 0), "%g" % r.get("dock_used", 0),
                            eco.estimate(r, speeds) if speeds else ""])


def _iso(hour):
    return "%04d-%02d-%02d" % tuple(int(x) for x in gamehour.text(hour).split(".")[:3])


def _month_list(months):
    named = ["%s %s" % (chart.MONTHS[int(m.split(".")[1]) - 1], m.split(".")[0]) for m in months]
    return ", ".join(named[:6]) + (" and %d more" % (len(named) - 6) if len(named) > 6 else "")


@tool("hoi4_economy_graph",
      "Industry graph of several countries over a test run: a 1920x1080 PNG line chart and a CSV from the game's "
      "plain-text saves, in one call (test mode; no screen, no input). Default: the six largest producers and the player, "
      "all factories. While the server runs in test mode it keeps the numbers of every autosave, so a graph over years "
      "works although the game keeps only a few saves; the answer names the months without a save. With one save it draws "
      "a bar per country. The graph counts factories in owned states. Trade or subjects can change the game's own "
      "count. The metric ic is an uncalibrated "
      "estimate and is marked so in the picture, the CSV and the answer. Works with tags and countries of mods. Needs "
      "save_as_binary=no in settings.txt; saves are only read.",
      {"properties": {
          "countries": {"type": "array", "items": {"type": "string", "pattern": "^[A-Za-z][A-Za-z0-9]{2}$"},
                        "minItems": 1, "maxItems": chart.MAX_COUNTRIES,
                        "description": "country tags, also a mod's (ABC, D01); default the largest producers and the player"},
          "metric": {"type": "string", "enum": list(METRICS), "default": "factories",
                     "description": "what the picture shows (the CSV always has every column)"},
          "names": {"type": "object", "additionalProperties": {"type": "string"},
                    "description": "names for the legend, e.g. {\"ABC\": \"Example Republic\"}; default the game's and mods' own"},
          "save": {"type": "string", "default": "latest",
                   "description": "whose game to draw: latest, a save's name, or the path of a save or of a folder with "
                                  "copies of saves"}}},
      family="testmode", lock="none", test_only=True,
      examples=[{"args": {}, "note": "the largest producers and the player"},
                {"args": {"countries": ["GER", "ENG", "ABC"], "metric": "military", "names": {"ABC": "Example Republic"}}}])
def hoi4_economy_graph(session, args):
    started = time.time()
    metric = args.get("metric") or "factories"
    folder, head = _choose(session, args.get("save"))
    store, own = eco.store_for(session, folder), eco.store_for(session)
    problems, others = store.collect(folder, head["game"], getattr(session, "report", None))
    saves, abandoned = store.history(head["game"]) if store.folder == own.folder else (store.copies(folder, head["game"]), [])
    if not saves:
        raise ToolError("no save could be read: " + "; ".join("%s: %s" % p for p in problems),
                        {"error": "unreadable_saves", "left_out": problems})
    from ..gamedata import scriptdb
    speeds = eco.factory_speeds(session.cfg.game_dir, scriptdb.mods_for(session))
    if metric == "ic" and not speeds:
        raise ToolError("the IC estimate needs the game's common/defines, and none were found in %s; the factory metrics "
                        "work without them" % session.cfg.game_dir, {"error": "no_defines", "field": "metric"})

    last, player = saves[-1], saves[-1]["player"]
    known = {t for s in saves for t in s["countries"]}
    if args.get("countries"):
        tags = list(dict.fromkeys(t.upper() for t in args["countries"]))
        absent = [t for t in tags if t not in known]
        if absent:
            raise ToolError("%s: no factory in any save of this game (%d read). Countries with factories: %s"
                            % (", ".join(absent), len(saves), ", ".join(sorted(known))), {"field": "countries"})
    else:
        ranked = sorted(last["countries"], key=lambda t: (-_value(last["countries"][t], metric, speeds), t))
        tags = ranked[:DEFAULT_COUNTRIES]
        if player in known and player not in tags:
            tags.append(player)
    about = {}
    for s in saves:
        about.update(s["about"])
    names = _names(session, tags, about, {k.upper(): v for k, v in (args.get("names") or {}).items()})

    series = []
    for t in tags:
        # A country can own factories and have zero dockyards. Keep that zero on the line.
        start = next(i for i, s in enumerate(saves) if t in s["countries"])
        points = [(s["hour"], _value(s["countries"].get(t, {}), metric, speeds)) for s in saves[start:]]
        dashed = {i for i in range(1, len(points))
                  if eco.missing_months([gamehour.text(points[i - 1][0]), gamehour.text(points[i][0])])}
        series.append({"tag": t, "name": names[t], "points": points, "dashed": dashed})

    missing = eco.missing_months([s["date"] for s in saves])
    first_day, last_day = chart.date_text(saves[0]["hour"]), chart.date_text(last["hour"])
    title, what = METRICS[metric]
    single = len(saves) == 1
    count = "1 save" if single else "%d saves" % len(saves)
    subtitle = "%s, %s" % (what, last_day if single else "%s to %s" % (first_day, last_day))
    notes = ["%s from %s of one test game." % ("Estimated" if metric == "ic" else "Counted", count)]
    if metric != "ic":
        notes[0] += " Trade or subjects can change the game's own count."
    if single:
        notes.append("Only one save so far: bars for one day, lines from the second save on.")
    elif missing:
        notes.append("Dashed: no save for %s." % _month_list(missing))
    picture = (series, title, subtitle[0].upper() + subtitle[1:], notes, metric == "ic")
    image = chart.bars(*picture) if single else chart.lines(*picture, first_hour=saves[0]["hour"])

    stem = session.artifact_path("economy_%s_%s_%s" % (metric, _iso(last["hour"]), uuid.uuid4().hex[:12]))
    image.save(stem + ".png", format="PNG")
    _write_csv(stem + ".csv", saves, tags, names, speeds)
    data = {"picture": os.path.abspath(stem + ".png"), "csv": os.path.abspath(stem + ".csv"), "metric": metric,
            "metric_is": ESTIMATE if metric == "ic" else EXACT,
            "csv_column_ic_estimate_uncalibrated": ESTIMATE if speeds else "empty: no defines found",
            "dates": {"first": _iso(saves[0]["hour"]), "last": _iso(last["hour"]), "saves": len(saves)},
            "months_missing": missing, "player": player,
            "countries": [{"tag": s["tag"], "name": s["name"], "first": s["points"][0][1], "last": s["points"][-1][1]}
                          for s in series],
            "seconds": round(time.time() - started, 1)}
    if not head["has_id"]:
        data["no_game_id"] = "this save names no game, so no other save was joined with it"
    if others:
        newest = ["%s: %s, %s" % (h["file"], h["player"], h["date"]) for h in others.values()][::-1]
        data["other_games"] = {"count": len(newest), "newest_saves": newest[:5],
                               "how": "each is a game of its own and not in this graph; draw one with save=<its name>"}
    if problems:
        data["saves_left_out"] = ["%s: %s" % p for p in problems]
    if abandoned:
        data["dates_left_out"] = {"dates": abandoned, "why": "an older save was loaded, so these belong to a history the "
                                                             "game left"}
    if missing:
        data["why_missing"] = ("no save of these months was seen: the server was not running in test mode then, or the game "
                               "autosaves less than monthly. " + _how_to(session, _settings(session))).strip()
    if single:
        data["next"] = ("One save, so the picture has bars. Let time run while this server is up in test mode: it keeps the "
                        "numbers of every autosave, and the same call then draws lines. " +
                        _how_to(session, _settings(session))).strip()
    summary = "%s, %s, %s. Picture: %s  CSV: %s" % (title, last_day if single else first_day + " to " + last_day, count,
                                                    data["picture"], data["csv"])
    if missing:
        summary += "  No save for: %s." % _month_list(missing)
    if metric == "ic":
        summary += "  IC is an uncalibrated ESTIMATE."
    out = ToolResult(summary, data)
    if getattr(session, "image_mode", "all") == "all":
        with open(data["picture"], "rb") as f:
            out.add_image(f.read())
    return out
