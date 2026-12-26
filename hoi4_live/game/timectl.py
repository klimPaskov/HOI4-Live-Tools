"""Game time: read the date, pause/unpause, set the speed, and run a number of days while capturing popups.

Running state is decided from the screen: the top-bar date (which shows the hour) changes within a second at any
speed while time runs. The pixel cues in perception.topbar (stripes, speed icon) are used when calibrated.

run_days() in test mode arms the console command `pause_in_hours N` so the game stops itself exactly on time;
in campaign mode (no console) it polls the date and pauses when the target is reached. Popups that appear
while time runs are handled by the popup policy (see game.popups).
"""

import time

from .. import hotkeys
from ..errors import ToolError
from ..perception import popups as popups_mod
from ..perception import topbar
from . import console, mapmodes_layout


def read_date(session, img=None):
    img = session.grab() if img is None else img
    d = topbar.read_date(img, session.ocr)
    return d, img


def probe_running(session, wait=0.9, tries=5):
    """(running: bool|None, date, evidence). The speed icon decides: a green play arrow while time runs, an
    orange pause sign over hazard stripes while paused. A frame whose date cannot be read (the clock changes
    under the capture) is retried; only when the icon stays ambiguous is the clock compared across `wait` s."""
    last = None
    d = None
    for _ in range(tries):
        img = session.grab()
        state, ev = topbar.pause_state(img)
        d = topbar.read_date(img, session.ocr)
        if "error" in d:
            last = {"error": "date not readable", "date": d, "icon": ev}
            if d.get("unrecognised_month"):
                last.update(unrecognised_month=d["unrecognised_month"], known_months=d.get("known_months"))
            session.sleep(0.4)
            continue
        if state in ("paused", "running") and ev.get("icon") != "unknown":
            return state == "running", d, {"by": "icon", **ev}
        last = None
        session.sleep(0.3)
    if d is None or "error" in d:
        return None, d or {}, last or {"error": "date not readable"}
    session.sleep(wait)
    d2, img2 = read_date(session)
    if "error" in d2:
        return None, d2, {"error": "date not readable"}
    return topbar.date_key(d2) != topbar.date_key(d), d2, {"by": "clock", "before": d.get("hoi4"),
                                                           "after": d2.get("hoi4")}


def toggle_clock(session, want_running, read_state, settle):
    """The caller observed the opposite state. Wait for a queued key before considering a date-button click."""
    want, opposite = ("running", "paused") if want_running else ("paused", "running")
    widget = "pause_button_date_paused" if want_running else "pause_button_date"

    def verified():
        deadline = time.monotonic() + settle
        while time.monotonic() < deadline:
            time.sleep(0.25)
            if read_state(session) == want:
                return True
        return False

    if hotkeys.try_action(session, "topbar", widget, verified, fallback_key="space"):
        return True
    state = read_state(session)
    if state != opposite:
        return state == want
    return mapmodes_layout.click_button(session, "topbar", "topbar", widget, inset=(45, 12)) and verified()


def set_paused(session, paused=True, attempts=3, settle=6.0):
    """Set the desired state from a confirmed clock reading and return the final date."""
    running, d, ev = probe_running(session, tries=attempts)
    if running is None:
        raise ToolError(topbar.month_error(ev) or "cannot read the in-game date; is a game loaded and the interface shown?", ev)
    if running != paused:
        return d
    if toggle_clock(session, not paused, lambda s: topbar.pause_state(s.grab())[0], settle):
        d2, _ = read_date(session)
        return d2 if "error" not in d2 else d
    running, d, ev = probe_running(session)
    if running is None or running == paused:
        raise ToolError(f"could not {'pause' if paused else 'unpause'} the game", ev)
    return d


def set_speed(session, speed):
    """Read the speed bar, change only the missing steps and remember only an observed result."""
    speed = int(speed)
    if not 1 <= speed <= 5:
        raise ToolError("speed must be 1-5")
    def level():
        return topbar.speed_level(session.grab())

    def reached(target):
        for _ in range(4):
            session.sleep(0.1)
            if level() == target:
                return True
        return False

    got = level()
    step = f"button_speedstep{speed}"
    if got is not None and got != speed:
        if hotkeys.resolve(session, "topbar", step):
            hotkeys.try_action(session, "topbar", step, lambda: reached(speed))
        else:
            direction = 1 if speed > got else -1
            action, key = ("button_speedup", "add") if direction > 0 else ("button_speeddown", "subtract")
            for target in range(got + direction, speed + direction, direction):
                if not hotkeys.try_action(session, "topbar", action, lambda: reached(target), fallback_key=key):
                    break
        got = level()
    if got is not None and got != speed and mapmodes_layout.click_button(
            session, "topbar", "topbar", step, inset=(12, 4)):
        reached(speed)
        got = level()
    if got != speed:
        raise ToolError("could not verify the game speed on the speed bar", {"wanted": speed, "seen": got})
    session.calibration["speed"] = speed
    return speed


def _arm(session, hours, report):
    """Console `pause_in_hours N`: runs the clock now and stops it after N hours. False when the console failed."""
    try:
        console.run(session, [f"pause_in_hours {max(1, int(hours))}"], read=False)
        report["armed"] = report.get("armed", 0) + 1
        return True
    except ToolError as e:
        report["pause_in_hours_error"] = str(e)
        return False


