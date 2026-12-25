"""Game time for the screen, saves and reports. Wall clocks use the system calendar."""

import datetime

DAYS_IN_MONTH = (31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31)
DAYS_BEFORE_MONTH = (0, 31, 59, 90, 120, 151, 181, 212, 243, 273, 304, 334)


def day_number(year, month, day):
    """Zero-based days since 1.1.1. The game has no leap days."""
    if not 1 <= month <= 12:
        raise ValueError("month out of range: %r" % (month,))
    if not 1 <= day <= DAYS_IN_MONTH[month - 1]:
        raise ValueError("day out of range (no 29 February in HOI4): %r" % (day,))
    return (year - 1) * 365 + DAYS_BEFORE_MONTH[month - 1] + day - 1


def date_parts(number):
    year, rest = divmod(number, 365)
    month = 12
    while DAYS_BEFORE_MONTH[month - 1] > rest:
        month -= 1
    return year + 1, month, rest - DAYS_BEFORE_MONTH[month - 1] + 1


def hours(year, month, day, hour=0):
    """The screen accepts both 24:00 and 00:00. Raw save hours remain 1..24."""
    if not 1 <= year <= 9999 or not 0 <= hour <= 24:
        raise ValueError("unreadable year or hour")
    return day_number(year, month, day) * 24 + hour


def moment(year, month, day, hour=0):
    """Comparable date for display. Only the game calendar advances midnight."""
    n, h = divmod(hours(year, month, day, hour), 24)
    return datetime.datetime(*date_parts(n), h)


def elapsed(start, end):
    """Elapsed game hours between two normalized game timestamps."""
    return hours(end.year, end.month, end.day, end.hour) - hours(start.year, start.month, start.day, start.hour)
