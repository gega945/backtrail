//! Read-only queries for the file search screen.

use std::collections::HashSet;
use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt;
use std::path::{Path, PathBuf};

use rusqlite::{params, Connection, OptionalExtension};

use crate::events::encode_path;

pub const RESULT_LIMIT: usize = 200;
const HISTORY_LIMIT: usize = 500;
const RECENT_LIMIT: usize = 30;
pub const DELETION_PAGE_SIZE: usize = 200;

#[derive(Debug)]
pub struct Hit {
    pub path: PathBuf,
    pub event_id: i64,
    pub last_operation: String,
}

#[derive(Debug)]
pub struct Entry {
    pub id: i64,
    pub ts: i64,
    pub op: String,
    pub path: PathBuf,
    pub old_path: Option<PathBuf>,
    pub is_dir: bool,
    inherited: bool,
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

/// List removal events, including moves to trash. The cursor excludes its own row.
pub fn deletions(conn: &Connection, before: Option<(i64, i64)>) -> rusqlite::Result<Vec<Entry>> {
    let (ts, id) = before.unwrap_or((i64::MAX, i64::MAX));
    conn.prepare(&format!(
        "{ENTRY_SELECT} WHERE (e.ts,e.id)<(?1,?2) AND e.op IN ('delete','trash')
         ORDER BY e.ts DESC,e.id DESC LIMIT ?3"
    ))?
    .query_map(params![ts, id, DELETION_PAGE_SIZE as i64 + 1], entry)?
    .collect()
}

pub fn recent(conn: &Connection) -> rusqlite::Result<Vec<Hit>> {
    let tx = conn.unchecked_transaction()?;
    let mut statement = tx.prepare(&format!(
        "{ENTRY_SELECT}
        WHERE e.op<>'bulk' ORDER BY e.ts DESC,e.id DESC LIMIT 600"
    ))?;
    let seeds = statement.query_map([], entry)?;
    group_hits(&tx, seeds, RECENT_LIMIT)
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
        (
            "paths p",
            "instr(backtrail_lower(p.path), ?2) > 0",
            needle.to_lowercase(),
        )
    };
    // Include earlier departures so a recreated file does not hide its predecessor.
    // A move can match both paths; count it once against the seed budget and
    // keep the stronger rank if only one of the paths matches by filename.
    let sql = format!(
        "WITH matching_paths AS MATERIALIZED (
          SELECT p.id, instr(backtrail_lower(p.name), ?1)=0 AS folder_only
          FROM {source} WHERE {condition}
         ), seeds AS MATERIALIZED (
           SELECT e.id,e.ts,MIN(p.folder_only) AS folder_only FROM matching_paths p
           JOIN file_events e ON e.id IN (
             SELECT id FROM (
               SELECT id FROM (
                 SELECT id, ts FROM file_events WHERE path_id=p.id AND op<>'bulk'
                 UNION ALL
                 SELECT id, ts FROM file_events WHERE old_path_id=p.id
               ) ORDER BY ts DESC, id DESC LIMIT 1
             )
             UNION ALL
             SELECT id FROM file_events WHERE path_id=p.id AND op IN ('delete','move_out','moved_from')
             UNION ALL
             SELECT id FROM file_events WHERE old_path_id=p.id AND op IN ('move','trash')
           ) GROUP BY e.id ORDER BY folder_only, e.ts DESC, e.id DESC LIMIT ?3
        ) SELECT e.id,e.ts,e.op,target.path,target.raw,old.path,old.raw,e.is_dir FROM seeds
          JOIN file_events e ON e.id=seeds.id
          JOIN paths target ON target.id=e.path_id LEFT JOIN paths old ON old.id=e.old_path_id
          ORDER BY seeds.folder_only, seeds.ts DESC, seeds.id DESC"
    );
    conn.create_scalar_function(
        "backtrail_lower",
        1,
        rusqlite::functions::FunctionFlags::SQLITE_UTF8
            | rusqlite::functions::FunctionFlags::SQLITE_DETERMINISTIC,
        |ctx| Ok(ctx.get::<String>(0)?.to_lowercase()),
    )?;
    let tx = conn.unchecked_transaction()?;
    let mut statement = tx.prepare(&sql)?;
    let seeds = statement.query_map(
        params![needle.to_lowercase(), parameter, RESULT_LIMIT as i64 * 3],
        entry,
    )?;
    group_hits(&tx, seeds, RESULT_LIMIT + 1)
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
        inherited: false,
    })
}