def run_days(session, days=0, hours=0, popup_policy="first", speed=None, max_seconds=600, poll=None,
             use_console=True, on_popup=None):
    """Run the clock forward and stop paused. Returns a report dict with dates and handled popups. Whatever goes
    wrong while time runs (cancellation, an error), the game is paused again before the error is passed on."""
    try:
        return _run_days(session, days, hours, popup_policy, speed, max_seconds, poll, use_console, on_popup)
    except BaseException:
        try:
            set_paused(session, True)
        except Exception:
            pass
        raise


def _run_days(session, days, hours, popup_policy, speed, max_seconds, poll, use_console, on_popup):
    from . import popups as game_popups
    policy = game_popups.PopupPolicy.parse(popup_policy)
    total_hours = int(days) * 24 + int(hours)
    if total_hours <= 0:
        raise ToolError("days or hours must be positive")
    poll = poll or session.cfg["time"]["poll_seconds"]
    start, img = read_date(session)
    if "error" in start:
        raise ToolError(topbar.month_error(start) or "cannot read the in-game date before running time", start)
    h_start = topbar.hours(start)
    target = h_start + total_hours
    report = {"start": start["hoi4"], "requested_hours": total_hours, "popups": [], "polls": 0}
    # popups already open would be answered first
    handled = game_popups.handle_all(session, policy, img=img, phase="before")
    report["popups"] += handled
    if any(not r.get("answered", True) for r in handled):
        # a popup the policy leaves to the agent is open: do not start the clock
        report["stopped_on_popup"] = True
        final = set_paused(session, True)
        report.update({"end": final.get("hoi4"), "elapsed_hours": 0, "armed_pause_in_hours": False, "wall_seconds": 0})
        return report
    armed = False
    if speed:
        set_speed(session, speed)
    if use_console and session.mode == "test":
        # pause_in_hours starts the clock itself and stops it N hours later (verified live on 1.19): pressing
        # Space afterwards would pause a short step that already ended, or restart one that the game stopped.
        armed = _arm(session, total_hours, report)
    if not armed:
        set_paused(session, False)
    t0 = time.time()
    last = start
    stalled_since = None
    while True:
        session.check_cancel()
        session.report(f"running time: {last.get('hoi4')}")
        if time.time() - t0 > max_seconds:
            set_paused(session, True)
            report["timeout"] = True
            break
        session.sleep(poll)
        img = session.grab()
        report["polls"] += 1
        found = popups_mod.detect(img)
        if found and policy.mode != "ignore":
            set_paused(session, True)
            if policy.mode == "stop" and not policy.rules:
                report["stopped_on_popup"] = True
                report["popups"] += game_popups.describe(session, img, found)
                break
            recs = game_popups.handle_all(session, policy, phase="running")
            report["popups"] += recs
            if any(not r.get("answered", True) for r in recs):
                report["stopped_on_popup"] = True
                break
            if on_popup:
                on_popup(report)
            img = session.grab()
            d = topbar.read_date(img, session.ocr)
            if "error" not in d and topbar.hours(d) >= target:
                break
            if armed and "error" not in d:
                armed = _arm(session, target - topbar.hours(d), report)     # re-arm for the hours left
            if not armed:
                set_paused(session, False)
            continue
        d = topbar.read_date(img, session.ocr)
        if "error" in d:
            continue
        if topbar.date_key(d) == topbar.date_key(last):
            stalled_since = stalled_since or time.time()
            if time.time() - stalled_since > 4:
                # a notification window (focus completed ...) may have stopped the clock
                from . import panels
                for title in panels.dismiss_notices(session):
                    report["popups"].append({"kind": "notice", "title": title, "answered": "ok",
                                             "date": d.get("hoi4")})
                # stopped: pause_in_hours fired, or something paused the game
                if topbar.hours(d) >= target or (armed and topbar.hours(d) >= target - 1):
                    break
                if armed:
                    armed = _arm(session, target - topbar.hours(d), report)
                if not armed:
                    set_paused(session, False)
                stalled_since = None
        else:
            stalled_since = None
        last = d
        if topbar.hours(d) >= target:
            if not armed:
                set_paused(session, True)
                break
            if topbar.hours(d) >= target + 12:
                # pause_in_hours was armed but did not stop the game (the console may have dropped it)
                set_paused(session, True)
                report["armed_pause_missed"] = True
                break
    # final state: paused, with the date read again
    final = set_paused(session, True)
    report["end"] = final.get("hoi4")
    report["elapsed_hours"] = topbar.hours(final) - h_start
    report["armed_pause_in_hours"] = armed
    report["wall_seconds"] = round(time.time() - t0, 1)
    # popups that arrived exactly at the stop
    after = game_popups.handle_all(session, policy, phase="after")
    report["popups"] += after
    if any(not r.get("answered", True) for r in after):
        report["stopped_on_popup"] = True
    from . import panels
    for title in panels.dismiss_notices(session):
        report["popups"].append({"kind": "notice", "title": title, "answered": "ok", "date": report["end"]})
    return report
