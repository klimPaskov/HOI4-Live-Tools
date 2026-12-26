"""The installer's release download, checksum, native runtime, command and whole-flow decisions.

Nothing here touches the network, the real home folder or a system setting: releases come from a temporary
folder (HOI4_LIVE_RELEASE_BASE), helper programs go through install.run_tool, and the home is a temporary one.
"""

import contextlib
import hashlib
import io
import json
import os
import shutil
import subprocess
import sys
import tarfile
import tempfile
import time
import unittest
import zipfile
from unittest import mock

import helpers  # noqa: F401

sys.path.insert(0, os.path.join(helpers.ROOT, "scripts"))
import install  # noqa: E402
import build_release  # noqa: E402
import release_targets  # noqa: E402

VERSION = install.read_version(helpers.ROOT)
FAKE_NATIVE = """#!/bin/sh
case "$1" in
  --supported-builds) echo '{"runtime":"VERSION","system":"SYSTEM"}' ;;
  --list-tools) echo '{"tools":[{"name":"hoi4_overview"},{"name":"hoi4_time"}]}' ;;
  --doctor) echo "memory access is ready"; exit 0 ;;
  *) exit 9 ;;
esac
"""


def sha(data):
    return hashlib.sha256(data).hexdigest()


def native_archive(version, target, files=None, extra=None):
    """A native release archive like scripts/package_native.py writes, holding a stand-in runtime."""
    top = f"hoi4-live-native-{version}-{target}"
    binary = install.NATIVE_BINARY + (".exe" if target.startswith("windows") else "")
    script = FAKE_NATIVE.replace("VERSION", version).replace("SYSTEM", target.split("-")[0])
    stub = version if binary.endswith(".exe") else script
    files = files if files is not None else {binary: stub.encode(),
                                             "debugger.entitlements": b"<plist/>", "LICENSE": b"licence"}
    raw = io.BytesIO()
    with tarfile.open(fileobj=raw, mode="w:gz") as tar:
        for name, data in files.items():
            info = tarfile.TarInfo(f"{top}/{name}")
            info.size = len(data)
            info.mode = 0o755 if name == binary else 0o644
            tar.addfile(info, io.BytesIO(data))
        for info in extra or ():
            tar.addfile(info)
    return raw.getvalue()


class Sandbox(unittest.TestCase):
    """A temporary home, prefix and release folder, with the client and data-folder variables cleared."""

    def setUp(self):
        self.tmp = tempfile.mkdtemp(prefix="hoi4live_flow_")
        self.addCleanup(shutil.rmtree, self.tmp, True)
        self.home = os.path.join(self.tmp, "home")
        self.prefix = os.path.join(self.tmp, "prefix")
        self.release = os.path.join(self.tmp, "release")
        for folder in (self.home, self.release):
            os.makedirs(folder)
        self.env = {k: v for k, v in os.environ.items()
                    if k not in ("CLAUDE_CONFIG_DIR", "CODEX_HOME", "XDG_DATA_HOME", "HOI4_LIVE_PREFIX",
                                 "HOI4_LIVE_COMMAND", "HOI4_LIVE_VERSION", "HOI4_LIVE_INSTALL_ARGS")}
        self.env.update({"HOI4_LIVE_RELEASE_BASE": self.release, "HOI4_LIVE_HOME": self.home, "HOME": self.home,
                         "LOCALAPPDATA": os.path.join(self.tmp, "localappdata"), "USERPROFILE": self.home})
        patcher = mock.patch.dict(os.environ, self.env, clear=True)
        patcher.start()
        self.addCleanup(patcher.stop)

    def publish(self, native=True, version=VERSION):
        """Fill the release folder with the real Python archive, stand-in native archives and the checksums."""
        archive, _digest, _count = build_release.build(self.release, allow_dirty=True)
        names = [os.path.basename(archive), "install.py"]
        shutil.copyfile(os.path.join(helpers.ROOT, "install.py"), os.path.join(self.release, "install.py"))
        if native:
            for target in ("macos-arm64", "linux-x86_64", "windows-x86_64"):
                name = f"hoi4-live-native-{version}-{target}.tar.gz"
                with open(os.path.join(self.release, name), "wb") as f:
                    f.write(native_archive(version, target))
                names.append(name)
        self.write_sums(names)

    def write_sums(self, names):
        with open(os.path.join(self.release, install.SUMS_NAME), "w", encoding="utf-8", newline="\n") as f:
            for name in names:
                with open(os.path.join(self.release, name), "rb") as g:
                    f.write(f"{sha(g.read())}  {name}\n")

    def run_main(self, *argv):
        """install.main with a signature check that accepts the stand-in runtime. Returns (code, output)."""
        text = io.StringIO()
        run_tool = install.run_tool

        def run_fixture(args, **kwargs):
            # Windows cannot run the shell script in our fixture.
            if args[0].endswith("hoi4-live-native.exe"):
                with open(args[0], encoding="utf-8") as f:
                    version = f.read()
                if args[1] == "--supported-builds":
                    return 0, json.dumps({"runtime": version, "system": "windows"})
                if args[1] == "--list-tools":
                    return 0, '{"tools":[{"name":"hoi4_overview"},{"name":"hoi4_time"}]}'
                return 9, ""
            return run_tool(args, **kwargs)

        with mock.patch.object(install, "signature_ok", return_value=True), \
                mock.patch.object(install, "run_tool", side_effect=run_fixture), \
                contextlib.redirect_stdout(text), contextlib.redirect_stderr(text):
            code = install.main(list(argv) + ["--prefix", self.prefix, "--home", self.home])
        return code, text.getvalue()

    def record(self):
        with open(os.path.join(self.prefix, "install.json"), encoding="utf-8") as f:
            return json.load(f)


