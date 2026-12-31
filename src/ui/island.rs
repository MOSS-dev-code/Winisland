// Modified by MOSS-dev-code, 2026-12;
mod background;
mod expanded;
mod mini;
pub(crate) mod multitask;

use std::cell::RefCell;
use std::collections::HashMap;

pub(crate) use mini::{
    LYRIC_WEIGHT as MINI_LYRIC_WEIGHT, lyric_font_size as mini_lyric_font_size,
    lyric_insets as mini_lyric_insets, lyric_pair_height as mini_lyric_pair_height,
};

use self::background::{BackgroundParams, draw_background};
use self::expanded::{ExpandedContentParams, draw_expanded_content};
use self::mini::{MiniContentParams, draw_mini_content};

use crate::core::smtc::MediaInfo;
use crate::ui::compact::CompactOverlay;
use crate::ui::expanded::music_view::{
    SpectrumFill, default_spectrum_fill, get_media_spectrum_fill,
};
use crate::ui::expanded::pager::{self, ExpandedPage, PagerParams};
use crate::ui::fit_text;
use winisland_core::assistant::AssistantProgress;
use winisland_core::config::{
    CompactWidgetSlot, LyricTransitionAnimation, PluginWidgetSlot, WidgetSlot,
};
use winisland_core::lyrics::LyricHighlight;
use winisland_core::multitask::TaskFrame;
use winisland_plugin_host::draw::replay::PreparedFrame;
use winisland_plugin_host::host::PluginHost;
use winisland_render::text::FontManager;
use winisland_render::{
    Backdrop, BlurSpec, DrawingContext, FontWeight, GradientStop, Image, LiquidMaterial,
    LiquidShape, Painter, Path, Point, RasterSurface, Rect, Rgba, TileMode, Vec2,
};

pub struct LayoutParams {
    pub pager_above: bool,
    pub pager_bar_hover: f32,
    pub pager_close_hover: f32,
    pub current_w: f32,
    pub current_h: f32,
    pub current_r: f32,
    pub sigmas: (f32, f32),
    pub shadow_static: bool,
    pub expansion_progress: f32,
    pub view_offset: f32,
    pub compact_scale: f32,
    pub expanded_scale: f32,
    pub hide_progress: f32,
    pub compact_widget_opacity: f32,
    pub island_x: f32,
    pub island_y: f32,
    pub stable_island_y: f32,
    pub base_h: f32,
}

pub struct MediaParams<'a> {
    pub media: &'a MediaInfo,
    pub backdrop: &'a MediaInfo,
    pub music_active: bool,
    pub available_controls: u32,
}

pub struct LyricsParams<'a> {
    pub current_lyric: &'a str,
    pub current_font_family: Option<&'a str>,
    pub current_secondary_lyric: &'a str,
    pub old_lyric: &'a str,
    pub old_font_family: Option<&'a str>,
    pub old_secondary_lyric: &'a str,
    pub lyric_highlight: Option<LyricHighlight>,
    pub lyric_transition: f32,
    pub lyric_transition_animation: LyricTransitionAnimation,
    pub lyric_scroll_offset: f32,
    pub lyric_side_gap: f32,
}

#[derive(Clone, Copy)]
pub struct LiquidOptics {
    pub refraction: f32,
    pub dispersion: f32,
    pub tint: f32,
}

impl LiquidOptics {
    pub(crate) fn apply(self, material: LiquidMaterial) -> LiquidMaterial {
        material
            .with_optics(self.refraction, self.dispersion)
            .with_tint(self.tint)
    }
}

pub struct StyleParams<'a> {
    pub island_style: &'a str,
    pub host_backdrop: bool,
    pub liquid_backdrop: Option<Backdrop>,
    pub liquid_optics: LiquidOptics,
    pub liquid_siri: bool,
    pub lingosoul: LingoSoulStyle,
    pub lingosoul_reply: &'a str,
    pub lingosoul_progress: Option<&'a AssistantProgress>,
    pub lingosoul_chat: Option<&'a crate::ui::lingosoul_chat::ChatPanel>,
    pub use_blur: bool,
    pub font_size: f32,
    pub music_text_y_offset: f32,
    pub music_text_line_spacing: f32,
    pub dt: f32,
    pub expanded_width: f32,
    pub expanded_height: f32,
    pub widget_layout: &'a [WidgetSlot],
    pub plugin_widget_layout: &'a [PluginWidgetSlot],
    pub plugin_widgets: &'a winisland_core::widgets::WidgetManager,
    pub plugin_frames: &'a HashMap<u64, PreparedFrame>,
    pub plugin_host: Option<&'a PluginHost>,
    pub compact_widget_layout: &'a [CompactWidgetSlot],
    pub pages: &'a [ExpandedPage],
}

#[derive(Clone, Copy, Debug, Default)]
pub struct LingoSoulStyle {
    pub drop: f32,
    pub level: f32,
    pub brightness: f32,
    pub pitch: f32,
    pub phase: f32,
    pub dots: f32,
    pub dots_alpha: f32,
    pub dots_exit: Option<LingoSoulDotsExit>,
    pub search: f32,
    pub cover: f32,
    pub unit: f32,
    pub darken: f32,
    pub warmup: bool,
    pub reply: f32,
    pub beam: f32,
    pub panel: f32,
    pub wave_fade: f32,
    pub wave_intro: f32,
    pub wave_time: f32,
    pub(crate) reply_typing: Option<crate::ui::typewriter::Typewriter>,
}

#[derive(Clone, Copy, Debug)]
pub struct LingoSoulDotsExit {
    /// The search capsule's ring geometry stays in the search layout while it exits.
    pub search: bool,
    /// Zero while orbiting; one once every dot has joined the stationary left dot.
    pub converge: f32,
    /// Zero at full size; one when the dots have shrunk away.
    pub shrink: f32,
}

impl LingoSoulStyle {
    fn covers_content(&self) -> f32 {
        self.cover
            .max((self.drop * 4.0).min(1.0))
            .max((self.panel * 3.0).min(1.0))
            .clamp(0.0, 1.0)
    }
}

pub(crate) use self::mini::MiniContent;

