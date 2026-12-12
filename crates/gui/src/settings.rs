use std::path::{Path, PathBuf};

use backtrail_core::config::{is_forbidden_watch_root, Config};
use backtrail_core::features::{can_enable, cascade_disable, Feature, Reason, SessionKind};
use backtrail_core::i18n::Lang;
use backtrail_core::paths::Paths;
use backtrail_core::protocol::{Request, Status};
use eframe::egui;

use crate::{monitor, text::local, Answer, Update};

pub enum Action {
    Load,
    Save {
        original: Box<Config>,
        draft: Box<Config>,
    },
    Start,
    Stop,
    Status,
    Wipe,
}

pub fn perform(paths: &Paths, action: Action) -> Update {
    let mut config = None;
    let mut wiped = false;
    let error = match action {
        Action::Load => {
            config = Some(
                Config::load(&paths.config_file())
                    .map(Box::new)
                    .map_err(|e| e.to_string()),
            );
            None
        }
        Action::Save {
            original,
            mut draft,
        } => {
            for entries in [
                &mut draft.watch.ignored_dirs,
                &mut draft.exclusions.apps,
                &mut draft.exclusions.title_regex,
            ] {
                entries.retain(|entry| !entry.trim().is_empty());
            }
            match save(paths, &original, &draft) {
                Ok(reload_error) => {
                    config = Some(Ok(draft));
                    reload_error
                }
                Err(error) => Some(error),
            }
        }
        Action::Start => monitor::start_service(paths).err(),
        Action::Stop => monitor::stop(paths).err(),
        Action::Status => None,
        Action::Wipe => match monitor::control(paths, Request::Wipe) {
            Ok(()) => {
                wiped = true;
                None
            }
            Err(error) => Some(error),
        },
    };
    Update {
        answer: Answer::Settings(config, wiped),
        service: Some(monitor::status(paths)),
        action_error: error,
    }
}

fn save(paths: &Paths, original: &Config, draft: &Config) -> Result<Option<String>, String> {
    let file = paths.config_file();
    if Config::load(&file).map_err(|error| error.to_string())? != *original {
        return Err("Settings changed on disk. Reopen this tab to load the latest version.".into());
    }
    regex::RegexSet::new(&draft.exclusions.title_regex).map_err(|error| error.to_string())?;
    let mut previous = original.clone();
    previous.ui = draft.ui.clone();
    let reload = previous != *draft;
    draft.save(&file).map_err(|error| error.to_string())?;
    if !reload {
        return Ok(None);
    }
    Ok(match monitor::status(paths) {
        Ok(Some(_)) => monitor::control(paths, Request::Reload).err(),
        Ok(None) => None,
        Err(error) => Some(error),
    })
}

const FEATURES: [Feature; 9] = [
    Feature::Files,
    Feature::MoveDetection,
    Feature::DeletionLog,
    Feature::ActiveWindow,
    Feature::HideTitles,
    Feature::Apps,
    Feature::Idle,
    Feature::SystemEvents,
    Feature::Autostart,
];

fn feature_name(lang: Lang, feature: Feature) -> &'static str {
    let t = |ru, en| local(lang, ru, en);
    match feature {
        Feature::Files => t("Запись файлов", "File monitoring"),
        Feature::MoveDetection => t("Распознавать перемещения", "Detect moves"),
        Feature::DeletionLog => t("Отслеживать корзину", "Track trash"),
        Feature::ActiveWindow => t("Активное окно", "Active window"),
        Feature::HideTitles => t("Скрывать заголовки окон", "Hide window titles"),
        Feature::Apps => t("Запуск и закрытие программ", "App launches and exits"),
        Feature::Idle => t("Периоды простоя", "Idle time"),
        Feature::SystemEvents => t("Системные события", "System events"),
        Feature::Autostart => t("Запускать службу при входе", "Start service on login"),
        _ => feature.key(),
    }
}

fn disable(config: &mut Config, feature: Feature) {
    // Preserve unrelated X11 preferences when editing on Wayland.
    for dependency in cascade_disable(config, feature, SessionKind::X11) {
        config.features.set(dependency, false);
    }
    config.features.set(feature, false);
}

#[derive(Default)]
pub struct Settings {
    original: Option<Config>,
    draft: Option<Config>,
    load_error: Option<String>,
    folder: String,
    excluded: String,
    folder_error: Option<&'static str>,
    invalid_exclusion: bool,
    confirm: bool,
    pub wiped: bool,
}

