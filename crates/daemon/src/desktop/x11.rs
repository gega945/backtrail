use std::collections::{HashMap, HashSet};
use std::io::{self, Read};
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};

use backtrail_core::config::Config;
use backtrail_core::db::now_ms;
use backtrail_core::events::{AppIdentity, Event};
use backtrail_core::features::Feature;
use regex::RegexSet;
use rustix::event::{poll, PollFd, PollFlags, Timespec};
use x11rb::connection::Connection;
use x11rb::protocol::screensaver::ConnectionExt as _;
use x11rb::protocol::sync::{self, ConnectionExt as _};
use x11rb::protocol::xproto::{
    Atom, AtomEnum, ChangeWindowAttributesAux, ConnectionExt as _, EventMask, Window,
};
use x11rb::protocol::Event as XEvent;
use x11rb::rust_connection::RustConnection;

x11rb::atom_manager! {
    Atoms: AtomCookies {
        _NET_ACTIVE_WINDOW, _NET_CLIENT_LIST, _NET_WM_NAME, _NET_WM_PID,
        WM_NAME, WM_CLASS,
    }
}

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

#[derive(PartialEq, Eq)]
struct Focus {
    window: Window,
    app: AppIdentity,
    title: Option<String>,
    pid: Option<u32>,
}

enum IdleSource {
    Alarm {
        counter: u32,
        enter: u32,
        leave: u32,
    },
    Poll(Instant),
}

pub(super) struct X11 {
    conn: RustConnection,
    root: Window,
    atoms: Atoms,
    watched: Window,
    cfg: Config,
    title_rules: RegexSet,
    focus: Option<(i64, Focus)>,
    focus_open: bool,
    focus_deadline: Option<Instant>,
    apps: HashMap<Window, AppIdentity>,
    idle: Option<IdleSource>,
    idle_start: Option<i64>,
    started: i64,
    paused: bool,
    title_deadline: Option<Instant>,
}

impl X11 {
    pub fn connect(cfg: &Config) -> std::result::Result<Self, String> {
        let title_rules = RegexSet::new(&cfg.exclusions.title_regex)
            .map_err(|_| "invalid window title exclusion expression")?;
        Self::open(cfg, title_rules).map_err(|_| "cannot initialize X11 collection".into())
    }

    fn open(cfg: &Config, title_rules: RegexSet) -> Result<Self> {
        let (conn, screen) = x11rb::connect(None)?;
        let root = conn.setup().roots[screen].root;
        let atoms = Atoms::new(&conn)?.reply()?;
        conn.change_window_attributes(
            root,
            &ChangeWindowAttributesAux::new().event_mask(EventMask::PROPERTY_CHANGE),
        )?
        .check()?;
        let mut this = Self {
            conn,
            root,
            atoms,
            watched: 0,
            cfg: cfg.clone(),
            title_rules,
            focus: None,
            focus_open: false,
            focus_deadline: None,
            apps: HashMap::new(),
            idle: None,
            idle_start: None,
            started: now_ms(),
            paused: false,
            title_deadline: None,
        };
        if cfg.features.contains(Feature::Idle) {
            this.idle = this.install_alarms().ok().or_else(|| {
                this.conn.screensaver_query_info(root).ok()?.reply().ok()?;
                Some(IdleSource::Poll(Instant::now()))
            });
        }
        Ok(this)
    }

    pub fn supports_idle(&self) -> bool {
        self.idle.is_some()
    }

    fn threshold(&self) -> i64 {
        (self.cfg.tuning.idle_threshold_secs.clamp(1, 86_400) * 1000) as i64
    }

    fn install_alarms(&self) -> Result<IdleSource> {
        self.conn.sync_initialize(3, 1)?.reply()?;
        let counter = self
            .conn
            .sync_list_system_counters()?
            .reply()?
            .counters
            .into_iter()
            .find(|c| c.name == b"IDLETIME")
            .ok_or_else(|| io::Error::other("no IDLETIME counter"))?
            .counter;
        let enter = self.conn.generate_id()?;
        let leave = self.conn.generate_id()?;
        for (id, kind) in [
            (enter, sync::TESTTYPE::POSITIVE_TRANSITION),
            (leave, sync::TESTTYPE::NEGATIVE_TRANSITION),
        ] {
            self.conn
                .sync_create_alarm(
                    id,
                    &sync::CreateAlarmAux::new()
                        .counter(counter)
                        .value_type(sync::VALUETYPE::ABSOLUTE)
                        .value(sync::Int64 {
                            hi: 0,
                            lo: self.threshold() as u32,
                        })
                        .test_type(kind)
                        .delta(sync::Int64 { hi: 0, lo: 0 })
                        .events(1),
                )?
                .check()?;
        }
        Ok(IdleSource::Alarm {
            counter,
            enter,
            leave,
        })
    }