const MIN_VISIBLE_OPACITY: f32 = 0.01;
const MIN_BLUR_SIGMA: f32 = 0.1;
const MINI_FADE_RATE: f32 = 1.5;
const COLLAPSED_VISUALIZER_HEIGHT_SCALE: f32 = 0.45;
const BORDER_WIDTH: f32 = 1.0;
const SOLID_STYLE: &str = "default";
const LIQUID_STYLE: &str = "liquid";
const LIQUID_FUSION: f32 = 6.0;
const SOLID_BORDER_ALPHA: u8 = 30;
const EFFECT_BORDER_ALPHA: u8 = 40;

struct CachedShadow {
    key: (i32, i32, i32, i32, u8),
    image: Image,
}

thread_local! {
    static SHADOW_CACHE: RefCell<Option<CachedShadow>> = const { RefCell::new(None) };
}

pub struct DrawIslandParams<'a> {
    pub layout: LayoutParams,
    pub media: MediaParams<'a>,
    pub lyrics: LyricsParams<'a>,
    pub mini_content: Option<MiniContent<'a>>,
    pub compact_overlay: &'a CompactOverlay,
    pub style: StyleParams<'a>,
    pub attention_alpha: f32,
    pub surface: &'a multitask::IslandSurface,
    pub secondary_task: Option<TaskFrame<multitask::activities::Activity>>,
}

pub fn expanded_content_alpha(
    expansion_progress: f32,
    hide_progress: f32,
    compact_overlay_visible: bool,
) -> f32 {
    if compact_overlay_visible {
        0.0
    } else {
        expansion_progress.powi(2).clamp(0.0, 1.0) * (1.0 - hide_progress)
    }
}

pub fn draw_island(
    context: &mut DrawingContext<'_>,
    painter: Painter<'_>,
    params: DrawIslandParams<'_>,
) -> bool {
    let layout = &params.layout;
    let rect = Rect::from_xywh(
        layout.island_x,
        layout.island_y,
        layout.current_w,
        layout.current_h,
    );
    let island_path = &params.surface.primary;
    let blur_filter = if layout.sigmas.0 > MIN_BLUR_SIGMA || layout.sigmas.1 > MIN_BLUR_SIGMA {
        Some(BlurSpec {
            sigma: layout.sigmas,
            tile: None,
        })
    } else {
        None
    };
    if let Some(host) = params.style.plugin_host {
        host.runtime().extensions.begin_frame();
    }
    let (widget_animating, expanded_alpha) = match params.style.liquid_backdrop.as_ref() {
        Some(backdrop)
            if params.style.island_style == LIQUID_STYLE || params.style.lingosoul.drop > 0.0 =>
        {
            draw_liquid_island(context, painter, &params, rect, blur_filter, backdrop)
        }
        _ => {
            draw_expanded_shadow(painter, &params, island_path);
            draw_background_layer(painter, &params, rect, &params.surface.outline);
            draw_island_content(context, painter, &params, rect, blur_filter)
        }
    };
    if params.style.lingosoul.warmup
        && let Some(backdrop) = params.style.liquid_backdrop.as_ref()
    {
        warm_liquid_glass(painter, &params, rect, backdrop);
    }
    draw_island_border(painter, &params);
    multitask::draw_content(
        painter,
        params.surface,
        params.secondary_task,
        layout.compact_scale,
        params
            .style
            .plugin_host
            .map(|host| (host, params.style.plugin_frames)),
    );
    draw_pager(painter, &params, rect, expanded_alpha);
    if params.attention_alpha > 0.0 {
        let layout = &params.layout;
        let inset = -2.0 * layout.compact_scale;
        let outline = Path::continuous_rounded_rect(
            Rect::from_xywh(
                layout.island_x + inset,
                layout.island_y + inset,
                layout.current_w - 2.0 * inset,
                layout.current_h - 2.0 * inset,
            ),
            layout.current_r - inset,
        );
        painter.stroke_path(
            &outline,
            2.5 * layout.compact_scale,
            Rgba::from_argb(
                (220.0 * params.attention_alpha.clamp(0.0, 1.0)) as u8,
                255,
                207,
                45,
            ),
            winisland_render::StrokeCap::Butt,
            winisland_render::StrokeJoin::Miter,
        );
    }
    widget_animating
}

fn draw_expanded_shadow(painter: Painter<'_>, params: &DrawIslandParams<'_>, island_path: &Path) {
    let layout = &params.layout;
    let opacity = layout.expansion_progress.clamp(0.0, 1.0).powi(2)
        * (1.0 - layout.hide_progress).clamp(0.0, 1.0);
    if opacity <= MIN_VISIBLE_OPACITY {
        return;
    }
    let scale = layout.expanded_scale;
    let offset_y = 2.0 * scale;
    let bounds = island_path.bounds();
    let (surface_width, surface_height) = painter.surface_size();
    let margin = bounds
        .left
        .min(surface_width as f32 - bounds.right)
        .min(bounds.top + offset_y)
        .min(surface_height as f32 - bounds.bottom - offset_y)
        .max(0.0);
    let sigma = (3.0 * scale).min(margin / 3.0);
    let alpha = (28.0 * opacity) as u8;
    if layout.shadow_static && sigma > 0.0 {
        let key = (
            (bounds.width() * 16.0).round() as i32,
            (bounds.height() * 16.0).round() as i32,
            (layout.current_r * 16.0).round() as i32,
            (sigma * 16.0).round() as i32,
            alpha,
        );
        let cached = SHADOW_CACHE.with(|cell| {
            let mut cache = cell.borrow_mut();
            if cache.as_ref().is_none_or(|entry| entry.key != key) {
                let padding = (sigma * 3.0 + offset_y).ceil() as i32 + 2;
                let width = bounds.width().ceil() as i32 + padding * 2;
                let height = bounds.height().ceil() as i32 + padding * 2;
                let mut surface = RasterSurface::new(width, height)?;
                surface.clear(Rgba::TRANSPARENT);
                let raster = surface.painter();
                raster.translate(Vec2::new(
                    padding as f32 - bounds.left,
                    padding as f32 - bounds.top,
                ));
                raster.translate(Vec2::new(0.0, offset_y));
                raster.fill_path_blurred(
                    island_path,
                    Rgba::BLACK.with_alpha(alpha),
                    BlurSpec::uniform(sigma),
                );
                *cache = Some(CachedShadow {
                    key,
                    image: surface.snapshot(),
                });
            }
            cache.as_ref().map(|entry| entry.image.clone())
        });
        if let Some(image) = cached {
            let padding = (sigma * 3.0 + offset_y).ceil() + 2.0;
            painter.save();
            painter.clip_path_difference(island_path);
            painter.draw_image_at(
                &image,
                Point::new(bounds.left - padding, bounds.top - padding),
            );
            painter.restore();
            return;
        }
    }
    painter.save();
    painter.clip_path_difference(island_path);
    painter.translate(Vec2::new(0.0, offset_y));
    painter.fill_path_blurred(
        island_path,
        Rgba::BLACK.with_alpha(alpha),
        BlurSpec::uniform(sigma),
    );
    painter.restore();
}

