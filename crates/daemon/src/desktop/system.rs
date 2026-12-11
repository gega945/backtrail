use std::io::Write;
use std::os::unix::net::UnixStream;
use std::sync::{mpsc::SyncSender, Mutex};
use std::thread::{self, JoinHandle};

use backtrail_core::db::now_ms;
use backtrail_core::events::{Event, SystemEvent, SystemKind};
use futures_lite::{future, StreamExt};
use zbus::message::Type;
use zbus::zvariant::{OwnedObjectPath, OwnedValue};
use zbus::{Connection, MatchRule, MessageStream, Proxy};

use super::send;
use crate::writer::{LastError, Msg};

const LOGIN: &str = "org.freedesktop.login1";
const MANAGER: &str = "org.freedesktop.login1.Manager";
const SESSION: &str = "org.freedesktop.login1.Session";

#[derive(Default)]
struct State {
    sleeping: bool,
    shutting_down: bool,
    login_locked: bool,
    saver_locked: [bool; 2],
}

impl State {
    fn locked(&self) -> bool {
        self.login_locked || self.saver_locked.iter().any(|&locked| locked)
    }

    fn paused(&self) -> bool {
        self.locked() || self.sleeping || self.shutting_down
    }
}

struct Observer {
    state: Mutex<State>,
    wake: Option<UnixStream>,
    tx: SyncSender<Msg>,
    record: bool,
    history_floor: i64,
}

impl Observer {
    fn update(&self, change: impl FnOnce(&mut State) -> Option<SystemKind>) {
        self.apply(change, true);
    }

    fn initialize_lock(&self, change: impl FnOnce(&mut State)) {
        self.apply(
            |state| {
                change(state);
                None
            },
            false,
        );
    }

    fn apply(
        &self,
        change: impl FnOnce(&mut State) -> Option<SystemKind>,
        record_transition: bool,
    ) {
        let mut state = self.state.lock().unwrap();
        let paused = state.paused();
        let locked = state.locked();
        let event = change(&mut state);
        let ts = now_ms();
        if paused != state.paused() {
            if let Some(wake) = &self.wake {
                let mut wake = wake;
                let mut command = [0; 9];
                command[0] = if state.paused() { 2 } else { 3 };
                command[1..].copy_from_slice(&ts.to_ne_bytes());
                let _ = wake.write_all(&command);
            }
        }
        if let Some(kind) = event.or_else(|| {
            (record_transition && locked != state.locked()).then_some(if state.locked() {
                SystemKind::Lock
            } else {
                SystemKind::Unlock
            })
        }) {
            self.record(kind);
        }
    }

    fn record(&self, kind: SystemKind) {
        self.record_at(kind, now_ms(), None);
    }

    fn record_at(&self, kind: SystemKind, ts: i64, detail: Option<String>) {
        if self.record && ts >= self.history_floor {
            let _ = send(&self.tx, Event::System(SystemEvent { ts, kind, detail }));
        }
    }
}

async fn record_login(observer: &Observer, proxy: &Proxy<'_>, path: &OwnedObjectPath) {
    if !observer.record {
        return;
    }
    if let Ok(timestamp) = proxy.get_property::<u64>("Timestamp").await {
        let ts = (timestamp / 1000) as i64;
        observer.record_at(
            SystemKind::Login,
            ts,
            Some(format!("session {} at {ts}", path.as_str())),
        );
    }
}

fn boot_event() -> Option<SystemEvent> {
    let boot_id = std::fs::read_to_string("/proc/sys/kernel/random/boot_id").ok()?;
    let stat = std::fs::read_to_string("/proc/stat").ok()?;
    let seconds = stat
        .lines()
        .find_map(|line| line.strip_prefix("btime "))?
        .parse::<i64>()
        .ok()?;
    Some(SystemEvent {
        ts: seconds.checked_mul(1000)?,
        kind: SystemKind::Boot,
        detail: Some(boot_id.trim().to_owned()),
    })
}

pub(crate) struct System {
    stop: async_channel::Sender<()>,
    worker: Option<JoinHandle<()>>,
}

impl System {
    pub fn is_running(&self) -> bool {
        self.worker
            .as_ref()
            .is_some_and(|worker| !worker.is_finished())
    }
    pub fn start(
        wake: Option<UnixStream>,
        tx: SyncSender<Msg>,
        error: LastError,
        record: bool,
        history_floor: i64,
    ) -> std::io::Result<Self> {
        let (stop, halted) = async_channel::bounded::<()>(1);
        let worker = thread::Builder::new()
            .name("desktop-dbus".into())
            .spawn(move || {
                let observer = Observer {
                    state: Mutex::new(State::default()),
                    wake,
                    tx,
                    record,
                    history_floor,
                };
                if record {
                    if let Some(event) = boot_event() {
                        observer.record_at(event.kind, event.ts, event.detail);
                    }
                }
                future::block_on(future::race(
                    async {
                        let _ = halted.recv().await;
                    },
                    async {
                        future::zip(
                            async {
                                if logind(&observer).await.is_err() {
                                    *error.lock().unwrap() =
                                        Some("system session signals are unavailable".into());
                                }
                            },
                            async {
                                let Ok(bus) = Connection::session().await else {
                                    return;
                                };
                                future::zip(
                                    saver(
                                        &bus,
                                        &observer,
                                        0,
                                        "org.freedesktop.ScreenSaver",
                                        "/org/freedesktop/ScreenSaver",
                                    ),
                                    saver(
                                        &bus,
                                        &observer,
                                        1,
                                        "org.cinnamon.ScreenSaver",
                                        "/org/cinnamon/ScreenSaver",
                                    ),
                                )
                                .await;
                            },
                        )
                        .await;
                    },
                ));
            })?;
        Ok(Self {
            stop,
            worker: Some(worker),
        })
    }
}

