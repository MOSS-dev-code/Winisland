// Modified by MOSS-dev-code, 2026-12;
use winisland_plugin_api::sdk::{
    DrawListBuilder, Error, Host, Rect as DrawRect, Rgba, Size, TextStyle,
};
use winisland_plugin_api::*;

use super::locale;
use super::state::{Action, Field, LocalTime, Quick, State};

const LEFT: f32 = 24.0;
const RIGHT: f32 = 24.0;
const HEADER_TOP: f32 = 13.0;
const LIST_TOP: f32 = 46.0;
const ROW_HEIGHT: f32 = 34.0;
const VISIBLE_ROWS: usize = 4;
const FIELD_RADIUS: f32 = 10.0;
const ACCENT: Rgba = Rgba::from_argb(0xff0a84ff);
const TEXT: Rgba = Rgba::from_argb(0xf5ffffff);
const DIM: Rgba = Rgba::from_argb(0x9effffff);
const FAINT: Rgba = Rgba::from_argb(0x60ffffff);
const ROW_BACKGROUND: Rgba = Rgba::from_argb(0x14ffffff);
const FIELD_BACKGROUND: Rgba = Rgba::from_argb(0x1affffff);
const DANGER: Rgba = Rgba::from_argb(0xffff6b6b);
const WARNING: Rgba = Rgba::from_argb(0xffffb454);

pub(crate) const VISIBLE_COUNT: usize = VISIBLE_ROWS;

fn content(width: f32) -> (f32, f32) {
    (LEFT, (width - RIGHT).max(LEFT + 1.0))
}

fn header_rect() -> (f32, f32, f32) {
    (HEADER_TOP, 26.0, 28.0)
}

fn new_button_rect(width: f32) -> (f32, f32, f32, f32) {
    let (_, right) = content(width);
    (right - 58.0, HEADER_TOP, 58.0, 26.0)
}

fn editor_rects(width: f32, height: f32) -> EditorRects {
    let (left, right) = content(width);
    let w = right - left;
    let title_y = 36.0;
    let reminder_y = 73.0;
    let quick_y = 109.0;
    let quick_gap = 5.0;
    let quick_w = (w - quick_gap * 3.0) / 4.0;
    let button_h = 26.0;
    let button_y = height - 14.0 - button_h;
    let save_w = 72.0;
    let cancel_w = 64.0;
    let delete_w = 62.0;
    let save = (right - save_w, button_y, save_w, button_h);
    let cancel = (save.0 - 6.0 - cancel_w, button_y, cancel_w, button_h);
    let delete = (left, button_y, delete_w, button_h);
    EditorRects {
        title: (left, title_y, w, 32.0),
        reminder: (left, reminder_y, w, 30.0),
        quick: std::array::from_fn(|index| {
            (
                left + index as f32 * (quick_w + quick_gap),
                quick_y,
                quick_w,
                21.0,
            )
        }),
        hint: (left + 2.0, quick_y + 27.0, w - 4.0, 15.0),
        delete,
        cancel,
        save,
    }
}

struct EditorRects {
    title: (f32, f32, f32, f32),
    reminder: (f32, f32, f32, f32),
    quick: [(f32, f32, f32, f32); 4],
    hint: (f32, f32, f32, f32),
    delete: (f32, f32, f32, f32),
    cancel: (f32, f32, f32, f32),
    save: (f32, f32, f32, f32),
}

fn row_rect(width: f32, index: usize) -> (f32, f32, f32, f32) {
    let (left, right) = content(width);
    (
        left,
        LIST_TOP + index as f32 * ROW_HEIGHT + 2.0,
        right - left,
        ROW_HEIGHT - 4.0,
    )
}

fn checkbox_rect(row: (f32, f32, f32, f32)) -> (f32, f32, f32, f32) {
    (row.0 + 2.0, row.1 + 1.0, 31.0, row.3 - 2.0)
}

fn region(id: u64, rect: (f32, f32, f32, f32), flags: u32) -> InputRegionV2 {
    InputRegionV2 {
        id,
        x: rect.0,
        y: rect.1,
        width: rect.2,
        height: rect.3,
        flags,
        ..Default::default()
    }
}

