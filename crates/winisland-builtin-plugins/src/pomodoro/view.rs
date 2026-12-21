// Modified by MOSS-dev-code, 2026-12;
use std::time::Instant;

use winisland_plugin_api::sdk::{
    DrawListBuilder, Error, Host, Rect as DrawRect, Rgba, Size, TextStyle,
};
use winisland_plugin_api::*;

use super::locale;
use super::{Action, Phase, State, total_ms};

const LEFT: f32 = 24.0;
const RIGHT: f32 = 24.0;
const BUTTON_Y: f32 = 148.0;
const BUTTON_H: f32 = 36.0;
const BUTTON_GAP: f32 = 8.0;
const ACCENT_FOCUS: Rgba = Rgba::from_argb(0xffff9f0a);
const ACCENT_SHORT: Rgba = Rgba::from_argb(0xff30d158);
const ACCENT_LONG: Rgba = Rgba::from_argb(0xff5ac8fa);
const TEXT: Rgba = Rgba::from_argb(0xf5ffffff);
const DIM: Rgba = Rgba::from_argb(0x9effffff);
const TRACK: Rgba = Rgba::from_argb(0x2effffff);
const SECONDARY: Rgba = Rgba::from_argb(0x1cffffff);
const SECONDARY_HOVER: Rgba = Rgba::from_argb(0x30ffffff);

pub(crate) const ACTIONS: [Action; 3] = [Action::Primary, Action::Reset, Action::Skip];

type BtnRect = (f32, f32, f32, f32);

fn button_rects(width: f32) -> [BtnRect; 3] {
    let available = (width - LEFT - RIGHT).max(180.0);
    let secondary = 72.0;
    let primary = (available - secondary * 2.0 - BUTTON_GAP * 2.0).max(64.0);
    [
        (LEFT, BUTTON_Y, primary, BUTTON_H),
        (LEFT + primary + BUTTON_GAP, BUTTON_Y, secondary, BUTTON_H),
        (
            LEFT + primary + BUTTON_GAP + secondary + BUTTON_GAP,
            BUTTON_Y,
            secondary,
            BUTTON_H,
        ),
    ]
}

pub(crate) fn regions(width: f32, height: f32) -> (Vec<InputRegionV2>, Vec<Action>) {
    let rects = button_rects(width);
    let mut regions = Vec::with_capacity(rects.len());
    for (index, rect) in rects.into_iter().enumerate() {
        if rect.1 < 0.0 || rect.1 + rect.3 > height {
            continue;
        }
        regions.push(InputRegionV2 {
            id: index as u64 + 1,
            x: rect.0,
            y: rect.1,
            width: rect.2,
            height: rect.3,
            flags: INPUT_POINTER,
            ..Default::default()
        });
    }
    (regions, ACTIONS.to_vec())
}

fn accent(phase: Phase) -> Rgba {
    match phase {
        Phase::Focus => ACCENT_FOCUS,
        Phase::ShortBreak => ACCENT_SHORT,
        Phase::LongBreak => ACCENT_LONG,
    }
}

fn phase_name(phase: Phase, text: &locale::Text) -> &'static str {
    match phase {
        Phase::Focus => text.focus,
        Phase::ShortBreak => text.short_break,
        Phase::LongBreak => text.long_break,
    }
}

fn phase_hint(phase: Phase, text: &locale::Text) -> &'static str {
    match phase {
        Phase::Focus => text.focus_hint,
        Phase::ShortBreak => text.short_hint,
        Phase::LongBreak => text.long_hint,
    }
}

fn clock(remaining_ms: u64) -> String {
    let seconds = remaining_ms.div_ceil(1000);
    format!("{:02}:{:02}", seconds / 60, seconds % 60)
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

    fn text_center(&mut self, text: &str, rect: BtnRect, size: f32, weight: u16, color: Rgba) {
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

    fn fill(&mut self, rect: BtnRect, radius: f32, color: Rgba) {
        self.list
            .fill_round_rect(DrawRect::new(rect.0, rect.1, rect.2, rect.3), radius, color);
    }
}

pub(crate) fn draw(
    host: &Host,
    state: &State,
    width: f32,
    height: f32,
    now: Instant,
) -> Result<DrawListBuilder, Error> {
    let text = locale::text(&state.language);
    let saved = &state.saved;
    let remaining = state.remaining(now);
    let total = total_ms(saved.phase, &saved.settings).max(1);
    let color = accent(saved.phase);
    let mut view = View {
        host,
        list: DrawListBuilder::new(Size::new(width.max(1.0), height.max(1.0))),
        error: None,
    };

    view.text_at(text.title, LEFT, 14.0, 15.0, 650, TEXT);
    let round = locale::fill2(
        text.round,
        &saved.cycle_focus.to_string(),
        &saved.settings.long_every.to_string(),
    );
    let round_width = view.width(&round, 10.5, 500);
    view.text_at(&round, width - RIGHT - round_width, 17.0, 10.5, 500, DIM);

    let clock = clock(remaining);
    let clock_width = view.width(&clock, 54.0, 600);
    view.text_at(&clock, (width - clock_width) * 0.5, 41.0, 54.0, 600, TEXT);

    let bar_x = width * 0.5 - 96.0;
    view.fill((bar_x, 113.0, 192.0, 4.0), 2.0, TRACK);
    let elapsed = total.saturating_sub(remaining).min(total);
    let progress = elapsed as f32 / total as f32;
    if progress > 0.0 {
        view.fill((bar_x, 113.0, (192.0 * progress).max(4.0), 4.0), 2.0, color);
    }

    let hint = format!(
        "{} · {}",
        phase_name(saved.phase, text),
        phase_hint(saved.phase, text)
    );
    let fitted = if view.width(&hint, 11.5, 500) > width - LEFT - RIGHT {
        phase_name(saved.phase, text)
    } else {
        hint.as_str()
    };
    let hint_width = view.width(fitted, 11.5, 500);
    view.text_at(fitted, (width - hint_width) * 0.5, 126.0, 11.5, 500, DIM);

    let rects = button_rects(width);
    let primary_label = if state.running() {
        text.pause
    } else if remaining < total {
        text.resume
    } else {
        text.start
    };
    let primary_hover = state.hover == Some(Action::Primary);
    view.fill(
        rects[0],
        BUTTON_H * 0.5,
        if primary_hover {
            color
        } else {
            color.with_alpha(235)
        },
    );
    view.text_center(primary_label, rects[0], 13.0, 650, Rgba::WHITE);
    for (index, label) in [(1, text.reset), (2, text.skip)] {
        let action = if index == 1 {
            Action::Reset
        } else {
            Action::Skip
        };
        let hovered = state.hover == Some(action);
        view.fill(
            rects[index],
            BUTTON_H * 0.5,
            if hovered { SECONDARY_HOVER } else { SECONDARY },
        );
        view.text_center(label, rects[index], 12.0, 550, TEXT);
    }
    if let Some(error) = view.error {
        Err(error)
    } else {
        Ok(view.list)
    }
}
