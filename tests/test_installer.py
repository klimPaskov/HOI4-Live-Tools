"""The installer's client registrations, the payload list and the release archive."""

import hashlib
import json
import os
import shutil
import sys
import tempfile
import unittest
import zipfile
from unittest import mock

import helpers  # noqa: F401

sys.path.insert(0, os.path.join(helpers.ROOT, "scripts"))
import install  # noqa: E402
import build_release  # noqa: E402

CMD = r"C:\example\hoi4-live-tools\app\hoi4-live-tools.cmd"
CMD2 = r"D:\tools\app\hoi4-live-tools.cmd"


class RegistrationTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.mkdtemp(prefix="hoi4live_inst_")
        self.addCleanup(shutil.rmtree, self.tmp, True)
        # CLAUDE_CONFIG_DIR and CODEX_HOME win over `home`, so a test run inside a Claude Code or Codex
        # session would otherwise register the temporary launcher in the real client configuration.
        clean = {k: v for k, v in os.environ.items() if k not in ("CLAUDE_CONFIG_DIR", "CODEX_HOME")}
        patcher = mock.patch.dict(os.environ, clean, clear=True)
        patcher.start()
        self.addCleanup(patcher.stop)

    def path(self, name):
        return os.path.join(self.tmp, name)

    def read(self, name):
        with open(self.path(name), encoding="utf-8") as f:
            return f.read()

    def test_claude_new_file_and_other_servers_kept(self):
        with open(self.path("c.json"), "w", encoding="utf-8") as f:
            json.dump({"mcpServers": {"other": {"command": "x"}}, "projects": {"a": 1}}, f)
        r = install.register_json("claude", self.path("c.json"), CMD)
        self.assertEqual(r["status"], "registered")
        data = json.loads(self.read("c.json"))
        self.assertEqual(data["mcpServers"]["other"], {"command": "x"})
        self.assertEqual(data["projects"], {"a": 1})
        self.assertEqual(data["mcpServers"]["hoi4-live"]["command"], CMD)
        self.assertEqual(data["mcpServers"]["hoi4-live"]["type"], "stdio")
        self.assertTrue(os.path.exists(self.path("c.json.hoi4live.bak")))

    def test_claude_idempotent_then_update_to_new_path(self):
        install.register_json("claude", self.path("c.json"), CMD)
        self.assertEqual(install.register_json("claude", self.path("c.json"), CMD)["status"], "unchanged")
        self.assertEqual(install.register_json("claude", self.path("c.json"), CMD2)["status"], "updated")
        self.assertEqual(json.loads(self.read("c.json"))["mcpServers"]["hoi4-live"]["command"], CMD2)

    def test_foreign_entry_is_a_conflict_and_left_alone(self):
        with open(self.path("c.json"), "w", encoding="utf-8") as f:
            json.dump({"mcpServers": {"hoi4-live": {"command": "node", "args": ["x.js"]}}}, f)
        before = self.read("c.json")
        r = install.register_json("claude", self.path("c.json"), CMD)
        self.assertEqual(r["status"], "conflict")
        self.assertEqual(self.read("c.json"), before)
        self.assertEqual(install.unregister_json("claude", self.path("c.json"))["status"], "conflict")

    def test_an_update_keeps_the_env_the_user_set(self):
        path = self.path("c.json")
        install.register_json("claude", path, CMD)
        data = install.read_json_object(path)
        data["mcpServers"]["hoi4-live"]["env"] = {"HOI4_TEST_MODE": "1"}
        install.atomic_write(path, install.dump_json(data))
        self.assertEqual(install.register_json("claude", path, CMD)["status"], "unchanged")
        self.assertEqual(install.register_json("claude", path, CMD2)["status"], "updated")
        entry = install.read_json_object(path)["mcpServers"]["hoi4-live"]
        self.assertEqual((entry["command"], entry["env"]), (CMD2, {"HOI4_TEST_MODE": "1"}))
        path, line = self.path("config.toml"), 'env = { HOI4_TEST_MODE = "1" }'
        install.register_codex(path, CMD)
        with open(path, encoding="utf-8") as f:
            text = f.read()
        install.atomic_write(path, text.replace("args = []", "args = []\n" + line))
        self.assertEqual(install.register_codex(path, CMD)["status"], "unchanged")
        self.assertEqual(install.register_codex(path, CMD2)["status"], "updated")
        with open(path, encoding="utf-8") as f:
            text = f.read()
        self.assertEqual((text.count(line), text.count(CMD2)), (1, 1))

    def test_codex_update_keeps_user_lines_and_nested_env_in_place(self):
        path = self.path("config.toml")
        new = r"D:\startup_timeout_sec\app\hoi4-live-tools.cmd"
        for settings in ('  env = { HOI4_TEST_MODE = "1" }  # test saves',
                         'env.HOI4_TEST_MODE = "1"',
                         '[mcp_servers.hoi4-live.env]\nHOI4_TEST_MODE = "1"\ncommand = "custom"'):
            with self.subTest(settings=settings):
                original = install.codex_block(CMD).replace(
                    install.MARK_END, "enabled = false\n" + settings + "\n" + install.MARK_END)
                install.atomic_write(path, original)
                self.assertEqual(install.register_codex(path, new)["status"], "updated")
                self.assertEqual(self.read("config.toml"), original.replace(CMD, new))
                self.assertEqual(install.register_codex(path, new)["status"], "unchanged")

    def test_codex_update_leaves_an_unrecognised_command_alone(self):
        path = self.path("config.toml")
        original = install.codex_block("another-program")
        install.atomic_write(path, original)
        self.assertEqual(install.register_codex(path, CMD)["status"], "conflict")
        self.assertEqual(self.read("config.toml"), original)

    def test_unregister_removes_only_ours(self):
        install.register_json("cursor", self.path("m.json"), CMD)
        self.assertEqual(install.unregister_json("cursor", self.path("m.json"))["status"], "removed")
        self.assertEqual(json.loads(self.read("m.json")), {"mcpServers": {}})
        self.assertEqual(install.unregister_json("cursor", self.path("m.json"))["status"], "absent")
        self.assertEqual(install.unregister_json("cursor", self.path("missing.json"))["status"], "absent")

    def test_opencode_uses_its_own_shape(self):
        install.register_json("opencode", self.path("o.json"), CMD)
        entry = json.loads(self.read("o.json"))["mcp"]["hoi4-live"]
        self.assertEqual(entry, {"type": "local", "command": [CMD], "enabled": True})
        self.assertEqual(install.register_json("opencode", self.path("o.json"), CMD)["status"], "unchanged")

    def test_invalid_json_is_reported_not_overwritten(self):
        with open(self.path(".claude.json"), "w", encoding="utf-8") as f:
            f.write("{not json")
        results = install.register_clients(["claude"], self.tmp, home=self.tmp)
        self.assertEqual(results[0]["status"], "failed")
        self.assertEqual(self.read(".claude.json"), "{not json")

    def test_codex_block_appended_replaced_and_removed(self):
        original = 'model = "x"\n\n[mcp_servers.foo]\ncommand = "bar"\n'
        with open(self.path("config.toml"), "w", encoding="utf-8") as f:
            f.write(original)
        self.assertEqual(install.register_codex(self.path("config.toml"), CMD)["status"], "registered")
        text = self.read("config.toml")
        self.assertTrue(text.startswith(original))
        self.assertIn("[mcp_servers.hoi4-live]", text)
        self.assertIn("tool_timeout_sec = 1800", text)
        self.assertEqual(install.register_codex(self.path("config.toml"), CMD)["status"], "unchanged")
        self.assertEqual(install.register_codex(self.path("config.toml"), CMD2)["status"], "updated")
        self.assertEqual(self.read("config.toml").count("[mcp_servers.hoi4-live]"), 1)
        self.assertIn(CMD2, self.read("config.toml"))
        self.assertEqual(install.unregister_codex(self.path("config.toml"))["status"], "removed")
        self.assertEqual(self.read("config.toml").strip(), original.strip())

    def test_codex_manual_table_is_a_conflict(self):
        with open(self.path("config.toml"), "w", encoding="utf-8") as f:
            f.write("[mcp_servers.hoi4-live]\ncommand = 'old'\n")
        self.assertEqual(install.register_codex(self.path("config.toml"), CMD)["status"], "conflict")
        self.assertEqual(self.read("config.toml"), "[mcp_servers.hoi4-live]\ncommand = 'old'\n")

    def test_codex_creates_the_file(self):
        path = os.path.join(self.tmp, "sub", "config.toml")
        self.assertEqual(install.register_codex(path, CMD)["status"], "registered")
        self.assertTrue(self.read(os.path.join("sub", "config.toml")).startswith(install.MARK_BEGIN))

    def test_the_play_server_sits_beside_the_main_one_in_every_client(self):
        prefix = os.path.join(self.tmp, "prefix")
        command = install.command_path(prefix)
        for client in install.CLIENTS:
            if client != "codex":
                install.register_json(client, install.client_files(self.tmp)[client], CMD)
        install.register_codex(install.client_files(self.tmp)["codex"], CMD)
        results = install.register_play(list(install.CLIENTS), prefix, home=self.tmp)
        self.assertEqual({r["status"] for r in results}, {"registered"})
        self.assertEqual({r["server"] for r in results}, {install.PLAY_ID})
        claude = json.loads(self.read(".claude.json"))["mcpServers"]
        self.assertEqual(claude["hoi4-live"]["command"], CMD)
        self.assertEqual((claude["hoi4-live-play"]["command"], claude["hoi4-live-play"]["args"]), (command, ["mcp"]))
        opencode = json.loads(self.read(os.path.join(".config", "opencode", "opencode.json")))["mcp"]
        self.assertEqual(opencode["hoi4-live-play"]["command"], [command, "mcp"])
        codex = self.read(os.path.join(".codex", "config.toml"))
        self.assertIn("[mcp_servers.hoi4-live]", codex)
        self.assertIn("[mcp_servers.hoi4-live-play]", codex)
        self.assertIn("args = ['mcp']", codex)
        self.assertEqual({r["status"] for r in install.register_play(list(install.CLIENTS), prefix, home=self.tmp)},
                         {"unchanged"})
        # Removing the play server leaves the main one, and the other way round.
        removed = install.unregister_clients(list(install.CLIENTS), self.tmp, command, install.PLAY_ID)
        self.assertEqual({r["status"] for r in removed}, {"removed"})
        self.assertNotIn("hoi4-live-play", json.loads(self.read(".claude.json"))["mcpServers"])
        self.assertIn("hoi4-live", json.loads(self.read(".claude.json"))["mcpServers"])
        codex = self.read(os.path.join(".codex", "config.toml"))
        self.assertNotIn("hoi4-live-play", codex)
        self.assertIn("[mcp_servers.hoi4-live]", codex)

    def test_the_play_name_held_by_another_program_is_left_alone(self):
        with open(self.path("c.json"), "w", encoding="utf-8") as f:
            json.dump({"mcpServers": {"hoi4-live-play": {"command": "node"}}}, f)
        r = install.register_json("claude", self.path("c.json"), "/p/hoi4-live", install.PLAY_ID, ["mcp"])
        self.assertEqual(r["status"], "conflict")
        self.assertFalse(install.is_ours("/p/hoi4-live", install.SERVER_ID))
        self.assertTrue(install.is_ours("/p/hoi4-live", install.PLAY_ID))
        self.assertTrue(install.is_ours(r"C:\p\hoi4-live.cmd", install.PLAY_ID))

    def test_resolve_clients(self):
        self.assertEqual(install.resolve_clients("none"), [])
        self.assertEqual(install.resolve_clients("claude, codex"), ["claude", "codex"])
        self.assertEqual(install.resolve_clients("all"), list(install.CLIENTS))
        with self.assertRaises(install.InstallError):
            install.resolve_clients("vscode")

    def test_detect_clients_by_config_folders(self):
        os.makedirs(os.path.join(self.tmp, ".codex"))
        os.makedirs(os.path.join(self.tmp, ".config", "opencode"))
        found = install.detect_clients(self.tmp)
        self.assertIn("codex", found)
        self.assertIn("opencode", found)
        self.assertNotIn("cursor", found)

    def test_is_ours(self):
        self.assertTrue(install.is_ours(CMD))
        self.assertTrue(install.is_ours([CMD]))
        self.assertTrue(install.is_ours("/Users/a/Library/Application Support/hoi4-live-tools/app/hoi4-live-tools"))
        self.assertFalse(install.is_ours("node"))
        self.assertFalse(install.is_ours(None))


