pub(crate) mod system;
mod x11;

use std::io::{self, Write};
use std::os::unix::net::UnixStream;
use std::sync::mpsc::SyncSender;
use std::thread::{self, JoinHandle};

use backtrail_core::config::Config;
use backtrail_core::events::Event;
use backtrail_core::features::Feature;

use crate::writer::{LastError, Msg};

pub(crate) struct Desktop {
    stop: UnixStream,
    worker: Option<JoinHandle<()>>,
    pub windows: bool,
    pub apps: bool,
    pub idle: bool,
}

impl Desktop {
    pub fn is_running(&self) -> bool {
        self.worker
            .as_ref()
            .is_some_and(|worker| !worker.is_finished())
    }
    pub fn wake_socket(&self) -> Option<UnixStream> {
        self.stop.try_clone().ok()
    }
    pub fn start(cfg: &Config, tx: SyncSender<Msg>, error: LastError) -> Result<Self, String> {
        let (stop, wake) = UnixStream::pair().map_err(|_| "cannot create desktop wake socket")?;
        let backend = x11::X11::connect(cfg)?;
        let windows = cfg.features.contains(Feature::ActiveWindow);
        let apps = cfg.features.contains(Feature::Apps);
        let idle = backend.supports_idle();
        let worker = thread::Builder::new()
            .name("desktop-x11".into())
            .spawn(move || {
                if backend.run(&wake, |event| send(&tx, event)).is_err() {
                    *error.lock().unwrap() = Some("X11 collection stopped".into());
                }
            })
            .map_err(|_| "cannot start desktop collector")?;
        Ok(Self {
            stop,
            worker: Some(worker),
            windows,
            apps,
            idle,
        })
    }
}

impl Drop for Desktop {
    fn drop(&mut self) {
        let _ = self.stop.write_all(&[1]);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn send(tx: &SyncSender<Msg>, event: Event) -> io::Result<()> {
    tx.send(Msg::Event(event)).map_err(io::Error::other)
}
