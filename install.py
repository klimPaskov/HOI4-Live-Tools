#!/usr/bin/env python3
"""Install, update, check, register and remove HOI4 Live Tools for the current user (Windows, macOS, Linux).

    python install.py                       install (or upgrade) and register for the clients found
    python install.py install --register claude,codex
    python install.py install --register none
    python install.py update [--version X.Y.Z]      fetch a release and install it over the current one
    python install.py doctor                check what a first run needs and print the fix for each failed item
    python install.py play COUNTRY "GOAL"   the first campaign: checks, the plan, and what starts on this system
                                            (macOS: attaches to your game; --launch asks Steam to start it)
    python install.py play --continue       the next segment of a campaign, from the save the last run wrote
    python install.py stop                  end the running campaign (report written, the game keeps running)
    python install.py report [RUN]          the run against the bar: audit from its files, gate from the game
    python install.py mcp                   the hoi4-live-play MCP server (what the clients start; stdio)
    python install.py game-dir FOLDER       record where the game is, when the Steam library search misses it
    python install.py status
    python install.py register [--clients ...]      (re)write the client registrations only
    python install.py unregister
    python install.py uninstall [--purge]

It needs only Python 3.9+. Run from an unpacked release or a checkout it installs that copy; run on its own (the
one-line installers install.sh and install.ps1 do this) it downloads the latest release, or the one named by
--version, and checks every download against the release's SHA256SUMS.txt before using it. The first install also
needs PyPI for the Python server's dependencies (numpy, Pillow, OpenCV, and PyObjC on macOS).

What is installed where a build exists for the computer:

    Python server    Windows and macOS: the MCP server the clients start
    native runtime   macOS on Apple silicon, Windows and Linux x86_64: hoi4-live-native, the memory reader;
                     on macOS its signature and debugger entitlement are verified, and it is signed when missing

Layout of an install (default prefix %LOCALAPPDATA%\\hoi4-live-tools on Windows,
~/Library/Application Support/hoi4-live-tools on macOS, ~/.local/share/hoi4-live-tools on Linux):

    hoi4-live      the command: doctor, play, stop, report, mcp, update, uninstall, status, game-dir (hoi4-live.cmd on
                   Windows)
    app\\            the program (hoi4-live-tools.cmd on Windows, hoi4-live-tools elsewhere: what clients start)
    native\\         hoi4-live-native (.exe on Windows) and platform files
    venv\\           the private Python environment with the dependencies
    config.json    optional user settings (the launcher passes it as HOI4_LIVE_CONFIG when it exists)
    artifacts\\     screenshots, scenario reports, the server log, journals, state caches
    install.json   version, paths, registrations and links of this install

Upgrading replaces app\\ and native\\ and keeps venv\\ (dependencies are re-resolved), config.json, artifacts\\ and
the client registrations (the path does not change). The installer never touches the game, its settings or its
playset, and never changes a system security setting. Client registrations are per user, written atomically after
one backup (<file>.hoi4live.bak):

On macOS with the native runtime a second server, hoi4-live-play (`hoi4-live mcp`), is registered beside it: the
tools of a campaign started with `hoi4-live play` (docs/PLAY_FLOW.md).

    claude    ~/.claude.json (or $CLAUDE_CONFIG_DIR/.claude.json) mcpServers
    codex     $CODEX_HOME/config.toml or ~/.codex/config.toml, one managed block
    cursor    ~/.cursor/mcp.json
    opencode  ~/.config/opencode/opencode.json

When a folder of the user's PATH is available (~/.local/bin, or %LOCALAPPDATA%\\Microsoft\\WindowsApps) the command
is linked there as `hoi4-live`. Uninstall removes only this install's link. A home named by --home or
HOI4_LIVE_HOME scopes the default install folder, client files and command link to that home, including on update.
HOI4_LIVE_RELEASE_BASE names another release location:
an https address shaped like the GitHub releases page, or a local folder holding the release files.

Exit codes: 0 done, 1 install failed, 2 usage or unsupported platform, 3 server verification failed,
4 installed and verified but a client registration failed or conflicts, 5 native runtime unavailable or invalid.
"""

from __future__ import annotations

import argparse
import contextlib
import datetime
import hashlib
import http.client
import io
import json
import os
import platform as host_platform
import queue
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile
import threading
import urllib.error
import urllib.request
import zipfile

SERVER_ID = "hoi4-live"
PLAY_ID = "hoi4-live-play"
APP_DIR_NAME = "hoi4-live-tools"
WINDOWS_LAUNCHER = "hoi4-live-tools.cmd"
POSIX_LAUNCHER = "hoi4-live-tools"
LAUNCHERS = (WINDOWS_LAUNCHER, POSIX_LAUNCHER)
SUPPORTED_PLATFORMS = ("win32", "darwin", "linux")
# Where the Python server runs. On Linux the native runtime is the game adapter and the server refuses.
SERVER_PLATFORMS = ("win32", "darwin")
REPO = "hoopsmc/HOI4-Live-Tools"
SUMS_NAME = "SHA256SUMS.txt"
NATIVE_BINARY = "hoi4-live-native"
COMMAND = "hoi4-live"
ENTITLEMENT = "com.apple.security.cs.debugger"
LINK_MARK = "rem hoi4-live-tools command link"
MARK_BEGIN = "# >>> hoi4-live-tools (managed) >>>"
MARK_END = "# <<< hoi4-live-tools (managed) <<<"
PLAY_MARKS = ("# >>> hoi4-live-play (managed) >>>", "# <<< hoi4-live-play (managed) <<<")
CLIENTS = ("claude", "codex", "cursor", "opencode")
TOOL_TIMEOUT_SEC = 1800

# What an install (and a release archive) contains, relative to the source folder.
# scripts/hoi4facts and validate_plan.py are the planning tools: the rolling planner binds the game files' facts
# and gates every plan revision with them (hoi4_live/planner/facts.py, gates.py)
PAYLOAD_DIRS = ("hoi4_live", "skills", "scripts/hoi4facts")
PAYLOAD_DOCS = ("docs/README.md", "docs/INSTALL.md", "docs/STATUS.md", "docs/CAMPAIGN_GUIDE.md", "docs/PLAYING.md",
                "docs/MOD_TESTING.md", "docs/LEARNING.md", "docs/IN_GAME_MODULE.md", "docs/TOOL_REFERENCE.md",
                "docs/tools.md", "docs/GAME_VERSIONS.md", "docs/TROUBLESHOOTING.md", "docs/integration.md",
                "docs/OWNED_LINUX_LAUNCHER.md", "docs/PLAY_FLOW.md", "docs/LEGACY_WINDOWS_USAGE.md")
PAYLOAD_FILES = ("README.md", "CHANGELOG.md", "LICENSE", "NOTICE", "config.json", "requirements.txt",
                 "pyproject.toml", "hoi4-live-tools.cmd", "hoi4-live-tools", "install.py", "scripts/validate_plan.py")
SKIP_NAMES = {"__pycache__", ".pytest_cache"}
SKIP_SUFFIXES = (".pyc", ".pyo")

EXIT_OK, EXIT_FAILED, EXIT_USAGE, EXIT_UNVERIFIED, EXIT_REGISTRATION, EXIT_NATIVE = 0, 1, 2, 3, 4, 5


class InstallError(RuntimeError):
    def __init__(self, message, code=EXIT_FAILED):
        super().__init__(message)
        self.code = code


class Output:
    def __init__(self, quiet=False):
        self.quiet = quiet

    def info(self, message):
        if not self.quiet:
            print(message, flush=True)

    def warn(self, message):
        print(f"warning: {message}", file=sys.stderr, flush=True)


# ---------------------------------------------------------------------------------------------------------------
# paths and source


def named_home(home=None):
    """An explicit install home must not borrow the calling user's data or PATH folders."""
    home = home or os.environ.get("HOI4_LIVE_HOME")
    return os.path.abspath(home) if home else None


def windows_local(home):
    return os.path.join(home, "AppData", "Local") if home else os.environ.get("LOCALAPPDATA")


def default_prefix(home=None):
    override = os.environ.get("HOI4_LIVE_PREFIX")
    if override:
        return os.path.abspath(override)
    home = named_home(home)
    if sys.platform == "darwin":
        return os.path.join(home_dir(home), "Library", "Application Support", APP_DIR_NAME)
    if sys.platform != "win32":
        data = (None if home else os.environ.get("XDG_DATA_HOME")) or os.path.join(home_dir(home), ".local", "share")
        return os.path.join(data, APP_DIR_NAME)
    base = windows_local(home) or os.path.join(os.path.expanduser("~"), "AppData", "Local")
    return os.path.join(base, APP_DIR_NAME)


def source_dir():
    return os.path.dirname(os.path.abspath(__file__))


def read_version(src):
    """The version of the source folder, read from the package without importing it."""
    path = os.path.join(src, "hoi4_live", "__init__.py")
    try:
        with open(path, encoding="utf-8") as f:
            match = re.search(r'^__version__\s*=\s*"([^"]+)"', f.read(), re.M)
    except OSError as exc:
        raise InstallError(f"{src} is not an HOI4 Live Tools folder ({exc})", EXIT_USAGE)
    if not match:
        raise InstallError(f"no __version__ in {path}", EXIT_USAGE)
    return match.group(1)


