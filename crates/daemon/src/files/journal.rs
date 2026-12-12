use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{SyncSender, TrySendError};
use std::time::{Duration, Instant};

use backtrail_core::config::Config;
use backtrail_core::db::now_ms;
use backtrail_core::events::{Event, FileEvent, FileOp, SystemEvent, SystemKind};
use backtrail_core::features::Feature;

use super::tree::Tree;
use crate::writer::{LastError, Msg};

struct Move {
    path: PathBuf,
    dir: bool,
    ts: i64,
    due: Instant,
    trash: bool,
}

struct Window {
    due: Instant,
    events: Vec<FileEvent>,
    count: i64,
    latest: i64,
}

pub struct Journal {
    output: SyncSender<Msg>,
    error: LastError,
    detect: bool,
    deletion_log: bool,
    moves: HashMap<u32, Move>,
    deletes: HashMap<PathBuf, Move>,
    recent_trash: HashMap<PathBuf, Instant>,
    coalesce: Duration,
    recent: HashMap<PathBuf, (Instant, Option<FileEvent>)>,
    storm_window: Duration,
    threshold: usize,
    windows: HashMap<PathBuf, Window>,
    lost: bool,
    next_deadline: Option<Instant>,
}

impl Journal {
    pub fn new(cfg: &Config, output: SyncSender<Msg>, error: LastError) -> Self {
        Self {
            output,
            error,
            detect: cfg.features.contains(Feature::MoveDetection),
            deletion_log: cfg.features.contains(Feature::DeletionLog),
            moves: HashMap::new(),
            deletes: HashMap::new(),
            recent_trash: HashMap::new(),
            coalesce: Duration::from_secs(cfg.tuning.modify_coalesce_secs.min(3600)),
            recent: HashMap::new(),
            storm_window: Duration::from_secs(cfg.tuning.storm_window_secs.clamp(1, 3600)),
            threshold: cfg.tuning.storm_threshold.clamp(1, 100_000) as usize,
            windows: HashMap::new(),
            lost: false,
            next_deadline: None,
        }
    }

    fn schedule(&mut self, due: Instant) {
        self.next_deadline = Some(self.next_deadline.map_or(due, |current| current.min(due)));
    }

    pub fn deadline(&self) -> Option<Instant> {
        self.next_deadline
    }

    pub fn send(&mut self, event: Event) {
        if matches!(
            self.output.try_send(Msg::Event(event)),
            Err(TrySendError::Full(_))
        ) {
            self.lost = true;
            self.schedule(Instant::now() + Duration::from_millis(250));
            *self.error.lock().unwrap() = Some("file events lost: database queue full".into());
        }
    }

    pub fn gap(&mut self, reason: &str) {
        self.send(Event::System(SystemEvent {
            ts: now_ms(),
            kind: SystemKind::Gap,
            detail: Some(reason.into()),
        }));
    }

    pub fn gap_between(&mut self, start: i64, end: i64) {
        self.send(Event::System(SystemEvent {
            ts: start,
            kind: SystemKind::Gap,
            detail: Some(format!(
                "{{\"from\":{start},\"to\":{end},\"reason\":\"watch root unavailable\"}}"
            )),
        }));
    }

    pub fn direct(
        &mut self,
        op: FileOp,
        path: PathBuf,
        old_path: Option<PathBuf>,
        is_dir: bool,
        ts: i64,
    ) {
        self.send(Event::File(FileEvent {
            ts,
            op,
            path,
            old_path,
            is_dir,
            count: None,
        }));
    }

    fn stage(&mut self, tree: &Tree, event: FileEvent, first_seen: Instant) {
        let Some(root) = tree.root(&event.path) else {
            return;
        };
        let window = self
            .windows
            .entry(root.to_owned())
            .or_insert_with(|| Window {
                due: first_seen + self.storm_window,
                events: Vec::new(),
                count: 0,
                latest: event.ts,
            });
        window.count += 1;
        window.latest = event.ts;
        if window.count <= self.threshold as i64 {
            window.events.push(event);
        } else {
            window.events.clear();
        }
        let due = window.due;
        self.schedule(due);
    }