impl Settings {
    pub fn load(&mut self, result: Result<Box<Config>, String>) {
        *self = Self::default();
        match result {
            Ok(config) => {
                self.original = Some((*config).clone());
                self.draft = Some(*config);
            }
            Err(error) => self.load_error = Some(error),
        }
    }

    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        lang: Lang,
        busy: bool,
        status: Option<&Result<Option<Status>, String>>,
        action_error: Option<&str>,
    ) -> Option<Action> {
        let t = |ru, en| local(lang, ru, en);
        let mut action = None;
        ui.heading(t("Настройки", "Settings"));
        ui.horizontal_wrapped(|ui| {
            let running = matches!(status, Some(Ok(Some(_))));
            match status {
                Some(Ok(Some(_))) => ui.label(t("Служба запущена", "Service is running")),
                Some(Ok(None)) => ui.label(t("Служба остановлена", "Service is stopped")),
                Some(Err(error)) => ui
                    .label(t("Статус службы неизвестен", "Service status unknown"))
                    .on_hover_text(error),
                None => ui.label(t("Проверка службы…", "Checking service…")),
            };
            if ui
                .add_enabled(
                    !busy,
                    egui::Button::new(t("Обновить статус", "Refresh status")),
                )
                .clicked()
            {
                action = Some(Action::Status);
            }
            if running
                && ui
                    .add_enabled(
                        !busy,
                        egui::Button::new(t("Остановить службу", "Stop service")),
                    )
                    .clicked()
            {
                action = Some(Action::Stop);
            }
            if matches!(status, Some(Ok(None)))
                && ui
                    .add_enabled(
                        !busy && self.draft == self.original && self.draft.is_some(),
                        egui::Button::new(t("Запустить службу", "Start service")),
                    )
                    .clicked()
            {
                action = Some(Action::Start);
            }
            if busy {
                ui.spinner();
            }
        });
        if let Some(Ok(Some(status))) = status {
            ui.label(format!(
                "{} {} · {} {:.1} MiB",
                t("Событий сегодня:", "Events today:"),
                status.events_today,
                t("Размер журнала:", "Journal size:"),
                status.db_size_bytes as f64 / 1_048_576.0
            ));
            for folder in &status.folders {
                ui.label(format!(
                    "{} {}",
                    if folder.active { "✓" } else { "—" },
                    folder.path
                ))
                .on_hover_text(folder.note.as_deref().unwrap_or_default());
            }
            if let Some(error) = &status.last_error {
                ui.label(t("Служба сообщила об ошибке", "Service reported an error"))
                    .on_hover_text(error);
            }
        }
        if let Some(error) = action_error.or(self.load_error.as_deref()) {
            ui.label(format!("{} {error}", t("Ошибка:", "Error:")));
        }
        if self.wiped {
            ui.label(t("Журнал очищен.", "History cleared."));
        }
        if ui
            .add_enabled(
                !busy && matches!(status, Some(Ok(Some(_)))),
                egui::Button::new(t("Стереть всю историю…", "Erase all history…")),
            )
            .clicked()
        {
            self.confirm = true;
        }
        if self.confirm {
            let modal = egui::Modal::new(egui::Id::new("wipe-confirm")).show(ui.ctx(), |ui| {
                ui.heading(t("Стереть всю историю?", "Erase all history?"));
                ui.label(t("Все записи журнала будут удалены без возможности восстановления. Файлы и настройки сохранятся.",
                    "All journal records will be permanently erased. Your files and settings will be kept."));
                ui.horizontal(|ui| {
                    if ui.button(t("Отмена", "Cancel")).clicked() { ui.close(); }
                    if ui.button(t("Стереть всю историю", "Erase all history")).clicked() {
                        self.wiped = false;
                        action = Some(Action::Wipe);
                        ui.close();
                    }
                });
            });
            if modal.should_close() {
                self.confirm = false;
            }
        }
        ui.separator();
        if let Some(draft) = &mut self.draft {
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(
                        !busy && Some(&*draft) != self.original.as_ref(),
                        egui::Button::new(t("Сохранить настройки", "Save settings")),
                    )
                    .clicked()
                {
                    if let Some(original) = &self.original {
                        action = Some(Action::Save {
                            original: Box::new(original.clone()),
                            draft: Box::new(draft.clone()),
                        });
                    }
                }
                ui.small(t(
                    "Запись и язык изменятся после сохранения.",
                    "Monitoring and language change after saving.",
                ));
            });
            egui::ScrollArea::vertical().show(ui, |ui| {
                ui.add_enabled_ui(!busy, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(t("Язык", "Language"));
                        egui::ComboBox::from_id_salt("settings-language")
                            .selected_text(match draft.ui.language.as_deref() {
                                Some("ru") => "Русский",
                                Some("en") => "English",
                                _ => t("Системный", "System default"),
                            })
                            .show_ui(ui, |ui| {
                                ui.selectable_value(
                                    &mut draft.ui.language,
                                    None,
                                    t("Системный", "System default"),
                                );
                                ui.selectable_value(
                                    &mut draft.ui.language,
                                    Some("ru".into()),
                                    "Русский",
                                );
                                ui.selectable_value(
                                    &mut draft.ui.language,
                                    Some("en".into()),
                                    "English",
                                );
                            });
                    });
                    ui.separator();
                    ui.strong(t("Отслеживаемые папки", "Monitored folders"));
                    path_list(ui, lang, &mut draft.watch.folders, "watched");
                    if draft.watch.folders.is_empty() && draft.features.contains(Feature::Files) {
                        disable(draft, Feature::Files);
                    }
                    if add_field(ui, lang, &mut self.folder) {
                        match Path::new(self.folder.trim()).canonicalize() {
                            Ok(folder)
                                if Path::new(self.folder.trim()).is_absolute()
                                    && folder.is_dir()
                                    && !is_forbidden_watch_root(&folder) =>
                            {
                                if !draft.watch.folders.contains(&folder) {
                                    draft.watch.folders.push(folder);
                                }
                                self.folder.clear();
                                self.folder_error = None;
                            }
                            _ => {
                                self.folder_error = Some(t(
                                    "Укажите полный путь к существующей разрешённой папке.",
                                    "Enter an absolute path to an existing allowed folder.",
                                ))
                            }
                        }
                    }
                    if let Some(error) = self.folder_error {
                        ui.label(error);
                    }
                    ui.strong(t("Исключённые папки", "Excluded folders"));
                    path_list(ui, lang, &mut draft.exclusions.folders, "excluded");
                    if add_field(ui, lang, &mut self.excluded) {
                        let path = PathBuf::from(self.excluded.trim());
                        self.invalid_exclusion = !path.is_absolute();
                        if !self.invalid_exclusion {
                            if !draft.exclusions.folders.contains(&path) {
                                draft.exclusions.folders.push(path);
                            }
                            self.excluded.clear();
                        }
                    }
                    if self.invalid_exclusion {
                        ui.label(t(
                            "Укажите полный путь к исключаемой папке.",
                            "Enter the absolute path of the excluded folder.",
                        ));
                    }
                    ui.collapsing(
                        t(
                            "Игнорируемые папки и исключения окон",
                            "Ignored folders and window exclusions",
                        ),
                        |ui| {
                            text_list(
                                ui,
                                lang,
                                &mut draft.watch.ignored_dirs,
                                "ignored",
                                t(
                                    "Имена или пути от домашней папки",
                                    "Names or paths relative to home",
                                ),
                            );
                            text_list(
                                ui,
                                lang,
                                &mut draft.exclusions.apps,
                                "apps",
                                t("Исключённые программы", "Excluded apps"),
                            );
                            text_list(
                                ui,
                                lang,
                                &mut draft.exclusions.title_regex,
                                "titles",
                                t("Шаблоны исключённых заголовков", "Excluded title patterns"),
                            );
                        },
                    );
                    ui.separator();
                    ui.strong(t("Функции", "Features"));
                    let session = SessionKind::detect();
                    for feature in FEATURES {
                        let reason = can_enable(feature, draft, session).err();
                        let mut enabled = draft.features.contains(feature);
                        let checkbox = ui.add_enabled(
                            reason.is_none(),
                            egui::Checkbox::new(&mut enabled, feature_name(lang, feature)),
                        );
                        if let Some(reason) = reason {
                            checkbox.on_disabled_hover_text(match reason {
                                Reason::NeedFeature(dependency) => format!(
                                    "{} {}",
                                    t("Сначала включите:", "First enable:"),
                                    feature_name(lang, dependency)
                                ),
                                Reason::NoFolders => {
                                    t("Сначала добавьте папку.", "Add a folder first.").into()
                                }
                                _ => t("Нужна сессия X11.", "Requires an X11 session.").into(),
                            });
                        } else if checkbox.changed() {
                            if enabled {
                                draft.features.set(feature, true);
                            } else {
                                disable(draft, feature);
                            }
                        }
                    }
                    ui.horizontal(|ui| {
                        ui.label(t("Порог простоя, секунд", "Idle threshold, seconds"));
                        ui.add(
                            egui::DragValue::new(&mut draft.tuning.idle_threshold_secs)
                                .range(1..=86_400),
                        );
                    });
                });
            });
        }
        action
    }
}

