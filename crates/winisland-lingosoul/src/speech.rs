// Modified by MOSS-dev-code, 2026-12;
//! Offline speech front end: 16 kHz resampling, wake word spotting, silero VAD
//! end-pointing and SenseVoice recognition of the captured utterance.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use sherpa_onnx::{
    KeywordSpotter, KeywordSpotterConfig, LinearResampler, OfflineRecognizer,
    OfflineRecognizerConfig, OnlineStream, SpeakerEmbeddingExtractor,
    SpeakerEmbeddingExtractorConfig, VadModelConfig, VoiceActivityDetector,
};

use crate::voiceprint;

pub const SAMPLE_RATE: i32 = 16_000;
pub const KWS_DIR: &str = "sherpa-onnx-kws-zipformer-zh-en-3M-2025-12-20";
pub const ASR_DIR: &str = "sherpa-onnx-sense-voice-zh-en-ja-ko-yue-int8-2025-09-09";
pub const VAD_MODEL: &str = "silero_vad.onnx";

/// Waiting this long for the first word after the wake word cancels the request.
const START_TIMEOUT: Duration = Duration::from_secs(4);
/// After speech was heard, listening ends once the shared VAD has been silent
/// for this long. Every spoken-input entry (wake follow-up, microphone button,
/// reply follow-up and voiceprint enrollment) listens through `Ear::feed`, so
/// they all share this endpoint. The waits passed to `follow_up` and
/// `start_enrollment` still bound how long an idle session waits for the first
/// word.
const ENDPOINT_SILENCE: f32 = 1.5;
const MAX_UTTERANCE: Duration = Duration::from_secs(15);
/// A speech segment that never ends still releases the keyword spotter after
/// this long, matching the VAD's own maximum speech duration.
const MAX_PROBE: Duration = MAX_UTTERANCE;
/// The recognition and voiceprint models are released after this much idle time.
const MODEL_IDLE_TIMEOUT: Duration = Duration::from_secs(120);
const PRE_ROLL_SAMPLES: usize = SAMPLE_RATE as usize * 2;

/// A model being loaded on a helper thread so the delay overlaps with the
/// utterance instead of stalling the microphone loop.
type Loader<T> = (Receiver<Result<T, String>>, JoinHandle<()>);

fn spawn_loader<T: Send + 'static>(
    name: &str,
    load: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Option<Loader<T>> {
    let (sender, receiver) = mpsc::channel();
    match std::thread::Builder::new()
        .name(name.into())
        .spawn(move || {
            // The worker may already have shut down; then nobody needs the result.
            let _ = sender.send(load());
        }) {
        Ok(handle) => Some((receiver, handle)),
        Err(error) => {
            log::warn!("Cannot start the {name} model loader: {error}");
            None
        }
    }
}

fn poll_loader<T: Send + 'static>(
    loader: &mut Option<Loader<T>>,
    model: &mut Option<T>,
    error: &mut Option<String>,
    used: &mut Option<Instant>,
    model_error: &str,
) {
    let Some((receiver, handle)) = loader.take() else {
        return;
    };
    match receiver.try_recv() {
        Ok(Ok(value)) => {
            if handle.join().is_err() {
                log::warn!("A speech model loader thread panicked");
            }
            *model = Some(value);
            *used = Some(Instant::now());
        }
        Ok(Err(message)) => {
            if handle.join().is_err() {
                log::warn!("A speech model loader thread panicked");
            }
            *error = Some(message);
        }
        Err(TryRecvError::Empty) => *loader = Some((receiver, handle)),
        Err(TryRecvError::Disconnected) => {
            if handle.join().is_err() {
                log::warn!("A speech model loader thread panicked");
            }
            *error = Some(model_error.to_owned());
        }
    }
}

fn wait_loader<T: Send + 'static>(
    loader: &mut Option<Loader<T>>,
    model: &mut Option<T>,
    error: &mut Option<String>,
    used: &mut Option<Instant>,
    model_error: &str,
) {
    let Some((receiver, handle)) = loader.take() else {
        return;
    };
    match receiver.recv() {
        Ok(Ok(value)) => {
            if handle.join().is_err() {
                log::warn!("A speech model loader thread panicked");
            }
            *model = Some(value);
            *used = Some(Instant::now());
        }
        Ok(Err(message)) => {
            if handle.join().is_err() {
                log::warn!("A speech model loader thread panicked");
            }
            *error = Some(message);
        }
        Err(_) => {
            if handle.join().is_err() {
                log::warn!("A speech model loader thread panicked");
            }
            *error = Some(model_error.to_owned());
        }
    }
}

