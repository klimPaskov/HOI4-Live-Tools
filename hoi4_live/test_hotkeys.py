"""Temporary hotkeys for an explicitly requested, isolated TESTING launch.

The source playset is read only. The independent watcher and stale-run recovery
use the same journal. No cleanup ever recursively removes a directory.
"""
from __future__ import annotations

import hashlib
import json
import os
from pathlib import Path, PureWindowsPath
import re
import secrets
import stat
import string
import subprocess
import sys
import time
from contextlib import contextmanager
from dataclasses import dataclass

from .errors import CapabilityUnavailable
from .hotkey_files import binding, chord
from .platform import current
from .platform.filelock import file_gate
from .testplan.clausewitz import _TOKEN, _unquote


_JOURNAL = ".lt-hotkeys.json"
_NAME = "HOI4 Live TEST hotkeys"
_BUTTONS = {"buttontype", "guibuttontype", "checkbuttontype", "guicheckbuttontype"}
PLACES = "hoi4_live_places"
_PLACES_GUI = "interface/" + PLACES + ".gui"
_PLACES_SCRIPT = "common/scripted_guis/" + PLACES + ".txt"


def _require(ok, reason):
    if not ok:
        raise ValueError(reason)


def _relative(name):
    _require(isinstance(name, str) and not re.search(r'[\\:"<>|?*\x00-\x1f]', name)
             and all(part not in ("", ".", "..") and not part.endswith((".", " "))
                     and not PureWindowsPath(part).is_reserved() for part in name.split("/")),
             "Unsafe hotkey overlay path.")
    return name


def _gui(name):
    _require(_relative(name).startswith("interface/") and name.lower().endswith(".gui"),
             "Expected an interface/*.gui file.")
    return name


def _descriptor(name):
    _require(re.fullmatch(r"mod/[^/]+\.mod", _relative(name)), "Expected mod/<name>.mod.")
    return name


def _tokens(text):
    for token in _TOKEN.finditer(text, int(text.startswith("\ufeff"))):
        s = token[0]
        if s != "\n" and not s.startswith("#"):
            _require(not s.startswith('"') or (len(s) > 1 and s.endswith('"')),
                     "Unterminated string in shortcut source.")
            yield token


def _blocks(text):
    """Retain spans, nesting and direct attributes. Ignore comments and quoted braces."""
    stack, blocks, previous, prior = [], [], "", ""
    for token in _tokens(text):
        value = token[0]
        if value == "{":
            if stack and previous == "=":
                stack[-1][2].setdefault(prior.lower(), None)
            frame = (prior.lower() if previous == "=" else "", token.end(), {}, tuple(stack))
            stack.append(frame)
            blocks.append(frame)
        elif value == "}":
            _require(stack, "Unbalanced GUI braces.")
            stack.pop()
        elif stack and previous == "=":
            props = stack[-1][2]
            key = prior.lower()
            if key == "name" and key in props:
                props[key] = None  # never guess which name the game will choose
            else:
                props[key] = _unquote(value)
        prior, previous = previous, value
    _require(not stack, "Unbalanced GUI braces.")
    return blocks


def _requested(requests, catalogue):
    _require(isinstance(requests, list) and requests, "Request at least one test shortcut.")
    pairs = {}
    for item in requests:
        _require(isinstance(item, dict) and not set(item) - {"screen", "action", "key"}
                 and all(isinstance(item.get(k), str) and item[k].strip() for k in ("screen", "action"))
                 and item["screen"] != "@engine", "Expected an exact GUI screen and button.")
        pair = item["screen"], item["action"]
        _require(pair not in pairs, "Duplicate shortcut request.")
        pairs[pair] = item.get("key")
    used = set()
    for row in catalogue["entries"]:
        _require(not row.get("own"), "The base catalogue already contains test shortcuts.")
        for field in ("action", "carrier"):
            _require((row["screen"], row.get(field)) not in pairs, "The button already has a binding.")
        if row.get("key"):
            used.add((*row["modifiers"], row["key"]))
    return pairs, used


