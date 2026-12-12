use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use backtrail_core::config::Config;
use backtrail_core::db;
use backtrail_core::features::Feature;
use backtrail_core::paths::Paths;
use backtrail_core::protocol::{send, ClientError, Request, Response, Status};

struct Env {
    _dir: tempfile::TempDir,
    root: PathBuf,
    paths: Paths,
}

impl Env {
    fn new() -> Env {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        let paths = Paths::under_root(&root);
        Env {
            _dir: dir,
            root,
            paths,
        }
    }

    fn spawn(&self) -> Child {
        Command::new(env!("CARGO_BIN_EXE_backtraild"))
            .env("HOME", &self.root)
            .env("XDG_CONFIG_HOME", self.root.join("config"))
            .env("XDG_DATA_HOME", self.root.join("data"))
            .env("XDG_STATE_HOME", self.root.join("state"))
            .env("XDG_RUNTIME_DIR", self.root.join("run"))
            .env("XDG_SESSION_TYPE", "x11")
            .env("DISPLAY", ":99")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap()
    }

    fn start(&self) -> Child {
        backtrail_core::fsutil::create_private_dir(&self.paths.runtime_dir).unwrap();
        let child = self.spawn();
        self.wait_ready();
        child
    }

    fn wait_ready(&self) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            if send(&self.paths.socket_file(), &Request::Status).is_ok() {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        panic!("service did not become ready");
    }

    fn status(&self) -> Status {
        match send(&self.paths.socket_file(), &Request::Status).unwrap() {
            Response::Status(s) => s,
            other => panic!("unexpected {other:?}"),
        }
    }
}

