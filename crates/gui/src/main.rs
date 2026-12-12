mod monitor;
mod removed;
mod settings;
mod setup;
mod text;
mod timeline;

use std::path::Path;
use std::sync::mpsc::{self, Receiver, Sender};

use backtrail_core::config::Config;
use backtrail_core::db;
use backtrail_core::i18n::Lang;
use backtrail_core::paths::Paths;
use backtrail_core::protocol::Status;
use backtrail_core::search::{self, History, Hit, RESULT_LIMIT};
use backtrail_core::timeline::{self as journal, Range, Snapshot};
use eframe::egui;
use time::macros::format_description;

enum Query {
    Find(String),
    History(i64),
    Start { folder: String, term: String },
    Stop(String),
    Timeline(Range),
    Removed(Option<(i64, i64)>),
    Settings(settings::Action),
}

struct Update {
    answer: Answer,
    service: Option<Result<Option<Status>, String>>,
    action_error: Option<String>,
}

fn perform(paths: &Paths, request: Query) -> Update {
    let (request, action_error) = match request {
        Query::Settings(action) => return settings::perform(paths, action),
        Query::Start { folder, term } => (Query::Find(term), monitor::start(paths, &folder).err()),
        Query::Stop(term) => (Query::Find(term), monitor::stop(paths).err()),
        other => (other, None),
    };
    let service = matches!(request, Query::Find(_)).then(|| monitor::status(paths));
    Update {
        answer: query(&paths.db_file(), request),
        service,
        action_error,
    }
}

enum Answer {
    NoDatabase,
    Found(Vec<Hit>),
    History(Option<History>),
    Timeline(Box<Snapshot>),
    Removed(Vec<search::Entry>),
    Settings(settings::Outcome),
    Error(String),
}