def _choose(requested, used):
    # Keep automatic choices portable and away from engine controls, Steam
    # screenshots, console, map bookmarks, speed keys and desktop shortcuts.
    candidates = (prefix + letter for prefix in ("", "shift+", "ctrl+shift+", "ctrl+")
                  for letter in string.ascii_lowercase)
    for raw in candidates if requested is None else [requested]:
        _require(isinstance(raw, str), "A test shortcut must be a key name or chord.")
        key, mods = chord(raw)
        _require(key and "alt" not in mods and re.fullmatch("[A-Z]", key),
                 "Unsupported or reserved test shortcut.")
        if (*mods, key) not in used:
            used.add((*mods, key))
            return "+".join([*mods, key.lower()])
    raise ValueError("The test shortcut is already in use or no safe key remains.")


def _places(pairs, gui_files):
    """Make shortcut carriers for the game's own goto_state effect in the private mod."""
    actions = [action for screen, action in pairs if screen == PLACES]
    if not actions:
        return {}, {}
    _require(_PLACES_GUI not in gui_files and not any(PLACES in text for text in gui_files.values()),
             "The map shortcut window already exists.")
    gui = [f'guiTypes = {{ containerWindowType = {{ name = "{PLACES}"',
           'size = { width = 1 height = 1 }']
    script = [f'scripted_gui = {{ {PLACES} = {{ context_type = player_context window_name = "{PLACES}"',
              'visible = { always = yes } effects = {']
    for action in actions:
        state = re.fullmatch(r"state_([1-9][0-9]{0,9})", action)
        _require(state and int(state[1]) <= 2**31 - 1, "Use state_<positive state ID> for a map shortcut.")
        # The top bar uses off-screen button carriers to keep shortcuts active
        # without drawing over the map or occupying a mouse target.
        gui.append(f'buttonType = {{ name = "{action}" position = {{ x = -9000 y = -9000 }} '
                   'quadTextureSprite = "GFX_empty_button" }')
        script.append(f'{action}_click = {{ goto_state = {state[1]} }}')
    return ({_PLACES_GUI: "\n".join(gui + ["} }", ""])},
            {_PLACES_SCRIPT: "\n".join(script + ["} } }", ""]).encode("utf-8")})


def _overlay(catalogue, gui_files, requests, mod_id):
    pairs, used = _requested(requests, catalogue)
    places, scripts = _places(pairs, gui_files)
    if places:
        gui_files = {**gui_files, **places}
    matches = {}
    for name, text in gui_files.items():
        _gui(name)
        if not any(action in text for _, action in pairs):
            continue
        for kind, offset, props, parents in _blocks(text):
            if kind not in _BUTTONS or not props.get("name"):
                continue
            path = [frame[2]["name"] for frame in parents if frame[2].get("name")] + [props["name"]]
            pair = path[0], path[-1]
            if pair in pairs:
                _require(pair not in matches, "Ambiguous test button.")
                _require(not {"keybind", "shortcut"}.intersection(props), "The button already has a binding.")
                matches[pair] = name, offset, path
    edits, rows = {}, []
    # Honor explicit choices first so an automatic allocation can't take one.
    raw = {pair: _choose(pairs[pair], used) for pair in sorted(pairs, key=lambda p: pairs[p] is None)}
    for pair in pairs:
        _require(pair in matches, "The requested test button was not found.")
        name, offset, path = matches[pair]
        source = dict(kind="test", file=name, line=gui_files[name].count("\n", 0, offset) + 1, mod=mod_id)
        row = binding(*pair, raw[pair], source, path=path)
        row["own"] = True
        rows.append(row)
        edits.setdefault(name, []).append((offset, raw[pair]))
    for name, changes in edits.items():
        text = gui_files[name]
        _require("\ufffd" not in text, "Refusing to rewrite a lossy GUI decoding.")
        for pos, key in sorted(changes, reverse=True):
            text = text[:pos] + f' shortcut = "{key}" ' + text[pos:]
        edits[name] = text.encode("utf-8")
    edits.update(scripts)
    return rows, edits