    fn property(
        &self,
        window: Window,
        atom: Atom,
        limit: u32,
    ) -> Option<x11rb::protocol::xproto::GetPropertyReply> {
        self.conn
            .get_property(false, window, atom, AtomEnum::ANY, 0, limit)
            .ok()?
            .reply()
            .ok()
    }

    fn identity(&self, window: Window) -> Option<(AppIdentity, Option<u32>)> {
        let property = self.property(window, self.atoms.WM_CLASS, 256)?;
        if property.type_ != u32::from(AtomEnum::STRING)
            || property.format != 8
            || property.bytes_after != 0
        {
            return None;
        }
        let class = property.value.split(|&b| b == 0).rfind(|s| !s.is_empty())?;
        let class = String::from_utf8_lossy(class).into_owned();
        let pid = self
            .property(window, self.atoms._NET_WM_PID, 1)
            .and_then(|p| p.value32()?.next());
        let exe = pid
            .and_then(|pid| std::fs::read_link(format!("/proc/{pid}/exe")).ok())
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default();
        if self
            .cfg
            .exclusions
            .apps
            .iter()
            .any(|s| s.eq_ignore_ascii_case(&class) || s == &exe)
        {
            return None;
        }
        Some((
            AppIdentity {
                name: class.clone(),
                class,
                exe,
            },
            pid,
        ))
    }

    fn current_focus(&self) -> Option<Focus> {
        let window = self.watched;
        if window == 0 {
            return None;
        }
        let (app, pid) = self.identity(window)?;
        let hidden = self.cfg.features.contains(Feature::HideTitles);
        let title = if hidden && self.title_rules.is_empty() {
            None
        } else {
            let property = self.property(window, self.atoms._NET_WM_NAME, 16_384);
            let property = match property {
                Some(p) if p.type_ == 0 => self.property(window, self.atoms.WM_NAME, 16_384),
                other => other,
            };
            // Fail closed if a title cannot be checked in full.
            if property
                .as_ref()
                .is_none_or(|p| p.bytes_after != 0 || (p.type_ != 0 && p.format != 8))
                && !self.title_rules.is_empty()
            {
                return None;
            }
            property
                .filter(|p| p.type_ != 0 && p.format == 8)
                .map(|p| String::from_utf8_lossy(&p.value).into_owned())
        };
        if title
            .as_ref()
            .is_some_and(|title| self.title_rules.is_match(title))
        {
            return None;
        }
        Some(Focus {
            window,
            app,
            title: if hidden { None } else { title },
            pid,
        })
    }

    fn active_changed(&mut self) {
        let window = self
            .property(self.root, self.atoms._NET_ACTIVE_WINDOW, 1)
            .filter(|p| p.type_ == u32::from(AtomEnum::WINDOW))
            .and_then(|p| p.value32()?.next())
            .unwrap_or(0);
        if window == self.watched {
            return;
        }
        if self.watched != 0 && self.watched != self.root {
            let _ = self.conn.change_window_attributes(
                self.watched,
                &ChangeWindowAttributesAux::new().event_mask(EventMask::NO_EVENT),
            );
        }
        self.watched = if window == self.root { 0 } else { window };
        if self.watched != 0 {
            let _ = self.conn.change_window_attributes(
                self.watched,
                &ChangeWindowAttributesAux::new()
                    .event_mask(EventMask::PROPERTY_CHANGE | EventMask::STRUCTURE_NOTIFY),
            );
        }
    }

    fn close_focus(
        &mut self,
        end: i64,
        emit: &mut impl FnMut(Event) -> io::Result<()>,
    ) -> Result<()> {
        self.focus_deadline = None;
        let open = std::mem::take(&mut self.focus_open);
        if let Some((start, focus)) = self.focus.take() {
            let keep = end > start && end.saturating_sub(start) >= self.minimum_ms() as i64;
            if open {
                emit(Event::CloseWindow { start, end, keep })?;
            } else if keep {
                emit(Event::Window {
                    start,
                    end: Some(end),
                    app: focus.app,
                    title: focus.title,
                    pid: focus.pid,
                })?;
            }
        }
        Ok(())
    }

    fn minimum_ms(&self) -> u64 {
        self.cfg.tuning.min_span_secs.min(86_400) * 1000
    }

