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
        std::fs::create_dir_all(&self.paths.runtime_dir).unwrap();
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