fn join_loader<T: Send + 'static>(loader: &mut Option<Loader<T>>) {
    if let Some((_, handle)) = loader.take()
        && handle.join().is_err()
    {
        log::warn!("A speech model loader thread panicked");
    }
}

fn path(dir: &Path, name: &str) -> Option<String> {
    Some(dir.join(name).to_string_lossy().into_owned())
}

fn spotter(models: &Path, keywords: &str, sensitivity: u8) -> Result<KeywordSpotter, String> {
    let dir = models.join(KWS_DIR);
    let mut config = KeywordSpotterConfig::default();
    let m = &mut config.model_config;
    m.transducer.encoder = path(&dir, "encoder-epoch-13-avg-2-chunk-16-left-64.int8.onnx");
    m.transducer.decoder = path(&dir, "decoder-epoch-13-avg-2-chunk-16-left-64.onnx");
    m.transducer.joiner = path(&dir, "joiner-epoch-13-avg-2-chunk-16-left-64.int8.onnx");
    m.tokens = path(&dir, "tokens.txt");
    m.num_threads = 1;
    m.provider = Some("cpu".into());
    config.keywords_buf = Some(keywords.to_owned());
    let sensitivity = f32::from(sensitivity.min(100)) / 100.0;
    config.keywords_threshold = 0.40 - 0.35 * sensitivity;
    config.keywords_score = 0.70 + 1.80 * sensitivity;
    KeywordSpotter::create(&config).ok_or_else(|| "Cannot load the wake-word model".into())
}

fn speaker(models: &Path) -> Option<SpeakerEmbeddingExtractor> {
    let config = SpeakerEmbeddingExtractorConfig {
        model: Some(
            models
                .join(voiceprint::MODEL_FILE)
                .to_string_lossy()
                .into_owned(),
        ),
        num_threads: 1,
        provider: Some("cpu".into()),
        ..Default::default()
    };
    SpeakerEmbeddingExtractor::create(&config)
}

fn recognizer(models: &Path) -> Result<OfflineRecognizer, String> {
    let dir = models.join(ASR_DIR);
    let mut config = OfflineRecognizerConfig::default();
    config.model_config.sense_voice.model = path(&dir, "model.int8.onnx");
    config.model_config.sense_voice.language = Some("auto".into());
    config.model_config.sense_voice.use_itn = true;
    config.model_config.tokens = path(&dir, "tokens.txt");
    config.model_config.num_threads = 2;
    config.model_config.provider = Some("cpu".into());
    OfflineRecognizer::create(&config)
        .ok_or_else(|| "Cannot load the speech-recognition model".into())
}

fn vad(models: &Path) -> Result<VoiceActivityDetector, String> {
    let mut config = VadModelConfig::default();
    config.silero_vad.model = path(models, VAD_MODEL);
    config.silero_vad.threshold = 0.5;
    config.silero_vad.min_silence_duration = ENDPOINT_SILENCE;
    config.silero_vad.min_speech_duration = 0.2;
    config.silero_vad.max_speech_duration = MAX_UTTERANCE.as_secs_f32();
    config.silero_vad.window_size = 512;
    config.sample_rate = SAMPLE_RATE;
    config.num_threads = 1;
    config.provider = Some("cpu".into());
    VoiceActivityDetector::create(&config, 30.0)
        .ok_or_else(|| "Cannot load the voice-activity model".into())
}

fn rms(samples: &[f32]) -> f32 {
    (samples.iter().map(|sample| sample * sample).sum::<f32>() / samples.len() as f32).sqrt()
}

