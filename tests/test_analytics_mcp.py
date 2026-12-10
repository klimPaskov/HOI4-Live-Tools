"""M2: the bounded analytics MCP tools, the session role and their registration (play server and Python server)."""

import importlib
import io
import json
import os
import shutil
import sys
import tempfile
import types
import unittest
from unittest import mock

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, ROOT)

from hoi4_live.analytics import import_run, mcp, open_store, store  # noqa: E402
from hoi4_live.protocol.schema import check_schema  # noqa: E402

FIXTURE = os.path.join(ROOT, "tests", "fixtures", "analytics", "synthetic_mini")
CLEAN_ENV = {k: v for k, v in os.environ.items() if k not in (store.ROLE_ENV, mcp.STORE_ENV)}


def _write(path, doc):
    with open(path, "w", encoding="utf-8") as f:
        json.dump(doc, f)


class Base(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.dir = tempfile.mkdtemp()
        cls.db = os.path.join(cls.dir, "library.sqlite")
        conn = open_store(cls.db, role="analyst")
        import_run(conn, FIXTURE)
        conn.close()

    @classmethod
    def tearDownClass(cls):
        shutil.rmtree(cls.dir, ignore_errors=True)

    def call(self, name, args, role="player"):
        return mcp.call(name, args, role, self.db)


class Tools(Base):
    def test_definitions(self):
        self.assertEqual(sorted(mcp.NAMES), ["hoi4_events_query", "hoi4_metrics", "hoi4_series"])
        for t in mcp.TOOLS:
            check_schema(t["inputSchema"], t["name"])
            self.assertFalse(t["inputSchema"]["additionalProperties"])
            self.assertNotIn("role", t["inputSchema"]["properties"], "the role is never a tool argument")

    def test_metrics_page(self):
        out = self.call("hoi4_metrics", {"limit": 50})
        self.assertFalse(out["isError"])
        body = out["body"]
        self.assertEqual(len(body["metrics"]), 50)
        self.assertEqual(body["role"], "player")
        self.assertEqual(body["next_offset"], 50)
        nxt = self.call("hoi4_metrics", {"offset": body["next_offset"]})["body"]
        self.assertTrue(set(m["id"] for m in nxt["metrics"]).isdisjoint(m["id"] for m in body["metrics"]))
        est = self.call("hoi4_metrics", {"status": "estimated"})["body"]["metrics"]
        self.assertTrue(est and all(m["status"] == "estimated" for m in est))

    def test_series_bounds(self):
        out = self.call("hoi4_series", {"metrics": ["ind.factories.mil", "pol.pp"], "step": "month"})
        self.assertFalse(out["isError"])
        self.assertEqual([r["metric"] for r in out["body"]["results"]], ["ind.factories.mil", "pol.pp"])
        self.assertEqual(out["body"]["max_points_per_metric"], 1000)
        out = self.call("hoi4_series", {"metrics": ["ind.ic.mil", "line.ic", "pol.pp"], "max_points": 3})
        total = sum(len(s["points"]) for r in out["body"]["results"] for s in r["series"])
        self.assertLessEqual(total, 3)
        self.assertTrue(all(r["downsampled"] or r["truncated"] for r in out["body"]["results"][:2]))
        out = self.call("hoi4_series", {"metrics": ["x%d" % i for i in range(9)]})
        self.assertEqual(out["body"]["error"]["code"], "invalid_arguments")
        out = self.call("hoi4_series", {"metrics": ["pol.pp", "no.such"]})
        self.assertEqual(out["body"]["no_data"], ["no.such"])
        out = self.call("hoi4_series", {"metrics": ["pol.pp"], "from": "1939.02.29.01"})
        self.assertEqual(out["body"]["error"]["code"], "invalid_arguments")

    def test_events_paged(self):
        out = self.call("hoi4_events_query", {"limit": 100})["body"]
        self.assertEqual(len(out["events"]), 100)
        seen, cursor = set(), None
        while True:
            page = self.call("hoi4_events_query", {"kind": "escalation", "cursor": cursor} if cursor
                             else {"kind": "escalation"})["body"]
            seen |= {e["id"] for e in page["events"]}
            cursor = page["next_cursor"]
            if not cursor:
                break
        self.assertEqual(len(seen), 200)
        self.assertNotIn("detail", out["events"][0])

    def test_no_store_is_an_error_and_creates_nothing(self):
        missing = os.path.join(self.dir, "none.sqlite")
        out = mcp.call("hoi4_metrics", {}, "player", missing)
        self.assertEqual(out["body"]["error"]["code"], "no_store")
        self.assertFalse(os.path.exists(missing))
        self.assertEqual(mcp.call("hoi4_console", {}, "player", self.db)["body"]["error"]["code"],
                         "tool_not_available")


class Visibility(Base):
    def test_player_asking_for_an_omni_metric_is_refused_with_a_reason(self):
        out = self.call("hoi4_series", {"metrics": ["pol.pp", "war.border_divisions"]})
        self.assertTrue(out["isError"])
        self.assertEqual(out["body"]["error"]["code"], "visibility_refused")
        self.assertIn("OMNI", out["body"]["error"]["message"])
        self.assertIn("war.border_divisions", out["body"]["error"]["message"])
        # an analyst is not refused (this library simply holds no OMNI data)
        out = self.call("hoi4_series", {"metrics": ["pol.pp", "war.border_divisions"]}, role="analyst")
        self.assertFalse(out["isError"])
        self.assertEqual(out["body"]["no_data"], ["war.border_divisions"])

    def test_player_never_lists_omni(self):
        rows = self.call("hoi4_metrics", {"visibility": "OMNI"})["body"]["metrics"]
        self.assertEqual(rows, [])
        self.assertTrue(self.call("hoi4_metrics", {"visibility": "OMNI"}, role="analyst")["body"]["metrics"])

    def test_player_cannot_be_pointed_at_the_omni_file(self):
        store.open_omni(self.db, role="analyst").close()
        out = mcp.call("hoi4_metrics", {}, "player", store.omni_path(self.db))
        self.assertEqual(out["body"]["error"]["code"], "visibility_refused")

    def test_unknown_role_is_refused(self):
        self.assertEqual(self.call("hoi4_metrics", {}, role="root")["body"]["error"]["code"], "visibility_refused")


class Role(unittest.TestCase):
    def setUp(self):
        self.dir = tempfile.mkdtemp()

    def tearDown(self):
        shutil.rmtree(self.dir, ignore_errors=True)

    def test_campaign_sessions_are_always_player(self):
        _write(os.path.join(self.dir, "run_spec.json"), {"tag": "GER", "mode": "fair"})
        _write(os.path.join(self.dir, "session.json"), {"analytics_role": "analyst"})
        self.assertEqual(mcp.resolve_role(env={store.ROLE_ENV: "analyst"}, run_dir=self.dir), "player")
        self.assertEqual(mcp.resolve_role(env={}, campaign=True, default="analyst"), "player")

    def test_environment_then_session_then_default(self):
        _write(os.path.join(self.dir, "run_spec.json"), {"tag": "ITA", "mode": "test"})
        _write(os.path.join(self.dir, "session.json"), {"analytics_role": "monitor"})
        self.assertEqual(mcp.resolve_role(env={store.ROLE_ENV: "analyst"}, run_dir=self.dir), "analyst")
        self.assertEqual(mcp.resolve_role(env={}, run_dir=self.dir), "monitor")
        self.assertEqual(mcp.resolve_role(env={}, run_dir=None), "player")
        self.assertEqual(mcp.resolve_role(env={}, run_dir=None, default="analyst"), "analyst")
        self.assertEqual(mcp.resolve_role(env={store.ROLE_ENV: "god"}), "player")

    def test_arguments_cannot_raise_the_role(self):
        d = tempfile.mkdtemp()
        try:
            db = os.path.join(d, "l.sqlite")
            conn = open_store(db, role="analyst")
            import_run(conn, FIXTURE)
            conn.close()
            out = mcp.call("hoi4_series", {"metrics": ["war.border_divisions"], "role": "analyst"}, "player", db)
            self.assertEqual(out["body"]["error"]["code"], "visibility_refused")
        finally:
            shutil.rmtree(d, ignore_errors=True)

    def test_stdin_stdout_entry(self):
        d = tempfile.mkdtemp()
        try:
            db = os.path.join(d, "l.sqlite")
            conn = open_store(db, role="analyst")
            import_run(conn, FIXTURE)
            conn.close()
            out = io.StringIO()
            env = dict(CLEAN_ENV, **{mcp.STORE_ENV: db, store.ROLE_ENV: "analyst"})
            _write(os.path.join(d, "run_spec.json"), {"mode": "fair"})
            with mock.patch.dict(os.environ, env, clear=True):
                code = mcp.main(["--run", d], stdin=io.StringIO(json.dumps(
                    {"name": "hoi4_series", "arguments": {"metrics": ["war.border_divisions"]}})), stdout=out)
            self.assertEqual(code, 1)
            self.assertEqual(json.loads(out.getvalue())["body"]["error"]["code"], "visibility_refused")
            out = io.StringIO()
            mcp.main(["--list"], stdout=out)
            self.assertEqual(len(json.loads(out.getvalue())["tools"]), 3)
        finally:
            shutil.rmtree(d, ignore_errors=True)


class PlayServer(Base):
    """Registration in the play server (hoi4-live-play proxy and its supervisor)."""

    @classmethod
    def setUpClass(cls):
        try:
            from hoi4_live.play import supervisor
        except ImportError as exc:
            raise unittest.SkipTest("no play server on this line (%s)" % exc)
        if not hasattr(supervisor, "analytics_call"):
            raise unittest.SkipTest("the play server on this line has no analytics registration")
        super().setUpClass()

    def test_listed_beside_the_runtime_tools(self):
        from hoi4_live.play import supervisor
        names = [t["name"] for t in supervisor.player_tools([])]
        self.assertEqual(names[-3:], ["hoi4_metrics", "hoi4_series", "hoi4_events_query"])

    def test_a_campaign_run_reads_as_player(self):
        from hoi4_live.play import supervisor
        run = os.path.join(self.dir, "run")
        os.makedirs(run, exist_ok=True)
        _write(os.path.join(run, "run_spec.json"), {"tag": "GER", "mode": "fair"})
        with mock.patch.dict(os.environ, dict(CLEAN_ENV, **{mcp.STORE_ENV: self.db, store.ROLE_ENV: "analyst"}),
                             clear=True):
            out = supervisor.analytics_call(None, run, "hoi4_series", {"metrics": ["war.border_divisions"]})
            self.assertEqual(out["body"]["error"]["code"], "visibility_refused")
            out = supervisor.analytics_call(None, run, "hoi4_metrics", {"text": "pol.pp"})
            self.assertEqual(out["body"]["role"], "player")

    def test_the_proxy_answers_without_a_run(self):
        from hoi4_live.play import proxy
        p = proxy.Proxy(self.dir, connect=lambda _p: None, catalogue=lambda _p: [])
        with mock.patch.dict(os.environ, dict(CLEAN_ENV, **{mcp.STORE_ENV: self.db}), clear=True):
            out = p.handle({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
                            "params": {"name": "hoi4_events_query", "arguments": {"limit": 2}}})["result"]
        self.assertFalse(out["isError"])
        body = json.loads(out["content"][0]["text"])
        self.assertEqual((len(body["events"]), body["role"]), (2, "player"))


class PythonServer(Base):
    """Registration in the Python stdio server (hoi4_live.tools)."""

    @classmethod
    def setUpClass(cls):
        super().setUpClass()
        cls._modules_before = set(sys.modules)
        cls._stubbed = False
        try:
            importlib.import_module("cv2")
        except ImportError:  # the tools package imports OpenCV for screen work; analytics needs none of it
            sys.modules["cv2"] = types.ModuleType("cv2")
            cls._stubbed = True
        try:
            from hoi4_live.tools import analytics_tools, registry
        except ImportError as exc:
            cls._forget_stubbed_imports()
            super().tearDownClass()
            raise unittest.SkipTest("the Python stdio server on this line has no analytics registration (%s)" % exc)
        cls.at, cls.registry = analytics_tools, registry

    @classmethod
    def tearDownClass(cls):
        cls._forget_stubbed_imports()
        super().tearDownClass()

    @classmethod
    def _forget_stubbed_imports(cls):
        """With the cv2 stub, drop every module imported under it, so later tests import them as they would
        without this class (and fail on the missing cv2 where they would)."""
        if cls._stubbed:
            for name in set(sys.modules) - cls._modules_before:
                del sys.modules[name]
            cls._stubbed = False

    def _session(self, mode):
        return types.SimpleNamespace(mode=mode, _campaign_latched=False, cfg=types.SimpleNamespace(artifacts_dir=None))

    def test_registered_read_only(self):
        tools = {t.name: t for t in self.registry.all_tools()}
        for name in mcp.NAMES:
            self.assertEqual((tools[name].lock, tools[name].family), ("none", "analytics"))

    def test_campaign_mode_is_player_and_test_mode_analyst(self):
        from hoi4_live.errors import ToolError
        self.assertEqual(self.at.session_role(self._session("campaign")), "player")
        with mock.patch.dict(os.environ, dict(CLEAN_ENV, **{mcp.STORE_ENV: self.db}), clear=True):
            self.assertEqual(self.at.session_role(self._session("test")), "analyst")
            with self.assertRaises(ToolError) as ctx:
                self.at.hoi4_series(self._session("campaign"), {"metrics": ["war.border_divisions"]})
            self.assertEqual(ctx.exception.details["code"], "visibility_refused")
            body = self.at.hoi4_series(self._session("test"), {"metrics": ["pol.pp"]})
            self.assertEqual(body["role"], "analyst")


if __name__ == "__main__":
    unittest.main()
