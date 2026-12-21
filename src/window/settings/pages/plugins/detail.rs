// Modified by MOSS-dev-code, 2026-12;
use winisland_render::FontWeight;
use winisland_render::{Painter, Point, Radius, Rect, Rgba, Vec2};

use crate::plugin::inventory::InstalledPlugin;
use crate::utils::color::SettingsTheme;
use crate::utils::color::settings_color;
use crate::utils::settings_ui::{
    ActiveStepperValue, DrawItemsParams, SettingsPainter, SwitchAnimator, content_height,
    draw_items, ellipsize_text, hover_test,
};
use winisland_core::i18n::tr;
use winisland_render::text::FontManager;

use super::super::super::{
    PLUGIN_DETAIL_KEY, PluginSettingsRequest, SETTINGS_HEADER_H, SIDEBAR_W, SettingsApp,
};
use super::super::PageInput;
use super::{DETAIL_ICON_SIZE, DETAIL_W, draw_plugin_icon, draw_toggle, markdown};

const DETAIL_PADDING: f32 = 20.0;
const DETAIL_HEADER_Y: f32 = 80.0;
const DETAIL_ACTION_Y: f32 = DETAIL_HEADER_Y + DETAIL_ICON_SIZE + 16.0;
const DETAIL_DESCRIPTION_Y: f32 = DETAIL_ACTION_Y + BUTTON_H + 20.0;
const BUTTON_H: f32 = 28.0;
const UNINSTALL_BUTTON_W: f32 = 76.0;
const ACTION_GAP: f32 = 8.0;

impl SettingsApp {
    fn plugin_detail_panel_x(&self) -> f32 {
        self.logical_window_size().0 - DETAIL_W * self.anim.get(PLUGIN_DETAIL_KEY)
    }

    pub(crate) fn plugin_detail_contains(&self, mouse_x: f32) -> bool {
        mouse_x >= self.plugin_detail_panel_x()
    }

    pub(super) fn close_plugin_detail(&mut self) {
        self.pending_plugin_uninstall_id = None;
        self.plugin_detail_closing = true;
        self.anim.set_with_speed(PLUGIN_DETAIL_KEY, 0.0, 0.28);
    }

    fn selected_detail_plugin(&self) -> Option<InstalledPlugin> {
        let id = self.selected_plugin_id.as_ref()?;
        self.plugins.iter().find(|plugin| &plugin.id == id).cloned()
    }

    pub(super) fn handle_plugin_detail_click(&mut self) -> bool {
        let Some(installed) = self.selected_detail_plugin() else {
            return false;
        };
        let panel_x = self.plugin_detail_panel_x();
        let (mouse_x, mouse_y) = self.logical_mouse_pos;
        if mouse_x < panel_x {
            self.close_plugin_detail();
            return true;
        }

        let content_point = Point::new(mouse_x, mouse_y + self.plugin_detail_scroll);
        if toggle_rect(panel_x).contains(content_point) {
            self.plugin_request = Some(PluginSettingsRequest::SetEnabled {
                id: installed.id.clone(),
                enabled: !installed.enabled,
            });
            return true;
        }
        if !installed.builtin
            && uninstall_rect(panel_x, safe_github_url(&installed.github_link))
                .contains(content_point)
        {
            if self
                .pending_plugin_uninstall_id
                .as_ref()
                .is_some_and(|id| id == &installed.id)
            {
                self.pending_plugin_uninstall_id = None;
                self.plugin_request = Some(PluginSettingsRequest::Uninstall {
                    id: installed.id.clone(),
                });
            } else {
                self.pending_plugin_uninstall_id = Some(installed.id.clone());
            }
            self.mark_items_dirty();
            self.request_redraw();
            return true;
        }
        if let Some(page) = self.plugin_settings_page_for(&installed.id).cloned() {
            let items = self.plugin_settings_items_for(&page);
            if !items.is_empty() {
                let input = PageInput {
                    x: mouse_x - panel_x,
                    y: mouse_y + self.plugin_detail_scroll,
                    width: DETAIL_W,
                    start_y: plugin_settings_top(&installed),
                    offset_x: panel_x,
                };
                if self.handle_plugin_settings_click(&page, input, self.plugin_detail_scroll) {
                    return true;
                }
            }
        }
        if safe_github_url(&installed.github_link) && github_rect(panel_x).contains(content_point) {
            open_url(&installed.github_link);
            return true;
        }

        let fallback = tr("plugin_readme_empty");
        let readme = installed.readme.as_deref().unwrap_or("");
        let readme = if readme.trim().is_empty() {
            &fallback
        } else {
            readme
        };
        if let Some(link) = markdown::links(
            readme,
            panel_x + DETAIL_PADDING,
            plugin_readme_y(&installed),
            DETAIL_W - DETAIL_PADDING * 2.0,
        )
        .iter()
        .find(|link| link.rect.contains(content_point))
        {
            open_url(&link.url);
        }
        true
    }

