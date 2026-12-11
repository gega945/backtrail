mod text;

use std::path::Path;
use std::sync::mpsc::{self, Receiver, Sender};

use backtrail_core::config::Config;
use backtrail_core::db;
use backtrail_core::i18n::Lang;
use backtrail_core::paths::Paths;
use backtrail_core::search::{self, History, Hit, RESULT_LIMIT};
use eframe::egui;
use time::{macros::format_description, OffsetDateTime, UtcOffset};

enum Query {
    Find(String),
    History(i64),
}

enum Answer {
    NoDatabase,
    Found(Vec<Hit>),
    History(Option<History>),
    Error(String),
}

fn query(path: &Path, query: Query) -> Answer {
    match db::open_readonly(path) {
        Ok(Some(conn)) => match query {
            Query::Find(term) => search::find(&conn, &term).map(Answer::Found),
            Query::History(id) => search::history(&conn, id).map(Answer::History),
        }
        .unwrap_or_else(|e| Answer::Error(e.to_string())),
        Ok(None) => Answer::NoDatabase,
        Err(e) => Answer::Error(e.to_string()),
    }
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
    offset: UtcOffset,
    requests: Sender<Query>,
    answers: Receiver<Answer>,
}

impl Backtrail {
    fn new(paths: Paths, lang: Lang, ctx: egui::Context) -> std::io::Result<Self> {
        let (requests, pending) = mpsc::channel();
        let (reply, answers) = mpsc::channel();
        std::thread::Builder::new()
            .name("journal-search".into())
            .spawn(move || {
                let path = paths.db_file();
                while let Ok(request) = pending.recv() {
                    if reply.send(query(&path, request)).is_err() {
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
            offset: UtcOffset::current_local_offset().unwrap_or(UtcOffset::UTC),
            requests,
            answers,
        };
        app.find();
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
        self.hits.clear();
        self.selected = None;
        self.history = None;
        self.missing = false;
        self.request(Query::Find(self.term.clone()));
    }

    fn receive(&mut self) {
        let Ok(answer) = self.answers.try_recv() else {
            return;
        };
        self.busy = false;
        match answer {
            Answer::Found(hits) => {
                self.no_db = false;
                self.empty = hits.is_empty() && !self.term.trim().is_empty();
                self.hits = hits;
                if self.hits.len() == 1 {
                    self.select(0);
                }
            }
            Answer::History(history) => {
                self.missing = history.is_none();
                self.history = history;
            }
            Answer::NoDatabase => {
                self.no_db = true;
                self.hits.clear();
            }
            Answer::Error(error) => self.error = Some(error),
        }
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
                    let date =
                        OffsetDateTime::from_unix_timestamp_nanos(i128::from(entry.ts) * 1_000_000)
                            .ok()
                            .and_then(|timestamp| {
                                timestamp
                                    .to_offset(self.offset)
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
        let labels = text::labels(self.lang);
        egui::CentralPanel::default().show_inside(ui, |ui| {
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
                            egui::Button::new(if self.no_db && self.term.trim().is_empty() {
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
                } else {
                    labels.intro
                });
            } else {
                ui.columns(2, |columns| {
                    columns[0].heading(labels.results);
                    if self.hits.len() > RESULT_LIMIT {
                        columns[0].label(labels.too_many);
                    }
                    let mut clicked = None;
                    let height = columns[0].text_style_height(&egui::TextStyle::Body) + 6.0;
                    egui::ScrollArea::vertical().id_salt("hits").show_rows(
                        &mut columns[0],
                        height,
                        self.hits.len().min(RESULT_LIMIT),
                        |ui, range| {
                            for index in range {
                                let path = self.hits[index].path.to_string_lossy();
                                let button = egui::Button::selectable(
                                    self.selected == Some(index),
                                    path.as_ref(),
                                )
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
        Box::new(move |cc| Ok(Box::new(Backtrail::new(paths, lang, cc.egui_ctx.clone())?))),
    )?;
    Ok(())
}
