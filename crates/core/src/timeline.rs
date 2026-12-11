use rusqlite::{params, Connection};

pub const BINS: usize = 60;
pub const ROW_LIMIT: usize = 500;

#[derive(Clone, Debug)]
pub struct Range {
    pub from: i64,
    pub until: i64,
    pub kind: Kind,
    pub folder: String,
    pub app: String,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    All,
    Files,
    Windows,
    FileOperation(&'static str),
}

impl Range {
    pub fn bin_ms(&self) -> i64 {
        ((self.until - self.from).max(1) + BINS as i64 - 1) / BINS as i64
    }
}

#[derive(Debug)]
pub struct Row {
    pub ts: i64,
    pub end: Option<i64>,
    pub window: bool,
    pub operation: String,
    pub name: String,
    pub detail: Option<String>,
    pub count: Option<i64>,
}

pub struct Snapshot {
    pub range: Range,
    pub files: [i64; BINS],
    pub windows: [i64; BINS],
    pub rows: Vec<Row>,
}

const FILES: &str = "FROM file_events e JOIN paths p ON p.id=e.path_id
    LEFT JOIN paths old ON old.id=e.old_path_id
    WHERE e.ts>=?1 AND e.ts<?2 AND (?3='' OR e.op=?3
         OR (?3='move_in' AND e.op='moved_to') OR (?3='move_out' AND e.op='moved_from'))
    AND (?4='' OR p.path=rtrim(?4,'/') OR old.path=rtrim(?4,'/')
         OR substr(p.path,1,length(?4))=?4 OR substr(old.path,1,length(?4))=?4)";
const WINDOWS: &str = "FROM window_spans w JOIN apps a ON a.id=w.app_id
    WHERE w.start_ts<?2 AND COALESCE(w.end_ts,?4)>?1 AND w.start_ts<?4
    AND (?3='' OR instr(lower(a.name),lower(?3))>0)";

pub fn load(conn: &Connection, range: Range, now: i64) -> rusqlite::Result<Snapshot> {
    let tx = conn.unchecked_transaction()?;
    let mut files = [0; BINS];
    let mut windows = [0; BINS];
    let mut rows = Vec::new();
    let bin_ms = range.bin_ms();
    if range.kind != Kind::Windows && range.app.is_empty() {
        let operation = match range.kind {
            Kind::FileOperation(op) => op,
            _ => "",
        };
        let folder = if range.folder.is_empty() {
            String::new()
        } else {
            format!("{}/", range.folder.trim_end_matches('/'))
        };
        let mut statement = tx.prepare(&format!(
            "SELECT (e.ts-?1)/?5, SUM(COALESCE(e.count,1)) {FILES} GROUP BY 1"
        ))?;
        let mut bins =
            statement.query(params![range.from, range.until, operation, folder, bin_ms])?;
        while let Some(bin) = bins.next()? {
            let index: usize = bin.get::<_, i64>(0)? as usize;
            if let Some(count) = files.get_mut(index) {
                *count = bin.get(1)?;
            }
        }
        let mut statement = tx.prepare(&format!(
            "SELECT e.ts,e.op,p.path,old.path,e.count
            {FILES} ORDER BY e.ts DESC,e.id DESC LIMIT ?5"
        ))?;
        for row in statement.query_map(
            params![
                range.from,
                range.until,
                operation,
                folder,
                ROW_LIMIT as i64 + 1
            ],
            |row| {
                Ok(Row {
                    ts: row.get(0)?,
                    end: None,
                    window: false,
                    operation: row.get(1)?,
                    name: row.get(2)?,
                    detail: row.get(3)?,
                    count: row.get(4)?,
                })
            },
        )? {
            rows.push(row?);
        }
    }
    if matches!(range.kind, Kind::All | Kind::Windows) && range.folder.is_empty() {
        let mut statement = tx.prepare(&format!(
            "SELECT w.start_ts,COALESCE(w.end_ts,?4) {WINDOWS}"
        ))?;
        let mut spans = statement.query(params![range.from, range.until, range.app, now])?;
        let mut differences = [0; BINS + 1];
        while let Some(span) = spans.next()? {
            let start = span.get::<_, i64>(0)?.max(range.from);
            let end = span.get::<_, i64>(1)?.min(range.until);
            if start < end {
                let first = ((start - range.from) / bin_ms) as usize;
                let last = ((end - 1 - range.from) / bin_ms) as usize;
                differences[first] += 1;
                differences[last + 1] -= 1;
            }
        }
        let mut current = 0;
        for (bin, difference) in windows.iter_mut().zip(differences) {
            current += difference;
            *bin = current;
        }
        let mut statement = tx.prepare(&format!(
            "SELECT w.start_ts,w.end_ts,a.name,w.title
            {WINDOWS} ORDER BY w.start_ts DESC,w.id DESC LIMIT ?5"
        ))?;
        for row in statement.query_map(
            params![
                range.from,
                range.until,
                range.app,
                now,
                ROW_LIMIT as i64 + 1
            ],
            |row| {
                Ok(Row {
                    ts: row.get(0)?,
                    end: row.get(1)?,
                    window: true,
                    operation: String::new(),
                    name: row.get(2)?,
                    detail: row.get(3)?,
                    count: None,
                })
            },
        )? {
            rows.push(row?);
        }
    }
    rows.sort_by_key(|row| std::cmp::Reverse(row.ts));
    rows.truncate(ROW_LIMIT + 1);
    Ok(Snapshot {
        range,
        files,
        windows,
        rows,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn groups_bulk_counts_and_filters_paths_and_overlapping_windows() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::open_rw(&dir.path().join("journal.db")).unwrap();
        db.execute_batch(
            "INSERT INTO paths(id,path,name) VALUES
          (1,'/work/item','item'),(2,'/work-copy/item','item');
          INSERT INTO file_events(ts,op,path_id,old_path_id,count) VALUES
          (1000,'bulk',1,NULL,20),(1500,'move',2,1,NULL),
          (2000,'create',2,NULL,NULL),(61000,'delete',1,NULL,NULL);
          INSERT INTO apps(id,name) VALUES (1,'Editor'),(2,'Browser');
          INSERT INTO window_spans(start_ts,end_ts,app_id) VALUES
          (900,3000,1),(1500,NULL,2);",
        )
        .unwrap();
        let range = Range {
            from: 1000,
            until: 61000,
            kind: Kind::All,
            folder: "/work".into(),
            app: String::new(),
        };
        let view = load(&db, range.clone(), 4500).unwrap();
        assert_eq!(view.files[0], 21);
        assert_eq!(view.files.into_iter().sum::<i64>(), 21);
        assert_eq!(view.rows.len(), 2);
        assert_eq!(view.rows[0].detail.as_deref(), Some("/work/item"));
        let view = load(
            &db,
            Range {
                folder: String::new(),
                app: "edit".into(),
                ..range
            },
            4500,
        )
        .unwrap();
        assert_eq!(view.rows.len(), 1);
        assert_eq!(view.rows[0].ts, 900);
        assert_eq!(&view.windows[..3], &[1, 1, 0]);
    }
}