def version_key(version):
    """A sortable key of a release version: 1.4.2 < 1.5.0-beta.1 < 1.5.0-beta.2 < 1.5.0 (semantic versioning)."""
    m = re.fullmatch(r"(\d+)\.(\d+)\.(\d+)(?:-([0-9A-Za-z.-]+))?(?:\+.*)?", (version or "").strip())
    if not m:
        return (0, 0, 0, 0, ())
    pre = m.group(4)
    parts = tuple((0, int(p), "") if p.isdigit() else (1, 0, p) for p in pre.split(".")) if pre else ()
    return (int(m.group(1)), int(m.group(2)), int(m.group(3)), 0 if pre else 1, parts)


def payload_files(src):
    """(relative path, absolute path) of every file an install or archive contains, sorted."""
    found = []
    for name in PAYLOAD_FILES + PAYLOAD_DOCS:
        path = os.path.join(src, *name.split("/"))
        if os.path.isfile(path):
            found.append((name, path))
    for top in PAYLOAD_DIRS:
        root = os.path.join(src, *top.split("/"))
        for folder, dirs, files in os.walk(root):
            dirs[:] = sorted(d for d in dirs if d not in SKIP_NAMES)
            for file in sorted(files):
                if file.endswith(SKIP_SUFFIXES):
                    continue
                path = os.path.join(folder, file)
                found.append((os.path.relpath(path, src).replace(os.sep, "/"), path))
    return sorted(found)


def system():
    """win32, darwin or linux (older Pythons report linux2)."""
    return "linux" if sys.platform.startswith("linux") else sys.platform


def launcher_name():
    return WINDOWS_LAUNCHER if system() == "win32" else POSIX_LAUNCHER


def has_server():
    return system() in SERVER_PLATFORMS


def check_platform():
    if system() not in SUPPORTED_PLATFORMS:
        raise InstallError(f"this installer supports Windows, macOS and Linux (this is {sys.platform})", EXIT_USAGE)
    if sys.version_info < (3, 9):
        raise InstallError(f"Python 3.9 or newer is required (this is {sys.version.split()[0]})", EXIT_USAGE)


# ---------------------------------------------------------------------------------------------------------------
# install steps


def run_process(args, out, what, timeout=1800, env=None):
    try:
        result = subprocess.run(args, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                                timeout=timeout, env=env)
    except (OSError, subprocess.TimeoutExpired) as exc:
        raise InstallError(f"{what} could not run: {exc}")
    text = result.stdout.decode("utf-8", errors="replace")
    if result.returncode != 0:
        tail = "\n".join(text.strip().splitlines()[-12:])
        raise InstallError(f"{what} failed (exit {result.returncode}):\n{tail}")
    return text


def stage_app(src, prefix, stage, version, out):
    """Prepare a separate copy. Only a local reinstall can already be in the right place."""
    app = os.path.join(prefix, "app")
    if os.path.abspath(src) == os.path.abspath(app):
        out.info("source is the installed app folder; keeping it")
        return app
    staging = os.path.join(stage, "app")
    files = payload_files(src)
    required = {"hoi4_live/__init__.py", "hoi4_live/__main__.py", "install.py", "config.json",
                "requirements.txt", launcher_name()}
    if version_key(version) >= version_key("1.6.0"):
        if system() == "win32":
            required.add("hoi4_live/platform/native_reader.py")
        elif system() == "linux":
            required.add("hoi4_live/platform/linux_start.py")
    missing = required.difference(name for name, _ in files)
    if missing:
        raise InstallError("incomplete app archive, missing " + ", ".join(sorted(missing)))
    for name, path in files:
        target = os.path.join(staging, *name.split("/"))
        os.makedirs(os.path.dirname(target), exist_ok=True)
        shutil.copyfile(path, target)
    if sys.platform != "win32":
        os.chmod(os.path.join(staging, POSIX_LAUNCHER), 0o755)
    out.info(f"prepared {len(files)} files for {app}")
    return staging


@contextlib.contextmanager
def activate_packages(prefix, stage, remove_reader=False):
    """Keep both previous packages until the installed launcher starts successfully."""
    backup = tempfile.mkdtemp(prefix=".previous-", dir=prefix)
    undo = []

    def move(src, dst):
        os.replace(src, dst)
        undo.append((dst, src))

    try:
        for name in ("app", "native"):
            staged = os.path.join(stage, name)
            current = os.path.join(prefix, name)
            if os.path.isdir(staged):
                if os.path.isdir(current):
                    move(current, os.path.join(backup, name))
                move(staged, current)
            elif name == "native" and remove_reader and os.path.isfile(native_binary(prefix)):
                move(native_binary(prefix), os.path.join(backup, name))
        yield
    except BaseException as exc:
        failures = []
        for src, dst in reversed(undo):
            try:
                os.replace(src, dst)
            except OSError as error:
                failures.append(str(error))
        if failures:
            raise InstallError(f"could not restore the previous installation. Backup kept at {backup}. "
                               + " ".join(failures)) from exc
        shutil.rmtree(backup, ignore_errors=True)
        if isinstance(exc, OSError):
            raise InstallError(f"could not replace {name}: {exc}. Close clients using HOI4 Live Tools and retry",
                               EXIT_NATIVE if name == "native" else EXIT_FAILED) from exc
        raise
    shutil.rmtree(backup, ignore_errors=True)


def venv_python(prefix):
    if sys.platform == "win32":
        return os.path.join(prefix, "venv", "Scripts", "python.exe")
    return os.path.join(prefix, "venv", "bin", "python")


def ensure_venv(prefix, out, system_site_packages=False):
    python = venv_python(prefix)
    cfg = os.path.join(prefix, "venv", "pyvenv.cfg")
    if os.path.exists(python) and os.path.exists(cfg):
        probe = subprocess.run([python, "-c", "import sys; print('%d.%d' % sys.version_info[:2])"],
                               stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, stdin=subprocess.DEVNULL)
        if probe.returncode == 0:
            return python
        out.info("the existing environment does not start; recreating it")
    shutil.rmtree(os.path.join(prefix, "venv"), ignore_errors=True)
    args = [sys.executable, "-m", "venv", os.path.join(prefix, "venv")]
    if system_site_packages:
        args.append("--system-site-packages")
    out.info("creating the Python environment")
    run_process(args, out, "creating the Python environment")
    return python


def install_requirements(python, app, out):
    out.info("installing numpy, Pillow and OpenCV" + (" and PyObjC" if sys.platform == "darwin" else "")
             + " (first install downloads about 100 MB)")
    run_process([python, "-m", "pip", "install", "--disable-pip-version-check", "--no-input",
                 "--only-binary=:all:", "-r", os.path.join(app, "requirements.txt")],
                out, "installing the dependencies")


class McpProbe:
    """A throwaway MCP stdio client: initialize, tools/list, stop."""

    def __init__(self, command, env=None):
        self.proc = subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                     stderr=subprocess.DEVNULL, env=env)
        self.lines = queue.Queue()
        threading.Thread(target=self._read, daemon=True).start()

    def _read(self):
        for raw in self.proc.stdout:
            self.lines.put(raw.decode("utf-8", errors="replace"))
        self.lines.put(None)

    def send(self, message):
        self.proc.stdin.write((json.dumps(message) + "\n").encode("utf-8"))
        self.proc.stdin.flush()

    def request(self, msg_id, method, params, timeout):
        self.send({"jsonrpc": "2.0", "id": msg_id, "method": method, "params": params})
        while True:
            try:
                line = self.lines.get(timeout=timeout)
            except queue.Empty:
                raise InstallError(f"the server did not answer {method} within {timeout} s", EXIT_UNVERIFIED)
            if line is None:
                raise InstallError("the server exited before answering", EXIT_UNVERIFIED)
            try:
                message = json.loads(line)
            except ValueError:
                continue
            if isinstance(message, dict) and message.get("id") == msg_id:
                if "error" in message:
                    raise InstallError(f"{method} failed: {message['error']}", EXIT_UNVERIFIED)
                return message["result"]

    def close(self):
        try:
            self.proc.stdin.close()
            self.proc.wait(timeout=15)
        except Exception:
            self.proc.kill()


def verify_server(prefix, version, out, timeout=90):
    """Start the installed launcher and read its tool list. Returns the tool count."""
    launcher = os.path.join(prefix, "app", launcher_name())
    env = dict(os.environ)
    for name in ("HOI4_LIVE_PYTHON", "HOI4_LIVE_CONFIG", "HOI4_LIVE_ARTIFACTS"):
        env.pop(name, None)
    probe = McpProbe([launcher], env=env)
    try:
        init = probe.request(1, "initialize", {"protocolVersion": "2025-06-18", "capabilities": {},
                                               "clientInfo": {"name": "hoi4-live-tools-installer", "version": "1"}},
                             timeout)
        probe.send({"jsonrpc": "2.0", "method": "notifications/initialized"})
        reported = (init.get("serverInfo") or {}).get("version")
        if reported != version:
            raise InstallError(f"the installed server reports version {reported}, expected {version}", EXIT_UNVERIFIED)
        tools = probe.request(2, "tools/list", {}, timeout).get("tools", [])
    finally:
        probe.close()
    names = {t.get("name") for t in tools}
    if "hoi4_status" not in names or len(names) < 10:
        raise InstallError(f"the installed server lists {len(names)} tools and lacks hoi4_status", EXIT_UNVERIFIED)
    out.info(f"server answers: {len(names)} tools")
    return len(names)


