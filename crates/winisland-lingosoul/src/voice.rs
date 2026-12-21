// Modified by MOSS-dev-code, 2026-12;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{ErrorKind, FromSample, Sample, SampleFormat, SizedSample};
use tokio::sync::mpsc::UnboundedSender;
use tokio_util::sync::CancellationToken;

use crate::voiceprint::{self, VoiceProfile};
use crate::{speech, wake};

const RETRY_DELAY: Duration = Duration::from_secs(1);
const MAX_RETRY_DELAY: Duration = Duration::from_secs(30);
const POLL_INTERVAL: Duration = Duration::from_millis(50);
const ENROLL_WAIT: Duration = Duration::from_secs(12);
/// Voice features are analysed over a 32 ms window and refreshed about every 30 ms,
/// so the listening waveform can follow syllables instead of a fixed animation clock.
const ANALYSIS_SAMPLES: usize = 512;
const ANALYSIS_RATE: f32 = 16_000.0;
const ANALYSIS_WINDOW_SECONDS: f32 = 0.032;
const ANALYSIS_STEP_SECONDS: f32 = 0.030;

/// Normalized voice features driving the listening waveform. `level` keeps the
/// loudness meaning of the old single RMS value; `brightness` is the spectral
/// centroid and `pitch` the voiced fundamental, both mapped to 0..1.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct VoiceTone {
    pub(crate) level: f32,
    pub(crate) brightness: f32,
    pub(crate) pitch: f32,
}

#[derive(Clone, PartialEq)]
pub(crate) struct VoiceOptions {
    pub(crate) wake_words: Vec<String>,
    pub(crate) wake_sensitivity: u8,
    pub(crate) profile: Option<Arc<VoiceProfile>>,
    pub(crate) threshold: f32,
    pub(crate) enforce: bool,
    pub(crate) profile_path: PathBuf,
}

pub(crate) enum Control {
    Listen(Duration, u64),
    Stop(u64),
    Enroll(u8),
    CancelEnrollment,
}

pub(crate) enum Event {
    Ready,
    Reconnecting(String),
    Wake,
    Level(VoiceTone),
    Transcribing,
    Text(String),
    Silence,
    Failed {
        error: String,
        model: bool,
    },
    Warning(String),
    VoiceprintProgress {
        accepted: u8,
        total: u8,
        message: Option<&'static str>,
    },
    VoiceprintComplete,
    VoiceprintAdapted(usize),
    VoiceprintFailed(String),
    VoiceprintCancelled,
    VoiceRejected(Option<f32>),
}

pub(crate) struct Message {
    pub generation: Option<u64>,
    pub event: Event,
}

struct Events {
    sender: UnboundedSender<Message>,
    generation: Arc<AtomicU64>,
}

impl Events {
    fn send(&self, event: Event) {
        let _ = self.sender.send(Message {
            generation: None,
            event,
        });
    }

    fn send_at(&self, generation: u64, event: Event) {
        if self.generation.load(Ordering::Acquire) == generation {
            let _ = self.sender.send(Message {
                generation: Some(generation),
                event,
            });
        }
    }
}

pub(crate) struct Voice {
    control: mpsc::Sender<Control>,
    stop: CancellationToken,
    worker: Option<std::thread::JoinHandle<()>>,
    generation: Arc<AtomicU64>,
}

impl Voice {
    pub fn start(
        models: PathBuf,
        options: VoiceOptions,
        events: UnboundedSender<Message>,
    ) -> Result<Self, String> {
        let (control, receiver) = mpsc::channel();
        let stop = CancellationToken::new();
        let cancelled = stop.clone();
        let generation = Arc::new(AtomicU64::new(0));
        let events = Events {
            sender: events,
            generation: Arc::clone(&generation),
        };
        let worker = std::thread::Builder::new()
            .name("lingosoul-voice".into())
            .spawn(move || {
                if let Err((error, model)) = run(models, options, &events, receiver, &cancelled)
                    && !cancelled.is_cancelled()
                {
                    log::error!("LingoSoul voice worker stopped: {error}");
                    events.send(Event::Failed { error, model });
                }
            })
            .map_err(|error| error.to_string())?;
        Ok(Self {
            control,
            stop,
            worker: Some(worker),
            generation,
        })
    }