    pub fn activity(&mut self, tree: &Tree, op: FileOp, path: PathBuf, is_dir: bool, ts: i64) {
        if op == FileOp::Create {
            self.flush_recent(tree, &path);
            self.recent_trash.remove(&path);
        }
        let event = FileEvent {
            ts,
            op,
            path: path.clone(),
            old_path: None,
            is_dir,
            count: None,
        };
        if !is_dir && !self.coalesce.is_zero() {
            if op == FileOp::Modify {
                if let Some((_, pending)) = self.recent.get_mut(&path) {
                    if let Some(pending) = pending {
                        pending.ts = ts;
                    }
                    return;
                }
            }
            let due = Instant::now() + self.coalesce;
            self.schedule(due);
            if op == FileOp::Modify {
                self.recent.insert(path, (due, Some(event)));
                return;
            }
            self.recent.insert(path, (due, None));
        }
        self.stage(tree, event, Instant::now());
    }

    pub fn flush_recent(&mut self, tree: &Tree, path: &Path) {
        if let Some((due, Some(event))) = self.recent.remove(path) {
            self.stage(tree, event, due - self.coalesce);
        }
    }

    pub fn from(&mut self, cookie: u32, path: PathBuf, dir: bool, ts: i64) {
        let due = Instant::now() + Duration::from_millis(250);
        self.moves.insert(
            cookie,
            Move {
                path,
                dir,
                ts,
                due,
                trash: false,
            },
        );
        self.schedule(due);
    }

    pub fn record_trash_departure(&mut self, cookie: u32, path: PathBuf, dir: bool, ts: i64) {
        self.from(cookie, path, dir, ts);
        self.moves.get_mut(&cookie).unwrap().trash = true;
    }

    pub fn departing(&self, path: &Path) -> bool {
        self.moves
            .values()
            .any(|m| m.dir && !m.trash && path.starts_with(&m.path))
    }

    pub fn clear_moves(&mut self) {
        self.moves.clear();
    }

    pub fn root_returned(&mut self, root: &Path) {
        let departures: Vec<_> = self
            .moves
            .extract_if(|_, m| m.dir && !m.trash && m.path == root)
            .map(|(_, m)| m)
            .collect();
        for departure in departures {
            self.direct(
                if self.detect {
                    FileOp::MoveOut
                } else {
                    FileOp::MovedFrom
                },
                departure.path,
                None,
                true,
                departure.ts,
            );
        }
    }

    pub fn consume_trash_source(&mut self, cookie: u32, original: &Path) {
        if self
            .moves
            .get(&cookie)
            .is_some_and(|m| !m.trash && m.path == original)
        {
            self.moves.remove(&cookie);
            return;
        }
        if self.deletes.remove(original).is_none() {
            let due = Instant::now() + Duration::from_millis(750);
            self.recent_trash.insert(original.to_owned(), due);
            self.schedule(due);
        }
        self.moves.retain(|_, m| m.trash || m.path != original);
    }

    pub fn deleted(&mut self, path: PathBuf, dir: bool, ts: i64) {
        if self.recent_trash.remove(&path).is_some() {
            return;
        }
        if self.deletion_log {
            let due = Instant::now() + Duration::from_millis(750);
            let previous = self.deletes.insert(
                path.clone(),
                Move {
                    path,
                    dir,
                    ts,
                    due,
                    trash: false,
                },
            );
            // A second deletion of the same path is a separate event.
            if let Some(previous) = previous {
                self.direct(
                    FileOp::Delete,
                    previous.path,
                    None,
                    previous.dir,
                    previous.ts,
                );
            }
            self.schedule(due);
        } else {
            self.direct(FileOp::Delete, path, None, dir, ts);
        }
    }

