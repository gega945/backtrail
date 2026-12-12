use rusqlite::{params, Connection, OptionalExtension};

use crate::events::{encode_path, AppIdentity, Event, FileEvent, SystemEvent};

pub struct Recovery {
    pub closed_runs: usize,
    pub run_id: i64,
}

pub fn start_run(conn: &Connection, now: i64, version: &str) -> rusqlite::Result<Recovery> {
    let tx = conn.unchecked_transaction()?;
    let mut closed_runs = 0;
    let stale: Vec<(i64, i64, Option<i64>)> = {
        let mut stmt = tx.prepare(
            "SELECT id, COALESCE(start_ts, 0), last_alive_ts FROM daemon_runs WHERE end_ts IS NULL",
        )?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        rows.collect::<Result<_, _>>()?
    };
    for (id, start, alive) in stale {
        let end = alive.unwrap_or(start).max(start);
        tx.execute(
            "UPDATE daemon_runs SET end_ts = ?1 WHERE id = ?2",
            params![end, id],
        )?;
        tx.execute(
            "UPDATE window_spans SET end_ts = MAX(start_ts, ?1) WHERE end_ts IS NULL",
            params![end],
        )?;
        tx.execute(
            "UPDATE idle_spans SET end_ts = MAX(start_ts, ?1) WHERE end_ts IS NULL",
            params![end],
        )?;
        tx.execute(
            "INSERT INTO system_events(ts, kind, detail) VALUES (?1, 'gap', ?2)",
            params![
                end,
                format!(
                    "{{\"from\":{end},\"to\":{now},\"reason\":\"service stopped unexpectedly\"}}"
                )
            ],
        )?;
        closed_runs += 1;
    }
    tx.execute(
        "INSERT INTO daemon_runs(start_ts, end_ts, last_alive_ts, version) VALUES (?1, NULL, ?1, ?2)",
        params![now, version],
    )?;
    let run_id = tx.last_insert_rowid();
    tx.commit()?;
    Ok(Recovery {
        closed_runs,
        run_id,
    })
}

pub fn heartbeat(conn: &Connection, run_id: i64, now: i64) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE daemon_runs SET last_alive_ts = ?1 WHERE id = ?2",
        params![now, run_id],
    )?;
    Ok(())
}

pub fn finish_run(conn: &Connection, run_id: i64, now: i64) -> rusqlite::Result<()> {
    let tx = conn.unchecked_transaction()?;
    tx.execute(
        "UPDATE daemon_runs SET end_ts = ?1, last_alive_ts = ?1 WHERE id = ?2",
        params![now, run_id],
    )?;
    tx.execute(
        "UPDATE window_spans SET end_ts = MAX(start_ts, ?1) WHERE end_ts IS NULL",
        params![now],
    )?;
    tx.execute(
        "UPDATE idle_spans SET end_ts = MAX(start_ts, ?1) WHERE end_ts IS NULL",
        params![now],
    )?;
    tx.commit()
}

fn intern_path(conn: &Connection, path: &std::path::Path) -> rusqlite::Result<i64> {
    let e = encode_path(path);
    conn.execute(
        "INSERT OR IGNORE INTO paths(path, name, raw) VALUES (?1, ?2, ?3)",
        params![e.text, e.name, e.raw],
    )?;
    conn.query_row(
        "SELECT id FROM paths WHERE path = ?1 AND raw = ?2",
        params![e.text, e.raw],
        |r| r.get(0),
    )
}

fn insert_file(conn: &Connection, e: &FileEvent) -> rusqlite::Result<()> {
    let path_id = intern_path(conn, &e.path)?;
    let old_id = match &e.old_path {
        Some(p) => Some(intern_path(conn, p)?),
        None => None,
    };
    conn.execute(
        "INSERT INTO file_events(ts, op, path_id, old_path_id, is_dir, count) VALUES (?1,?2,?3,?4,?5,?6)",
        params![e.ts, e.op.as_str(), path_id, old_id, e.is_dir as i64, e.count],
    )?;
    Ok(())
}