    fn persist_focus(&mut self, emit: &mut impl FnMut(Event) -> io::Result<()>) -> Result<()> {
        self.focus_deadline = None;
        if let Some((start, focus)) = &self.focus {
            emit(Event::Window {
                start: *start,
                end: None,
                app: focus.app.clone(),
                title: focus.title.clone(),
                pid: focus.pid,
            })?;
            self.focus_open = true;
        }
        Ok(())
    }

    fn update_focus(
        &mut self,
        title_change: bool,
        emit: &mut impl FnMut(Event) -> io::Result<()>,
    ) -> Result<()> {
        let next = if self.paused || self.idle_start.is_some() {
            None
        } else {
            self.current_focus()
        };
        if self.focus.as_ref().map(|(_, focus)| focus) == next.as_ref() {
            self.title_deadline = None;
            return Ok(());
        }
        let now = now_ms();
        if title_change && next.is_some() {
            if let Some((start, _)) = &self.focus {
                let interval = self.cfg.tuning.title_coalesce_secs.min(3600) * 1000;
                let remaining = (interval as i64).saturating_sub(now.saturating_sub(*start));
                if remaining > 0 {
                    self.title_deadline =
                        Some(Instant::now() + Duration::from_millis(remaining as u64));
                    return Ok(());
                }
            }
        }
        self.title_deadline = None;
        self.close_focus(now, emit)?;
        self.focus = next.map(|focus| (now, focus));
        if self.focus.is_some() {
            self.focus_deadline = Some(Instant::now() + Duration::from_millis(self.minimum_ms()));
        }
        Ok(())
    }

    fn update_apps(
        &mut self,
        initial: bool,
        emit: &mut impl FnMut(Event) -> io::Result<()>,
    ) -> Result<()> {
        let Some(property) = self.property(self.root, self.atoms._NET_CLIENT_LIST, 65_536) else {
            return Ok(());
        };
        if property.bytes_after != 0
            || (property.type_ != 0 && property.type_ != u32::from(AtomEnum::WINDOW))
        {
            return Ok(());
        }
        let next: HashMap<_, _> = property
            .value32()
            .into_iter()
            .flatten()
            .filter_map(|window| {
                self.apps
                    .get(&window)
                    .cloned()
                    .or_else(|| self.identity(window).map(|(app, _)| app))
                    .map(|app| (window, app))
            })
            .collect();
        if !initial {
            let before: HashSet<_> = self.apps.values().collect();
            let after: HashSet<_> = next.values().collect();
            let ts = now_ms();
            for (apps, started) in [
                (before.difference(&after), false),
                (after.difference(&before), true),
            ] {
                for app in apps {
                    emit(Event::App {
                        ts,
                        app: (*app).clone(),
                        started,
                    })?;
                }
            }
        }
        self.apps = next;
        Ok(())
    }

    fn idle_value(&self) -> Option<i64> {
        match self.idle.as_ref()? {
            IdleSource::Alarm { counter, .. } => Some(counter_ms(
                self.conn
                    .sync_query_counter(*counter)
                    .ok()?
                    .reply()
                    .ok()?
                    .counter_value,
            )),
            IdleSource::Poll(_) => Some(i64::from(
                self.conn
                    .screensaver_query_info(self.root)
                    .ok()?
                    .reply()
                    .ok()?
                    .ms_since_user_input,
            )),
        }
    }

    fn end_idle(&mut self, end: i64, emit: &mut impl FnMut(Event) -> io::Result<()>) -> Result<()> {
        if let Some(start) = self.idle_start.take() {
            emit(Event::CloseIdle { start, end })?;
        }
        Ok(())
    }

    fn update_idle(
        &mut self,
        value: i64,
        emit: &mut impl FnMut(Event) -> io::Result<()>,
    ) -> Result<()> {
        if self.paused {
            return Ok(());
        }
        let now = now_ms();
        if value >= self.threshold() {
            if self.idle_start.is_none() {
                let start = now.saturating_sub(value).max(self.started);
                self.close_focus(start, emit)?;
                emit(Event::Idle {
                    start,
                    minimum_window_ms: self.minimum_ms() as i64,
                })?;
                self.idle_start = Some(start);
            }
        } else if self.idle_start.is_some() {
            self.end_idle(now.saturating_sub(value), emit)?;
            if self.cfg.features.contains(Feature::ActiveWindow) {
                self.update_focus(false, emit)?;
            }
        }
        Ok(())
    }

    pub fn run(
        mut self,
        wake: &UnixStream,
        mut emit: impl FnMut(Event) -> io::Result<()>,
    ) -> Result<()> {
        let result = self.event_loop(wake, &mut emit);
        self.close_focus(now_ms(), &mut emit)?;
        self.end_idle(now_ms(), &mut emit)?;
        result
    }

