use backtrail_core::i18n::Lang;
use backtrail_core::search::{Entry, DELETION_PAGE_SIZE};
use eframe::egui;

use crate::{text, timeline, Query};

#[derive(Default)]
pub struct Removed {
    pub rows: Vec<Entry>,
}

impl Removed {
    pub(super) fn show(
        &self,
        ui: &mut egui::Ui,
        lang: Lang,
        busy: bool,
        ready: bool,
    ) -> Option<Query> {
        let t = |ru, en| text::local(lang, ru, en);
        ui.heading(t("Удалённые", "Deleted"));
        ui.label(t(
            "Журнал удалений и переносов в корзину за время наблюдения.",
            "Removals and moves to trash recorded while monitoring was enabled.",
        ));
        let next = self.rows.get(DELETION_PAGE_SIZE).map(|_| {
            let last = &self.rows[DELETION_PAGE_SIZE - 1];
            (last.ts, last.id)
        });
        let mut request = None;
        ui.horizontal(|ui| {
            if ui
                .add_enabled(
                    !busy,
                    egui::Button::new(t("Обновить с начала", "Refresh newest")),
                )
                .clicked()
            {
                request = Some(Query::Removed(None));
            }
            if ui
                .add_enabled(
                    ready && next.is_some(),
                    egui::Button::new(t("Более ранние", "Older")),
                )
                .clicked()
            {
                request = Some(Query::Removed(next));
            }
        });
        if !ready || request.is_some() {
            return request;
        }
        if self.rows.is_empty() {
            ui.label(t(
                "В журнале пока нет удалений.",
                "No removals have been recorded yet.",
            ));
            return None;
        }

        let height = ui.spacing().interact_size.y;
        let width = (ui.available_width() - 16.0 - 3.0 * ui.spacing().item_spacing.x).max(4.0);
        let widths = [width * 0.21, width * 0.35, width * 0.24, width * 0.20];
        let columns = |ui: &mut egui::Ui, texts: [&str; 4], header| {
            ui.horizontal(|ui| {
                for (text, width) in texts.into_iter().zip(widths) {
                    let text_style = egui::RichText::new(text);
                    let label = egui::Label::new(if header {
                        text_style.strong()
                    } else {
                        text_style
                    });
                    ui.add_sized([width, height], label.truncate())
                        .on_hover_text(text);
                }
            });
        };
        columns(
            ui,
            [
                t("Имя", "Name"),
                t("Откуда", "From"),
                t("Когда", "When"),
                t("Действие", "Action"),
            ],
            true,
        );
        ui.separator();
        egui::ScrollArea::vertical()
            .id_salt(("removed", self.rows[0].id))
            .show_rows(
                ui,
                height,
                self.rows.len().min(DELETION_PAGE_SIZE),
                |ui, range| {
                    for entry in &self.rows[range] {
                        let path = entry.last_known_path();
                        let name = path
                            .file_name()
                            .unwrap_or(path.as_os_str())
                            .to_string_lossy();
                        let parent = path
                            .parent()
                            .unwrap_or_else(|| std::path::Path::new(""))
                            .to_string_lossy();
                        let date = timeline::local_time(entry.ts)
                            .and_then(|time| {
                                time.format(time::macros::format_description!(
                                    "[day].[month].[year] [hour]:[minute]:[second]"
                                ))
                                .ok()
                            })
                            .unwrap_or_default();
                        let operation = text::operation(lang, &entry.op, false);
                        columns(ui, [&name, &parent, &date, operation], false);
                    }
                },
            );
        None
    }
}
