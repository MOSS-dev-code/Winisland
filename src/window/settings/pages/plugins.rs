// Modified by MOSS-dev-code, 2026-12;
use std::cell::RefCell;
use std::collections::HashMap;
use winisland_render::FontStyle;
use winisland_render::FontWeight;
use winisland_render::{
    DrawingContext, Image, ImageOptions, Mipmapped, Painter, Point, Radius, Rect, Rgba, Vec2,
};

use crate::plugin::inventory::InstalledPlugin;
use crate::utils::color::SettingsTheme;
use crate::utils::color::settings_color;
use crate::utils::settings_ui::items::{CONTENT_PADDING, SettingsItem, TOGGLE_H, TOGGLE_W};
use crate::utils::settings_ui::{SettingsPainter, ellipsize_text};
use winisland_core::i18n::tr;
use winisland_render::text::FontManager;

use super::super::{
    PLUGIN_DETAIL_KEY, PluginSettingsRequest, SETTINGS_HEADER_H, SIDEBAR_W, SettingsApp,
};

mod detail;
use crate::ui::markdown;

const PLUGIN_CARD_H: f32 = 76.0;
const PLUGIN_CARD_GAP: f32 = 10.0;
const PLUGIN_LIST_TOP: f32 = SETTINGS_HEADER_H + 16.0;
const DETAIL_W: f32 = 460.0;
const DETAIL_ICON_SIZE: f32 = 64.0;

thread_local! {
    static PLUGIN_ICONS: RefCell<HashMap<String, Image>> = RefCell::new(HashMap::new());
}

pub(crate) fn clear_plugin_icon_cache() {
    PLUGIN_ICONS.with(|cache| cache.borrow_mut().clear());
    markdown::clear_cache();
}

impl SettingsApp {
    pub(crate) fn build_plugin_items(&self) -> Vec<SettingsItem> {
        let entry_count = self.plugins.len();
        let state_height = if entry_count == 0 { 126.0 } else { 0.0 };
        let status_height = if self.plugin_status.is_some() {
            62.0
        } else {
            0.0
        };
        let height = PLUGIN_LIST_TOP - SETTINGS_HEADER_H
            + 30.0
            + entry_count as f32 * (PLUGIN_CARD_H + PLUGIN_CARD_GAP)
            + state_height
            + status_height
            + 24.0;
        vec![SettingsItem::Custom { height }]
    }

    pub(crate) fn draw_plugins_page(
        &mut self,
        drawing_context: &mut DrawingContext<'_>,
        painter: Painter<'_>,
        theme: &SettingsTheme,
        width: f32,
        height: f32,
    ) {
        let content_width = width - SIDEBAR_W;
        painter.save();
        painter.clip_rect(Rect::from_xywh(
            SIDEBAR_W,
            PLUGIN_LIST_TOP,
            content_width,
            height - PLUGIN_LIST_TOP,
        ));
        painter.translate(Vec2::new(SIDEBAR_W, -self.scroll_y));
        self.draw_installed_plugins(drawing_context, painter, theme, content_width);
        painter.restore();

        let detail_progress = self.anim.get(PLUGIN_DETAIL_KEY);
        if detail_progress > 0.005 {
            self.draw_plugin_detail(
                drawing_context,
                painter,
                theme,
                width,
                height,
                detail_progress,
            );
        }
    }

    fn draw_installed_plugins(
        &self,
        drawing_context: &mut DrawingContext<'_>,
        painter: Painter<'_>,
        theme: &SettingsTheme,
        width: f32,
    ) {
        let mut y = draw_section_title(painter, theme, tr("plugin_installed"));
        if self.plugins.is_empty() {
            draw_empty_state(painter, theme, width, y + 48.0, &tr("plugin_empty"));
            y += 126.0;
        } else {
            for plugin in &self.plugins {
                let card = plugin_card(width, y);
                draw_card_background(painter, theme, card, self.card_hovered(card));
                draw_plugin_icon(
                    drawing_context,
                    painter,
                    plugin,
                    Rect::from_xywh(card.left + 12.0, card.top + 12.0, 52.0, 52.0),
                );
                draw_card_text(
                    painter,
                    theme,
                    card,
                    &plugin.display_name(),
                    &format!(
                        "{} · v{}{}",
                        plugin.author,
                        plugin.version,
                        if plugin.builtin {
                            format!(" · {}", tr("plugin_builtin"))
                        } else {
                            String::new()
                        }
                    ),
                    142.0,
                );
                draw_toggle(
                    painter,
                    theme,
                    plugin.enabled,
                    card.right - 50.0,
                    card.top + 28.0,
                );
                y += PLUGIN_CARD_H + PLUGIN_CARD_GAP;
            }
        }
        self.draw_plugin_status(painter, theme, width, y);
    }

