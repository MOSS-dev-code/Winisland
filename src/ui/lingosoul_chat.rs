// Modified by MOSS-dev-code, 2026-12;
use std::cell::LazyCell;
use std::io::Read;
use std::path::{Path, PathBuf};
use winisland_core::assistant::{
    AssistantMode, AttachmentKind, ChatAttachment, MAX_CHAT_ATTACHMENTS,
};
use winisland_core::i18n::{tr, tr_args};
use winisland_render::text::{DrawTextCachedParams, FontManager};

use winisland_render::{
    FontStyle, FontWeight, Image, ImageOptions, Painter, PathBuilder, Point, Radius, Rect, Rgba,
    Sampling, StrokeCap, StrokeJoin, Vec2,
};

use crate::core::assistant::ChatMessage;
use crate::ui::markdown::{self, MarkdownColors, MarkdownRenderParams};
use crate::ui::typewriter::Typewriter;

const PAD: f32 = 14.0;
const TOP_PAD: f32 = 10.0;
const HEADER_H: f32 = 32.0;
/// Corner radius of the open panel, in logical pixels.
pub(crate) const PANEL_RADIUS: f32 = 30.0;
/// How far above its place the content starts while the panel opens, in logical pixels.
const REVEAL_SLIDE: f32 = 14.0;
const INPUT_H: f32 = 38.0;
const INPUT_GAP: f32 = 10.0;
const MESSAGE_GAP: f32 = 14.0;
const BUBBLE_PAD_X: f32 = 12.0;
const BUBBLE_PAD_Y: f32 = 8.0;
const TEXT_SIZE: f32 = 12.0;
const LINE_HEIGHT: f32 = 18.0;
const TITLE_SIZE: f32 = 15.0;
const BUTTON_SIZE: f32 = 12.0;
const USER_MAX_WIDTH: f32 = 0.8;
const THINKING_H: f32 = 20.0;
const WHEEL_STEP: f32 = 48.0;

/// Chat copy on top of the glass: a light gray that stays readable on both the dark and
/// bright parts of the island, backed by the translucent panes below.
const TEXT: Rgba = Rgba::from_rgba(226, 230, 236, 245);
const SECONDARY: Rgba = Rgba::from_rgba(198, 204, 214, 235);
const USER_BUBBLE: Rgba = Rgba::from_rgba(52, 120, 246, 230);
const PANE: Rgba = Rgba::from_rgba(12, 14, 19, 176);
const PANE_BORDER: Rgba = Rgba::from_rgba(190, 196, 206, 130);
const FIELD: Rgba = Rgba::from_rgba(12, 14, 19, 165);
const FIELD_FOCUSED: Rgba = Rgba::from_rgba(15, 17, 23, 188);
const FIELD_BORDER: Rgba = Rgba::from_rgba(176, 182, 192, 125);
const FIELD_BORDER_FOCUSED: Rgba = Rgba::from_rgba(224, 229, 236, 215);
const BUTTON: Rgba = Rgba::WHITE.with_alpha(26);
const LISTENING: Rgba = Rgba::from_rgb(255, 69, 58);
const MODE_CHAT: Rgba = Rgba::from_rgb(35, 150, 119);
const MODE_WORK: Rgba = Rgba::from_rgb(76, 116, 232);
const MODE_MENU_BG: Rgba = Rgba::from_rgba(12, 14, 19, 248);
const MODE_MENU_BORDER: Rgba = Rgba::from_rgba(190, 196, 206, 155);
const MIC_GAP: f32 = 4.0;
const MODE_W: f32 = 48.0;
const MODE_ICON_GAP: f32 = 3.0;
const MODE_ICON_W: f32 = 12.0;
const MODE_ICON_H: f32 = 5.0;
const MODE_ICON_STROKE: f32 = 1.5;
const MODE_ICON_ALPHA: f32 = 0.68;
const MODE_MENU_MIN_W: f32 = 96.0;
const MODE_MENU_GAP: f32 = 6.0;
const MODE_MENU_PAD: f32 = 4.0;
const MODE_MENU_ITEM_H: f32 = 30.0;
const MODE_MENU_ITEM_GAP: f32 = 2.0;
const MODE_MENU_ITEM_PAD: f32 = 12.0;
const MODE_MENU_RADIUS: f32 = 12.0;
const MODE_MENU_ITEM_RADIUS: f32 = 8.0;
const ATTACH_PAD: f32 = 8.0;
const ATTACH_HEADER_H: f32 = 18.0;
const ATTACH_CHIP_H: f32 = 22.0;
const ATTACH_CHIP_GAP: f32 = 4.0;
const ATTACH_CHIP_MIN: f32 = 48.0;
const ATTACH_CHIP_MAX: f32 = 104.0;
const ATTACH_TEXT: f32 = 11.0;
const ATTACH_REMOVE_W: f32 = 14.0;
/// Inner vertical padding of the message viewport, leaving room for the conversation pane.
const AREA_VPAD: f32 = 6.0;
/// How far the conversation pane extends past the message viewport.
const PANE_INSET_X: f32 = 6.0;
const PANE_PAD_Y: f32 = 4.0;
const PANE_RADIUS: f32 = 16.0;

pub(crate) const IMAGE_EXTENSIONS: &[&str] = &[
    "png", "jpg", "jpeg", "gif", "webp", "bmp", "tif", "tiff", "avif", "heic", "heif", "ico",
    "jfif",
];
pub(crate) const DOCUMENT_EXTENSIONS: &[&str] = &[
    "pdf", "docx", "xlsx", "pptx", "odt", "ods", "odp", "txt", "md", "csv",
];

