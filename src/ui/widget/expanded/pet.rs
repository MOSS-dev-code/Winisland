//! A wordless pet widget: two glowing capsules whose expression follows what the machine is
//! doing. The app publishes the activity through `observe`; the draw path only reads atomics
//! and keeps its own smoothed animation state.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU8, AtomicU32, Ordering};
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use winisland_render::{
    Angle, BlurSpec, GradientStop, LayerSpec, Painter, Point, Radius, Rect, Rgba, StrokeCap,
    TileMode, Vec2,
};

use super::{draw_widget_rounded_background, widget_corner_radius};

const ACTIVITY_COUNT: usize = 6;
const EYE_HEIGHT: f32 = 0.50;
const EYE_WIDTH: f32 = 0.23;
const PROBE_INTERVAL: Duration = Duration::from_millis(400);
const FRAME_STEP: f32 = 1.0 / 60.0;
const ENERGY_RATE: f32 = 9.0;
const ACTIVITY_RATE: f32 = 4.0;

/// The machine context the pet reacts to. Priority when publishing: game, music, video, work,
/// night, idle.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
enum PetActivity {
    Idle = 0,
    Music,
    Game,
    Work,
    Night,
    Video,
}

impl PetActivity {
    const ALL: [Self; ACTIVITY_COUNT] = [
        Self::Idle,
        Self::Music,
        Self::Game,
        Self::Work,
        Self::Night,
        Self::Video,
    ];

    const fn index(self) -> usize {
        self as usize
    }

    fn from_index(index: u8) -> Self {
        match index {
            1 => Self::Music,
            2 => Self::Game,
            3 => Self::Work,
            4 => Self::Night,
            5 => Self::Video,
            _ => Self::Idle,
        }
    }

    fn pose(self, t: f32, energy: f32) -> Pose {
        match self {
            Self::Idle => idle_pose(t),
            Self::Music => music_pose(t, energy),
            Self::Game => game_pose(t),
            Self::Work => work_pose(t),
            Self::Night => night_pose(t),
            Self::Video => video_pose(t, energy),
        }
    }
}

static ACTIVITY: AtomicU8 = AtomicU8::new(PetActivity::Idle as u8);
static MEDIA_ENERGY: AtomicU32 = AtomicU32::new(0);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Focus {
    None,
    Game,
    Video,
    Work,
}

struct Probe {
    checked_at: Option<Instant>,
    focus: Focus,
    night: bool,
}

static PROBE: Mutex<Probe> = Mutex::new(Probe {
    checked_at: None,
    focus: Focus::None,
    night: false,
});

/// Supplies the foreground process classification that the pet cannot observe while drawing.
/// Slower than a frame on purpose: the foreground query and local clock are cached.
pub(crate) fn observe(media_playing: bool, energy: f32) {
    let stored_energy = if media_playing {
        energy.clamp(0.0, 1.0)
    } else {
        0.0
    };
    MEDIA_ENERGY.store(stored_energy.to_bits(), Ordering::Relaxed);

    let now = Instant::now();
    let mut probe = PROBE.lock();
    if probe
        .checked_at
        .is_none_or(|checked| now.saturating_duration_since(checked) >= PROBE_INTERVAL)
    {
        probe.checked_at = Some(now);
        let display = crate::platform::display();
        let foreground = display.foreground_process();
        let fullscreen = display.exclusive_fullscreen_active();
        probe.focus = classify_focus(foreground.as_deref(), fullscreen);
        probe.night = is_night(crate::platform::shell().local_datetime().hour);
    }
    let focus = probe.focus;
    let activity = match focus {
        Focus::Game => PetActivity::Game,
        _ if media_playing => PetActivity::Music,
        Focus::Video => PetActivity::Video,
        Focus::Work => PetActivity::Work,
        Focus::None if probe.night => PetActivity::Night,
        Focus::None => PetActivity::Idle,
    };
    ACTIVITY.store(activity as u8, Ordering::Relaxed);
}