def selftest(prefix, out):
    """The offline environment check, informational: it needs the game and Windows OCR, which the install does not."""
    launcher = os.path.join(prefix, "app", launcher_name())
    try:
        result = subprocess.run([launcher, "selftest"], stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                                stderr=subprocess.STDOUT, timeout=180)
    except (OSError, subprocess.TimeoutExpired) as exc:
        return [f"selftest could not run: {exc}"]
    lines = result.stdout.decode("utf-8", errors="replace").splitlines()
    problems = [line for line in lines if line.startswith("FAIL")]
    for line in lines:
        out.info("  " + line)
    return problems


# ---------------------------------------------------------------------------------------------------------------
# releases: download and checksum


def release_base():
    return (os.environ.get("HOI4_LIVE_RELEASE_BASE") or f"https://github.com/{REPO}/releases").rstrip("/\\")


def asset_location(version, name):
    """Where a release file lives: a path under a local release folder, or its https address."""
    base = release_base()
    if not base.startswith("https://"):
        return os.path.join(base, name)
    return f"{base}/download/v{version}/{name}" if version else f"{base}/latest/download/{name}"


def fetch_url(location, timeout=180):
    """The bytes of a release file. Every download goes through here."""
    try:
        if location.startswith("https://"):
            request = urllib.request.Request(location, headers={"User-Agent": "hoi4-live-tools-installer"})
            with urllib.request.urlopen(request, timeout=timeout) as response:
                return response.read()
        if "://" in location:
            raise ValueError("only https addresses and local folders are accepted")
        with open(location, "rb") as f:
            return f.read()
    except (urllib.error.URLError, http.client.HTTPException, OSError, ValueError) as exc:
        raise InstallError(f"could not download {location}: {exc}. Check the connection and run the install again")


def parse_sums(text):
    """{file name: sha256} of a SHA256SUMS.txt."""
    sums = {}
    for line in text.splitlines():
        parts = line.split()
        if len(parts) == 2 and re.fullmatch(r"[0-9a-fA-F]{64}", parts[0]):
            sums[parts[1].lstrip("*")] = parts[0].lower()
    return sums


def release_sums(version=None):
    """(checksums, version) of a release; the latest one when no version is given."""
    text = fetch_url(asset_location(version, SUMS_NAME)).decode("utf-8", errors="replace")
    sums = parse_sums(text)
    found = sorted({m.group(1) for name in sums
                    for m in [re.fullmatch(APP_DIR_NAME + r"-(\d+\.\d+\.\d+[0-9A-Za-z.+-]*)\.zip", name)] if m})
    if version and version not in found:
        raise InstallError(f"release {version} does not list {APP_DIR_NAME}-{version}.zip in {SUMS_NAME}")
    if not version and len(found) != 1:
        raise InstallError(f"{SUMS_NAME} of the latest release does not name one {APP_DIR_NAME} archive")
    return sums, version or found[0]


def fetch_checked(version, name, sums, out):
    """A release file whose SHA-256 matches SHA256SUMS.txt. Anything else is refused before it is used."""
    expected = sums.get(name)
    if not expected:
        raise InstallError(f"release {version} has no {name} (it is not listed in {SUMS_NAME})")
    out.info(f"downloading {name}")
    data = fetch_url(asset_location(version, name))
    actual = hashlib.sha256(data).hexdigest()
    if actual != expected:
        raise InstallError(f"{name} does not match its checksum in {SUMS_NAME} (expected {expected}, got {actual}); "
                           "nothing from it was installed. Run the install again; if it repeats, report it")
    return data


def _safe_parts(name):
    parts = [part for part in name.replace("\\", "/").split("/") if part not in ("", ".")]
    if name.startswith(("/", "\\")) or ".." in parts or any(":" in part for part in parts):
        raise InstallError(f"the archive holds an unsafe path ({name}); nothing was installed")
    return parts


def unpack_payload(data, folder):
    """Unpack the Python release archive under `folder`; returns its top folder (the source to install from)."""
    tops = set()
    with zipfile.ZipFile(io.BytesIO(data)) as archive:
        for info in archive.infolist():
            parts = _safe_parts(info.filename)
            if info.is_dir() or not parts:
                continue
            tops.add(parts[0])
            target = os.path.join(folder, *parts)
            os.makedirs(os.path.dirname(target), exist_ok=True)
            with open(target, "wb") as f:
                f.write(archive.read(info))
    if len(tops) != 1:
        raise InstallError("the release archive does not hold one top folder")
    return os.path.join(folder, tops.pop())


def fetch_payload(version, sums, folder, out):
    return unpack_payload(fetch_checked(version, f"{APP_DIR_NAME}-{version}.zip", sums, out), folder)


# ---------------------------------------------------------------------------------------------------------------
# native runtime


def host_machine(platform):
    """The processor of this computer. A Python that runs translated on Apple silicon reports x86_64."""
    machine = host_platform.machine() or ""
    if platform == "darwin" and machine.lower() == "x86_64":
        code, text = run_tool(["/usr/sbin/sysctl", "-n", "hw.optional.arm64"], timeout=10)
        if code == 0 and text.strip() == "1":
            return "arm64"
    return machine


def native_target(platform=None, machine=None):
    """(release platform key, None) when a native runtime is built for this computer, else (None, the reason)."""
    platform = platform or system()
    machine = (machine or host_machine(platform)).lower()
    if platform == "darwin":
        if machine in ("arm64", "aarch64"):
            return "macos-arm64", None
        return None, "the native runtime is built for Apple silicon; an Intel Mac uses the Python server"
    if platform == "linux":
        if machine in ("x86_64", "amd64"):
            return "linux-x86_64", None
        return None, f"the native runtime is built for x86_64 Linux, not {machine or 'this processor'}"
    if platform == "win32" and machine in ("x86_64", "amd64"):
        return "windows-x86_64", None
    return None, "the Windows native runtime requires x86_64; this computer uses the Python server"


def native_binary(prefix):
    return os.path.join(prefix, "native", NATIVE_BINARY + (".exe" if system() == "win32" else ""))


def run_tool(args, timeout=120):
    """(exit code, output) of a helper program (codesign, the native runtime); (None, why) when it cannot run."""
    try:
        result = subprocess.run(args, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                                timeout=timeout)
    except (OSError, subprocess.TimeoutExpired) as exc:
        return None, str(exc)
    return result.returncode, result.stdout.decode("utf-8", errors="replace")


def unpack_native(data, folder, executable=NATIVE_BINARY):
    """Unpack the files of a native release archive (one top folder, plain files only) into `folder`."""
    names = []
    try:
        archive = tarfile.open(fileobj=io.BytesIO(data), mode="r:gz")
    except (tarfile.TarError, OSError, EOFError) as exc:
        raise InstallError(f"the native archive cannot be read: {exc}", EXIT_NATIVE)
    with archive:
        for member in archive.getmembers():
            parts = _safe_parts(member.name)
            if member.isdir():
                continue
            if not member.isfile() or len(parts) != 2:
                raise InstallError(f"the native archive holds an unexpected entry ({member.name})", EXIT_NATIVE)
            target = os.path.join(folder, parts[1])
            with open(target, "wb") as f:
                shutil.copyfileobj(archive.extractfile(member), f)
            os.chmod(target, 0o755 if parts[1] == executable else 0o644)
            names.append(parts[1])
    if executable not in names:
        raise InstallError(f"the native archive holds no {executable}", EXIT_NATIVE)
    return names


def signature_ok(binary):
    """macOS: the binary's signature verifies and it carries the debugger entitlement."""
    code, _ = run_tool(["/usr/bin/codesign", "--verify", "--strict", binary])
    if code != 0:
        return False
    code, text = run_tool(["/usr/bin/codesign", "--display", "--entitlements", "-", binary])
    return code == 0 and ENTITLEMENT in text


def ensure_signed(binary, out):
    """macOS: verify the signature and entitlement; sign with the runtime's own `--doctor --sign` when missing."""
    if signature_ok(binary):
        return "verified"
    out.info("signing the native runtime with the debugger entitlement")
    _, text = run_tool([binary, "--doctor", "--sign"])
    if not signature_ok(binary):
        tail = " | ".join(text.strip().splitlines()[-3:])
        raise InstallError(f"the native runtime could not be signed with the debugger entitlement ({tail})",
                           EXIT_NATIVE)
    return "signed"


