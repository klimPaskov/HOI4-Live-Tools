"""Menus: the in-game pause menu, the Load/Save dialogs, the main menu and quitting. OCR finds every button by
its label, so the code does not depend on resolution or on where a mod moves the buttons."""

import difflib
import re
import time

from .. import hotkeys
from ..errors import ToolError
from ..perception import screen as screen_mod
from ..perception import uiprofile
from . import mapmodes_layout, ui

ESC_RX = re.compile(r"resume|save\s*game|load\s*game|game\s*options|playthrough|exit\s*to\s*menu|exit\s*game|"
                    r"^\W*close\W*$|settings|quit|surrender", re.I)


def _rx(section, name, vanilla, anchored=False):
    """The vanilla regex, or (a mod's interface profile) the vanilla regex or the mod's labels."""
    return uiprofile.pattern(section, name, vanilla, anchored)


def esc_menu_open(session, img=None):
    img, res = ui.ocr_screen(session, img, region=_center(session, img), scale=1.5)
    rx = uiprofile.active().section_rx(ESC_RX, "pause_menu")
    hits = [l.text for l in res.lines if rx.search(l.text)]
    return len(hits) >= 3, hits


def _center(session, img=None):
    w, h = session.window.size() if img is None else (img.shape[1], img.shape[0])
    return [int(w * 0.3), int(h * 0.15), int(w * 0.4), int(h * 0.7)]


def open_esc_menu(session, max_presses=6):
    """Open the pause menu. Escape can dismiss a panel or window on the way there."""
    ok, hits = esc_menu_open(session)
    if ok:
        return hits
    screen, action, fallback = "topbar", "menu_button", None
    if not hotkeys.resolve(session, screen, action):
        screen, action, fallback = "@engine", "menu", "esc"

    def opened():
        nonlocal ok, hits
        session.sleep(0.9)
        ok, hits = esc_menu_open(session)
        return ok

    def press(key):
        session.input.key(key)
        # A further Escape is safe only while a different, recognised child layer still covers the map.
        seen = set()
        if key == "esc" and screen == "@engine":
            for _ in range(max_presses - 1):
                if opened():
                    return
                state, _ = ui.classify(session)
                child = (state.get("panel"), (state.get("window") or {}).get("title"), state.get("console_open"))
                if not any(child) or child in seen:
                    return
                seen.add(child)
                session.input.key(key)

    if hotkeys.try_action(session, screen, action, lambda: ok or opened(), press=press, fallback_key=fallback):
        return hits
    ok, hits = esc_menu_open(session)
    if not ok and mapmodes_layout.click_button(session, "topbar", "topbar", "menu_button"):
        opened()
    if not ok:
        prof = uiprofile.active()
        labels = [v[2] for v in uiprofile.ANCHORS["pause_menu"].values()] + prof.section_extras("pause_menu")
        raise ToolError("the pause menu did not open: fewer than 3 of its buttons were recognised (looked for "
                        f"{labels}); if a mod renames them, add them to the mod profile (pause_menu)",
                        {"error": "pause_menu_unrecognised", "seen": hits, "anchors": labels})
    return hits


def close_esc_menu(session):
    ok, _ = esc_menu_open(session)
    if not ok:
        return

    def closed():
        session.sleep(0.8)
        return not esc_menu_open(session)[0]

    if hotkeys.try_action(session, "ingamemenu", "menu_close_button", closed, fallback_key="esc"):
        return
    ok, hits = esc_menu_open(session)
    if ok:
        ui.click_text(session, r"^\W*(close|resume)\W*$", region=_center(session))
        if not closed():
            raise ToolError("the pause menu did not close", {"seen": hits})


def clear_windows(session, max_presses=8):
    """Close every open window: Esc until the pause menu appears, then Esc once more to close it."""
    open_esc_menu(session, max_presses)
    close_esc_menu(session)


def _navigate(session, screen, action, label, arrived, **click):
    """Only for reversible navigation. Validate against the destination before finding a fresh source label."""
    def verified():
        for _ in range(4):
            session.sleep(0.6)
            if arrived():
                return True
        return False

    if hotkeys.try_action(session, screen, action, verified):
        return {"shortcut": action}
    return ui.click_text(session, label, **click)


def _single_player(session):
    return _navigate(session, "mainmenu_panel_bottom", "single_player_button",
                     _rx("main_menu", "single_player", r"single\s*player"),
                     lambda: ui.classify(session)[0]["screen"] == "single_player_menu")


def open_load_dialog(session):
    _navigate(session, "ingamemenu", "menu_load_button", _rx("pause_menu", "load_game", r"load\s*game"),
              lambda: ui.classify(session)[0]["screen"] == "load_screen")