class ReleaseTests(Sandbox):
    def test_locations_for_the_release_page_and_a_local_folder(self):
        self.assertEqual(install.asset_location("1.2.3", "a.zip"), os.path.join(self.release, "a.zip"))
        with mock.patch.dict(os.environ, {"HOI4_LIVE_RELEASE_BASE": "https://example.invalid/releases/"}):
            self.assertEqual(install.asset_location(None, "a.zip"),
                             "https://example.invalid/releases/latest/download/a.zip")
            self.assertEqual(install.asset_location("1.2.3", "a.zip"),
                             "https://example.invalid/releases/download/v1.2.3/a.zip")
        with mock.patch.dict(os.environ, {"HOI4_LIVE_RELEASE_BASE": ""}):
            self.assertTrue(install.asset_location(None, "a").startswith(
                "https://github.com/hoopsmc/HOI4-Live-Tools/releases/latest/download/"))

    def test_only_https_and_local_files_are_fetched(self):
        for location in ("http://example.invalid/x", "ftp://example.invalid/x", "file:///etc/hosts"):
            with self.assertRaises(install.InstallError):
                install.fetch_url(location)
        with self.assertRaises(install.InstallError) as caught:
            install.fetch_url(os.path.join(self.release, "absent"))
        self.assertIn("could not download", str(caught.exception))

    def test_sums_name_the_latest_version_and_refuse_a_missing_one(self):
        self.assertEqual(install.parse_sums(f"{'a' * 64}  x.zip\n{'B' * 64} *y.tar.gz\nnot a line\n"),
                         {"x.zip": "a" * 64, "y.tar.gz": "b" * 64})
        with open(os.path.join(self.release, install.SUMS_NAME), "w", encoding="utf-8") as f:
            f.write(f"{'a' * 64}  hoi4-live-tools-9.8.7.zip\n{'b' * 64}  hoi4-live-native-9.8.7-linux-x86_64.tar.gz\n")
        sums, version = install.release_sums()
        self.assertEqual(version, "9.8.7")
        self.assertIn("hoi4-live-native-9.8.7-linux-x86_64.tar.gz", sums)
        with self.assertRaises(install.InstallError):
            install.release_sums("1.0.0")
        with open(os.path.join(self.release, install.SUMS_NAME), "w", encoding="utf-8") as f:
            f.write("nothing useful\n")
        with self.assertRaises(install.InstallError):
            install.release_sums()

    def test_a_download_is_refused_unless_its_checksum_matches(self):
        out = install.Output(quiet=True)
        with open(os.path.join(self.release, "a.bin"), "wb") as f:
            f.write(b"payload")
        self.assertEqual(install.fetch_checked("1.0.0", "a.bin", {"a.bin": sha(b"payload")}, out), b"payload")
        with self.assertRaises(install.InstallError) as caught:
            install.fetch_checked("1.0.0", "a.bin", {"a.bin": sha(b"other")}, out)
        self.assertIn("does not match its checksum", str(caught.exception))
        with self.assertRaises(install.InstallError) as caught:
            install.fetch_checked("1.0.0", "a.bin", {}, out)
        self.assertIn("not listed", str(caught.exception))

    def test_archives_cannot_write_outside_their_folder(self):
        for name in ("../evil.py", "/abs/evil.py", "top/../../evil.py", "C:/evil.py"):
            raw = io.BytesIO()
            with zipfile.ZipFile(raw, "w") as z:
                z.writestr(name, "x")
            with self.assertRaises(install.InstallError, msg=name):
                install.unpack_payload(raw.getvalue(), os.path.join(self.tmp, "out"))
        self.assertFalse(os.path.exists(os.path.join(self.tmp, "evil.py")))
        raw = io.BytesIO()
        with zipfile.ZipFile(raw, "w") as z:
            z.writestr("one/a.txt", "x")
            z.writestr("two/b.txt", "x")
        with self.assertRaises(install.InstallError):
            install.unpack_payload(raw.getvalue(), os.path.join(self.tmp, "out2"))

    def test_native_archive_takes_plain_files_of_one_folder_only(self):
        folder = os.path.join(self.tmp, "native")
        os.makedirs(folder)
        names = install.unpack_native(native_archive("1.0.0", "linux-x86_64"), folder)
        self.assertIn(install.NATIVE_BINARY, names)
        if os.name != "nt":
            self.assertTrue(os.access(os.path.join(folder, install.NATIVE_BINARY), os.X_OK))
        link = tarfile.TarInfo("hoi4-live-native-1.0.0-linux-x86_64/link")
        link.type, link.linkname = tarfile.SYMTYPE, "/etc/passwd"
        nested = tarfile.TarInfo("hoi4-live-native-1.0.0-linux-x86_64/deep/file")
        for bad in (native_archive("1.0.0", "linux-x86_64", extra=[link]),
                    native_archive("1.0.0", "linux-x86_64", extra=[nested]),
                    native_archive("1.0.0", "linux-x86_64", files={"LICENSE": b"x"}),
                    b"not an archive"):
            with self.assertRaises(install.InstallError) as caught:
                install.unpack_native(bad, folder)
            self.assertEqual(caught.exception.code, install.EXIT_NATIVE)


class SourceTests(unittest.TestCase):
    def test_install_py_compiles_without_a_warning_on_every_python(self):
        # A fresh copy is compiled by the user's Python; a warning there would land in the command's output.
        import warnings
        with open(os.path.join(helpers.ROOT, "install.py"), encoding="utf-8") as f:
            source = f.read()
        with warnings.catch_warnings():
            warnings.simplefilter("error")
            compile(source, "install.py", "exec")