    pub fn listen(&self, duration: Duration) {
        let generation = self
            .generation
            .fetch_add(1, Ordering::AcqRel)
            .wrapping_add(1);
        let _ = self.control.send(Control::Listen(duration, generation));
    }
    pub fn stop_listening(&self) {
        let generation = self
            .generation
            .fetch_add(1, Ordering::AcqRel)
            .wrapping_add(1);
        let _ = self.control.send(Control::Stop(generation));
    }

    pub fn enroll(&self, samples: u8) {
        let _ = self.control.send(Control::Enroll(samples));
    }

    pub fn cancel_enrollment(&self) {
        let _ = self.control.send(Control::CancelEnrollment);
    }

    pub fn generation(&self) -> u64 {
        self.generation.load(Ordering::Acquire)
    }

    pub async fn shutdown(mut self) {
        self.stop.cancel();
        if let Some(worker) = self.worker.take() {
            match tokio::task::spawn_blocking(move || worker.join()).await {
                Ok(Ok(())) => {}
                Ok(Err(_)) => log::warn!("LingoSoul voice worker panicked"),
                Err(error) => log::warn!("Cannot join the LingoSoul voice worker: {error}"),
            }
        }
    }
}

impl Drop for Voice {
    fn drop(&mut self) {
        self.stop.cancel();
    }
}

fn run(
    models: PathBuf,
    mut options: VoiceOptions,
    events: &Events,
    control: mpsc::Receiver<Control>,
    cancel: &CancellationToken,
) -> Result<(), (String, bool)> {
    let (keywords, warnings) = wake::keywords(&options.wake_words, &models.join(speech::KWS_DIR));
    let warning = warnings.join("; ");
    let mut ear = None;
    let mut delay = RETRY_DELAY;
    let mut setup = CaptureSetup {
        models: &models,
        keywords: &keywords,
        warning: &warning,
        options: &mut options,
    };
    while !cancel.is_cancelled() {
        let started = Instant::now();
        let error = match capture(&mut setup, &mut ear, events, &control, cancel) {
            Ok(()) => return Ok(()),
            Err(_) if cancel.is_cancelled() => return Ok(()),
            Err(CaptureError::Model(error)) => return Err((error, true)),
            Err(CaptureError::Audio(error)) => error,
        };
        if !matches!(
            error.kind(),
            ErrorKind::StreamInvalidated
                | ErrorKind::DeviceNotAvailable
                | ErrorKind::DeviceBusy
                | ErrorKind::HostUnavailable
                | ErrorKind::ResourceExhausted
        ) {
            return Err((error.to_string(), false));
        }
        if started.elapsed() >= MAX_RETRY_DELAY {
            delay = RETRY_DELAY;
        }
        events.generation.fetch_add(1, Ordering::AcqRel);
        events.send(Event::Reconnecting(error.to_string()));
        log::warn!(
            "LingoSoul microphone interrupted; rebuilding in {}s: {error}",
            delay.as_secs()
        );
        let retry_at = Instant::now() + delay;
        while !cancel.is_cancelled() {
            let remaining = retry_at.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                break;
            }
            std::thread::sleep(remaining.min(POLL_INTERVAL));
        }
        delay = (delay * 2).min(MAX_RETRY_DELAY);
    }
    Ok(())
}

enum CaptureError {
    Audio(cpal::Error),
    Model(String),
}

impl From<cpal::Error> for CaptureError {
    fn from(error: cpal::Error) -> Self {
        Self::Audio(error)
    }
}