def main_menu_load(session):
    """Main menu -> Single Player -> Load (button labels found by OCR)."""
    load_rx = _rx("main_menu", "load", r"^\W*load(\s*game)?\W*$", anchored=True)
    img, lines, res = ui.find_text(session, load_rx)
    if not lines:
        _single_player(session)
        session.sleep(2.5)
    _navigate(session, "mainmenu_single_player", "sp_load_button", load_rx,
              lambda: ui.classify(session)[0]["screen"] == "load_screen", retries=4)
    session.sleep(3.0)


SAVE_DATE_RX = re.compile(r"\d{1,2}:\d{2},?\s*\d{1,2}\s+[A-Za-z]{3,}")     # the year may wrap to the next line
SAVE_DATE_ANY_RX = re.compile(r"\d{1,2}:\d{2},?\s*\d{1,2}\s+[^\W\d_]{2,}")    # a mod's month names (uiprofile)


MONTHS = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October",
          "November", "December"]


def _date_rx(save_date):
    """The save list's date line for a header date '1936.1.1.12': '12:00, 1 January, 1936' (year may wrap)."""
    try:
        y, m, d = [int(x) for x in str(save_date).split(".")[:3]]
        h = int(str(save_date).split(".")[3]) if str(save_date).count(".") >= 3 else 0
    except (ValueError, IndexError):
        return None
    if not 1 <= m <= 12:
        return None
    prof = uiprofile.active()
    if prof.month_table() is None:
        return re.compile(rf"\b{h}:00,?\s*{d}\s+{MONTHS[m - 1]}", re.I)
    alts = "|".join(uiprofile.label_rx(x) for x in prof.long_month_alts(m))
    return re.compile(rf"\b{h}:00,?\s*{d}\s+(?:{alts})", re.I)


def _row_filename(session, x, y):
    """The file name in the tooltip of a save row ("Saved game filename: qa_show_cn.hoi4")."""
    from ..perception import tooltip
    d, _, _ = tooltip.read(session, x, y, wait=0.8)
    text = " ".join(d.get("lines") or [])
    m = re.search(r"([A-Za-z0-9_\-. ]+)\.ho[il1]4", text)
    return m.group(1).strip() if m else None, text


TOOLTIP_DATE_RX = re.compile(r"^\W*date\b", re.I)          # "Date: 12:00, 1 Jan, 1936" in a save row's tooltip
_FOLD = str.maketrans({"o": "0", "i": "1", "l": "1", "|": "1"})


_CLOCK_RX = re.compile(r"([\dSOIlB]{1,2})(:[\dSOIlB]{2},?\s*)([\dSOIlB]{1,2})(?=\s)")
_DIGITS = str.maketrans("SOIlB", "50118")


def _date_text(text):
    """A row's date line with letters read for digits in its hour and day put right ("S:OO, 6 March" -> "5:00, ...")."""
    def digits(m):
        hour, minutes, day = (part.translate(_DIGITS) for part in m.groups())
        return f"{int(hour)}{minutes}{int(day)}"  # the header date has no leading zeroes
    return _CLOCK_RX.sub(digits, text, count=1)


def _fold_name(text):
    """A save name as OCR can be compared by: lower case, letters and digits only, look-alikes folded."""
    return re.sub(r"[^a-z0-9]", "", (text or "").lower().replace("|", "l")).translate(_FOLD)


def _is_save(read, target, others, fuzzy=False):
    """Compare with the other folded names. If two saves fold alike, require the actual spelling."""
    if not read:
        return False
    if read.strip().casefold() == target.casefold():
        return True
    read, target = _fold_name(read), _fold_name(target)
    if not read or not target or target in others:
        return False
    if read == target:
        return True
    if not fuzzy or read in others:
        return False
    if read.startswith(target) or target.startswith(read):
        # A clipped or garbled suffix cannot distinguish saves such as A1 and A10.
        prefix = min(read, target, key=len)
        if any(o.startswith(prefix) for o in others):
            return False
    near = lambda name: difflib.SequenceMatcher(None, read, name).ratio()
    mine = near(target)
    return mine >= 0.75 and all(near(o) < mine for o in others)


def _missed(lines, more, region):
    """The lines of a second reading inside `region` that stand where the first one has none."""
    x0, y0, w, h = region
    return [m for m in more if x0 <= m.box[0] < x0 + w and y0 <= m.center[1] < y0 + h
            and not any(abs(m.center[1] - l.center[1]) < 8 and l.box[0] < m.box[0] + m.box[2]
                        and m.box[0] < l.box[0] + l.box[2] for l in lines)]


def _off_the_rows(session, local):
    """Move the cursor above the Local tab: over a row it opens a tooltip that covers the rows beside it."""
    if local:
        session.input.move(local.center[0], max(0, local.box[1] - 30))
        session.sleep(0.5)


