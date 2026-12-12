mod filter;
mod journal;
mod trash;
mod tree;

use std::ffi::OsString;
use std::io;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Instant;

use backtrail_core::config::Config;
use backtrail_core::paths::Paths;
use backtrail_core::protocol::FolderState;
use inotify::{Event, EventMask, Inotify};
use rustix::event::{poll, PollFd, PollFlags};

use crate::writer::{LastError, Msg};

type Raw = Event<OsString>;

pub struct Collector {
    stop: Option<UnixStream>,
    worker: Option<JoinHandle<()>>,
    folders: Arc<Mutex<Vec<FolderState>>>,
}

impl Collector {
    pub fn start(
        cfg: &Config,
        paths: &Paths,
        output: SyncSender<Msg>,
        error: LastError,
    ) -> Result<Self, String> {
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_default();
        let filter = filter::Filter::new(
            cfg,
            home,
            &[
                paths.config_dir.clone(),
                paths.data_dir.clone(),
                paths.state_dir.clone(),
            ],
        )
        .map_err(|_| "invalid temporary file mask")?;
        let inotify = Inotify::init().map_err(|e| format!("inotify: {e}"))?;
        if let Some(limit) = crate::sysinfo::max_user_watches() {
            tracing::debug!(limit, "configured inotify watch limit");
        }
        let (stop, wake) = UnixStream::pair().map_err(|e| e.to_string())?;
        let mut tree = tree::Tree::new(inotify.watches(), filter, cfg, &paths.data_dir);
        let (tx, rx) = mpsc::sync_channel(32_768);
        let lost = Arc::new(AtomicBool::new(false));
        let reader_loss = Arc::clone(&lost);
        let reader = thread::spawn(move || read_events(inotify, &wake, &tx, &reader_loss));
        tree.refresh();
        let folders = Arc::new(Mutex::new(tree.status()));
        let shared = Arc::clone(&folders);
        let mut journal = journal::Journal::new(cfg, output, error);
        let worker = thread::spawn(move || {
            loop {
                let result = match journal.deadline() {
                    Some(due) => rx.recv_timeout(due.saturating_duration_since(Instant::now())),
                    None => rx.recv().map_err(|_| RecvTimeoutError::Disconnected),
                };
                if lost.swap(false, Ordering::AcqRel) {
                    journal.gap("file reader lost events");
                    journal.clear_moves();
                    tree.rebuild();
                    *shared.lock().unwrap() = tree.status();
                }
                match result {
                    Ok((raw, ts)) => {
                        if raw.mask.contains(EventMask::Q_OVERFLOW) {
                            journal.gap("inotify queue overflow");
                            journal.clear_moves();
                            tree.rebuild();
                        } else {
                            tree.handle(raw, ts, &mut journal);
                        }
                    }
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => break,
                }
                journal.expire(&mut tree, false);
                if tree.take_changed() {
                    *shared.lock().unwrap() = tree.status();
                }
            }
            journal.expire(&mut tree, true);
            let _ = reader.join();
        });
        Ok(Self {
            stop: Some(stop),
            worker: Some(worker),
            folders,
        })
    }

    pub fn status(&self) -> Vec<FolderState> {
        let mut folders = self.folders.lock().unwrap().clone();
        if !self.is_running() {
            for folder in &mut folders {
                folder.active = false;
                folder.note = Some("file collector stopped".into());
            }
        }
        folders
    }

    pub fn is_running(&self) -> bool {
        self.worker
            .as_ref()
            .is_some_and(|worker| !worker.is_finished())
    }
}

impl Drop for Collector {
    fn drop(&mut self) {
        drop(self.stop.take());
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn read_events(
    mut inotify: Inotify,
    wake: &UnixStream,
    sender: &SyncSender<(Raw, i64)>,
    lost: &AtomicBool,
) {
    let mut buffer = vec![0; 64 * 1024];
    loop {
        let mut fds = [
            PollFd::new(&inotify, PollFlags::IN),
            PollFd::new(wake, PollFlags::IN),
        ];
        match poll(&mut fds, None) {
            Ok(_) => {}
            Err(rustix::io::Errno::INTR) => continue,
            Err(_) => break,
        }
        if !fds[1].revents().is_empty() && fds[0].revents().is_empty() {
            return;
        }
        let stopping = !fds[1].revents().is_empty();
        // Bound each drain so a busy directory cannot starve the shutdown socket.
        for _ in 0..32 {
            match inotify.read_events(&mut buffer) {
                Ok(events) => {
                    let ts = backtrail_core::db::now_ms();
                    for event in events {
                        match sender.try_send((event.to_owned(), ts)) {
                            Ok(()) => {}
                            Err(mpsc::TrySendError::Full(_)) => lost.store(true, Ordering::Release),
                            Err(mpsc::TrySendError::Disconnected(_)) => return,
                        }
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) => {
                    lost.store(true, Ordering::Release);
                    return;
                }
            }
        }
        if stopping {
            return;
        }
    }
    lost.store(true, Ordering::Release);
}