struct CaptureSetup<'a> {
    models: &'a Path,
    keywords: &'a str,
    warning: &'a str,
    options: &'a mut VoiceOptions,
}

/// Extracts loudness, spectral brightness and pitch from microphone audio while
/// the assistant listens. A 32 ms window is resampled to 16 kHz and refreshed
/// roughly every 30 ms; the values are smoothed lightly so speech moves the
/// waveform immediately while silence settles back within a few updates.
struct ToneTracker {
    window_len: usize,
    step_len: usize,
    window: Vec<f32>,
    pending: usize,
    level: f32,
    brightness: f32,
    pitch: f32,
}

impl ToneTracker {
    fn new(rate: f32) -> Self {
        let window_len = ((rate * ANALYSIS_WINDOW_SECONDS).round() as usize).max(ANALYSIS_SAMPLES);
        let step_len = ((rate * ANALYSIS_STEP_SECONDS).round() as usize).max(1);
        Self {
            window_len,
            step_len,
            window: Vec::with_capacity(window_len),
            pending: 0,
            level: 0.0,
            brightness: 0.0,
            pitch: 0.0,
        }
    }

    /// Drops the history and returns to rest so the next utterance starts quiet.
    fn reset(&mut self) {
        self.window.clear();
        self.pending = 0;
        self.level = 0.0;
        self.brightness = 0.0;
        self.pitch = 0.0;
    }

    fn push(&mut self, samples: &[f32]) -> Option<VoiceTone> {
        self.window.extend_from_slice(samples);
        if self.window.len() > self.window_len {
            let excess = self.window.len() - self.window_len;
            self.window.drain(..excess);
        }
        self.pending += samples.len();
        if self.pending < self.step_len || self.window.len() < self.window_len {
            return None;
        }
        self.pending %= self.step_len;
        let mut analysis = [0.0_f32; ANALYSIS_SAMPLES];
        resample_window(&self.window, &mut analysis);
        let rms = (analysis.iter().map(|sample| sample * sample).sum::<f32>()
            / ANALYSIS_SAMPLES as f32)
            .sqrt();
        let raw_level = ((20.0 * rms.max(1e-6).log10() + 52.0) / 36.0).clamp(0.0, 1.0);
        // Below about -50 dBFS the spectrum is microphone noise, not voice.
        let voiced = raw_level > 0.05;
        let raw_brightness = if voiced {
            spectral_centroid(&analysis)
                .map(normalize_brightness)
                .unwrap_or(0.0)
        } else {
            0.0
        };
        let raw_pitch = if voiced {
            estimate_pitch(&analysis).unwrap_or(0.0)
        } else {
            0.0
        };
        self.level = follow(self.level, raw_level, 0.6, 0.35);
        self.brightness = follow(self.brightness, raw_brightness, 0.5, 0.35);
        self.pitch = follow(self.pitch, raw_pitch, 0.55, 0.35);
        Some(VoiceTone {
            level: self.level,
            brightness: self.brightness,
            pitch: self.pitch,
        })
    }
}

fn follow(current: f32, target: f32, attack: f32, release: f32) -> f32 {
    let rate = if target > current { attack } else { release };
    current + (target - current) * rate
}

/// Resamples the recent window to the fixed analysis rate by linear interpolation;
/// pitch and brightness only need a stable spectral envelope, not sample-exact audio.
fn resample_window(samples: &[f32], out: &mut [f32; ANALYSIS_SAMPLES]) {
    let Some(last) = samples.len().checked_sub(1) else {
        out.fill(0.0);
        return;
    };
    if last == 0 {
        out.fill(samples[0]);
        return;
    }
    let step = last as f32 / (ANALYSIS_SAMPLES - 1) as f32;
    for (index, value) in out.iter_mut().enumerate() {
        let position = index as f32 * step;
        let low = position.floor() as usize;
        let high = (low + 1).min(last);
        let fraction = position - low as f32;
        *value = samples[low] + (samples[high] - samples[low]) * fraction;
    }
}

