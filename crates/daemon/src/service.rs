use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::sync::mpsc::{sync_channel, SyncSender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use backtrail_core::config::Config;
use backtrail_core::db::now_ms;
use backtrail_core::features::{normalize, Feature, SessionKind};
use backtrail_core::paths::Paths;
use backtrail_core::protocol::{CollectorState, Request, Response, Status};
use backtrail_core::timeutil::local_midnight_ms;
use backtrail_core::{autostart, consts, db, store};

use crate::desktop::{system::System, Desktop};
use crate::writer::{self, LastError, Msg};
use crate::{files::Collector, sysinfo};

pub struct Service {
    paths: Paths,
    exe: std::path::PathBuf,
    session: SessionKind,
    started: Instant,
    config: Mutex<Config>,
    files: Mutex<Option<Collector>>,
    desktop: Mutex<Option<Desktop>>,
    system: Mutex<Option<System>>,
    history_floor: std::sync::atomic::AtomicI64,
    tx: SyncSender<Msg>,
    last_error: LastError,
    shutdown: Arc<std::sync::atomic::AtomicBool>,
}

fn load_config(paths: &Paths, session: SessionKind) -> Result<Config, String> {
    let mut cfg = Config::load(&paths.config_file()).map_err(|e| e.to_string())?;
    for (f, reason) in normalize(&mut cfg, session) {
        tracing::warn!(
            feature = f.key(),
            ?reason,
            "feature disabled: dependencies not met"
        );
    }
    Ok(cfg)
}

impl Service {
    fn apply_files_config(&self, cfg: &Config) {
        let mut files = self.files.lock().unwrap();
        drop(files.take());
        if cfg.features.contains(Feature::Files) {
            match Collector::start(cfg, &self.paths, self.tx.clone(), self.last_error.clone()) {
                Ok(collector) => *files = Some(collector),
                Err(error) => self.set_error(error),
            }
        }
    }

    fn apply_autostart(&self, cfg: &Config) {
        let want = cfg.features.contains(Feature::Autostart);
        if let Err(e) = autostart::set_autostart(&self.paths.autostart_file(), &self.exe, want) {
            tracing::error!("autostart update failed: {e}");
            self.set_error(format!("autostart update failed: {e}"));
        }
        tracing::info!(
            features = cfg.features.iter().count(),
            "configuration applied"
        );
    }

    fn apply_desktop_config(&self, cfg: &Config, restart_desktop: bool) {
        let mut system = self.system.lock().unwrap();
        drop(system.take());
        let mut desktop = self.desktop.lock().unwrap();
        if restart_desktop {
            drop(desktop.take());
            if self.session == SessionKind::X11
                && [Feature::ActiveWindow, Feature::Apps, Feature::Idle]
                    .iter()
                    .any(|feature| cfg.features.contains(*feature))
            {
                match Desktop::start(cfg, self.tx.clone(), self.last_error.clone()) {
                    Ok(collector) => *desktop = Some(collector),
                    Err(error) => self.set_error(error),
                }
            }
        }
        let record_system = cfg.features.contains(Feature::SystemEvents);
        if record_system || desktop.as_ref().is_some_and(|d| d.windows || d.idle) {
            match System::start(
                desktop.as_ref().and_then(Desktop::wake_socket),
                self.tx.clone(),
                self.last_error.clone(),
                record_system,
                self.history_floor
                    .load(std::sync::atomic::Ordering::Relaxed),
            ) {
                Ok(observer) => *system = Some(observer),
                Err(_) => self.set_error("cannot start system session listener".into()),
            }
        }
    }

    fn set_error(&self, text: String) {
        if let Ok(mut g) = self.last_error.lock() {
            *g = Some(text);
        }
    }

    fn reload(&self) -> Response {
        match load_config(&self.paths, self.session) {
            Ok(cfg) => {
                let mut previous = self.config.lock().unwrap();
                let changed =
                    |feature| previous.features.contains(feature) != cfg.features.contains(feature);
                let before = &previous.tuning;
                let after = &cfg.tuning;
                if changed(Feature::Files)
                    || (cfg.features.contains(Feature::Files)
                        && (self
                            .files
                            .lock()
                            .unwrap()
                            .as_ref()
                            .is_none_or(|files| !files.is_running())
                            || changed(Feature::MoveDetection)
                            || changed(Feature::DeletionLog)
                            || previous.watch != cfg.watch
                            || previous.exclusions.folders != cfg.exclusions.folders
                            || before.modify_coalesce_secs != after.modify_coalesce_secs
                            || before.storm_window_secs != after.storm_window_secs
                            || before.storm_threshold != after.storm_threshold))
                {
                    self.apply_files_config(&cfg);
                }
                let desktop_changed = self.session == SessionKind::X11
                    && ([
                        Feature::ActiveWindow,
                        Feature::HideTitles,
                        Feature::Apps,
                        Feature::Idle,
                    ]
                    .into_iter()
                    .any(changed)
                        || ([Feature::ActiveWindow, Feature::Apps, Feature::Idle]
                            .into_iter()
                            .any(|feature| cfg.features.contains(feature))
                            && (self
                                .desktop
                                .lock()
                                .unwrap()
                                .as_ref()
                                .is_none_or(|desktop| !desktop.is_running())
                                || previous.exclusions.apps != cfg.exclusions.apps
                                || previous.exclusions.title_regex != cfg.exclusions.title_regex
                                || before.idle_threshold_secs != after.idle_threshold_secs
                                || before.title_coalesce_secs != after.title_coalesce_secs
                                || before.min_span_secs != after.min_span_secs)));
                if desktop_changed
                    || changed(Feature::SystemEvents)
                    || self
                        .system
                        .lock()
                        .unwrap()
                        .as_ref()
                        .is_some_and(|system| !system.is_running())
                {
                    self.apply_desktop_config(&cfg, desktop_changed);
                }
                self.apply_autostart(&cfg);
                if (before.batch_secs != after.batch_secs
                    || before.batch_max_events != after.batch_max_events)
                    && self
                        .tx
                        .send(Msg::Configure(writer::WriterSettings::from_config(&cfg)))
                        .is_err()
                {
                    return Response::Error {
                        message: "writer is not running".into(),
                    };
                }
                *previous = cfg;
                Response::Ok
            }
            Err(e) => {
                tracing::error!("reload failed: {e}");
                self.set_error(format!("reload failed: {e}"));
                Response::Error { message: e }
            }
        }
    }

    fn status(&self) -> Response {
        let cfg = self.config.lock().unwrap().clone();
        let db_path = self.paths.db_file();
        let mut db_size = std::fs::metadata(&db_path).map(|m| m.len()).unwrap_or(0);
        let mut wal = db_path.as_os_str().to_owned();
        wal.push("-wal");
        db_size += std::fs::metadata(&wal).map(|m| m.len()).unwrap_or(0);
        let events_today = db::open_readonly(&db_path)
            .ok()
            .flatten()
            .and_then(|c| store::count_since(&c, local_midnight_ms(now_ms())).ok())
            .unwrap_or(0);
        let folders = self
            .files
            .lock()
            .unwrap()
            .as_ref()
            .map(Collector::status)
            .unwrap_or_default();
        let watching = folders.iter().any(|folder| folder.active);
        let system_active = self
            .system
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(System::is_running);
        let desktop = self.desktop.lock().unwrap();
        let desktop = desktop.as_ref().filter(|d| d.is_running());
        let desktop_supported = self.session == SessionKind::X11;
        let collectors = Feature::ALL
            .into_iter()
            .filter(|f| {
                cfg.features.contains(*f)
                    || (!desktop_supported
                        && matches!(f, Feature::ActiveWindow | Feature::Apps | Feature::Idle))
            })
            .map(|f| {
                let active = match f {
                    Feature::Files | Feature::MoveDetection | Feature::DeletionLog => watching,
                    Feature::Autostart => self.paths.autostart_file().is_file(),
                    Feature::ActiveWindow | Feature::HideTitles => {
                        desktop.is_some_and(|d| d.windows)
                    }
                    Feature::Apps => desktop.is_some_and(|d| d.apps),
                    Feature::Idle => desktop.is_some_and(|d| d.idle),
                    Feature::SystemEvents => system_active,
                    _ => false,
                };
                CollectorState {
                    name: f.key().to_string(),
                    active,
                    note: if active {
                        None
                    } else if !desktop_supported
                        && matches!(f, Feature::ActiveWindow | Feature::Apps | Feature::Idle)
                    {
                        Some("requires an X11 session".into())
                    } else {
                        Some("inactive".into())
                    },
                }
            })
            .collect();
        Response::Status(Status {
            version: consts::VERSION.to_string(),
            uptime_secs: self.started.elapsed().as_secs(),
            rss_kb: sysinfo::rss_kb(),
            collectors,
            folders,
            db_size_bytes: db_size,
            db_size_warning: db_size > cfg.db.size_warn_mb.saturating_mul(1024 * 1024),
            events_today,
            last_error: self.last_error.lock().ok().and_then(|g| g.clone()),
        })
    }

    fn wipe(&self) -> Response {
        let cfg = self.config.lock().unwrap().clone();
        drop(self.files.lock().unwrap().take());
        drop(self.system.lock().unwrap().take());
        drop(self.desktop.lock().unwrap().take());
        let response = self.wipe_history();
        self.apply_files_config(&cfg);
        self.apply_desktop_config(&cfg, true);
        response
    }

    fn wipe_history(&self) -> Response {
        let (rtx, rrx) = sync_channel(1);
        if self.tx.send(Msg::Wipe(rtx)).is_err() {
            return Response::Error {
                message: "writer is not running".into(),
            };
        }
        match rrx.recv_timeout(Duration::from_secs(120)) {
            Ok(Ok(floor)) => {
                self.history_floor
                    .store(floor, std::sync::atomic::Ordering::Relaxed);
                Response::Ok
            }
            Ok(Err(m)) => Response::Error { message: m },
            Err(_) => Response::Error {
                message: "wipe timed out".into(),
            },
        }
    }

    fn handle(&self, req: Request) -> Response {
        match req {
            Request::Status => self.status(),
            Request::Reload => self.reload(),
            Request::Wipe => self.wipe(),
            Request::Shutdown => {
                self.shutdown
                    .store(true, std::sync::atomic::Ordering::SeqCst);
                Response::Ok
            }
        }
    }
}

fn serve_connection(svc: &Service, stream: UnixStream) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
    let mut line = String::new();
    let limited = match stream.try_clone() {
        Ok(s) => s.take(64 * 1024),
        Err(_) => return,
    };
    if BufReader::new(limited).read_line(&mut line).unwrap_or(0) == 0 {
        return;
    }
    let reply = match serde_json::from_str::<Request>(line.trim()) {
        Ok(req) => svc.handle(req),
        Err(e) => Response::Error {
            message: format!("bad request: {e}"),
        },
    };
    let mut out = serde_json::to_string(&reply).unwrap_or_else(|_| "{\"result\":\"ok\"}".into());
    out.push('\n');
    let mut stream = stream;
    let _ = stream.write_all(out.as_bytes());
}

