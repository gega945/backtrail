//! Reproducible synthetic journal used by the Block 4 query benchmarks.
use std::time::Instant;

use backtrail_core::{db, search, timeline};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("benchmark.db");
    let conn = db::open_rw(&path)?;
    conn.execute_batch(
        "BEGIN;
         WITH RECURSIVE ids(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM ids WHERE n<100000)
         INSERT INTO paths(id,path,name)
         SELECT n,printf('/synthetic/projects/%d/document-%06d.txt', n%100,n),
                  printf('document-%06d.txt',n) FROM ids;
         WITH RECURSIVE days(n) AS (VALUES(0) UNION ALL SELECT n+1 FROM days WHERE n<9)
         INSERT INTO file_events(ts,op,path_id)
         SELECT days.n*86400000+p.id*800,CASE WHEN days.n=0 THEN 'create' ELSE 'modify' END,p.id
           FROM days CROSS JOIN paths p;
         COMMIT;",
    )?;
    drop(conn);
    let conn = db::open_readonly(&path)?.unwrap();
    for term in ["document-012345.txt", "document-0123", "document"] {
        measure(&format!("Search {term:?}"), || {
            let rows = search::find(&conn, term)?;
            assert!(!rows.is_empty());
            Ok(())
        })?;
    }
    measure("Timeline", || {
        let data = timeline::load(
            &conn,
            timeline::Range {
                from: 0,
                until: 86_400_000,
                kind: timeline::Kind::All,
                folder: String::new(),
                app: String::new(),
            },
            86_400_000,
        )?;
        assert_eq!(data.files.iter().sum::<i64>(), 100_000);
        Ok(())
    })?;
    Ok(())
}

fn measure(label: &str, mut run: impl FnMut() -> rusqlite::Result<()>) -> rusqlite::Result<()> {
    let mut samples = Vec::new();
    for _ in 0..5 {
        let started = Instant::now();
        run()?;
        samples.push(started.elapsed());
    }
    let first = samples[0];
    samples.sort_unstable();
    println!(
        "{label}: first {first:.2?}, median {:.2?}, worst {:.2?}",
        samples[2], samples[4]
    );
    Ok(())
}
