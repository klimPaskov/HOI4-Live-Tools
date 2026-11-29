"""Make the one-line installers of a release install that release by default.

    python scripts/pin_installer_version.py dist 1.5.0-beta.1

Rewrites dist/install.sh and dist/install.ps1 (the copies attached to the release, not the sources) so that
without HOI4_LIVE_VERSION they fetch the release they came from instead of the latest one. A pre-release is never
"latest" on GitHub, so its installers must name it. HOI4_LIVE_VERSION still wins when it is set.
"""

import os
import re
import sys

RULES = (
    ("install.sh", r"^VERSION=\$\{HOI4_LIVE_VERSION:-\}$", "VERSION=${{HOI4_LIVE_VERSION:-{v}}}"),
    ("install.ps1", r"^(?P<indent>[ \t]*)\$version = \$env:HOI4_LIVE_VERSION$",
     "{indent}$version = if ($env:HOI4_LIVE_VERSION) {{ $env:HOI4_LIVE_VERSION }} else {{ '{v}' }}"),
)


def pin(folder, version):
    if not re.fullmatch(r"\d+\.\d+\.\d+(-[0-9A-Za-z.]+)?", version):
        raise SystemExit(f"not a release version: {version}")
    for name, pattern, template in RULES:
        path = os.path.join(folder, name)
        with open(path, "rb") as f:
            data = f.read().decode("utf-8")
        newline = "\r\n" if "\r\n" in data else "\n"
        lines = data.split(newline)
        hits = [i for i, line in enumerate(lines) if re.match(pattern, line)]
        if len(hits) != 1:
            raise SystemExit(f"{path}: expected one version line, found {len(hits)}")
        m = re.match(pattern, lines[hits[0]])
        lines[hits[0]] = template.format(v=version, indent=m.groupdict().get("indent", ""))
        with open(path, "wb") as f:
            f.write(newline.join(lines).encode("utf-8"))
        print(f"{path}: {lines[hits[0]].strip()}")


if __name__ == "__main__":
    if len(sys.argv) != 3:
        raise SystemExit(__doc__)
    pin(sys.argv[1], sys.argv[2])