class NativeTargetTests(unittest.TestCase):
    def test_native_probe_rejects_another_platform_or_a_missing_reader(self):
        windows = json.dumps({"runtime": VERSION, "system": "windows"})
        linux = json.dumps({"runtime": VERSION, "system": "linux"})
        for replies in ([(0, linux)], [(1, "failed")], [(0, windows), (0, '{"tools":[{}]}')]):
            with mock.patch.object(install, "system", return_value="win32"), \
                    mock.patch.object(install, "run_tool", side_effect=replies), \
                    self.assertRaises(install.InstallError) as caught:
                install.verify_native("stand-in.exe", "windows-x86_64", VERSION, install.Output(True))
            self.assertEqual(caught.exception.code, install.EXIT_NATIVE)

    def test_each_computer_gets_its_build_or_a_reason(self):
        self.assertEqual(install.native_target("darwin", "arm64"), ("macos-arm64", None))
        self.assertEqual(install.native_target("linux", "x86_64"), ("linux-x86_64", None))
        self.assertEqual(install.native_target("linux", "AMD64"), ("linux-x86_64", None))
        self.assertEqual(install.native_target("win32", "AMD64"), ("windows-x86_64", None))
        self.assertEqual(install.native_target("win32", "x86_64"), ("windows-x86_64", None))
        for platform, machine, word in (("darwin", "x86_64", "Intel"), ("linux", "aarch64", "x86_64 Linux"),
                                        ("win32", "ARM64", "Windows")):
            target, reason = install.native_target(platform, machine)
            self.assertIsNone(target)
            self.assertIn(word, reason)

    def test_a_translated_python_on_apple_silicon_still_gets_the_arm_build(self):
        with mock.patch.object(install.host_platform, "machine", return_value="x86_64"), \
                mock.patch.object(install, "run_tool", return_value=(0, "1\n")):
            self.assertEqual(install.native_target("darwin"), ("macos-arm64", None))
        with mock.patch.object(install.host_platform, "machine", return_value="x86_64"), \
                mock.patch.object(install, "run_tool", return_value=(1, "unknown oid")):
            self.assertIsNone(install.native_target("darwin")[0])

    def test_linux_is_installed_but_has_no_python_server(self):
        with mock.patch.object(install.sys, "platform", "linux"), \
                mock.patch.dict(os.environ, {"HOME": "/home/a"}, clear=True), \
                mock.patch.object(install.os.path, "expanduser", return_value="/home/a"):
            install.check_platform()
            self.assertFalse(install.has_server())
            self.assertEqual(install.default_prefix(), os.path.join("/home/a", ".local", "share", "hoi4-live-tools"))
            self.assertEqual(install.launcher_name(), "hoi4-live-tools")
        with mock.patch.object(install.sys, "platform", "linux"), \
                mock.patch.dict(os.environ, {"XDG_DATA_HOME": "/data"}, clear=True):
            self.assertEqual(install.default_prefix(), os.path.join("/data", "hoi4-live-tools"))
        with mock.patch.object(install.sys, "platform", "sunos5"):
            with self.assertRaises(install.InstallError):
                install.check_platform()


class SignatureTests(unittest.TestCase):
    """macOS signing decisions; codesign and the runtime are stand-ins."""

    def tool(self, verify, entitled, after_sign=None):
        calls = []
        state = {"verify": verify, "entitled": entitled}

        def run(args, timeout=120):
            calls.append(list(args))
            if args[0].endswith("codesign") and "--verify" in args:
                return (0 if state["verify"] else 1), ""
            if args[0].endswith("codesign") and "--display" in args:
                return 0, ("[Key] com.apple.security.cs.debugger" if state["entitled"] else "no entitlements")
            if args[1:] == ["--doctor", "--sign"]:
                if after_sign:
                    state.update(after_sign)
                return 1, "signed, then the doctor listed a missing step"
            raise AssertionError(args)
        return run, calls

    def test_a_signed_entitled_runtime_is_left_alone(self):
        run, calls = self.tool(True, True)
        with mock.patch.object(install, "run_tool", run):
            self.assertEqual(install.ensure_signed("/p/hoi4-live-native", install.Output(True)), "verified")
        self.assertFalse([c for c in calls if "--sign" in c])

    def test_a_runtime_without_the_entitlement_is_signed_by_its_own_doctor_and_checked_again(self):
        for verify, entitled in ((True, False), (False, False), (False, True)):
            run, calls = self.tool(verify, entitled, after_sign={"verify": True, "entitled": True})
            with mock.patch.object(install, "run_tool", run):
                self.assertEqual(install.ensure_signed("/p/hoi4-live-native", install.Output(True)), "signed")
            self.assertIn(["/p/hoi4-live-native", "--doctor", "--sign"], calls)

    def test_a_signature_that_still_does_not_verify_fails_the_native_install(self):
        run, _calls = self.tool(True, False)
        with mock.patch.object(install, "run_tool", run):
            with self.assertRaises(install.InstallError) as caught:
                install.ensure_signed("/p/hoi4-live-native", install.Output(True))
        self.assertEqual(caught.exception.code, install.EXIT_NATIVE)
        self.assertIn("could not be signed", str(caught.exception))

    def test_a_helper_that_cannot_run_is_an_answer_not_a_crash(self):
        code, why = install.run_tool([os.path.join(tempfile.gettempdir(), "hoi4live-no-such-program")])
        self.assertIsNone(code)
        self.assertTrue(why)


