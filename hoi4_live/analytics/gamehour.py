"""The game's raw hour and its date text (INCREMENT-1 section 4).

HOI4 has a 365-day year (no 29 February) and shows hours 1..24; the raw hour is
``((year + 5000) * 365 + day_of_year) * 24 + (hh - 1)``, the same value the native
calendar uses (``native/src/calendar.rs``, EPOCH 43_800_000 = year 0).
"""

from ..game_calendar import DAYS_BEFORE_MONTH, DAYS_IN_MONTH, date_parts, day_number

YEAR_OFFSET = 5000


def hour(text):
    """``"YYYY.MM.DD.HH"`` (HH 1..24; ``YYYY.M.D`` accepted, HH defaults to 1) -> raw game hour."""
    if not isinstance(text, str):
        raise ValueError("game date must be text: %r" % (text,))
    parts = text.strip().split(".")
    if len(parts) == 3:
        parts.append("1")
    if len(parts) != 4:
        raise ValueError("game date must be YYYY.MM.DD.HH: %r" % (text,))
    try:
        y, m, d, h = (int(p) for p in parts)
    except ValueError:
        raise ValueError("game date must be numeric: %r" % (text,))
    number = day_number(y, m, d)
    if not 1 <= h <= 24:
        raise ValueError("hour out of range 1..24: %r" % (text,))
    return ((YEAR_OFFSET + 1) * 365 + number) * 24 + (h - 1)


def parts(raw_hour):
    """raw hour -> (year, month, day, hh) with hh in 1..24."""
    raw_hour = int(raw_hour)
    days, h0 = divmod(raw_hour, 24)
    return (*date_parts(days - (YEAR_OFFSET + 1) * 365), h0 + 1)


def text(raw_hour):
    """raw hour -> ``"YYYY.MM.DD.HH"``."""
    return "%d.%02d.%02d.%02d" % parts(raw_hour)


def day_text(raw_hour):
    """raw hour -> ``"YYYY-MM-DD"`` (the day the hour belongs to; hour 24 stays on its own day)."""
    y, m, d, _h = parts(raw_hour)
    return "%d-%02d-%02d" % (y, m, d)


def month_key(raw_hour):
    """raw hour -> (year, month), for calendar-month buckets."""
    y, m, _d, _h = parts(raw_hour)
    return y, m


def month_start(year, month):
    return hour("%d.%02d.01.01" % (year, month))