def pick_save_in_dialog(session, base, save_date=None, max_scrolls=60, others=()):
    """Select the row of save `base` in the save list, scrolling when needed. Returns the clicked row.

    Windows OCR drops many save names (thin lowercase with underscores) but reads the dates well, so rows are
    found by the save's date (from its header) and told apart by the name line above the date, read again enlarged and
    compared with the names of the `others` in the folder; the row's tooltip, which can name the file, is the last
    resort. An exact name and matching date identify a row directly. The cursor leaves the list before every reading.
    The in-game dialog keeps its scroll position and may list hundreds of saves, so its scrollbar knob is dragged to
    the top first. Clicks go to the name, never to the row's right side (delete button)."""
    others = {_fold_name(o) for o in others if o.casefold() != base.casefold()}
    want = _date_rx(save_date) if save_date else None

    def matches_date(text):
        if not want:
            return True
        match = want.search(_date_text(text))
        if not match:
            return False
        # The year can wrap onto the next line. Check it when it is on this one.
        year = re.match(r",?\s*(\d{4})\b", match.string[match.end():])
        return not year or int(year[1]) == int(str(save_date).split(".")[0])

    seen_pages, seen_names = [], []
    local = None
    for i in range(max_scrolls + 1):
        session.check_cancel()
        _off_the_rows(session, local)
        session.sleep(0.5)
        img = session.grab()
        res = session.ocr.recognize(img, scale=1.5)
        tab = next((l for l in res.lines if re.fullmatch(r"\W*local\W*", l.text, re.I)), None)
        if tab and local is None:
            local = tab
            _off_the_rows(session, local)                   # the click that opened the list can rest on a row
            img = session.grab()
            res = session.ocr.recognize(img, scale=1.5)
        back = next((l for l in res.lines if re.fullmatch(r"\W*back(\s*to\s*menu)?\W*", l.text, re.I)), None)
        framed = bool(local and back and back.box[1] > local.box[1] + 100)
        in_game = framed and "menu" not in back.text.lower()
        if framed:
            # read the list between its Local/Cloud tabs and the Back button below it, closer
            x0 = max(0, local.box[0] - 60)
            y0 = local.box[1] + local.box[3] + 8
            region = [x0, y0, 330, back.box[1] - y0 - 8]
            wide, res = res, session.ocr.recognize(img, region=region, scale=2.5)
            res.lines = res.lines + _missed(res.lines, wide.lines, region)     # each scale drops other lines
        date_rx = SAVE_DATE_RX if uiprofile.active().month_table() is None else SAVE_DATE_ANY_RX
        dates = [l for l in res.lines if date_rx.search(_date_text(l.text)) and not TOOLTIP_DATE_RX.search(l.text)
                 and not (local and l.box[1] < local.box[1])]           # the scenario's own date stands above the list
        if i == 0 and in_game:
            bx = local.box[0] + 262
            t0, t1 = local.box[1] + 45, back.box[1] - 35
            col = img[t0:t1, bx - 6:bx + 7].max(2).mean(1)
            if col.size and float(col.max()) > 80 and int(col.argmax()) > 6:
                session.input.drag(bx, t0 + int(col.argmax()), bx, t0 - 10, seconds=0.5)
                session.sleep(0.6)
                continue
        if not dates:
            if i >= 5:
                raise ToolError("no save list found on screen", {"seen": [l.text for l in res.lines][:30]})
            session.sleep(1.0)
            continue
        # Even a plausible name must agree with the date. Check all names before accepting a fuzzy match.
        rows = [d for d in dates if matches_date(d.text)]
        page = [d.text for d in dates]
        direct = []
        for l in res.lines:
            if l in dates:
                continue
            below = [d for d in dates if 0 < d.box[1] - l.box[1] < 40 and abs(d.box[0] - l.box[0]) < 40]
            if below:
                page.append(l.text)  # two pages can show different saves made at the same time
                if _is_save(l.text, base, others) and any(d in rows for d in below):
                    direct.append(l)
        if len(direct) == 1:
            line = direct[0]
            return _click_row(session, *line.center, line.text, line.box, i, "name")
        # Compare the enlarged readings across this page. A guess must never beat an exact match or break a tie.
        exact, guesses = [], []
        for d in rows:
            x, y, _, h = d.box
            top = max(0, y - int(1.6 * h) - 4)
            line = session.ocr.recognize(img, region=[max(0, x - 6), top, 230, y - top], scale=3)
            name = " ".join(l.text for l in line.lines)
            seen_names.append(name)
            page.append(name)
            if _is_save(name, base, others):
                exact.append((x, y, name))
            elif want and not direct and _is_save(name, base, others, fuzzy=True):
                guesses.append((x, y, name))
        matches = exact or guesses
        if len(matches) == 1:
            x, y, name = matches[0]
            return _click_row(session, x + 40, y - 14, name, [x, y - 22, 160, 16], i, "date and name")
        tips = []
        for d in rows:
            x, y = d.box[0] + 40, d.box[1] - 14
            fname, _ = _row_filename(session, x, y)
            _off_the_rows(session, local)                   # its tooltip must be gone before the next row's appears
            if fname and _is_save(fname, base, others):
                tips.append((x, y, fname))
        if len(tips) == 1:
            x, y, fname = tips[0]
            return _click_row(session, x, y, fname, [x - 40, y - 8, 160, 16], i, "date and tooltip")
        if seen_pages and page == seen_pages[-1]:
            break                                           # the list stopped moving: end reached
        seen_pages.append(page)
        x = min(d.box[0] for d in dates) + 20
        y = int(sum(d.center[1] for d in dates) / len(dates))
        session.input.scroll(x, y, -3)
        session.sleep(0.5)
    raise ToolError(f"save '{base}' not found in the save list",
                    {"last_page": list(seen_pages[-1]) if seen_pages else [], "names_read": seen_names[-20:]})