class CommandTests(Sandbox):
    def test_explicit_home_keeps_the_posix_install_out_of_inherited_data_folders(self):
        os.environ["XDG_DATA_HOME"] = os.path.join(self.tmp, "other")
        for system, parts in (("linux", (".local", "share")), ("darwin", ("Library", "Application Support"))):
            with self.subTest(system=system), mock.patch.object(install.sys, "platform", system):
                self.assertEqual(install.default_prefix(), os.path.join(self.home, *parts, install.APP_DIR_NAME))

    def test_the_command_runs_the_installed_installer_with_its_prefix(self):
        os.makedirs(self.prefix)
        path = install.write_command(self.prefix)
        with open(path, encoding="utf-8") as f:
            text = f.read()
        self.assertIn(os.path.join(self.prefix, "app", "install.py"), text)
        self.assertIn("HOI4_LIVE_COMMAND", text)
        self.assertIn(sys.executable, text)
        if os.name == "nt":
            self.assertTrue(path.endswith("hoi4-live.cmd"))
        else:
            self.assertTrue(os.access(path, os.X_OK))

    def test_no_argument_through_the_command_prints_help_and_installs_nothing(self):
        with mock.patch.dict(os.environ, {"HOI4_LIVE_COMMAND": "1"}):
            code, text = self.run_main()
        self.assertEqual(code, install.EXIT_USAGE)
        self.assertIn("doctor", text)
        self.assertFalse(os.path.exists(self.prefix))

    @unittest.skipIf(os.name == "nt", "POSIX link")
    def test_link_on_path_is_made_replaced_and_removed_only_when_ours(self):
        bin_dir = os.path.join(self.home, ".local", "bin")
        os.makedirs(self.prefix)
        install.write_command(self.prefix)
        self.assertEqual(install.link_command(self.prefix, self.home)["status"], "no_path_folder")
        with mock.patch.dict(os.environ, {"PATH": bin_dir + os.pathsep + os.environ.get("PATH", "")}):
            linked = install.link_command(self.prefix, self.home)
            self.assertEqual(linked, {"path": os.path.join(bin_dir, "hoi4-live"), "status": "linked"})
            self.assertEqual(os.readlink(linked["path"]), install.command_path(self.prefix))
            self.assertEqual(install.link_command(self.prefix, self.home)["status"], "linked")
            record = {"prefix": self.prefix, "command": {"link": linked["path"]}}
            self.assertEqual(install.unlink_command(record), linked["path"])
            self.assertFalse(os.path.lexists(linked["path"]))
            with open(linked["path"], "w", encoding="utf-8") as f:
                f.write("#!/bin/sh\necho another program\n")
            self.assertEqual(install.link_command(self.prefix, self.home)["status"], "conflict")
            self.assertIsNone(install.unlink_command(record))
            self.assertTrue(os.path.exists(linked["path"]))
            os.remove(linked["path"])
            other = os.path.join(self.tmp, "other", install.COMMAND)
            os.symlink(other, linked["path"])
            self.assertEqual(install.link_command(self.prefix, self.home)["status"], "conflict")
            self.assertIsNone(install.unlink_command(record))
            self.assertEqual(os.readlink(linked["path"]), other)

    @unittest.skipUnless(os.name == "nt", "Windows link")
    def test_windows_link_is_a_marked_forwarder_in_the_users_path_folder(self):
        os.environ.pop("HOI4_LIVE_HOME")
        apps = os.path.join(os.environ["LOCALAPPDATA"], "Microsoft", "WindowsApps")
        os.makedirs(self.prefix)
        install.write_command(self.prefix)
        self.assertEqual(install.link_command(self.prefix)["status"], "no_path_folder")
        os.makedirs(apps)
        with mock.patch.dict(os.environ, {"PATH": apps + os.pathsep + os.environ.get("PATH", "")}):
            linked = install.link_command(self.prefix)
            self.assertEqual(linked["status"], "linked")
            with open(linked["path"], encoding="utf-8") as f:
                self.assertIn(install.command_path(self.prefix), f.read())
            self.assertEqual(install.unlink_command({"prefix": self.prefix, "command": {"link": linked["path"]}}),
                             linked["path"])
            with open(linked["path"], "w", encoding="utf-8") as f:
                f.write("@echo another program\r\n")
            self.assertEqual(install.link_command(self.prefix)["status"], "conflict")

    @mock.patch.object(install.sys, "platform", "win32")
    def test_a_marked_windows_forwarder_belongs_to_one_install_only(self):
        apps = os.path.join(os.environ["LOCALAPPDATA"], "Microsoft", "WindowsApps")
        os.makedirs(apps)
        os.environ.pop("HOI4_LIVE_HOME")
        os.environ["PATH"] = apps
        link = install.link_command(self.prefix)["path"]
        second = os.path.join(self.tmp, "second")
        self.assertEqual(install.link_command(second)["status"], "conflict")
        self.assertIsNone(install.unlink_command({"prefix": second, "command": {"link": link}}))
        with open(link, encoding="utf-8") as f:
            self.assertIn(install.command_path(self.prefix), f.read())