    pub(super) fn plugin_detail_hovered(&self) -> bool {
        let Some(installed) = self.selected_detail_plugin() else {
            return false;
        };
        let panel_x = self.plugin_detail_panel_x();
        let point = Point::new(
            self.logical_mouse_pos.0,
            self.logical_mouse_pos.1 + self.plugin_detail_scroll,
        );
        let action_hovered = toggle_rect(panel_x).contains(point)
            || (!installed.builtin
                && uninstall_rect(panel_x, safe_github_url(&installed.github_link))
                    .contains(point));
        if action_hovered
            || (safe_github_url(&installed.github_link) && github_rect(panel_x).contains(point))
        {
            return true;
        }
        if let Some(page) = self.plugin_settings_page_for(&installed.id) {
            let items = self.plugin_settings_items_for(page);
            if !items.is_empty()
                && hover_test(
                    &items,
                    self.logical_mouse_pos.0 - panel_x,
                    self.logical_mouse_pos.1 + self.plugin_detail_scroll,
                    plugin_settings_top(&installed),
                    DETAIL_W,
                )
            {
                return true;
            }
        }
        let fallback = tr("plugin_readme_empty");
        let readme = installed.readme.as_deref().unwrap_or("");
        let readme = if readme.trim().is_empty() {
            &fallback
        } else {
            readme
        };
        markdown::links(
            readme,
            panel_x + DETAIL_PADDING,
            plugin_readme_y(&installed),
            DETAIL_W - DETAIL_PADDING * 2.0,
        )
        .iter()
        .any(|link| link.rect.contains(point))
    }