pub(crate) fn regions(state: &State, width: f32, height: f32) -> (Vec<InputRegionV2>, Vec<Action>) {
    let mut regions = Vec::new();
    let mut actions = Vec::new();
    let mut push = |rect: (f32, f32, f32, f32), flags: u32, action: Action| {
        if rect.2 <= 0.0 || rect.3 <= 0.0 {
            return;
        }
        actions.push(action);
        regions.push(region(actions.len() as u64, rect, flags));
    };
    if let Some(editor) = &state.editing {
        let rects = editor_rects(width, height);
        push(
            rects.title,
            INPUT_POINTER | INPUT_KEYBOARD,
            Action::Field(Field::Title),
        );
        push(
            rects.reminder,
            INPUT_POINTER | INPUT_KEYBOARD,
            Action::Field(Field::Reminder),
        );
        for (index, quick) in Quick::ALL.into_iter().enumerate() {
            push(rects.quick[index], INPUT_POINTER, Action::Quick(quick));
        }
        if editor.id.is_some() {
            push(rects.delete, INPUT_POINTER, Action::Delete);
        }
        push(rects.cancel, INPUT_POINTER, Action::Cancel);
        push(rects.save, INPUT_POINTER, Action::Save);
        return (regions, actions);
    }
    let (left, right) = content(width);
    let list = (left, LIST_TOP, right - left, height - 14.0 - LIST_TOP);
    let max_scroll = state.saved.ordered().len().saturating_sub(VISIBLE_ROWS);
    let mut list_flags = INPUT_SCROLL;
    if state.scroll == 0 {
        list_flags |= INPUT_SCROLL_AT_START;
    }
    if state.scroll >= max_scroll {
        list_flags |= INPUT_SCROLL_AT_END;
    }
    push(list, list_flags, Action::List);
    push(new_button_rect(width), INPUT_POINTER, Action::New);
    let order = state.saved.ordered();
    for (visible, &index) in order
        .iter()
        .skip(state.scroll)
        .take(VISIBLE_ROWS)
        .enumerate()
    {
        let Some(todo) = state.saved.todos.get(index) else {
            continue;
        };
        let row = row_rect(width, visible);
        push(row, INPUT_POINTER, Action::Row(todo.id));
        push(checkbox_rect(row), INPUT_POINTER, Action::Toggle(todo.id));
    }
    (regions, actions)
}

pub(crate) fn draw(
    host: &Host,
    state: &State,
    width: f32,
    height: f32,
    now: LocalTime,
) -> Result<DrawListBuilder, Error> {
    let mut view = View {
        host,
        list: DrawListBuilder::new(Size::new(width.max(1.0), height.max(1.0))),
        error: None,
    };
    if let Some(editor) = &state.editing {
        draw_editor(&mut view, state, editor, width, height);
    } else {
        draw_list(&mut view, state, width, height, now);
    }
    if let Some(error) = view.error {
        Err(error)
    } else {
        Ok(view.list)
    }
}

struct View<'a> {
    host: &'a Host,
    list: DrawListBuilder,
    error: Option<Error>,
}

impl View<'_> {
    fn measure(&mut self, text: &str, size: f32, weight: u16) -> TextMetricsV2 {
        let mut style = TextStyle::default_at(size);
        style.weight = weight;
        match self
            .host
            .text()
            .and_then(|api| api.measure_style(text, &style))
        {
            Ok(metrics) => metrics,
            Err(error) => {
                if self.error.is_none() {
                    self.error = Some(error);
                }
                TextMetricsV2::default()
            }
        }
    }

    fn width(&mut self, text: &str, size: f32, weight: u16) -> f32 {
        self.measure(text, size, weight).width
    }

    fn fit(&mut self, text: &str, size: f32, weight: u16, max_width: f32) -> String {
        if max_width <= 0.0 {
            return String::new();
        }
        if self.width(text, size, weight) <= max_width {
            return text.to_owned();
        }
        let ellipsis = "…";
        let mut out = String::new();
        for character in text.chars() {
            let mut candidate = out.clone();
            candidate.push(character);
            candidate.push_str(ellipsis);
            if self.width(&candidate, size, weight) > max_width {
                break;
            }
            out.push(character);
        }
        if out.is_empty() {
            String::new()
        } else {
            out.push_str(ellipsis);
            out
        }
    }

    fn text_at(&mut self, text: &str, x: f32, top: f32, size: f32, weight: u16, color: Rgba) {
        if text.is_empty() {
            return;
        }
        let mut style = TextStyle::default_at(size);
        style.weight = weight;
        let metrics = self.measure(text, size, weight);
        let height = metrics.height.max(size) + size * 0.5;
        let width = metrics.width.max(1.0) + size * 2.0;
        self.list
            .text(text, DrawRect::new(x, top, width, height), &style, color);
    }

    fn text_center(
        &mut self,
        text: &str,
        rect: (f32, f32, f32, f32),
        size: f32,
        weight: u16,
        color: Rgba,
    ) {
        let metrics = self.measure(text, size, weight);
        let height = metrics.height.max(size);
        self.text_at(
            text,
            rect.0 + (rect.2 - metrics.width) * 0.5,
            rect.1 + (rect.3 - height) * 0.5,
            size,
            weight,
            color,
        );
    }

    fn fill(&mut self, rect: (f32, f32, f32, f32), radius: f32, color: Rgba) {
        self.list
            .fill_round_rect(DrawRect::new(rect.0, rect.1, rect.2, rect.3), radius, color);
    }
}