class FlowTests(Sandbox):
    """Install from a release folder, update in place, check, uninstall."""

    ARGS = ("--skip-dependencies", "--skip-verify", "--skip-selftest", "--register", "claude")

    @mock.patch.object(install.sys, "platform", "win32")
    def test_private_home_keeps_its_command_and_clients_across_update_and_uninstall(self):
        # Both WindowsApps directories are fixtures. The inherited one already serves another install.
        os.environ.pop("HOI4_LIVE_HOME")
        owner = os.environ["LOCALAPPDATA"]
        private = os.path.join(self.home, "AppData", "Local")
        folders = [os.path.join(d, "Microsoft", "WindowsApps") for d in (owner, private)]
        for folder in folders:
            os.makedirs(folder)
        os.environ["PATH"] = os.pathsep.join(folders)
        os.environ["CLAUDE_CONFIG_DIR"] = owner
        alias = install.link_command(self.prefix)["path"]
        with open(alias, "rb") as f:
            original = f.read()
        private_prefix = os.path.join(private, install.APP_DIR_NAME)
        opts = [*self.ARGS, "--native", "skip", "--quiet"]
        with mock.patch.object(install, "release_sums", return_value=({}, VERSION)), \
                mock.patch.object(install, "fetch_payload", return_value=helpers.ROOT):
            self.assertEqual(install.main(["install", "--home", self.home, *opts]), install.EXIT_OK)
            with open(alias, "rb") as f:
                self.assertEqual(f.read(), original)
            self.assertFalse(os.path.exists(os.path.join(owner, install.APP_DIR_NAME)))
            scoped_alias = os.path.join(folders[1], "hoi4-live.cmd")
            self.assertEqual(install.read_record(private_prefix)["command"]["link"], scoped_alias)
            # The installed wrapper passes its prefix alone, from an ordinary shell.
            self.assertEqual(install.main(["update", "--prefix", private_prefix, *opts]), install.EXIT_OK)
            self.assertFalse(os.path.exists(os.path.join(owner, ".claude.json")))
            os.environ["PATH"] = folders[0]
            self.assertEqual(install.main(["uninstall", "--prefix", private_prefix, "--quiet"]), install.EXIT_OK)
            self.assertFalse(os.path.lexists(scoped_alias))
            with open(alias, "rb") as f:
                self.assertEqual(f.read(), original)
            with open(os.path.join(self.home, ".claude.json"), encoding="utf-8") as f:
                self.assertNotIn(install.SERVER_ID, json.load(f).get("mcpServers", {}))
        os.environ["HOI4_LIVE_HOME"] = self.home
        os.environ["PATH"] = os.pathsep.join(folders)
        self.assertEqual(install.link_location(), scoped_alias)
        os.environ["PATH"] = folders[0]
        self.assertIsNone(install.link_location())

    @mock.patch.object(install, "system", return_value="win32")
    @mock.patch.object(install, "host_machine", return_value="AMD64")
    def test_windows_upgrade_removes_an_opted_out_reader_but_preserves_one_on_failed_update(self, *_):
        # Use the installed app as the source, so only the runtime changes between passes.
        app = os.path.join(self.prefix, "app")
        os.makedirs(os.path.join(app, "hoi4_live"))
        with open(os.path.join(app, "hoi4_live", "__init__.py"), "w", encoding="utf-8") as f:
            f.write(f'__version__ = "{VERSION}"\n')
        source = mock.patch.object(install, "source_dir", return_value=app)
        source.start()
        self.addCleanup(source.stop)
        binary = os.path.join(self.prefix, "native", "hoi4-live-native.exe")
        current = os.path.join(self.tmp, "current.tar.gz")
        with open(current, "wb") as f:
            f.write(native_archive(VERSION, "windows-x86_64"))
        stale = os.path.join(self.tmp, "old.tar.gz")
        with open(stale, "wb") as f:
            f.write(native_archive("0.0.1", "windows-x86_64"))
        for option, expected in (("skip", install.EXIT_OK), (stale, install.EXIT_NATIVE)):
            code, text = self.run_main("install", *self.ARGS, "--native", current)
            self.assertEqual(code, install.EXIT_OK, text)
            self.assertEqual(self.record()["native"]["path"], binary)
            self.assertTrue(os.path.isfile(binary))
            code, text = self.run_main("install", *self.ARGS, "--native", option)
            self.assertEqual(code, expected, text)
            if option == stale:
                self.assertIn("0.0.1", text)
                with open(binary, encoding="utf-8") as f:
                    self.assertEqual(f.read(), VERSION)
                self.assertEqual(self.record()["native"]["status"], "installed")
            else:
                self.assertFalse(os.path.exists(binary))
            with open(os.path.join(self.home, ".claude.json"), encoding="utf-8") as f:
                servers = json.load(f)["mcpServers"]
            self.assertEqual(list(servers), ["hoi4-live"])
            self.assertEqual(servers["hoi4-live"]["command"], install.launcher_path(self.prefix))

    def test_update_fetches_checks_installs_registers_and_uninstall_reverses_it(self):
        self.publish()
        code, text = self.run_main("update", *self.ARGS)
        self.assertEqual(code, install.EXIT_OK, text)
        record = self.record()
        self.assertEqual(record["version"], VERSION)
        self.assertTrue(os.path.isfile(os.path.join(self.prefix, "app", "hoi4_live", "__init__.py")))
        self.assertTrue(os.path.isfile(record["command"]["path"]))
        target, _reason = install.native_target()
        claude = os.path.join(self.home, ".claude.json")
        if target:
            self.assertEqual(record["native"]["status"], "installed")
            self.assertEqual(record["native"]["platform"], target)
            self.assertEqual(record["native"]["tools"], 2)
            self.assertTrue(os.path.isfile(install.native_binary(self.prefix)))
            self.assertTrue(os.path.isfile(os.path.join(self.prefix, "native", "debugger.entitlements")))
        else:
            self.assertEqual(record["native"]["status"], "unavailable")
        if install.has_server() or target:
            with open(claude, encoding="utf-8") as f:
                entry = json.load(f)["mcpServers"]["hoi4-live"]
            self.assertEqual(entry["command"], install.launcher_path(self.prefix))
            if not install.has_server():
                self.assertEqual(entry["command"], install.native_binary(self.prefix))
                self.assertEqual(entry["args"], ["--connect", os.path.join(self.prefix, "run", "current")])
        else:
            self.assertFalse(os.path.exists(claude))
            self.assertIn("requires the native runtime", text)

        code, text = self.run_main("update", *self.ARGS)          # again: updates in place
        self.assertEqual(code, install.EXIT_OK, text)
        self.assertIn("upgrading from", text)
        if install.has_server() or target:
            self.assertIn("claude: unchanged", text)

        code, text = self.run_main("uninstall")
        self.assertEqual(code, install.EXIT_OK, text)
        self.assertFalse(os.path.exists(self.prefix))
        if install.has_server() or target:
            with open(claude, encoding="utf-8") as f:
                self.assertNotIn("hoi4-live", json.load(f)["mcpServers"])

    @unittest.skipUnless(sys.platform.startswith("linux"), "Linux native client")
    @mock.patch.object(install, "host_machine", return_value="x86_64")
    def test_linux_registration_updates_all_clients_and_refuses_a_stale_reader(self, _):
        self.publish()
        clients = install.client_files(self.home)
        code, text = self.run_main("update", *self.ARGS, "--register", "all")
        self.assertEqual(code, install.EXIT_OK, text)
        binary = install.native_binary(self.prefix)
        run = os.path.join(self.prefix, "run", "current")
        with open(clients["opencode"], encoding="utf-8") as f:
            entry = json.load(f)["mcp"]["hoi4-live"]
        self.assertEqual(entry["command"], [binary, "--connect", run])
        with open(clients["codex"], encoding="utf-8") as f:
            original = f.read()
        self.assertIn(f"args = ['--connect', '{run}']", original)
        install.atomic_write(clients["codex"], original.replace(run, run + "-old"))
        code, text = self.run_main("register", "--clients", "all")
        self.assertEqual(code, install.EXIT_OK, text)
        with open(clients["codex"], encoding="utf-8") as f:
            self.assertEqual(f.read(), original)
        self.assertTrue(all(json.loads(self.run_main("status")[1])["registered"].values()))
        with open(binary, "w", encoding="utf-8") as f:
            f.write(FAKE_NATIVE.replace("VERSION", "0.0.1").replace("SYSTEM", "linux"))
        code, text = self.run_main("register", "--clients", "all")
        self.assertEqual(code, install.EXIT_NATIVE, text)
        for path in clients.values():
            with open(path, encoding="utf-8") as f:
                self.assertNotIn(binary, f.read())
        self.assertIsNone(json.loads(self.run_main("status")[1])["launcher"])
        code, text = self.run_main("update", *self.ARGS, "--register", "all")
        self.assertEqual(code, install.EXIT_OK, text)
        code, text = self.run_main("update", *self.ARGS, "--register", "none", "--native", "skip")
        self.assertEqual(code, install.EXIT_OK, text)
        self.assertFalse(os.path.exists(binary))
        for path in clients.values():
            with open(path, encoding="utf-8") as f:
                self.assertNotIn(binary, f.read())

    def test_update_from_a_newer_pre_release_keeps_it(self):
        self.publish()
        code, text = self.run_main("update", *self.ARGS)
        self.assertEqual(code, install.EXIT_OK, text)
        path = os.path.join(self.prefix, "install.json")
        with open(path, encoding="utf-8") as f:
            record = json.load(f)
        record["version"] = "99.0.0-beta.1"
        with open(path, "w", encoding="utf-8") as f:
            json.dump(record, f)
        code, text = self.run_main("update", *self.ARGS)
        self.assertEqual(code, install.EXIT_OK, text)
        self.assertIn("is older, so nothing was changed", text)
        self.assertEqual(self.record()["version"], "99.0.0-beta.1")

    def test_version_key_orders_pre_releases_before_their_release(self):
        key = install.version_key
        self.assertLess(key("1.4.2"), key("1.5.0-beta.1"))
        self.assertLess(key("1.5.0-beta.2"), key("1.5.0-beta.10"))
        self.assertLess(key("1.5.0-beta.10"), key("1.5.0-rc.1"))
        self.assertLess(key("1.5.0-rc.1"), key("1.5.0"))

    def test_uninstall_removes_only_this_installs_registrations(self):
        other = os.path.join(self.tmp, "elsewhere", "app", install.launcher_name())
        claude = os.path.join(self.home, ".claude.json")
        with open(claude, "w", encoding="utf-8") as f:
            json.dump({"mcpServers": {"hoi4-live": {"type": "stdio", "command": other, "args": []}}}, f)
        codex = os.path.join(self.home, ".codex", "config.toml")
        os.makedirs(os.path.dirname(codex))
        with open(codex, "w", encoding="utf-8") as f:
            f.write(install.codex_block(other))
        code, text = self.run_main("uninstall")
        self.assertEqual(code, install.EXIT_OK, text)
        self.assertIn("claude: other_install", text)
        self.assertIn("codex: other_install", text)
        with open(claude, encoding="utf-8") as f:
            self.assertEqual(json.load(f)["mcpServers"]["hoi4-live"]["command"], other)
        with open(codex, encoding="utf-8") as f:
            self.assertIn(other, f.read())
        # The explicit command still removes any hoi4-live registration.
        code, text = self.run_main("unregister")
        self.assertEqual(code, install.EXIT_OK, text)
        with open(claude, encoding="utf-8") as f:
            self.assertNotIn("hoi4-live", json.load(f)["mcpServers"])

    def test_a_named_home_wins_over_the_client_folders_of_the_session(self):
        session = os.path.join(self.tmp, "session")
        with mock.patch.dict(os.environ, {"CLAUDE_CONFIG_DIR": session, "CODEX_HOME": session}):
            files = install.client_files(self.home)
            self.assertEqual(files["claude"], os.path.join(self.home, ".claude.json"))
            self.assertEqual(files["codex"], os.path.join(self.home, ".codex", "config.toml"))
            os.environ.pop("HOI4_LIVE_HOME")
            files = install.client_files()
            self.assertEqual(files["claude"], os.path.join(session, ".claude.json"))
            self.assertEqual(files["codex"], os.path.join(session, "config.toml"))

    def test_a_tampered_python_archive_installs_nothing(self):
        self.publish()
        with open(os.path.join(self.release, f"hoi4-live-tools-{VERSION}.zip"), "ab") as f:
            f.write(b"tampered")
        code, text = self.run_main("update", *self.ARGS)
        self.assertEqual(code, install.EXIT_FAILED)
        self.assertIn("does not match its checksum", text)
        self.assertFalse(os.path.exists(os.path.join(self.prefix, "app")))

    @mock.patch.object(install, "system", return_value="win32")
    def test_incomplete_windows_app_is_rejected_before_updating_dependencies(self, _):
        files = [(name, path) for name, path in install.payload_files(helpers.ROOT)
                 if name != "hoi4_live/platform/native_reader.py"]
        with mock.patch.object(install, "payload_files", return_value=files), \
                mock.patch.object(install, "ensure_venv") as venv:
            code, text = self.run_main("install", "--skip-selftest")
        self.assertEqual(code, install.EXIT_FAILED, text)
        self.assertIn("native_reader.py", text)
        venv.assert_not_called()
        self.assertFalse(os.path.exists(os.path.join(self.prefix, "app")))

    def test_a_tampered_native_archive_installs_nothing(self):
        target, _reason = install.native_target()
        if not target:
            self.skipTest("no native runtime is built for this computer")
        self.publish()
        with open(os.path.join(self.release, f"hoi4-live-native-{VERSION}-{target}.tar.gz"), "ab") as f:
            f.write(b"tampered")
        code, text = self.run_main("update", *self.ARGS)
        self.assertEqual(code, install.EXIT_NATIVE, text)
        self.assertIn("does not match its checksum", text)
        self.assertFalse(os.path.exists(install.native_binary(self.prefix)))
        self.assertFalse(os.path.exists(os.path.join(self.prefix, "app")))
        self.assertFalse(os.path.exists(os.path.join(self.prefix, "install.json")))

    def test_an_archive_listed_in_checksums_but_missing_on_the_server_keeps_the_whole_install(self):
        target, _ = install.native_target()
        if not target:
            self.skipTest("no native runtime is built for this computer")
        self.publish()
        code, text = self.run_main("update", *self.ARGS)
        self.assertEqual(code, install.EXIT_OK, text)
        marker = os.path.join(self.prefix, "app", "previous")
        install.atomic_write(marker, "previous")
        previous = self.record()
        client = install.client_files(self.home)["claude"]
        with open(client, "rb") as f:
            registration = f.read()
        os.remove(os.path.join(self.release, f"hoi4-live-native-{VERSION}-{target}.tar.gz"))
        with mock.patch.object(install, "ensure_venv", return_value=sys.executable) as venv, \
                mock.patch.object(install, "install_requirements"):
            code, text = self.run_main("update", "--skip-verify", "--skip-selftest", "--register", "claude")
        self.assertEqual(code, install.EXIT_NATIVE, text)
        self.assertIn(target, text)
        venv.assert_not_called()
        self.assertTrue(os.path.exists(marker))
        self.assertTrue(os.path.isfile(install.native_binary(self.prefix)))
        self.assertEqual(self.record(), previous)
        with open(client, "rb") as f:
            self.assertEqual(f.read(), registration)

    @mock.patch.object(install, "system", return_value="win32")
    @mock.patch.object(install, "host_machine", return_value="AMD64")
    def test_failed_launcher_check_restores_both_packages(self, *_):
        self.publish()
        code, text = self.run_main("update", *self.ARGS)
        self.assertEqual(code, install.EXIT_OK, text)
        previous = self.record()
        markers = [os.path.join(self.prefix, name, "previous") for name in ("app", "native")]
        for marker in markers:
            install.atomic_write(marker, "previous")

        def fail_check(prefix, version, out):
            self.assertFalse(any(os.path.exists(marker) for marker in markers))
            self.assertTrue(os.path.isfile(install.native_binary(prefix)))
            raise install.InstallError("launcher failed")

        with mock.patch.object(install, "verify_server", side_effect=fail_check):
            code, text = self.run_main("update", "--skip-dependencies", "--skip-selftest")
        self.assertEqual(code, install.EXIT_UNVERIFIED, text)
        self.assertTrue(all(os.path.isfile(marker) for marker in markers))
        self.assertEqual(self.record(), previous)
        self.assertFalse(any(name.startswith((".new-", ".previous-")) for name in os.listdir(self.prefix)))

    def test_a_release_without_this_computers_native_build_says_so(self):
        target, _reason = install.native_target()
        if not target:
            self.skipTest("no native runtime is built for this computer")
        self.publish(native=False)
        code, text = self.run_main("update", *self.ARGS)
        self.assertEqual(code, install.EXIT_NATIVE)
        self.assertIn("not listed", text)

    def test_windows_only_release_preserves_a_linux_install(self):
        windows = release_targets.selection("windows")
        self.assertEqual(json.loads(windows["matrix"])["include"],
                         [{"os": "windows-latest", "platform": "windows-x86_64"}])
        self.assertEqual(windows["pending"], "The macOS and Linux runtimes will follow.")
        self.assertEqual(release_targets.selection("windows-macos")["pending"], "The Linux runtime will follow.")
        self.assertFalse(release_targets.selection("all")["pending"])
        self.publish()
        names = [f"hoi4-live-tools-{VERSION}.zip", f"hoi4-live-native-{VERSION}-{windows['platforms']}.tar.gz"]
        self.write_sums(names)
        os.makedirs(os.path.join(self.prefix, "native"))
        with open(os.path.join(self.prefix, "install.json"), "w", encoding="utf-8") as f:
            json.dump({"version": "1.5.2", "native": {"status": "installed"}}, f)
        reader = os.path.join(self.prefix, "native", "hoi4-live-native")
        with open(reader, "wb") as f:
            f.write(b"previous")
        with mock.patch.object(install, "native_target", return_value=("linux-x86_64", None)), \
                mock.patch.object(install, "stage_app") as stage:
            code, text = self.run_main("update", *self.ARGS)
        self.assertEqual(code, install.EXIT_NATIVE, text)
        self.assertIn("linux-x86_64", text)
        stage.assert_not_called()
        self.assertEqual(self.record()["version"], "1.5.2")
        with open(reader, "rb") as f:
            self.assertEqual(f.read(), b"previous")

    def test_native_can_be_skipped_and_status_reports_the_install(self):
        self.publish(native=False)
        code, text = self.run_main("update", *self.ARGS, "--native", "skip")
        self.assertEqual(code, install.EXIT_OK, text)
        self.assertEqual(self.record()["native"], {"status": "skipped"})
        code, text = self.run_main("status")
        self.assertEqual(code, install.EXIT_OK)
        status = json.loads(text)
        self.assertTrue(status["installed"])
        self.assertEqual(status["version"], VERSION)
        self.assertEqual(status["command"]["path"], install.command_path(self.prefix))

    def test_doctor_needs_an_install_and_falls_back_to_the_native_check(self):
        code, text = self.run_main("doctor")
        self.assertEqual(code, install.EXIT_USAGE)
        self.assertIn("not installed", text)
        target, _reason = install.native_target()
        if not target or os.name == "nt":
            return
        os.makedirs(os.path.join(self.prefix, "app"))
        os.makedirs(os.path.join(self.prefix, "native"))
        with open(install.native_binary(self.prefix), "w", encoding="utf-8") as f:
            f.write(FAKE_NATIVE)
        os.chmod(install.native_binary(self.prefix), 0o755)
        with mock.patch.object(install, "has_server", return_value=False):
            code, text = self.run_main("doctor")
        self.assertEqual(code, install.EXIT_OK, text)
        self.assertIn("memory access is ready", text)


