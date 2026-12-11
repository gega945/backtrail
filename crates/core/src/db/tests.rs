use super::*;
use std::os::unix::fs::PermissionsExt;

#[test]
fn fresh_database_is_migrated_with_expected_pragmas() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("data").join("t.db");
    let conn = open_rw(&path).unwrap();
    assert_eq!(schema_version(&conn).unwrap(), SCHEMA_VERSION);
    let mode: String = conn
        .query_row("PRAGMA journal_mode", [], |r| r.get(0))
        .unwrap();
    assert_eq!(mode, "wal");
    let fk: i64 = conn
        .query_row("PRAGMA foreign_keys", [], |r| r.get(0))
        .unwrap();
    assert_eq!(fk, 1);
    let file_mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
    assert_eq!(file_mode, 0o600);
}

#[test]
fn migration_is_idempotent() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("t.db");
    drop(open_rw(&path).unwrap());
    let conn = open_rw(&path).unwrap();
    assert_eq!(schema_version(&conn).unwrap(), SCHEMA_VERSION);
    let tables: i64 = conn
        .query_row(
            "SELECT count(*) FROM sqlite_master WHERE name='file_events'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(tables, 1);
}

#[test]
fn newer_schema_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("t.db");
    let conn = open_rw(&path).unwrap();
    conn.execute("UPDATE meta SET value='999' WHERE key='schema_version'", [])
        .unwrap();
    drop(conn);
    assert!(matches!(
        open_readonly(&path),
        Err(DbError::NewerSchema { found: 999, .. })
    ));
    assert!(matches!(
        open_rw(&path),
        Err(DbError::NewerSchema { found: 999, .. })
    ));
}

#[test]
fn readonly_without_database_is_none() {
    let dir = tempfile::tempdir().unwrap();
    assert!(open_readonly(&dir.path().join("none.db"))
        .unwrap()
        .is_none());
}

#[test]
fn readonly_connection_cannot_write_but_sees_writer_data() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("t.db");
    let w = open_rw(&path).unwrap();
    w.execute("INSERT INTO system_events(ts, kind) VALUES (1, 'boot')", [])
        .unwrap();
    let r = open_readonly(&path).unwrap().unwrap();
    let n: i64 = r
        .query_row("SELECT count(*) FROM system_events", [], |x| x.get(0))
        .unwrap();
    assert_eq!(n, 1);
    assert!(r.is_readonly("main").unwrap());
    assert!(r
        .execute("INSERT INTO system_events(ts, kind) VALUES (2, 'x')", [])
        .is_err());
}

#[test]
fn fts_trigram_search_works_and_follows_inserts() {
    let dir = tempfile::tempdir().unwrap();
    let conn = open_rw(&dir.path().join("t.db")).unwrap();
    conn.execute(
        "INSERT INTO paths(path, name) VALUES ('/d/Docs/report-final.pdf', 'report-final.pdf')",
        [],
    )
    .unwrap();
    let hits: i64 = conn
        .query_row(
            "SELECT count(*) FROM paths_fts WHERE paths_fts MATCH '\"final\"'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(hits, 1);
}

#[test]
fn paths_unique_on_path_and_raw() {
    let dir = tempfile::tempdir().unwrap();
    let conn = open_rw(&dir.path().join("t.db")).unwrap();
    conn.execute("INSERT INTO paths(path, name) VALUES ('/a/b', 'b')", [])
        .unwrap();
    assert!(conn
        .execute("INSERT INTO paths(path, name) VALUES ('/a/b', 'b')", [])
        .is_err());
    conn.execute(
        "INSERT INTO paths(path, name, raw) VALUES ('/a/b', 'b', x'ff')",
        [],
    )
    .unwrap();
}