class PlatformLayoutTests(unittest.TestCase):
    def test_macos_layout(self):
        with mock.patch.object(install.sys, "platform", "darwin"), \
                mock.patch.dict(os.environ, {}, clear=True), \
                mock.patch.object(install.os.path, "expanduser", return_value="/Users/a"):
            self.assertEqual(install.default_prefix(),
                             os.path.join("/Users/a", "Library", "Application Support", "hoi4-live-tools"))
            self.assertEqual(install.venv_python("/p"), os.path.join("/p", "venv", "bin", "python"))
            install.check_platform()

    def test_windows_layout(self):
        with mock.patch.object(install.sys, "platform", "win32"), \
                mock.patch.dict(os.environ, {"LOCALAPPDATA": "C:/L"}, clear=True):
            self.assertEqual(install.default_prefix(), os.path.join("C:/L", "hoi4-live-tools"))
            self.assertEqual(install.venv_python("P"), os.path.join("P", "venv", "Scripts", "python.exe"))
            install.check_platform()

    def test_prefix_override_wins(self):
        with mock.patch.dict(os.environ, {"HOI4_LIVE_PREFIX": "/x/y"}):
            self.assertEqual(install.default_prefix(), os.path.abspath("/x/y"))

    def test_posix_launcher_is_executable_in_the_checkout(self):
        path = os.path.join(helpers.ROOT, install.POSIX_LAUNCHER)
        with open(path, "rb") as f:
            self.assertTrue(f.read().startswith(b"#!/bin/sh\n"))
        if os.name != "nt":
            self.assertTrue(os.access(path, os.X_OK))