class InstalledCommandTests(Sandbox):
    ARGS = ("--skip-dependencies", "--skip-verify", "--skip-selftest", "--register", "none", "--native", "skip")

    def test_game_dir_records_the_folder_and_refuses_one_without_the_game(self):
        code, text = self.run_main("game-dir", self.tmp)
        self.assertEqual(code, install.EXIT_USAGE)
        self.assertIn("not installed", text)
        self.publish(native=False)
        self.assertEqual(self.run_main("update", *self.ARGS)[0], install.EXIT_OK)
        code, text = self.run_main("game-dir")
        self.assertEqual(code, install.EXIT_USAGE)
        code, text = self.run_main("game-dir", os.path.join(self.tmp, "nothing"))
        self.assertEqual(code, install.EXIT_USAGE)
        self.assertIn("does not hold the game", text)
        game = os.path.join(self.tmp, "Hearts of Iron IV")
        os.makedirs(game)
        with open(os.path.join(game, "hoi4.exe"), "w", encoding="utf-8"):
            pass
        code, text = self.run_main("game-dir", game)
        self.assertEqual(code, install.EXIT_OK, text)
        with open(os.path.join(self.prefix, "config.json"), encoding="utf-8") as f:
            self.assertEqual(json.load(f)["game_dir"], game)

    def test_doctor_of_an_install_is_the_programs_own_and_lists_the_steps(self):
        self.publish(native=False)
        self.assertEqual(self.run_main("update", *self.ARGS)[0], install.EXIT_OK)
        with mock.patch.dict(os.environ, {"HOI4_LIVE_GAME_DIR": os.path.join(self.tmp, "no-game"),
                                          "HOI4_LIVE_USER_DIR": os.path.join(self.tmp, "no-user")}):
            code, text = self.run_main("doctor")
        self.assertEqual(code, install.EXIT_FAILED, text)
        self.assertIn("doctor (", text)
        self.assertIn("hoi4-live game-dir", text)
        self.assertIn("hoi4-live update", text)
        self.assertIn("The doctor only reads", text)


    def test_play_stop_and_mcp_run_the_installed_program_from_its_own_folder(self):
        self.publish(native=False)
        self.assertEqual(self.run_main("update", *self.ARGS)[0], install.EXIT_OK)
        app = os.path.join(self.prefix, "app")
        seen = []

        def run(argv, **kwargs):
            seen.append((argv, kwargs))
            return subprocess.CompletedProcess(argv, 0)
        with mock.patch.object(install.subprocess, "run", side_effect=run):
            self.run_main("play", "ITA", "conquer", "Ethiopia", "--launch", "--wait", "3", "--plan", self.tmp)
            self.run_main("stop")
            self.run_main("mcp")
        play, stop, mcp = seen
        self.assertEqual(play[0][1:3], ["-m", "hoi4_live.firstrun"])
        for flag in ("--launch", "--wait", "3", "--plan", os.path.abspath(self.tmp), "ITA", "conquer", "Ethiopia"):
            self.assertIn(flag, play[0])
        self.assertIn("stop_active", stop[0][2])
        self.assertEqual(mcp[0][1:3], ["-m", "hoi4_live.play.proxy"])
        self.assertIsNone(mcp[1]["stdin"])                              # the client's stdio reaches the proxy
        for _argv, kwargs in seen:
            # A hoi4_live package in the folder the command runs from must not shadow the installed one.
            self.assertEqual(kwargs["cwd"], app)
            self.assertEqual(kwargs["env"]["PYTHONPATH"], app)