impl Drop for System {
    fn drop(&mut self) {
        self.stop.close();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

async fn logind(observer: &Observer) -> zbus::Result<()> {
    let bus = Connection::system().await?;
    let rule = MatchRule::builder()
        .msg_type(Type::Signal)
        .sender(LOGIN)?
        .path_namespace("/org/freedesktop/login1")?
        .build();
    let mut signals = MessageStream::for_match_rule(rule, &bus, Some(128)).await?;
    let manager = Proxy::new(&bus, LOGIN, "/org/freedesktop/login1", MANAGER).await?;
    let session_id = std::env::var("XDG_SESSION_ID")
        .ok()
        .filter(|id| !id.is_empty());
    let mut path: Option<OwnedObjectPath> = match &session_id {
        Some(id) => manager.call("GetSession", &(id,)).await.ok(),
        None => manager
            .call("GetSessionByPID", &(std::process::id(),))
            .await
            .ok(),
    };
    if let Some(path) = &path {
        if let Ok(proxy) = Proxy::new(&bus, LOGIN, path.as_str(), SESSION).await {
            record_login(observer, &proxy, path).await;
            if let Ok(locked) = proxy.get_property::<bool>("LockedHint").await {
                observer.initialize_lock(|state| {
                    state.login_locked = locked;
                });
            }
        }
    }
    while let Some(message) = signals.next().await {
        let message = message?;
        let header = message.header();
        let body = message.body();
        let Some(member) = header.member().map(|m| m.as_str()) else {
            continue;
        };
        let is_ours = path
            .as_ref()
            .is_some_and(|ours| header.path().is_some_and(|p| p.as_str() == ours.as_str()));
        match (header.interface().map(|i| i.as_str()), member) {
            (Some(MANAGER), "PrepareForSleep") => {
                if let Ok(sleep) = body.deserialize::<bool>() {
                    observer.update(|state| {
                        let changed = state.sleeping != sleep;
                        state.sleeping = sleep;
                        changed.then_some(if sleep {
                            SystemKind::Suspend
                        } else {
                            SystemKind::Resume
                        })
                    });
                }
            }
            (Some(MANAGER), "PrepareForShutdown") => {
                if let Ok(shutdown) = body.deserialize::<bool>() {
                    observer.update(|state| {
                        let changed = !state.shutting_down && shutdown;
                        state.shutting_down = shutdown;
                        changed.then_some(SystemKind::Shutdown)
                    });
                }
            }
            (Some(MANAGER), "SessionNew" | "SessionRemoved") => {
                if let Ok((id, changed)) = body.deserialize::<(String, OwnedObjectPath)>() {
                    if session_id.as_ref() == Some(&id) || path.as_ref() == Some(&changed) {
                        if member == "SessionNew" {
                            if let Ok(proxy) =
                                Proxy::new(&bus, LOGIN, changed.as_str(), SESSION).await
                            {
                                record_login(observer, &proxy, &changed).await;
                            }
                            path = Some(changed);
                        } else {
                            observer.record(SystemKind::Logout);
                        }
                    }
                }
            }
            (Some("org.freedesktop.DBus.Properties"), "PropertiesChanged") if is_ours => {
                if let Ok((interface, fields, _)) = body.deserialize::<(
                    String,
                    std::collections::HashMap<String, OwnedValue>,
                    Vec<String>,
                )>() {
                    if interface == SESSION {
                        if let Some(locked) = fields
                            .get("LockedHint")
                            .and_then(|v| bool::try_from(v).ok())
                        {
                            observer.update(|state| {
                                state.login_locked = locked;
                                None
                            });
                        }
                    }
                }
            }
            _ => {}
        }
    }
    Ok(())
}

async fn saver(bus: &Connection, observer: &Observer, index: usize, name: &str, path: &str) {
    let Ok(proxy) = Proxy::new(bus, name, path, name).await else {
        return;
    };
    let Ok(mut signals) = proxy.receive_signal("ActiveChanged").await else {
        return;
    };
    let update = |locked| {
        observer.update(|state| {
            state.saver_locked[index] = locked;
            None
        })
    };
    // Don't activate a screensaver service merely to read its current state.
    if let Ok(Some(locked)) = proxy
        .call_with_flags::<_, _, bool>(
            "GetActive",
            zbus::proxy::MethodFlags::NoAutoStart.into(),
            &(),
        )
        .await
    {
        observer.initialize_lock(|state| state.saver_locked[index] = locked);
    }
    while let Some(signal) = signals.next().await {
        if let Ok(locked) = signal.body().deserialize::<bool>() {
            update(locked);
        }
    }
}