def _rebase(text, user):
    """Rebase only the content path. Never make a copy of the active mod tree."""
    _require('\\"' not in text and "\0" not in text, "Ambiguous descriptor quoting.")
    tokens = iter(_tokens(text))
    chosen = None
    for key in tokens:
        op, value = next(tokens, None), next(tokens, None)
        _require(op and op[0] == "=" and value and value[0] not in ("}", "=")
                 and re.fullmatch(r"\w+", key[0]), "Invalid mod descriptor assignment.")
        field = key[0].lower()
        if field in ("path", "archive"):
            _require(chosen is None and value[0] != "{", "Expected one mod path or archive.")
            chosen = field, value
        elif value[0] == "{":
            for item in tokens:
                if item[0] == "}":
                    break
                _require(item[0] not in ("{", "="), "Invalid descriptor list.")
            else:
                raise ValueError("Unclosed descriptor list.")
        elif field == "replace_path":
            _relative(_unquote(value[0]).rstrip("/"))
    _require(chosen, "Missing mod path or archive.")
    field, token = chosen
    raw = _unquote(token[0]).replace("\\", "/").rstrip("/")
    target = Path(raw)
    if not target.is_absolute():
        target = (user / _relative(raw)).resolve(strict=True)
        _require(user in target.parents, "The relative mod path escapes the selected playset.")
    else:
        target = target.resolve(strict=True)
    _require((target.is_file() if field == "archive" else target.is_dir())
             and target != user and target not in user.parents
             and not re.search(r'["\\\x00-\x1f]', target.as_posix()), "Invalid mod content path.")
    return (text[:token.start()] + '"' + target.as_posix() + '"' + text[token.end():]).encode("utf-8")


def _digest(data):
    return hashlib.sha256(data).hexdigest()


def _json(data):
    return json.dumps(data, ensure_ascii=False, separators=(",", ":")).encode("utf-8")


def _check(path, *, folder=False):
    st = path.lstat()
    _require(not (getattr(st, "st_file_attributes", 0) & stat.FILE_ATTRIBUTE_REPARSE_POINT)
             and (stat.S_ISDIR(st.st_mode) if folder else stat.S_ISREG(st.st_mode) and st.st_nlink == 1)
             and path.resolve(strict=True) == path, "Expected a direct private path, without links.")
    return [st.st_dev, st.st_ino]


def _read(path):
    _check(path)
    return path.read_bytes()


def _stage(playset, mods):
    originals, files = {}, {}

    def source(path):
        data = _read(path)
        _require(len(data) <= 65536, "Launcher data exceeds 64 KiB.")
        originals[str(path)] = _digest(data)
        return data.decode("utf-8-sig")

    load = {"disabled_dlcs": [], "enabled_mods": []}
    if playset is not None:
        playset = Path(playset).absolute()
        _require(playset.name == "dlc_load.json", "Expected the source dlc_load.json.")
        data = json.loads(source(playset))
        _require(isinstance(data, dict) and isinstance(data.get("enabled_mods"), list)
                 and isinstance(data.get("disabled_dlcs", []), list)
                 and not set(data) - set(load), "Invalid source playset.")
        load.update(data)
        for dlc in load["disabled_dlcs"]:
            _relative(dlc)
        for name in load["enabled_mods"]:
            _descriptor(name)
            _require(name.casefold() not in files, "Duplicate enabled mod.")
            files[name.casefold()] = _rebase(source(playset.parent / name), playset.parent)
    _require([m["id"] for m in mods] == load["enabled_mods"], "The active playset changed. Refresh shortcuts.")
    return load, {name: files[name.casefold()] for name in load["enabled_mods"]}, originals


def _identity(identity):
    return [identity.pid, identity.creation_time, os.path.normcase(identity.executable_path)]


def _alive(saved):
    pid, started, image = saved
    _require(type(pid) is int and pid > 0 and type(started) is int and started > 0
             and isinstance(image, str) and os.path.isabs(image), "Incomplete process identity.")
    try:
        # PID reuse is an exit. Denied metadata is not evidence of an exit.
        actual = _identity(current().capture_process_identity(pid))
    except (OSError, RuntimeError, CapabilityUnavailable):
        return current().pid_alive(pid)
    if actual[1] != started:
        return False
    # An exec in place is neither an exit nor a reason to remove files from
    # under a live process. Keep the lease until this incarnation goes away.
    return actual == saved or current().pid_alive(pid)


@dataclass(frozen=True)
class _Claim:
    run: Path
    run_id: list
    profile_id: object
    controller: list


def claim(run_dir, user_dir):
    """Prove that the caller allocated a new, empty profile for this run."""
    root = Path(run_dir).absolute()
    profile = Path(user_dir).absolute()
    _require(profile == root / "profile", "Only the private run/profile directory can be staged.")
    run_id = _check(root, folder=True)
    profile_id = None
    if os.path.lexists(profile):
        profile_id = _check(profile, folder=True)
        _require(not any(profile.iterdir()), "Test shortcuts require a fresh profile.")
    _require(not os.path.lexists(root / _JOURNAL), "A previous test shortcut lease needs recovery.")
    return _Claim(root, run_id, profile_id, _identity(current().capture_process_identity(os.getpid())))


