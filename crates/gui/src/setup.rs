use std::path::{Path, PathBuf};
use std::process::Command;

use backtrail_core::config::{is_forbidden_watch_root, Config};
use backtrail_core::features::{can_enable, normalize, Feature, SessionKind};
use backtrail_core::i18n::Lang;
use eframe::egui;

use crate::{settings, text::setup};

const STARTER: [Feature; 4] = [
    Feature::Files,
    Feature::MoveDetection,
    Feature::ActiveWindow,
    Feature::DeletionLog,
];
const FEATURES: [Feature; 8] = [
    Feature::Files,
    Feature::MoveDetection,
    Feature::ActiveWindow,
    Feature::HideTitles,
    Feature::DeletionLog,
    Feature::Apps,
    Feature::Idle,
    Feature::SystemEvents,
];

pub struct Setup {
    original: Config,
    draft: Config,
    first_run: bool,
    step: usize,
    suggestions: Option<Vec<PathBuf>>,
    folder: String,
    invalid_folder: bool,
    start: bool,
}

impl Setup {
    pub fn new(config: Config, first_run: bool) -> Self {
        Self {
            original: config.clone(),
            draft: config,
            first_run,
            step: 0,
            suggestions: None,
            folder: String::new(),
            invalid_folder: false,
            start: false,
        }
    }

    fn finish(&self, skip: bool) -> settings::Action {
        let mut draft = if skip {
            self.original.clone()
        } else {
            self.draft.clone()
        };
        draft.ui.wizard_done = true;
        settings::Action::FinishSetup {
            original: Box::new(self.original.clone()),
            draft: Box::new(draft),
            start: !skip && self.start && self.can_start(),
        }
    }

    fn can_start(&self) -> bool {
        let mut config = self.draft.clone();
        normalize(&mut config, SessionKind::detect());
        FEATURES
            .iter()
            .any(|feature| *feature != Feature::HideTitles && config.features.contains(*feature))
    }

    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        fallback: Lang,
        busy: bool,
        running: bool,
        error: Option<&str>,
    ) -> Option<settings::Action> {
        let lang = self
            .draft
            .ui
            .language
            .as_deref()
            .and_then(Lang::from_code)
            .unwrap_or(fallback);
        let labels = setup::labels(lang);
        if let Some(error) = error {
            ui.label(error);
        }
        if busy {
            ui.spinner();
        }
        let mut action = None;
        ui.add_enabled_ui(!busy, |ui| {
            let step = self.step;
            ui.label(format!("{} / 6", self.step + 1));
            ui.separator();
            if self.step == 0 {
                ui.heading(setup::LANGUAGE);
                ui.horizontal(|ui| {
                    for (language, name) in [(Lang::Ru, "Русский"), (Lang::En, "English")] {
                        if ui.button(name).clicked() {
                            self.draft.ui.language = Some(language.code().into());
                            self.step = 1;
                        }
                    }
                });
            } else {
                match self.step {
                    1 => {
                        ui.heading(labels.welcome);
                        ui.label(labels.local_only);
                    }
                    2 => {
                        ui.heading(labels.folders);
                        ui.label(labels.folder_help);
                        egui::ScrollArea::vertical()
                            .max_height((ui.available_height() - 55.0).max(65.0))
                            .show(ui, |ui| {
                                self.show_folders(ui, lang, &labels);
                            });
                    }
                    3 => {
                        ui.heading(labels.features);
                        if ui.button(labels.starter).clicked() {
                            select_starter(&mut self.draft, SessionKind::detect());
                        }
                        egui::ScrollArea::vertical()
                            .max_height((ui.available_height() - 55.0).max(65.0))
                            .show(ui, |ui| {
                                settings::feature_checkboxes(ui, lang, &mut self.draft, &FEATURES);
                            });
                    }
                    4 => {
                        ui.heading(labels.ignored);
                        ui.label(labels.ignored_help);
                        egui::ScrollArea::vertical()
                            .max_height((ui.available_height() - 55.0).max(65.0))
                            .show(ui, |ui| {
                                for rule in &self.draft.watch.ignored_dirs {
                                    ui.label(rule);
                                }
                            });
                    }
                    _ => {
                        ui.heading(labels.finish);
                        ui.label(labels.history);
                        ui.label(labels.background);
                        if !running && self.can_start() {
                            ui.checkbox(&mut self.start, labels.start);
                        }
                    }
                }
            }
            ui.separator();
            ui.horizontal_wrapped(|ui| {
                if self.step > 0 && ui.button(labels.back).clicked() {
                    self.step -= 1;
                }
                let cancel = if self.first_run {
                    if self.step == 0 {
                        setup::SKIP
                    } else {
                        labels.skip
                    }
                } else {
                    labels.cancel
                };
                if ui.button(cancel).clicked() {
                    action = Some(if self.first_run {
                        self.finish(true)
                    } else {
                        settings::Action::CancelSetup
                    });
                }
                if self.step == 5 {
                    if ui.button(labels.finish).clicked() {
                        action = Some(self.finish(false));
                    }
                } else if step > 0 && self.step == step && ui.button(labels.next).clicked() {
                    self.step += 1;
                }
            });
        });
        action
    }

    fn show_folders(&mut self, ui: &mut egui::Ui, lang: Lang, labels: &setup::Labels) {
        let suggestions = self.suggestions.get_or_insert_with(suggested_folders);
        for folder in suggestions.iter() {
            let mut selected = self.draft.watch.folders.contains(folder);
            if ui
                .checkbox(&mut selected, folder.to_string_lossy())
                .changed()
            {
                if selected {
                    self.draft.watch.folders.push(folder.clone());
                } else {
                    self.draft.watch.folders.retain(|path| path != folder);
                }
            }
        }
        let mut custom: Vec<_> = self
            .draft
            .watch
            .folders
            .iter()
            .filter(|folder| !suggestions.contains(folder))
            .cloned()
            .collect();
        settings::path_list(ui, lang, &mut custom, "setup-custom-folders");
        self.draft
            .watch
            .folders
            .retain(|folder| suggestions.contains(folder) || custom.contains(folder));
        if settings::add_field(ui, lang, &mut self.folder) {
            let folder = eligible_folder(Path::new(self.folder.trim()));
            self.invalid_folder = folder.is_none();
            if let Some(folder) = folder {
                if !self.draft.watch.folders.contains(&folder) {
                    self.draft.watch.folders.push(folder);
                }
                self.folder.clear();
            }
        }
        if self.invalid_folder {
            ui.label(labels.invalid_folder);
        }
        if self.draft.watch.folders.is_empty() && self.draft.features.contains(Feature::Files) {
            settings::disable(&mut self.draft, Feature::Files);
        }
    }
}