    pub(super) fn draw_plugin_detail(
        &mut self,
        drawing_context: &mut winisland_render::DrawingContext<'_>,
        painter: Painter<'_>,
        theme: &SettingsTheme,
        win_w: f32,
        win_h: f32,
        progress: f32,
    ) {
        let Some(installed) = self.selected_detail_plugin() else {
            return;
        };
        let panel_x = win_w - DETAIL_W * progress;
        draw_panel_background(painter, theme, panel_x, win_h, progress);
        draw_panel_header(painter, theme, panel_x);

        painter.save();
        painter.clip_rect(Rect::from_xywh(
            panel_x,
            SETTINGS_HEADER_H,
            DETAIL_W,
            win_h - SETTINGS_HEADER_H,
        ));
        painter.translate(Vec2::new(0.0, -self.plugin_detail_scroll));

        let fm = FontManager::global();
        let y = DETAIL_HEADER_Y;
        let icon_rect = Rect::from_xywh(
            panel_x + DETAIL_PADDING,
            y,
            DETAIL_ICON_SIZE,
            DETAIL_ICON_SIZE,
        );
        draw_plugin_icon(drawing_context, painter, &installed, icon_rect);
        let info_x = panel_x + DETAIL_PADDING + DETAIL_ICON_SIZE + 14.0;
        let name_width = panel_x + DETAIL_W - DETAIL_PADDING - 46.0 - info_x;
        let name = ellipsize_text(
            fm,
            &installed.display_name(),
            17.0,
            FontWeight::SEMIBOLD,
            name_width.max(30.0),
        );
        SettingsPainter::new(painter).text(
            &name,
            (info_x, y + 22.0),
            17.0,
            FontWeight::SEMIBOLD,
            theme.text_pri,
        );
        let subtitle = ellipsize_text(
            fm,
            &format!("{} · v{}", installed.author, installed.version),
            11.5,
            winisland_render::FontStyle::normal(),
            DETAIL_W - (info_x - panel_x) - DETAIL_PADDING,
        );
        SettingsPainter::new(painter).text(
            &subtitle,
            (info_x, y + 43.0),
            11.5,
            FontWeight::REGULAR,
            theme.text_sec,
        );

        draw_toggle(
            painter,
            theme,
            installed.enabled,
            panel_x + DETAIL_W - DETAIL_PADDING - 36.0,
            y + 2.0,
        );
        if installed.builtin {
            SettingsPainter::new(painter).text(
                &tr("plugin_builtin"),
                (panel_x + DETAIL_PADDING, DETAIL_ACTION_Y + 18.0),
                11.0,
                FontWeight::MEDIUM,
                theme.text_sec,
            );
        } else {
            draw_uninstall_button(
                painter,
                panel_x,
                safe_github_url(&installed.github_link),
                self.pending_plugin_uninstall_id
                    .as_ref()
                    .is_some_and(|id| id == &installed.id),
            );
        }

        if safe_github_url(&installed.github_link) {
            let button = github_rect(panel_x);
            painter.fill_round_rect(
                button,
                Radius::uniform(BUTTON_H / 2.0),
                settings_color(theme.control_bg),
            );
            SettingsPainter::new(painter).centered_text(
                &tr("plugin_open_github"),
                (button.center_x(), button.top + 18.0),
                11.0,
                FontWeight::MEDIUM,
                settings_color(theme.accent),
            );
        }

        let mut content_y = DETAIL_DESCRIPTION_Y;
        let description = markdown::render(markdown::MarkdownRenderParams {
            painter,
            markdown: &installed.display_description(),
            origin: (panel_x + DETAIL_PADDING, content_y),
            width: DETAIL_W - DETAIL_PADDING * 2.0,
            visible_range: (
                self.plugin_detail_scroll + SETTINGS_HEADER_H,
                self.plugin_detail_scroll + win_h,
            ),
            colors: markdown_colors(theme),
            reveal: None,
        });
        content_y += description.height + 14.0;
        let fallback = tr("plugin_readme_empty");
        let readme = installed.readme.as_deref().unwrap_or("");
        let readme_text = if readme.trim().is_empty() {
            &fallback
        } else {
            readme
        };
        let readme = markdown::render(markdown::MarkdownRenderParams {
            painter,
            markdown: readme_text,
            origin: (panel_x + DETAIL_PADDING, content_y),
            width: DETAIL_W - DETAIL_PADDING * 2.0,
            visible_range: (
                self.plugin_detail_scroll + SETTINGS_HEADER_H,
                self.plugin_detail_scroll + win_h,
            ),
            colors: markdown_colors(theme),
            reveal: None,
        });
        content_y += readme.height + 28.0;
        let settings_page = self.plugin_settings_page_for(&installed.id).cloned();
        if let Some(page) = &settings_page {
            let items = self.plugin_settings_items_for(page);
            if !items.is_empty() {
                let switch_states: Vec<bool> = items
                    .iter()
                    .filter_map(|item| match item {
                        crate::utils::settings_ui::items::SettingsItem::RowSwitch {
                            on, ..
                        } => Some(*on),
                        _ => None,
                    })
                    .collect();
                let switch_anim = SwitchAnimator::new(&switch_states);
                let active_source_button = self.popup.as_ref().map(|popup| {
                    Rect::from_xywh(
                        popup.button_rect.left - panel_x,
                        popup.button_rect.top + self.plugin_detail_scroll,
                        popup.button_rect.width(),
                        popup.button_rect.height(),
                    )
                });
                let active_stepper_value =
                    self.number_input.as_ref().map(|input| ActiveStepperValue {
                        rect: Rect::from_xywh(
                            input.rect.left - panel_x,
                            input.rect.top + self.plugin_detail_scroll,
                            input.rect.width(),
                            input.rect.height(),
                        ),
                        text: &input.text,
                        show_caret: self.frame_count % 60 < 30,
                    });
                let saved = painter.save();
                painter.translate(Vec2::new(panel_x, 0.0));
                draw_items(DrawItemsParams {
                    painter,
                    items: &items,
                    start_y: content_y,
                    width: DETAIL_W,
                    anims: &switch_anim,
                    theme,
                    visible_min_y: self.plugin_detail_scroll,
                    visible_max_y: self.plugin_detail_scroll + win_h,
                    island_style: &self.config.island_style,
                    expanded_width: self.config.expanded_width,
                    expanded_height: self.config.expanded_height,
                    base_width: self.config.base_width,
                    base_height: self.config.base_height,
                    widget_editor_mode: crate::utils::settings_ui::WidgetEditorMode::Expanded,
                    widget_layout: &self.config.widget_layout,
                    plugin_widget_layout: &self.config.plugin_widget_layout,
                    plugin_widgets: &self.plugin_widgets,
                    plugin_frames: &std::collections::HashMap::new(),
                    widget_dragging: self.widget_dragging.as_ref(),
                    widget_drag_hover_slot: self.widget_drag_hover_slot,
                    widget_preview_hover_slot: self.widget_preview_hover_slot,
                    compact_widget_layout: &self.config.compact_widget_layout,
                    compact_widget_dragging: self.compact_widget_dragging,
                    widget_hover: self.widget_hover_visual.as_ref(),
                    widget_hover_progress: self.widget_hover_progress,
                    widget_drop_animation: self.widget_drop_animation.as_ref(),
                    active_source_button,
                    active_stepper_value,
                    hover_pos: Some((
                        self.logical_mouse_pos.0 - panel_x,
                        self.logical_mouse_pos.1 + self.plugin_detail_scroll,
                    )),
                });
                painter.restore_to(saved);
                content_y = content_height(&items, content_y) + 24.0;
            }
        } else if settings_page.is_none() {
            SettingsPainter::new(painter).text(
                &tr("plugin_settings_none"),
                (panel_x + DETAIL_PADDING, content_y + 14.0),
                12.0,
                FontWeight::REGULAR,
                theme.text_sec,
            );
            content_y += 44.0;
        }
        painter.restore();

        self.plugin_detail_max_scroll = (content_y - win_h).max(0.0);
        self.plugin_detail_scroll = self
            .plugin_detail_scroll
            .clamp(0.0, self.plugin_detail_max_scroll);
    }
}