fn draw_list(view: &mut View, state: &State, width: f32, height: f32, now: LocalTime) {
    let text = state.text();
    let (left, right) = content(width);
    let (header_y, _, _) = header_rect();
    view.text_at(text.title, left + 4.0, header_y + 3.0, 15.0, 650, TEXT);
    let (open, done) = state.saved.counts();
    let summary = locale::fill2(text.summary, &open.to_string(), &done.to_string());
    let new_rect = new_button_rect(width);
    let summary_x = left + 48.0;
    let max_summary = (new_rect.0 - 10.0 - summary_x).max(0.0);
    let summary = view.fit(&summary, 10.0, 450, max_summary);
    view.text_at(&summary, summary_x, header_y + 8.0, 10.0, 450, DIM);

    let new_rect_sdk = DrawRect::new(new_rect.0, new_rect.1, new_rect.2, new_rect.3);
    view.list.fill_round_rect(new_rect_sdk, 8.0, ACCENT);
    view.text_center(text.new_task, new_rect, 11.0, 650, Rgba::WHITE);

    let list_rect = (left, LIST_TOP, right - left, height - 14.0 - LIST_TOP);
    let order = state.saved.ordered();
    if order.is_empty() {
        let center_y = list_rect.1 + list_rect.3 * 0.42;
        let title_w = view.width(text.empty, 15.0, 650);
        view.text_at(
            text.empty,
            left + (right - left - title_w) * 0.5,
            center_y,
            15.0,
            650,
            TEXT,
        );
        let hint = view.fit(text.empty_hint, 11.0, 450, right - left - 16.0);
        let hint_w = view.width(&hint, 11.0, 450);
        view.text_at(
            &hint,
            left + (right - left - hint_w) * 0.5,
            center_y + 24.0,
            11.0,
            450,
            DIM,
        );
        return;
    }
    let max_scroll = order.len().saturating_sub(VISIBLE_ROWS);
    let scroll = state.scroll.min(max_scroll);
    for (visible, &index) in order.iter().skip(scroll).take(VISIBLE_ROWS).enumerate() {
        let Some(todo) = state.saved.todos.get(index) else {
            continue;
        };
        let row = row_rect(width, visible);
        let completed = todo.completed;
        view.fill(
            row,
            10.0,
            if completed {
                Rgba::from_argb(0x0bffffff)
            } else {
                ROW_BACKGROUND
            },
        );
        let box_rect = checkbox_rect(row);
        let center_x = box_rect.0 + 15.0;
        let center_y = row.1 + row.3 * 0.5;
        if completed {
            view.list.fill_circle(center_x, center_y, 7.0, ACCENT);
            view.list.stroke_line(
                (center_x - 3.4, center_y),
                (center_x - 0.8, center_y + 2.6),
                1.7,
                Rgba::WHITE,
            );
            view.list.stroke_line(
                (center_x - 0.8, center_y + 2.6),
                (center_x + 3.8, center_y - 2.8),
                1.7,
                Rgba::WHITE,
            );
        } else {
            view.list
                .fill_circle(center_x, center_y, 7.0, Rgba::from_argb(0x24ffffff));
            view.list.stroke_round_rect(
                DrawRect::new(center_x - 7.0, center_y - 7.0, 14.0, 14.0),
                7.0,
                1.3,
                DIM,
            );
        }
        let title_color = if completed { FAINT } else { TEXT };
        let right_edge = row.0 + row.2 - 10.0;
        let mut title_right = right_edge;
        if let Some(reminder) = todo.reminder {
            let label = reminder.display(now, &state.language);
            let label = view.fit(&label, 10.0, 500, 110.0);
            let label_w = view.width(&label, 10.0, 500);
            let color = if completed {
                FAINT
            } else if reminder <= now {
                WARNING
            } else {
                DIM
            };
            view.text_at(
                &label,
                right_edge - label_w,
                row.1 + (row.3 - 11.0) * 0.5,
                10.0,
                500,
                color,
            );
            title_right = right_edge - label_w - 10.0;
        }
        let title_x = row.0 + 35.0;
        let title_max = (title_right - title_x).max(0.0);
        let title = view.fit(&todo.title, 13.0, 500, title_max);
        let title_top = row.1 + (row.3 - 14.0) * 0.5;
        view.text_at(&title, title_x, title_top, 13.0, 500, title_color);
        if completed {
            let measured = view.width(&title, 13.0, 500);
            view.list.stroke_line(
                (title_x, row.1 + row.3 * 0.5),
                (title_x + measured, row.1 + row.3 * 0.5),
                1.0,
                FAINT,
            );
        }
    }
    if max_scroll > 0 {
        let list_h = list_rect.3;
        let proportion = VISIBLE_ROWS as f32 / order.len() as f32;
        let thumb_h = (list_h * proportion).max(18.0);
        let progress = scroll as f32 / max_scroll as f32;
        let y = LIST_TOP + (list_h - thumb_h) * progress;
        view.fill(
            (right - 4.0, y, 2.0, thumb_h),
            1.0,
            Rgba::from_argb(0x55ffffff),
        );
    }
}