fn insert_system(conn: &Connection, e: &SystemEvent) -> rusqlite::Result<()> {
    if matches!(
        e.kind,
        crate::events::SystemKind::Boot | crate::events::SystemKind::Login
    ) && e.detail.is_some()
    {
        conn.execute(
            "INSERT INTO system_events(ts, kind, detail)
             SELECT ?1, ?2, ?3 WHERE NOT EXISTS (
                 SELECT 1 FROM system_events WHERE kind=?2 AND detail=?3
             )",
            params![e.ts, e.kind.as_str(), e.detail],
        )?;
        return Ok(());
    }
    conn.execute(
        "INSERT INTO system_events(ts, kind, detail) VALUES (?1, ?2, ?3)",
        params![e.ts, e.kind.as_str(), e.detail],
    )?;
    Ok(())
}

fn intern_app(conn: &Connection, app: &AppIdentity) -> rusqlite::Result<i64> {
    conn.execute(
        "INSERT OR IGNORE INTO apps(name, wm_class, exe) VALUES (?1, ?2, ?3)",
        params![app.name, app.class, app.exe],
    )?;
    conn.query_row(
        "SELECT id FROM apps WHERE wm_class=?1 AND exe=?2",
        params![app.class, app.exe],
        |row| row.get(0),
    )
}

pub fn write_batch(conn: &Connection, events: &[Event]) -> rusqlite::Result<()> {
    let tx = conn.unchecked_transaction()?;
    for ev in events {
        match ev {
            Event::File(f) => insert_file(&tx, f)?,
            Event::System(s) => insert_system(&tx, s)?,
            Event::Window {
                start,
                end,
                app,
                title,
                pid,
            } => {
                let app = intern_app(&tx, app)?;
                tx.execute("INSERT INTO window_spans(start_ts, end_ts, app_id, title, pid) VALUES (?1,?2,?3,?4,?5)", params![start, end, app, title, pid])?;
            }
            Event::Idle {
                start,
                minimum_window_ms,
            } => {
                // The idle threshold is crossed after the last input. Focus may
                // already have changed (e.g. a program opened a dialog) since then.
                tx.execute("DELETE FROM window_spans WHERE end_ts > ?1 AND (start_ts >= ?1 OR ?1 - start_ts < ?2)", params![start, minimum_window_ms])?;
                tx.execute(
                    "UPDATE window_spans SET end_ts=?1 WHERE start_ts < ?1 AND end_ts > ?1",
                    [start],
                )?;
                tx.execute(
                    "INSERT INTO idle_spans(start_ts, end_ts) VALUES (?1,NULL)",
                    [start],
                )?;
            }
            Event::CloseWindow { start, end, keep } => {
                if *keep {
                    tx.execute(
                        "UPDATE window_spans SET end_ts=?2 WHERE start_ts=?1 AND end_ts IS NULL",
                        params![start, end],
                    )?;
                } else {
                    tx.execute(
                        "DELETE FROM window_spans WHERE start_ts=?1 AND end_ts IS NULL",
                        [start],
                    )?;
                }
            }
            Event::CloseIdle { start, end } => {
                tx.execute("UPDATE idle_spans SET end_ts=MAX(start_ts, ?2) WHERE start_ts=?1 AND end_ts IS NULL", params![start, end])?;
            }
            Event::App { ts, app, started } => {
                let app = intern_app(&tx, app)?;
                tx.execute(
                    "INSERT INTO app_events(ts, app_id, kind) VALUES (?1,?2,?3)",
                    params![ts, app, if *started { "start" } else { "stop" }],
                )?;
            }
            Event::Trashed(f) => {
                insert_file(&tx, f)?;
                if let (Some(original), Some((dir, name))) = (&f.old_path, trash_key(&f.path)) {
                    let id = intern_path(&tx, original)?;
                    tx.execute("INSERT INTO trash_map(ts, trash_dir, trash_name, orig_path_id) VALUES (?1, ?2, ?3, ?4)", params![f.ts, dir, name, id])?;
                }
            }
            Event::TrashRestored(f) => {
                if let Some((dir, name)) = f.old_path.as_deref().and_then(trash_key) {
                    let removed = tx.execute(
                        "DELETE FROM trash_map WHERE trash_dir = ?1 AND trash_name = ?2",
                        params![dir, name],
                    )?;
                    if removed != 0 {
                        insert_file(&tx, f)?;
                    } else {
                        insert_file(
                            &tx,
                            &FileEvent {
                                op: crate::events::FileOp::MoveIn,
                                old_path: None,
                                ..f.clone()
                            },
                        )?;
                    }
                }
            }
            Event::TrashPurged { entry, ts, is_dir } => {
                if let Some((dir, name)) = trash_key(entry) {
                    tx.execute(
                        "INSERT INTO file_events(ts, op, path_id, is_dir)
                         SELECT ?1, 'delete', orig_path_id, ?2 FROM trash_map
                         WHERE trash_dir = ?3 AND trash_name = ?4 ORDER BY ts DESC, id DESC LIMIT 1",
                        params![ts, is_dir, dir, name],
                    )?;
                    tx.execute(
                        "DELETE FROM trash_map WHERE trash_dir = ?1 AND trash_name = ?2",
                        params![dir, name],
                    )?;
                }
            }
        }
    }
    tx.commit()
}