def verify_native(binary, target, version, out):
    """Test the staged binary itself, including when a user supplies a local archive."""
    record = {"status": "installed", "version": version, "platform": target}
    if system() == "darwin":
        record["signature"] = ensure_signed(binary, out)
    code, text = run_tool([binary, "--supported-builds"])
    try:
        report = json.loads(text) if code == 0 else None
    except ValueError:
        report = None
    if not isinstance(report, dict):
        raise InstallError(f"the native runtime could not report its version ({text.strip()[:300]})", EXIT_NATIVE)
    if report.get("runtime") != version or report.get("system") != target.split("-")[0]:
        raise InstallError(f"native runtime reports {report.get('runtime')} on {report.get('system')}, "
                           f"expected {version} for {target}", EXIT_NATIVE)
    code, text = run_tool([binary, "--list-tools"])
    try:
        tools = json.loads(text)["tools"] if code == 0 else None
    except (ValueError, KeyError, TypeError):
        tools = None
    if not isinstance(tools, list) or not any(isinstance(t, dict) and t.get("name") == "hoi4_overview" for t in tools):
        raise InstallError(f"the native runtime did not list hoi4_overview ({text.strip()[:300]})", EXIT_NATIVE)
    record["tools"] = len(tools)
    return record


def stage_native(stage, version, sums, out, archive=None):
    """Download and start-test the runtime without disturbing the current installation."""
    target, reason = native_target()
    if not target:
        out.info(f"native runtime: not installed ({reason})")
        return {"status": "unavailable", "detail": reason}
    if archive:
        with open(archive, "rb") as f:
            data = f.read()
    else:
        sums = sums if sums is not None else release_sums(version)[0]
        data = fetch_checked(version, f"{NATIVE_BINARY}-{version}-{target}.tar.gz", sums, out)
    folder = os.path.join(stage, "native")
    os.makedirs(folder)
    binary = native_binary(stage)
    unpack_native(data, folder, os.path.basename(binary))
    record = verify_native(binary, target, version, out)
    out.info(f"native runtime {version} ({target}): {record['tools']} tools"
             + (f", signature {record['signature']}" if "signature" in record else ""))
    return record


# ---------------------------------------------------------------------------------------------------------------
# the hoi4-live command


def command_path(prefix):
    return os.path.join(prefix, COMMAND + (".cmd" if system() == "win32" else ""))


def write_command(prefix):
    """Write the hoi4-live command of this install: it runs this installer's commands with the Python that
    installed it (python3 or python on PATH when that one is gone)."""
    path = command_path(prefix)
    script = os.path.join(prefix, "app", "install.py")
    if system() == "win32":
        text = ("@echo off\r\nrem HOI4 Live Tools command, written by install.py: doctor, update, uninstall, status\r\n"
                "setlocal\r\nset \"HOI4_LIVE_COMMAND=1\"\r\n"
                f"set \"PY={sys.executable}\"\r\nif not exist \"%PY%\" set \"PY=python\"\r\n"
                f"\"%PY%\" \"{script}\" --prefix \"{prefix}\" %*\r\n")
    else:
        def quote(value):
            return "'" + value.replace("'", "'\\''") + "'"
        text = ("#!/bin/sh\n# HOI4 Live Tools command, written by install.py: doctor, update, uninstall, status\n"
                f"PY={quote(sys.executable)}\n[ -x \"$PY\" ] || PY=python3\n"
                f"HOI4_LIVE_COMMAND=1 exec \"$PY\" {quote(script)} --prefix {quote(prefix)} \"$@\"\n")
    with open(path, "w", encoding="utf-8", newline="") as f:
        f.write(text)
    if system() != "win32":
        os.chmod(path, 0o755)
    return path


def path_folders():
    return [os.path.normcase(os.path.abspath(p)) for p in os.environ.get("PATH", "").split(os.pathsep) if p]


def link_location(home=None, *, require_path=True):
    """The command link in this home. Uninstall still recognizes it after a PATH change."""
    home = named_home(home)
    if system() == "win32":
        base = windows_local(home)
        folder = os.path.join(base, "Microsoft", "WindowsApps") if base else None
        name = COMMAND + ".cmd"
    else:
        folder, name = os.path.join(home_dir(home), ".local", "bin"), COMMAND
    if not folder or (require_path and os.path.normcase(os.path.abspath(folder)) not in path_folders()):
        return None
    if home:
        # A symlink or junction in a scratch home must not redirect a link into the real home.
        root = os.path.normcase(os.path.realpath(home))
        if not os.path.normcase(os.path.realpath(folder)).startswith(os.path.join(root, "")):
            return None
    if system() == "win32" and not os.path.isdir(folder):
        return None
    return os.path.join(folder, name)


def windows_forwarder(prefix):
    return f'@echo off\r\n{LINK_MARK}\r\n"{command_path(prefix)}" %*\r\n'.encode("utf-8")


def link_is_ours(link, prefix):
    """A marker or a basename alone could belong to a different install."""
    try:
        if system() != "win32":
            if not os.path.islink(link):
                return False
            target = os.path.join(os.path.dirname(link), os.readlink(link))
            return same_path(target, command_path(prefix))
        if os.path.islink(link) or not os.path.isfile(link):
            return False
        expected = windows_forwarder(prefix)
        with open(link, "rb") as f:
            return f.read(len(expected) + 1) == expected
    except OSError:
        return False


def link_command(prefix, home=None):
    """Put the command on the user's PATH. Returns {"path", "status"} (linked | conflict | no_path_folder)."""
    link = link_location(home)
    if not link:
        return {"path": None, "status": "no_path_folder"}
    if os.path.lexists(link):
        # A link already pointing at our command stays valid across updates.
        return {"path": link, "status": "linked" if link_is_ours(link, prefix) else "conflict"}
    try:
        os.makedirs(os.path.dirname(link), exist_ok=True)
        if system() == "win32":
            with open(link, "xb") as f:
                f.write(windows_forwarder(prefix))
        else:
            os.symlink(command_path(prefix), link)
    except OSError as exc:
        return {"path": link, "status": "failed", "detail": str(exc)}
    return {"path": link, "status": "linked"}


def unlink_command(record, prefix=None, home=None):
    """Remove the PATH link an install recorded, when it is still ours."""
    command = (record or {}).get("command") or {}
    prefix = prefix or (record or {}).get("prefix")
    link = link_location(home or command.get("home"), require_path=False)
    if (prefix and link and command.get("link") and same_path(command["link"], link)
            and link_is_ours(link, prefix)):
        try:
            os.remove(link)
            return link
        except OSError:
            pass
    return None


# ---------------------------------------------------------------------------------------------------------------
# doctor


def run_doctor(prefix, out):
    """Check what a first run needs. True when everything is in place, False when something is to fix, None when
    nothing could be checked. The full doctor is the installed program's own (hoi4_live.doctor); an install that
    predates it gets the native runtime's memory-access check and the server's environment check."""
    app = os.path.join(prefix, "app")
    if os.path.isfile(os.path.join(app, "hoi4_live", "doctor.py")):
        env = dict(os.environ, PYTHONPATH=app, PYTHONIOENCODING="utf-8")
        try:
            result = subprocess.run([sys.executable, "-m", "hoi4_live.doctor", "--prefix", prefix], env=env,
                                    stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                                    timeout=300, cwd=app)
        except (OSError, subprocess.TimeoutExpired) as exc:
            out.warn(f"the doctor could not run: {exc}")
            return None
        for line in result.stdout.decode("utf-8", errors="replace").splitlines():
            out.info(line)
        return result.returncode == 0
    verdict = None
    if os.path.isfile(native_binary(prefix)):
        code, text = run_tool([native_binary(prefix), "--doctor"])
        for line in text.splitlines():
            out.info(line)
        verdict = code == 0
    if has_server() and os.path.exists(launcher_path(prefix)):
        problems = selftest(prefix, out)
        verdict = not problems and verdict is not False
    return verdict


# ---------------------------------------------------------------------------------------------------------------
# client registrations


def launcher_path(prefix):
    if system() == "linux":
        return native_binary(prefix)
    return os.path.join(prefix, "app", launcher_name())


def launcher_args(prefix):
    return ["--connect", os.path.join(prefix, "run", "current")] if system() == "linux" else []


def linux_server_ready(prefix, record):
    """A legacy update can leave an older reader behind even after the app was replaced."""
    native = (record or {}).get("native") or {}
    binary = native_binary(prefix)
    target, _ = native_target()
    if (not target or not isinstance(native, dict) or native.get("status") != "installed"
            or native.get("path") != binary or native.get("platform") != target or not os.path.isfile(binary)):
        return False
    try:
        version = read_version(os.path.join(prefix, "app"))
        if version != record.get("version") or version != native.get("version"):
            return False
        verify_native(binary, native["platform"], version, Output(True))
    except InstallError:
        return False
    return True


def is_ours(command, server_id=SERVER_ID):
    command = command[0] if isinstance(command, list) and command else command
    if server_id == SERVER_ID and system() == "linux" and isinstance(command, str):
        if os.path.isabs(command) and os.path.basename(command) == NATIVE_BINARY:
            return os.path.basename(os.path.dirname(command)) == "native"
    names = LAUNCHERS if server_id == SERVER_ID else (COMMAND, COMMAND + ".cmd")
    return isinstance(command, str) and os.path.basename(command.replace("\\", "/")).lower() in names


