"""The prefix the game writes before a line of its logs, in every form seen so far.

    [03:09:06][1936.01.11.23][effectbase.cpp:1783]: text                    script `log` output up to 1.20.2
    [15:39:17][1936.01.01.12]: [15:39:41][1936.01.01.24]: text              the same on 1.20.3.0

On 1.20.3.0 the source file is gone and the prefix can stand twice; the first one then carries an older time and date,
so the last one before the text counts.
"""

import re

UNIT = r"\[([^\[\]]*)\]\[([^\[\]]*)\](?:\[([^\[\]]*)\])?:\s?"
UNIT_RX = re.compile(UNIT)
CLOCK_RX = re.compile(r"(\d{1,2}):(\d\d):(\d\d)")


def split(line):
    """-> (clock, date, source or None, text, number of prefixes); clock and date are None without a prefix."""
    pos, count, clock, date, source = 0, 0, None, None, None
    while True:
        m = UNIT_RX.match(line, pos)
        # Preserve the legacy two-field header at the start of system logs. Inside a message,
        # [tag][kind]: and [tag][kind][key]: belong to the mod unless a new clock starts.
        if not m or ((count or m.group(3) is not None) and not CLOCK_RX.fullmatch(m.group(1).strip())):
            return clock, date, source, line[pos:], count
        clock, date, source = m.group(1).strip(), m.group(2).strip(), m.group(3)
        pos, count = m.end(), count + 1


def text(line):
    """The line without its prefixes."""
    return split(line)[3].strip()


def is_script_log(line):
    """Whether a script `log` effect wrote this game.log line (the engine also doubles the prefix of a few of its own)."""
    _, _, source, _, count = split(line)
    return (source or "").startswith("effectbase.cpp") or count > 1