def _new(path, data):
    with path.open("xb") as file:
        try:
            file.write(data)
            file.flush()
            os.fsync(file.fileno())
        except BaseException:
            created = os.fstat(file.fileno())
            file.close()
            if os.path.samestat(created, path.lstat()):
                path.unlink()
            raise


def _replace(path, nonce, data):
    tmp = path.with_name(".lt-hotkeys-" + nonce + ".tmp")
    _new(tmp, data)
    try:
        _check(path)
        os.replace(tmp, path)
    finally:
        tmp.unlink(missing_ok=True)


def _load(root, nonce=None):
    if not os.path.lexists(root / _JOURNAL):
        return None
    state = json.loads(_read(root / _JOURNAL))
    _require(state.get("schema") == 1 and state.get("root") == _check(root, folder=True)
             and re.fullmatch("[0-9a-f]{32}", state.get("nonce", "")), "Invalid test shortcut journal.")
    if nonce is not None and state["nonce"] != nonce:
        return None
    return state


@contextmanager
def _locked(root, nonce):
    """Serialize a controller handoff, watcher exit and concurrent stale recovery."""
    marker = root / _JOURNAL
    if not os.path.lexists(marker):
        yield None
        return
    gate = root / (".lt-hotkeys-" + nonce + ".ready")
    if os.path.lexists(gate):
        _check(gate)
    try:
        with file_gate(str(gate)):
            yield _load(root, nonce)
    finally:
        # A nonce is never reused. Once the journal is gone no future lease
        # can lock this inode. On Windows the last waiter removes the gate.
        if not os.path.lexists(marker):
            try:
                gate.unlink(missing_ok=True)
            except PermissionError:
                pass


def _mod(nonce):
    return "mod/hoi4_live_hotkeys_" + nonce


def _safe_files(state):
    base = _mod(state["nonce"])
    files = state["files"]
    _require(base + ".mod" in files and "dlc_load.json" in files, "Incomplete hotkey journal.")
    for name in files:
        if name in ("dlc_load.json", base + "/descriptor.mod", base + "/" + _PLACES_SCRIPT):
            continue
        if name.startswith(base + "/"):
            _gui(name[len(base) + 1:])
        else:
            _descriptor(name)
    return files


def _mirror(root):
    return root.parent / "current" / "userdata"


def _restore_mirror(root, state):
    mirror = state.get("mirror")
    user = _mirror(root)
    pending = state.get("pending_mirror")
    if not (mirror or pending) or not os.path.lexists(user):
        return
    if pending:
        _require(_check(root.parent, folder=True) == pending, "Native run directory was replaced.")
    _check(user.parent, folder=True)
    identity = _check(user, folder=True)
    if mirror:
        _require(identity == mirror["identity"], "Native user directory was replaced.")
    name = _mod(state["nonce"]) + ".mod"
    descriptor = user / name
    playset = user / "dlc_load.json"
    if os.path.lexists(descriptor):
        _require(_digest(_read(descriptor)) == state["files"][name], "Native test descriptor changed.")
    if not mirror:
        # The controller may have died after the native launcher copied the
        # descriptor but before it published a session. The fresh run was
        # reserved while absent. Require the exact nonce and content as well.
        if not os.path.lexists(descriptor):
            return
        if os.path.lexists(playset):
            load = json.loads(_read(playset))
            original = json.loads(_read(root / "profile" / "dlc_load.json"))
            _require(original["enabled_mods"].pop() == name, "Private test playset changed.")
            if load != original:
                _require(load["enabled_mods"].pop() == name and load == original,
                         "Native test playset changed.")
                _replace(playset, state["nonce"], _json(load))
        descriptor.unlink()
        return
    data = _read(playset)
    if _digest(data) == mirror["digest"]:
        load = json.loads(data)
        _require(load["enabled_mods"].pop() == name, "Native test playset changed.")
        _replace(playset, state["nonce"], _json(load))
    else:
        _require(_digest(data) == mirror["restored"], "Native test playset changed.")
    descriptor.unlink(missing_ok=True)