def atomic_write(path, text):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    if os.path.exists(path) and not os.path.exists(path + ".hoi4live.bak"):
        shutil.copyfile(path, path + ".hoi4live.bak")
    temporary = f"{path}.hoi4live.{os.getpid()}.tmp"
    with open(temporary, "w", encoding="utf-8", newline="") as f:
        f.write(text)
    os.replace(temporary, path)


def read_json_object(path):
    """The parsed JSON object of a client file, {} when it does not exist."""
    if not os.path.exists(path):
        return {}
    with open(path, encoding="utf-8-sig") as f:
        raw = f.read()
    if not raw.strip():
        return {}
    data = json.loads(raw)
    if not isinstance(data, dict):
        raise ValueError(f"{path} does not hold a JSON object")
    return data


def dump_json(data):
    return json.dumps(data, indent=2, ensure_ascii=False) + "\n"


def home_dir(home=None):
    return home or os.environ.get("HOI4_LIVE_HOME") or os.path.expanduser("~")


def client_files(home=None):
    # A home named on purpose (--home, HOI4_LIVE_HOME) holds every client file, so a scratch install or a test run
    # inside a Claude Code or Codex session never writes the session's own configuration.
    explicit = bool(home or os.environ.get("HOI4_LIVE_HOME"))
    home = home_dir(home)
    codex_home = (None if explicit else os.environ.get("CODEX_HOME")) or os.path.join(home, ".codex")
    claude_dir = (None if explicit else os.environ.get("CLAUDE_CONFIG_DIR")) or home
    return {
        "claude": os.path.join(claude_dir, ".claude.json"),
        "codex": os.path.join(codex_home, "config.toml"),
        "cursor": os.path.join(home, ".cursor", "mcp.json"),
        "opencode": os.path.join(home, ".config", "opencode", "opencode.json"),
    }


def detect_clients(home=None):
    """Clients with a user configuration folder or file on this machine."""
    home = home_dir(home)
    files = client_files(home)
    markers = {
        "claude": [files["claude"], os.path.join(home, ".claude")],
        "codex": [os.path.dirname(files["codex"])],
        "cursor": [os.path.dirname(files["cursor"])],
        "opencode": [os.path.dirname(files["opencode"])],
    }
    found = [name for name in CLIENTS if any(os.path.exists(p) for p in markers[name])]
    if "claude" not in found and shutil.which("claude"):
        found.insert(0, "claude")
    return found


def _json_entry(client, command, args=()):
    if client == "opencode":
        return {"type": "local", "command": [command, *args], "enabled": True}
    entry = {"command": command, "args": list(args)}
    if client == "claude":
        entry = {"type": "stdio", "command": command, "args": list(args), "env": {}}
    return entry


def _json_servers_key(client):
    return "mcp" if client == "opencode" else "mcpServers"


def register_json(client, path, command, server_id=SERVER_ID, args=()):
    key = _json_servers_key(client)
    data = read_json_object(path)
    servers = data.get(key)
    if servers is None:
        servers = data[key] = {}
    if not isinstance(servers, dict):
        raise ValueError(f"{key} in {path} is not an object")
    wanted = _json_entry(client, command, args)
    existing = servers.get(server_id)
    if existing is not None:
        current = existing.get("command") if isinstance(existing, dict) else None
        if not is_ours(current, server_id):
            return {"client": client, "status": "conflict", "path": path,
                    "detail": f"{server_id} is already registered for another program ({current}); left unchanged"}
        if existing == wanted:
            return {"client": client, "status": "unchanged", "path": path}
        wanted = {**existing, **wanted}
        if isinstance(existing.get("env"), dict) and existing["env"]:
            wanted["env"] = existing["env"]                     # the user's own settings, e.g. HOI4_TEST_MODE
        if existing == wanted:
            return {"client": client, "status": "unchanged", "path": path}
    servers[server_id] = wanted
    atomic_write(path, dump_json(data))
    return {"client": client, "status": "updated" if existing is not None else "registered", "path": path}


def same_path(a, b):
    return os.path.normcase(os.path.abspath(a)) == os.path.normcase(os.path.abspath(b))


def unregister_json(client, path, launcher=None, server_id=SERVER_ID):
    if not os.path.exists(path):
        return {"client": client, "status": "absent", "path": path}
    key = _json_servers_key(client)
    data = read_json_object(path)
    servers = data.get(key)
    entry = servers.get(server_id) if isinstance(servers, dict) else None
    if entry is None:
        return {"client": client, "status": "absent", "path": path}
    command = entry.get("command") if isinstance(entry, dict) else None
    if not is_ours(command, server_id):
        return {"client": client, "status": "conflict", "path": path,
                "detail": f"{server_id} belongs to another program ({command}); left unchanged"}
    first = command[0] if isinstance(command, list) and command else command
    if launcher and not same_path(first, launcher):
        return {"client": client, "status": "other_install", "path": path,
                "detail": f"{server_id} starts another install ({first}); left unchanged"}
    del servers[server_id]
    atomic_write(path, dump_json(data))
    return {"client": client, "status": "removed", "path": path}


def _marks(server_id):
    return (MARK_BEGIN, MARK_END) if server_id == SERVER_ID else PLAY_MARKS


def codex_args(args):
    return "[" + ", ".join(f"'{a}'" for a in args) + "]"


def codex_block(command, server_id=SERVER_ID, args=()):
    begin, end = _marks(server_id)
    return "\n".join([begin, f"[mcp_servers.{server_id}]", f"command = '{command}'", f"args = {codex_args(args)}",
                      "startup_timeout_sec = 30", f"tool_timeout_sec = {TOOL_TIMEOUT_SEC}", end]) + "\n"


def _block_re(server_id=SERVER_ID):
    begin, end = _marks(server_id)
    return re.compile(re.escape(begin) + r".*?" + re.escape(end) + r"\r?\n?", re.S)


def _table_re(server_id=SERVER_ID):
    name = re.escape(server_id)
    return re.compile(r"^\s*\[\s*mcp_servers\s*\.\s*(?:\"%s\"|'%s'|%s)\s*(?:\]|\.)" % (name, name, name), re.M)


_BLOCK = _block_re()
_TABLE = _table_re()


def codex_launch(block, server_id):
    """Only recognize the parent table. A child settings table can have its own command or args."""
    parent = re.match(r"[^\n]*\n\[mcp_servers\." + re.escape(server_id) + r"\]\n"
                      r"((?:(?![ \t]*\[)[^\n]*\n)*)", block.group(0))
    launch = re.search(r"^[ \t]*command[ \t]*=[ \t]*'([^'\n]+)'[ \t]*(?:#.*)?$", parent[1], re.M) if parent else None
    return parent, launch


_CODEX_ARGS = re.compile(r"^[ \t]*args[ \t]*=[ \t]*(\[.*\])[ \t]*(?:#.*)?$", re.M)


def register_codex(path, command, server_id=SERVER_ID, args=()):
    if "'" in command:
        return {"client": "codex", "status": "failed", "path": path,
                "detail": "the install path contains a quote, which TOML literal strings cannot hold"}
    text = ""
    if os.path.exists(path):
        with open(path, encoding="utf-8-sig") as f:
            text = f.read()
    block, managed = codex_block(command, server_id, args), _block_re(server_id)
    old = managed.search(text)
    if old:
        # Only the launcher and its managed connection arguments change. Keep settings (including dotted env keys
        # and child tables), comments and timeouts in place. Never replace a child table's command.
        parent, launch = codex_launch(old, server_id)
        if not launch or not is_ours(launch[1], server_id):
            return {"client": "codex", "status": "conflict", "path": path,
                    "detail": f"unrecognised launcher in the managed {server_id} entry, left unchanged"}
        start = old.start() + parent.start(1)
        body = parent[1][:launch.start(1)] + command + parent[1][launch.end(1):]
        if args and args[0] == "--connect":
            line = _CODEX_ARGS.search(body)
            if not line:
                return {"client": "codex", "status": "conflict", "path": path,
                        "detail": "unrecognised connection arguments in the managed entry, left unchanged"}
            body = body[:line.start(1)] + codex_args(args) + body[line.end(1):]
        updated = text[:start] + body + text[start + len(parent[1]):]
        if updated == text:
            return {"client": "codex", "status": "unchanged", "path": path}
        atomic_write(path, updated)
        return {"client": "codex", "status": "updated", "path": path}
    if _table_re(server_id).search(text):
        return {"client": "codex", "status": "conflict", "path": path,
                "detail": f"[mcp_servers.{server_id}] already exists outside the managed block; left unchanged"}
    separator = "" if not text or text.endswith("\n\n") else ("\n" if text.endswith("\n") else "\n\n")
    atomic_write(path, text + separator + block)
    return {"client": "codex", "status": "registered", "path": path}


def unregister_codex(path, launcher=None, server_id=SERVER_ID):
    if not os.path.exists(path):
        return {"client": "codex", "status": "absent", "path": path}
    with open(path, encoding="utf-8-sig") as f:
        text = f.read()
    managed = _block_re(server_id)
    block = managed.search(text)
    if not block:
        return {"client": "codex", "status": "absent", "path": path}
    _, command = codex_launch(block, server_id)
    if not command or not is_ours(command.group(1), server_id):
        return {"client": "codex", "status": "conflict", "path": path,
                "detail": "unrecognised launcher in the managed entry, left unchanged"}
    if launcher and not same_path(command.group(1), launcher):
        return {"client": "codex", "status": "other_install", "path": path,
                "detail": f"{server_id} starts another install ({command.group(1)}); left unchanged"}
    updated = managed.sub("", text, count=1).rstrip("\n")
    atomic_write(path, updated + "\n" if updated else "")
    return {"client": "codex", "status": "removed", "path": path}