    fn draw_plugin_status(&self, painter: Painter<'_>, theme: &SettingsTheme, width: f32, y: f32) {
        let Some((message, restart)) = &self.plugin_status else {
            return;
        };
        let fm = FontManager::global();
        let status = Rect::from_xywh(
            CONTENT_PADDING,
            y + 6.0,
            width - CONTENT_PADDING * 2.0,
            48.0,
        );
        painter.fill_round_rect(
            status,
            Radius::uniform(12.0),
            settings_color(theme.accent).with_alpha(28),
        );
        let label = restart.then(|| tr("plugin_restart_now"));
        let label_w = label.as_ref().map_or(0.0, |label| {
            fm.measure_text_cached(label, 12.0, FontWeight::MEDIUM)
        });
        let message = ellipsize_text(
            fm,
            message,
            12.0,
            FontStyle::normal(),
            (status.width() - 28.0 - label_w - if *restart { 24.0 } else { 0.0 }).max(20.0),
        );
        SettingsPainter::new(painter).text(
            &message,
            (status.left + 14.0, status.top + 29.0),
            12.0,
            FontWeight::REGULAR,
            theme.text_pri,
        );
        if let Some(label) = label {
            SettingsPainter::new(painter).text(
                &label,
                (status.right - label_w - 14.0, status.top + 29.0),
                12.0,
                FontWeight::MEDIUM,
                theme.accent,
            );
        }
    }

    pub(crate) fn handle_plugin_click(&mut self) {
        let detail_progress = self.anim.get(PLUGIN_DETAIL_KEY);
        if detail_progress > 0.005 && self.handle_plugin_detail_click() {
            return;
        }
        self.handle_installed_plugin_click();
        self.request_redraw();
    }

    fn handle_installed_plugin_click(&mut self) {
        let Some((index, on_toggle)) = self.installed_plugin_hit() else {
            if self.plugin_restart_hit() {
                self.plugin_request = Some(PluginSettingsRequest::Restart);
            }
            return;
        };
        if on_toggle {
            let plugin = &self.plugins[index];
            self.plugin_request = Some(PluginSettingsRequest::SetEnabled {
                id: plugin.id.clone(),
                enabled: !plugin.enabled,
            });
        } else {
            self.open_plugin_detail(self.plugins[index].id.clone());
        }
    }

    fn open_plugin_detail(&mut self, id: String) {
        self.pending_plugin_uninstall_id = None;
        self.selected_plugin_id = Some(id);
        self.plugin_detail_closing = false;
        self.plugin_detail_scroll = 0.0;
        self.anim.set_with_speed(PLUGIN_DETAIL_KEY, 1.0, 0.24);
    }

    pub(crate) fn open_plugin_detail_by_id(&mut self, id: String) {
        if !self.plugins.iter().any(|plugin| plugin.id == id) {
            return;
        }
        self.open_plugin_detail(id);
        self.request_redraw();
    }

    pub(crate) fn plugin_hovered(&self) -> bool {
        if self.plugin_detail_active() {
            return self.plugin_detail_hovered();
        }
        self.installed_plugin_hit().is_some() || self.plugin_restart_hit()
    }

    fn card_hovered(&self, card: Rect) -> bool {
        !self.plugin_detail_active()
            && card.contains(Point::new(
                self.logical_mouse_pos.0 - SIDEBAR_W,
                self.logical_mouse_pos.1 + self.scroll_y,
            ))
    }

    fn plugin_detail_active(&self) -> bool {
        self.selected_plugin_id.is_some()
    }

    fn installed_plugin_hit(&self) -> Option<(usize, bool)> {
        let (mx, my) = self.plugin_list_mouse();
        let width = self.content_width();
        let mut y = PLUGIN_LIST_TOP + 30.0;
        for (index, _) in self.plugins.iter().enumerate() {
            let card = plugin_card(width, y);
            if card.contains(Point::new(mx, my)) {
                return Some((index, mx >= card.right - 70.0));
            }
            y += PLUGIN_CARD_H + PLUGIN_CARD_GAP;
        }
        None
    }

    fn plugin_restart_hit(&self) -> bool {
        let Some((_, true)) = &self.plugin_status else {
            return false;
        };
        let entry_count = self.plugins.len();
        let empty_height = if entry_count == 0 { 126.0 } else { 0.0 };
        let y = PLUGIN_LIST_TOP
            + 30.0
            + entry_count as f32 * (PLUGIN_CARD_H + PLUGIN_CARD_GAP)
            + empty_height
            + 6.0;
        let width = self.content_width();
        let (mx, my) = self.plugin_list_mouse();
        Rect::from_xywh(width - CONTENT_PADDING - 120.0, y, 120.0, 48.0)
            .contains(Point::new(mx, my))
    }

    fn plugin_list_mouse(&self) -> (f32, f32) {
        (
            self.logical_mouse_pos.0 - SIDEBAR_W,
            self.logical_mouse_pos.1 + self.scroll_y,
        )
    }
}