fn classify_focus(foreground: Option<&str>, fullscreen: bool) -> Focus {
    let Some(name) = foreground else {
        return Focus::None;
    };
    let name = name
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or(name)
        .trim()
        .to_ascii_lowercase();
    if name.is_empty() || name.as_str() == own_executable_name() {
        return Focus::None;
    }
    let stem = name.strip_suffix(".exe").unwrap_or(name.as_str());
    if GAME_PROCESSES.iter().any(|needle| stem.contains(needle)) {
        return Focus::Game;
    }
    if VIDEO_PROCESSES.iter().any(|needle| stem.contains(needle)) {
        return Focus::Video;
    }
    if WORK_PROCESSES.iter().any(|needle| stem.contains(needle)) {
        return Focus::Work;
    }
    if fullscreen { Focus::Game } else { Focus::None }
}

fn own_executable_name() -> &'static str {
    static OWN: OnceLock<String> = OnceLock::new();
    OWN.get_or_init(|| {
        std::env::current_exe()
            .ok()
            .and_then(|path| {
                path.file_name()
                    .map(|name| name.to_string_lossy().to_ascii_lowercase())
            })
            .unwrap_or_default()
    })
}

fn is_night(hour: u16) -> bool {
    !(6..22).contains(&hour)
}

const GAME_PROCESSES: &[&str] = &[
    "steam",
    "epicgames",
    "riot",
    "league",
    "valorant",
    "cs2",
    "csgo",
    "dota",
    "minecraft",
    "javaw",
    "genshin",
    "starrail",
    "honkai",
    "zenless",
    "wuthering",
    "wegame",
    "battle.net",
    "overwatch",
    "apex",
    "pubg",
    "eldenring",
    "cyberpunk",
    "gta",
    "rdr2",
    "warframe",
    "destiny2",
    "terraria",
    "factorio",
    "stardew",
    "hollow knight",
    "monsterhunter",
    "darksouls",
    "sekiro",
    "witcher",
    "deadbydaylight",
    "rocketleague",
    "fallguys",
    "among us",
    "left4dead",
    "portal2",
    "teamfortress",
    "brawlhalla",
    "roblox",
    "fortnite",
    "farcry",
    "assassinscreed",
    "ffxiv",
    "worldofwarcraft",
    "diablo",
    "hearthstone",
    "starcraft",
    "civilization",
    "ageofempires",
    "eurotruck",
    "baldursgate",
    "bg3",
    "liesofp",
    "hades",
    "slaythespire",
    "celeste",
    "cuphead",
    "vampire survivors",
    "dave the diver",
    "palworld",
    "valheim",
    "armoredcore",
    "acecombat",
    "phasmophobia",
    "lethal company",
    "helldivers",
    "warhammer",
    "totalwar",
    "persona",
    "yakuza",
    "finalfantasy",
    "nier",
    "tekken",
    "streetfighter",
    "guiltygear",
    "mortal",
    "darkestdungeon",
    "risk of rain",
    "undertale",
    "deltarune",
];

const WORK_PROCESSES: &[&str] = &[
    "winword",
    "word",
    "excel",
    "powerpnt",
    "powerpoint",
    "outlook",
    "onenote",
    "mspub",
    "msaccess",
    "visio",
    "wps",
    "vscode",
    "code",
    "idea",
    "intellij",
    "pycharm",
    "webstorm",
    "clion",
    "goland",
    "rider",
    "studio64",
    "devenv",
    "windowsterminal",
    "powershell",
    "pwsh",
    "cmd",
    "conhost",
    "explorer",
    "notepad",
    "sublime_text",
    "eclipse",
    "qtcreator",
    "cmder",
    "alacritty",
    "wezterm",
    "obsidian",
    "typora",
    "notion",
    "mspaint",
    "photoshop",
    "illustrator",
    "blender",
    "figma",
    "xmind",
    "dingtalk",
    "feishu",
    "lark",
    "slack",
    "teams",
    "zoom",
    "wechat",
    "weixin",
    "discord",
    "telegram",
    "postman",
    "dbeaver",
    "navicat",
    "sourcetree",
    "githubdesktop",
    "gitkraken",
    "tortoisegit",
    "winmerge",
];

