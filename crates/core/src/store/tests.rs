use super::*;
use crate::db::open_rw;
use crate::events::{FileOp, SystemKind};
use std::path::PathBuf;

fn db() -> (tempfile::TempDir, Connection) {
    let dir = tempfile::tempdir().unwrap();
    let conn = open_rw(&dir.path().join("t.db")).unwrap();
    (dir, conn)
}

fn file_ev(ts: i64, op: FileOp, path: &str, old: Option<&str>) -> Event {
    Event::File(FileEvent {
        ts,
        op,
        path: PathBuf::from(path),
        old_path: old.map(PathBuf::from),
        is_dir: false,
        count: None,
    })
}

#[test]
fn idle_cuts_off_window_activity_at_last_input() {
    let (_dir, conn) = db();
    let app = AppIdentity {
        name: "Test".into(),
        class: "Test".into(),
        exe: String::new(),
    };
    let window = |start, end| Event::Window {
        start,
        end: Some(end),
        app: app.clone(),
        title: None,
        pid: None,
    };
    write_batch(
        &conn,
        &[
            window(1_000, 5_000),
            window(5_000, 8_000),
            Event::Idle {
                start: 4_000,
                minimum_window_ms: 2_000,
            },
            Event::CloseIdle {
                start: 4_000,
                end: 10_000,
            },
        ],
    )
    .unwrap();
    let count: i64 = conn
        .query_row("SELECT count(*) FROM window_spans", [], |row| row.get(0))
        .unwrap();
    let end: i64 = conn
        .query_row("SELECT end_ts FROM window_spans", [], |row| row.get(0))
        .unwrap();
    assert_eq!((count, end), (1, 4_000));
}

#[test]
fn first_start_creates_open_run_and_no_gap() {
    let (_d, conn) = db();
    let r = start_run(&conn, 1000, "0.1.0").unwrap();
    assert_eq!(r.closed_runs, 0);
    let gaps: i64 = conn
        .query_row(
            "SELECT count(*) FROM system_events WHERE kind='gap'",
            [],
            |x| x.get(0),
        )
        .unwrap();
    assert_eq!(gaps, 0);
    let end: Option<i64> = conn
        .query_row(
            "SELECT end_ts FROM daemon_runs WHERE id=?1",
            [r.run_id],
            |x| x.get(0),
        )
        .unwrap();
    assert_eq!(end, None);
}

#[test]
fn crash_is_detected_tails_closed_and_gap_written() {
    let (_d, conn) = db();
    let r1 = start_run(&conn, 1000, "0.1.0").unwrap();
    heartbeat(&conn, r1.run_id, 61_000).unwrap();
    conn.execute(
        "INSERT INTO window_spans(start_ts, end_ts) VALUES (50000, NULL)",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO idle_spans(start_ts, end_ts) VALUES (55000, NULL)",
        [],
    )
    .unwrap();

    let r2 = start_run(&conn, 500_000, "0.1.0").unwrap();
    assert_eq!(r2.closed_runs, 1);
    let end: i64 = conn
        .query_row(
            "SELECT end_ts FROM daemon_runs WHERE id=?1",
            [r1.run_id],
            |x| x.get(0),
        )
        .unwrap();
    assert_eq!(end, 61_000);
    let w: i64 = conn
        .query_row("SELECT end_ts FROM window_spans", [], |x| x.get(0))
        .unwrap();
    let i: i64 = conn
        .query_row("SELECT end_ts FROM idle_spans", [], |x| x.get(0))
        .unwrap();
    assert_eq!((w, i), (61_000, 61_000));
    let (ts, detail): (i64, String) = conn
        .query_row(
            "SELECT ts, detail FROM system_events WHERE kind='gap'",
            [],
            |x| Ok((x.get(0)?, x.get(1)?)),
        )
        .unwrap();
    assert_eq!(ts, 61_000);
    assert!(detail.contains("500000"));
}

#[test]
fn clean_shutdown_leaves_no_gap_on_next_start() {
    let (_d, conn) = db();
    let r1 = start_run(&conn, 1000, "0.1.0").unwrap();
    conn.execute(
        "INSERT INTO window_spans(start_ts, end_ts) VALUES (2000, NULL)",
        [],
    )
    .unwrap();
    finish_run(&conn, r1.run_id, 9000).unwrap();
    let w: i64 = conn
        .query_row("SELECT end_ts FROM window_spans", [], |x| x.get(0))
        .unwrap();
    assert_eq!(w, 9000);
    let r2 = start_run(&conn, 10_000, "0.1.0").unwrap();
    assert_eq!(r2.closed_runs, 0);
    let gaps: i64 = conn
        .query_row(
            "SELECT count(*) FROM system_events WHERE kind='gap'",
            [],
            |x| x.get(0),
        )
        .unwrap();
    assert_eq!(gaps, 0);
}