def _remove(root, state):
    """Preflight every owned path before unlinking any of them. Preserve saves and settings."""
    profile = root / "profile"
    files = _safe_files(state)
    directories, paths = set(), []
    if os.path.lexists(profile):
        identity = _check(profile, folder=True)
        _require(state["profile"] in (None, identity), "Private test profile was replaced.")
        for name, digest in files.items():
            path = profile / name
            for parent in path.parents:
                if parent == profile:
                    break
                if os.path.lexists(parent):
                    _check(parent, folder=True)
                    directories.add(parent)
            if os.path.lexists(path):
                _require(_digest(_read(path)) == digest, "An owned test file changed. Preserving it for recovery.")
                paths.append(path)
    _restore_mirror(root, state)
    if "windows_image" in state:
        from .platform.windows_shortcuts import remove_image
        remove_image(root, state["windows_image"])
    for path in paths:
        path.unlink(missing_ok=True)
        _require(not os.path.lexists(path), "A test shortcut file remains after cleanup.")
    if state["created_profile"]:
        directories.add(profile)
    for directory in sorted(directories, key=lambda p: len(p.parts), reverse=True):
        if directory.is_dir() and not any(directory.iterdir()):
            directory.rmdir()

    # Only the launcher files we actually staged can be source witnesses.
    unchanged = True
    for original, digest in state["originals"].items():
        path = Path(original)
        _require(path.is_absolute() and (path.name == "dlc_load.json"
                 or (path.parent.name == "mod" and path.suffix == ".mod")), "Invalid source witness.")
        try:
            unchanged &= _digest(_read(path)) == digest
        except (ValueError, OSError):
            unchanged = False
    (root / _JOURNAL).unlink()
    _require(unchanged, "Source playset or descriptor changed during the test run.")


def _recover(root, nonce, *, close=False):
    with _locked(root, nonce) as state:
        return _retire(root, state, close)


def _retire(root, state, close):
    if state is None:
        return True
    if state["child"] and _alive(state["child"]):
        return False
    if not state["final"] and not close:
        if _alive(state["controller"]):
            return False
        # A controller can die between spawning the game and publishing its
        # identity. A named lookup can veto cleanup, never authorize control.
        if current().find_processes("hoi4.exe" if os.name == "nt" else "hoi4"):
            return False
    _remove(root, state)
    return True


def recover(run_dir):
    """Recover a known private run. False means its controller or game may still need the overlay."""
    root = Path(run_dir).absolute()
    try:
        state = _load(root)
    except FileNotFoundError:
        return not os.path.lexists(root / _JOURNAL)
    return state is None or _recover(root, state["nonce"])


def _watch(root, nonce):
    if _load(root, nonce) is None:
        return
    _new(root / (".lt-hotkeys-" + nonce + ".ready"), b"")
    while not _recover(root, nonce):
        time.sleep(0.25)


def _spawn_watcher(root, nonce):
    options = dict(creationflags=subprocess.CREATE_NO_WINDOW | subprocess.CREATE_NEW_PROCESS_GROUP) \
        if os.name == "nt" else dict(start_new_session=True)
    proc = subprocess.Popen([sys.executable, "-B", "-m", "hoi4_live.test_hotkeys", str(root), nonce],
                            cwd=str(Path(__file__).resolve().parents[1]), stdin=subprocess.DEVNULL,
                            stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, **options)
    deadline = time.monotonic() + 10
    ready = root / (".lt-hotkeys-" + nonce + ".ready")
    while not ready.exists():
        if proc.poll() is not None or time.monotonic() > deadline:
            raise RuntimeError("The test shortcut cleanup watcher did not start.")
        time.sleep(0.025)
    return proc