/// Maps a spectral centroid to 0..1 on a log scale between 250 Hz and 3.5 kHz.
fn normalize_brightness(centroid: f32) -> f32 {
    if centroid <= 0.0 {
        return 0.0;
    }
    ((centroid / 250.0).log2() / (3500.0_f32 / 250.0).log2()).clamp(0.0, 1.0)
}

fn spectral_centroid(samples: &[f32; ANALYSIS_SAMPLES]) -> Option<f32> {
    let mut re = [0.0_f32; ANALYSIS_SAMPLES];
    let mut im = [0.0_f32; ANALYSIS_SAMPLES];
    for (index, sample) in samples.iter().enumerate() {
        let phase = std::f32::consts::TAU * index as f32 / (ANALYSIS_SAMPLES - 1) as f32;
        let window = 0.5 - 0.5 * phase.cos();
        re[index] = sample * window;
    }
    fft(&mut re, &mut im);
    let bin_hz = f64::from(ANALYSIS_RATE) / ANALYSIS_SAMPLES as f64;
    let mut weighted = 0.0_f64;
    let mut total = 0.0_f64;
    for (bin, (real, imaginary)) in re
        .iter()
        .zip(im.iter())
        .enumerate()
        .take(ANALYSIS_SAMPLES / 2)
        .skip(1)
    {
        let magnitude = f64::from(real * real + imaginary * imaginary).sqrt();
        weighted += magnitude * bin as f64 * bin_hz;
        total += magnitude;
    }
    (total > 1e-9).then(|| (weighted / total) as f32)
}

/// Estimates voiced pitch from the strongest normalized autocorrelation lag
/// between 70 Hz and 500 Hz, normalized on a log scale. Unvoiced or noisy
/// windows return `None` so the feature falls back to rest instead of jittering.
fn estimate_pitch(samples: &[f32; ANALYSIS_SAMPLES]) -> Option<f32> {
    const MIN_LAG: usize = (ANALYSIS_RATE / 500.0) as usize;
    const MAX_LAG: usize = (ANALYSIS_RATE / 70.0) as usize;
    let energy: f32 = samples.iter().map(|sample| sample * sample).sum();
    if energy <= 1e-6 {
        return None;
    }
    let mut best_lag = 0;
    let mut best = 0.0_f32;
    for lag in MIN_LAG..=MAX_LAG {
        let right = &samples[lag..];
        let dot: f32 = samples[..ANALYSIS_SAMPLES - lag]
            .iter()
            .zip(right)
            .map(|(left, right)| left * right)
            .sum();
        let normalized = dot / energy;
        if normalized > best {
            best = normalized;
            best_lag = lag;
        }
    }
    if best_lag == 0 || best < 0.35 {
        return None;
    }
    let frequency = ANALYSIS_RATE / best_lag as f32;
    Some(((frequency / 70.0).log2() / (500.0_f32 / 70.0).log2()).clamp(0.0, 1.0))
}

/// In-place radix-2 FFT; the caller always passes the fixed power-of-two
/// analysis size, so the bit-reversal and twiddle loops stay within bounds.
fn fft(re: &mut [f32], im: &mut [f32]) {
    let n = re.len();
    let mut swapped = 0;
    for index in 1..n {
        let mut bit = n >> 1;
        while swapped & bit != 0 {
            swapped ^= bit;
            bit >>= 1;
        }
        swapped ^= bit;
        if index < swapped {
            re.swap(index, swapped);
            im.swap(index, swapped);
        }
    }
    let mut len = 2;
    while len <= n {
        let angle = -std::f32::consts::TAU / len as f32;
        let (twiddle_re, twiddle_im) = (angle.cos(), angle.sin());
        for start in (0..n).step_by(len) {
            let (mut w_re, mut w_im) = (1.0_f32, 0.0_f32);
            for offset in 0..len / 2 {
                let (left_re, left_im) = (re[start + offset], im[start + offset]);
                let (right_re, right_im) =
                    (re[start + offset + len / 2], im[start + offset + len / 2]);
                let product_re = right_re * w_re - right_im * w_im;
                let product_im = right_re * w_im + right_im * w_re;
                re[start + offset] = left_re + product_re;
                im[start + offset] = left_im + product_im;
                re[start + offset + len / 2] = left_re - product_re;
                im[start + offset + len / 2] = left_im - product_im;
                let next_re = w_re * twiddle_re - w_im * twiddle_im;
                w_im = w_re * twiddle_im + w_im * twiddle_re;
                w_re = next_re;
            }
        }
        len <<= 1;
    }
}

