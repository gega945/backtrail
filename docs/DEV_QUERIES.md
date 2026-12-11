# Inspect the file journal during development

Use a test database, not a published copy of a personal journal. The SQLite CLI
is optional and is not required to run Backtrail.

```sh
sqlite3 -readonly /path/to/test/backtrail.db
```

Recent file events, including both sides of a move:

```sql
SELECT e.id, datetime(e.ts / 1000.0, 'unixepoch', 'localtime') AS event_time,
       e.op, p.path, old.path AS old_path, e.count
FROM file_events AS e
JOIN paths AS p ON p.id = e.path_id
LEFT JOIN paths AS old ON old.id = e.old_path_id
ORDER BY e.ts DESC, e.id DESC LIMIT 30;
```

Events mentioning an exact path (an initial check, not the full history across
all renames):

```sql
SELECT e.ts, e.op, p.path, old.path AS old_path
FROM file_events AS e
JOIN paths AS p ON p.id = e.path_id
LEFT JOIN paths AS old ON old.id = e.old_path_id
WHERE p.path = '/example/notes.txt' OR old.path = '/example/notes.txt'
ORDER BY e.ts, e.id;
```

Known gaps and entries mapped to their original paths in the trash:

```sql
SELECT ts, detail FROM system_events WHERE kind = 'gap' ORDER BY ts DESC;
SELECT CAST(t.trash_dir AS TEXT), CAST(t.trash_name AS TEXT), p.path
FROM trash_map AS t JOIN paths AS p ON p.id = t.orig_path_id
ORDER BY t.ts DESC, t.id DESC;
```

Window activity and idle intervals (`NULL` end means the interval is still
open; window titles may be disabled):

```sql
SELECT w.start_ts, w.end_ts, a.name, w.title
FROM window_spans AS w JOIN apps AS a ON a.id = w.app_id
ORDER BY w.start_ts DESC LIMIT 30;

SELECT start_ts, end_ts FROM idle_spans ORDER BY start_ts DESC LIMIT 30;
SELECT ts, kind FROM system_events ORDER BY ts DESC LIMIT 30;
```
