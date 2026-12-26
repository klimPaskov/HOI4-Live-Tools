"""Select the native packages, runners and release note for one draft."""

import json
import sys

# 22.04 keeps the glibc floor at 2.35. The recorder needs the macOS 15 SDK.
TARGETS = {
    "windows": ("windows-x86_64", "windows-latest", "Windows"),
    "macos": ("macos-arm64", "macos-15", "macOS"),
    "linux": ("linux-x86_64", "ubuntu-22.04", "Linux"),
}


def selection(request):
    if request not in ("windows", "windows-macos", "windows-linux", "all"):
        raise ValueError(f"Unknown native release selection {request!r}")
    selected = TARGETS if request == "all" else request.split("-")
    matrix, pending = [], []
    for key, (platform, runner, name) in TARGETS.items():
        if key in selected:
            matrix.append({"os": runner, "platform": platform})
        else:
            pending.append(name)
    return {
        "matrix": json.dumps({"include": matrix}),
        "platforms": " ".join(row["platform"] for row in matrix),
        "pending": ("The " + " and ".join(pending) +
                    (" runtimes" if len(pending) > 1 else " runtime") + " will follow.") if pending else "",
    }


if __name__ == "__main__":
    for name, value in selection(sys.argv[1]).items():
        print(f"{name}={value}")