fn trash_key(path: &std::path::Path) -> Option<(&[u8], &[u8])> {
    use std::os::unix::ffi::OsStrExt;
    Some((
        path.parent()?.as_os_str().as_bytes(),
        path.file_name()?.as_bytes(),
    ))
}

pub fn history_floor(conn: &Connection) -> rusqlite::Result<i64> {
    conn.query_row(
        "SELECT CAST(value AS INTEGER) FROM meta WHERE key='history_floor'",
        [],
        |row| row.get(0),
    )
    .optional()
    .map(|value| value.unwrap_or(0))
}

pub fn wipe(conn: &Connection, keep_run_id: i64) -> rusqlite::Result<i64> {
    let tx = conn.unchecked_transaction()?;
    for table in [
        "file_events",
        "trash_map",
        "paths",
        "window_spans",
        "app_events",
        "apps",
        "idle_spans",
        "system_events",
    ] {
        tx.execute(&format!("DELETE FROM {table}"), [])?;
    }
    tx.execute(
        "DELETE FROM daemon_runs WHERE id != ?1",
        params![keep_run_id],
    )?;
    let floor = crate::db::now_ms();
    tx.execute(
        "INSERT OR REPLACE INTO meta(key, value) VALUES ('history_floor', ?1)",
        [floor],
    )?;
    tx.commit()?;
    Ok(floor)
}

pub fn count_since(conn: &Connection, since_ms: i64) -> rusqlite::Result<u64> {
    let mut total = 0i64;
    for sql in [
        "SELECT count(*) FROM file_events WHERE ts >= ?1",
        "SELECT count(*) FROM window_spans WHERE start_ts >= ?1",
        "SELECT count(*) FROM app_events WHERE ts >= ?1",
        "SELECT count(*) FROM idle_spans WHERE start_ts >= ?1",
        "SELECT count(*) FROM system_events WHERE ts >= ?1 AND kind != 'gap'",
    ] {
        total += conn.query_row(sql, params![since_ms], |r| r.get::<_, i64>(0))?;
    }
    Ok(total.max(0) as u64)
}

/// Count visible journal records, including gaps, but not supporting metadata.
pub fn history_count(conn: &Connection) -> rusqlite::Result<u64> {
    conn.query_row(
        "SELECT (SELECT count(*) FROM file_events) + (SELECT count(*) FROM window_spans)
              + (SELECT count(*) FROM app_events) + (SELECT count(*) FROM idle_spans)
              + (SELECT count(*) FROM system_events)",
        [],
        |row| row.get::<_, i64>(0).map(|count| count as u64),
    )
}

#[cfg(test)]
mod tests;