fn query(path: &Path, query: Query) -> Answer {
    match db::open_readonly(path) {
        Ok(Some(conn)) => match query {
            Query::Find(term) if term.trim().is_empty() => search::recent(&conn).map(Answer::Found),
            Query::Find(term) => search::find(&conn, &term).map(Answer::Found),
            Query::History(id) => search::history(&conn, id).map(Answer::History),
            Query::Timeline(range) => journal::load(&conn, range, db::now_ms())
                .map(Box::new)
                .map(Answer::Timeline),
            Query::Removed(before) => search::deletions(&conn, before).map(Answer::Removed),
            _ => unreachable!("service actions are handled in perform"),
        }
        .unwrap_or_else(|e| Answer::Error(e.to_string())),
        Ok(None) => Answer::NoDatabase,
        Err(e) => Answer::Error(e.to_string()),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Search,
    Timeline,
    Removed,
    Settings,
}

struct Backtrail {
    lang: Lang,
    term: String,
    hits: Vec<Hit>,
    selected: Option<usize>,
    history: Option<History>,
    empty: bool,
    missing: bool,
    no_db: bool,
    busy: bool,
    error: Option<String>,
    service: Option<Result<Option<Status>, String>>,
    action_error: Option<String>,
    folder: String,
    recent: bool,
    tab: Tab,
    timeline: timeline::Timeline,
    removed: removed::Removed,
    settings: settings::Settings,
    setup: Option<setup::Setup>,
    requests: Sender<Query>,
    answers: Receiver<Update>,
}

impl Backtrail {
    fn new(
        paths: Paths,
        lang: Lang,
        setup: Option<setup::Setup>,
        ctx: egui::Context,
    ) -> std::io::Result<Self> {
        let (requests, pending) = mpsc::channel();
        let (reply, answers) = mpsc::channel();
        std::thread::Builder::new()
            .name("journal-search".into())
            .spawn(move || {
                while let Ok(request) = pending.recv() {
                    if reply.send(perform(&paths, request)).is_err() {
                        break;
                    }
                    ctx.request_repaint();
                }
            })?;
        let mut app = Self {
            lang,
            term: String::new(),
            hits: Vec::new(),
            selected: None,
            history: None,
            empty: false,
            missing: false,
            no_db: false,
            busy: false,
            error: None,
            service: None,
            action_error: None,
            folder: String::new(),
            recent: true,
            tab: Tab::Search,
            timeline: timeline::Timeline::new(),
            removed: removed::Removed::default(),
            settings: settings::Settings::default(),
            setup,
            requests,
            answers,
        };
        if app.setup.is_none() {
            app.find();
        }
        Ok(app)
    }

    fn request(&mut self, query: Query) {
        self.error = None;
        self.busy = self.requests.send(query).is_ok();
        if !self.busy {
            self.error = Some(String::new());
        }
    }

    fn find(&mut self) {
        self.refresh(Query::Find(self.term.clone()));
    }

    fn refresh(&mut self, request: Query) {
        self.action_error = None;
        self.recent = self.term.trim().is_empty();
        self.hits.clear();
        self.selected = None;
        self.history = None;
        self.missing = false;
        self.request(request);
    }

    fn receive(&mut self) {
        let update = match self.answers.try_recv() {
            Ok(update) => update,
            Err(mpsc::TryRecvError::Disconnected) if self.busy => {
                self.busy = false;
                self.error = Some("Background worker stopped".into());
                self.action_error = self.error.clone();
                return;
            }
            Err(_) => return,
        };
        self.busy = false;
        if let Some(service) = update.service {
            self.service = Some(service);
            self.action_error = update.action_error;
        }
        match update.answer {
            Answer::Found(hits) => {
                self.no_db = false;
                self.empty = hits.is_empty() && !self.recent;
                self.hits = hits;
                if self.hits.len() == 1 {
                    self.select(0);
                }
            }
            Answer::History(history) => {
                self.missing = history.is_none();
                self.history = history;
            }
            Answer::Timeline(snapshot) => {
                self.no_db = false;
                self.timeline.snapshot = Some(*snapshot);
            }
            Answer::Removed(rows) => {
                self.no_db = false;
                self.removed.rows = rows;
            }
            Answer::Settings(outcome) => {
                if let Some(config) = outcome.config {
                    if let Ok(config) = &config {
                        self.lang = config
                            .ui
                            .language
                            .as_deref()
                            .and_then(Lang::from_code)
                            .unwrap_or_else(Lang::system);
                    }
                    self.settings.load(config);
                }
                if let Some(summary) = outcome.wipe_summary {
                    self.settings.preview_wipe(summary);
                }
                if outcome.wiped {
                    self.hits.clear();
                    self.history = None;
                    self.selected = None;
                    self.timeline.begin();
                    self.removed.rows.clear();
                    self.settings.wiped = true;
                }
                if outcome.setup_finished {
                    self.setup = None;
                    if self.tab == Tab::Search && self.action_error.is_none() {
                        self.find();
                    } else if self.tab == Tab::Search {
                        self.no_db = true;
                    }
                }
            }
            Answer::NoDatabase => {
                self.no_db = true;
                self.hits.clear();
            }
            Answer::Error(error) => self.error = Some(error),
        }
    }

    fn show_monitor(&mut self, ui: &mut egui::Ui) {
        use text::local;
        let lang = self.lang;
        let t = |ru, en| local(lang, ru, en);
        match &self.service {
            Some(Ok(Some(status))) => {
                if status.folders.iter().any(|folder| folder.active) {
                    ui.label(t("Запись файлов включена", "File monitoring is on"));
                } else {
                    ui.label(t(
                        "Служба запущена, но нет активных папок",
                        "The service is running, but no folders are active",
                    ));
                }
                for folder in &status.folders {
                    ui.label(format!(
                        "{}  {}",
                        if folder.active {
                            t("Активна:", "Active:")
                        } else {
                            t("Неактивна:", "Inactive:")
                        },
                        folder.path
                    ))
                    .on_hover_text(folder.note.as_deref().unwrap_or_default());
                }
                if status.db_size_warning {
                    ui.label(format!(
                        "{} {:.1} MiB",
                        t(
                            "Журнал превысил порог размера:",
                            "The journal exceeded its size warning threshold:"
                        ),
                        status.db_size_bytes as f64 / 1_048_576.0,
                    ));
                }
                if let Some(error) = &status.last_error {
                    ui.label(t(
                        "Служба сообщила об ошибке",
                        "The service reported an error",
                    ))
                    .on_hover_text(error);
                }
            }
            Some(Ok(None)) => {
                ui.label(t("Служба не запущена", "The service is not running"));
            }
            Some(Err(error)) => {
                ui.label(t(
                    "Не удалось проверить службу",
                    "Could not check the service",
                ))
                .on_hover_text(error);
            }
            None => {}
        }
        let running = matches!(self.service, Some(Ok(Some(_))));
        ui.horizontal_wrapped(|ui| {
            ui.add_enabled(
                !self.busy,
                egui::TextEdit::singleline(&mut self.folder)
                    .hint_text(t("Полный путь к папке", "Absolute folder path"))
                    .desired_width(270.0),
            );
            if ui
                .add_enabled(
                    !self.busy && !self.folder.trim().is_empty(),
                    egui::Button::new(t("Наблюдать за папкой", "Monitor folder")),
                )
                .clicked()
            {
                self.refresh(Query::Start {
                    folder: self.folder.trim().to_owned(),
                    term: self.term.clone(),
                });
            }
            if running
                && ui
                    .add_enabled(
                        !self.busy,
                        egui::Button::new(t("Остановить службу", "Stop service")),
                    )
                    .clicked()
            {
                self.refresh(Query::Stop(self.term.clone()));
            }
        });
        if let Some(error) = &self.action_error {
            ui.label(t(
                "Не удалось выполнить действие",
                "Could not complete the action",
            ))
            .on_hover_text(error);
        }
        ui.label(t(
            "Служба продолжает запись после закрытия окна. События могут появиться через несколько секунд.",
            "The service keeps recording after the window closes. Events may take a few seconds to appear.",
        ));
    }

    fn select(&mut self, index: usize) {
        self.selected = Some(index);
        self.history = None;
        self.missing = false;
        self.request(Query::History(self.hits[index].event_id));
    }

    fn show_history(&self, ui: &mut egui::Ui, labels: &text::Labels) {
        ui.heading(labels.history);
        let Some(history) = &self.history else {
            ui.label(if self.busy {
                labels.loading
            } else if self.missing {
                labels.missing
            } else {
                labels.choose
            });
            return;
        };
        if let Some(last) = history.entries.last() {
            ui.label(labels.last_path);
            ui.label(last.last_known_path().to_string_lossy());
            ui.separator();
        }
        if history.truncated {
            ui.label(labels.partial);
        }
        let row_height = 3.0 * ui.text_style_height(&egui::TextStyle::Body)
            + 2.0 * ui.spacing().item_spacing.y
            + 6.0;
        egui::ScrollArea::vertical().id_salt("history").show_rows(
            ui,
            row_height,
            history.entries.len(),
            |ui, range| {
                for entry in &history.entries[range] {
                    let renamed = entry.old_path.as_ref().is_some_and(|old| {
                        old.parent() == entry.path.parent()
                            && old.file_name() != entry.path.file_name()
                    });
                    let operation = text::operation(self.lang, &entry.op, renamed);
                    let date = timeline::local_time(entry.ts)
                        .and_then(|timestamp| {
                            timestamp
                                .format(format_description!(
                                    "[year]-[month]-[day] [hour]:[minute]:[second]"
                                ))
                                .ok()
                        })
                        .unwrap_or_default();
                    ui.allocate_ui_with_layout(
                        egui::vec2(ui.available_width(), row_height),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| {
                            ui.set_min_height(row_height);
                            ui.label(
                                egui::RichText::new(format!("{date}  ·  {operation}")).strong(),
                            );
                            if let Some(old) = &entry.old_path {
                                path_label(ui, old);
                            }
                            path_label(ui, &entry.path);
                        },
                    );
                }
            },
        );
    }
}

fn path_label(ui: &mut egui::Ui, path: &std::path::Path) {
    let path = path.to_string_lossy();
    ui.add(egui::Label::new(path.as_ref()).truncate())
        .on_hover_text(path.as_ref());
}

impl eframe::App for Backtrail {
    fn logic(&mut self, _ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.receive();
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        if let Some(setup) = &mut self.setup {
            let running = matches!(self.service, Some(Ok(Some(_))));
            let action = egui::CentralPanel::default()
                .show_inside(ui, |ui| {
                    setup.show(
                        ui,
                        self.lang,
                        self.busy,
                        running,
                        self.action_error.as_deref(),
                    )
                })
                .inner;
            if let Some(action) = action {
                self.action_error = None;
                if matches!(action, settings::Action::CancelSetup) {
                    self.setup = None;
                } else {
                    self.request(Query::Settings(action));
                }
            }
            return;
        }
        let labels = text::labels(self.lang);
        egui::CentralPanel::default().show_inside(ui, |ui| {
            let t = |ru, en| text::local(self.lang, ru, en);
            let tab = ui
                .add_enabled_ui(!self.busy, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        let mut tab = self.tab;
                        for (option, label) in [
                            (Tab::Search, labels.search),
                            (Tab::Timeline, t("Таймлайн", "Timeline")),
                            (Tab::Removed, t("Удалённые", "Deleted")),
                            (Tab::Settings, t("Настройки", "Settings")),
                        ] {
                            ui.selectable_value(&mut tab, option, label);
                        }
                        tab
                    })
                    .inner
                })
                .inner;
            if tab != self.tab {
                self.action_error = None;
                self.tab = tab;
                match tab {
                    Tab::Search => self.find(),
                    Tab::Timeline => {
                        let range = self.timeline.begin();
                        self.request(Query::Timeline(range));
                    }
                    Tab::Removed => {
                        self.removed = removed::Removed::default();
                        self.request(Query::Removed(None));
                    }
                    Tab::Settings => self.request(Query::Settings(settings::Action::Load)),
                }
            }
            ui.separator();
            if self.tab != Tab::Search {
                match self.tab {
                    Tab::Timeline => {
                        if let Some(range) = self.timeline.show(ui, self.lang, self.busy) {
                            self.request(Query::Timeline(range));
                        }
                    }
                    Tab::Removed => {
                        let ready = !self.busy && !self.no_db && self.error.is_none();
                        if let Some(query) = self.removed.show(ui, self.lang, self.busy, ready) {
                            self.request(query);
                        }
                    }
                    Tab::Settings => {
                        if let Some(action) = self.settings.show(
                            ui,
                            self.lang,
                            self.busy,
                            self.service.as_ref(),
                            self.action_error.as_deref(),
                        ) {
                            self.action_error = None;
                            if matches!(action, settings::Action::OpenSetup) {
                                if let Some(config) = self.settings.saved_config() {
                                    self.setup = Some(setup::Setup::new(config.clone(), false));
                                }
                            } else {
                                self.request(Query::Settings(action));
                            }
                        }
                        return;
                    }
                    Tab::Search => unreachable!(),
                }
                if self.busy {
                    ui.spinner();
                } else if self.no_db {
                    ui.label(labels.no_db);
                } else if let Some(error) = &self.error {
                    ui.label(labels.error).on_hover_text(error);
                }
                return;
            }
            self.show_monitor(ui);
            ui.separator();
            ui.heading(labels.search);
            let submit = ui
                .horizontal(|ui| {
                    let field = ui.add_enabled(
                        !self.busy,
                        egui::TextEdit::singleline(&mut self.term)
                            .return_key(None)
                            .hint_text(labels.hint)
                            .char_limit(1024)
                            .desired_width(300.0),
                    );
                    if !self.busy
                        && !self.no_db
                        && self.term.is_empty()
                        && !self.empty
                        && ui.memory(|memory| memory.focused().is_none())
                    {
                        field.request_focus();
                    }
                    let enter = field.has_focus()
                        && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter));
                    let click = ui
                        .add_enabled(
                            !self.busy,
                            egui::Button::new(if self.term.trim().is_empty() {
                                labels.retry
                            } else {
                                labels.find
                            }),
                        )
                        .clicked();
                    if self.busy {
                        ui.spinner();
                    }
                    !self.busy && (enter || click)
                })
                .inner;
            if submit {
                self.find();
            }
            ui.separator();
            if let Some(error) = &self.error {
                ui.label(labels.error).on_hover_text(error);
            } else if self.no_db {
                ui.label(labels.no_db);
            } else if self.hits.is_empty() {
                ui.label(if self.busy {
                    labels.loading
                } else if self.empty {
                    labels.empty
                } else if self.recent {
                    text::local(
                        self.lang,
                        "Недавних файлов в журнале пока нет.",
                        "There are no recent files in the journal yet.",
                    )
                } else {
                    labels.intro
                });
            } else {
                ui.columns(2, |columns| {
                    columns[0].heading(if self.recent {
                        text::local(self.lang, "Недавние файлы", "Recent files")
                    } else {
                        labels.results
                    });
                    if self.hits.len() > RESULT_LIMIT {
                        columns[0].label(labels.too_many);
                    }
                    let mut clicked = None;
                    let height = columns[0].spacing().interact_size.y;
                    egui::ScrollArea::vertical().id_salt("hits").show_rows(
                        &mut columns[0],
                        height,
                        self.hits.len().min(RESULT_LIMIT),
                        |ui, range| {
                            for index in range {
                                let hit = &self.hits[index];
                                let path = hit.path.to_string_lossy();
                                let caption = match hit.last_operation.as_str() {
                                    "delete" | "trash" | "move_out" | "moved_from" => format!(
                                        "{} · {path}",
                                        text::operation(self.lang, &hit.last_operation, false),
                                    )
                                    .into(),
                                    _ => path.clone(),
                                };
                                let button = egui::Button::selectable(
                                    self.selected == Some(index),
                                    caption.as_ref(),
                                )
                                .min_size(egui::vec2(0.0, height))
                                .truncate();
                                if ui
                                    .add_enabled(!self.busy, button)
                                    .on_hover_text(path.as_ref())
                                    .clicked()
                                {
                                    clicked = Some(index);
                                }
                            }
                        },
                    );
                    if let Some(index) = clicked {
                        self.select(index);
                    }
                    self.show_history(&mut columns[1], &labels);
                });
            }
        });
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let paths = Paths::from_env().ok_or("HOME is not set")?;
    let setup = (matches!(paths.config_file().try_exists(), Ok(false))
        && matches!(paths.db_file().try_exists(), Ok(false)))
    .then(|| setup::Setup::new(Config::default(), true));
    let lang = Config::load(&paths.config_file())
        .ok()
        .and_then(|cfg| cfg.ui.language.as_deref().and_then(Lang::from_code))
        .unwrap_or_else(Lang::system);
    eframe::run_native(
        "Backtrail",
        eframe::NativeOptions {
            viewport: egui::ViewportBuilder::default()
                .with_inner_size([960.0, 620.0])
                .with_min_inner_size([600.0, 360.0]),
            ..Default::default()
        },
        Box::new(move |cc| {
            Ok(Box::new(Backtrail::new(
                paths,
                lang,
                setup,
                cc.egui_ctx.clone(),
            )?))
        }),
    )?;
    Ok(())
}