    pub fn to(&mut self, cookie: u32, path: PathBuf, dir: bool, ts: i64, tree: &mut Tree) {
        let target = tree.filter.allowed(&path, dir);
        if target && !dir {
            self.flush_recent(tree, &path);
            self.recent_trash.remove(&path);
        }
        let Some(source) = self.moves.remove(&cookie) else {
            if target {
                tree.move_tree(&path, &path, dir, true);
                self.direct(
                    if self.detect {
                        FileOp::MoveIn
                    } else {
                        FileOp::MovedTo
                    },
                    path,
                    None,
                    dir,
                    ts,
                );
            }
            return;
        };
        if source.trash {
            if target {
                tree.move_tree(&path, &path, dir, true);
                self.send(Event::TrashRestored(FileEvent {
                    ts,
                    op: FileOp::Move,
                    path,
                    old_path: Some(source.path),
                    is_dir: dir,
                    count: None,
                }));
            }
            return;
        }
        let visible = tree.filter.allowed(&source.path, dir);
        let excluded = tree.filter.excluded(&source.path);
        let existed = tree.move_tree(&source.path, &path, dir, target);
        match (visible, target) {
            (true, true) if self.detect => {
                self.direct(FileOp::Move, path, Some(source.path), dir, ts)
            }
            (true, true) => {
                self.direct(FileOp::MovedFrom, source.path, None, dir, source.ts);
                self.direct(FileOp::MovedTo, path, None, dir, ts);
            }
            (true, false) => self.direct(
                if self.detect {
                    FileOp::MoveOut
                } else {
                    FileOp::MovedFrom
                },
                source.path,
                None,
                dir,
                source.ts,
            ),
            (false, true) if !dir && !excluded => self.activity(
                tree,
                if existed {
                    FileOp::Modify
                } else {
                    FileOp::Create
                },
                path,
                dir,
                ts,
            ),
            (false, true) => self.direct(
                if self.detect {
                    FileOp::MoveIn
                } else {
                    FileOp::MovedTo
                },
                path,
                None,
                dir,
                ts,
            ),
            (false, false) => {}
        }
    }

    pub fn expire(&mut self, tree: &mut Tree, all: bool) {
        let now = Instant::now();
        if !all && self.next_deadline.is_none_or(|due| due > now) {
            return;
        }
        self.next_deadline = None;
        if std::mem::take(&mut self.lost) {
            self.gap("database queue overflow");
        }
        self.recent_trash.retain(|_, due| !all && *due > now);
        let deletes: Vec<_> = self
            .deletes
            .extract_if(|_, item| all || item.due <= now)
            .map(|(_, item)| item)
            .collect();
        for item in deletes {
            self.direct(FileOp::Delete, item.path, None, item.dir, item.ts);
        }
        let expired: Vec<_> = self
            .moves
            .iter()
            .filter(|(_, m)| all || m.due <= now)
            .map(|(&cookie, _)| cookie)
            .collect();
        for cookie in expired {
            let source = self.moves.remove(&cookie).unwrap();
            if source.trash {
                continue;
            }
            if source.dir {
                tree.remove(&source.path);
            }
            if tree.filter.allowed(&source.path, source.dir) {
                self.direct(
                    if self.detect {
                        FileOp::MoveOut
                    } else {
                        FileOp::MovedFrom
                    },
                    source.path,
                    None,
                    source.dir,
                    source.ts,
                );
            }
        }
        let mut pending = Vec::new();
        self.recent.retain(|_, (due, event)| {
            if !all && *due > now {
                return true;
            }
            if let Some(event) = event.take() {
                pending.push((event, *due - self.coalesce));
            }
            false
        });
        for (event, first_seen) in pending {
            self.stage(tree, event, first_seen);
        }
        let roots: Vec<_> = self
            .windows
            .iter()
            .filter(|(_, w)| all || w.due <= now)
            .map(|(p, _)| p.clone())
            .collect();
        for path in roots {
            let window = self.windows.remove(&path).unwrap();
            if window.count > self.threshold as i64 {
                self.send(Event::File(FileEvent {
                    ts: window.latest,
                    op: FileOp::Bulk,
                    path,
                    old_path: None,
                    is_dir: true,
                    count: Some(window.count),
                }));
            } else {
                for event in window.events {
                    self.send(Event::File(event));
                }
            }
        }
        if let Some(due) = self
            .moves
            .values()
            .map(|m| m.due)
            .chain(self.recent.values().map(|(due, _)| *due))
            .chain(self.windows.values().map(|w| w.due))
            .chain(self.deletes.values().map(|m| m.due))
            .chain(self.recent_trash.values().copied())
            .min()
        {
            self.schedule(due);
        }
    }
}