def register_clients(clients, prefix, home=None):
    command, args = launcher_path(prefix), launcher_args(prefix)
    files = client_files(home)
    results = []
    for client in clients:
        path = files[client]
        try:
            results.append(register_codex(path, command, args=args) if client == "codex"
                           else register_json(client, path, command, args=args))
        except (OSError, ValueError) as exc:
            results.append({"client": client, "status": "failed", "path": path, "detail": str(exc)})
    return results


def unregister_clients(clients, home=None, launcher=None, server_id=SERVER_ID):
    """Remove the registrations of the clients; with `launcher`, only those that start that launcher."""
    files = client_files(home)
    results = []
    for client in clients:
        path = files[client]
        try:
            results.append(unregister_codex(path, launcher, server_id) if client == "codex"
                           else unregister_json(client, path, launcher, server_id))
        except (OSError, ValueError) as exc:
            results.append({"client": client, "status": "failed", "path": path, "detail": str(exc)})
    return results


def remove_linux_clients(prefix, home):
    """Drop only registrations pointing at this install when its reader is unavailable."""
    return [r for r in unregister_clients(CLIENTS, home, native_binary(prefix))
            if r["status"] in ("removed", "failed")]


def play_supported(prefix):
    """The hoi4-live-play server is registered where `hoi4-live play` can start a native campaign: macOS with the
    native runtime installed."""
    return system() == "darwin" and os.path.isfile(native_binary(prefix))


def register_play(clients, prefix, home=None):
    """Register the hoi4-live-play server (`hoi4-live mcp`) with the clients."""
    command = command_path(prefix)
    files = client_files(home)
    results = []
    for client in clients:
        path = files[client]
        try:
            result = (register_codex(path, command, PLAY_ID, ["mcp"]) if client == "codex"
                      else register_json(client, path, command, PLAY_ID, ["mcp"]))
        except (OSError, ValueError) as exc:
            result = {"client": client, "status": "failed", "path": path, "detail": str(exc)}
        results.append({**result, "server": PLAY_ID})
    return results


def resolve_clients(spec, home=None):
    spec = (spec or "auto").strip().lower()
    if spec == "none":
        return []
    if spec == "auto":
        return detect_clients(home)
    if spec == "all":
        return list(CLIENTS)
    names = [part.strip() for part in spec.split(",") if part.strip()]
    unknown = [name for name in names if name not in CLIENTS]
    if unknown:
        raise InstallError(f"unknown client {', '.join(unknown)}; choose from {', '.join(CLIENTS)}, auto, all, none",
                           EXIT_USAGE)
    return names


def registration_problems(results):
    return [r for r in results if r["status"] in ("conflict", "failed")]


# ---------------------------------------------------------------------------------------------------------------
# install record


def record_path(prefix):
    return os.path.join(prefix, "install.json")


def read_record(prefix):
    try:
        with open(record_path(prefix), encoding="utf-8") as f:
            data = json.load(f)
        return data if isinstance(data, dict) else None
    except (OSError, ValueError):
        return None


def write_record(prefix, version, python, registrations, native=None, command=None):
    previous = read_record(prefix) or {}
    if native is None:
        native = previous.get("native")
    data = {
        "name": "HOI4 Live Tools",
        "version": version,
        "installed_at": datetime.datetime.now(datetime.timezone.utc).isoformat(timespec="seconds"),
        "prefix": prefix,
        "launcher": launcher_path(prefix) if has_server() or (native or {}).get("status") == "installed" else None,
        "python": python,
        "registrations": [{"client": r["client"], "status": r["status"], "path": r["path"]} for r in registrations],
        "native": native,
        "command": command if command is not None else previous.get("command"),
    }
    with open(record_path(prefix), "w", encoding="utf-8", newline="\n") as f:
        f.write(dump_json(data))


# ---------------------------------------------------------------------------------------------------------------
# commands


def show_registrations(results, out):
    for r in results:
        out.info(f"  {r['client']}" + (f" ({r['server']})" if r.get("server") else "") + f": {r['status']} "
                 f"({r['path']})" + (f" - {r['detail']}" if r.get("detail") else ""))


def cmd_install(args, out, from_release=False):
    check_platform()
    prefix = os.path.abspath(args.prefix or default_prefix())
    clients = resolve_clients(args.register, args.home)
    previous = read_record(prefix)
    work = stage = None
    try:
        src, sums = source_dir(), None
        local = os.path.isfile(os.path.join(src, "hoi4_live", "__init__.py"))
        if from_release or not local or (args.version and args.version != read_version(src)):
            sums, version = release_sums(args.version)
            installed = (previous or {}).get("version")
            if from_release and installed and not args.version and version_key(version) < version_key(installed):
                # A pre-release is never GitHub's "latest": an update from one would otherwise go back to the last
                # stable release.
                out.info(f"HOI4 Live Tools {installed} is installed; the latest release, {version}, is older, so "
                         "nothing was changed. Pass --version X.Y.Z to install a given release.")
                return EXIT_OK
            if from_release and previous and previous.get("version") == version and not args.version:
                out.info(f"HOI4 Live Tools {version} is the latest release; installing it again")
            # A staged release may have reached a different platform first. Keep
            # an existing server, native reader and registrations together until
            # the matching archive is published. A local archive stays explicit.
            if args.native == "auto":
                target, _ = native_target()
                if target and f"{NATIVE_BINARY}-{version}-{target}.tar.gz" not in sums:
                    raise InstallError(
                        f"The {target} runtime is not listed in release {version}. "
                        "Nothing was changed. Retry when the runtime for this computer is available.",
                        EXIT_NATIVE)
            work = tempfile.mkdtemp(prefix="hoi4live_dl_")
            src = fetch_payload(version, sums, work, out)
            if read_version(src) != version:
                raise InstallError(f"the downloaded app does not match release {version}")
        version = read_version(src)
        out.info(f"HOI4 Live Tools {version} -> {prefix}"
                 + (f" (upgrading from {previous.get('version')})" if previous else ""))
        os.makedirs(prefix, exist_ok=True)
        stage = tempfile.mkdtemp(prefix=".new-", dir=prefix)
        app = stage_app(src, prefix, stage, version, out)
        native = {"status": "skipped"}
        if args.native != "skip":
            try:
                native = stage_native(stage, version, sums, out, None if args.native == "auto" else args.native)
            except (InstallError, OSError, tarfile.TarError, EOFError) as exc:
                raise InstallError(f"native runtime: {exc}. No packages were replaced.", EXIT_NATIVE) from exc
            if native["status"] == "installed":
                native["path"] = native_binary(prefix)

        # A checksum entry alone does not mean the file is available. Both
        # packages must be here and verified before even updating dependencies.
        python = venv_python(prefix) if has_server() else None
        if has_server() and not args.skip_dependencies:
            python = ensure_venv(prefix, out, args.system_site_packages)
            install_requirements(python, app, out)
        remove_reader = previous and system() in ("win32", "linux") and native["status"] != "installed"
        count = None
        with activate_packages(prefix, stage, remove_reader):
            if has_server() and not args.skip_verify:
                try:
                    count = verify_server(prefix, version, out)
                except (InstallError, OSError) as exc:
                    raise InstallError(f"the server did not start: {exc}", EXIT_UNVERIFIED) from exc
    except (OSError, EOFError, zipfile.BadZipFile) as exc:
        raise InstallError(f"could not install HOI4 Live Tools: {exc}") from exc
    finally:
        if work:
            shutil.rmtree(work, ignore_errors=True)
        if stage:
            shutil.rmtree(stage, ignore_errors=True)
    registrations = []
    server = has_server() or native["status"] == "installed"
    if server:
        if clients:
            registrations = register_clients(clients, prefix, args.home)
            if play_supported(prefix):
                write_command(prefix)
                registrations += register_play(clients, prefix, args.home)
            show_registrations(registrations, out)
        else:
            out.info(f"no client registration requested; register later with: {COMMAND} register")
    else:
        if previous:
            registrations = remove_linux_clients(prefix, args.home)
            show_registrations(registrations, out)
        out.info("Linux client registration requires the native runtime. Run hoi4-live update to install it.")
    command = {"path": write_command(prefix)}
    if args.home:
        command["home"] = args.home
    link = {"path": None, "status": "not_requested"} if args.no_link else link_command(prefix, args.home)
    command["link"] = link["path"] if link["status"] == "linked" else None
    write_record(prefix, version, python, registrations, native, command)
    call = COMMAND if command["link"] else command["path"]
    if link["status"] == "conflict":
        out.warn(f"{link['path']} belongs to another command or installation. Left unchanged.")
    out.info(f"command: {call}" + ("  (no folder of your PATH could take a link)"
                                   if link["status"] == "no_path_folder" else ""))
    ready = None if args.skip_selftest else run_doctor(prefix, out)
    summary = {"version": version, "prefix": prefix, "launcher": launcher_path(prefix) if server else None,
               "tools": count, "registrations": registrations, "native": native, "command": command,
               "ready": ready, "environment_problems": ["the doctor lists steps to take"] if ready is False else []}
    if args.json:
        print(json.dumps(summary, indent=2))
    failed = registration_problems(registrations)
    for r in failed:
        out.warn(f"{r['client']}: {r['status']} - {r.get('detail', '')}")
    if failed:
        out.warn("installed and verified, but not every client is registered")
        return EXIT_REGISTRATION
    if ready is False:
        out.info(f"Installed. Do the steps listed above, then check again with: {call} doctor")
    elif has_server():
        out.info("Installed. Restart your coding client, then check that the hoi4-live server lists its tools "
                 "(Claude Code: /mcp).")
    else:
        out.info("Installed.")
    return EXIT_OK