    fn event_loop(
        &mut self,
        mut wake: &UnixStream,
        emit: &mut impl FnMut(Event) -> io::Result<()>,
    ) -> Result<()> {
        let windows = self.cfg.features.contains(Feature::ActiveWindow);
        let apps = self.cfg.features.contains(Feature::Apps);
        if apps {
            self.update_apps(true, emit)?;
        }
        if windows {
            self.active_changed();
            self.update_focus(false, emit)?;
        }
        if let Some(value) = self.idle_value() {
            self.update_idle(value, emit)?;
        }
        loop {
            let mut drained = false;
            for _ in 0..256 {
                let Some(event) = self.conn.poll_for_event()? else {
                    drained = true;
                    break;
                };
                match event {
                    XEvent::PropertyNotify(e) if e.window == self.root => {
                        if windows && e.atom == self.atoms._NET_ACTIVE_WINDOW {
                            self.active_changed();
                            self.update_focus(false, emit)?;
                        }
                        if apps && e.atom == self.atoms._NET_CLIENT_LIST {
                            self.update_apps(false, emit)?;
                        }
                    }
                    XEvent::PropertyNotify(e) if windows && e.window == self.watched => {
                        let is_title =
                            e.atom == self.atoms._NET_WM_NAME || e.atom == self.atoms.WM_NAME;
                        if is_title
                            || e.atom == self.atoms.WM_CLASS
                            || e.atom == self.atoms._NET_WM_PID
                        {
                            self.update_focus(is_title, emit)?;
                        }
                    }
                    XEvent::DestroyNotify(e) if windows && e.window == self.watched => {
                        self.watched = 0;
                        self.update_focus(false, emit)?;
                    }
                    XEvent::SyncAlarmNotify(e) => {
                        if matches!(self.idle, Some(IdleSource::Alarm { enter, leave, .. }) if e.alarm == enter || e.alarm == leave)
                        {
                            self.update_idle(counter_ms(e.counter_value), emit)?;
                        }
                    }
                    _ => {}
                }
            }
            let now = Instant::now();
            if self.title_deadline.is_some_and(|due| due <= now) {
                self.title_deadline = None;
                self.update_focus(false, emit)?;
            }
            if self.focus_deadline.is_some_and(|due| due <= now) {
                self.persist_focus(emit)?;
            }
            if matches!(self.idle, Some(IdleSource::Poll(due)) if due <= now) {
                self.idle = Some(IdleSource::Poll(now + Duration::from_secs(15)));
                if let Some(value) = self.idle_value() {
                    self.update_idle(value, emit)?;
                }
            }
            self.conn.flush()?;
            let timer = match self.idle {
                Some(IdleSource::Poll(due)) => Some(due),
                _ => None,
            };
            let timeout = timer
                .into_iter()
                .chain(self.title_deadline)
                .chain(self.focus_deadline)
                .chain((!drained).then(Instant::now))
                .min()
                .map(|due| {
                    let delay = due.saturating_duration_since(Instant::now());
                    Timespec {
                        tv_sec: delay.as_secs() as i64,
                        tv_nsec: i64::from(delay.subsec_nanos()),
                    }
                });
            let mut fds = [
                PollFd::new(self.conn.stream(), PollFlags::IN),
                PollFd::new(wake, PollFlags::IN),
            ];
            // Replies can leave already-buffered notifications in x11rb. Process
            // them before blocking for new bytes on the connection.
            match poll(&mut fds, timeout.as_ref()) {
                Err(rustix::io::Errno::INTR) => continue,
                other => {
                    other?;
                }
            }
            if !fds[1].revents().is_empty() {
                let mut command = [0];
                if wake.read(&mut command)? == 0 || command[0] == 1 {
                    return Ok(());
                }
                let mut timestamp = [0; 8];
                wake.read_exact(&mut timestamp)?;
                let timestamp = i64::from_ne_bytes(timestamp);
                self.paused = command[0] == 2;
                if self.paused {
                    self.close_focus(timestamp, emit)?;
                    self.end_idle(timestamp, emit)?;
                } else if let Some(value) = self.idle_value() {
                    self.started = now_ms();
                    self.update_idle(value, emit)?;
                }
                if windows {
                    self.active_changed();
                    self.update_focus(false, emit)?;
                }
            }
        }
    }
}

fn counter_ms(value: sync::Int64) -> i64 {
    (i64::from(value.hi) << 32) | i64::from(value.lo)
}