fn path_list(ui: &mut egui::Ui, lang: Lang, entries: &mut Vec<PathBuf>, id: &str) {
    let mut remove = None;
    ui.push_id(id, |ui| {
        for (index, path) in entries.iter().enumerate() {
            ui.horizontal_wrapped(|ui| {
                if ui.small_button(local(lang, "Убрать", "Remove")).clicked() {
                    remove = Some(index);
                }
                ui.label(path.to_string_lossy());
            });
        }
    });
    if let Some(index) = remove {
        entries.remove(index);
    }
}

fn add_field(ui: &mut egui::Ui, lang: Lang, value: &mut String) -> bool {
    ui.horizontal(|ui| {
        ui.add(
            egui::TextEdit::singleline(value)
                .hint_text(local(lang, "Полный путь к папке", "Absolute folder path"))
                .desired_width(270.0),
        );
        ui.add_enabled(
            !value.trim().is_empty(),
            egui::Button::new(local(lang, "Добавить", "Add")),
        )
        .clicked()
    })
    .inner
}

fn text_list(ui: &mut egui::Ui, lang: Lang, entries: &mut Vec<String>, id: &str, label: &str) {
    ui.label(label);
    let mut value = entries.join("\n");
    if ui
        .add(
            egui::TextEdit::multiline(&mut value)
                .id_salt(id)
                .desired_rows(3),
        )
        .changed()
    {
        *entries = value.split('\n').map(str::to_owned).collect();
    }
    ui.small(local(
        lang,
        "По одному значению на строку.",
        "One value per line.",
    ));
}