/// Prepares a 16 kHz utterance for recognition. The VAD's normal endpoint
/// already ends at the last speech window; this additionally drops trailing
/// dead air when listening stops by flush or a time limit, keeping 150 ms
/// after the last active 20 ms frame so quiet word endings survive. It then
/// moves the recording towards a fixed speech level and caps the peak for
/// headroom, which keeps quiet or hot microphones closer to the range the
/// recognizer was trained on. Voiceprint enrollment and verification keep the
/// raw audio.
fn conditioned_for_recognition(samples: &[f32]) -> Vec<f32> {
    const FRAME: usize = SAMPLE_RATE as usize / 50;
    const MARGIN: usize = SAMPLE_RATE as usize * 150 / 1000;
    // Frames below this fraction of the loudest frame are dead air, not speech.
    const ACTIVE_RATIO: f32 = 0.01;
    // -20 dBFS RMS. The gain limit keeps quiet microphones from being boosted
    // so far that their noise floor becomes prominent; the peak ceiling keeps
    // the output below full scale.
    const TARGET_RMS: f32 = 0.1;
    const PEAK_CEILING: f32 = 0.95;
    const MAX_GAIN: f32 = 4.0;

    if samples.is_empty() {
        return Vec::new();
    }
    let frames = samples.as_chunks::<FRAME>().0;
    let loudest = frames
        .iter()
        .map(|frame| rms(frame))
        .fold(0.0_f32, f32::max);
    let threshold = loudest * ACTIVE_RATIO;
    let end = frames
        .iter()
        .enumerate()
        .rev()
        .find_map(|(index, frame)| {
            (threshold > 0.0 && rms(frame) > threshold).then_some((index + 1) * FRAME + MARGIN)
        })
        .map_or(samples.len(), |end| end.min(samples.len()));
    let trimmed = &samples[..end];
    let level = rms(trimmed);
    let peak = trimmed
        .iter()
        .fold(0.0_f32, |peak, sample| peak.max(sample.abs()));
    if level <= 0.0 || peak <= 0.0 {
        return trimmed.to_vec();
    }
    let gain = (TARGET_RMS / level).min(PEAK_CEILING / peak).min(MAX_GAIN);
    if (gain - 1.0).abs() < 0.01 {
        trimmed.to_vec()
    } else {
        trimmed.iter().map(|sample| sample * gain).collect()
    }
}

pub enum Event {
    Wake,
    /// Listening is over; `None` means nobody spoke.
    Utterance(Option<Vec<f32>>),
    /// One enrollment recording ended; the voice worker stores the embedding.
    Enrollment(Option<Vec<f32>>),
}

#[derive(Clone, Copy)]
enum Phase {
    Idle,
    /// The VAD heard speech; the keyword spotter is running on that speech.
    Probing {
        since: Instant,
    },
    Listening {
        since: Instant,
        heard: bool,
        wait: Duration,
    },
}

pub struct Ear {
    models: PathBuf,
    resampler: Option<LinearResampler>,
    kws: Option<(KeywordSpotter, OnlineStream)>,
    vad: VoiceActivityDetector,
    asr: Option<OfflineRecognizer>,
    asr_used: Option<Instant>,
    asr_error: Option<String>,
    asr_loader: Option<Loader<OfflineRecognizer>>,
    speaker: Option<SpeakerEmbeddingExtractor>,
    speaker_used: Option<Instant>,
    speaker_error: Option<String>,
    speaker_loader: Option<Loader<SpeakerEmbeddingExtractor>>,
    phase: Phase,
    speech: Vec<f32>,
    enrolling: bool,
    pre_roll: VecDeque<f32>,
    verification_prefix: Vec<f32>,
    verification_audio: Vec<f32>,
}

impl Ear {
    pub fn new(
        models: &Path,
        keywords: &str,
        input_rate: i32,
        wake_sensitivity: u8,
    ) -> Result<Self, String> {
        if input_rate <= 0 {
            return Err("Invalid microphone sample rate".into());
        }
        let kws = if keywords.trim().is_empty() {
            None
        } else {
            let kws = spotter(models, keywords, wake_sensitivity)?;
            let stream = kws.create_stream();
            Some((kws, stream))
        };
        let resampler = if input_rate == SAMPLE_RATE {
            None
        } else {
            Some(
                LinearResampler::create(input_rate, SAMPLE_RATE)
                    .ok_or("Cannot initialize the audio resampler")?,
            )
        };
        Ok(Self {
            models: models.to_owned(),
            resampler,
            kws,
            vad: vad(models)?,
            asr: None,
            asr_used: None,
            asr_error: None,
            asr_loader: None,
            speaker: None,
            speaker_used: None,
            speaker_error: None,
            speaker_loader: None,
            phase: Phase::Idle,
            speech: Vec::new(),
            enrolling: false,
            pre_roll: VecDeque::with_capacity(PRE_ROLL_SAMPLES),
            verification_prefix: Vec::new(),
            verification_audio: Vec::new(),
        })
    }

