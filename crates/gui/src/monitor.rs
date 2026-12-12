use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use backtrail_core::config::{is_forbidden_watch_root, Config};
use backtrail_core::features::Feature;
use backtrail_core::paths::Paths;
use backtrail_core::protocol::{send, ClientError, Request, Response, Status};

pub fn status(paths: &Paths) -> Result<Option<Status>, String> {
    match send(&paths.socket_file(), &Request::Status) {
        Ok(Response::Status(status)) => Ok(Some(status)),
        Err(ClientError::NotRunning) => Ok(None),
        other => Err(format!("{other:?}")),
    }
}

pub fn control(paths: &Paths, request: Request) -> Result<(), String> {
    match send(&paths.socket_file(), &request) {
        Ok(Response::Ok) => Ok(()),
        Ok(Response::Error { message }) => Err(message),
        other => Err(format!("{other:?}")),
    }
}

pub fn stop(paths: &Paths) -> Result<(), String> {
    control(paths, Request::Shutdown)?;
    let deadline = Instant::now() + Duration::from_secs(4);
    loop {
        if !paths.socket_file().exists() {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err("backtraild is still stopping".into());
        }
        std::thread::sleep(Duration::from_millis(60));
    }
}

pub fn start(paths: &Paths, input: &str) -> Result<(), String> {
    let input = Path::new(input);
    if !input.is_absolute() {
        return Err("Expected an absolute folder path".into());
    }
    let folder = input.canonicalize().map_err(|error| error.to_string())?;
    if !folder.is_dir() || is_forbidden_watch_root(&folder) {
        return Err("Not an eligible folder".into());
    }
    let running = status(paths)?.is_some();
    let executable = if running { None } else { Some(daemon_path()?) };

    let file = paths.config_file();
    let mut cfg = Config::load(&file).map_err(|error| error.to_string())?;
    if !cfg.watch.folders.contains(&folder) {
        cfg.watch.folders.push(folder.clone());
    }
    cfg.features.set(Feature::Files, true);
    cfg.features.set(Feature::MoveDetection, true);
    cfg.save(&file).map_err(|error| error.to_string())?;

    if let Some(executable) = executable {
        launch(paths, &executable)?;
    } else {
        control(paths, Request::Reload)?;
    }
    verify_folder(status(paths)?, &folder)
}

pub fn daemon_path() -> Result<std::path::PathBuf, String> {
    let sibling = std::env::current_exe()
        .map_err(|error| error.to_string())?
        .with_file_name("backtraild");
    if !sibling.is_file() {
        return Err("backtraild is missing beside backtrail".into());
    }
    Ok(sibling)
}

pub fn start_service(paths: &Paths) -> Result<(), String> {
    if status(paths)?.is_some() {
        return Ok(());
    }
    launch(paths, &daemon_path()?)
}

fn launch(paths: &Paths, executable: &Path) -> Result<(), String> {
    let mut child = Command::new(executable)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| error.to_string())?;
    let ready = (|| {
        let deadline = Instant::now() + Duration::from_secs(4);
        loop {
            if status(paths)?.is_some() {
                return Ok(());
            }
            if child
                .try_wait()
                .map_err(|error| error.to_string())?
                .is_some()
            {
                return Err(format!(
                    "backtraild exited; see {}",
                    paths.log_file().display()
                ));
            }
            if Instant::now() >= deadline {
                return Err("backtraild did not answer in time".into());
            }
            std::thread::sleep(Duration::from_millis(60));
        }
    })();
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    ready
}

fn verify_folder(status: Option<Status>, folder: &Path) -> Result<(), String> {
    let status = status.ok_or("backtraild is not running")?;
    let folder = folder.to_string_lossy();
    match status.folders.iter().find(|entry| entry.path == folder) {
        Some(entry) if entry.active => Ok(()),
        Some(entry) => Err(entry
            .note
            .clone()
            .unwrap_or_else(|| "Folder is not active".into())),
        None => Err(status
            .last_error
            .unwrap_or_else(|| "Folder is not listed by the service".into())),
    }
}
