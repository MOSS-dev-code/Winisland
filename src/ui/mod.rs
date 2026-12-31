// Modified by MOSS-dev-code, 2026-12;
use winisland_render::{FontWeight, text::FontManager};

pub mod compact;
pub mod expanded;
pub mod island;
pub(crate) mod lingosoul_chat;
pub(crate) mod markdown;
pub mod plugin;
pub(crate) mod typewriter;
pub mod widget;

/// Fits text into a width, replacing the overflow with an ellipsis.
pub(crate) fn fit_text(text: &str, max_width: f32, size: f32, weight: FontWeight) -> String {
    let font = FontManager::global();
    if font.measure_text_cached(text, size, weight) <= max_width {
        return text.to_owned();
    }
    let mut fitted = String::with_capacity(text.len() + '…'.len_utf8());
    for character in text.chars() {
        fitted.push(character);
        fitted.push('…');
        if font.measure_text_cached(&fitted, size, weight) > max_width {
            fitted.pop();
            fitted.pop();
            break;
        }
        fitted.pop();
    }
    fitted.push('…');
    fitted
}