fn draw_background_layer(
    painter: Painter<'_>,
    params: &DrawIslandParams<'_>,
    rect: Rect,
    island_path: &Path,
) {
    draw_background(BackgroundParams {
        painter,
        rect,
        island_path,
        island_style: params.style.island_style,
        host_backdrop: params.style.host_backdrop,
        media: params.media.backdrop,
    });
    let lingosoul = &params.style.lingosoul;
    if lingosoul.drop > 0.001 && lingosoul.wave_fade > 0.001 {
        let mut material = LiquidMaterial::island(params.layout.compact_scale);
        apply_lingosoul_drop(&mut material, lingosoul, params.layout.compact_scale);
        let saved = painter.save();
        painter.clip_path(&params.surface.primary);
        painter.draw_lingosoul_waves(rect, &material, 1.0 - params.layout.hide_progress);
        painter.restore_to(saved);
    }
}

fn draw_expanded_layer(
    context: &mut DrawingContext<'_>,
    painter: Painter<'_>,
    blur_filter: Option<BlurSpec>,
    params: &DrawIslandParams<'_>,
    spectrum_fill: &SpectrumFill,
    alpha: f32,
    visualizer_height_scale: f32,
) -> bool {
    let layout = &params.layout;
    let media = &params.media;
    let style = &params.style;
    draw_expanded_content(
        context,
        ExpandedContentParams {
            painter,
            blur_filter,
            expanded_alpha: alpha,
            pages: style.pages,
            view_offset: layout.view_offset,
            current_w: layout.current_w,
            offset_x: layout.island_x,
            offset_y: layout.island_y,
            current_h: layout.current_h,
            media: media.media,
            music_active: media.music_active,
            available_controls: media.available_controls,
            global_scale: layout.expanded_scale,
            expansion_progress: layout.expansion_progress,
            viz_h_scale: visualizer_height_scale,
            use_blur: style.use_blur,
            font_size: style.font_size,
            music_text_y_offset: style.music_text_y_offset,
            music_text_line_spacing: style.music_text_line_spacing,
            dt: style.dt,
            expanded_width: style.expanded_width,
            expanded_height: style.expanded_height,
            text_color: Rgba::WHITE,
            text_color_sec: Rgba::WHITE,
            spectrum_fill,
            widget_layout: style.widget_layout,
            plugin_widget_layout: style.plugin_widget_layout,
            plugin_widgets: style.plugin_widgets,
            plugin_frames: style.plugin_frames,
            plugin_host: style.plugin_host,
        },
    )
}

fn draw_compact_layer(
    painter: Painter<'_>,
    params: &DrawIslandParams<'_>,
    spectrum_fill: &SpectrumFill,
    alpha: f32,
    visualizer_height_scale: f32,
) {
    let layout = &params.layout;
    let lyrics = &params.lyrics;
    let style = &params.style;
    let has_mini_content = params.mini_content.is_some();
    let center_occupied = crate::ui::widget::compact::has_center_widget(
        style.compact_widget_layout,
        has_mini_content,
    );
    let visible_mini_content = if center_occupied {
        None
    } else {
        params.mini_content
    };
    let (left_extension, right_extension) = crate::ui::widget::compact::side_extensions(
        style.compact_widget_layout,
        center_occupied || has_mini_content,
        has_mini_content,
    );
    let (plugin_left, plugin_right) = crate::ui::plugin::compact_widths(style.plugin_host);
    let left_extension = (left_extension + plugin_left) * layout.compact_scale;
    let right_extension = (right_extension + plugin_right) * layout.compact_scale;
    draw_mini_content(MiniContentParams {
        painter,
        plugin_host: style.plugin_host,
        plugin_frames: style.plugin_frames,
        content: visible_mini_content,
        mini_alpha: alpha,
        current_w: (layout.current_w - left_extension - right_extension).max(0.0),
        global_scale: layout.compact_scale,
        media: params.media.media,
        offset_x: layout.island_x + left_extension,
        stable_offset_y: layout.stable_island_y,
        base_h: layout.base_h,
        spectrum_fill,
        viz_h_scale: visualizer_height_scale,
        current_lyric: lyrics.current_lyric,
        current_font_family: lyrics.current_font_family,
        current_secondary_lyric: lyrics.current_secondary_lyric,
        old_lyric: lyrics.old_lyric,
        old_font_family: lyrics.old_font_family,
        old_secondary_lyric: lyrics.old_secondary_lyric,
        lyric_highlight: lyrics.lyric_highlight,
        expansion_progress: layout.expansion_progress,
        font_size: style.font_size,
        lyric_scroll_offset: lyrics.lyric_scroll_offset,
        lyric_side_gap: lyrics.lyric_side_gap,
        lyric_transition: lyrics.lyric_transition,
        lyric_transition_animation: lyrics.lyric_transition_animation,
        text_color: Rgba::WHITE,
    });
    crate::ui::widget::compact::draw(
        painter,
        style.compact_widget_layout,
        Rect::from_xywh(
            layout.island_x + plugin_left * layout.compact_scale,
            layout.stable_island_y,
            (layout.current_w - (plugin_left + plugin_right) * layout.compact_scale).max(0.0),
            layout.base_h,
        ),
        layout.compact_scale,
        (alpha * layout.compact_widget_opacity * f32::from(u8::MAX)) as u8,
        has_mini_content,
    );
    if let Some(host) = style.plugin_host {
        crate::ui::plugin::draw_compact(
            painter,
            host,
            style.plugin_frames,
            Rect::from_xywh(
                layout.island_x,
                layout.stable_island_y,
                layout.current_w,
                layout.base_h,
            ),
            layout.compact_scale,
            (alpha * layout.compact_widget_opacity * 255.0) as u8,
        );
    }
}