const VIDEO_PROCESSES: &[&str] = &[
    "vlc",
    "potplayer",
    "mpv",
    "mpc",
    "kmplayer",
    "bilibili",
    "youku",
    "iqiyi",
    "qqlive",
    "qqvideo",
    "douyin",
    "tiktok",
    "netflix",
    "disney",
    "primevideo",
    "twitch",
    "hulu",
    "youtube",
    "wmplayer",
    "video",
    "movies",
    "plex",
    "kodi",
    "emby",
    "jellyfin",
    "thunder",
    "chrome",
    "msedge",
    "firefox",
    "opera",
    "brave",
    "vivaldi",
    "chromium",
    "360se",
    "360chrome",
    "qqbrowser",
    "sogouexplorer",
    "ucbrowser",
    "photos",
];

/// One blended expression. Lengths and offsets are fractions of the widget unit unless noted;
/// `height` and `width` scale the base capsule, `tilt` is in degrees.
#[derive(Clone, Copy)]
struct Pose {
    height: f32,
    width: f32,
    gap: f32,
    tilt: f32,
    offset_x: f32,
    offset_y: f32,
    glow: f32,
    blush: f32,
    smile: f32,
    mouth_open: f32,
    sparkle: f32,
}

impl Pose {
    const ZERO: Self = Self {
        height: 0.0,
        width: 0.0,
        gap: 0.0,
        tilt: 0.0,
        offset_x: 0.0,
        offset_y: 0.0,
        glow: 0.0,
        blush: 0.0,
        smile: 0.0,
        mouth_open: 0.0,
        sparkle: 0.0,
    };

    const CALM: Self = Self {
        height: 1.0,
        width: 1.0,
        gap: 0.205,
        tilt: 0.0,
        offset_x: 0.0,
        offset_y: 0.0,
        glow: 0.78,
        blush: 0.55,
        smile: 0.28,
        mouth_open: 0.0,
        sparkle: 0.08,
    };

    fn accumulate(&mut self, other: &Self, weight: f32) {
        self.height += other.height * weight;
        self.width += other.width * weight;
        self.gap += other.gap * weight;
        self.tilt += other.tilt * weight;
        self.offset_x += other.offset_x * weight;
        self.offset_y += other.offset_y * weight;
        self.glow += other.glow * weight;
        self.blush += other.blush * weight;
        self.smile += other.smile * weight;
        self.mouth_open += other.mouth_open * weight;
        self.sparkle += other.sparkle * weight;
    }
}

