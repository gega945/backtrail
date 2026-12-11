//! Read-only queries for the file search screen.

use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt;
use std::path::{Path, PathBuf};

use rusqlite::{params, Connection, OptionalExtension};

use crate::events::encode_path;

pub const RESULT_LIMIT: usize = 200;
const HISTORY_LIMIT: usize = 500;

#[derive(Debug)]
pub struct Hit {
    pub path: PathBuf,
    pub event_id: i64,
}

#[derive(Debug)]
pub struct Entry {
    pub id: i64,
    pub ts: i64,
    pub op: String,
    pub path: PathBuf,
    pub old_path: Option<PathBuf>,
    pub is_dir: bool,
}

#[derive(Debug)]
pub struct History {
    pub entries: Vec<Entry>,
    pub truncated: bool,
}

fn decode(text: String, raw: Vec<u8>) -> PathBuf {
    if raw.is_empty() {
        text.into()
    } else {
        OsString::from_vec(raw).into()
    }
}

pub fn recent(conn: &Connection) -> rusqlite::Result<Vec<Hit>> {
    conn.prepare(
        "SELECT p.path,p.raw,e.id FROM file_events e JOIN paths p ON p.id=e.path_id
                  WHERE e.op<>'bulk' ORDER BY e.ts DESC,e.id DESC LIMIT 30",
    )?
    .query_map([], |row| {
        Ok(Hit {
            path: decode(row.get(0)?, row.get(1)?),
            event_id: row.get(2)?,
        })
    })?
    .collect()
}

pub fn find(conn: &Connection, needle: &str) -> rusqlite::Result<Vec<Hit>> {
    let needle = needle.trim();
    if needle.is_empty() {
        return Ok(Vec::new());
    }
    let (source, condition, parameter) = if needle.chars().count() >= 3 && !needle.contains('\0') {
        (
            "paths_fts JOIN paths p ON p.id=paths_fts.rowid",
            "paths_fts MATCH ?2",
            format!("\"{}\"", needle.replace('"', "\"\"")),
        )
    } else {
        ("paths p", "instr(p.path, ?2) > 0", needle.to_owned())
    };
    // Index lookups on both sides also find paths mentioned only as move sources.
    let sql = format!(
        "SELECT p.path, p.raw, e.id FROM {source}
      JOIN file_events e ON e.id=(
        SELECT id FROM (
          SELECT id, ts FROM file_events WHERE path_id=p.id AND op<>'bulk'
          UNION ALL
          SELECT id, ts FROM file_events WHERE old_path_id=p.id
        ) ORDER BY ts DESC, id DESC LIMIT 1
      ) WHERE {condition}
      ORDER BY instr(lower(p.name), lower(?1))=0, e.ts DESC, e.id DESC LIMIT ?3"
    );
    conn.prepare(&sql)?
        .query_map(params![needle, parameter, RESULT_LIMIT as i64 + 1], |row| {
            Ok(Hit {
                path: decode(row.get(0)?, row.get(1)?),
                event_id: row.get(2)?,
            })
        })?
        .collect()
}

const ENTRY_SELECT: &str = "SELECT e.id,e.ts,e.op,p.path,p.raw,o.path,o.raw,e.is_dir
    FROM file_events e JOIN paths p ON p.id=e.path_id LEFT JOIN paths o ON o.id=e.old_path_id";

fn entry(row: &rusqlite::Row<'_>) -> rusqlite::Result<Entry> {
    Ok(Entry {
        id: row.get(0)?,
        ts: row.get(1)?,
        op: row.get(2)?,
        path: decode(row.get(3)?, row.get(4)?),
        old_path: match row.get(5)? {
            Some(text) => Some(decode(text, row.get(6)?)),
            None => None,
        },
        is_dir: row.get(7)?,
    })
}

fn outgoing(op: &str) -> bool {
    matches!(op, "delete" | "trash" | "move_out" | "moved_from")
}

fn incoming(op: &str) -> bool {
    matches!(op, "create" | "move_in" | "moved_to")
}

impl Entry {
    pub fn last_known_path(&self) -> &Path {
        if self.op == "trash" {
            self.old_path.as_deref().unwrap_or(&self.path)
        } else {
            &self.path
        }
    }
}

/// Walk in chronological order (the writer may store a delayed create after a move).
/// A parent directory move changes the tracked path without interning every child.
pub fn history(conn: &Connection, event_id: i64) -> rusqlite::Result<Option<History>> {
    let tx = conn.unchecked_transaction()?;
    let Some(seed) = tx
        .query_row(&format!("{ENTRY_SELECT} WHERE e.id=?1"), [event_id], entry)
        .optional()?
    else {
        return Ok(None);
    };
    let (mut before, cut_before) = walk(&tx, &seed, false)?;
    let (after, cut_after) = walk(&tx, &seed, true)?;
    before.reverse();
    before.push(seed);
    before.extend(after);
    Ok(Some(History {
        entries: before,
        truncated: cut_before || cut_after,
    }))
}