    pub fn is_listening(&self) -> bool {
        matches!(self.phase, Phase::Listening { .. })
    }

    /// Keeps listening without a wake word, for a follow-up question; gives up
    /// after `wait` of silence.
    pub fn follow_up(&mut self, wait: Duration) {
        if let Some((kws, stream)) = &self.kws {
            kws.reset(stream);
        }
        self.vad.reset();
        self.speech.clear();
        self.enrolling = false;
        self.verification_prefix.clear();
        self.verification_audio.clear();
        self.pre_roll.clear();
        self.phase = Phase::Listening {
            since: Instant::now(),
            heard: false,
            wait,
        };
        self.prefetch_models();
    }

    /// Starts collecting one utterance for voiceprint enrollment.
    pub fn start_enrollment(&mut self, wait: Duration) {
        if let Some((kws, stream)) = &self.kws {
            kws.reset(stream);
        }
        self.vad.reset();
        self.speech.clear();
        self.enrolling = true;
        self.verification_prefix.clear();
        self.verification_audio.clear();
        self.pre_roll.clear();
        self.phase = Phase::Listening {
            since: Instant::now(),
            heard: false,
            wait,
        };
        self.prefetch_speaker();
    }

    /// Stops listening and waits for the wake word again.
    pub fn stop(&mut self) {
        self.vad.reset();
        self.speech.clear();
        self.enrolling = false;
        self.verification_prefix.clear();
        self.verification_audio.clear();
        self.pre_roll.clear();
        self.phase = Phase::Idle;
        if let Some((kws, stream)) = &self.kws {
            kws.reset(stream);
        }
    }

    /// Feeds microphone samples at the input rate; returns at most one event.
    pub fn feed(&mut self, samples: &[f32]) -> Option<Event> {
        let resampled;
        let samples = match &self.resampler {
            Some(r) => {
                resampled = r.resample(samples, false);
                &resampled[..]
            }
            None => samples,
        };
        match self.phase {
            Phase::Idle => self.idle(samples),
            Phase::Probing { since } => self.probe(samples, since),
            Phase::Listening { since, heard, wait } => {
                self.vad.accept_waveform(samples);
                let heard = heard || self.vad.detected();
                while let Some(segment) = self.vad.front() {
                    self.speech.extend_from_slice(segment.samples());
                    self.vad.pop();
                }
                let speaking = self.vad.detected();
                // The VAD stays "speaking" through its trailing-silence window,
                // so speech is only finished after ENDPOINT_SILENCE of detected
                // silence.
                let done = (heard && !speaking && !self.speech.is_empty())
                    || (!heard && since.elapsed() > wait)
                    || since.elapsed() > wait + MAX_UTTERANCE;
                if !done {
                    self.phase = Phase::Listening { since, heard, wait };
                    return None;
                }
                self.vad.flush();
                while let Some(segment) = self.vad.front() {
                    self.speech.extend_from_slice(segment.samples());
                    self.vad.pop();
                }
                self.vad.reset();
                self.pre_roll.clear();
                self.phase = Phase::Idle;
                let enrolling = std::mem::take(&mut self.enrolling);
                if let Some((kws, stream)) = &self.kws {
                    kws.reset(stream);
                }
                let speech = std::mem::take(&mut self.speech);
                let mut verification = if enrolling {
                    Vec::new()
                } else {
                    std::mem::take(&mut self.verification_prefix)
                };
                if !enrolling {
                    verification.extend_from_slice(&speech);
                }
                self.verification_audio = verification;
                let samples = (!speech.is_empty()).then_some(speech);
                if enrolling {
                    Some(Event::Enrollment(samples))
                } else {
                    Some(Event::Utterance(samples))
                }
            }
        }
    }