fn capture(
    setup: &mut CaptureSetup<'_>,
    cached: &mut Option<(i32, speech::Ear)>,
    events: &Events,
    control: &mpsc::Receiver<Control>,
    cancel: &CancellationToken,
) -> Result<(), CaptureError> {
    struct Enrollment {
        total: u8,
        embeddings: Vec<Vec<f32>>,
    }

    let models = setup.models;
    let keywords = setup.keywords;
    let warning = setup.warning;
    let options = &mut *setup.options;
    let device = cpal::default_host()
        .default_input_device()
        .ok_or_else(|| cpal::Error::new(ErrorKind::DeviceNotAvailable))?;
    let config = device.default_input_config()?;
    let rate = i32::try_from(config.sample_rate()).map_err(|error| {
        cpal::Error::with_message(ErrorKind::UnsupportedConfig, error.to_string())
    })?;
    let (_, ear) = match cached {
        Some(loaded) if loaded.0 == rate => loaded,
        cached => {
            *cached = None;
            cached.insert((
                rate,
                speech::Ear::new(models, keywords, rate, options.wake_sensitivity)
                    .map_err(CaptureError::Model)?,
            ))
        }
    };
    ear.stop();
    if cancel.is_cancelled() {
        return Ok(());
    }
    let (samples, receiver) = mpsc::sync_channel(128);
    let (errors, failures) = mpsc::sync_channel(1);
    let stream = match config.sample_format() {
        SampleFormat::F32 => input::<f32>(&device, &config.into(), samples, errors),
        SampleFormat::I16 => input::<i16>(&device, &config.into(), samples, errors),
        SampleFormat::U16 => input::<u16>(&device, &config.into(), samples, errors),
        SampleFormat::I32 => input::<i32>(&device, &config.into(), samples, errors),
        SampleFormat::U32 => input::<u32>(&device, &config.into(), samples, errors),
        SampleFormat::F64 => input::<f64>(&device, &config.into(), samples, errors),
        _ => Err(cpal::Error::with_message(
            ErrorKind::UnsupportedConfig,
            "Unsupported microphone sample format",
        )),
    }?;
    stream.play()?;
    let mut ready = false;
    let mut features = ToneTracker::new(rate as f32);
    let mut generation = events.generation.load(Ordering::Acquire);
    let mut enrollment: Option<Enrollment> = None;
    while !cancel.is_cancelled() {
        ear.tick();
        if let Ok(error) = failures.try_recv() {
            return Err(error.into());
        }
        while let Ok(command) = control.try_recv() {
            while receiver.try_recv().is_ok() {}
            match command {
                Control::Listen(duration, next)
                    if next == events.generation.load(Ordering::Acquire) =>
                {
                    generation = next;
                    if enrollment.take().is_some() {
                        events.send(Event::VoiceprintCancelled);
                    }
                    ear.follow_up(duration);
                }
                Control::Stop(next) if next == events.generation.load(Ordering::Acquire) => {
                    generation = next;
                    if enrollment.take().is_some() {
                        events.send(Event::VoiceprintCancelled);
                    }
                    ear.stop();
                }
                Control::Listen(_, _) | Control::Stop(_) => {}
                Control::Enroll(total) => {
                    if !(1..=8).contains(&total) {
                        events.send(Event::VoiceprintFailed(
                            "The voiceprint sample count is invalid".into(),
                        ));
                    } else {
                        enrollment = Some(Enrollment {
                            total,
                            embeddings: Vec::new(),
                        });
                        while receiver.try_recv().is_ok() {}
                        ear.start_enrollment(ENROLL_WAIT);
                        events.send(Event::VoiceprintProgress {
                            accepted: 0,
                            total,
                            message: None,
                        });
                    }
                }
                Control::CancelEnrollment => {
                    enrollment = None;
                    ear.stop();
                    events.send(Event::VoiceprintCancelled);
                }
            }
        }
        let chunk = match receiver.recv_timeout(POLL_INTERVAL) {
            Ok(chunk) => chunk,
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                return Err(failures
                    .try_recv()
                    .unwrap_or_else(|_| {
                        cpal::Error::with_message(
                            ErrorKind::StreamInvalidated,
                            "Microphone stream stopped",
                        )
                    })
                    .into());
            }
        };
        if let Ok(error) = failures.try_recv() {
            return Err(error.into());
        }
        if chunk.is_empty() {
            continue;
        }
        if !ready {
            ready = true;
            events.send(Event::Ready);
            if !warning.is_empty() {
                events.send(Event::Warning(warning.to_owned()));
            }
            log::info!("LingoSoul microphone capture is ready at {rate} Hz");
        }
        if events.generation.load(Ordering::Acquire) != generation {
            continue;
        }
        let event = ear.feed(&chunk);
        if ear.is_listening() {
            if let Some(tone) = features.push(&chunk) {
                events.send_at(generation, Event::Level(tone));
            }
        } else {
            features.reset();
        }
        match event {
            Some(speech::Event::Wake) => {
                events.send_at(generation, Event::Wake);
            }
            Some(speech::Event::Enrollment(samples)) => {
                let Some(session) = enrollment.as_mut() else {
                    continue;
                };
                let total = session.total;
                let Some(samples) = samples else {
                    events.send(Event::VoiceprintProgress {
                        accepted: session.embeddings.len() as u8,
                        total,
                        message: Some("voiceprint_silence"),
                    });
                    ear.start_enrollment(ENROLL_WAIT);
                    continue;
                };
                let embedding = match ear.embedding(&samples) {
                    Ok(Some(embedding)) => embedding,
                    Ok(None) => {
                        events.send(Event::VoiceprintProgress {
                            accepted: session.embeddings.len() as u8,
                            total,
                            message: Some("voiceprint_too_short"),
                        });
                        ear.start_enrollment(ENROLL_WAIT);
                        continue;
                    }
                    Err(error) => return Err(CaptureError::Model(error)),
                };
                if !VoiceProfile::consistent(&session.embeddings, &embedding) {
                    events.send(Event::VoiceprintProgress {
                        accepted: session.embeddings.len() as u8,
                        total,
                        message: Some("voiceprint_unclear"),
                    });
                    ear.start_enrollment(ENROLL_WAIT);
                    continue;
                }
                let mut embedding = embedding;
                if voiceprint::normalize(&mut embedding).is_none() {
                    events.send(Event::VoiceprintProgress {
                        accepted: session.embeddings.len() as u8,
                        total,
                        message: Some("voiceprint_unclear"),
                    });
                    ear.start_enrollment(ENROLL_WAIT);
                    continue;
                }
                session.embeddings.push(embedding);
                let accepted = session.embeddings.len() as u8;
                if accepted < total {
                    events.send(Event::VoiceprintProgress {
                        accepted,
                        total,
                        message: None,
                    });
                    ear.start_enrollment(ENROLL_WAIT);
                    continue;
                }
                let profile = VoiceProfile::new(
                    voiceprint::MODEL_FILE,
                    std::mem::take(&mut session.embeddings),
                );
                let total = session.total;
                enrollment = None;
                match profile {
                    Ok(profile) => {
                        events.send(Event::VoiceprintProgress {
                            accepted: total,
                            total,
                            message: None,
                        });
                        if let Err(error) = profile.save(&options.profile_path) {
                            events.send(Event::VoiceprintFailed(error));
                        } else {
                            options.profile = Some(Arc::new(profile));
                            events.send(Event::VoiceprintComplete);
                        }
                    }
                    Err(error) => {
                        events.send(Event::VoiceprintFailed(error));
                    }
                }
            }
            Some(speech::Event::Utterance(Some(samples))) => {
                if options.enforce
                    && let Some(profile) = options.profile.clone()
                {
                    let verification = ear.verification_samples().unwrap_or(&samples).to_vec();
                    let embedding = match ear.embedding(&verification) {
                        Ok(embedding) => embedding,
                        Err(error) => return Err(CaptureError::Model(error)),
                    };
                    let score = embedding
                        .as_ref()
                        .and_then(|embedding| profile.similarity(embedding));
                    if score.is_none_or(|score| score < options.threshold) {
                        events.send_at(generation, Event::VoiceRejected(score));
                        while receiver.try_recv().is_ok() {}
                        continue;
                    }
                    if let Some(embedding) = embedding
                        && let Some(adapted) = profile.adapt(&embedding, options.threshold)
                        && adapted != *profile
                    {
                        match adapted.save(&options.profile_path) {
                            Ok(()) => {
                                log::info!(
                                    "LingoSoul voiceprint adapted to a new voice variation ({} samples)",
                                    adapted.embeddings.len()
                                );
                                events.send(Event::VoiceprintAdapted(adapted.embeddings.len()));
                                options.profile = Some(Arc::new(adapted));
                            }
                            Err(error) => {
                                log::warn!("LingoSoul cannot save the adapted voiceprint: {error}")
                            }
                        }
                    }
                }
                events.send_at(generation, Event::Transcribing);
                let text = match ear.transcribe(&samples) {
                    Ok(text) => text,
                    Err(error) => return Err(CaptureError::Model(error)),
                };
                if cancel.is_cancelled() {
                    break;
                }
                events.send_at(generation, Event::Text(text));
                while receiver.try_recv().is_ok() {}
            }
            Some(speech::Event::Utterance(None)) => {
                events.send_at(generation, Event::Silence);
            }
            None => {}
        }
    }
    drop(stream);
    Ok(())
}