def cmd_update(args, out):
    return cmd_install(args, out, from_release=True)


def cmd_doctor(args, out):
    prefix = os.path.abspath(args.prefix or default_prefix())
    if not os.path.isdir(os.path.join(prefix, "app")):
        raise InstallError(f"HOI4 Live Tools is not installed at {prefix}; run the install command first", EXIT_USAGE)
    ready = run_doctor(prefix, Output(False))
    return EXIT_OK if ready else EXIT_FAILED


def cmd_play(args, out):
    """The first campaign: the installed program's own front door (hoi4_live.firstrun)."""
    prefix = os.path.abspath(args.prefix or default_prefix())
    app = os.path.join(prefix, "app")
    if not os.path.isfile(os.path.join(app, "hoi4_live", "firstrun.py")):
        raise InstallError(f"no install with the play command at {prefix}; run: {COMMAND} update", EXIT_USAGE)
    argv = [sys.executable, "-m", "hoi4_live.firstrun", "--prefix", prefix]
    argv += ["--mode", args.mode] if args.mode else []
    argv += ["--plan", os.path.abspath(args.plan)] if args.plan else []
    argv += ["--launch"] if args.launch else []
    argv += ["--wait", str(args.wait)] if args.wait else []
    argv += ["--until", args.until] if args.until else []
    argv += ["--idle-pause", str(args.idle_pause)] if args.idle_pause is not None else []
    argv += ["--continue"] + ([args.continue_run] if args.continue_run != "last" else []) if args.continue_run else []
    argv += [part for part in [args.value] + list(args.more) if part]
    return run_app_module(prefix, argv, "play")


def run_app_module(prefix, argv, what, stdin=subprocess.DEVNULL):
    """Run one of the installed program's modules with this Python; Ctrl+C reaches it and ends it."""
    app = os.path.join(prefix, "app")
    env = dict(os.environ, PYTHONPATH=app, PYTHONIOENCODING="utf-8")
    try:
        # From the app folder: `python -m` puts the current folder first on the path, so a hoi4_live package in
        # the folder the user (or the coding client) runs from would otherwise shadow the installed one.
        return subprocess.run(argv, env=env, stdin=stdin, cwd=app).returncode
    except KeyboardInterrupt:
        return 130
    except OSError as exc:
        raise InstallError(f"the {what} command could not run: {exc}")


def cmd_stop(args, out):
    """End the running campaign: the supervisor writes the report and releases the game (which keeps running)."""
    prefix = os.path.abspath(args.prefix or default_prefix())
    if not os.path.isfile(os.path.join(prefix, "app", "hoi4_live", "play", "start.py")):
        raise InstallError(f"no install with the play command at {prefix}; run: {COMMAND} update", EXIT_USAGE)
    code = ("import sys; from hoi4_live.play import start; "
            "sys.exit(start.stop_active(sys.argv[1], sys.stdout))")
    return run_app_module(prefix, [sys.executable, "-c", code, prefix], "stop")


def cmd_report(args, out):
    """Read a campaign run against the bar: the audit from its files and the gate from the game's state."""
    prefix = os.path.abspath(args.prefix or default_prefix())
    if not os.path.isfile(os.path.join(prefix, "app", "hoi4_live", "play", "review.py")):
        raise InstallError(f"no install with the report command at {prefix}; run: {COMMAND} update", EXIT_USAGE)
    argv = [sys.executable, "-m", "hoi4_live.play.review", "--prefix", prefix]
    argv += ["--marks"] + [str(n) for n in args.marks] if args.marks else []
    argv += ["--no-baseline"] if args.no_baseline else []
    argv += [args.value] if args.value else []
    return run_app_module(prefix, argv, "report")


def cmd_mcp(args, out):
    """The hoi4-live-play MCP server on this process's standard streams (what the clients start)."""
    prefix = os.path.abspath(args.prefix or default_prefix())
    argv = [sys.executable, "-m", "hoi4_live.play.proxy", "--prefix", prefix]
    return run_app_module(prefix, argv, "mcp", stdin=None)


def cmd_start(args, out):
    """Run the Linux supervisor beside the registered MCP client."""
    prefix = os.path.abspath(args.prefix or default_prefix())
    if system() != "linux":
        raise InstallError("start is for Linux. On this system start the game normally.", EXIT_USAGE)
    if not linux_server_ready(prefix, read_record(prefix)):
        raise InstallError("no matching Linux runtime is installed. Run hoi4-live update.", EXIT_USAGE)
    argv = [sys.executable, "-m", "hoi4_live.platform.linux_start", "--prefix", prefix]
    if args.playset:
        argv += ["--playset", os.path.abspath(os.path.expanduser(args.playset))]
    if args.vanilla:
        argv.append("--vanilla")
    if args.test:
        argv.append("--test")
    if getattr(args, "hotkeys", None):
        argv += ["--hotkeys", os.path.abspath(os.path.expanduser(args.hotkeys))]
    return run_app_module(prefix, argv, "start")


GAME_EXECUTABLES = ("hoi4.exe", "hoi4", os.path.join("hoi4.app", "Contents", "MacOS", "hoi4"))


def cmd_game_dir(args, out):
    """Record where the game is installed, for a copy the Steam library search does not find."""
    prefix = os.path.abspath(args.prefix or default_prefix())
    if not os.path.isdir(os.path.join(prefix, "app")):
        raise InstallError(f"HOI4 Live Tools is not installed at {prefix}; run the install command first", EXIT_USAGE)
    if not args.value:
        raise InstallError(f"name the game's folder: {COMMAND} game-dir \"<folder>\"", EXIT_USAGE)
    folder = os.path.abspath(os.path.expanduser(args.value))
    if not any(os.path.isfile(os.path.join(folder, name)) for name in GAME_EXECUTABLES):
        raise InstallError(f"{folder} does not hold the game (no hoi4 executable in it); name the folder called "
                           "\"Hearts of Iron IV\"", EXIT_USAGE)
    path = os.path.join(prefix, "config.json")
    try:
        data = read_json_object(path)
    except (OSError, ValueError) as exc:
        raise InstallError(f"{path} cannot be read ({exc}); nothing was changed")
    data["game_dir"] = folder
    atomic_write(path, dump_json(data))
    out.info(f"game folder set to {folder}")
    return EXIT_OK


def cmd_register(args, out):
    check_platform()
    prefix = os.path.abspath(args.prefix or default_prefix())
    if system() == "linux" and not linux_server_ready(prefix, read_record(prefix)):
        show_registrations(remove_linux_clients(prefix, args.home), out)
        raise InstallError("Linux registration requires the matching native runtime. Run hoi4-live update.", EXIT_NATIVE)
    if not os.path.exists(launcher_path(prefix)):
        raise InstallError(f"HOI4 Live Tools is not installed at {prefix}; run: python install.py", EXIT_USAGE)
    clients = resolve_clients(args.register or args.clients, args.home)
    results = register_clients(clients, prefix, args.home)
    if play_supported(prefix):
        write_command(prefix)
        results += register_play(clients, prefix, args.home)
    for r in results:
        out.info(f"{r['client']}: {r['status']} ({r['path']})" + (f" - {r['detail']}" if r.get("detail") else ""))
    record = read_record(prefix) or {}
    if record:
        write_record(prefix, record.get("version", "?"), record.get("python", ""), results)
    return EXIT_REGISTRATION if registration_problems(results) else EXIT_OK


def cmd_unregister(args, out):
    clients = resolve_clients(args.register or args.clients or "all", args.home)
    results = unregister_clients(clients, args.home)
    results += [{**r, "server": PLAY_ID} for r in unregister_clients(clients, args.home, server_id=PLAY_ID)]
    for r in results:
        out.info(f"{r['client']}: {r['status']} ({r['path']})" + (f" - {r['detail']}" if r.get("detail") else ""))
    return EXIT_REGISTRATION if registration_problems(results) else EXIT_OK


def remove_after_exit(path, folder):
    """Windows: delete the running command file, then its folder when empty, a moment after this process ends."""
    line = f'cmd /c "ping -n 3 127.0.0.1 >nul & del /q "{path}" & rmdir "{folder}""'
    try:
        subprocess.Popen(line, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                         creationflags=0x00000008 | 0x00000200, close_fds=True)   # detached, own process group
    except OSError:
        pass