    /// Idle: the VAD listens to all background audio and the keyword spotter
    /// only starts once speech is present, replaying the pre-roll so the start
    /// of the wake word is not cut off.
    fn idle(&mut self, samples: &[f32]) -> Option<Event> {
        self.kws.as_ref()?;
        self.push_pre_roll(samples);
        self.vad.accept_waveform(samples);
        self.drain_segments();
        if !self.vad.detected() {
            return None;
        }
        let pre_roll: Vec<f32> = self.pre_roll.iter().copied().collect();
        if let Some((kws, stream)) = self.kws.as_ref() {
            kws.reset(stream);
            stream.accept_waveform(SAMPLE_RATE, &pre_roll);
        }
        self.phase = Phase::Probing {
            since: Instant::now(),
        };
        self.decode_wake()
    }

    /// Probing: speech is ongoing, so keep feeding it to the keyword spotter
    /// until it matches or the VAD no longer hears speech.
    fn probe(&mut self, samples: &[f32], since: Instant) -> Option<Event> {
        self.push_pre_roll(samples);
        self.vad.accept_waveform(samples);
        self.drain_segments();
        if let Some(event) = self.spot(samples) {
            return Some(event);
        }
        if !self.vad.detected() || since.elapsed() >= MAX_PROBE {
            self.end_probe();
        }
        None
    }

    fn spot(&mut self, samples: &[f32]) -> Option<Event> {
        if let Some((_, stream)) = self.kws.as_ref() {
            stream.accept_waveform(SAMPLE_RATE, samples);
        }
        self.decode_wake()
    }

    /// Decodes the keyword stream and switches to Listening on a hit, keeping
    /// the pre-roll as the verification prefix exactly as before.
    fn decode_wake(&mut self) -> Option<Event> {
        let (kws, stream) = self.kws.as_ref()?;
        while kws.is_ready(stream) {
            kws.decode(stream);
            let hit = kws
                .get_result(stream)
                .is_some_and(|result| !result.keyword.is_empty());
            if !hit {
                continue;
            }
            kws.reset(stream);
            self.vad.reset();
            self.speech.clear();
            self.enrolling = false;
            self.verification_prefix = self.pre_roll.iter().copied().collect();
            self.pre_roll.clear();
            self.verification_audio.clear();
            self.phase = Phase::Listening {
                since: Instant::now(),
                heard: false,
                wait: START_TIMEOUT,
            };
            self.prefetch_models();
            return Some(Event::Wake);
        }
        None
    }

    /// Clears the gate after a speech segment without a wake word so the next
    /// utterance starts from a clean VAD and keyword stream.
    fn end_probe(&mut self) {
        if let Some((kws, stream)) = &self.kws {
            kws.reset(stream);
        }
        self.vad.reset();
        self.pre_roll.clear();
        self.phase = Phase::Idle;
    }

    fn push_pre_roll(&mut self, samples: &[f32]) {
        self.pre_roll.extend(samples);
        while self.pre_roll.len() > PRE_ROLL_SAMPLES {
            self.pre_roll.pop_front();
        }
    }

    /// Idle and probing only need to know whether speech is present; completed
    /// segments are collected again while listening.
    fn drain_segments(&self) {
        while self.vad.front().is_some() {
            self.vad.pop();
        }
    }

    /// Releases the recognition and voiceprint models after they have been
    /// idle for a while; the VAD and keyword models stay resident so a wake
    /// word is still recognized immediately.
    pub fn tick(&mut self) {
        self.poll_loaders();
        let now = Instant::now();
        if self
            .asr_used
            .is_some_and(|used| now.duration_since(used) >= MODEL_IDLE_TIMEOUT)
        {
            self.asr = None;
            self.asr_used = None;
            log::debug!("LingoSoul speech-recognition model released while idle");
        }
        if self
            .speaker_used
            .is_some_and(|used| now.duration_since(used) >= MODEL_IDLE_TIMEOUT)
        {
            self.speaker = None;
            self.speaker_used = None;
            log::debug!("LingoSoul voiceprint model released while idle");
        }
    }

    /// Starts loading the recognition and voiceprint models while the user is
    /// still speaking, so the first command after a wake does not wait for them
    /// to load from disk. Loading happens on helper threads and the result is
    /// collected by `tick` or awaited by the first use.
    fn prefetch_models(&mut self) {
        self.prefetch_asr();
        self.prefetch_speaker();
    }