fn draw_pager(painter: Painter<'_>, params: &DrawIslandParams<'_>, rect: Rect, alpha: f32) {
    let pages = params.style.pages;
    if alpha <= MIN_VISIBLE_OPACITY {
        return;
    }
    let backdrop = (params.style.island_style == "dynamic")
        .then(|| crate::utils::backdrop::get_blurred_cover_background(params.media.backdrop))
        .flatten();
    pager::draw(PagerParams {
        painter,
        island: rect,
        count: pages.len(),
        position: params.layout.view_offset,
        scale: params.layout.expanded_scale,
        above: params.layout.pager_above,
        alpha,
        bar_hover: params.layout.pager_bar_hover,
        close_hover: params.layout.pager_close_hover,
        host_blur: params.style.host_backdrop,
        backdrop: backdrop.as_ref(),
        liquid: params
            .style
            .liquid_backdrop
            .as_ref()
            .filter(|_| params.style.island_style == LIQUID_STYLE)
            .map(|backdrop| (backdrop, params.style.liquid_optics)),
    });
}

fn draw_island_border(painter: Painter<'_>, params: &DrawIslandParams<'_>) {
    if params.style.island_style == LIQUID_STYLE {
        return;
    }
    let layout = &params.layout;
    let alpha = if params.style.island_style == SOLID_STYLE {
        SOLID_BORDER_ALPHA
    } else {
        EFFECT_BORDER_ALPHA
    };
    let opacity = if params.style.island_style == SOLID_STYLE {
        1.0 - layout.expansion_progress.clamp(0.0, 1.0)
    } else {
        1.0
    };
    painter.save();
    painter.clip_path(&params.surface.outline);
    painter.stroke_path(
        &params.surface.outline,
        BORDER_WIDTH * 2.0,
        Rgba::WHITE
            .with_alpha((alpha as f32 * opacity * (1.0 - params.style.lingosoul.drop)) as u8),
        winisland_render::StrokeCap::Butt,
        winisland_render::StrokeJoin::Miter,
    );
    painter.restore();
}

fn draw_liquid_island(
    context: &mut DrawingContext<'_>,
    painter: Painter<'_>,
    params: &DrawIslandParams<'_>,
    rect: Rect,
    blur_filter: Option<BlurSpec>,
    backdrop: &Backdrop,
) -> (bool, f32) {
    let layout = &params.layout;
    let expansion = layout.expansion_progress.clamp(0.0, 1.0);
    let scale = layout.compact_scale + (layout.expanded_scale - layout.compact_scale) * expansion;
    let shape = LiquidShape {
        rect,
        radius: layout.current_r,
        secondary: params.surface.secondary,
        smoothing: LIQUID_FUSION * layout.compact_scale,
    };
    let mut material = params
        .style
        .liquid_optics
        .apply(LiquidMaterial::island(scale));
    // The shadow reaches below the island, past the gap an auto-hidden island keeps to the screen edge.
    material.shadow_alpha *= (1.0 - layout.hide_progress).clamp(0.0, 1.0);
    if params.style.liquid_siri {
        material.black_fade = 1.0;
    }
    let lingosoul = params.style.lingosoul;
    if lingosoul.drop > 0.0 {
        apply_lingosoul_drop(&mut material, &lingosoul, scale);
    } else if lingosoul.cover > 0.0 {
        material.black_fade = material.black_fade.max(lingosoul.cover);
    }
    if !painter.draw_liquid_glass(backdrop, &shape, &material, 1.0, 1.0) {
        draw_background_layer(painter, params, rect, &params.surface.outline);
    }
    draw_island_content(context, painter, params, rect, blur_filter)
}