def _click_row(session, x, y, text, box, scrolls, by):
    session.input.click(x, y)
    session.sleep(0.8)
    return {"text": text, "box": box, "scrolls": scrolls, "by": by}


def press_load_button(session):
    """Confirm the picked save. On the front-end load screen the save becomes the scenario and START begins it
    (the Load button there only toggles the list); the in-game dialog confirms with its Load button."""
    img, lines, res = ui.find_text(session, _rx("setup", "start", r"start"), exact=True)
    if lines:
        return ui.click_text(session, _rx("setup", "start", r"start"), exact=True, prefer="bottom", retries=2)
    return ui.click_text(session, r"load", exact=True, prefer="bottom", retries=3)


def save_via_dialog(session, name):
    """Pause menu -> Save Game -> the filename field (under "Saved game filename:") -> type the name -> Save
    (campaign mode, no console). Verified live on 1.19.2: the field must be clicked before typing."""
    def find_label():
        # the dialog sits in the centre; a crop reads its small label more reliably than the whole busy screen
        w, h = session.window.size()
        region = [int(w * 0.2), int(h * 0.1), int(w * 0.6), int(h * 0.8)]
        for scale in (1.5, 2.0):
            img, lines, _ = ui.find_text(session, r"saved\s*game\s*file\s*name", region=region, scale=scale)
            if lines:
                return lines
        return []

    lines = find_label()
    if not lines:
        from . import panels
        panels.dismiss_notices(session)         # a "National Focus Completed" window ignores Esc
        open_esc_menu(session)
        try:
            _navigate(session, "ingamemenu", "menu_save_button", _rx("pause_menu", "save_game", r"save\s*game"),
                      find_label)
        except ToolError:
            # OCR missed the label of the open pause menu (seen live, twice): the button sits at a fixed place
            if not esc_menu_open(session)[0]:
                raise
            w, h = session.window.size()
            session.input.click(w // 2, int(h * 0.35))
        session.sleep(1.5)
        for _ in range(4):                      # a busy game takes a few seconds to fill the save list
            lines = find_label()
            if lines:
                break
            session.sleep(1.0)
    if not lines:
        raise ToolError("the Save Game dialog did not open (no 'Saved game filename' label)")
    label = lines[0]
    fx, fy = label.center[0], label.box[1] + label.box[3] + 22
    session.input.click(fx, fy)
    session.sleep(0.3)
    session.input.key("end")
    session.input.key("backspace", times=60, delay=0.008)
    session.input.type_text(name)
    session.sleep(0.4)
    # the Save button sits under the field, right of Back
    region = [label.box[0] - 160, fy + 12, label.box[2] + 320, 60]
    ui.click_text(session, r"save", exact=True, prefer="bottom", retries=3, region=region, scale=2.0)
    session.sleep(1.0)
    _confirm_if_asked(session, [])            # "overwrite?" when the name exists
    close_esc_menu_if_open(session)


def close_esc_menu_if_open(session):
    close_esc_menu(session)


CONFIRM_RX = r"^\W*(yes|[o0]k|confirm|exit|quit|exit\s*game|exit\s*to\s*menu)\W*$"
START_RETRY_SECONDS = 30   # new_game clicks START again when the ready screen is still up after this long
START_MAX_RETRIES = 3      # ... at most this many more times, then it stops with an error (about 1 click in 5 is missed)

# A mod can replace the Select Country screen. These are the cues of its heading and of the button that confirms it.
# whole lines only, so a bookmark's description that says "pick a nation" is not taken for the heading
COUNTRY_HEADING_RX = (r"^\W*(select|choose|pick)\s*(your\s*|a\s*)?(country|nation)\W*$|"
                      r"^\W*(country|nation)\s*select(ion)?\W*$")
FORWARD_BUTTON_RX = r"(select\s*(country|nation)|play|continue|confirm|next|proceed|embark)"
# next to Back to menu, only these words give a mod's country screen away without its heading
STRONG_FORWARD_RX = r"(select\s*(country|nation)|confirm|proceed|embark)"


def _confirm_rx(vanilla):
    """A dialog's confirming button: the vanilla regex, plus the profile's `confirm` labels (whole lines)."""
    extra = uiprofile.active().confirm
    if not extra:
        return vanilla
    return "(?:" + vanilla + ")|" + "|".join(r"^\W*" + uiprofile.label_rx(x) + r"\W*$" for x in extra)


def pregame_stage(texts):
    """Which pre-game screen OCR lines show: 'select_country' (vanilla), 'select_scenario', 'ready' (START and Back
    to menu), 'custom_country' (a mod's own country screen: a country heading, or Back to menu with a confirming
    button) or None."""
    has = lambda rx: any(re.search(rx, t, re.I) for t in texts)
    back = _rx("setup", "back_to_menu", r"back\s*to\s*menu")
    if has(r"select\s*country") and has(r"other\s*countries|not\s*played"):
        return "select_country"
    scenario = _rx("setup", "select_scenario", r"select\s*scenario")
    # a mod's own heading for this screen (from its interface profile) is enough; the vanilla one needs its cue
    if has(scenario) and (scenario != r"select\s*scenario" or has(r"brief\s*history")):
        return "select_scenario"
    if has(_rx("setup", "start", r"^\W*start\W*$", anchored=True)) and has(back):
        return "ready"
    if has(_rx("setup", "select_country", COUNTRY_HEADING_RX)) or \
            (has(back) and has(r"^\W*" + STRONG_FORWARD_RX + r"\W*$")):
        return "custom_country"
    return None


def _wait_first_pregame_stage(session, timeout=90):
    """After New Game: the first pre-game screen that shows. Vanilla opens Select Scenario; a mod may skip it (one
    bookmark) or rename it and open its own country screen at once, so any pre-game screen ends the wait (a mod's
    own screen only once it is seen on two reads in a row)."""
    t0 = time.time()
    custom_seen = 0
    last = []
    while time.time() - t0 < timeout:
        session.check_cancel()
        img, res = ui.ocr_screen(session, scale=1.5)
        last = [l.text for l in res.lines]
        stage = pregame_stage(last)
        if stage in ("select_scenario", "select_country", "ready"):
            return stage
        custom_seen = custom_seen + 1 if stage == "custom_country" else 0
        if custom_seen >= 2:
            return stage
        session.sleep(1.5)
    raise ToolError(f"no pre-game screen appeared within {timeout} s after New Game",
                    {"error": "pregame_screen_missing", "seen": last[:25]})


def _wait_country_stage(session, timeout=120):
    """After the scenario is chosen: wait for the vanilla Select Country screen, the ready screen, or a mod's own
    country screen (seen on two reads in a row, so a half drawn frame does not count)."""
    t0 = time.time()
    custom_seen = 0
    last = []
    while time.time() - t0 < timeout:
        session.check_cancel()
        img, res = ui.ocr_screen(session, scale=1.5)
        last = [l.text for l in res.lines]
        stage = pregame_stage(last)
        if stage in ("select_country", "ready"):
            return stage
        custom_seen = custom_seen + 1 if stage == "custom_country" else 0
        if custom_seen >= 2:
            return stage
        session.sleep(1.5)
    raise ToolError(f"no country screen appeared within {timeout} s after the scenario was chosen",
                    {"error": "country_screen_missing", "seen": last[:25]})


def _custom_country(session, country):
    """A mod's own country screen: click the country by name when asked, then the button that confirms it."""
    steps = []
    if country:
        rx = re.escape(country) if not any(c in country for c in r"\^$[]()|*+?") else country
        try:
            steps.append(ui.click_text(session, rx, retries=3))
        except ToolError as exc:
            raise ToolError(f"this mod has its own Select Country screen and '{country}' was not found on it. Click "
                            "the country by hand (hoi4_click), then call hoi4_new_game again: it continues from the "
                            "ready screen.", {"error": "custom_country_screen", "seen": exc.details.get("seen")})
        session.sleep(1.0)
    try:
        steps.append(ui.click_text(session, FORWARD_BUTTON_RX, exact=True, prefer="bottom", retries=2))
    except ToolError as exc:
        raise ToolError("this mod has its own Select Country screen and no button that confirms it was found. Choose "
                        "the country and confirm by hand (hoi4_click), then call hoi4_new_game again: it continues "
                        "from the ready screen.", {"error": "custom_country_screen", "seen": exc.details.get("seen")})
    return steps


def _rest_cursor_above_dialog(session):
    """Move the cursor off a centred dialog before reading it. With -debug the GUI inspector shows a tooltip for
    the element under the cursor, and after an Exit Game click that tooltip covered the confirmation's OK button
    (seen live on 1.19.4.1: hoi4_shutdown then waited without confirming)."""
    w, h = session.window.size()
    session.input.move(int(w * 0.5), int(h * 0.12))
    session.sleep(0.4)


def _confirm_if_asked(session, before_texts):
    """Click the confirmation button of a dialog that appeared after an exit button, if any."""
    session.sleep(1.2)
    _rest_cursor_above_dialog(session)
    img, res = ui.ocr_screen(session, scale=1.5)
    new = [l for l in res.lines if l.text not in before_texts and re.search(_confirm_rx(CONFIRM_RX), l.text, re.I)]
    if not new:
        # short button labels ("OK") are missed at full-screen scale: read the centre of the screen closer
        h, w = img.shape[:2]
        region = [int(w * 0.25), int(h * 0.2), int(w * 0.5), int(h * 0.6)]
        img, res = ui.ocr_screen(session, img, region=region, scale=2.5)
        new = [l for l in res.lines if re.search(_confirm_rx(r"^\W*([o0]k|yes|confirm)\W*$"), l.text, re.I)]
    if new:
        x, y = new[-1].center
        session.input.click(x, y)
        session.sleep(1.0)
        return new[-1].text
    return None


OVERVIEW_TAB_RX = re.compile(r"playthrough\s*overview", re.I)
STATS_SCREEN_RX = re.compile(r"statistic|score", re.I)
OVERVIEW_EXIT_CLICKS = 3


OVERVIEW_EXIT_RX = r"exit\s*(?:to|\Wo|t\W)\s*menu"      # live OCR read the button as "Exit*o Menu" at 1.5x
OVERVIEW_OCR_SCALES = (2.0, 3.0)


def _click_overview_exit(session):
    """Click Exit to Menu on the Playthrough Overview window (1.19.4.2 shows it after a resignation: tabs Playthrough
    Overview, Awards and Statistics). Only when that window is up, so the pause menu's own button is never mistaken
    for it. The small button label needs 2x or 3x OCR (1.5x misread it live), so those scales are tried in turn.
    Returns the clicked line's text or None."""
    for scale in OVERVIEW_OCR_SCALES:
        img, lines, res = ui.find_text(session, OVERVIEW_EXIT_RX, exact=True, scale=scale)
        if not any(OVERVIEW_TAB_RX.search(l.text) for l in res.lines):
            return None                                   # that window is not up: never click another Exit to Menu
        if lines:
            x, y = sorted(lines, key=lambda l: -l.box[1])[0].center
            session.input.click(x, y)
            return lines[0].text
    return None


def quit_to_main_menu(session, timeout=240):
    """Pause menu -> Exit to Menu -> OK (Resign Game) -> the end screen (the statistics screen's Quit, or on 1.19.4.2
    the Playthrough Overview window's Exit to Menu) -> main menu. Never touches the pause menu's Wiki button (it
    opens a browser)."""
    hits = open_esc_menu(session)
    ui.click_text(session, _rx("pause_menu", "exit_to_menu", r"exit\s*to\s*menu"))
    confirmed = _confirm_if_asked(session, hits)
    t0 = time.time()
    clicked_quit = False
    overview_clicks = 0
    while time.time() - t0 < timeout:
        session.check_cancel()
        ok, texts = main_menu_visible(session)
        if ok:
            return {"confirmed": confirmed, "statistics_quit": clicked_quit, "overview_exit": overview_clicks > 0,
                    "seconds": round(time.time() - t0)}
        if overview_clicks < OVERVIEW_EXIT_CLICKS and _click_overview_exit(session):
            overview_clicks += 1
            session.sleep(3)
            continue
        if not clicked_quit:
            img, lines, res = ui.find_text(session, r"quit", exact=True, scale=1.5)
            # Quit is also a button of the main menu, which is still being drawn for a moment after the resignation
            # and is not recognised yet: clicking it there exits the game (seen live on 1.19.4.2). Only the
            # statistics screen's own Quit counts.
            if lines and any(STATS_SCREEN_RX.search(l.text) for l in res.lines):
                x, y = sorted(lines, key=lambda l: -l.box[1])[0].center
                session.input.click(x, y)
                clicked_quit = True
        session.sleep(3)
    raise ToolError("the main menu did not appear after exiting the game")


def _click_ok(session):
    """Click the OK / Yes button of a modal dialog in the centre of the screen. Returns its label or None."""
    _rest_cursor_above_dialog(session)
    img = session.grab()
    h, w = img.shape[:2]
    region = [int(w * 0.25), int(h * 0.2), int(w * 0.5), int(h * 0.6)]
    img, res = ui.ocr_screen(session, img, region=region, scale=2.5)
    hit = [l for l in res.lines if re.search(_confirm_rx(r"^\W*([o0]k|yes|confirm)\W*$"), l.text, re.I)]
    if not hit:
        return None
    session.input.click(*hit[-1].center)
    session.sleep(1.0)
    return hit[-1].text


def quit_to_desktop(session):
    """Pause menu -> Exit Game (-> confirm), the game's own exit flow. An exit confirmation that is already open
    (a previous attempt) is confirmed directly: that dialog ignores Esc."""
    state, _ = ui.classify(session)
    if state["screen"] == "main_menu":
        clicked = ui.click_text(session, _rx("main_menu", "quit", r"quit"), exact=True)
        return {"exit_requested": True, "from": "main_menu", "clicked": clicked}
    img, res = ui.ocr_screen(session, region=_center(session), scale=1.5)
    if any(re.search(r"sure you want to exit", l.text, re.I) for l in res.lines):
        return {"confirmed": _click_ok(session), "dialog_was_open": True}
    hits = open_esc_menu(session)
    ui.click_text(session, _rx("pause_menu", "exit_game", r"exit\s*game"))
    confirmed = _confirm_if_asked(session, hits)
    return {"confirmed": confirmed}


def main_menu_visible(session, img=None):
    img, res = ui.ocr_screen(session, img, scale=1.0)
    if not res.lines:
        _, res = ui.ocr_screen(session, img, scale=1.5)
    texts = [l.text for l in res.lines]
    if any(re.search(r"single\s*player", t, re.I) for t in texts):
        return True, texts
    return uiprofile.active().main_menu_hits(texts)[0], texts


def main_menu_anchor_labels():
    """Every label the main menu is recognised by: the vanilla ones and the active profile's."""
    prof = uiprofile.active()
    out = ["Single Player"]
    for x in prof.main_menu_anchors():
        if x not in out:
            out.append(x)
    return out


def near_main_menu(texts):
    """Whether a line reads like a main-menu label, misread: a garbled "Single Player" (or a mod anchor) is not a
    screen positively read as something else. Each line is compared with each label, whole and word by word."""
    from difflib import SequenceMatcher

    def norm(t):
        return re.sub(r"[^a-z0-9 ]+", "", t.lower()).strip()

    labels = [norm(a) for a in main_menu_anchor_labels()]
    for t in texts:
        line = norm(t)
        if not line:
            continue
        words = line.split()
        for label in labels:
            if label and SequenceMatcher(None, line, label).ratio() >= 0.6:
                return True
            for w in label.split():
                if len(w) >= 4 and any(SequenceMatcher(None, x, w).ratio() >= 0.75 for x in words):
                    return True
    return False


def main_menu_unrecognised(texts, data=None):
    """The ToolError of a launch whose screen settled without any main-menu anchor (a mod's own main menu)."""
    anchors = main_menu_anchor_labels()
    details = dict(data or {})
    details.update({"error": "main_menu_unrecognised", "anchors": anchors, "seen": list(texts)[:25],
                    "ui_profile": uiprofile.summary()})
    return ToolError(f"main menu not recognised: none of the anchors {anchors} seen on the settled screen; if a mod "
                     "replaces the main menu, add labels it shows to the mod profile (main_menu.anchors, see "
                     "docs/LEGACY_WINDOWS_USAGE.md)", details)


def _wait_text(session, pattern, timeout=60, exact=False, scale=1.5):
    t0 = time.time()
    while time.time() - t0 < timeout:
        session.check_cancel()
        img, lines, res = ui.find_text(session, pattern, exact=exact, scale=scale)
        if lines:
            return lines
        session.sleep(1.5)
    raise ToolError(f"'{pattern}' did not appear within {timeout} s")


def review_setup_rules(session, reset=False):
    """Open only the ready screen's rules dialog; optionally use its normal Reset.

    Keep the dialog evidence and return to ready. A button click is not a
    complete structured readback of every rule, so report that limit explicitly.
    """
    _, ready, _ = ui.find_text(session, _rx("setup", "start", r"start"), exact=True)
    _, back, _ = ui.find_text(session, r"back\s*to\s*menu")
    if not ready or not back:
        raise ToolError("game rules inspection requires the pre-game ready screen")
    steps = [ui.click_text(session, r"custom\s*game\s*rules", exact=True)]
    _wait_text(session, r"load\s*preset", 15)
    if reset:
        steps.append(ui.click_text(session, r"reset", exact=True))
        session.sleep(0.5)
    img, res = ui.ocr_screen(session, scale=1.5)
    evidence = session.artifact(img, "setup_rules")
    steps.append(ui.click_text(session, r"apply", exact=True))
    _wait_text(session, _rx("setup", "start", r"start"), 15, exact=True)
    return {"steps": steps, "reset_requested": reset, "screen": evidence,
            "visible_text": [line.text for line in res.lines],
            "all_rule_values_verified": False}


def new_game(session, country=None, bookmark=None, timeout=600, start=True):
    """Main menu -> Single Player -> New Game -> Select Scenario (optional bookmark by its label, e.g. '1939')
    -> Select Country (a major by its name; the default selection otherwise) -> START -> map.

    start=False returns at the ready screen for rules review before starting.
    Minor countries have no name on that screen (flags only); start as a major and switch with the console
    `tag` command in test mode, or pick on the map in a later phase.

    A mod's own country screen (a total conversion replaces Select Country) is recognised by its heading or by a
    confirming button next to Back to menu: the country is clicked by name when it is asked for, then the
    confirming button. When that screen has neither, the call stops with `custom_country_screen` and the screen's
    text, and a later call continues from the ready screen once the country is chosen by hand.
    START is clicked again up to START_MAX_RETRIES times when the ready screen stays up."""
    from ..perception import topbar
    steps = []

    def stage():
        state, img = ui.classify(session)
        if state["screen"] in ("main_menu", "single_player_menu"):
            return state["screen"]
        img, res = ui.ocr_screen(session, img, scale=1.5)
        all_text = [l.text for l in res.lines]
        return pregame_stage(all_text) or state["screen"]

    st = stage()
    for _ in range(4):
        # the menu fades in after hoi4_launch reports it, and a half-drawn frame reads as unknown
        if st not in ("unknown", "loading"):
            break
        session.sleep(2.0)
        st = stage()
    steps.append({"stage": st})
    if st == "main_menu":
        steps.append(_single_player(session))
        session.sleep(2.5)
        st = "single_player_menu"
    if st == "single_player_menu":
        steps.append(_navigate(session, "mainmenu_single_player", "sp_new_button",
                               _rx("main_menu", "new_game", r"new\s*game"),
                               lambda: stage() in ("select_scenario", "select_country", "custom_country", "ready")))
        st = _wait_first_pregame_stage(session, 90)
        steps.append({"stage": st})
    if st == "select_scenario":
        if bookmark:
            steps.append(ui.click_text(session, bookmark, retries=3))
            session.sleep(1.0)
        steps.append(_navigate(session, "gamesetup_scenario_window", "select_button",
                               _rx("setup", "select_scenario", r"select\s*scenario"),
                               lambda: stage() in ("select_country", "custom_country", "ready"), prefer="bottom"))
        st = _wait_country_stage(session, 120)
    selected = None
    if st == "select_country":
        if country:
            rx = re.escape(country) if not any(c in country for c in r"\^$[]()|*+?") else country
            steps.append(ui.click_text(session, rx, retries=3))
            selected = country
            session.sleep(1.0)
        steps.append(_navigate(session, "gamesetup_interesting_countries_window", "select_button",
                               _rx("setup", "select_country", r"select\s*country"),
                               lambda: stage() == "ready", prefer="bottom"))
        _wait_text(session, _rx("setup", "start", r"start"), 120, exact=True)
        st = "ready"
    if st == "custom_country":
        steps.extend(_custom_country(session, country))
        selected = country
        _wait_text(session, _rx("setup", "start", r"start"), 120, exact=True)
        st = "ready"
    if st != "ready":
        raise ToolError(f"new_game starts from the main menu or a pre-game screen (now: {st})")
    if country and steps[0]["stage"] == "ready":
        steps.append({"note": f"the ready screen was already up: the country '{country}' was not applied"})
    if not start:
        return {"steps": steps, "prepared": True, "started": False, "stage": "ready"}
    from . import gamemode
    gamemode.begin_run(session)
    steps.append(ui.click_text(session, _rx("setup", "start", r"start"), exact=True, prefer="bottom"))
    t0 = last_click = time.time()
    retries = 0
    while time.time() - t0 < timeout:
        session.check_cancel()
        d = topbar.read_date(session.grab(), session.ocr)
        if "error" not in d:
            session.started_country = selected
            return {"steps": steps, "date": d["hoi4"], "seconds": round(time.time() - t0), "start_retries": retries}
        if time.time() - last_click > START_RETRY_SECONDS and stage() == "ready":
            # on 1.19.4.1 about one START click in five did not register and the ready screen stayed up
            if retries >= START_MAX_RETRIES:
                raise ToolError(f"START was clicked {retries + 1} times and the ready screen is still up. Something "
                                "on this screen blocks the game from starting (a custom game rule, or a mod dialog); "
                                "take a screenshot and look.", {"error": "start_not_registered", "steps": steps})
            retries += 1
            steps.append(ui.click_text(session, _rx("setup", "start", r"start"), exact=True, prefer="bottom"))
            last_click = time.time()
        session.report(f"starting the game ({int(time.time() - t0)} s)")
        session.sleep(3)
    raise ToolError("the new game did not reach the map", {"steps": steps})