fn input<T>(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    samples: mpsc::SyncSender<Vec<f32>>,
    errors: mpsc::SyncSender<cpal::Error>,
) -> Result<cpal::Stream, cpal::Error>
where
    T: Sample + SizedSample,
    f32: FromSample<T>,
{
    let channels = usize::from(config.channels);
    if channels == 0 {
        return Err(cpal::Error::with_message(
            ErrorKind::UnsupportedConfig,
            "The microphone has no input channels",
        ));
    }
    let mut xrun_reported = false;
    device.build_input_stream(
        *config,
        move |data: &[T], _| {
            let mono = data
                .chunks_exact(channels)
                .map(|frame| {
                    frame
                        .iter()
                        .map(|sample| sample.to_sample::<f32>())
                        .sum::<f32>()
                        / channels as f32
                })
                .collect();
            let _ = samples.try_send(mono);
        },
        move |error| match error.kind() {
            ErrorKind::Xrun => {
                if !xrun_reported {
                    log::warn!(
                        "LingoSoul microphone buffer underrun or overrun; continuing capture"
                    );
                    xrun_reported = true;
                }
            }
            ErrorKind::DeviceChanged | ErrorKind::RealtimeDenied => {
                log::warn!("LingoSoul microphone notice; continuing capture: {error}");
            }
            _ => {
                let _ = errors.try_send(error);
            }
        },
        None,
    )
}
