use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use backtrail_core::config::Config;
use backtrail_core::db::now_ms;
use backtrail_core::events::Event;
use backtrail_core::store;
use rusqlite::Connection;

pub const CHANNEL_CAPACITY: usize = 20_000;
const MAX_BUFFERED: usize = 200_000;

pub enum Msg {
    Event(Event),
    Configure(WriterSettings),
    Wipe(SyncSender<Result<i64, String>>),
    Stop,
}

pub struct WriterSettings {
    pub batch: Duration,
    pub batch_max_events: usize,
    pub heartbeat: Duration,
}

impl WriterSettings {
    pub fn from_config(config: &Config) -> Self {
        Self {
            batch: Duration::from_secs(config.tuning.batch_secs.clamp(1, 5)),
            batch_max_events: config.tuning.batch_max_events.clamp(1, MAX_BUFFERED),
            heartbeat: Duration::from_secs(backtrail_core::consts::HEARTBEAT_SECS),
        }
    }
}

pub type LastError = Arc<Mutex<Option<String>>>;

fn set_error(last: &LastError, text: String) {
    if let Ok(mut g) = last.lock() {
        *g = Some(text);
    }
}

pub fn run(
    conn: Connection,
    run_id: i64,
    rx: Receiver<Msg>,
    mut settings: WriterSettings,
    last_error: LastError,
) {
    let mut buf: Vec<Event> = Vec::new();
    let mut flush_deadline: Option<Instant> = None;
    let mut next_heartbeat = Instant::now() + settings.heartbeat;
    let mut stopping = false;

    while !stopping {
        let now = Instant::now();
        let wake = match flush_deadline {
            Some(d) => d.min(next_heartbeat),
            None => next_heartbeat,
        };
        let timeout = wake.saturating_duration_since(now);

        match rx.recv_timeout(timeout) {
            Ok(Msg::Event(e)) => {
                buf.push(e);
                let event_ts = match buf.last().unwrap() {
                    Event::File(event) | Event::Trashed(event) | Event::TrashRestored(event) => {
                        event.ts
                    }
                    Event::System(event) => event.ts,
                    Event::Window { start, end, .. } => end.unwrap_or(*start),
                    Event::Idle { start, .. } => *start,
                    Event::CloseWindow { end, .. } | Event::CloseIdle { end, .. } => *end,
                    Event::App { ts, .. } => *ts,
                    Event::TrashPurged { ts, .. } => *ts,
                };
                let remaining_ms = 5_000_i64
                    .saturating_sub(now_ms().saturating_sub(event_ts))
                    .clamp(0, 5_000);
                let due = Instant::now()
                    + settings
                        .batch
                        .min(Duration::from_millis(remaining_ms as u64));
                flush_deadline = Some(flush_deadline.map_or(due, |existing| existing.min(due)));
                if buf.len() >= settings.batch_max_events {
                    flush(&conn, &mut buf, &last_error);
                    flush_deadline = None;
                }
            }
            Ok(Msg::Configure(updated)) => {
                settings = updated;
                if let Some(due) = &mut flush_deadline {
                    *due = if buf.len() >= settings.batch_max_events {
                        Instant::now()
                    } else {
                        (*due).min(Instant::now() + settings.batch)
                    };
                }
            }
            Ok(Msg::Wipe(reply)) => {
                let res = store::wipe(&conn, run_id).map_err(|e| e.to_string());
                if let Err(e) = &res {
                    tracing::error!("wipe failed: {e}");
                    set_error(&last_error, format!("wipe failed: {e}"));
                } else {
                    buf.clear();
                    flush_deadline = None;
                    tracing::info!("history wiped");
                    if let Err(e) = conn.execute_batch("VACUUM; PRAGMA wal_checkpoint(TRUNCATE);") {
                        tracing::warn!("history wiped, but database compaction failed: {e}");
                        set_error(
                            &last_error,
                            format!("history wiped, but database compaction failed: {e}"),
                        );
                    }
                }
                let _ = reply.send(res);
            }
            Ok(Msg::Stop) | Err(RecvTimeoutError::Disconnected) => stopping = true,
            Err(RecvTimeoutError::Timeout) => {}
        }

        if flush_deadline.is_some_and(|d| Instant::now() >= d) {
            flush(&conn, &mut buf, &last_error);
            flush_deadline = None;
        }
        if Instant::now() >= next_heartbeat {
            if let Err(e) = store::heartbeat(&conn, run_id, now_ms()) {
                tracing::error!("heartbeat failed: {e}");
                set_error(&last_error, format!("heartbeat failed: {e}"));
            }
            next_heartbeat = Instant::now() + settings.heartbeat;
        }
        if !buf.is_empty() && flush_deadline.is_none() {
            flush_deadline = Some(Instant::now() + settings.batch);
        }
    }

    while let Ok(Msg::Event(e)) = rx.try_recv() {
        buf.push(e);
    }
    flush(&conn, &mut buf, &last_error);
    if let Err(e) = store::finish_run(&conn, run_id, now_ms()) {
        tracing::error!("closing run failed: {e}");
    }
}

fn flush(conn: &Connection, buf: &mut Vec<Event>, last_error: &LastError) {
    if buf.is_empty() {
        return;
    }
    match store::write_batch(conn, buf) {
        Ok(()) => {
            tracing::debug!(count = buf.len(), "batch written");
            buf.clear();
        }
        Err(e) => {
            tracing::error!(count = buf.len(), "batch write failed: {e}");
            set_error(last_error, format!("database write failed: {e}"));
            if buf.len() > MAX_BUFFERED {
                let drop_n = buf.len() - MAX_BUFFERED;
                buf.drain(..drop_n);
                tracing::error!(
                    dropped = drop_n,
                    "write buffer overflow, oldest events dropped"
                );
            }
        }
    }
}