fn draw_editor(
    view: &mut View,
    state: &State,
    editor: &super::state::Editor,
    width: f32,
    height: f32,
) {
    let text = state.text();
    let (left, _) = content(width);
    let rects = editor_rects(width, height);
    let heading = if editor.id.is_some() {
        text.edit_title
    } else {
        text.new_title
    };
    view.text_at(heading, left + 4.0, 13.0, 15.0, 650, TEXT);

    let draw_field = |view: &mut View,
                      rect: (f32, f32, f32, f32),
                      value: &str,
                      placeholder: &str,
                      active: bool| {
        let background = DrawRect::new(rect.0, rect.1, rect.2, rect.3);
        view.list
            .fill_round_rect(background, FIELD_RADIUS, FIELD_BACKGROUND);
        if active {
            view.list
                .stroke_round_rect(background, FIELD_RADIUS, 1.4, ACCENT);
        } else {
            view.list
                .stroke_round_rect(background, FIELD_RADIUS, 1.0, Rgba::from_argb(0x28ffffff));
        }
        let shown = if value.is_empty() {
            view.fit(placeholder, 12.0, 450, rect.2 - 22.0)
        } else {
            view.fit(value, 12.0, 500, rect.2 - 22.0)
        };
        let color = if value.is_empty() { FAINT } else { TEXT };
        view.text_at(
            &shown,
            rect.0 + 11.0,
            rect.1 + (rect.3 - 13.0) * 0.5,
            12.0,
            500,
            color,
        );
        if active && !value.is_empty() {
            let measured = view.width(&shown, 12.0, 500);
            if measured + 26.0 < rect.2 {
                view.list.stroke_line(
                    (rect.0 + 12.0 + measured + 2.0, rect.1 + 8.0),
                    (rect.0 + 12.0 + measured + 2.0, rect.1 + rect.3 - 8.0),
                    1.0,
                    ACCENT,
                );
            }
        }
    };
    draw_field(
        view,
        rects.title,
        &editor.title,
        text.title_placeholder,
        state.active_field == Some(Field::Title),
    );
    draw_field(
        view,
        rects.reminder,
        &editor.reminder,
        text.reminder_placeholder,
        state.active_field == Some(Field::Reminder),
    );
    let quick_labels = [
        text.quick_10m,
        text.quick_1h,
        text.quick_tomorrow,
        text.quick_clear,
    ];
    for (index, label) in quick_labels.into_iter().enumerate() {
        let rect = rects.quick[index];
        view.fill(rect, 8.0, Rgba::from_argb(0x1affffff));
        let fitted = view.fit(label, 10.0, 500, rect.2 - 6.0);
        view.text_center(&fitted, rect, 10.0, 500, DIM);
    }
    let (hint, hint_color) = if let Some(error) = &editor.error {
        (error.as_str(), DANGER)
    } else {
        (text.reminder_hint, DIM)
    };
    let hint = view.fit(hint, 9.0, 450, rects.hint.2);
    view.text_at(&hint, rects.hint.0, rects.hint.1, 9.0, 450, hint_color);

    if editor.id.is_some() {
        view.fill(rects.delete, 8.0, Rgba::from_argb(0x38ff6b6b));
        view.text_center(text.delete, rects.delete, 11.0, 550, DANGER);
    }
    view.fill(rects.cancel, 8.0, Rgba::from_argb(0x1cffffff));
    view.text_center(text.cancel, rects.cancel, 11.0, 550, TEXT);
    view.fill(rects.save, 8.0, ACCENT);
    view.text_center(text.save, rects.save, 11.0, 650, Rgba::WHITE);
}