fn walk(conn: &Connection, seed: &Entry, forward: bool) -> rusqlite::Result<(Vec<Entry>, bool)> {
    let mut entries = Vec::new();
    let mut current = seed;
    let (compare, order) = if forward { (">", "ASC") } else { ("<", "DESC") };
    let sql = format!("{ENTRY_SELECT}
        WHERE (e.ts,e.id) {compare} (?3,?4)
          AND e.id IN (
            SELECT path_event.id FROM file_events path_event WHERE path_event.path_id=(SELECT id FROM paths WHERE path=?1 AND raw=?2)
            UNION ALL
            SELECT old_event.id FROM file_events old_event WHERE old_event.old_path_id=(SELECT id FROM paths WHERE path=?1 AND raw=?2)
          )
          AND ((?5=0 AND e.op<>'bulk') OR (e.is_dir=1 AND e.op IN ('move','delete','trash','move_out','moved_from','create','move_in','moved_to')))
        ORDER BY e.ts {order}, e.id {order} LIMIT 1");
    let mut statement = conn.prepare(&sql)?;
    let mut cursor = (current.ts, current.id);
    while entries.len() < HISTORY_LIMIT {
        if if forward {
            outgoing(&current.op)
        } else {
            incoming(&current.op)
        } {
            return Ok((entries, false));
        }
        let path = if forward {
            &current.path
        } else {
            current.old_path.as_ref().unwrap_or(&current.path)
        };
        let mut nearest: Option<(Entry, PathBuf)> = None;
        for (depth, parent) in path.ancestors().enumerate() {
            let encoded = encode_path(parent);
            let candidate = statement
                .query_row(
                    params![encoded.text, encoded.raw, cursor.0, cursor.1, depth != 0],
                    entry,
                )
                .optional()?;
            if let Some(candidate) = candidate {
                let key = (candidate.ts, candidate.id);
                if nearest
                    .as_ref()
                    .is_none_or(|(previous, _)| (key < (previous.ts, previous.id)) == forward)
                {
                    nearest = Some((candidate, parent.to_owned()));
                }
            }
        }
        let Some((mut next, matched)) = nearest else {
            return Ok((entries, false));
        };
        cursor = (next.ts, next.id);
        let at_source = next.old_path.as_ref() == Some(&matched);
        // An unrelated arrival/replacement at this path starts a new lifetime;
        // a prior departure is likewise not part of the current lifetime.
        if if forward {
            incoming(&next.op) || (next.op == "move" && !at_source)
        } else {
            outgoing(&next.op) || (next.op == "move" && at_source)
        } {
            return Ok((entries, false));
        }
        if path != &matched {
            let suffix = path.strip_prefix(&matched).expect("matched ancestor");
            next.path = next.path.join(suffix);
            next.old_path = next.old_path.map(|old| old.join(suffix));
            next.is_dir = seed.is_dir;
        }
        entries.push(next);
        current = entries.last().unwrap();
    }
    Ok((entries, true))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::{Event, FileEvent, FileOp};

    #[test]
    fn finds_old_name_and_follows_parent_rename_through_deletion() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::open_rw(&dir.path().join("test.db")).unwrap();
        let event = |ts, op, path: &str, old: Option<&str>, is_dir| {
            Event::File(FileEvent {
                ts,
                op,
                path: path.into(),
                old_path: old.map(PathBuf::from),
                is_dir,
                count: None,
            })
        };
        crate::store::write_batch(
            &db,
            &[
                event(
                    20,
                    FileOp::Move,
                    "/watch/first/current.txt",
                    Some("/watch/first/исходное.txt"),
                    false,
                ),
                event(30, FileOp::Move, "/watch/final", Some("/watch/first"), true),
                event(40, FileOp::Delete, "/watch/final/current.txt", None, false),
                // Creates can be stored after direct move events due to batching.
                event(10, FileOp::Create, "/watch/first/исходное.txt", None, false),
                event(50, FileOp::Create, "/watch/final/current.txt", None, false),
            ],
        )
        .unwrap();
        let hits = find(&db, "ИСХОДНОЕ").unwrap();
        assert_eq!(hits.len(), 1);
        let chain = history(&db, hits[0].event_id).unwrap().unwrap();
        assert_eq!(
            chain
                .entries
                .iter()
                .map(|e| e.op.as_str())
                .collect::<Vec<_>>(),
            ["create", "move", "move", "delete"]
        );
        assert_eq!(chain.entries[2].path, Path::new("/watch/final/current.txt"));
        assert_eq!(history(&db, 3).unwrap().unwrap().entries.len(), 4);
        assert_eq!(history(&db, 5).unwrap().unwrap().entries.len(), 1);
        assert!(!chain.truncated);
        assert_eq!(find(&db, "\" OR *").unwrap().len(), 0);
    }
}