fn draw_island_content(
    context: &mut DrawingContext<'_>,
    painter: Painter<'_>,
    params: &DrawIslandParams<'_>,
    rect: Rect,
    blur_filter: Option<BlurSpec>,
) -> (bool, f32) {
    let layout = &params.layout;
    let lingosoul = params.style.lingosoul;
    let base = painter.save();
    painter.clip_path(&params.surface.primary);
    let cover = lingosoul.covers_content();
    if cover > 0.0 {
        painter.save_alpha(((1.0 - cover) * 255.0) as u8);
    }

    if let Some(host) = params.style.plugin_host {
        crate::ui::plugin::draw_layer(
            painter,
            host,
            params.style.plugin_frames,
            winisland_plugin_api::SURFACE_BACKGROUND,
            rect,
            layout.compact_scale,
            ((1.0 - layout.hide_progress) * 255.0) as u8,
        );
    }
    let compact_overlay_visible = params.compact_overlay.is_visible();
    let expanded_alpha = expanded_content_alpha(
        layout.expansion_progress,
        layout.hide_progress,
        compact_overlay_visible,
    );
    let mini_alpha = if compact_overlay_visible {
        0.0
    } else {
        (1.0 - layout.expansion_progress * MINI_FADE_RATE).clamp(0.0, 1.0)
            * (1.0 - layout.hide_progress)
    };
    let spectrum_fill = if expanded_alpha > MIN_VISIBLE_OPACITY || mini_alpha > MIN_VISIBLE_OPACITY
    {
        get_media_spectrum_fill(params.media.media)
    } else {
        default_spectrum_fill()
    };
    let visualizer_height_scale = COLLAPSED_VISUALIZER_HEIGHT_SCALE
        + (1.0 - COLLAPSED_VISUALIZER_HEIGHT_SCALE) * layout.expansion_progress;
    let widget_animating = draw_expanded_layer(
        context,
        painter,
        blur_filter,
        params,
        &spectrum_fill,
        expanded_alpha,
        visualizer_height_scale,
    );
    if compact_overlay_visible {
        params.compact_overlay.draw(
            painter,
            rect,
            layout.compact_scale,
            1.0 - layout.hide_progress,
        );
    } else {
        draw_compact_layer(
            painter,
            params,
            &spectrum_fill,
            mini_alpha,
            visualizer_height_scale,
        );
    }
    if let Some(host) = params.style.plugin_host {
        crate::ui::plugin::draw_layer(
            painter,
            host,
            params.style.plugin_frames,
            winisland_plugin_api::SURFACE_FOREGROUND,
            rect,
            layout.compact_scale,
            ((1.0 - layout.hide_progress) * 255.0) as u8,
        );
        host.runtime().extensions.finish_frame();
    }
    painter.restore_to(base);
    let progress = params.style.lingosoul_progress;
    let search_layout = progress.and_then(|progress| LingoSoulSearchLayout::new(rect, progress));
    if let Some(exit) = lingosoul.dots_exit {
        let dots = if exit.search {
            search_layout.as_ref().map(|search| search.dots)
        } else {
            Some(LingoSoulDotsLayout::thinking(rect, &lingosoul))
        };
        if let Some(dots) = dots {
            draw_lingosoul_dots_exit(
                painter,
                dots.center,
                dots.span,
                &lingosoul,
                exit,
                1.0 - layout.hide_progress,
            );
        }
    } else {
        let search_alpha = if progress.is_some() {
            lingosoul.search
        } else {
            0.0
        };
        let dots_alpha = lingosoul.dots_alpha.max(search_alpha);
        if dots_alpha > 0.0 {
            let mut dots = LingoSoulDotsLayout::thinking(rect, &lingosoul);
            if let Some(search) = &search_layout {
                dots = dots.mix(search.dots, 1.0 - lingosoul.dots_alpha);
            }
            draw_lingosoul_dots(
                painter,
                dots.center,
                dots.span,
                &lingosoul,
                dots_alpha * (1.0 - layout.hide_progress),
            );
        }
    }
    if lingosoul.search > 0.001
        && let Some(search) = &search_layout
    {
        draw_lingosoul_search(painter, search, &lingosoul, 1.0 - layout.hide_progress);
    }
    if lingosoul.reply > 0.0 && !params.style.lingosoul_reply.is_empty() {
        draw_lingosoul_reply(
            painter,
            rect,
            params.style.lingosoul_reply,
            lingosoul.reply * (1.0 - layout.hide_progress),
            layout.expanded_scale,
            &lingosoul,
        );
    }
    if lingosoul.panel > 0.0
        && let Some(chat) = params.style.lingosoul_chat
    {
        chat.draw(
            painter,
            rect,
            layout.expanded_scale,
            lingosoul.panel * lingosoul.panel * (1.0 - layout.hide_progress),
            lingosoul.dots,
        );
    }
    (widget_animating, expanded_alpha)
}

fn lerp(from: f32, to: f32, t: f32) -> f32 {
    from + (to - from) * t
}

fn apply_lingosoul_drop(material: &mut LiquidMaterial, lingosoul: &LingoSoulStyle, scale: f32) {
    let t = lingosoul.drop.clamp(0.0, 1.0);
    material.black_fade = material.black_fade.max(t).max(lingosoul.cover);
    material.bezel_width = lerp(material.bezel_width, 22.0 * scale, t);
    material.thickness = lerp(material.thickness, 18.0 * scale, t);
    material.displacement_factor = lerp(material.displacement_factor, 0.65, t);
    material.dispersion = lerp(material.dispersion, 0.025, t);
    material.tint = material
        .tint
        .with_alpha((f32::from(material.tint.a()) * (1.0 - 0.8 * t)) as u8);
    material.legibility *= 1.0 - 0.8 * t;
    material.light = Vec2::new(
        lerp(material.light.x, 0.0, t),
        lerp(material.light.y, -1.0, t),
    );
    material.specular_opacity *= 1.0 - t;
    material.stroke_opacity *= 1.0 - t;
    material.border_opacity *= 1.0 - t;
    material.shadow_offset = Vec2::new(0.0, lerp(material.shadow_offset.y, 20.0 * scale, t));
    material.shadow_radius = lerp(material.shadow_radius, 28.0 * scale, t);
    material.shadow_alpha = lerp(material.shadow_alpha, 0.24, t);
    material.lingosoul = [
        lingosoul.wave_fade * t,
        0.0,
        lingosoul.level,
        t * (1.0 - lingosoul.darken),
    ];
    material.lingosoul_wave = [lingosoul.wave_intro, lingosoul.wave_time, 0.0, 0.0];
    // Voice-driven waveform: x loudness, y spectral brightness, z pitch, w reserved.
    material.lingosoul_tone = [
        lingosoul.level.clamp(0.0, 1.0),
        lingosoul.brightness.clamp(0.0, 1.0),
        lingosoul.pitch.clamp(0.0, 1.0),
        0.0,
    ];
}

const LINGOSOUL_DOTS_COUNT: usize = 7;
const LINGOSOUL_DOTS_ORBIT: f32 = 0.24;
const LINGOSOUL_DOTS_RADIUS: f32 = 0.05;
const LINGOSOUL_DOTS_PULSE_RADIUS: f32 = 0.02;
const LINGOSOUL_DOTS_PULSE_REACH: f32 = 0.12;
/// Radius of the farthest lit edge of a fully pulsed dot, relative to the orbital span.
const LINGOSOUL_DOTS_EXTENT: f32 = LINGOSOUL_DOTS_ORBIT * (1.0 + LINGOSOUL_DOTS_PULSE_REACH)
    + LINGOSOUL_DOTS_RADIUS
    + LINGOSOUL_DOTS_PULSE_RADIUS;
/// Clear space between the search ring's outer edge and its text column, in capsule heights.
const LINGOSOUL_SEARCH_DOTS_GAP: f32 = 0.14;

#[derive(Clone, Copy)]
struct LingoSoulDotsLayout {
    center: Point,
    span: f32,
}

