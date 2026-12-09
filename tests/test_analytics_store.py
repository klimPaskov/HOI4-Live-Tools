"""Store schema v1 and the visibility partition (INCREMENT-1 section 2, DESIGN.md 5)."""

import os
import shutil
import sqlite3
import sys
import tempfile
import unittest
from unittest import mock

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, ROOT)

from hoi4_live.analytics import registry, store  # noqa: E402

TABLES = {"build", "campaign", "session", "timeline", "source", "metric", "entity", "series", "point", "event",
          "raw_doc", "import_log"}


def _metric(conn, mid):
    e = registry.load()[mid]
    return store.get_or_create_metric(conn, e, registry.definition_sha256(e))


class Schema(unittest.TestCase):
    def setUp(self):
        self.dir = tempfile.mkdtemp()
        self.path = os.path.join(self.dir, "library.sqlite")

    def tearDown(self):
        shutil.rmtree(self.dir, ignore_errors=True)

    def test_created_with_version_1_and_wal(self):
        conn = store.open_store(self.path, role="analyst")
        names = {r[0] for r in conn.execute("SELECT name FROM sqlite_master WHERE type='table'")}
        self.assertEqual(names, TABLES)
        self.assertEqual(conn.execute("PRAGMA user_version").fetchone()[0], 1)
        self.assertEqual(conn.execute("PRAGMA journal_mode").fetchone()[0], "wal")
        self.assertEqual(conn.execute("PRAGMA foreign_keys").fetchone()[0], 1)
        self.assertEqual(store.STORE_SCHEMA, 1)
        conn.close()
        self.assertEqual(store.file_application_id(self.path), store.APP_ID_LIBRARY)

    def test_reopen_keeps_data(self):
        conn = store.open_store(self.path, role="analyst")
        conn.execute("INSERT INTO entity(kind, key) VALUES('world','world')")
        conn.close()
        conn = store.open_store(self.path, role="analyst")
        self.assertEqual(conn.execute("SELECT count(*) FROM entity").fetchone()[0], 1)
        conn.close()

    def test_newer_schema_is_refused(self):
        conn = store.open_store(self.path, role="analyst")
        conn.execute("PRAGMA user_version = 2")
        conn.close()
        with self.assertRaises(store.StoreError):
            store.open_store(self.path, role="analyst")

    def test_foreign_unversioned_database_is_refused(self):
        raw = sqlite3.connect(self.path)
        raw.execute("CREATE TABLE x(a)")
        raw.commit()
        raw.close()
        with self.assertRaises(store.StoreError):
            store.open_store(self.path, role="analyst")

    def test_put_points_upserts(self):
        conn = store.open_store(self.path, role="analyst")
        conn.execute("BEGIN")
        camp = store.get_or_create_campaign(conn, None, "GER")
        sess = conn.execute("INSERT INTO session(campaign_id, run_name, status, clean, imported_utc, importer) "
                            "VALUES(?,?,?,?,?,?)", (camp, "r", "incomplete", 1, 0.0, "t")).lastrowid
        tl = conn.execute("INSERT INTO timeline(session_id, reason) VALUES(?, 'start')", (sess,)).lastrowid
        src = conn.execute("INSERT INTO source(session_id, kind, path, sha256, bytes) VALUES(?,?,?,?,?)",
                           (sess, "snapshot", "state/", "0" * 64, 0)).lastrowid
        sid = store.get_or_create_series(conn, _metric(conn, "pol.pp"), store.get_or_create_entity(conn, "country:GER"),
                                         tl, src)
        store.put_points(conn, sid, [(10, 1.0, 0), (11, 2.0, 0)])
        store.put_points(conn, sid, [(11, 5.0, 1)])
        conn.execute("COMMIT")
        self.assertEqual(conn.execute("SELECT hour, value, quality FROM point ORDER BY hour").fetchall(),
                         [(10, 1.0, 0), (11, 5.0, 1)])
        self.assertEqual(conn.execute("SELECT kind FROM entity").fetchone()[0], "country")
        conn.close()


class Partition(unittest.TestCase):
    """OMNI data live in omni.sqlite beside the library; a player connection can never open it."""

    def setUp(self):
        self.dir = tempfile.mkdtemp()
        self.lib = os.path.join(self.dir, "library.sqlite")
        store.open_store(self.lib, role="analyst").close()

    def tearDown(self):
        shutil.rmtree(self.dir, ignore_errors=True)

    def test_player_cannot_open_the_omni_partition(self):
        with self.assertRaises(store.VisibilityError):
            store.open_omni(self.lib, role="player")
        self.assertFalse(os.path.exists(store.omni_path(self.lib)), "a refused open must not create the file")

    def test_player_cannot_open_an_omni_file_by_path_or_under_another_name(self):
        store.open_omni(self.lib, role="analyst").close()
        omni = store.omni_path(self.lib)
        self.assertEqual(store.file_application_id(omni), store.APP_ID_OMNI)
        with self.assertRaises(store.VisibilityError):
            store.open_store(omni, role="player")
        with self.assertRaises(store.VisibilityError):
            store.open_store(omni, role="player", partition="omni")
        disguised = os.path.join(self.dir, "renamed.sqlite")
        shutil.copyfile(omni, disguised)
        with self.assertRaises(store.VisibilityError):
            store.open_store(disguised, role="player")

    def test_player_role_from_the_environment(self):
        with mock.patch.dict(os.environ, {store.ROLE_ENV: "player"}):
            with self.assertRaises(store.VisibilityError):
                store.open_omni(self.lib)
            conn = store.open_store(self.lib)
            self.assertEqual(conn.role, "player")
            conn.close()
        with mock.patch.dict(os.environ, {store.ROLE_ENV: "root"}):
            with self.assertRaises(store.VisibilityError):
                store.open_store(self.lib)

    def test_analyst_and_monitor_may_open_it(self):
        for role in ("analyst", "monitor"):
            conn = store.open_omni(self.lib, role=role)
            self.assertEqual(conn.partition, "omni")
            conn.close()

    def test_library_and_omni_files_are_not_interchangeable(self):
        store.open_omni(self.lib, role="analyst").close()
        with self.assertRaises(store.StoreError):
            store.open_store(store.omni_path(self.lib), role="analyst", partition="library")
        with self.assertRaises(store.StoreError):
            store.open_store(self.lib, role="analyst", partition="omni")

    def test_metrics_go_only_to_their_partition(self):
        lib = store.open_store(self.lib, role="analyst")
        with self.assertRaises(store.VisibilityError):
            _metric(lib, "war.border_divisions")  # OMNI
        _metric(lib, "pol.pp")
        lib.close()
        omni = store.open_omni(self.lib, role="analyst")
        _metric(omni, "war.border_divisions")
        with self.assertRaises(store.VisibilityError):
            _metric(omni, "pol.pp")
        omni.close()


if __name__ == "__main__":
    unittest.main()