fn smoothstep(edge0: f32, edge1: f32, value: f32) -> f32 {
    let t = ((value - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Blink envelope: 1 while open, dipping to 0.07 and back with eased edges so it never pops.
fn blink_factor(t: f32, period: f32, phase: f32, length: f32) -> f32 {
    let cycle = (t / period + phase).fract();
    if cycle >= length {
        return 1.0;
    }
    let progress = cycle / length;
    let closed = smoothstep(0.0, 0.35, progress) * (1.0 - smoothstep(0.65, 1.0, progress));
    1.0 - 0.93 * closed
}

fn idle_pose(t: f32) -> Pose {
    let breath = (t * 1.55).sin();
    let gaze = (t * 0.55).sin();
    let curious = (t * 0.23 + 0.7).sin();
    Pose {
        height: blink_factor(t, 4.4, 0.18, 0.04) * (1.0 + 0.022 * breath),
        width: 1.0 - 0.012 * breath,
        gap: 0.205 + 0.008 * breath,
        tilt: 5.5 * gaze + 2.5 * curious,
        offset_x: 0.075 * gaze,
        offset_y: 0.012 * breath,
        glow: 0.78 + 0.05 * breath,
        ..Pose::CALM
    }
}

fn music_pose(t: f32, energy: f32) -> Pose {
    let sway = (t * 5.4).sin();
    let bounce = (t * 10.8).sin();
    let beat = 0.5 + 0.5 * bounce;
    let lift = energy.clamp(0.0, 1.0);
    Pose {
        height: blink_factor(t, 5.2, 0.52, 0.028) * (0.76 + 0.08 * lift + 0.035 * bounce),
        width: 1.05 + 0.05 * lift,
        tilt: (9.0 + 3.0 * lift) * sway,
        offset_x: 0.04 * sway,
        offset_y: -0.025 - 0.03 * lift * beat + 0.012 * bounce,
        glow: 0.86 + 0.28 * lift * beat,
        blush: 0.85,
        smile: 0.55,
        mouth_open: 0.42 + 0.24 * lift * beat,
        sparkle: 0.25 + 0.45 * lift,
        ..Pose::CALM
    }
}

fn game_pose(t: f32) -> Pose {
    let dash = (t * 8.6).sin();
    let hop_wave = (t * 11.2).sin();
    let hop = 0.5 + 0.5 * hop_wave;
    let sweep = (t * 3.1).sin();
    Pose {
        height: blink_factor(t, 2.8, 0.12, 0.03) * (0.84 + 0.05 * hop_wave),
        width: 1.0 + 0.03 * (t * 4.3).sin(),
        gap: 0.185,
        tilt: 7.5 * dash,
        offset_x: 0.045 * sweep + 0.025 * dash,
        offset_y: -0.045 * hop - 0.015,
        glow: 0.92 + 0.14 * hop,
        blush: 0.35,
        smile: 0.1,
        mouth_open: 0.28 + 0.12 * hop,
        sparkle: 0.18 + 0.32 * (0.5 + 0.5 * (t * 2.2).sin()),
    }
}

fn work_pose(t: f32) -> Pose {
    let scan = (t * 0.8).sin();
    let nod = (t * 2.3).sin();
    let tick = (t * 9.5).sin();
    Pose {
        height: blink_factor(t, 3.6, 0.08, 0.035) * (1.0 + 0.018 * nod),
        width: 1.0 + 0.01 * tick,
        tilt: 3.2 * scan,
        offset_x: 0.06 * scan,
        offset_y: 0.01 * nod + 0.004 * tick,
        glow: 0.72 + 0.04 * nod,
        blush: 0.4,
        smile: 0.24,
        sparkle: 0.05,
        ..Pose::CALM
    }
}

fn night_pose(t: f32) -> Pose {
    let breath = (t * 0.85).sin();
    let drift = (t * 0.31).sin();
    Pose {
        height: blink_factor(t, 5.8, 0.22, 0.14) * (0.7 + 0.05 * breath),
        width: 1.03,
        tilt: 4.5 * drift,
        offset_x: 0.03 * drift,
        offset_y: 0.02 * breath + 0.015,
        glow: 0.52 + 0.07 * breath,
        blush: 0.5,
        smile: 0.2,
        sparkle: 0.28 + 0.12 * (0.5 + 0.5 * (t * 1.7).sin()),
        ..Pose::CALM
    }
}

fn video_pose(t: f32, energy: f32) -> Pose {
    let pan = (t * 0.52).sin();
    let drift = (t * 1.6).sin();
    let bob_wave = (t * 3.1).sin();
    let bob = 0.5 + 0.5 * bob_wave;
    let interest = 0.5 + 0.5 * (t * 0.9).sin();
    Pose {
        height: blink_factor(t, 3.8, 0.44, 0.03) * (1.04 + 0.02 * bob_wave),
        width: 1.06,
        gap: 0.21,
        tilt: 2.6 * pan,
        offset_x: 0.065 * pan + 0.012 * drift,
        offset_y: -0.01 * bob + 0.008 * drift,
        glow: 0.8 + 0.12 * energy.clamp(0.0, 1.0) + 0.08 * interest,
        blush: 0.6,
        smile: 0.25,
        mouth_open: 0.26 + 0.12 * interest,
        sparkle: 0.18 + 0.22 * interest,
    }
}

struct Rig {
    last: Option<Instant>,
    elapsed: f32,
    energy: f32,
    weights: [f32; ACTIVITY_COUNT],
}

static RIG: Mutex<Rig> = Mutex::new(Rig {
    last: None,
    elapsed: 0.0,
    energy: 0.0,
    weights: [1.0, 0.0, 0.0, 0.0, 0.0, 0.0],
});

struct PetFrame {
    pose: Pose,
    elapsed: f32,
}

fn sample() -> PetFrame {
    let activity = PetActivity::from_index(ACTIVITY.load(Ordering::Relaxed));
    let raw_energy = f32::from_bits(MEDIA_ENERGY.load(Ordering::Relaxed)).clamp(0.0, 1.0);

    let mut rig = RIG.lock();
    let now = Instant::now();
    let dt = rig.last.map_or(FRAME_STEP, |last| {
        now.saturating_duration_since(last)
            .as_secs_f32()
            .clamp(0.0, 0.1)
    });
    rig.last = Some(now);
    rig.elapsed += dt;
    rig.energy += (raw_energy - rig.energy) * (1.0 - (-dt * ENERGY_RATE).exp());

    let blend = 1.0 - (-dt * ACTIVITY_RATE).exp();
    let mut total = 0.0_f32;
    for (index, weight) in rig.weights.iter_mut().enumerate() {
        let target = if index == activity.index() { 1.0 } else { 0.0 };
        *weight += (target - *weight) * blend;
        total += *weight;
    }
    if total > 1.0e-4 {
        for weight in &mut rig.weights {
            *weight /= total;
        }
    }

    let energy = rig.energy;
    let elapsed = rig.elapsed;
    let mut pose = Pose::ZERO;
    for candidate in PetActivity::ALL {
        let weight = rig.weights[candidate.index()];
        if weight > 1.0e-4 {
            pose.accumulate(&candidate.pose(elapsed, energy), weight);
        }
    }
    PetFrame { pose, elapsed }
}

fn shade(r: u8, g: u8, b: u8, alpha: f32) -> Rgba {
    Rgba::from_argb((alpha.clamp(0.0, 1.0) * 255.0).round() as u8, r, g, b)
}

fn draw_backdrop(painter: Painter<'_>, rect: Rect, alpha_f: f32) {
    let stops = [
        GradientStop {
            offset: 0.0,
            color: shade(58, 48, 132, alpha_f * 0.9),
        },
        GradientStop {
            offset: 0.48,
            color: shade(29, 25, 86, alpha_f * 0.94),
        },
        GradientStop {
            offset: 1.0,
            color: shade(10, 10, 38, alpha_f * 0.96),
        },
    ];
    painter.fill_rect_with_gradient(
        rect,
        Point::new(rect.center_x(), rect.top),
        Point::new(rect.center_x(), rect.bottom),
        &stops,
        TileMode::Clamp,
    );

    let pool_width = rect.width() * 0.6;
    let pool_height = rect.height() * 0.62;
    let pool = Rect::from_xywh(
        rect.center_x() - pool_width * 0.5,
        rect.center_y() - pool_height * 0.5,
        pool_width,
        pool_height,
    );
    painter.fill_round_rect(
        pool,
        Radius::uniform(pool_height * 0.5),
        shade(120, 96, 255, alpha_f * 0.1),
    );
}

fn draw_glow(
    painter: Painter<'_>,
    gap: f32,
    eye_w: f32,
    eye_h: f32,
    unit: f32,
    glow: f32,
    scale: f32,
) {
    if glow <= 0.002 {
        return;
    }
    let save = painter.save();
    painter.begin_layer(LayerSpec::Blur(BlurSpec::uniform(
        (unit * 0.13 * scale).max(1.0),
    )));
    for side in [-1.0_f32, 1.0] {
        let cx = side * (gap * 0.5 + eye_w * 0.5);
        let pad = unit * 0.035;
        let rect = Rect::from_xywh(
            cx - eye_w * 0.5 - pad,
            -eye_h * 0.5 - pad,
            eye_w + pad * 2.0,
            eye_h + pad * 2.0,
        );
        painter.fill_round_rect(
            rect,
            Radius::uniform(rect.width().min(rect.height()) * 0.5),
            shade(120, 104, 255, glow * 0.62),
        );
    }
    let ambient_width = gap + eye_w * 2.0 + unit * 0.5;
    let ambient_height = eye_h + unit * 0.42;
    let ambient = Rect::from_xywh(
        -ambient_width * 0.5,
        -ambient_height * 0.5,
        ambient_width,
        ambient_height,
    );
    painter.fill_round_rect(
        ambient,
        Radius::uniform(ambient_height * 0.5),
        shade(104, 88, 255, glow * 0.22),
    );
    painter.end_layer();
    painter.restore_to(save);
}

fn draw_blush(painter: Painter<'_>, gap: f32, eye_w: f32, unit: f32, blush: f32) {
    if blush <= 0.002 {
        return;
    }
    let offset = gap * 0.5 + eye_w + unit * 0.09;
    let width = unit * 0.145;
    let height = unit * 0.062;
    for side in [-1.0_f32, 1.0] {
        let rect = Rect::from_xywh(side * offset - width * 0.5, unit * 0.16, width, height);
        painter.fill_round_rect(
            rect,
            Radius::uniform(height * 0.5),
            shade(255, 128, 196, blush * 0.3),
        );
    }
}

fn draw_eye(painter: Painter<'_>, cx: f32, eye_w: f32, eye_h: f32, eye_alpha: f32, scale: f32) {
    let rect = Rect::from_xywh(cx - eye_w * 0.5, -eye_h * 0.5, eye_w, eye_h);
    let radius = Radius::uniform(eye_w.min(eye_h) * 0.5);
    let stops = [
        GradientStop {
            offset: 0.0,
            color: shade(226, 228, 255, eye_alpha),
        },
        GradientStop {
            offset: 0.38,
            color: shade(255, 255, 255, eye_alpha),
        },
        GradientStop {
            offset: 1.0,
            color: shade(208, 208, 255, eye_alpha),
        },
    ];
    painter.fill_round_rect_with_gradient(
        rect,
        radius,
        Point::new(cx, rect.top),
        Point::new(cx, rect.bottom),
        &stops,
        TileMode::Clamp,
    );

    let gloss = (eye_w * 0.24).max(0.45 * scale);
    if eye_h > gloss * 2.4 {
        let gloss_alpha = eye_alpha * (0.5 + 0.25 * (eye_h / (eye_w * 2.2)).min(1.0));
        painter.fill_circle(
            Point::new(cx - eye_w * 0.13, rect.top + eye_h * 0.2),
            gloss,
            shade(255, 255, 255, gloss_alpha),
        );
    }
}

fn draw_mouth(painter: Painter<'_>, unit: f32, smile: f32, open: f32, alpha_f: f32, scale: f32) {
    let smile = smile.clamp(0.0, 1.0);
    let open = open.clamp(0.0, 1.0);
    let center_y = unit * 0.315;
    let open_weight = smoothstep(0.0, 0.2, open - 0.35 * smile);

    if open_weight > 0.01 {
        let width = unit * (0.085 + 0.05 * open);
        let height = unit * (0.022 + 0.05 * open);
        let rect = Rect::from_xywh(-width * 0.5, center_y - height * 0.5, width, height);
        let alpha = alpha_f * open_weight * (0.35 + 0.65 * open);
        painter.fill_round_rect(
            rect,
            Radius::uniform(height * 0.5),
            shade(238, 234, 255, alpha),
        );
    }

    if open_weight < 0.99 && smile > 0.02 {
        let radius = unit * (0.075 + 0.045 * smile);
        let rect = Rect::from_xywh(-radius, center_y - radius, radius * 2.0, radius * 2.0);
        let width = (unit * 0.032).max(1.0 * scale).min(radius * 0.5);
        let alpha = alpha_f * (1.0 - open_weight) * 0.62 * smile;
        painter.stroke_arc(
            rect,
            Angle::from_degrees(32.0),
            Angle::from_degrees(116.0),
            width,
            shade(238, 234, 255, alpha),
            StrokeCap::Round,
        );
    }
}

fn draw_sparkles(painter: Painter<'_>, center: Point, unit: f32, sparkle: f32, elapsed: f32) {
    if sparkle <= 0.01 {
        return;
    }
    const STARS: [(f32, f32, f32, f32, f32); 3] = [
        (-0.64, -0.25, 0.048, 0.0, 2.3),
        (0.63, -0.29, 0.036, 2.1, 1.9),
        (0.68, 0.2, 0.03, 4.2, 2.7),
    ];
    for (dx, dy, radius, phase, speed) in STARS {
        let twinkle = 0.35 + 0.65 * (0.5 + 0.5 * (elapsed * speed + phase).sin());
        let alpha = sparkle * twinkle * 0.85;
        if alpha <= 0.01 {
            continue;
        }
        let color = shade(230, 226, 255, alpha);
        let r = unit * radius;
        let width = (r * 0.55).max(0.8);
        let cx = center.x + unit * dx;
        let cy = center.y + unit * dy;
        painter.stroke_line(
            Point::new(cx - r, cy),
            Point::new(cx + r, cy),
            width,
            color,
            StrokeCap::Round,
        );
        painter.stroke_line(
            Point::new(cx, cy - r),
            Point::new(cx, cy + r),
            width,
            color,
            StrokeCap::Round,
        );
    }
}

#[allow(clippy::too_many_arguments)]
pub fn draw_pet_widget(
    painter: Painter<'_>,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    scale: f32,
    alpha: u8,
    _text_color: Rgba,
) {
    if w <= 2.0 || h <= 2.0 || alpha == 0 {
        return;
    }
    draw_widget_rounded_background(painter, x, y, w, h, scale, alpha);

    let rect = Rect::from_xywh(x, y, w, h);
    let corner = widget_corner_radius(w, h, scale);
    let inset = (0.5 * scale).min(w * 0.25).min(h * 0.25);
    let save_count = painter.save();
    // The clip is the boundary of the widget footprint; every glowing layer stays inside it
    // even when the capsules lean or bounce at the edge of their range.
    painter.clip_round_rect(
        rect.inset(inset),
        Radius::uniform((corner - inset).max(0.0)),
    );

    let alpha_f = alpha as f32 / 255.0;
    let frame = sample();
    let pose = frame.pose;
    let unit = h.min(w * 0.5).max(1.0);

    draw_backdrop(painter, rect, alpha_f);

    let base_h = unit * EYE_HEIGHT;
    let base_w = unit * EYE_WIDTH;
    let eye_h = (base_h * pose.height).max(0.8 * scale);
    let eye_w = (base_w * pose.width).max(1.6 * scale);
    let gap = unit * pose.gap.max(0.06);
    let group_center = Point::new(
        rect.center_x() + unit * pose.offset_x,
        rect.center_y() + unit * (pose.offset_y - 0.035),
    );

    let group_save = painter.save();
    painter.translate(Vec2::new(group_center.x, group_center.y));
    painter.rotate_degrees(pose.tilt);

    draw_glow(
        painter,
        gap,
        eye_w,
        eye_h.max(base_h * 0.5),
        unit,
        pose.glow * alpha_f,
        scale,
    );
    draw_blush(painter, gap, eye_w, unit, pose.blush * alpha_f);
    for side in [-1.0_f32, 1.0] {
        draw_eye(
            painter,
            side * (gap * 0.5 + eye_w * 0.5),
            eye_w,
            eye_h,
            alpha_f,
            scale,
        );
    }
    draw_mouth(painter, unit, pose.smile, pose.mouth_open, alpha_f, scale);
    painter.restore_to(group_save);

    draw_sparkles(
        painter,
        Point::new(rect.center_x(), rect.center_y()),
        unit,
        pose.sparkle * alpha_f,
        frame.elapsed,
    );

    painter.restore_to(save_count);
}