thread_local! {
    static MIC_ICON: LazyCell<Option<(Image, f32)>> = LazyCell::new(|| {
        crate::icons::load_tinted_glyph(
            include_bytes!("../../resources/in_app/icons/microphone.fill.png"),
            Rgba::WHITE,
        )
    });
    static STOP_ICON: LazyCell<Option<(Image, f32)>> = LazyCell::new(|| {
        crate::icons::load_tinted_glyph(
            include_bytes!("../../resources/in_app/icons/stop.fill.png"),
            Rgba::WHITE,
        )
    });
    static PAPERCLIP_ICON: LazyCell<Option<(Image, f32)>> = LazyCell::new(|| {
        crate::icons::load_tinted_glyph(
            include_bytes!("../../resources/in_app/icons/paperclip.png"),
            Rgba::WHITE,
        )
    });
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ChatHit {
    Close,
    Clear,
    Input,
    Mic,
    Attach,
    Mode,
    ModeOption(AssistantMode),
    DismissMode,
    RemoveAttachment(usize),
    ClearAttachments,
    Panel,
}

#[derive(Clone, Copy)]
struct ModeMenu {
    rect: Rect,
    chat: Rect,
    work: Rect,
}

impl ModeMenu {
    fn option(self, mode: AssistantMode) -> Rect {
        match mode {
            AssistantMode::Chat => self.chat,
            AssistantMode::Work => self.work,
        }
    }

    fn mode_at(self, point: Point) -> Option<AssistantMode> {
        [AssistantMode::Chat, AssistantMode::Work]
            .into_iter()
            .find(|mode| self.option(*mode).contains(point))
    }
}

struct AttachList {
    strip: Rect,
    clear: Rect,
    chips: Vec<(Rect, usize)>,
}

struct Layout {
    width: f32,
    content_w: f32,
    area_top: f32,
    area_bottom: f32,
    input: Rect,
    mic: Option<Rect>,
    attach: Rect,
    mode: Rect,
    mode_menu: ModeMenu,
    attach_list: Option<AttachList>,
    close: Rect,
    clear: Rect,
}

struct Typing {
    index: usize,
    reveal: Typewriter,
}

fn layout(width: f32, height: f32, voice: bool, attachments: &[ChatAttachment]) -> Layout {
    let close_w = FontManager::global().measure_text_cached(
        &tr("lingosoul_chat_close"),
        BUTTON_SIZE,
        FontWeight::MEDIUM,
    ) + 20.0;
    let clear_w = FontManager::global().measure_text_cached(
        &tr("lingosoul_chat_clear"),
        BUTTON_SIZE,
        FontWeight::MEDIUM,
    ) + 20.0;
    let button_h = 24.0;
    let button_y = TOP_PAD + (HEADER_H - 6.0 - button_h) * 0.5;
    let close = Rect::from_xywh(width - PAD - close_w, button_y, close_w, button_h);
    let clear = Rect::from_xywh(close.left - 8.0 - clear_w, button_y, clear_w, button_h);
    let input = Rect::from_xywh(PAD, height - PAD - INPUT_H, width - PAD * 2.0, INPUT_H);
    let button_size = INPUT_H - MIC_GAP * 2.0;
    let attach = Rect::from_xywh(
        input.left + MIC_GAP,
        input.top + MIC_GAP,
        button_size,
        button_size,
    );
    let mode = Rect::from_xywh(attach.right + MIC_GAP, attach.top, MODE_W, button_size);
    let menu_w = MODE_MENU_MIN_W.max(MODE_W);
    let menu_h = MODE_MENU_PAD * 2.0 + MODE_MENU_ITEM_H * 2.0 + MODE_MENU_ITEM_GAP;
    let menu_left = mode.left.max(PAD).min((width - PAD - menu_w).max(PAD));
    let menu_top = (mode.top - MODE_MENU_GAP - menu_h).max(PAD);
    let menu_rect = Rect::from_xywh(menu_left, menu_top, menu_w, menu_h);
    let item_left = menu_rect.left + MODE_MENU_PAD;
    let item_w = menu_w - MODE_MENU_PAD * 2.0;
    let chat_y = menu_rect.top + MODE_MENU_PAD;
    let mode_menu = ModeMenu {
        rect: menu_rect,
        chat: Rect::from_xywh(item_left, chat_y, item_w, MODE_MENU_ITEM_H),
        work: Rect::from_xywh(
            item_left,
            chat_y + MODE_MENU_ITEM_H + MODE_MENU_ITEM_GAP,
            item_w,
            MODE_MENU_ITEM_H,
        ),
    };
    let mic = voice.then(|| {
        Rect::from_xywh(
            input.right - MIC_GAP - button_size,
            input.top + MIC_GAP,
            button_size,
            button_size,
        )
    });
    let attach_list = if attachments.is_empty() {
        None
    } else {
        let font = FontManager::global();
        let strip_w = (width - PAD * 2.0).max(1.0);
        let inner_w = (strip_w - ATTACH_PAD * 2.0).max(1.0);
        let widths: Vec<f32> = attachments
            .iter()
            .map(|attachment| {
                let text_w =
                    font.measure_text_cached(&attachment.name, ATTACH_TEXT, FontWeight::REGULAR);
                (text_w + ATTACH_REMOVE_W + 16.0)
                    .clamp(ATTACH_CHIP_MIN, ATTACH_CHIP_MAX)
                    .min(inner_w)
            })
            .collect();
        let rows = wrap_rows(&widths, inner_w);
        let strip_h = ATTACH_PAD * 2.0
            + ATTACH_HEADER_H
            + ATTACH_CHIP_GAP
            + rows as f32 * ATTACH_CHIP_H
            + rows.saturating_sub(1) as f32 * ATTACH_CHIP_GAP;
        let strip = Rect::from_xywh(PAD, input.top - INPUT_GAP - strip_h, strip_w, strip_h);
        let clear_w = font.measure_text_cached(
            &tr("lingosoul_chat_attachments_clear"),
            ATTACH_TEXT,
            FontWeight::MEDIUM,
        ) + 16.0;
        let clear_h = 18.0;
        let clear = Rect::from_xywh(
            strip.right - ATTACH_PAD - clear_w,
            strip.top + ATTACH_PAD + (ATTACH_HEADER_H - clear_h) * 0.5,
            clear_w,
            clear_h,
        );
        let mut chips = Vec::with_capacity(attachments.len());
        let mut x = strip.left + ATTACH_PAD;
        let mut y = strip.top + ATTACH_PAD + ATTACH_HEADER_H + ATTACH_CHIP_GAP;
        for (index, chip_w) in widths.iter().enumerate() {
            if x > strip.left + ATTACH_PAD && x + chip_w > strip.left + ATTACH_PAD + inner_w {
                x = strip.left + ATTACH_PAD;
                y += ATTACH_CHIP_H + ATTACH_CHIP_GAP;
            }
            chips.push((Rect::from_xywh(x, y, *chip_w, ATTACH_CHIP_H), index));
            x += chip_w + ATTACH_CHIP_GAP;
        }
        Some(AttachList {
            strip,
            clear,
            chips,
        })
    };
    let area_bottom = attach_list
        .as_ref()
        .map_or(input.top - INPUT_GAP, |list| list.strip.top - INPUT_GAP)
        - AREA_VPAD;
    Layout {
        width,
        content_w: (width - PAD * 2.0).max(1.0),
        area_top: TOP_PAD + HEADER_H + AREA_VPAD,
        area_bottom,
        input,
        mic,
        attach,
        mode,
        mode_menu,
        attach_list,
        close,
        clear,
    }
}

fn wrap_rows(widths: &[f32], available: f32) -> usize {
    let mut rows = 1usize;
    let mut x = 0.0;
    for width in widths {
        if x > 0.0 && x + width > available {
            rows += 1;
            x = 0.0;
        }
        x += width + ATTACH_CHIP_GAP;
    }
    rows
}

/// The chat panel the reply card opens into: history, scrolling and a text field.
#[derive(Default)]
pub(crate) struct ChatPanel {
    messages: Vec<ChatMessage>,
    revision: Option<u64>,
    heights: Vec<f32>,
    heights_width: f32,
    /// Distance scrolled up from the newest message, in logical pixels.
    scroll: f32,
    input: String,
    caret: usize,
    preedit: String,
    attachments: Vec<ChatAttachment>,
    pub(crate) focused: bool,
    pub(crate) thinking: bool,
    pub(crate) connected: bool,
    /// The assistant has a microphone, so the field offers voice input.
    pub(crate) voice: bool,
    pub(crate) mode: AssistantMode,
    pub(crate) mode_menu_open: bool,
    pub(crate) listening: bool,
    pub(crate) level: f32,
    area_height: f32,
    size: (f32, f32),
    typing: Option<Typing>,
}

impl ChatPanel {
    /// Refreshes the history and returns the newest assistant reply when it has just arrived.
    pub(crate) fn sync(
        &mut self,
        revision: u64,
        messages: impl FnOnce() -> Vec<ChatMessage>,
    ) -> Option<usize> {
        if self.revision == Some(revision) {
            return None;
        }
        let next = messages();
        let new_reply = self
            .revision
            .is_some()
            .then(|| new_assistant_reply(&self.messages, &next))
            .flatten();
        self.revision = Some(revision);
        self.messages = next;
        self.heights.clear();
        self.scroll = 0.0;
        self.typing = None;
        new_reply
    }

    pub(crate) fn start_typing(&mut self, index: usize) {
        let Some(message) = self
            .messages
            .get(index)
            .filter(|message| !message.from_user)
        else {
            return;
        };
        let total = markdown::visible_char_count(&message.text, self.heights_width);
        if total > 0 {
            self.typing = Some(Typing {
                index,
                reveal: Typewriter::new(total),
            });
            self.scroll = 0.0;
        }
    }

    pub(crate) fn cancel_typing(&mut self) {
        self.typing = None;
    }

    pub(crate) fn advance_typing(&mut self, seconds: f32) {
        let Some(typing) = self.typing.as_mut() else {
            return;
        };
        typing.reveal.advance(seconds);
        if typing.reveal.is_finished() {
            self.typing = None;
        }
        // The newest reply owns the bottom edge while it types, so every new line is in view.
        self.scroll = 0.0;
    }

    pub(crate) fn is_typing(&self) -> bool {
        self.typing.is_some()
    }

    pub(crate) fn is_empty_input(&self) -> bool {
        self.input.trim().is_empty() && self.preedit.is_empty()
    }

    pub(crate) fn has_attachments(&self) -> bool {
        !self.attachments.is_empty()
    }

    /// Adds picked files, skipping directories, duplicates and anything beyond the limit.
    pub(crate) fn add_paths(&mut self, paths: impl IntoIterator<Item = PathBuf>) {
        for path in paths {
            if self.attachments.len() >= MAX_CHAT_ATTACHMENTS {
                break;
            }
            let Ok(metadata) = std::fs::metadata(&path) else {
                continue;
            };
            if !metadata.is_file()
                || self
                    .attachments
                    .iter()
                    .any(|attachment| attachment.path == path)
            {
                continue;
            }
            let name = path
                .file_name()
                .and_then(|name| name.to_str())
                .map(str::to_owned)
                .unwrap_or_else(|| path.to_string_lossy().into_owned());
            self.attachments.push(ChatAttachment {
                kind: attachment_kind(&path),
                path,
                name,
                size: metadata.len(),
            });
        }
    }

    pub(crate) fn take_attachments(&mut self) -> Vec<ChatAttachment> {
        std::mem::take(&mut self.attachments)
    }

    pub(crate) fn remove_attachment(&mut self, index: usize) {
        if index < self.attachments.len() {
            self.attachments.remove(index);
        }
    }

    pub(crate) fn clear_attachments(&mut self) {
        self.attachments.clear();
    }

    /// Mirrors the native edit control's text, caret and IME preedit into the drawn field.
    pub(crate) fn sync_native(&mut self, text: &str, caret: usize, preedit: &str) {
        if self.input != text {
            self.input.clear();
            self.input.push_str(text);
        }
        self.caret = caret.min(self.input.len());
        self.preedit.clear();
        self.preedit.push_str(preedit);
    }

    pub(crate) fn restore_text(&mut self, text: &str) {
        self.input.clear();
        self.input.push_str(text);
        self.caret = self.input.len();
        self.preedit.clear();
    }

    pub(crate) fn restore_attachments(&mut self, attachments: Vec<ChatAttachment>) {
        self.attachments = attachments;
    }

    /// Takes the typed message for sending.
    pub(crate) fn take_input(&mut self) -> String {
        self.caret = 0;
        self.preedit.clear();
        std::mem::take(&mut self.input).trim().to_owned()
    }

    pub(crate) fn scroll_by(&mut self, lines: f32) {
        self.scroll += lines * WHEEL_STEP;
        self.clamp_scroll(self.heights_width);
    }

    pub(crate) fn scroll_to_end(&mut self) {
        self.scroll = 0.0;
    }

    /// Hit-tests a point in physical pixels relative to the panel's top-left corner.
    pub(crate) fn hit(&self, x: f32, y: f32, width: f32, height: f32, scale: f32) -> ChatHit {
        let layout = layout(
            width / scale,
            height / scale,
            self.voice || self.thinking,
            &self.attachments,
        );
        let point = Point::new(x / scale, y / scale);
        if self.mode_menu_open {
            if let Some(mode) = layout.mode_menu.mode_at(point) {
                return ChatHit::ModeOption(mode);
            }
            if layout.mode.contains(point) {
                return ChatHit::Mode;
            }
            return ChatHit::DismissMode;
        }
        let list = layout.attach_list.as_ref();
        if layout.close.contains(point) {
            ChatHit::Close
        } else if layout.clear.contains(point) {
            ChatHit::Clear
        } else if list.is_some_and(|list| list.clear.contains(point)) {
            ChatHit::ClearAttachments
        } else if let Some((_, index)) =
            list.and_then(|list| list.chips.iter().find(|(rect, _)| rect.contains(point)))
        {
            ChatHit::RemoveAttachment(*index)
        } else if layout.mic.is_some_and(|mic| mic.contains(point)) {
            ChatHit::Mic
        } else if layout.attach.contains(point) {
            ChatHit::Attach
        } else if layout.mode.contains(point) {
            ChatHit::Mode
        } else if layout.input.contains(point) {
            ChatHit::Input
        } else {
            ChatHit::Panel
        }
    }

    /// The editable text area in physical pixels relative to the panel, for the native editor.
    pub(crate) fn input_rect(&self, width: f32, height: f32, scale: f32) -> Rect {
        let layout = layout(
            width / scale,
            height / scale,
            self.voice || self.thinking,
            &self.attachments,
        );
        let input = layout.input;
        let left = layout.mode.right + 6.0;
        let right = layout.mic.map_or(input.right, |mic| mic.left - 4.0) - 10.0;
        Rect::from_xywh(
            left * scale,
            // The EDIT control top-aligns its default font. This inset puts its IME
            // composition overlay on the same text line as the drawn committed text.
            (input.top + 14.0) * scale,
            (right - left).max(1.0) * scale,
            (input.height() - 16.0).max(1.0) * scale,
        )
    }

    fn user_lines(text: &str, content_w: f32) -> Vec<String> {
        FontManager::global().wrap_text(
            text,
            TEXT_SIZE,
            FontWeight::REGULAR,
            (content_w * USER_MAX_WIDTH - BUBBLE_PAD_X * 2.0).max(TEXT_SIZE),
        )
    }

    fn measure(&mut self, content_w: f32) {
        if self.heights.len() == self.messages.len() && self.heights_width == content_w {
            return;
        }
        self.heights_width = content_w;
        self.heights = self
            .messages
            .iter()
            .map(|message| {
                if message.from_user {
                    Self::user_lines(&message.text, content_w).len().max(1) as f32 * LINE_HEIGHT
                        + BUBBLE_PAD_Y * 2.0
                } else {
                    markdown::markdown_height(&message.text, content_w)
                }
            })
            .collect();
    }

    fn content_height(&self) -> f32 {
        let gaps = self.heights.len().saturating_sub(1) as f32 * MESSAGE_GAP;
        let thinking = if self.thinking {
            MESSAGE_GAP + THINKING_H
        } else {
            0.0
        };
        (0..self.heights.len())
            .map(|index| self.display_height(index))
            .sum::<f32>()
            + gaps
            + thinking
    }

    fn display_height(&self, index: usize) -> f32 {
        let height = self.heights.get(index).copied().unwrap_or(0.0);
        let Some(typing) = self.typing.as_ref().filter(|typing| typing.index == index) else {
            return height;
        };
        let visible = typing.reveal.visible_chars();
        let Some(message) = self.messages.get(index) else {
            return height;
        };
        let total = markdown::visible_char_count(&message.text, self.heights_width);
        if visible < total {
            markdown::revealed_height(&message.text, self.heights_width, visible)
        } else {
            height
        }
    }

    fn clamp_scroll(&mut self, content_w: f32) {
        if content_w <= 0.0 {
            return;
        }
        let area = self.area_height;
        self.scroll = self
            .scroll
            .clamp(0.0, (self.content_height() - area).max(0.0));
    }

    /// Lays the panel out for its full open size in physical pixels.
    pub(crate) fn prepare(&mut self, width: f32, height: f32, scale: f32) {
        self.size = (width / scale, height / scale);
        let layout = layout(
            self.size.0,
            self.size.1,
            self.voice || self.thinking,
            &self.attachments,
        );
        self.measure(layout.content_w);
        self.area_height = layout.area_bottom - layout.area_top;
        self.clamp_scroll(layout.content_w);
    }

    /// Draws into the island `rect`, which grows towards the prepared size while opening.
    pub(crate) fn draw(&self, painter: Painter<'_>, rect: Rect, scale: f32, alpha: f32, time: f32) {
        if alpha <= 0.001 || rect.width() <= 0.0 || self.size.0 <= 0.0 {
            return;
        }
        // Follow the island's shape rather than a separate timer, so the content never shows
        // in a half-grown island and drifts down into place as the panel unrolls.
        let open = (rect.height() / (self.size.1 * scale)).clamp(0.0, 1.0);
        let reveal = ((open - 0.45) / 0.45).clamp(0.0, 1.0);
        let reveal = reveal * reveal * (3.0 - 2.0 * reveal);
        let alpha = alpha * reveal;
        if alpha <= 0.001 {
            return;
        }
        let layout = layout(
            self.size.0,
            self.size.1,
            self.voice || self.thinking,
            &self.attachments,
        );
        let fade = |color: Rgba| color.with_alpha_f(f32::from(color.a()) / 255.0 * alpha);
        let base = painter.save();
        painter.clip_rect(rect);
        painter.translate(Vec2::new(
            rect.left + (rect.width() - self.size.0 * scale) * 0.5,
            rect.top - (1.0 - reveal) * REVEAL_SLIDE * scale,
        ));
        painter.scale(Vec2::new(scale, scale));

        draw_text(
            painter,
            &tr("lingosoul_chat_title"),
            PAD + 4.0,
            TOP_PAD + (HEADER_H - 6.0) * 0.5 + TITLE_SIZE * 0.36,
            TITLE_SIZE,
            FontWeight::SEMIBOLD,
            fade(TEXT),
        );
        for (button, label) in [
            (layout.clear, "lingosoul_chat_clear"),
            (layout.close, "lingosoul_chat_close"),
        ] {
            painter.fill_round_rect(button, Radius::uniform(button.height() / 2.0), fade(BUTTON));
            draw_text(
                painter,
                &tr(label),
                button.left + 10.0,
                button.top + button.height() * 0.5 + BUTTON_SIZE * 0.36,
                BUTTON_SIZE,
                FontWeight::MEDIUM,
                fade(SECONDARY),
            );
        }

        let area = Rect::from_xywh(
            0.0,
            layout.area_top,
            layout.width,
            layout.area_bottom - layout.area_top,
        );
        let pane = Rect::from_xywh(
            PANE_INSET_X,
            layout.area_top - PANE_PAD_Y,
            layout.width - PANE_INSET_X * 2.0,
            layout.area_bottom - layout.area_top + PANE_PAD_Y * 2.0,
        );
        painter.fill_round_rect(pane, Radius::uniform(PANE_RADIUS), fade(PANE));
        painter.stroke_round_rect(pane, Radius::uniform(PANE_RADIUS), 1.0, fade(PANE_BORDER));
        let clip = painter.save();
        painter.clip_rect(area);
        let total = self.content_height();
        let mut y = if total <= area.height() {
            area.top
        } else {
            area.bottom - total + self.scroll
        };
        if self.messages.is_empty() && !self.thinking {
            let hint = tr(if self.connected {
                "lingosoul_chat_empty"
            } else {
                "lingosoul_chat_offline"
            });
            let width =
                FontManager::global().measure_text_cached(&hint, TEXT_SIZE, FontWeight::REGULAR);
            draw_text(
                painter,
                &hint,
                (layout.width - width).max(0.0) * 0.5,
                area.top + area.height() * 0.45,
                TEXT_SIZE,
                FontWeight::REGULAR,
                fade(SECONDARY),
            );
        }
        let colors = MarkdownColors {
            text: fade(TEXT),
            secondary: fade(SECONDARY),
            accent: fade(Rgba::from_rgb(130, 190, 255)),
            code_background: fade(Rgba::WHITE.with_alpha(26)),
            quote_background: fade(Rgba::WHITE.with_alpha(18)),
            separator: fade(Rgba::WHITE.with_alpha(46)),
        };
        for (index, (message, _)) in self.messages.iter().zip(&self.heights).enumerate() {
            let height = self.display_height(index);
            if y + height >= area.top && y <= area.bottom {
                if message.from_user {
                    let lines = Self::user_lines(&message.text, layout.content_w);
                    let widest = lines
                        .iter()
                        .map(|line| {
                            FontManager::global().measure_text_cached(
                                line,
                                TEXT_SIZE,
                                FontWeight::REGULAR,
                            )
                        })
                        .fold(0.0_f32, f32::max);
                    let bubble_w = widest + BUBBLE_PAD_X * 2.0;
                    let bubble =
                        Rect::from_xywh(PAD + layout.content_w - bubble_w, y, bubble_w, height);
                    painter.fill_round_rect(
                        bubble,
                        Radius::uniform(14.0_f32.min(height / 2.0)),
                        fade(USER_BUBBLE),
                    );
                    for (i, line) in lines.iter().enumerate() {
                        draw_text(
                            painter,
                            line,
                            bubble.left + BUBBLE_PAD_X,
                            y + BUBBLE_PAD_Y + LINE_HEIGHT * i as f32 + TEXT_SIZE * 1.05,
                            TEXT_SIZE,
                            FontWeight::REGULAR,
                            fade(TEXT),
                        );
                    }
                } else {
                    let reveal = self
                        .typing
                        .as_ref()
                        .filter(|typing| typing.index == index)
                        .map(|typing| markdown::MarkdownReveal {
                            visible: typing.reveal.visible_chars(),
                            elapsed: typing.reveal.elapsed_seconds(),
                        });
                    markdown::render(MarkdownRenderParams {
                        painter,
                        markdown: &message.text,
                        origin: (PAD, y),
                        width: layout.content_w,
                        visible_range: (area.top, area.bottom),
                        colors: MarkdownColors { ..colors },
                        reveal,
                    });
                }
            }
            y += height + MESSAGE_GAP;
        }
        if self.thinking {
            for i in 0..3 {
                let pulse = 0.35 + 0.65 * (0.5 + 0.5 * (time * 5.0 - i as f32 * 0.8).sin());
                painter.fill_circle(
                    Point::new(PAD + 6.0 + i as f32 * 12.0, y + THINKING_H * 0.5),
                    3.5,
                    fade(Rgba::WHITE.with_alpha((255.0 * pulse) as u8)),
                );
            }
        }
        painter.restore_to(clip);

        if let Some(list) = &layout.attach_list {
            self.draw_attachments(painter, list, alpha);
        }
        let input = layout.input;
        painter.fill_round_rect(
            input,
            Radius::uniform(input.height() / 2.0),
            fade(if self.focused { FIELD_FOCUSED } else { FIELD }),
        );
        painter.stroke_round_rect(
            input,
            Radius::uniform(input.height() / 2.0),
            1.0,
            fade(if self.focused {
                FIELD_BORDER_FOCUSED
            } else {
                FIELD_BORDER
            }),
        );
        let text_x = layout.mode.right + 6.0;
        let field_w = layout.mic.map_or(input.right, |mic| mic.left - 4.0) - text_x - 10.0;
        if let Some(mic) = layout.mic {
            self.draw_mic(painter, mic, alpha, time);
        }
        self.draw_attach(painter, layout.attach, alpha);
        self.draw_mode(painter, layout.mode, alpha);
        let baseline = input.top + input.height() * 0.5 + TEXT_SIZE * 0.36;
        let field = painter.save();
        painter.clip_rect(Rect::from_xywh(
            text_x - 2.0,
            input.top,
            field_w + 4.0,
            input.height(),
        ));
        if self.input.is_empty() && self.preedit.is_empty() {
            draw_text(
                painter,
                &tr(if self.listening {
                    "lingosoul_chat_listening"
                } else {
                    "lingosoul_chat_placeholder"
                }),
                text_x,
                baseline,
                TEXT_SIZE,
                FontWeight::REGULAR,
                fade(SECONDARY),
            );
            if self.focused {
                draw_caret(painter, text_x, baseline, fade(TEXT));
            }
        } else {
            let before = &self.input[..self.caret];
            let after = &self.input[self.caret..];
            let measure = |text: &str| {
                FontManager::global().measure_text_cached(text, TEXT_SIZE, FontStyle::normal())
            };
            let caret_x = measure(before) + measure(&self.preedit);
            let shift = (caret_x - field_w + 4.0).max(0.0);
            let mut x = text_x - shift;
            draw_text(
                painter,
                before,
                x,
                baseline,
                TEXT_SIZE,
                FontWeight::REGULAR,
                fade(TEXT),
            );
            x += measure(before);
            // The native editor's IME paints its own composition overlay at the caret. Reserve
            // its width for following text, but do not draw a second copy underneath it.
            x += measure(&self.preedit);
            if self.focused && self.preedit.is_empty() {
                draw_caret(painter, x, baseline, fade(TEXT));
            }
            draw_text(
                painter,
                after,
                x,
                baseline,
                TEXT_SIZE,
                FontWeight::REGULAR,
                fade(TEXT),
            );
        }
        painter.restore_to(field);
        if self.mode_menu_open {
            self.draw_mode_menu(painter, layout.mode_menu, alpha);
        }
        painter.restore_to(base);
    }
}

fn new_assistant_reply(previous: &[ChatMessage], next: &[ChatMessage]) -> Option<usize> {
    let index = next.len().checked_sub(1)?;
    let last = &next[index];
    if last.from_user || next == previous {
        return None;
    }
    let appended =
        previous.len() < next.len() && previous.iter().zip(next).all(|(old, new)| old == new);
    let replaced = previous
        .last()
        .is_none_or(|old| old.from_user || old.text != last.text);
    (appended || replaced).then_some(index)
}

impl ChatPanel {
    /// The voice button: a microphone, or a stop button with a ring that follows the voice level.
    fn draw_mic(&self, painter: Painter<'_>, rect: Rect, alpha: f32, time: f32) {
        let center = Point::new(
            rect.left + rect.width() / 2.0,
            rect.top + rect.height() / 2.0,
        );
        let radius = rect.width() / 2.0;
        let fade = |color: Rgba, factor: f32| {
            color.with_alpha_f(f32::from(color.a()) / 255.0 * alpha * factor)
        };
        if self.listening {
            let breathe = 0.5 + 0.5 * (time * 3.0).sin();
            let ring = radius + 2.0 + 5.0 * self.level.max(0.15 * breathe);
            painter.fill_circle(center, ring, fade(LISTENING, 0.28));
            painter.fill_circle(center, radius, fade(LISTENING, 1.0));
        } else {
            painter.fill_circle(center, radius, fade(BUTTON, 1.0));
        }
        let icon = if self.listening || self.thinking {
            &STOP_ICON
        } else {
            &MIC_ICON
        };
        icon.with(|icon| {
            let Some((image, aspect)) = icon.as_ref() else {
                return;
            };
            let height = radius * if self.listening { 0.8 } else { 1.0 };
            let width = height * aspect;
            painter.draw_image(
                image,
                Rect::from_xywh(
                    center.x - width / 2.0,
                    center.y - height / 2.0,
                    width,
                    height,
                ),
                &ImageOptions::default()
                    .with_sampling(Sampling::LinearLinear)
                    .with_alpha((alpha * if self.listening { 255.0 } else { 220.0 }) as u8),
            );
        });
    }

    /// The upload button, styled like the microphone button.
    fn draw_attach(&self, painter: Painter<'_>, rect: Rect, alpha: f32) {
        let center = Point::new(
            rect.left + rect.width() / 2.0,
            rect.top + rect.height() / 2.0,
        );
        let radius = rect.width() / 2.0;
        painter.fill_circle(
            center,
            radius,
            BUTTON.with_alpha_f(f32::from(BUTTON.a()) / 255.0 * alpha),
        );
        PAPERCLIP_ICON.with(|icon| {
            let Some((image, aspect)) = icon.as_ref() else {
                return;
            };
            let height = radius * 1.05;
            let width = height * aspect;
            painter.draw_image(
                image,
                Rect::from_xywh(
                    center.x - width / 2.0,
                    center.y - height / 2.0,
                    width,
                    height,
                ),
                &ImageOptions::default()
                    .with_sampling(Sampling::LinearLinear)
                    .with_alpha((alpha * 220.0) as u8),
            );
        });
    }

    /// The mode trigger uses the same neutral material as the attachment button.
    /// Its rounded vector chevron flips vertically when the Chat/Work menu opens.
    fn draw_mode(&self, painter: Painter<'_>, rect: Rect, alpha: f32) {
        painter.fill_round_rect(
            rect,
            Radius::uniform(rect.height() / 2.0),
            BUTTON.with_alpha_f(f32::from(BUTTON.a()) / 255.0 * alpha),
        );
        let label = tr("lingosoul_chat_mode");
        let label_w =
            FontManager::global().measure_text_cached(&label, BUTTON_SIZE, FontWeight::SEMIBOLD);
        let content_w = label_w + MODE_ICON_GAP + MODE_ICON_W;
        let left = rect.left + (rect.width() - content_w) * 0.5;
        let center_y = rect.top + rect.height() * 0.5;
        let ink = TEXT.with_alpha_f(f32::from(TEXT.a()) / 255.0 * alpha);
        draw_text(
            painter,
            &label,
            left,
            center_y + BUTTON_SIZE * 0.36,
            BUTTON_SIZE,
            FontWeight::SEMIBOLD,
            ink,
        );
        let center = Point::new(left + label_w + MODE_ICON_GAP + MODE_ICON_W * 0.5, center_y);
        // The chevron points up while closed and down while open; both arms share
        // the same length and stroke so the icon stays symmetric at either angle.
        let direction = if self.mode_menu_open { 1.0 } else { -1.0 };
        let half_h = MODE_ICON_H * 0.5;
        let mut chevron = PathBuilder::new();
        chevron
            .move_to(Point::new(
                center.x - MODE_ICON_W * 0.5,
                center.y - direction * half_h,
            ))
            .line_to(Point::new(center.x, center.y + direction * half_h))
            .line_to(Point::new(
                center.x + MODE_ICON_W * 0.5,
                center.y - direction * half_h,
            ));
        painter.stroke_path(
            &chevron.detach(),
            MODE_ICON_STROKE,
            ink.with_alpha_f(MODE_ICON_ALPHA),
            StrokeCap::Round,
            StrokeJoin::Round,
        );
    }

    /// The two explicit modes open above the input so neither choice is hidden.
    fn draw_mode_menu(&self, painter: Painter<'_>, menu: ModeMenu, alpha: f32) {
        let fade = |color: Rgba| color.with_alpha_f(f32::from(color.a()) / 255.0 * alpha);
        painter.fill_round_rect(
            menu.rect,
            Radius::uniform(MODE_MENU_RADIUS),
            fade(MODE_MENU_BG),
        );
        painter.stroke_round_rect(
            menu.rect,
            Radius::uniform(MODE_MENU_RADIUS),
            1.0,
            fade(MODE_MENU_BORDER),
        );
        for mode in [AssistantMode::Chat, AssistantMode::Work] {
            let rect = menu.option(mode);
            let active = mode == self.mode;
            if active {
                let accent = match mode {
                    AssistantMode::Chat => MODE_CHAT,
                    AssistantMode::Work => MODE_WORK,
                };
                painter.fill_round_rect(rect, Radius::uniform(MODE_MENU_ITEM_RADIUS), fade(accent));
            }
            draw_text(
                painter,
                mode.label(),
                rect.left + MODE_MENU_ITEM_PAD,
                rect.top + rect.height() * 0.5 + BUTTON_SIZE * 0.36,
                BUTTON_SIZE,
                if active {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::MEDIUM
                },
                fade(if active { TEXT } else { SECONDARY }),
            );
        }
    }

    /// The selected attachments above the input: count, names and remove controls.
    fn draw_attachments(&self, painter: Painter<'_>, list: &AttachList, alpha: f32) {
        let fade = |color: Rgba| color.with_alpha_f(f32::from(color.a()) / 255.0 * alpha);
        let font = FontManager::global();
        painter.fill_round_rect(list.strip, Radius::uniform(14.0), fade(FIELD));
        painter.stroke_round_rect(list.strip, Radius::uniform(14.0), 1.0, fade(FIELD_BORDER));
        let header_baseline =
            list.strip.top + ATTACH_PAD + ATTACH_HEADER_H * 0.5 + ATTACH_TEXT * 0.36;
        let count = tr_args(
            "lingosoul_chat_attachments",
            &[
                &self.attachments.len().to_string(),
                &MAX_CHAT_ATTACHMENTS.to_string(),
            ],
        );
        draw_text(
            painter,
            &count,
            list.strip.left + ATTACH_PAD,
            header_baseline,
            ATTACH_TEXT,
            FontWeight::MEDIUM,
            fade(SECONDARY),
        );
        painter.fill_round_rect(
            list.clear,
            Radius::uniform(list.clear.height() / 2.0),
            fade(BUTTON),
        );
        let clear_label = tr("lingosoul_chat_attachments_clear");
        let clear_w = font.measure_text_cached(&clear_label, ATTACH_TEXT, FontWeight::MEDIUM);
        draw_text(
            painter,
            &clear_label,
            list.clear.left + (list.clear.width() - clear_w) * 0.5,
            list.clear.top + list.clear.height() * 0.5 + ATTACH_TEXT * 0.36,
            ATTACH_TEXT,
            FontWeight::MEDIUM,
            fade(SECONDARY),
        );
        for ((rect, _), attachment) in list.chips.iter().zip(self.attachments.iter()) {
            painter.fill_round_rect(*rect, Radius::uniform(rect.height() / 2.0), fade(BUTTON));
            let name_w = (rect.width() - ATTACH_REMOVE_W - 16.0).max(0.0);
            let name = super::fit_text(&attachment.name, name_w, ATTACH_TEXT, FontWeight::REGULAR);
            let baseline = rect.top + rect.height() * 0.5 + ATTACH_TEXT * 0.36;
            draw_text(
                painter,
                &name,
                rect.left + 8.0,
                baseline,
                ATTACH_TEXT,
                FontWeight::REGULAR,
                fade(TEXT),
            );
            let remove = "×";
            let remove_w = font.measure_text_cached(remove, ATTACH_TEXT, FontWeight::MEDIUM);
            draw_text(
                painter,
                remove,
                rect.right - 8.0 - remove_w,
                baseline,
                ATTACH_TEXT,
                FontWeight::MEDIUM,
                fade(SECONDARY),
            );
        }
    }
}

fn attachment_kind(path: &Path) -> AttachmentKind {
    let extension = path
        .extension()
        .and_then(|extension| extension.to_str())
        .map(str::to_ascii_lowercase);
    if extension
        .as_deref()
        .is_some_and(|extension| IMAGE_EXTENSIONS.contains(&extension))
        || looks_like_image(path)
    {
        AttachmentKind::Image
    } else {
        AttachmentKind::File
    }
}

/// Files picked as "All files" can still be images; detect them from their magic bytes so
/// a screenshot saved without an extension is handled as an image rather than as text.
fn looks_like_image(path: &Path) -> bool {
    let Ok(mut file) = std::fs::File::open(path) else {
        return false;
    };
    let mut bytes = [0u8; 32];
    let Ok(read) = file.read(&mut bytes) else {
        return false;
    };
    image_magic(&bytes[..read])
}

fn image_magic(bytes: &[u8]) -> bool {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A])
        || bytes.starts_with(&[0xFF, 0xD8, 0xFF])
        || bytes.starts_with(b"GIF87a")
        || bytes.starts_with(b"GIF89a")
        || bytes.starts_with(b"BM")
        || bytes.starts_with(b"II*\0")
        || bytes.starts_with(b"MM\0*")
        || bytes.starts_with(&[0, 0, 1, 0])
        || bytes.starts_with(b"qoif")
    {
        return true;
    }
    if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        return true;
    }
    if bytes.get(4..8) != Some(b"ftyp") {
        return false;
    }
    matches!(
        bytes.get(8..12),
        Some(b"avif" | b"avis" | b"heic" | b"heix" | b"hevc" | b"hevx" | b"mif1" | b"msf1")
    )
}

fn draw_caret(painter: Painter<'_>, x: f32, baseline: f32, color: Rgba) {
    painter.fill_rect(
        Rect::from_xywh(x - 2.0, baseline - TEXT_SIZE, 1.5, TEXT_SIZE * 1.3),
        color,
    );
}

fn draw_text(
    painter: Painter<'_>,
    text: &str,
    x: f32,
    baseline: f32,
    size: f32,
    weight: FontWeight,
    color: Rgba,
) {
    FontManager::global().draw_text_cached(DrawTextCachedParams {
        painter,
        text,
        x,
        y: baseline,
        size,
        weight,
        color,
        blur: None,
    });
}