fn wait_exit(child: &mut Child) -> std::process::ExitStatus {
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        if let Some(st) = child.try_wait().unwrap() {
            return st;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let _ = child.kill();
    panic!("service did not exit in time");
}

fn count(db_file: &Path, sql: &str) -> i64 {
    let conn = db::open_readonly(db_file).unwrap().unwrap();
    conn.query_row(sql, [], |r| r.get(0)).unwrap()
}

#[test]
fn a_modification_is_visible_while_the_service_is_running() {
    use std::fs;
    let env = Env::new();
    let root = env.root.join("watch");
    fs::create_dir(&root).unwrap();
    let file = root.join("document");
    fs::write(&file, "old").unwrap();
    let mut cfg = Config::default();
    cfg.watch.folders.push(root);
    cfg.features.set(Feature::Files, true);
    cfg.save(&env.paths.config_file()).unwrap();
    let mut child = env.start();
    let start = Instant::now();
    fs::write(file, "updated").unwrap();
    let stored = loop {
        if count(
            &env.paths.db_file(),
            "SELECT count(*) FROM file_events WHERE op='modify'",
        ) == 1
        {
            break true;
        }
        if start.elapsed() >= Duration::from_secs(6) {
            break false;
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    eprintln!("modification visible after {:?}", start.elapsed());
    send(&env.paths.socket_file(), &Request::Shutdown).unwrap();
    assert!(wait_exit(&mut child).success());
    assert!(
        stored,
        "modification should be stored without stopping or reloading"
    );
}

#[test]
fn modification_survives_removal_and_immediate_recreation() {
    use std::fs;
    let env = Env::new();
    let root = env.root.join("watch");
    fs::create_dir(&root).unwrap();
    let file = root.join("document");
    fs::write(&file, "old").unwrap();
    let mut cfg = Config::default();
    cfg.watch.folders.push(root);
    cfg.features.set(Feature::Files, true);
    cfg.save(&env.paths.config_file()).unwrap();
    let mut child = env.start();
    fs::write(&file, "updated").unwrap();
    fs::remove_file(&file).unwrap();
    fs::write(&file, "new file").unwrap();
    send(&env.paths.socket_file(), &Request::Shutdown).unwrap();
    assert!(wait_exit(&mut child).success());
    assert_eq!(
        count(
            &env.paths.db_file(),
            "SELECT count(*) FROM file_events WHERE op='modify'"
        ),
        1
    );
    assert_eq!(
        count(
            &env.paths.db_file(),
            "SELECT count(*) FROM file_events WHERE op='delete'"
        ),
        1
    );
    assert_eq!(
        count(
            &env.paths.db_file(),
            "SELECT count(*) FROM file_events WHERE op='create'"
        ),
        1
    );
}

#[test]
fn a_removed_root_returns_when_the_configured_path_reappears() {
    use std::fs;
    let env = Env::new();
    let root = env.root.join("watch");
    fs::create_dir(&root).unwrap();
    let mut cfg = Config::default();
    cfg.watch.folders.push(root.clone());
    cfg.features.set(Feature::Files, true);
    cfg.save(&env.paths.config_file()).unwrap();
    let mut child = env.start();
    let wait_for = |active: bool| {
        let until = Instant::now() + Duration::from_secs(3);
        while env.status().folders[0].active != active {
            assert!(
                Instant::now() < until,
                "folder did not become active={active}"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    wait_for(true);
    fs::rename(&root, env.root.join("elsewhere")).unwrap();
    wait_for(false);
    fs::write(env.root.join("elsewhere/private"), "outside").unwrap();
    fs::create_dir(&root).unwrap();
    wait_for(true);
    fs::write(root.join("tracked"), "example").unwrap();
    send(&env.paths.socket_file(), &Request::Shutdown).unwrap();
    assert!(wait_exit(&mut child).success());
    let db = env.paths.db_file();
    assert_eq!(
        count(&db, "SELECT count(*) FROM paths WHERE name='private'"),
        0
    );
    assert_eq!(
        count(&db, "SELECT count(*) FROM paths WHERE name='tracked'"),
        1
    );
    assert!(count(&db, "SELECT count(*) FROM system_events WHERE kind='gap'") >= 1);
}

#[test]
fn bulk_copy_does_not_hide_individual_moves_or_drop_events() {
    use std::fs;
    let env = Env::new();
    let root = env.root.join("watch");
    let source = env.root.join("source");
    fs::create_dir_all(root.join("renamed")).unwrap();
    fs::create_dir(&source).unwrap();
    let mut cfg = Config::default();
    cfg.watch.folders.push(root.clone());
    cfg.features.set(Feature::Files, true);
    cfg.features.set(Feature::MoveDetection, true);
    cfg.save(&env.paths.config_file()).unwrap();
    for i in 0..10_000 {
        fs::write(source.join(format!("file-{i}")), b"example").unwrap();
    }
    let mut child = env.start();
    let started = Instant::now();
    for i in 0..10_000 {
        let name = format!("file-{i}");
        fs::copy(source.join(&name), root.join(name)).unwrap();
    }
    eprintln!("copy of 10,000 files: {:?}", started.elapsed());
    for i in 0..1_000 {
        let name = format!("file-{i}");
        fs::rename(root.join(&name), root.join("renamed").join(name)).unwrap();
    }
    send(&env.paths.socket_file(), &Request::Shutdown).unwrap();
    assert!(wait_exit(&mut child).success());
    let db = env.paths.db_file();
    assert_eq!(
        count(&db, "SELECT count(*) FROM system_events WHERE kind='gap'"),
        0
    );
    assert_eq!(
        count(&db, "SELECT count(*) FROM file_events WHERE op='move'"),
        1_000
    );
    assert_eq!(
        count(&db, "SELECT sum(count) FROM file_events WHERE op='bulk'"),
        10_000
    );
}

#[test]
fn journals_moves_directory_changes_and_atomic_saves() {
    use std::fs;
    let env = Env::new();
    let root = env.root.join("watch");
    fs::create_dir_all(root.join("before/sub")).unwrap();
    fs::write(root.join("document"), "old").unwrap();
    let mut cfg = Config::default();
    cfg.watch.folders.push(root.clone());
    cfg.features.set(Feature::Files, true);
    cfg.features.set(Feature::MoveDetection, true);
    cfg.save(&env.paths.config_file()).unwrap();
    let mut child = env.start();
    fs::rename(root.join("before"), root.join("after")).unwrap();
    fs::write(root.join("after/sub/new"), "hello").unwrap();
    fs::write(root.join("draft.tmp"), "new").unwrap();
    fs::rename(root.join("draft.tmp"), root.join("document")).unwrap();
    fs::rename(root.join("after"), env.root.join("outside")).unwrap();
    fs::write(env.root.join("outside/sub/hidden"), "outside").unwrap();
    fs::rename(env.root.join("outside"), root.join("back")).unwrap();
    fs::remove_file(root.join("document")).unwrap();
    send(&env.paths.socket_file(), &Request::Shutdown).unwrap();
    assert!(wait_exit(&mut child).success());
    let db = env.paths.db_file();
    let events = |condition: &str| {
        count(&db, &format!("SELECT count(*) FROM file_events e JOIN paths p ON p.id=e.path_id WHERE {condition}"))
    };
    assert_eq!(events("op='move' AND name='after'"), 1);
    assert_eq!(events("op='create' AND path LIKE '%/after/sub/new'"), 1);
    assert_eq!(events("op='move_out' AND name='after'"), 1);
    assert_eq!(events("op='move_in' AND name='back'"), 1);
    assert_eq!(events("op='modify' AND name='document'"), 1);
    assert_eq!(events("op='delete' AND name='document'"), 1);
    assert_eq!(events("name IN ('draft.tmp', 'hidden')"), 0);
}

#[test]
fn journals_trash_and_purge_only_for_selected_folders() {
    use std::fs;
    let env = Env::new();
    let root = env.root.join("watch");
    let trash = env.root.join("data/Trash");
    fs::create_dir(&root).unwrap();
    fs::create_dir_all(trash.join("files")).unwrap();
    fs::create_dir_all(trash.join("info")).unwrap();
    fs::write(root.join("picked"), "test").unwrap();
    fs::write(root.join("restored"), "test").unwrap();
    let mut cfg = Config::default();
    cfg.watch.folders.push(root.clone());
    cfg.features.set(Feature::Files, true);
    cfg.features.set(Feature::MoveDetection, true);
    cfg.features.set(Feature::DeletionLog, true);
    cfg.save(&env.paths.config_file()).unwrap();
    let mut child = env.start();
    fs::write(
        trash.join("info/picked.trashinfo"),
        format!("[Trash Info]\nPath={}\n", root.join("picked").display()),
    )
    .unwrap();
    fs::rename(root.join("picked"), trash.join("files/picked")).unwrap();
    fs::write(
        trash.join("info/unrelated.trashinfo"),
        format!("[Trash Info]\nPath={}/unrelated\n", env.root.display()),
    )
    .unwrap();
    fs::write(trash.join("files/unrelated"), "test").unwrap();
    fs::remove_file(trash.join("files/picked")).unwrap();
    fs::write(
        trash.join("info/restored.trashinfo"),
        format!("[Trash Info]\nPath={}\n", root.join("restored").display()),
    )
    .unwrap();
    fs::rename(root.join("restored"), trash.join("files/restored")).unwrap();
    fs::rename(trash.join("files/restored"), root.join("restored")).unwrap();
    send(&env.paths.socket_file(), &Request::Shutdown).unwrap();
    assert!(wait_exit(&mut child).success());
    let db = env.paths.db_file();
    assert_eq!(
        count(&db, "SELECT count(*) FROM file_events WHERE op='trash'"),
        2
    );
    assert_eq!(
        count(&db, "SELECT count(*) FROM file_events WHERE op='move_out'"),
        0
    );
    assert_eq!(count(&db, "SELECT count(*) FROM file_events e JOIN paths p ON p.id=e.path_id WHERE op='delete' AND p.path LIKE '%/watch/picked'"), 1);
    assert_eq!(
        count(&db, "SELECT count(*) FROM paths WHERE name='unrelated'"),
        0
    );
    assert_eq!(count(&db, "SELECT count(*) FROM trash_map"), 0);
    assert_eq!(count(&db, "SELECT count(*) FROM file_events e JOIN paths p ON p.id=e.path_id WHERE op='move' AND p.path LIKE '%/watch/restored'"), 1);
}

#[test]
fn starts_answers_status_and_stops_cleanly_on_shutdown_command() {
    let env = Env::new();
    let mut child = env.start();
    let st = env.status();
    assert_eq!(st.version, backtrail_core::consts::VERSION);
    assert!(st.rss_kb > 0);
    assert!(st.collectors.is_empty());
    assert!(!st.db_size_warning);

    assert_eq!(
        send(&env.paths.socket_file(), &Request::Shutdown).unwrap(),
        Response::Ok
    );
    assert!(wait_exit(&mut child).success());
    assert!(!env.paths.socket_file().exists());

    let db_file = env.paths.db_file();
    assert_eq!(
        count(
            &db_file,
            "SELECT count(*) FROM daemon_runs WHERE end_ts IS NULL"
        ),
        0
    );
    assert_eq!(count(&db_file, "SELECT count(*) FROM daemon_runs"), 1);
}

#[test]
fn stops_cleanly_on_sigterm() {
    let env = Env::new();
    let mut child = env.start();
    let status = Command::new("kill")
        .arg("-TERM")
        .arg(child.id().to_string())
        .status()
        .unwrap();
    assert!(status.success());
    assert!(wait_exit(&mut child).success());
    assert!(matches!(
        send(&env.paths.socket_file(), &Request::Status),
        Err(ClientError::NotRunning)
    ));
    assert_eq!(
        count(
            &env.paths.db_file(),
            "SELECT count(*) FROM daemon_runs WHERE end_ts IS NULL"
        ),
        0
    );
}

#[test]
fn second_instance_refuses_to_start() {
    let env = Env::new();
    let mut first = env.start();
    let mut second = env.spawn();
    let st = wait_exit(&mut second);
    assert!(!st.success());
    assert!(send(&env.paths.socket_file(), &Request::Status).is_ok());
    send(&env.paths.socket_file(), &Request::Shutdown).unwrap();
    wait_exit(&mut first);
}

#[test]
fn recreating_a_file_after_it_moves_out_starts_a_new_lifetime() {
    let env = Env::new();
    let folder = env.root.join("watched");
    std::fs::create_dir(&folder).unwrap();
    let file = folder.join("document.txt");
    let mut cfg = Config::default();
    cfg.features.set(Feature::Files, true);
    cfg.features.set(Feature::MoveDetection, true);
    cfg.watch.folders.push(folder);
    cfg.save(&env.paths.config_file()).unwrap();
    let mut child = env.start();
    std::fs::write(&file, "first lifetime").unwrap();
    std::fs::rename(&file, env.root.join("outside.txt")).unwrap();
    let deadline = Instant::now() + Duration::from_secs(8);
    while count(
        &env.paths.db_file(),
        "SELECT count(*) FROM file_events WHERE op='move_out'",
    ) == 0
    {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(25));
    }
    std::fs::write(&file, "second lifetime").unwrap();
    assert_eq!(
        send(&env.paths.socket_file(), &Request::Shutdown).unwrap(),
        Response::Ok
    );
    assert!(wait_exit(&mut child).success());
    assert_eq!(
        count(
            &env.paths.db_file(),
            "SELECT count(*) FROM file_events WHERE op='create'"
        ),
        2
    );
}

#[test]
fn unrelated_reload_preserves_file_coalescing_and_applies_writer_settings() {
    let env = Env::new();
    let folder = env.root.join("watched");
    std::fs::create_dir(&folder).unwrap();
    let file = folder.join("document.txt");
    std::fs::write(&file, "before monitoring").unwrap();
    let mut cfg = Config::default();
    cfg.features.set(Feature::Files, true);
    cfg.watch.folders.push(folder);
    cfg.tuning.modify_coalesce_secs = 60;
    cfg.save(&env.paths.config_file()).unwrap();
    let mut child = env.start();

    std::fs::write(&file, "first edit").unwrap();
    cfg.db.size_warn_mb = 0;
    cfg.tuning.batch_max_events = 1;
    cfg.save(&env.paths.config_file()).unwrap();
    assert_eq!(
        send(&env.paths.socket_file(), &Request::Reload).unwrap(),
        Response::Ok
    );
    assert!(env.status().db_size_warning);
    std::fs::write(&file, "second edit").unwrap();
    assert_eq!(
        send(&env.paths.socket_file(), &Request::Shutdown).unwrap(),
        Response::Ok
    );
    assert!(wait_exit(&mut child).success());
    assert_eq!(
        count(
            &env.paths.db_file(),
            "SELECT count(*) FROM file_events WHERE op='modify'"
        ),
        1
    );
}

#[test]
fn reload_applies_autostart_without_restart() {
    let env = Env::new();
    let mut child = env.start();
    let desktop = env.paths.autostart_file();
    assert!(!desktop.exists());

    let mut cfg = Config::default();
    cfg.features.set(Feature::Autostart, true);
    cfg.save(&env.paths.config_file()).unwrap();
    assert_eq!(
        send(&env.paths.socket_file(), &Request::Reload).unwrap(),
        Response::Ok
    );
    assert!(desktop.exists());
    let text = std::fs::read_to_string(&desktop).unwrap();
    assert!(text.contains("backtraild"));
    let uptime_before = env.status().uptime_secs;

    cfg.features.set(Feature::Autostart, false);
    cfg.save(&env.paths.config_file()).unwrap();
    send(&env.paths.socket_file(), &Request::Reload).unwrap();
    assert!(!desktop.exists());
    assert!(env.status().uptime_secs >= uptime_before);

    send(&env.paths.socket_file(), &Request::Shutdown).unwrap();
    wait_exit(&mut child);
}

#[test]
fn reload_reports_error_for_broken_config_and_keeps_running() {
    let env = Env::new();
    let mut child = env.start();
    std::fs::create_dir_all(&env.paths.config_dir).unwrap();
    std::fs::write(env.paths.config_file(), "[features\nbroken").unwrap();
    let reply = send(&env.paths.socket_file(), &Request::Reload).unwrap();
    assert!(matches!(reply, Response::Error { .. }));
    let st = env.status();
    assert!(st.last_error.unwrap().contains("reload failed"));
    send(&env.paths.socket_file(), &Request::Shutdown).unwrap();
    wait_exit(&mut child);
}

#[test]
fn dangling_features_in_config_are_switched_off_on_load() {
    let env = Env::new();
    std::fs::create_dir_all(&env.paths.config_dir).unwrap();
    std::fs::write(
        env.paths.config_file(),
        "[features]\nmove_detection = true\nautostart = true\n",
    )
    .unwrap();
    let mut child = env.start();
    let st = env.status();
    let names: Vec<_> = st.collectors.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, vec!["autostart"]);
    send(&env.paths.socket_file(), &Request::Shutdown).unwrap();
    wait_exit(&mut child);
}

#[test]
fn kill_nine_is_recovered_with_gap_on_next_start() {
    let env = Env::new();
    let mut child = env.start();
    let db_file = env.paths.db_file();
    {
        let conn = db::open_rw(&db_file).unwrap();
        conn.execute(
            "INSERT INTO window_spans(start_ts, end_ts) VALUES (1, NULL)",
            [],
        )
        .unwrap();
    }
    child.kill().unwrap();
    child.wait().unwrap();
    assert_eq!(
        count(
            &db_file,
            "SELECT count(*) FROM daemon_runs WHERE end_ts IS NULL"
        ),
        1
    );
    assert_eq!(
        count(
            &db_file,
            "SELECT count(*) FROM system_events WHERE kind='gap'"
        ),
        0
    );

    let mut child = env.start();
    assert_eq!(
        count(
            &db_file,
            "SELECT count(*) FROM daemon_runs WHERE end_ts IS NULL"
        ),
        1
    );
    assert_eq!(count(&db_file, "SELECT count(*) FROM daemon_runs"), 2);
    assert_eq!(
        count(
            &db_file,
            "SELECT count(*) FROM system_events WHERE kind='gap'"
        ),
        1
    );
    assert_eq!(
        count(
            &db_file,
            "SELECT count(*) FROM window_spans WHERE end_ts IS NULL"
        ),
        0
    );
    send(&env.paths.socket_file(), &Request::Shutdown).unwrap();
    wait_exit(&mut child);
}

#[test]
fn files_are_private_and_wipe_keeps_service_working() {
    use std::os::unix::fs::PermissionsExt;
    let env = Env::new();
    let mut child = env.start();
    let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&env.paths.db_file()), 0o600);
    assert_eq!(mode(&env.paths.socket_file()), 0o600);
    assert_eq!(mode(&env.paths.data_dir), 0o700);

    assert_eq!(
        send(&env.paths.socket_file(), &Request::Wipe).unwrap(),
        Response::Ok
    );
    assert_eq!(
        count(
            &env.paths.db_file(),
            "SELECT count(*) FROM daemon_runs WHERE end_ts IS NULL"
        ),
        1
    );
    assert!(env.status().last_error.is_none());
    send(&env.paths.socket_file(), &Request::Shutdown).unwrap();
    wait_exit(&mut child);
}

#[test]
fn wipe_discards_pending_file_events_and_resumes_recording() {
    let env = Env::new();
    let root = env.root.join("watch");
    std::fs::create_dir(&root).unwrap();
    let old = root.join("queued-before-wipe.txt");
    std::fs::write(&old, "first version").unwrap();
    let mut cfg = Config::default();
    cfg.watch.folders.push(root.clone());
    cfg.features.set(Feature::Files, true);
    cfg.tuning.modify_coalesce_secs = 60;
    cfg.save(&env.paths.config_file()).unwrap();
    let mut child = env.start();

    std::fs::write(&old, "pending change").unwrap();
    assert_eq!(
        send(&env.paths.socket_file(), &Request::Wipe).unwrap(),
        Response::Ok
    );
    assert!(env.status().folders.iter().any(|folder| folder.active));
    std::fs::write(root.join("after-wipe.txt"), "new file").unwrap();
    assert_eq!(
        send(&env.paths.socket_file(), &Request::Shutdown).unwrap(),
        Response::Ok
    );
    assert!(wait_exit(&mut child).success());

    let db_file = env.paths.db_file();
    assert_eq!(
        count(
            &db_file,
            "SELECT count(*) FROM paths WHERE name='queued-before-wipe.txt'"
        ),
        0
    );
    assert_eq!(
        count(
            &db_file,
            "SELECT count(*) FROM paths WHERE name='after-wipe.txt'"
        ),
        1
    );
}

#[test]
fn repeated_deletions_of_the_same_path_are_not_dropped() {
    let env = Env::new();
    let root = env.root.join("watch");
    std::fs::create_dir(&root).unwrap();
    let file = root.join("recreated.txt");
    std::fs::write(&file, "old").unwrap();
    let mut cfg = Config::default();
    cfg.watch.folders.push(root);
    cfg.features.set(Feature::Files, true);
    cfg.features.set(Feature::DeletionLog, true);
    cfg.save(&env.paths.config_file()).unwrap();
    let mut child = env.start();
    std::fs::remove_file(&file).unwrap();
    std::fs::write(&file, "new").unwrap();
    std::fs::remove_file(&file).unwrap();
    send(&env.paths.socket_file(), &Request::Shutdown).unwrap();
    assert!(wait_exit(&mut child).success());
    assert_eq!(
        count(
            &env.paths.db_file(),
            "SELECT count(*) FROM file_events WHERE op='delete'"
        ),
        2
    );
}

#[test]
fn garbage_request_gets_an_error_reply() {
    use std::io::{BufRead, BufReader, Write};
    let env = Env::new();
    let mut child = env.start();
    let mut s = std::os::unix::net::UnixStream::connect(env.paths.socket_file()).unwrap();
    s.write_all(b"{\"cmd\":\"explode\"}\n").unwrap();
    let mut reply = String::new();
    BufReader::new(s).read_line(&mut reply).unwrap();
    assert!(reply.contains("error"), "{reply}");
    assert!(send(&env.paths.socket_file(), &Request::Status).is_ok());
    send(&env.paths.socket_file(), &Request::Shutdown).unwrap();
    wait_exit(&mut child);
}