class Lease:
    def __init__(self, root, nonce, catalogue, entries, watcher):
        self.root, self.nonce = root, nonce
        self.catalogue, self.entries = catalogue, entries
        self.playset = root / "profile" / "dlc_load.json"
        self._watcher = watcher

    @contextmanager
    def _update(self):
        with _locked(self.root, self.nonce) as state:
            _require(state and state["controller"] == _identity(current().capture_process_identity(os.getpid())),
                     "The controller does not own this test shortcut lease.")
            yield state
            _replace(self.root / _JOURNAL, self.nonce, _json(state))

    def watch(self, identity, *, final=True):
        """Publish the exact game identity. A launch supervisor can be attached first with final=False."""
        with self._update() as state:
            _require(not state["final"] and _identity(current().capture_process_identity(identity.pid)) == _identity(identity),
                     "A test shortcut lease needs the exact live child identity.")
            state.update(child=_identity(identity), final=bool(final))

    def expect_mirror(self, userdata):
        """Reserve the native copy before the supervisor can create any files."""
        with self._update() as state:
            user = Path(userdata).absolute()
            _require(user == _mirror(self.root) and not os.path.lexists(user.parent)
                     and not state["child"], "Expected an unused native run directory.")
            state["pending_mirror"] = _check(self.root.parent, folder=True)

    def mirror(self, userdata):
        """Attach only the native Linux launcher's exact private copy of this playset."""
        with self._update() as state:
            user = Path(userdata).absolute()
            _require(user == _mirror(self.root) and state["child"] and _alive(state["child"]),
                     "Expected the current live test run's native userdata.")
            identity = _check(user, folder=True)
            data = _read(user / "dlc_load.json")
            load = json.loads(data)
            name = _mod(self.nonce) + ".mod"
            _require(load == json.loads(_read(self.playset)) and load["enabled_mods"].pop() == name
                     and _digest(_read(user / name)) == state["files"][name], "Native test playset does not match.")
            state["mirror"] = dict(identity=identity, digest=_digest(data), restored=_digest(_json(load)))

    def close(self):
        """Clean after an aborted start or an exited child. A live child keeps its watcher."""
        done = _recover(self.root, self.nonce, close=True)
        if done and self._watcher is not None:
            self._watcher.wait(timeout=10)
        return done


def prepare(run_dir, user_dir, *, proof, testing, catalogue, gui_files, requests, source_playset=None):
    """Stage a private final mod before launch. The caller must watch the child and close in finally."""
    _require(testing is True, "Temporary shortcuts require explicit TESTING.")
    _require(isinstance(proof, _Claim) and proof == claim(run_dir, user_dir), "Private profile ownership changed.")
    root, profile = proof.run, proof.run / "profile"
    nonce = secrets.token_hex(16)
    base = _mod(nonce)
    name = base + ".mod"
    _require(catalogue.get("schema") == 1, "Unsupported shortcut catalogue.")
    entries, edited = _overlay(catalogue, gui_files, requests, name)
    load, files, originals = _stage(source_playset, catalogue["mod_set"])
    _require(name not in files and not re.search(r'["\\\x00-\x1f]', root.as_posix()), "Unsafe private mod path.")
    load["enabled_mods"].append(name)
    mod = dict(id=name, name=_NAME, version="1")
    private = dict(catalogue, mod_set=catalogue["mod_set"] + [mod], entries=catalogue["entries"] + entries)
    private.pop("fingerprint", None)
    descriptor = f'name="{_NAME}"\nversion="1"\n'
    files[name] = (descriptor + f'path="{(profile / base).as_posix()}"\n').encode("utf-8")
    files[base + "/descriptor.mod"] = descriptor.encode("utf-8")
    files.update({base + "/" + rel: data for rel, data in edited.items()})
    files["dlc_load.json"] = _json(load)
    state = dict(schema=1, nonce=nonce, root=proof.run_id, profile=proof.profile_id,
                 created_profile=proof.profile_id is None, controller=proof.controller, child=None,
                 final=False, files={path: _digest(data) for path, data in files.items()}, originals=originals)
    _new(root / _JOURNAL, _json(state))
    watcher = None
    try:
        watcher = _spawn_watcher(root, nonce)
        if proof.profile_id is None:
            profile.mkdir(mode=0o700)
            state["profile"] = _check(profile, folder=True)
            with _locked(root, nonce):
                _replace(root / _JOURNAL, nonce, _json(state))
        for rel, data in files.items():
            parent = profile
            for part in Path(rel).parts[:-1]:
                parent = parent / part
                parent.mkdir(mode=0o700, exist_ok=True)
                _check(parent, folder=True)
            _new(profile / rel, data)
        return Lease(root, nonce, private, entries, watcher)
    except BaseException:
        _recover(root, nonce, close=True)
        if watcher is not None:
            watcher.wait(timeout=10)
        raise


if __name__ == "__main__":
    _watch(Path(sys.argv[1]), sys.argv[2])
