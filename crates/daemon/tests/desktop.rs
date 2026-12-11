use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::thread::sleep;
use std::time::{Duration, Instant};

use backtrail_core::config::Config;
use backtrail_core::features::Feature;
use backtrail_core::paths::Paths;
use backtrail_core::protocol::{send, Request, Response};
use x11rb::connection::Connection;
use x11rb::protocol::xproto::{AtomEnum, ConnectionExt, CreateWindowAux};
use x11rb::protocol::xtest::ConnectionExt as _;
use x11rb::wrapper::ConnectionExt as _;

struct Process(Child);

struct ScreenSaver;

#[zbus::interface(name = "org.cinnamon.ScreenSaver")]
impl ScreenSaver {
    fn get_active(&self) -> bool {
        false
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[track_caller]
fn wait_until(mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(8);
    while !ready() {
        assert!(Instant::now() < deadline, "test condition timed out");
        sleep(Duration::from_millis(30));
    }
}

#[test]
fn x11_records_activity_without_retaining_hidden_titles() {
    let mut server = match Command::new("Xvfb")
        .args([
            "-displayfd",
            "1",
            "-screen",
            "0",
            "640x480x24",
            "-nolisten",
            "tcp",
        ])
        .stdout(Stdio::piped())
        .spawn()
    {
        Ok(child) => Process(child),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            eprintln!("Skipping X11 integration test: Xvfb is not installed");
            return;
        }
        Err(err) => panic!("Xvfb: {err}"),
    };
    let mut display = String::new();
    BufReader::new(server.0.stdout.take().unwrap())
        .read_line(&mut display)
        .unwrap();
    assert!(
        display.trim().parse::<u16>().is_ok(),
        "Xvfb did not report a display number"
    );
    let display = format!(":{}", display.trim());
    let (conn, screen) = x11rb::connect(Some(&display)).unwrap();
    let root = conn.setup().roots[screen].root;
    let atom = |name| conn.intern_atom(false, name).unwrap().reply().unwrap().atom;
    let active = atom(b"_NET_ACTIVE_WINDOW");
    let clients = atom(b"_NET_CLIENT_LIST");
    let title = atom(b"_NET_WM_NAME");
    let utf8 = atom(b"UTF8_STRING");
    let window = conn.generate_id().unwrap();
    conn.create_window(
        0,
        window,
        root,
        0,
        0,
        100,
        100,
        0,
        x11rb::protocol::xproto::WindowClass::INPUT_OUTPUT,
        0,
        &CreateWindowAux::new(),
    )
    .unwrap()
    .check()
    .unwrap();
    const REPLACE: x11rb::protocol::xproto::PropMode = x11rb::protocol::xproto::PropMode::REPLACE;
    conn.change_property8(
        REPLACE,
        window,
        AtomEnum::WM_CLASS,
        AtomEnum::STRING,
        b"sample\0Sample\0",
    )
    .unwrap()
    .check()
    .unwrap();
    let set_title = |value: &[u8]| {
        conn.change_property8(REPLACE, window, title, utf8, value)
            .unwrap()
            .check()
            .unwrap()
    };
    set_title(b"Hidden title");
    let set_windows = |windows: &[u32]| {
        conn.change_property32(REPLACE, root, clients, AtomEnum::WINDOW, windows)
            .unwrap()
            .check()
            .unwrap();
        conn.change_property32(REPLACE, root, active, AtomEnum::WINDOW, windows)
            .unwrap()
            .check()
            .unwrap();
    };
    let input = |x| {
        conn.xtest_fake_input(6, 0, 0, root, x, 10, 0)
            .unwrap()
            .check()
            .unwrap()
    };
    set_windows(&[]);

    let temp = tempfile::tempdir().unwrap();
    let mut bus = Process(
        Command::new("dbus-daemon")
            .args(["--session", "--nofork", "--print-address=1"])
            .stdout(Stdio::piped())
            .spawn()
            .expect("dbus-daemon is required for the desktop test"),
    );
    let mut address = String::new();
    BufReader::new(bus.0.stdout.take().unwrap())
        .read_line(&mut address)
        .unwrap();
    let address = address.trim();
    let saver_path = "/org/cinnamon/ScreenSaver";
    let saver_bus = futures_lite::future::block_on(
        zbus::connection::Builder::address(address)
            .unwrap()
            .name("org.cinnamon.ScreenSaver")
            .unwrap()
            .name("org.freedesktop.login1")
            .unwrap()
            .serve_at(saver_path, ScreenSaver)
            .unwrap()
            .build(),
    )
    .unwrap();
    let lock = |active| {
        futures_lite::future::block_on(saver_bus.emit_signal(
            None::<&str>,
            saver_path,
            "org.cinnamon.ScreenSaver",
            "ActiveChanged",
            &(active,),
        ))
        .unwrap()
    };
    let paths = Paths::under_root(temp.path());
    let mut cfg = Config::default();
    for feature in [
        Feature::ActiveWindow,
        Feature::HideTitles,
        Feature::Apps,
        Feature::Idle,
    ] {
        cfg.features.set(feature, true);
    }
    cfg.tuning.min_span_secs = 0;
    cfg.tuning.idle_threshold_secs = 1;
    cfg.tuning.batch_secs = 1;
    cfg.exclusions.title_regex.push("^Excluded".into());
    cfg.save(&paths.config_file()).unwrap();
    let start_daemon = || {
        Process(
            Command::new(env!("CARGO_BIN_EXE_backtraild"))
                .env("HOME", temp.path())
                .env("XDG_CONFIG_HOME", paths.config_dir.parent().unwrap())
                .env("XDG_DATA_HOME", paths.data_dir.parent().unwrap())
                .env("XDG_STATE_HOME", paths.state_dir.parent().unwrap())
                .env("XDG_RUNTIME_DIR", &paths.runtime_dir)
                .env("XDG_SESSION_TYPE", "x11")
                .env("DISPLAY", &display)
                .env("DBUS_SESSION_BUS_ADDRESS", address)
                .env("DBUS_SYSTEM_BUS_ADDRESS", address)
                .env_remove("XDG_SESSION_ID")
                .spawn()
                .unwrap(),
        )
    };
    let mut daemon = start_daemon();
    wait_until(
        || matches!(send(&paths.socket_file(), &Request::Status), Ok(Response::Status(s)) if s.collectors.len() == 4 && s.collectors.iter().all(|collector| collector.active)),
    );
    sleep(Duration::from_millis(100));
    input(10);
    set_windows(&[window]);
    sleep(Duration::from_millis(250));
    set_title(b"Excluded title");
    sleep(Duration::from_millis(200));
    input(20);
    sleep(Duration::from_millis(1200));
    input(30);
    sleep(Duration::from_millis(100));
    set_windows(&[]);
    sleep(Duration::from_millis(100));
    assert_eq!(
        send(&paths.socket_file(), &Request::Shutdown).unwrap(),
        Response::Ok
    );
    wait_until(|| daemon.0.try_wait().unwrap().is_some());

    let read = |sql: &str| count(&paths.db_file(), sql);
    assert_eq!(
        read("SELECT count(*) FROM window_spans WHERE title IS NOT NULL"),
        0
    );
    assert_eq!(
        read("SELECT count(*) FROM window_spans WHERE end_ts > start_ts"),
        1
    );
    assert_eq!(
        read("SELECT count(*) FROM app_events WHERE kind='start'"),
        1
    );
    assert_eq!(read("SELECT count(*) FROM app_events WHERE kind='stop'"), 1);
    assert!(read("SELECT count(*) FROM idle_spans WHERE end_ts - start_ts >= 900") >= 1);
    assert_eq!(read("SELECT count(*) FROM system_events"), 0);

    // The same screen-lock subscription must pause collection even though
    // writing system events is disabled.
    daemon = start_daemon();
    wait_until(|| send(&paths.socket_file(), &Request::Status).is_ok());
    set_title(b"Activity after startup");
    set_windows(&[window]);
    let mut x = 40;
    let mut cursor = || {
        x = if x == 40 { 45 } else { 40 };
        input(x);
    };
    wait_until(|| {
        cursor();
        read("SELECT count(*) FROM window_spans WHERE end_ts IS NULL") == 1
    });
    wait_until(|| {
        lock(true);
        cursor();
        read("SELECT count(*) FROM window_spans WHERE end_ts IS NULL") == 0
    });
    assert_eq!(read("SELECT count(*) FROM system_events"), 0);
    wait_until(|| {
        lock(false);
        cursor();
        read("SELECT count(*) FROM window_spans WHERE end_ts IS NULL") == 1
    });
    let sleep_signal = |sleeping| {
        futures_lite::future::block_on(saver_bus.emit_signal(
            None::<&str>,
            "/org/freedesktop/login1",
            "org.freedesktop.login1.Manager",
            "PrepareForSleep",
            &(sleeping,),
        ))
        .unwrap()
    };
    wait_until(|| {
        sleep_signal(true);
        cursor();
        read("SELECT count(*) FROM window_spans WHERE end_ts IS NULL") == 0
    });
    wait_until(|| {
        sleep_signal(false);
        cursor();
        read("SELECT count(*) FROM window_spans WHERE end_ts IS NULL") == 1
    });
    assert_eq!(read("SELECT count(*) FROM system_events"), 0);
    daemon.0.kill().unwrap();
    daemon.0.wait().unwrap();
    assert_eq!(
        read("SELECT count(*) FROM window_spans WHERE end_ts IS NULL"),
        1
    );
    set_windows(&[]);
    let mut restarted = start_daemon();
    wait_until(|| send(&paths.socket_file(), &Request::Status).is_ok());
    assert_eq!(
        read("SELECT count(*) FROM window_spans WHERE end_ts IS NULL"),
        0
    );
    assert_eq!(
        read("SELECT count(*) FROM window_spans WHERE end_ts < start_ts"),
        0
    );
    assert_eq!(
        read("SELECT count(*) FROM system_events WHERE kind='gap'"),
        1
    );
    assert_eq!(
        send(&paths.socket_file(), &Request::Shutdown).unwrap(),
        Response::Ok
    );
    wait_until(|| restarted.0.try_wait().unwrap().is_some());

    cfg.features.set(Feature::SystemEvents, true);
    cfg.save(&paths.config_file()).unwrap();
    let mut recording = start_daemon();
    wait_until(|| send(&paths.socket_file(), &Request::Status).is_ok());
    wait_until(|| read("SELECT count(*) FROM system_events WHERE kind='boot'") == 1);
    wait_until(|| {
        lock(true);
        read("SELECT count(*) FROM system_events WHERE kind='lock'") == 1
    });
    assert_eq!(
        send(&paths.socket_file(), &Request::Wipe).unwrap(),
        Response::Ok
    );
    assert_eq!(
        send(&paths.socket_file(), &Request::Shutdown).unwrap(),
        Response::Ok
    );
    wait_until(|| recording.0.try_wait().unwrap().is_some());
    let mut wiped = start_daemon();
    wait_until(|| send(&paths.socket_file(), &Request::Status).is_ok());
    assert_eq!(
        send(&paths.socket_file(), &Request::Shutdown).unwrap(),
        Response::Ok
    );
    wait_until(|| wiped.0.try_wait().unwrap().is_some());
    assert_eq!(read("SELECT count(*) FROM system_events"), 0);
}

fn count(path: &Path, sql: &str) -> i64 {
    backtrail_core::db::open_readonly(path)
        .unwrap()
        .unwrap()
        .query_row(sql, [], |row| row.get(0))
        .unwrap()
}