impl LingoSoulDotsLayout {
    fn thinking(rect: Rect, lingosoul: &LingoSoulStyle) -> Self {
        let span = if lingosoul.unit > 0.0 {
            lingosoul.unit.min(rect.height())
        } else {
            rect.height()
        };
        Self {
            center: Point::new(rect.left + span * 0.5, rect.center_y()),
            span,
        }
    }

    fn mix(self, other: Self, t: f32) -> Self {
        let t = t.clamp(0.0, 1.0);
        Self {
            center: Point::new(
                lerp(self.center.x, other.center.x, t),
                lerp(self.center.y, other.center.y, t),
            ),
            span: lerp(self.span, other.span, t),
        }
    }
}

struct LingoSoulSearchLayout {
    title: String,
    detail: String,
    text_left: f32,
    title_y: f32,
    detail_y: f32,
    title_size: f32,
    detail_size: f32,
    dots: LingoSoulDotsLayout,
}

impl LingoSoulSearchLayout {
    fn new(rect: Rect, progress: &AssistantProgress) -> Option<Self> {
        let h = rect.height();
        if h <= 1.0 || rect.width() <= 1.0 {
            return None;
        }
        let text_left = rect.left + h * 1.08;
        let max_width = (rect.right - h * 0.19 - text_left).max(1.0);
        let title_size = h * 0.255;
        let detail_size = h * 0.153;
        let title = fit_text(&progress.title, max_width, title_size, FontWeight::MEDIUM);
        let detail = fit_text(
            &progress.detail,
            max_width,
            detail_size,
            FontWeight::REGULAR,
        );
        let title_y = rect.top + h * 0.46;
        let detail_y = rect.top + h * 0.755;
        let font = FontManager::global();
        let title_top = title_y + font.measure_str(&title, title_size, FontWeight::MEDIUM).top;
        let detail_bottom = detail_y
            + font
                .measure_str(&detail, detail_size, FontWeight::REGULAR)
                .bottom;
        // Fit the orbital indicator's full lit extent between the title's top ink
        // and the detail line's bottom ink.
        let radius = (detail_bottom - title_top).max(1.0) * 0.5;
        let dots = LingoSoulDotsLayout {
            center: Point::new(
                text_left - h * LINGOSOUL_SEARCH_DOTS_GAP - radius,
                (title_top + detail_bottom) * 0.5,
            ),
            span: radius / LINGOSOUL_DOTS_EXTENT,
        };
        Some(Self {
            title,
            detail,
            text_left,
            title_y,
            detail_y,
            title_size,
            detail_size,
            dots,
        })
    }
}

/// Orbital indicator shared by thinking and web-search capsules.
fn draw_lingosoul_dots(
    painter: Painter<'_>,
    center: Point,
    span: f32,
    lingosoul: &LingoSoulStyle,
    opacity: f32,
) {
    let ring = span * LINGOSOUL_DOTS_ORBIT;
    let alpha = opacity.clamp(0.0, 1.0);
    // The thinking ring turns at half its previous cadence.
    let dots = lingosoul.dots * 0.5;
    let spin = 0.38 * (dots * 1.7).sin();
    for i in 0..LINGOSOUL_DOTS_COUNT {
        let angle = i as f32 / LINGOSOUL_DOTS_COUNT as f32 * std::f32::consts::TAU
            - std::f32::consts::FRAC_PI_2
            + spin;
        let pulse = lingosoul_dot_pulse(dots, i, 1.0);
        let reach = ring * (1.0 + LINGOSOUL_DOTS_PULSE_REACH * pulse);
        let dot = Point::new(
            center.x + angle.cos() * reach,
            center.y + angle.sin() * reach,
        );
        let radius = span * (LINGOSOUL_DOTS_RADIUS + LINGOSOUL_DOTS_PULSE_RADIUS * pulse);
        let strength = alpha * (0.4 + 0.6 * pulse);
        draw_lingosoul_dot(painter, dot, radius, strength);
    }
}

/// Shuts the orbital indicator down for an answer: the dot nearest the left
/// midpoint locks there first, the other six complete their orbit into it at a
/// shared angular speed, and the resulting cluster then shrinks in place.
fn draw_lingosoul_dots_exit(
    painter: Painter<'_>,
    center: Point,
    span: f32,
    lingosoul: &LingoSoulStyle,
    exit: LingoSoulDotsExit,
    opacity: f32,
) {
    let shrink = exit.shrink.clamp(0.0, 1.0);
    let size = 1.0 - smoothstep(shrink);
    if size <= 0.001 {
        return;
    }
    let alpha = opacity.clamp(0.0, 1.0);
    let converge = exit.converge.clamp(0.0, 1.0);
    let dots = lingosoul.dots * 0.5;
    let spin = 0.38 * (dots * 1.7).sin();
    let start = |i: usize| {
        i as f32 / LINGOSOUL_DOTS_COUNT as f32 * std::f32::consts::TAU - std::f32::consts::FRAC_PI_2
            + spin
    };
    let anchor = (0..LINGOSOUL_DOTS_COUNT)
        .min_by(|&left, &right| {
            angular_distance(start(left), std::f32::consts::PI)
                .total_cmp(&angular_distance(start(right), std::f32::consts::PI))
        })
        .unwrap_or(0);
    let anchor_start = start(anchor);
    let anchor_angle = anchor_start
        + shortest_angle(anchor_start, std::f32::consts::PI)
            * smoothstep((converge / 0.18).min(1.0));
    let max_travel = (0..LINGOSOUL_DOTS_COUNT)
        .filter(|&i| i != anchor)
        .map(|i| (std::f32::consts::PI - start(i)).rem_euclid(std::f32::consts::TAU))
        .fold(0.0, f32::max);
    let travel = max_travel * converge;
    let pulse_fade = 1.0 - smoothstep(converge);
    let ring = span * LINGOSOUL_DOTS_ORBIT;
    for i in 0..LINGOSOUL_DOTS_COUNT {
        let angle = if i == anchor {
            anchor_angle
        } else {
            let delta = (std::f32::consts::PI - start(i)).rem_euclid(std::f32::consts::TAU);
            start(i) + delta.min(travel)
        };
        let pulse = lingosoul_dot_pulse(dots, i, pulse_fade);
        let reach = ring * (1.0 + LINGOSOUL_DOTS_PULSE_REACH * pulse);
        let dot = Point::new(
            center.x + angle.cos() * reach,
            center.y + angle.sin() * reach,
        );
        let radius = span * (LINGOSOUL_DOTS_RADIUS + LINGOSOUL_DOTS_PULSE_RADIUS * pulse) * size;
        let strength = alpha * (0.4 + 0.6 * pulse);
        draw_lingosoul_dot(painter, dot, radius, strength);
    }
}