class StandaloneTests(Sandbox):
    """install.py on its own, and the one-line installers, against a release folder."""

    ARGS = ["--skip-dependencies", "--skip-verify", "--skip-selftest", "--register", "none", "--native", "skip"]

    def test_install_py_alone_downloads_the_release_it_needs(self):
        self.publish(native=False)
        alone = os.path.join(self.tmp, "alone")
        os.makedirs(alone)
        shutil.copyfile(os.path.join(helpers.ROOT, "install.py"), os.path.join(alone, "install.py"))
        result = subprocess.run([sys.executable, os.path.join(alone, "install.py"), "--prefix", self.prefix,
                                 "--home", self.home] + self.ARGS, env=self.env, stdin=subprocess.DEVNULL,
                                stdout=subprocess.PIPE, stderr=subprocess.STDOUT, timeout=300)
        text = result.stdout.decode("utf-8", errors="replace")
        self.assertEqual(result.returncode, 0, text)
        self.assertIn(f"downloading hoi4-live-tools-{VERSION}.zip", text)
        self.assertTrue(os.path.isfile(os.path.join(self.prefix, "app", "install.py")))
        # The installed command reaches the same installer: status through it reports this install.
        command = install.command_path(self.prefix)
        result = subprocess.run([command, "status"], env=self.env, stdin=subprocess.DEVNULL,
                                stdout=subprocess.PIPE, stderr=subprocess.STDOUT, timeout=120)
        self.assertEqual(result.returncode, 0, result.stdout)
        self.assertEqual(json.loads(result.stdout.decode("utf-8"))["version"], VERSION)
        result = subprocess.run([command, "uninstall"], env=self.env, stdin=subprocess.DEVNULL,
                                stdout=subprocess.PIPE, stderr=subprocess.STDOUT, timeout=120)
        self.assertEqual(result.returncode, 0, result.stdout)
        self.assertFalse(os.path.exists(os.path.join(self.prefix, "app")))
        # Windows removes the command file that was running a moment after it ends.
        for _ in range(100):
            if not os.path.exists(command):
                break
            time.sleep(0.1)
        self.assertFalse(os.path.exists(command))

    def one_liner(self):
        if os.name == "nt":
            env = dict(self.env, HOI4_LIVE_INSTALL_ARGS=" ".join(["--prefix", self.prefix, "--home", self.home]
                                                                  + self.ARGS))
            args = ["powershell", "-NoProfile", "-ExecutionPolicy", "Bypass", "-File",
                    os.path.join(helpers.ROOT, "install.ps1")]
        else:
            env = self.env
            args = ["sh", os.path.join(helpers.ROOT, "install.sh"), "--prefix", self.prefix, "--home", self.home]
            args += self.ARGS
        result = subprocess.run(args, env=env, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                                stderr=subprocess.STDOUT, timeout=300)
        return result.returncode, result.stdout.decode("utf-8", errors="replace")

    def test_one_line_installer_checks_install_py_then_runs_it(self):
        if " " in self.tmp:
            self.skipTest("the temporary folder has a space; the argument variable cannot carry it")
        self.publish(native=False)
        code, text = self.one_liner()
        self.assertEqual(code, 0, text)
        self.assertTrue(os.path.isfile(os.path.join(self.prefix, "app", "hoi4_live", "__init__.py")), text)

    def test_one_line_installer_refuses_an_install_py_that_fails_its_checksum(self):
        self.publish(native=False)
        with open(os.path.join(self.release, "install.py"), "ab") as f:
            f.write(b"\n# tampered\n")
        code, text = self.one_liner()
        self.assertNotEqual(code, 0)
        self.assertIn("does not match its checksum", text)
        self.assertFalse(os.path.exists(self.prefix))


if __name__ == "__main__":
    unittest.main()
