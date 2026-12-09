"""Campaign analytics: metric registry, SQLite store, importers, bounded queries and exports.

Offline, standard library only; see the design notes for the registry, storage and visibility model.
"""

STORE_SCHEMA = 1

from .store import open_store, open_omni  # noqa: E402,F401
from .importers import import_run  # noqa: E402,F401
from .query import list_metrics, get_series, query_events  # noqa: E402,F401
from .export import export_csv  # noqa: E402,F401