fn lingosoul_dot_pulse(dots: f32, index: usize, fade: f32) -> f32 {
    let wave =
        (dots * 7.0 - index as f32 * std::f32::consts::TAU / LINGOSOUL_DOTS_COUNT as f32).cos();
    wave.max(0.0).powi(3) * fade
}

fn draw_lingosoul_dot(painter: Painter<'_>, dot: Point, radius: f32, strength: f32) {
    if radius <= 0.001 || strength <= 0.001 {
        return;
    }
    let halo = radius * 1.6;
    painter.fill_path_blurred(
        &Path::rounded_rect(
            Rect::from_xywh(dot.x - halo, dot.y - halo, halo * 2.0, halo * 2.0),
            halo,
        ),
        Rgba::WHITE.with_alpha((255.0 * strength * 0.55) as u8),
        BlurSpec {
            sigma: (radius * 1.1, radius * 1.1),
            tile: None,
        },
    );
    painter.fill_circle(
        dot,
        radius,
        Rgba::WHITE.with_alpha((255.0 * strength) as u8),
    );
}

fn angular_distance(from: f32, to: f32) -> f32 {
    shortest_angle(from, to).abs()
}

fn shortest_angle(from: f32, to: f32) -> f32 {
    let delta = (to - from).rem_euclid(std::f32::consts::TAU);
    if delta > std::f32::consts::PI {
        delta - std::f32::consts::TAU
    } else {
        delta
    }
}

fn smoothstep(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// The wide web-search capsule from the reference recording: the thinking orbital
/// indicator at the left and two lines of live Chinese progress at the right.
fn draw_lingosoul_search(
    painter: Painter<'_>,
    layout: &LingoSoulSearchLayout,
    lingosoul: &LingoSoulStyle,
    opacity: f32,
) {
    let alpha = (lingosoul.search * opacity).clamp(0.0, 1.0);
    if alpha <= 0.001 {
        return;
    }
    let fade = |color: Rgba| color.with_alpha_f(f32::from(color.a()) / 255.0 * alpha);
    let font = FontManager::global();
    let title_color = fade(Rgba::from_rgba(230, 231, 239, 238));
    let detail_color = fade(Rgba::from_rgba(178, 188, 211, 224));
    font.draw_text_cached(winisland_render::text::DrawTextCachedParams {
        painter,
        text: &layout.title,
        x: layout.text_left,
        y: layout.title_y,
        size: layout.title_size,
        weight: FontWeight::MEDIUM,
        color: title_color,
        blur: None,
    });
    font.draw_text_cached(winisland_render::text::DrawTextCachedParams {
        painter,
        text: &layout.detail,
        x: layout.text_left,
        y: layout.detail_y,
        size: layout.detail_size,
        weight: FontWeight::REGULAR,
        color: detail_color,
        blur: None,
    });
}

fn warm_liquid_glass(
    painter: Painter<'_>,
    params: &DrawIslandParams<'_>,
    rect: Rect,
    backdrop: &Backdrop,
) {
    let scale = params.layout.compact_scale;
    let shape = LiquidShape {
        rect: Rect::from_xywh(rect.center_x() - 1.0, rect.center_y() - 1.0, 2.0, 2.0),
        radius: 1.0,
        secondary: None,
        smoothing: 0.0,
    };
    let mut material = params
        .style
        .liquid_optics
        .apply(LiquidMaterial::island(scale));
    apply_lingosoul_drop(&mut material, &params.style.lingosoul, scale);
    material.lingosoul[0] = 1.0;
    painter.draw_liquid_glass(backdrop, &shape, &material, 1.0, 1.0 / 255.0);
}

pub(crate) struct LingoSoulReplyLayout {
    pub lines: Vec<String>,
    pub size: f32,
    pub line_height: f32,
    pub padding: f32,
    pub height: f32,
}

pub(crate) fn lingosoul_reply_layout(text: &str, width: f32, scale: f32) -> LingoSoulReplyLayout {
    let size = 15.0 * scale;
    let padding = 20.0 * scale;
    let line_height = size * 1.4;
    let lines = FontManager::global().wrap_text(
        text,
        size,
        FontWeight::MEDIUM,
        (width - padding * 2.0).max(size),
    );
    let height = padding * 2.0 + line_height * lines.len().max(1) as f32;
    LingoSoulReplyLayout {
        lines,
        size,
        line_height,
        padding,
        height,
    }
}

fn draw_lingosoul_reply(
    painter: Painter<'_>,
    rect: Rect,
    text: &str,
    alpha: f32,
    scale: f32,
    lingosoul: &LingoSoulStyle,
) {
    let layout = lingosoul_reply_layout(text, rect.width(), scale);
    let alpha = alpha.clamp(0.0, 1.0);
    let blur = (1.0 - alpha) * 6.0 * scale;
    let beam = lingosoul.beam * alpha;
    let color =
        Rgba::WHITE.with_alpha((255.0 * alpha * (1.0 - 0.3 * beam * lingosoul.level)) as u8);
    painter.save();
    painter.clip_path(&Path::continuous_rounded_rect(
        rect,
        crate::utils::shape::expanded_island_radius(rect.width(), rect.height(), scale)
            .min(rect.height() * 0.36),
    ));
    if beam > 0.001 {
        draw_lingosoul_beam(painter, rect, lingosoul, beam);
    }
    let mut ordinal = 0usize;
    for (i, line) in layout.lines.iter().enumerate() {
        let x = rect.left + layout.padding;
        let y = rect.top
            + ((rect.height() - layout.height) * 0.5).max(0.0)
            + layout.padding
            + layout.line_height * i as f32
            + layout.size * 1.05;
        let text_blur = (blur > 0.3).then_some(BlurSpec {
            sigma: (blur, blur),
            tile: None,
        });
        draw_lingosoul_reply_line(
            painter,
            ReplyLine {
                text: line,
                x,
                baseline: y,
                ordinal,
                size: layout.size,
                color,
                blur: text_blur,
                typing: lingosoul.reply_typing,
            },
        );
        ordinal += line.chars().count();
    }
    painter.restore();
}

struct ReplyLine<'a> {
    text: &'a str,
    x: f32,
    baseline: f32,
    ordinal: usize,
    size: f32,
    color: Rgba,
    blur: Option<BlurSpec>,
    typing: Option<crate::ui::typewriter::Typewriter>,
}