class PayloadAndReleaseTests(unittest.TestCase):
    def test_payload_contents(self):
        names = [n for n, _ in install.payload_files(helpers.ROOT)]
        for expected in ("install.py", "hoi4-live-tools.cmd", "hoi4-live-tools", "requirements.txt", "LICENSE", "hoi4_live/__init__.py",
                         "hoi4_live/ocr/ocr_host.ps1", "skills/hoi4-live-campaign/SKILL.md",
                         # the planning tools the rolling planner binds and gates with
                         "scripts/hoi4facts/lint_plan.py", "scripts/hoi4facts/derive.py", "scripts/validate_plan.py"):
            self.assertIn(expected, names)
        self.assertFalse([n for n in names if "__pycache__" in n or n.endswith(".pyc") or n.startswith("tests/")
                          or n.startswith("docs/evidence") or n.startswith("artifacts")])
        self.assertEqual(names, sorted(names))

    def test_versions_agree(self):
        versions = build_release.declared_versions()
        self.assertEqual(len(set(versions.values())), 1, versions)

    def test_requirements_match_pyproject(self):
        with open(os.path.join(helpers.ROOT, "requirements.txt"), encoding="utf-8") as f:
            required = {line.strip() for line in f if line.strip()}
        with open(os.path.join(helpers.ROOT, "pyproject.toml"), encoding="utf-8") as f:
            text = f.read()
        for requirement in required:
            self.assertIn(f'"{requirement}"', text)

    def test_build_is_deterministic_and_complete(self):
        tmp = tempfile.mkdtemp(prefix="hoi4live_rel_")
        self.addCleanup(shutil.rmtree, tmp, True)
        a, digest_a, count = build_release.build(os.path.join(tmp, "a"), allow_dirty=True)
        b, digest_b, _ = build_release.build(os.path.join(tmp, "b"), allow_dirty=True)
        self.assertEqual(digest_a, digest_b)
        with open(a, "rb") as f:
            self.assertEqual(hashlib.sha256(f.read()).hexdigest(), digest_a)
        with open(os.path.join(tmp, "a", "SHA256SUMS.txt"), encoding="utf-8") as f:
            self.assertEqual(f.read(), f"{digest_a}  {os.path.basename(a)}\n")
        with zipfile.ZipFile(a) as z:
            names = z.namelist()
            top = names[0].split("/")[0]
            self.assertTrue(all(n.startswith(top + "/") for n in names))
            self.assertEqual(len(names), count)
            self.assertIn(f"{top}/install.py", names)
            self.assertNotIn(b"\r\n", z.read(f"{top}/install.py"))
            self.assertIn(b"\r\n", z.read(f"{top}/hoi4-live-tools.cmd"))
            launcher = z.getinfo(f"{top}/hoi4-live-tools")
            self.assertEqual(launcher.external_attr >> 16, 0o755)
            self.assertNotIn(b"\r\n", z.read(launcher))
            self.assertTrue(z.read(launcher).startswith(b"#!/bin/sh\n"))
            self.assertTrue(all(i.date_time == build_release.FIXED_TIME for i in z.infolist()))


if __name__ == "__main__":
    unittest.main()