fn select_starter(config: &mut Config, session: SessionKind) {
    for feature in STARTER {
        if can_enable(feature, config, session).is_ok() {
            config.features.set(feature, true);
        }
    }
}

fn eligible_folder(path: &Path) -> Option<PathBuf> {
    if !path.is_absolute() {
        return None;
    }
    let path = path.canonicalize().ok()?;
    (path.is_dir() && !is_forbidden_watch_root(&path) && path.to_str().is_some()).then_some(path)
}

fn suggested_folders() -> Vec<PathBuf> {
    let Some(home) =
        std::env::var_os("HOME").and_then(|home| PathBuf::from(home).canonicalize().ok())
    else {
        return Vec::new();
    };
    let mut folders = Vec::new();
    for (key, fallback) in [
        ("DOCUMENTS", "Documents"),
        ("DOWNLOAD", "Downloads"),
        ("DESKTOP", "Desktop"),
        ("PICTURES", "Pictures"),
        ("VIDEOS", "Videos"),
        ("MUSIC", "Music"),
    ] {
        let configured = Command::new("xdg-user-dir")
            .arg(key)
            .output()
            .ok()
            .filter(|output| output.status.success())
            .and_then(|output| String::from_utf8(output.stdout).ok())
            .map(|path| PathBuf::from(path.trim_end_matches('\n')));
        let folder = configured
            .as_deref()
            .and_then(eligible_folder)
            .filter(|folder| folder != &home);
        let folder = folder.or_else(|| eligible_folder(&home.join(fallback)));
        if let Some(folder) = folder {
            if folder != home && !folders.contains(&folder) {
                folders.push(folder);
            }
        }
    }
    folders
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn starter_respects_folder_and_session_requirements() {
        let mut config = Config::default();
        select_starter(&mut config, SessionKind::Wayland);
        assert!(config.features.is_empty());
        config.watch.folders.push("/test".into());
        select_starter(&mut config, SessionKind::Wayland);
        assert_eq!(config.features.iter().count(), 3);
        select_starter(&mut config, SessionKind::X11);
        assert!(STARTER
            .iter()
            .all(|feature| config.features.contains(*feature)));
    }

    #[test]
    fn skipping_discards_pending_selection() {
        let mut setup = Setup::new(Config::default(), true);
        setup.draft.watch.folders.push("/test".into());
        select_starter(&mut setup.draft, SessionKind::X11);
        setup.start = true;
        let settings::Action::FinishSetup { draft, start, .. } = setup.finish(true) else {
            panic!()
        };
        assert!(draft.ui.wizard_done);
        assert!(draft.features.is_empty());
        assert!(draft.watch.folders.is_empty());
        assert!(!start);
    }
}