fn draw_section_title(painter: Painter<'_>, theme: &SettingsTheme, title: String) -> f32 {
    SettingsPainter::new(painter).text(
        &title,
        (CONTENT_PADDING + 4.0, PLUGIN_LIST_TOP + 18.0),
        13.0,
        FontWeight::SEMIBOLD,
        theme.text_pri,
    );
    PLUGIN_LIST_TOP + 30.0
}

fn plugin_card(width: f32, y: f32) -> Rect {
    Rect::from_xywh(
        CONTENT_PADDING,
        y,
        width - CONTENT_PADDING * 2.0,
        PLUGIN_CARD_H,
    )
}

fn draw_card_background(painter: Painter<'_>, theme: &SettingsTheme, card: Rect, hovered: bool) {
    let fill = if hovered {
        theme.card_highlight
    } else {
        theme.group_bg
    };
    painter.fill_round_rect(card, Radius::uniform(13.0), settings_color(fill));
    painter.stroke_round_rect(
        Rect::from_xywh(
            card.left + 0.375,
            card.top + 0.375,
            card.width() - 0.75,
            card.height() - 0.75,
        ),
        Radius::uniform(12.625),
        0.75,
        settings_color(theme.group_border),
    );
}

fn draw_card_text(
    painter: Painter<'_>,
    theme: &SettingsTheme,
    card: Rect,
    name: &str,
    subtitle: &str,
    reserved_width: f32,
) {
    let fm = FontManager::global();
    let available = (card.width() - reserved_width).max(20.0);
    let name = ellipsize_text(fm, name, 14.0, FontWeight::SEMIBOLD, available);
    SettingsPainter::new(painter).text(
        &name,
        (card.left + 76.0, card.top + 29.0),
        14.0,
        FontWeight::SEMIBOLD,
        theme.text_pri,
    );
    let subtitle = ellipsize_text(fm, subtitle, 11.5, FontStyle::normal(), available);
    SettingsPainter::new(painter).text(
        &subtitle,
        (card.left + 76.0, card.top + 51.0),
        11.5,
        FontWeight::REGULAR,
        theme.text_sec,
    );
}

fn draw_empty_state(
    painter: Painter<'_>,
    theme: &SettingsTheme,
    width: f32,
    baseline: f32,
    title: &str,
) {
    SettingsPainter::new(painter).centered_text(
        title,
        (width / 2.0, baseline),
        13.0,
        FontWeight::REGULAR,
        theme.text_sec,
    );
}

fn draw_toggle(painter: Painter<'_>, theme: &SettingsTheme, enabled: bool, x: f32, y: f32) {
    crate::utils::settings_ui::draw_switch(
        painter,
        x + 37.0 - TOGGLE_W,
        y + 10.0 - TOGGLE_H / 2.0,
        f32::from(u8::from(enabled)),
        true,
        theme,
    );
}

pub(super) fn draw_plugin_icon(
    drawing_context: &mut DrawingContext<'_>,
    painter: Painter<'_>,
    plugin: &InstalledPlugin,
    rect: Rect,
) {
    draw_plugin_icon_data(
        drawing_context,
        painter,
        &plugin.id,
        &plugin.display_name(),
        plugin.icon.as_deref(),
        rect,
    );
}

pub(super) fn draw_plugin_icon_data(
    drawing_context: &mut DrawingContext<'_>,
    painter: Painter<'_>,
    id: &str,
    name: &str,
    icon: Option<&[u8]>,
    rect: Rect,
) {
    if let Some(image) = icon.and_then(|bytes| {
        PLUGIN_ICONS.with(|cache| {
            if let Some(image) = cache.borrow().get(id) {
                return Some(image.clone());
            }
            let image = Image::from_encoded(bytes)?;
            let image = drawing_context.prepare_image(image, Mipmapped::Yes)?;
            cache.borrow_mut().insert(id.to_string(), image.clone());
            Some(image)
        })
    }) {
        let radius = Radius::uniform_vec(Vec2::new(rect.width() * 0.22, rect.height() * 0.22));
        let save_count = painter.save();
        painter.clip_round_rect(rect, radius);
        painter.draw_image(
            &image,
            rect,
            &ImageOptions::default().with_anti_alias(false),
        );
        painter.restore_to(save_count);
        return;
    }
    painter.fill_round_rect(
        rect,
        Radius::uniform(rect.width() * 0.22),
        Rgba::from_rgb(175, 82, 222),
    );
    let initial = name
        .chars()
        .next()
        .unwrap_or('P')
        .to_uppercase()
        .to_string();
    SettingsPainter::new(painter).centered_text(
        &initial,
        (rect.center_x(), rect.center_y() + rect.height() * 0.16),
        rect.height() * 0.44,
        FontWeight::SEMIBOLD,
        Rgba::WHITE,
    );
}
