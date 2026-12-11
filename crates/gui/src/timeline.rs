use backtrail_core::i18n::Lang;
use backtrail_core::timeline::{Kind, Range, Snapshot, BINS, ROW_LIMIT};
use backtrail_core::timeutil::calendar_midnight_ms;
use eframe::egui::{self, Color32, Pos2, Rect, Sense, Vec2};
use time::{macros::format_description, Date, OffsetDateTime, UtcOffset};

use crate::text::{local, operation};

const MINUTE: i64 = 60_000;
const DATE_FORMAT: &[time::format_description::BorrowedFormatItem<'static>] =
    format_description!("[year]-[month]-[day]");

pub struct Timeline {
    date: Date,
    date_input: String,
    invalid_date: bool,
    center: i64,
    duration: Option<i64>,
    kind: Kind,
    folder: String,
    app: String,
    selected: Option<usize>,
    pub snapshot: Option<Snapshot>,
}

impl Timeline {
    pub fn new() -> Self {
        let date = OffsetDateTime::now_local()
            .unwrap_or_else(|_| OffsetDateTime::now_utc())
            .date();
        Self {
            date,
            date_input: date.format(DATE_FORMAT).unwrap_or_default(),
            invalid_date: false,
            center: 0,
            duration: None,
            kind: Kind::All,
            folder: String::new(),
            app: String::new(),
            selected: None,
            snapshot: None,
        }
    }

    fn day(&self) -> (i64, i64) {
        let midnight = |date: Date| {
            calendar_midnight_ms(date.year(), date.month() as u8, date.day())
                .unwrap_or_else(|| date.midnight().assume_utc().unix_timestamp() * 1000)
        };
        let start = midnight(self.date);
        let end = self
            .date
            .next_day()
            .map(midnight)
            .filter(|end| *end > start)
            .unwrap_or(start + 24 * 60 * MINUTE);
        (start, end)
    }

    pub fn range(&self) -> Range {
        let (start, end) = self.day();
        let duration = self
            .duration
            .unwrap_or(end - start)
            .max(MINUTE)
            .min(end - start);
        let from = (self.center - duration / 2).clamp(start, end - duration);
        Range {
            from,
            until: from + duration,
            kind: self.kind,
            folder: self.folder.trim().into(),
            app: self.app.trim().into(),
        }
    }

    fn set_date(&mut self, date: Date) {
        self.date = date;
        self.date_input = date.format(DATE_FORMAT).unwrap_or_default();
        self.invalid_date = false;
        self.duration = None;
    }

    pub fn show(&mut self, ui: &mut egui::Ui, lang: Lang, busy: bool) -> Option<Range> {
        let t = |ru, en| local(lang, ru, en);
        let mut refresh = false;
        let mut valid = true;
        ui.add_enabled_ui(!busy, |ui| {
            ui.horizontal_wrapped(|ui| {
                if ui.button("‹").clicked() {
                    self.set_date(self.date.previous_day().unwrap_or(self.date));
                    refresh = true;
                }
                ui.label(t("Дата", "Date"));
                let input = ui.add(
                    egui::TextEdit::singleline(&mut self.date_input)
                        .return_key(None)
                        .desired_width(95.0)
                        .char_limit(10),
                );
                let enter = input.has_focus()
                    && ui.input_mut(|input| {
                        input.consume_key(egui::Modifiers::NONE, egui::Key::Enter)
                    });
                if ui.button(t("Применить", "Apply")).clicked() || enter {
                    match Date::parse(self.date_input.trim(), DATE_FORMAT) {
                        Ok(date) => {
                            if date != self.date {
                                self.set_date(date);
                            }
                            self.invalid_date = false;
                            refresh = true;
                        }
                        Err(_) => {
                            self.invalid_date = true;
                            valid = false;
                        }
                    }
                }
                if ui.button("›").clicked() {
                    self.set_date(self.date.next_day().unwrap_or(self.date));
                    refresh = true;
                }
                if ui.button(t("Сегодня", "Today")).clicked() {
                    self.set_date(Self::new().date);
                    refresh = true;
                }
                if self.duration.is_some() && ui.button(t("Весь день", "Full day")).clicked()
                {
                    self.duration = None;
                    refresh = true;
                }
            });
            ui.horizontal_wrapped(|ui| {
                ui.label(t("События", "Events"));
                egui::ComboBox::from_id_salt("timeline-kind")
                    .selected_text(kind_name(lang, self.kind))
                    .show_ui(ui, |ui| {
                        for kind in [
                            Kind::All,
                            Kind::Windows,
                            Kind::Files,
                            Kind::FileOperation("create"),
                            Kind::FileOperation("modify"),
                            Kind::FileOperation("move"),
                            Kind::FileOperation("move_in"),
                            Kind::FileOperation("move_out"),
                            Kind::FileOperation("delete"),
                            Kind::FileOperation("trash"),
                            Kind::FileOperation("bulk"),
                        ] {
                            refresh |= ui
                                .selectable_value(&mut self.kind, kind, kind_name(lang, kind))
                                .changed();
                        }
                    });
                if self.kind == Kind::Windows {
                    self.folder.clear();
                } else if self.kind != Kind::All {
                    self.app.clear();
                }
                let folder = ui.add_enabled(
                    self.kind != Kind::Windows,
                    egui::TextEdit::singleline(&mut self.folder)
                        .return_key(None)
                        .hint_text(t("Путь папки", "Folder path"))
                        .desired_width(150.0),
                );
                let app = ui.add_enabled(
                    matches!(self.kind, Kind::All | Kind::Windows),
                    egui::TextEdit::singleline(&mut self.app)
                        .return_key(None)
                        .hint_text(t("Программа", "Application"))
                        .desired_width(125.0),
                );
                // File events do not carry application information.
                if folder.changed() && !self.folder.trim().is_empty() {
                    self.app.clear();
                } else if app.changed() && !self.app.trim().is_empty() {
                    self.folder.clear();
                }
                refresh |= (folder.has_focus() || app.has_focus())
                    && ui.input_mut(|input| {
                        input.consume_key(egui::Modifiers::NONE, egui::Key::Enter)
                    });
                refresh |= ui.button(t("Обновить", "Refresh")).clicked();
            });
            if self.duration.is_some() {
                let (start, end) = self.day();
                let range = self.range();
                let duration = range.until - range.from;
                let mut offset = range.from - start;
                if ui
                    .add(
                        egui::Slider::new(&mut offset, 0..=(end - start - duration))
                            .show_value(false)
                            .text(t("Прокрутка по дню", "Scroll through the day")),
                    )
                    .changed()
                {
                    self.center = start + offset + duration / 2;
                    refresh = true;
                }
            }
        });
        if self.invalid_date {
            ui.label(t(
                "Введите дату в формате ГГГГ-ММ-ДД.",
                "Use a date in YYYY-MM-DD format.",
            ));
        }
        if refresh && valid {
            return Some(self.begin());
        }
        if busy {
            return None;
        }
        let snapshot = self.snapshot.as_ref()?;
        time_axis(ui, &snapshot.range);
        ui.small(t(
            "Колесо меняет масштаб. Нажмите на дорожку для приближения или на отметку файла для подробностей.",
            "Scroll to zoom. Click a track to zoom in or a file marker to see its details.",
        ));
        let duration = snapshot.range.until - snapshot.range.from;
        let file_marks = (duration <= 15 * MINUTE && snapshot.rows.len() <= ROW_LIMIT)
            .then_some(snapshot.rows.as_slice());
        let zoom = track(
            ui,
            t("Файлы", "Files"),
            &snapshot.files,
            Color32::from_rgb(66, 157, 200),
            &snapshot.range,
            file_marks,
        );
        let window_zoom = track(
            ui,
            t("Окна", "Windows"),
            &snapshot.windows,
            Color32::from_rgb(146, 118, 205),
            &snapshot.range,
            None,
        );
        if let Some(TrackAction::Select(index)) = zoom {
            self.selected = Some(index);
        }
        if let Some(TrackAction::Zoom(center, inward)) = zoom.or(window_zoom) {
            let (start, end) = self.day();
            let next = if inward {
                (duration / 2).max(MINUTE)
            } else {
                (duration * 2).min(end - start)
            };
            if next != duration {
                self.center = center;
                self.duration = (next < end - start).then_some(next);
                return Some(self.begin());
            }
        }
        ui.separator();
        if snapshot.rows.is_empty() {
            ui.label(t(
                "В этом диапазоне нет событий по выбранным фильтрам.",
                "There are no matching events in this range.",
            ));
        }
        if let Some(row) = self.selected.and_then(|index| snapshot.rows.get(index)) {
            ui.strong(t("Подробности", "Details"));
            ui.label(format!("{} · {}", clock(row.ts), row_label(lang, row)));
            ui.label(&row.name);
            if let Some(detail) = &row.detail {
                ui.small(if row.window {
                    t("Заголовок окна", "Window title")
                } else {
                    t("Предыдущий путь", "Previous path")
                });
                ui.label(detail);
            }
            if row.window {
                ui.label(format!(
                    "{} — {}",
                    clock(row.ts),
                    row.end
                        .map_or_else(|| t("интервал открыт", "interval open").into(), clock)
                ));
            }
        }
        if snapshot.rows.len() > ROW_LIMIT {
            ui.label(t("Показаны 500 последних записей диапазона. Приблизьте дорожку или уточните фильтры.", "Showing the latest 500 rows. Zoom in or refine the filters."));
        }
        let height = ui.spacing().interact_size.y;
        egui::ScrollArea::vertical()
            .id_salt("timeline-rows")
            .show_rows(
                ui,
                height,
                snapshot.rows.len().min(ROW_LIMIT),
                |ui, indices| {
                    for index in indices {
                        let row = &snapshot.rows[index];
                        let label = row_label(lang, row);
                        let count = row
                            .count
                            .map_or_else(String::new, |count| format!(" ×{count}"));
                        let title = format!("{} · {label}{count} · {}", clock(row.ts), row.name);
                        if ui
                            .add(
                                egui::Button::selectable(self.selected == Some(index), &title)
                                    .min_size(Vec2::new(0.0, height))
                                    .truncate(),
                            )
                            .on_hover_text(title)
                            .clicked()
                        {
                            self.selected = (self.selected != Some(index)).then_some(index);
                        }
                    }
                },
            );
        None
    }

    pub fn begin(&mut self) -> Range {
        self.selected = None;
        self.snapshot = None;
        self.range()
    }
}

fn row_label(lang: Lang, row: &backtrail_core::timeline::Row) -> &str {
    if row.window {
        return local(lang, "Окно", "Window");
    }
    let renamed = row.operation == "move"
        && row.detail.as_deref().is_some_and(|old| {
            let old = std::path::Path::new(old);
            let new = std::path::Path::new(&row.name);
            old.parent() == new.parent() && old.file_name() != new.file_name()
        });
    operation(lang, &row.operation, renamed)
}

fn clock(ms: i64) -> String {
    local_time(ms)
        .and_then(|time| {
            time.format(format_description!("[hour]:[minute]:[second]"))
                .ok()
        })
        .unwrap_or_default()
}

pub(crate) fn local_time(ms: i64) -> Option<OffsetDateTime> {
    let time = OffsetDateTime::from_unix_timestamp(ms.div_euclid(1000)).ok()?;
    Some(time.to_offset(UtcOffset::local_offset_at(time).unwrap_or(UtcOffset::UTC)))
}

fn time_axis(ui: &mut egui::Ui, range: &Range) {
    use egui::{Align2, FontId};
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 22.0), Sense::hover());
    let painter = ui.painter_at(rect);
    let color = ui.visuals().weak_text_color();
    let divisions = if rect.width() >= 440.0 { 4 } else { 1 };
    for tick in 0..=divisions {
        let ts = range.from + (range.until - range.from) * tick / divisions;
        let Some(time) = local_time(ts) else { continue };
        let format = if tick == divisions
            && local_time(range.from).is_some_and(|start| start.date() != time.date())
        {
            format_description!("[day].[month] [hour]:[minute]")
        } else if range.until - range.from < 4 * MINUTE {
            format_description!("[hour]:[minute]:[second]")
        } else {
            format_description!("[hour]:[minute]")
        };
        let x = egui::lerp(rect.x_range(), tick as f32 / divisions as f32);
        let align = if tick == 0 {
            Align2::LEFT_TOP
        } else if tick == divisions {
            Align2::RIGHT_TOP
        } else {
            Align2::CENTER_TOP
        };
        painter.text(
            Pos2::new(x, rect.top()),
            align,
            time.format(format).unwrap_or_default(),
            FontId::proportional(12.0),
            color,
        );
        painter.line_segment(
            [
                Pos2::new(x, rect.bottom() - 4.0),
                Pos2::new(x, rect.bottom()),
            ],
            (1.0, color),
        );
    }
}