fn draw_lingosoul_reply_line(painter: Painter<'_>, line: ReplyLine<'_>) {
    let font = FontManager::global();
    let draw = |text: &str, x: f32, baseline: f32, color: Rgba| {
        font.draw_text_cached(winisland_render::text::DrawTextCachedParams {
            painter,
            text,
            x,
            y: baseline,
            size: line.size,
            weight: FontWeight::MEDIUM,
            color,
            blur: line.blur,
        });
    };
    let Some(typing) = line.typing else {
        draw(line.text, line.x, line.baseline, line.color);
        return;
    };
    let characters: Vec<char> = line.text.chars().collect();
    let shown = typing
        .visible_chars()
        .saturating_sub(line.ordinal)
        .min(characters.len());
    if shown == 0 {
        return;
    }
    let elapsed = typing.elapsed_seconds();
    let static_count = (0..shown)
        .take_while(|index| {
            let age =
                elapsed - (line.ordinal + index) as f32 / crate::ui::typewriter::CHARS_PER_SECOND;
            crate::ui::typewriter::pop(age, line.size).is_none()
        })
        .count();
    let mut cursor_x = line.x;
    if static_count > 0 {
        let end = characters[..static_count]
            .iter()
            .map(|character| character.len_utf8())
            .sum::<usize>();
        let prefix = &line.text[..end];
        draw(prefix, cursor_x, line.baseline, line.color);
        cursor_x += font.measure_text_cached(prefix, line.size, FontWeight::MEDIUM);
    }
    for (index, character) in characters.iter().enumerate().take(shown).skip(static_count) {
        let mut buffer = [0u8; 4];
        let glyph = character.encode_utf8(&mut buffer);
        let width = font.measure_text_cached(glyph, line.size, FontWeight::MEDIUM);
        let age = elapsed - (line.ordinal + index) as f32 / crate::ui::typewriter::CHARS_PER_SECOND;
        if let Some(pop) = crate::ui::typewriter::pop(age, line.size) {
            let center = Point::new(cursor_x + width * 0.5, line.baseline - line.size * 0.36);
            painter.save();
            painter.translate(Vec2::new(center.x, center.y + pop.drop));
            painter.scale(Vec2::new(pop.scale, pop.scale));
            painter.translate(Vec2::new(-center.x, -center.y));
            draw(
                glyph,
                cursor_x,
                line.baseline,
                line.color
                    .with_alpha_f(f32::from(line.color.a()) / 255.0 * pop.opacity),
            );
            painter.restore();
        } else {
            draw(glyph, cursor_x, line.baseline, line.color);
        }
        cursor_x += width;
    }
}

fn draw_lingosoul_beam(
    painter: Painter<'_>,
    rect: Rect,
    lingosoul: &LingoSoulStyle,
    strength: f32,
) {
    const SLICES: usize = 96;
    let level = lingosoul.level.clamp(0.0, 1.0);
    let phase = lingosoul.phase;
    let h = rect.height();
    let w = rect.width();
    let radius = crate::utils::shape::expanded_island_radius(w, h, 1.0).min(h * 0.36);
    let dim = 0.6;
    let glow = 0.55 + 0.45 * level;
    let stop = |offset: f32, c: (f32, f32, f32), alpha: f32, fade: f32| GradientStop {
        offset,
        color: Rgba::from_argb(
            (255.0 * (alpha * fade * glow * strength * dim).clamp(0.0, 1.0)) as u8,
            c.0 as u8,
            c.1 as u8,
            c.2 as u8,
        ),
    };
    let slot = w / SLICES as f32;
    for i in 0..SLICES {
        let t = (i as f32 + 0.5) / SLICES as f32;
        let centre = 1.0 - (t * 2.0 - 1.0).powi(2) * 0.45;
        let band = 0.5
            + 0.5
                * (0.55 * (t * 7.0 + phase * 2.3).sin()
                    + 0.3 * (t * 12.5 - phase * 3.1).sin()
                    + 0.15 * (t * 21.0 + phase * 4.7).sin());
        let value = level * centre * (0.25 + 0.75 * band);
        let reach = h * (0.1 + 0.34 * value);
        let x = (rect.left + slot * i as f32).floor();
        let x_end = (rect.left + slot * (i + 1) as f32).floor();
        let side = (x + slot * 0.5 - rect.left).min(rect.right - x - slot * 0.5);
        let lift = if side < radius {
            let dx = radius - side.max(0.0);
            radius - (radius * radius - dx * dx).max(0.0).sqrt()
        } else {
            0.0
        };
        let base = rect.bottom - lift;
        let corner = (lift / radius.max(1.0)).clamp(0.0, 1.0);
        let top = base - reach * (1.0 - 0.75 * corner);
        let fade = 1.0 - 0.6 * corner;
        let stops = [
            stop(0.0, (255.0, 232.0, 210.0), 0.9, fade),
            stop(0.3, (236.0, 239.0, 255.0), 0.7, fade),
            stop(0.65, (150.0, 160.0, 255.0), 0.28, fade),
            stop(1.0, (150.0, 160.0, 255.0), 0.0, fade),
        ];
        painter.fill_rect_with_gradient(
            Rect::from_ltrb(x, top, x_end, rect.bottom),
            Point::new(x, base),
            Point::new(x, top),
            &stops,
            TileMode::Clamp,
        );
    }
}