#[test]
fn crash_without_any_heartbeat_uses_start_time() {
    let (_d, conn) = db();
    conn.execute(
        "INSERT INTO daemon_runs(start_ts, end_ts, last_alive_ts, version) VALUES (777, NULL, NULL, 'x')",
        [],
    )
    .unwrap();
    start_run(&conn, 5000, "0.1.0").unwrap();
    let end: i64 = conn
        .query_row(
            "SELECT end_ts FROM daemon_runs WHERE start_ts=777",
            [],
            |x| x.get(0),
        )
        .unwrap();
    assert_eq!(end, 777);
}

#[test]
fn batch_writes_events_and_deduplicates_paths() {
    let (_d, conn) = db();
    write_batch(
        &conn,
        &[
            file_ev(1, FileOp::Create, "/d/a.txt", None),
            file_ev(2, FileOp::Move, "/d/b.txt", Some("/d/a.txt")),
            file_ev(3, FileOp::Delete, "/d/b.txt", None),
            Event::System(SystemEvent {
                ts: 4,
                kind: SystemKind::Lock,
                detail: None,
            }),
        ],
    )
    .unwrap();
    let events: i64 = conn
        .query_row("SELECT count(*) FROM file_events", [], |x| x.get(0))
        .unwrap();
    let paths: i64 = conn
        .query_row("SELECT count(*) FROM paths", [], |x| x.get(0))
        .unwrap();
    assert_eq!((events, paths), (3, 2));
    let (op, old): (String, Option<i64>) = conn
        .query_row(
            "SELECT op, old_path_id FROM file_events WHERE ts=2",
            [],
            |x| Ok((x.get(0)?, x.get(1)?)),
        )
        .unwrap();
    assert_eq!(op, "move");
    assert!(old.is_some());
    assert_eq!(count_since(&conn, 0).unwrap(), 4);
    assert_eq!(count_since(&conn, 3).unwrap(), 2);
}

#[test]
fn non_utf8_paths_are_stored_without_collision() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;
    let (_d, conn) = db();
    let mk = |b: &[u8]| {
        Event::File(FileEvent {
            ts: 1,
            op: FileOp::Create,
            path: PathBuf::from(OsStr::from_bytes(b)),
            old_path: None,
            is_dir: false,
            count: None,
        })
    };
    write_batch(&conn, &[mk(b"/d/\xff"), mk(b"/d/\xfe")]).unwrap();
    let paths: i64 = conn
        .query_row("SELECT count(*) FROM paths", [], |x| x.get(0))
        .unwrap();
    assert_eq!(paths, 2);
}

#[test]
fn failed_batch_is_rolled_back_entirely() {
    let (_d, conn) = db();
    conn.execute("DROP TABLE system_events", []).unwrap();
    let res = write_batch(
        &conn,
        &[
            file_ev(1, FileOp::Create, "/d/a", None),
            Event::System(SystemEvent {
                ts: 2,
                kind: SystemKind::Lock,
                detail: None,
            }),
        ],
    );
    assert!(res.is_err());
    let n: i64 = conn
        .query_row("SELECT count(*) FROM file_events", [], |x| x.get(0))
        .unwrap();
    assert_eq!(n, 0);
}

#[test]
fn wipe_clears_data_keeps_schema_meta_and_current_run() {
    let (_d, conn) = db();
    let r = start_run(&conn, 1, "0.1.0").unwrap();
    write_batch(&conn, &[file_ev(1, FileOp::Create, "/d/a", None)]).unwrap();
    conn.execute(
        "INSERT INTO window_spans(start_ts, end_ts) VALUES (1, 2)",
        [],
    )
    .unwrap();
    wipe(&conn, r.run_id).unwrap();
    for t in [
        "file_events",
        "paths",
        "window_spans",
        "system_events",
        "trash_map",
    ] {
        let n: i64 = conn
            .query_row(&format!("SELECT count(*) FROM {t}"), [], |x| x.get(0))
            .unwrap();
        assert_eq!(n, 0, "{t}");
    }
    let runs: i64 = conn
        .query_row("SELECT count(*) FROM daemon_runs", [], |x| x.get(0))
        .unwrap();
    assert_eq!(runs, 1);
    assert_eq!(
        conn.query_row(
            "SELECT count(*) FROM paths_fts WHERE paths_fts MATCH ?1",
            ["\"/d/a\""],
            |row| row.get::<_, i64>(0)
        )
        .unwrap(),
        0
    );
    assert_eq!(
        crate::db::schema_version(&conn).unwrap(),
        crate::db::SCHEMA_VERSION
    );
    write_batch(&conn, &[file_ev(2, FileOp::Create, "/d/b", None)]).unwrap();
}