fn kind_name(lang: Lang, kind: Kind) -> &'static str {
    match kind {
        Kind::All => local(lang, "Все", "All"),
        Kind::Files => local(lang, "Файлы", "Files"),
        Kind::Windows => local(lang, "Окна", "Windows"),
        Kind::FileOperation(op) => operation(lang, op, false),
    }
}

#[derive(Clone, Copy)]
enum TrackAction {
    Zoom(i64, bool),
    Select(usize),
}

fn track(
    ui: &mut egui::Ui,
    label: &str,
    bins: &[i64; BINS],
    color: Color32,
    range: &Range,
    file_marks: Option<&[backtrail_core::timeline::Row]>,
) -> Option<TrackAction> {
    ui.label(label);
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 36.0), Sense::click());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 3.0, ui.visuals().faint_bg_color);
    let width = rect.width() / BINS as f32;
    if width <= 0.0 {
        return None;
    }
    let point = response.hover_pos().or(response.interact_pointer_pos());
    let mut nearest = None;
    if let Some(rows) = file_marks {
        for (index, row) in rows.iter().enumerate().filter(|(_, row)| !row.window) {
            let fraction = (row.ts - range.from) as f32 / (range.until - range.from) as f32;
            let x = egui::lerp(rect.x_range(), fraction);
            let y = rect.top() + 6.0 + (index % 4) as f32 * 8.0;
            let distance = point.map_or(f32::INFINITY, |point| point.distance(Pos2::new(x, y)));
            if distance < 7.0 && nearest.is_none_or(|(_, best)| distance < best) {
                nearest = Some((index, distance));
            }
            painter.circle_filled(Pos2::new(x, y), 3.0, color);
        }
    } else {
        let max = bins.iter().copied().max().unwrap_or(1).max(1) as f32;
        for (index, count) in bins
            .iter()
            .copied()
            .enumerate()
            .filter(|(_, count)| *count > 0)
        {
            let left = rect.left() + index as f32 * width;
            let height = (rect.height() * count as f32 / max).max(3.0);
            painter.rect_filled(
                Rect::from_min_max(
                    Pos2::new(left, rect.bottom() - height),
                    Pos2::new(left + width * 0.93, rect.bottom()),
                ),
                1.0,
                color,
            );
        }
    }
    let point = point?;
    let index = (((point.x - rect.left()) / width) as usize).min(BINS - 1);
    let start = range.from + range.bin_ms() * index as i64;
    let end = (start + range.bin_ms()).min(range.until);
    let scroll = ui.input(|input| {
        input
            .events
            .iter()
            .filter_map(|event| match event {
                egui::Event::MouseWheel { delta, .. } => Some(delta.y),
                _ => None,
            })
            .sum::<f32>()
    });
    let click = response.clicked();
    if let (Some(rows), Some((index, _))) = (file_marks, nearest) {
        let row = &rows[index];
        response.on_hover_text(format!("{} · {}", clock(row.ts), row.name));
        if click {
            return Some(TrackAction::Select(index));
        }
    } else {
        response.on_hover_text(format!(
            "{} — {} · {}",
            clock(start),
            clock(end),
            bins[index]
        ));
    }
    let fraction = ((point.x - rect.left()) / rect.width()).clamp(0.0, 1.0);
    let center = range.from + (fraction * (range.until - range.from) as f32) as i64;
    (click || scroll != 0.0).then_some(TrackAction::Zoom(center, click || scroll > 0.0))
}