def cmd_uninstall(args, out):
    prefix = os.path.abspath(args.prefix or default_prefix())
    # Only the registrations of this install: another install's entry (another prefix) is left to that install.
    results = unregister_clients(list(CLIENTS), args.home, launcher_path(prefix))
    results += unregister_clients(list(CLIENTS), args.home, command_path(prefix), PLAY_ID)
    for r in results:
        if r["status"] != "absent":
            out.info(f"{r['client']}: {r['status']}" + (f" - {r['detail']}" if r.get("detail") else ""))
    link = unlink_command(read_record(prefix), prefix, args.home)
    if link:
        out.info(f"removed {link}")
    for name in ("app", "app.new", "app.old", "venv", "native", "native.new", "native.old"):
        shutil.rmtree(os.path.join(prefix, name), ignore_errors=True)
    # On Windows the command file that started this uninstall is still being read by the command prompt.
    running = COMMAND + ".cmd" if system() == "win32" and os.environ.get("HOI4_LIVE_COMMAND") else None
    for name in ("install.json", COMMAND, COMMAND + ".cmd") + (("config.json",) if args.purge else ()):
        if name == running:
            continue
        try:
            os.remove(os.path.join(prefix, name))
        except OSError:
            pass
    if args.purge:
        shutil.rmtree(os.path.join(prefix, "artifacts"), ignore_errors=True)
    if running:
        remove_after_exit(os.path.join(prefix, running), prefix)
    else:
        try:
            os.rmdir(prefix)
        except OSError:
            pass
    left = [name for name in ("app", "venv", "native") if os.path.exists(os.path.join(prefix, name))]
    if left:
        out.warn(f"could not remove {', '.join(left)} in {prefix}; close the programs that use them and retry")
        return EXIT_FAILED
    out.info(f"removed HOI4 Live Tools from {prefix}"
             + ("" if args.purge or not os.path.exists(prefix) else " (settings and artifacts kept; --purge removes them)"))
    return EXIT_OK


def cmd_status(args, out):
    prefix = os.path.abspath(args.prefix or default_prefix())
    record = read_record(prefix)
    installed = os.path.isdir(os.path.join(prefix, "app")) and bool(record)
    files = client_files(args.home)
    registered = {}
    for client in CLIENTS:
        path = files[client]
        try:
            if client == "codex":
                with open(path, encoding="utf-8-sig") as f:
                    block = _BLOCK.search(f.read())
                registered[client] = bool(block)
                if block and system() == "linux":
                    parent, launch = codex_launch(block, SERVER_ID)
                    line = _CODEX_ARGS.search(parent[1]) if parent else None
                    registered[client] = bool(launch and launch[1] == launcher_path(prefix)
                                              and line and line[1] == codex_args(launcher_args(prefix)))
            else:
                servers = read_json_object(path).get(_json_servers_key(client)) or {}
                entry = servers.get(SERVER_ID)
                registered[client] = isinstance(entry, dict) and is_ours(entry.get("command"))
                if registered[client] and system() == "linux":
                    expected = _json_entry(client, launcher_path(prefix), launcher_args(prefix))
                    registered[client] = all(entry.get(k) == expected.get(k) for k in ("command", "args"))
        except (OSError, ValueError):
            registered[client] = False
    server = installed and (linux_server_ready(prefix, record) if system() == "linux"
                            else os.path.exists(launcher_path(prefix)))
    if not server and system() == "linux":
        registered = dict.fromkeys(CLIENTS, False)
    status = {"installed": installed, "prefix": prefix, "version": (record or {}).get("version"),
              "launcher": launcher_path(prefix) if server else None, "registered": registered,
              "native": (record or {}).get("native"), "command": (record or {}).get("command")}
    print(json.dumps(status, indent=2))
    return EXIT_OK if installed else EXIT_FAILED


COMMANDS = ("install", "update", "doctor", "play", "start", "stop", "report", "mcp", "game-dir", "status", "register",
            "unregister", "uninstall")


def build_parser():
    parser = argparse.ArgumentParser(prog=COMMAND if os.environ.get("HOI4_LIVE_COMMAND") else "install.py",
                                     description=__doc__.split("\n\n")[0])
    parser.add_argument("command", nargs="?", default=None, choices=COMMANDS)
    parser.add_argument("value", nargs="?", default=None,
                        help="game-dir: the folder the game is installed in; play: the country (tag or name); "
                             "report: the run folder (default: the running or the last run)")
    parser.add_argument("more", nargs="*", help="play: the goal, in your words")
    parser.add_argument("--mode", choices=("fair", "meta"), default=None, help="play: the rule set")
    parser.add_argument("--plan", default=None, help="play: a strategist plan folder instead of a shipped plan")
    parser.add_argument("--launch", action="store_true", help="play: ask Steam to start the game")
    mods = parser.add_mutually_exclusive_group()
    mods.add_argument("--playset", metavar="FILE", help="start: use this dlc_load.json and its mod descriptors")
    mods.add_argument("--vanilla", action="store_true", help="start: use an empty playset")
    parser.add_argument("--test", action="store_true", help="start: explicitly enable test reads for this game")
    parser.add_argument("--hotkeys", metavar="FILE", help="start --test: JSON list of temporary GUI shortcuts")
    parser.add_argument("--wait", type=int, default=None, help="play: minutes to wait for the game (default 15)")
    parser.add_argument("--idle-pause", dest="idle_pause", type=int, default=None, metavar="MINUTES",
                        help="play: pause the game after this many minutes without a call from the agent (0: never)")
    parser.add_argument("--until", default=None, metavar="DATE",
                        help="play: end the run at this game date, for example 1938.01.01 (paused and saved there)")
    parser.add_argument("--continue", dest="continue_run", nargs="?", const="last", default=None, metavar="RUN",
                        help="play: the next segment of a campaign, from the save the last run wrote")
    parser.add_argument("--marks", nargs=3, type=int, default=None, metavar=("CIV", "MIL", "DIVS"),
                        help="report: factories and divisions to reach, instead of the game's own AI")
    parser.add_argument("--no-baseline", action="store_true", help="report: no comparison with the game's own AI")
    parser.add_argument("--prefix", help="install folder (default %%LOCALAPPDATA%%\\hoi4-live-tools on Windows, "
                                         "~/Library/Application Support/hoi4-live-tools on macOS, "
                                         "~/.local/share/hoi4-live-tools on Linux)")
    parser.add_argument("--version", default=None, help="install or update: the release to fetch (default: the "
                                                        "copy next to install.py, or the latest release)")
    parser.add_argument("--native", default="auto",
                        help="the native runtime: auto (download it for this computer, default), skip, or the "
                             "path of a hoi4-live-native .tar.gz")
    parser.add_argument("--no-link", action="store_true",
                        help="do not link the hoi4-live command into a folder of the PATH")
    parser.add_argument("--register", default=None,
                        help="clients to register: auto (those found, default), all, none, or a list of "
                             + ", ".join(CLIENTS))
    parser.add_argument("--clients", default=None, help="same as --register, for the register/unregister commands")
    parser.add_argument("--home", help=argparse.SUPPRESS)
    parser.add_argument("--quiet", action="store_true", help="print only warnings and errors")
    parser.add_argument("--json", action="store_true", help="print a JSON summary of an install")
    parser.add_argument("--purge", action="store_true", help="uninstall: also remove config.json and artifacts")
    parser.add_argument("--skip-dependencies", action="store_true", help=argparse.SUPPRESS)
    parser.add_argument("--skip-verify", action="store_true", help=argparse.SUPPRESS)
    parser.add_argument("--system-site-packages", action="store_true", help=argparse.SUPPRESS)
    parser.add_argument("--skip-selftest", action="store_true", help="do not run the doctor after installing")
    return parser


def main(argv=None):
    parser = build_parser()
    args = parser.parse_args(argv)
    if args.command is None:
        if os.environ.get("HOI4_LIVE_COMMAND"):
            # The installed command with no argument explains itself; it never reinstalls by accident.
            parser.print_help()
            return EXIT_USAGE
        args.command = "install"
    args.home = named_home(args.home)
    args.prefix = os.path.abspath(args.prefix or default_prefix(args.home))
    if not args.home:
        # Installed launchers pass their prefix only. Keep the original home for
        # later updates, client registrations and removal from a normal shell.
        command = (read_record(args.prefix) or {}).get("command")
        if isinstance(command, dict) and isinstance(command.get("home"), str):
            args.home = command["home"]
    out = Output(args.quiet)
    handlers = {"install": cmd_install, "update": cmd_update, "doctor": cmd_doctor, "play": cmd_play,
                "stop": cmd_stop, "report": cmd_report, "mcp": cmd_mcp, "start": cmd_start,
                "game-dir": cmd_game_dir,
                "register": cmd_register,
                "unregister": cmd_unregister, "uninstall": cmd_uninstall, "status": cmd_status}
    try:
        return handlers[args.command](args, out)
    except InstallError as exc:
        print(f"error: {exc}", file=sys.stderr, flush=True)
        return exc.code


if __name__ == "__main__":
    sys.exit(main())
