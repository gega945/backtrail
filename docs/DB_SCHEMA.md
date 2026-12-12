# Backtrail SQLite schema

The journal uses SQLite in WAL mode. The [SQL migration](../crates/core/migrations/001_init.sql) is the source of truth; `meta.schema_version` stores the applied migration number. Time values are UTC Unix milliseconds. A `NULL` span end denotes an open span. The desktop app reads the journal; the service owns writes and migrations.

| Table | Contents |
|---|---|
| `paths` | Interned display paths and file names. `raw` preserves original bytes for paths that cannot be represented as UTF-8. |
| `paths_fts` | FTS5 trigram index over `paths`, kept in sync by triggers. |
| `file_events` | Timestamp, operation, current and optional old path IDs, directory flag, and optional bulk count. |
| `trash_map` | Maps a tracked trash entry back to its original path for restore and purge events. |
| `apps` | Interned application identity (name, window class, executable). |
| `window_spans` | Active window intervals with application, optional title, and PID. |
| `app_events` | Application starts and exits. |
| `idle_spans` | Idle intervals. |
| `system_events` | System events and gaps, with optional detail. |
| `daemon_runs` | Service start, stop and last heartbeat, plus version. |
| `meta` | Schema metadata. |

Paths are not stable file identities: a new file may reuse the same path. The GUI reconstructs lifetimes from the ordered events, with moves linking old and new paths. See [developer queries](DEV_QUERIES.md) for read-only examples. Query a private copy or use SQLite's read-only mode; the WAL can contain committed changes that are not yet in the main database file.