fn group_hits(
    conn: &Connection,
    seeds: impl Iterator<Item = rusqlite::Result<Entry>>,
    limit: usize,
) -> rusqlite::Result<Vec<Hit>> {
    let mut seen_events = HashSet::new();
    let mut shown = HashSet::new();
    let mut hits = Vec::new();
    for seed in seeds {
        let seed = seed?;
        if !seen_events.insert(seed.id) {
            continue;
        }
        let (earlier, _) = walk(conn, &seed, false)?;
        let (later, _) = walk(conn, &seed, true)?;
        seen_events.extend(
            earlier
                .iter()
                .chain(&later)
                .filter(|event| !event.inherited)
                .map(|event| event.id),
        );
        let last = later.last().unwrap_or(&seed);
        let path = last.last_known_path().to_owned();
        if shown.insert((last.id, path.clone())) {
            hits.push(Hit {
                path,
                event_id: if last.inherited { seed.id } else { last.id },
                last_operation: last.op.clone(),
            });
        }
        if hits.len() == limit {
            break;
        }
    }
    Ok(hits)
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
    let mut statement = conn.prepare_cached(&sql)?;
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
            next.inherited = true;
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
    fn matching_both_sides_of_moves_does_not_consume_the_seed_budget_twice() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::open_rw(&dir.path().join("test.db")).unwrap();
        let mut events = Vec::new();
        for file in 0..=RESULT_LIMIT {
            for step in 0..2 {
                events.push(Event::File(FileEvent {
                    ts: (file * 2 + step) as i64,
                    op: FileOp::Move,
                    path: format!("/watch/report-{file}-{step}").into(),
                    old_path: Some(if step == 0 {
                        format!("/watch/report-{file}-source").into()
                    } else {
                        format!("/watch/report-{file}-0").into()
                    }),
                    is_dir: false,
                    count: None,
                }));
            }
        }
        crate::store::write_batch(&db, &events).unwrap();
        let hits = find(&db, "report").unwrap();
        assert_eq!(hits.len(), RESULT_LIMIT + 1);
        assert_eq!(hits.last().unwrap().path, Path::new("/watch/report-0-1"));
    }

    #[test]
    fn short_unicode_search_is_case_insensitive_and_prefers_names() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::open_rw(&dir.path().join("test.db")).unwrap();
        let event = |ts, path: &str| {
            Event::File(FileEvent {
                ts,
                op: FileOp::Create,
                path: path.into(),
                old_path: None,
                is_dir: false,
                count: None,
            })
        };
        crate::store::write_batch(
            &db,
            &[
                event(1, "/watch/Ёжик.txt"),
                event(2, "/watch/Ёжик/other.txt"),
            ],
        )
        .unwrap();
        for term in ["ёж", "ЁЖИК"] {
            let hits = find(&db, term).unwrap();
            assert_eq!(hits.len(), 2);
            assert_eq!(hits[0].path, Path::new("/watch/Ёжик.txt"));
        }
    }

    #[test]
    fn removal_log_uses_original_path_and_paginates_equal_timestamps() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::open_rw(&dir.path().join("test.db")).unwrap();
        let original = PathBuf::from("/watch/report.txt");
        let trash = PathBuf::from("/trash/files/report.txt.2");
        let event = |op, path, old_path| FileEvent {
            ts: 10,
            op,
            path,
            old_path,
            is_dir: false,
            count: None,
        };
        let mut events = vec![Event::Trashed(event(
            FileOp::Trash,
            trash,
            Some(original.clone()),
        ))];
        events.push(Event::File(event(FileOp::MoveOut, original.clone(), None)));
        events.extend(
            (0..DELETION_PAGE_SIZE)
                .map(|_| Event::File(event(FileOp::Delete, original.clone(), None))),
        );
        crate::store::write_batch(&db, &events).unwrap();

        let rows = deletions(&db, None).unwrap();
        assert_eq!(rows.len(), DELETION_PAGE_SIZE + 1);
        let last = &rows[DELETION_PAGE_SIZE - 1];
        let older = deletions(&db, Some((last.ts, last.id))).unwrap();
        assert_eq!(older.len(), 1);
        assert_eq!(older[0].op, "trash");
        assert_eq!(older[0].last_known_path(), original);
    }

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
        let hits = find(&db, "current.txt").unwrap();
        assert_eq!(
            hits.iter().map(|hit| hit.event_id).collect::<Vec<_>>(),
            [5, 3]
        );
    }

    #[test]
    fn recent_groups_edits_and_renames_but_keeps_recreated_files_separate() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::open_rw(&dir.path().join("test.db")).unwrap();
        let event = |ts, op, path: &str, old: Option<&str>| {
            Event::File(FileEvent {
                ts,
                op,
                path: path.into(),
                old_path: old.map(PathBuf::from),
                is_dir: false,
                count: None,
            })
        };
        crate::store::write_batch(
            &db,
            &[
                event(10, FileOp::Create, "/watch/old.txt", None),
                event(20, FileOp::Modify, "/watch/old.txt", None),
                event(30, FileOp::Move, "/watch/new.txt", Some("/watch/old.txt")),
                event(40, FileOp::Modify, "/watch/new.txt", None),
            ],
        )
        .unwrap();
        let hits = recent(&db).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].path, Path::new("/watch/new.txt"));
        assert_eq!(
            history(&db, hits[0].event_id)
                .unwrap()
                .unwrap()
                .entries
                .len(),
            4
        );
        crate::store::write_batch(
            &db,
            &[
                event(50, FileOp::Delete, "/watch/new.txt", None),
                event(60, FileOp::Create, "/watch/new.txt", None),
            ],
        )
        .unwrap();
        let hits = recent(&db).unwrap();
        assert_eq!(
            hits.iter().map(|hit| hit.event_id).collect::<Vec<_>>(),
            [6, 5]
        );
    }
}