fn draw_uninstall_button(painter: Painter<'_>, panel_x: f32, has_github: bool, confirming: bool) {
    let rect = uninstall_rect(panel_x, has_github);
    let color = Rgba::from_argb(if confirming { 50 } else { 28 }, 255, 69, 58);
    painter.fill_round_rect(rect, Radius::uniform(BUTTON_H / 2.0), color);
    SettingsPainter::new(painter).centered_text(
        &tr(if confirming {
            "plugin_uninstall_confirm"
        } else {
            "plugin_uninstall"
        }),
        (rect.center_x(), rect.top + 18.0),
        11.0,
        FontWeight::MEDIUM,
        Rgba::from_rgb(255, 69, 58),
    );
}

fn draw_panel_background(
    painter: Painter<'_>,
    theme: &SettingsTheme,
    panel_x: f32,
    win_h: f32,
    progress: f32,
) {
    painter.fill_rect(
        Rect::from_xywh(SIDEBAR_W, 0.0, panel_x - SIDEBAR_W, win_h),
        Rgba::from_argb((72.0 * progress) as u8, 0, 0, 0),
    );
    painter.fill_rect(
        Rect::from_xywh(panel_x, 0.0, DETAIL_W, win_h),
        settings_color(theme.win_bg),
    );
    painter.fill_rect(
        Rect::from_xywh(panel_x, 0.0, 0.5, win_h),
        settings_color(theme.separator),
    );
}

fn draw_panel_header(painter: Painter<'_>, theme: &SettingsTheme, panel_x: f32) {
    SettingsPainter::new(painter).text(
        &tr("plugin_details"),
        (panel_x + DETAIL_PADDING, 37.0),
        15.0,
        FontWeight::SEMIBOLD,
        settings_color(theme.text_pri),
    );
}

fn toggle_rect(panel_x: f32) -> Rect {
    Rect::from_xywh(
        panel_x + DETAIL_W - DETAIL_PADDING - 48.0,
        DETAIL_HEADER_Y - 4.0,
        54.0,
        32.0,
    )
}

fn github_rect(panel_x: f32) -> Rect {
    Rect::from_xywh(panel_x + DETAIL_PADDING, DETAIL_ACTION_Y, 116.0, BUTTON_H)
}

fn uninstall_rect(panel_x: f32, has_github: bool) -> Rect {
    Rect::from_xywh(
        panel_x + DETAIL_PADDING + if has_github { 116.0 + ACTION_GAP } else { 0.0 },
        DETAIL_ACTION_Y,
        UNINSTALL_BUTTON_W,
        BUTTON_H,
    )
}

fn plugin_readme_y(plugin: &InstalledPlugin) -> f32 {
    DETAIL_DESCRIPTION_Y
        + markdown::markdown_height(
            &plugin.display_description(),
            DETAIL_W - DETAIL_PADDING * 2.0,
        )
        + 14.0
}

fn plugin_settings_top(plugin: &InstalledPlugin) -> f32 {
    let fallback = tr("plugin_readme_empty");
    let readme = plugin.readme.as_deref().unwrap_or("");
    let readme = if readme.trim().is_empty() {
        fallback.as_str()
    } else {
        readme
    };
    plugin_readme_y(plugin)
        + markdown::markdown_height(readme, DETAIL_W - DETAIL_PADDING * 2.0)
        + 28.0
}

fn safe_github_url(url: &str) -> bool {
    url.starts_with("https://github.com/")
}

fn markdown_colors(theme: &SettingsTheme) -> markdown::MarkdownColors {
    markdown::MarkdownColors {
        text: crate::utils::color::settings_color(theme.text_pri),
        secondary: crate::utils::color::settings_color(theme.text_sec),
        accent: crate::utils::color::settings_color(theme.accent),
        code_background: crate::utils::color::settings_color(theme.control_bg),
        quote_background: crate::utils::color::settings_color(theme.group_bg),
        separator: crate::utils::color::settings_color(theme.separator),
    }
}

fn open_url(url: &str) {
    if !markdown::safe_web_url(url) {
        return;
    }
    if let Err(error) = crate::platform::shell().open_url(url) {
        log::warn!("Could not open link: {error}");
    }
}
