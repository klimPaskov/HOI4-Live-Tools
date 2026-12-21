"""python -m hoi4_live.observe COMMAND ...

  postmortem RUN [--out OUT] [--builds FILE] [--full]   the run scan (runscan.py): one streaming pass,
                                                        the fundamentals' lines on stdout
"""
from __future__ import annotations

import sys


def main(argv=None):
    argv = list(sys.argv[1:] if argv is None else argv)
    if not argv or argv[0] in ("-h", "--help"):
        print(__doc__)
        return 0
    cmd, rest = argv[0], argv[1:]
    if cmd == "postmortem":
        from .runscan import main as scan_main
        return scan_main(rest)
    print(f"unknown command {cmd!r}\n{__doc__}", file=sys.stderr)
    return 2


if __name__ == "__main__":
    sys.exit(main())