    fn prefetch_asr(&mut self) {
        if self.asr.is_some() || self.asr_loader.is_some() || self.asr_error.is_some() {
            return;
        }
        let models = self.models.clone();
        self.asr_loader = spawn_loader("lingosoul-asr-load", move || recognizer(&models));
    }

    fn prefetch_speaker(&mut self) {
        if self.speaker.is_some() || self.speaker_loader.is_some() || self.speaker_error.is_some() {
            return;
        }
        let models = self.models.clone();
        self.speaker_loader = spawn_loader("lingosoul-speaker-load", move || {
            speaker(&models).ok_or_else(|| "Cannot load the voiceprint model".to_owned())
        });
    }

    fn poll_loaders(&mut self) {
        poll_loader(
            &mut self.asr_loader,
            &mut self.asr,
            &mut self.asr_error,
            &mut self.asr_used,
            "Cannot load the speech-recognition model",
        );
        poll_loader(
            &mut self.speaker_loader,
            &mut self.speaker,
            &mut self.speaker_error,
            &mut self.speaker_used,
            "Cannot load the voiceprint model",
        );
    }

    fn asr_model(&mut self) -> Result<&OfflineRecognizer, String> {
        self.poll_loaders();
        wait_loader(
            &mut self.asr_loader,
            &mut self.asr,
            &mut self.asr_error,
            &mut self.asr_used,
            "Cannot load the speech-recognition model",
        );
        if self.asr.is_none() {
            if let Some(error) = self.asr_error.take() {
                return Err(error);
            }
            self.asr = Some(recognizer(&self.models)?);
        }
        self.asr_used = Some(Instant::now());
        self.asr
            .as_ref()
            .ok_or_else(|| "Cannot load the speech-recognition model".into())
    }

    fn speaker_model(&mut self) -> Result<&SpeakerEmbeddingExtractor, String> {
        self.poll_loaders();
        wait_loader(
            &mut self.speaker_loader,
            &mut self.speaker,
            &mut self.speaker_error,
            &mut self.speaker_used,
            "Cannot load the voiceprint model",
        );
        if self.speaker.is_none() {
            if let Some(error) = self.speaker_error.take() {
                return Err(error);
            }
            self.speaker = Some(
                speaker(&self.models)
                    .ok_or_else(|| "Cannot load the voiceprint model".to_owned())?,
            );
        }
        self.speaker_used = Some(Instant::now());
        self.speaker
            .as_ref()
            .ok_or_else(|| "Cannot load the voiceprint model".to_owned())
    }

    /// Computes a speaker embedding from 16 kHz mono speech samples, loading
    /// the voiceprint model on first use. A model failure is returned to the
    /// caller so it can be reported.
    pub fn embedding(&mut self, samples: &[f32]) -> Result<Option<Vec<f32>>, String> {
        if samples.len() < SAMPLE_RATE as usize * 2 / 5 {
            return Ok(None);
        }
        let extractor = self.speaker_model()?;
        let Some(stream) = extractor.create_stream() else {
            return Ok(None);
        };
        stream.accept_waveform(SAMPLE_RATE, samples);
        stream.input_finished();
        if !extractor.is_ready(&stream) {
            return Ok(None);
        }
        Ok(extractor.compute(&stream))
    }

    /// Audio used for speaker verification. After a wake word this includes the
    /// two seconds before detection, so short commands still carry enough speech.
    pub fn verification_samples(&self) -> Option<&[f32]> {
        (!self.verification_audio.is_empty()).then_some(self.verification_audio.as_slice())
    }

    /// Transcribes 16 kHz mono speech, loading the recognition model on first
    /// use. A model failure is returned to the caller so it can be reported.
    pub fn transcribe(&mut self, samples: &[f32]) -> Result<String, String> {
        let recognizer = self.asr_model()?;
        let audio = conditioned_for_recognition(samples);
        let stream = recognizer.create_stream();
        stream.accept_waveform(SAMPLE_RATE, &audio);
        recognizer.decode(&stream);
        Ok(stream
            .get_result()
            .map(|r| r.text.trim().to_owned())
            .unwrap_or_default())
    }
}

impl Drop for Ear {
    fn drop(&mut self) {
        join_loader(&mut self.asr_loader);
        join_loader(&mut self.speaker_loader);
    }
}
