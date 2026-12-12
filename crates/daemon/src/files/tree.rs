use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use backtrail_core::config::Config;
use backtrail_core::events::{Event, FileEvent, FileOp};
use backtrail_core::features::Feature;
use backtrail_core::protocol::FolderState;
use inotify::{EventMask as E, WatchDescriptor, WatchMask as W, Watches};

use super::{filter, journal::Journal, trash, Raw};

pub struct Tree {
    watches: Watches,
    pub filter: filter::Filter,
    roots: Vec<PathBuf>,
    trash: Vec<(PathBuf, Option<PathBuf>)>,
    watch_trash: bool,
    dirs: HashMap<WatchDescriptor, PathBuf>,
    known: HashSet<PathBuf>,
    failures: HashMap<PathBuf, &'static str>,
    missing: HashMap<PathBuf, i64>,
    changed: bool,
}

impl Tree {
    pub fn new(watches: Watches, filter: filter::Filter, cfg: &Config, data_dir: &Path) -> Self {
        Self {
            watches,
            filter,
            roots: cfg.watch.folders.clone(),
            trash: trash::locations(&cfg.watch.folders, data_dir),
            watch_trash: cfg.features.contains(Feature::DeletionLog),
            dirs: HashMap::new(),
            known: HashSet::new(),
            failures: HashMap::new(),
            missing: HashMap::new(),
            changed: true,
        }
    }

    pub fn root(&self, path: &Path) -> Option<&Path> {
        self.roots
            .iter()
            .filter(|root| path.starts_with(root))
            .min_by_key(|root| root.components().count())
            .map(PathBuf::as_path)
    }

    pub fn status(&self) -> Vec<FolderState> {
        self.roots
            .iter()
            .map(|p| {
                let failure = self.failures.get(p).copied();
                let active = self.dirs.values().any(|dir| dir == p);
                FolderState {
                    path: p.to_string_lossy().into_owned(),
                    active,
                    note: failure
                        .or((!active).then_some("folder unavailable"))
                        .map(str::to_owned),
                }
            })
            .collect()
    }

    pub fn take_changed(&mut self) -> bool {
        std::mem::take(&mut self.changed)
    }

    fn watch(&mut self, path: &Path) -> bool {
        let mask = W::CREATE
            | W::DELETE
            | W::CLOSE_WRITE
            | W::MOVED_FROM
            | W::MOVED_TO
            | W::MOVE_SELF
            | W::DELETE_SELF
            | W::ONLYDIR
            | W::DONT_FOLLOW;
        match self.watches.add(path, mask) {
            Ok(wd) => {
                self.dirs.insert(wd, path.to_owned());
                true
            }
            Err(err) => {
                if let Some(root) = self.root(path).map(Path::to_owned) {
                    let note =
                        if err.raw_os_error() == Some(rustix::io::Errno::NOSPC.raw_os_error()) {
                            "inotify watch limit reached; check fs.inotify.max_user_watches"
                        } else {
                            "could not watch part of the folder"
                        };
                    self.failures.insert(root, note);
                    self.changed = true;
                }
                false
            }
        }
    }

    pub fn refresh(&mut self) {
        for (wd, path) in self.dirs.clone() {
            if !path.is_dir() || !filter::valid_root(&path) {
                self.dirs.remove(&wd);
                let _ = self.watches.remove(wd);
            }
        }
        self.known.clear();
        self.failures.clear();
        for root in self.roots.clone() {
            if !filter::valid_root(&root) || !self.filter.allowed(&root, true) {
                self.failures.insert(root, "folder is excluded or invalid");
                continue;
            }
            if let Some(parent) = root.ancestors().skip(1).find(|path| {
                path.is_dir() && filter::valid_root(path) && !self.filter.excluded(path)
            }) {
                self.watch(parent);
            }
            self.scan(&root);
        }
        for (files, _) in self.trash.clone() {
            if !self.watch_trash || self.filter.excluded(&files) {
                continue;
            }
            if let Some(dir) = files
                .ancestors()
                .find(|p| filter::valid_root(p) && p.is_dir())
            {
                self.watch(dir);
            }
            // If the trash already exists, keep its parent watched for replacement.
            if let Some(parent) = files
                .parent()
                .filter(|p| filter::valid_root(p) && p.is_dir())
            {
                self.watch(parent);
            }
        }
        self.changed = true;
    }

