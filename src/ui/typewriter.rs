// Modified by MOSS-dev-code, 2026-12;
/// Characters revealed per second by reply text.
pub(crate) const CHARS_PER_SECOND: f32 = 42.0;
/// How long one character takes to pop into place, in seconds.
pub(crate) const POP_SECONDS: f32 = 0.26;

/// Elapsed reveal time for a reply measured in rendered characters.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Typewriter {
    elapsed: f32,
    total: usize,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Pop {
    pub(crate) opacity: f32,
    pub(crate) scale: f32,
    pub(crate) drop: f32,
}

impl Typewriter {
    pub(crate) fn new(total: usize) -> Self {
        Self {
            elapsed: 0.0,
            total,
        }
    }

    pub(crate) fn advance(&mut self, seconds: f32) {
        if self.total > 0 {
            self.elapsed += seconds.max(0.0);
        }
    }

    pub(crate) fn visible_chars(&self) -> usize {
        if self.total == 0 {
            return 0;
        }
        // The first character is available on the first frame; its pop starts transparent.
        ((self.elapsed * CHARS_PER_SECOND).floor() as usize + 1).min(self.total)
    }

    pub(crate) fn elapsed_seconds(&self) -> f32 {
        self.elapsed
    }

    pub(crate) fn is_finished(&self) -> bool {
        self.total == 0
            || self.elapsed
                >= (self.total.saturating_sub(1) as f32 / CHARS_PER_SECOND) + POP_SECONDS
    }
}

/// Visual state of a character whose age is `age` seconds. Older characters draw normally.
pub(crate) fn pop(age: f32, size: f32) -> Option<Pop> {
    if !(0.0..POP_SECONDS).contains(&age) {
        return None;
    }
    let t = age / POP_SECONDS;
    let back = 1.70158;
    let overshoot = 1.0 + (back + 1.0) * (t - 1.0).powi(3) + back * (t - 1.0).powi(2);
    Some(Pop {
        opacity: smoothstep(0.0, 0.42, t),
        scale: 0.52 + 0.48 * overshoot,
        drop: size * 0.2 * (1.0 - t).powi(2),
    })
}

fn smoothstep(edge0: f32, edge1: f32, value: f32) -> f32 {
    let t = ((value - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}