fn bind_socket(path: &Path) -> std::io::Result<UnixListener> {
    if path.exists() {
        let _ = std::fs::remove_file(path);
    }
    let listener = UnixListener::bind(path)?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    Ok(listener)
}

pub fn run(paths: Paths, exe: std::path::PathBuf, session: SessionKind) -> Result<(), String> {
    backtrail_core::fsutil::create_private_dir(&paths.state_dir).map_err(|e| e.to_string())?;
    // XDG_RUNTIME_DIR belongs to the session, so never change its permissions.
    match std::fs::symlink_metadata(&paths.runtime_dir) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            backtrail_core::fsutil::create_private_dir(&paths.runtime_dir)
                .map_err(|error| error.to_string())?;
        }
        Err(error) => return Err(error.to_string()),
        Ok(metadata) => {
            use std::os::unix::fs::MetadataExt;
            if !metadata.is_dir()
                || metadata.uid() != rustix::process::geteuid().as_raw()
                || metadata.mode() & 0o022 != 0
            {
                return Err(
                    "runtime directory must be owned by the user and not writable by others".into(),
                );
            }
        }
    }

    let _lock = match crate::lock::acquire(&paths.lock_file()).map_err(|e| e.to_string())? {
        Some(l) => l,
        None => return Err("another instance is already running".into()),
    };

    let config = load_config(&paths, session)?;
    let conn = db::open_rw(&paths.db_file()).map_err(|e| e.to_string())?;
    let history_floor = store::history_floor(&conn).map_err(|e| e.to_string())?;
    let recovery = store::start_run(&conn, now_ms(), consts::VERSION).map_err(|e| e.to_string())?;
    if recovery.closed_runs > 0 {
        tracing::warn!(
            runs = recovery.closed_runs,
            "previous run ended unexpectedly, gap recorded"
        );
    }

    let listener = bind_socket(&paths.socket_file()).map_err(|e| format!("socket: {e}"))?;

    let shutdown = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let mut signals = signal_hook::iterator::Signals::new([
        signal_hook::consts::SIGTERM,
        signal_hook::consts::SIGINT,
        signal_hook::consts::SIGHUP,
    ])
    .map_err(|e| e.to_string())?;
    {
        let flag = Arc::clone(&shutdown);
        let socket = paths.socket_file();
        std::thread::Builder::new()
            .name("signals".into())
            .spawn(move || {
                if signals.forever().next().is_some() {
                    flag.store(true, std::sync::atomic::Ordering::SeqCst);
                    let _ = UnixStream::connect(&socket);
                }
            })
            .map_err(|e| e.to_string())?;
    }

    let (tx, rx) = sync_channel(writer::CHANNEL_CAPACITY);
    let last_error: LastError = Arc::new(Mutex::new(None));
    let settings = writer::WriterSettings::from_config(&config);
    let run_id = recovery.run_id;
    let writer_errors = Arc::clone(&last_error);
    let writer_thread = std::thread::Builder::new()
        .name("writer".into())
        .spawn(move || writer::run(conn, run_id, rx, settings, writer_errors))
        .map_err(|e| e.to_string())?;

    let svc = Service {
        paths: paths.clone(),
        exe,
        session,
        started: Instant::now(),
        config: Mutex::new(config.clone()),
        files: Mutex::new(None),
        desktop: Mutex::new(None),
        system: Mutex::new(None),
        history_floor: std::sync::atomic::AtomicI64::new(history_floor),
        tx: tx.clone(),
        last_error,
        shutdown: Arc::clone(&shutdown),
    };
    svc.apply_files_config(&config);
    svc.apply_desktop_config(&config, true);
    svc.apply_autostart(&config);
    tracing::info!(version = consts::VERSION, "service started");

    while !shutdown.load(std::sync::atomic::Ordering::SeqCst) {
        match listener.accept() {
            Ok((stream, _)) => serve_connection(&svc, stream),
            Err(e) => {
                tracing::error!("accept failed: {e}");
                std::thread::sleep(Duration::from_millis(500));
            }
        }
    }

    tracing::info!("shutting down");
    drop(svc.files.lock().unwrap().take());
    drop(svc.system.lock().unwrap().take());
    drop(svc.desktop.lock().unwrap().take());
    let _ = tx.send(Msg::Stop);
    let _ = writer_thread.join();
    let _ = std::fs::remove_file(paths.socket_file());
    tracing::info!("service stopped");
    Ok(())
}