    pub fn rebuild(&mut self) {
        for (descriptor, _) in self.dirs.drain() {
            let _ = self.watches.remove(descriptor);
        }
        self.refresh();
    }

    fn scan(&mut self, path: &Path) -> Vec<(PathBuf, bool)> {
        let mut found = Vec::new();
        let mut stack = vec![path.to_owned()];
        while let Some(dir) = stack.pop() {
            if !dir.symlink_metadata().is_ok_and(|m| m.is_dir())
                || !filter::valid_root(&dir)
                || !self.filter.allowed(&dir, true)
                || self
                    .trash
                    .iter()
                    .any(|(files, _)| files.parent().is_some_and(|p| dir.starts_with(p)))
                || !self.watch(&dir)
            {
                continue;
            }
            let Ok(entries) = fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let Ok(kind) = entry.file_type() else {
                    continue;
                };
                let path = entry.path();
                if !self.filter.allowed(&path, kind.is_dir()) || self.in_trash(&path) {
                    continue;
                }
                if self.known.insert(path.clone()) {
                    found.push((path.clone(), kind.is_dir()));
                }
                if kind.is_dir() {
                    stack.push(path);
                }
            }
        }
        found
    }

    fn in_trash(&self, path: &Path) -> bool {
        self.trash
            .iter()
            .any(|(files, _)| files.parent().is_some_and(|base| path.starts_with(base)))
    }

    pub fn remove(&mut self, path: &Path) {
        self.known.retain(|p| !p.starts_with(path));
        self.dirs.retain(|wd, p| {
            if !p.starts_with(path) {
                return true;
            }
            let _ = self.watches.remove(wd.clone());
            false
        });
        self.changed = true;
    }

    pub fn move_tree(&mut self, source: &Path, target: &Path, is_dir: bool, allowed: bool) -> bool {
        let existed = self.known.contains(target);
        if !allowed {
            if is_dir {
                self.remove(source);
            } else {
                self.known.remove(source);
            }
            return existed;
        }
        if is_dir {
            let was_watched = source != target && self.dirs.values().any(|p| p == source);
            for p in self.dirs.values_mut() {
                if let Ok(suffix) = p.strip_prefix(source) {
                    *p = target.join(suffix);
                }
            }
            let moved: Vec<_> = self
                .known
                .iter()
                .filter_map(|p| {
                    p.strip_prefix(source)
                        .ok()
                        .map(|s| (p.clone(), target.join(s)))
                })
                .collect();
            for (old, new) in moved {
                self.known.remove(&old);
                if self.filter.allowed(&new, false) {
                    self.known.insert(new);
                }
            }
            self.dirs.retain(|wd, path| {
                if path.starts_with(target) && !self.filter.allowed(path, true) {
                    let _ = self.watches.remove(wd.clone());
                    false
                } else {
                    true
                }
            });
            for (found, _) in self.scan(target) {
                if was_watched {
                    // A CREATE for this entry may already be queued on an existing watch.
                    self.known.remove(&found);
                }
            }
        } else {
            self.known.remove(source);
        }
        self.known.insert(target.to_owned());
        existed
    }

    pub fn handle(&mut self, raw: Raw, ts: i64, journal: &mut Journal) {
        let Some(dir) = self.dirs.get(&raw.wd).cloned() else {
            return;
        };
        let mask = raw.mask;
        let Some(name) = raw.name else {
            if mask.intersects(E::DELETE_SELF | E::UNMOUNT | E::IGNORED)
                || (mask.contains(E::MOVE_SELF)
                    && self.roots.iter().any(|root| root.starts_with(&dir))
                    && !dir.is_dir())
            {
                let affected: Vec<_> = self
                    .roots
                    .iter()
                    .filter(|p| p.starts_with(&dir))
                    .cloned()
                    .collect();
                self.remove(&dir);
                for root in affected {
                    self.missing.entry(root).or_insert(ts);
                    journal.gap("watch root became unavailable");
                }
                self.refresh();
            }
            return;
        };
        let path = dir.join(name);
        let is_dir = mask.contains(E::ISDIR);
        if let Some((_, mount)) = self.trash.iter().find(|(files, _)| files == &dir) {
            if !self.watch_trash || self.filter.excluded(&dir) {
                return;
            }
            if mask.intersects(E::CREATE | E::MOVED_TO) {
                if let Some(original) = trash::original(&path, mount.as_deref())
                    .filter(|p| self.root(p).is_some() && self.filter.allowed(p, is_dir))
                {
                    journal.consume_trash_source(raw.cookie, &original);
                    if is_dir {
                        self.remove(&original);
                    } else {
                        self.known.remove(&original);
                    }
                    journal.send(Event::Trashed(FileEvent {
                        ts,
                        op: FileOp::Trash,
                        path,
                        old_path: Some(original),
                        is_dir,
                        count: None,
                    }));
                }
            } else if mask.contains(E::DELETE) {
                journal.send(Event::TrashPurged {
                    entry: path,
                    ts,
                    is_dir,
                });
            } else if mask.contains(E::MOVED_FROM) {
                journal.record_trash_departure(raw.cookie, path, is_dir, ts);
            }
            return;
        }
        if self.in_trash(&path) {
            if self.watch_trash && is_dir && mask.intersects(E::CREATE | E::MOVED_TO) {
                self.refresh();
            }
            return;
        }
        if is_dir
            && self.watch_trash
            && mask.intersects(E::CREATE | E::MOVED_TO)
            && self.trash.iter().any(|(files, _)| files.starts_with(&path))
        {
            self.refresh();
        }
        if is_dir && mask.intersects(E::DELETE | E::MOVED_FROM) {
            let removed: Vec<_> = self
                .roots
                .iter()
                .filter(|root| root.starts_with(&path))
                .cloned()
                .collect();
            for root in removed {
                self.remove(&root);
                if self.missing.insert(root, ts).is_none() {
                    journal.gap("watch root became unavailable");
                }
            }
        }
        let recover: Vec<_> = self
            .roots
            .iter()
            .filter(|r| r.starts_with(&path) && !self.dirs.values().any(|p| p == *r))
            .cloned()
            .collect();
        if !recover.is_empty() && mask.intersects(E::CREATE | E::MOVED_TO) {
            self.refresh();
            for root in recover {
                if self.dirs.values().any(|p| p == &root) {
                    journal.root_returned(&root);
                    if let Some(start) = self.missing.remove(&root) {
                        journal.gap_between(start, ts);
                    }
                }
            }
        }
        if self.root(&path).is_none() {
            return;
        }
        if journal.departing(&dir) || !self.filter.allowed(&dir, true) {
            return;
        }
        if mask.contains(E::MOVED_FROM) {
            if !is_dir {
                journal.flush_recent(self, &path);
                self.known.remove(&path);
            }
            journal.from(raw.cookie, path, is_dir, ts);
            return;
        }
        if mask.contains(E::MOVED_TO) {
            journal.to(raw.cookie, path, is_dir, ts, self);
            return;
        }
        if !self.filter.allowed(&path, is_dir) {
            return;
        }
        if mask.contains(E::CREATE) {
            if self.known.insert(path.clone()) {
                journal.activity(self, FileOp::Create, path.clone(), is_dir, ts);
            }
            if is_dir {
                for (child, child_dir) in self.scan(&path) {
                    journal.activity(self, FileOp::Create, child, child_dir, ts);
                }
            }
        } else if mask.contains(E::DELETE) {
            if is_dir {
                self.remove(&path);
            } else {
                journal.flush_recent(self, &path);
                self.known.remove(&path);
            }
            journal.deleted(path, is_dir, ts);
        } else if mask.contains(E::CLOSE_WRITE) && !is_dir {
            journal.activity(self, FileOp::Modify, path, false, ts);
        }
    }
}
