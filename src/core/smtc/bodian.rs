// Modified by MOSS-dev-code, 2026-12;
use std::cell::{Cell, RefCell};
use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use rusqlite::{Connection, OpenFlags};
use serde_json::Value;
use winisland_platform::{
    MediaCapabilities, MediaCommand, MediaContext, MediaKey, MediaSessionHandle, PlatformError,
    ThumbnailError, Timeline, TimelineDurationSource, TrackInfo,
};

pub(super) const SOURCE_APP_ID: &str = "bodian_pc.exe";

const PROCESS_NAME: &str = "bodian_pc.exe";
const SESSION_IDENTITY: u64 = 0xB0D1_0000_0000_0001;
const REFRESH_INTERVAL: Duration = Duration::from_millis(250);
const ANCHOR_BEFORE_SECS: f64 = 1.0;
const ANCHOR_AFTER_SECS: f64 = 2.0;
const MAX_COVER_BYTES: u64 = 16 * 1024 * 1024;

#[derive(Clone)]
struct BodianPaths {
    database: PathBuf,
    log: PathBuf,
}

#[derive(Clone)]
struct TrackRecord {
    key: String,
    title: String,
    artist: String,
    album: String,
    duration_ms: u64,
    cover_url: Option<String>,
    row_time: f64,
}

#[derive(Clone)]
struct Snapshot {
    track_key: String,
    title: String,
    artist: String,
    album: String,
    duration_ms: u64,
    cover_url: Option<String>,
    playing: bool,
    position_ms: u64,
    sampled_at: Instant,
}

#[derive(Clone, Copy)]
struct PlaybackEvent {
    at: f64,
    playing: bool,
}

struct PlaybackClock {
    playing: bool,
    anchor_sec: f64,
    base_ms: f64,
}

impl PlaybackClock {
    fn position_ms(&self, now_sec: f64) -> u64 {
        let elapsed = if self.playing {
            (now_sec - self.anchor_sec).max(0.0) * 1000.0
        } else {
            0.0
        };
        (self.base_ms + elapsed).max(0.0) as u64
    }

    fn apply(&mut self, at: f64, playing: bool) {
        if at + 0.0005 < self.anchor_sec {
            return;
        }
        if self.playing && !playing {
            self.base_ms = self.position_ms(at) as f64;
            self.playing = false;
            self.anchor_sec = at;
        } else if !self.playing && playing {
            self.playing = true;
            self.anchor_sec = at;
        } else if !self.playing {
            self.anchor_sec = at;
        }
    }

    fn seek(&mut self, position_ms: u64, now_sec: f64) {
        self.base_ms = position_ms as f64;
        self.anchor_sec = now_sec;
    }
}

struct BodianMonitor {
    paths: Option<BodianPaths>,
    track: Option<TrackRecord>,
    clock: PlaybackClock,
    log_offset: u64,
    log_pending: Vec<u8>,
    last_observed: Option<(String, bool)>,
    revision: u64,
    last_refresh: Option<Instant>,
}

impl BodianMonitor {
    fn new() -> Self {
        Self {
            paths: discover_paths(),
            track: None,
            clock: PlaybackClock {
                playing: false,
                anchor_sec: 0.0,
                base_ms: 0.0,
            },
            log_offset: 0,
            log_pending: Vec::new(),
            last_observed: None,
            revision: 0,
            last_refresh: None,
        }
    }

    fn refresh(
        &mut self,
        shared: &Arc<Mutex<Option<Snapshot>>>,
        pending_seek: &Arc<Mutex<Option<(String, u64)>>>,
    ) {
        let now = Instant::now();
        if self
            .last_refresh
            .is_some_and(|last| now.duration_since(last) < REFRESH_INTERVAL)
        {
            return;
        }
        self.last_refresh = Some(now);

        if !crate::platform::shell().process_running(PROCESS_NAME) {
            self.clear(shared);
            return;
        }
        let Some(paths) = self.paths.clone() else {
            self.clear(shared);
            return;
        };
        let Some(track) = read_latest_track(&paths.database) else {
            self.clear(shared);
            return;
        };

        let track_changed = self
            .track
            .as_ref()
            .is_none_or(|current| current.key != track.key);
        if track_changed {
            let _ = pending_seek.lock().take();
            let (clock, offset) = reconstruct_clock(&track, &paths.log);
            self.clock = clock;
            self.track = Some(track.clone());
            self.log_offset = offset;
            self.log_pending.clear();
        } else {
            self.follow_log(&paths.log);
        }

        let now_sec = local_now_seconds();
        if !track_changed
            && let Some((track_key, position_ms)) = pending_seek.lock().take()
            && track_key == track.key
        {
            self.clock.seek(position_ms, now_sec);
        }
        let mut position_ms = self.clock.position_ms(now_sec);
        if track.duration_ms > 0 {
            position_ms = position_ms.min(track.duration_ms);
        }
        let observed = (track.key.clone(), self.clock.playing);
        if self.last_observed.as_ref() != Some(&observed) {
            log::info!(
                "Bodian Music fallback: {} - {} ({})",
                track.title,
                track.artist,
                if self.clock.playing {
                    "playing"
                } else {
                    "paused"
                }
            );
            self.last_observed = Some(observed);
            self.revision = self.revision.wrapping_add(1);
        }
        *shared.lock() = Some(Snapshot {
            track_key: track.key,
            title: track.title,
            artist: track.artist,
            album: track.album,
            duration_ms: track.duration_ms,
            cover_url: track.cover_url,
            playing: self.clock.playing,
            position_ms,
            sampled_at: Instant::now(),
        });
    }

    fn clear(&mut self, shared: &Arc<Mutex<Option<Snapshot>>>) {
        let removed = shared.lock().take().is_some();
        self.track = None;
        self.clock = PlaybackClock {
            playing: false,
            anchor_sec: 0.0,
            base_ms: 0.0,
        };
        self.log_offset = 0;
        self.log_pending.clear();
        if removed || self.last_observed.take().is_some() {
            self.revision = self.revision.wrapping_add(1);
            log::info!("Bodian Music fallback: cleared");
        }
    }

    fn follow_log(&mut self, path: &Path) {
        let Ok(mut file) = fs::File::open(path) else {
            return;
        };
        let Ok(length) = file.metadata().map(|metadata| metadata.len()) else {
            return;
        };
        if length < self.log_offset {
            self.log_offset = 0;
            self.log_pending.clear();
        }
        if file.seek(SeekFrom::Start(self.log_offset)).is_err() {
            return;
        }
        let mut bytes = Vec::new();
        if file.read_to_end(&mut bytes).is_err() || bytes.is_empty() {
            return;
        }
        self.log_offset = self.log_offset.saturating_add(bytes.len() as u64);
        self.log_pending.extend_from_slice(&bytes);
        let end = self
            .log_pending
            .iter()
            .rposition(|byte| *byte == b'\n')
            .map_or(0, |index| index + 1);
        if end == 0 {
            return;
        }
        let complete: Vec<u8> = self.log_pending.drain(..end).collect();
        for event in parse_events(&complete) {
            self.clock.apply(event.at, event.playing);
        }
    }
}

pub(super) struct FallbackMediaContext {
    base: Box<dyn MediaContext>,
    state: Arc<Mutex<Option<Snapshot>>>,
    pending_seek: Arc<Mutex<Option<(String, u64)>>>,
    monitor: RefCell<BodianMonitor>,
    seen_revision: Cell<u64>,
}

impl FallbackMediaContext {
    pub(super) fn new(base: Box<dyn MediaContext>) -> Self {
        Self {
            base,
            state: Arc::new(Mutex::new(None)),
            pending_seek: Arc::new(Mutex::new(None)),
            monitor: RefCell::new(BodianMonitor::new()),
            seen_revision: Cell::new(0),
        }
    }

    fn refresh(&self) {
        self.monitor
            .borrow_mut()
            .refresh(&self.state, &self.pending_seek);
    }

    fn session(&self) -> Option<Arc<dyn MediaSessionHandle>> {
        self.state.lock().as_ref().map(|_| {
            Arc::new(BodianSession {
                state: Arc::clone(&self.state),
                pending_seek: Arc::clone(&self.pending_seek),
            }) as Arc<dyn MediaSessionHandle>
        })
    }
}

impl MediaContext for FallbackMediaContext {
    fn sessions(&self) -> Vec<Arc<dyn MediaSessionHandle>> {
        self.refresh();
        let mut sessions = self.base.sessions();
        if let Some(session) = self.session() {
            sessions.push(session);
        }
        sessions
    }

    fn current(&self) -> Option<Arc<dyn MediaSessionHandle>> {
        self.refresh();
        let fallback = self.session();
        let current = self.base.current();
        if current.as_ref().is_some_and(|session| session.is_playing()) {
            current
        } else {
            fallback.or(current)
        }
    }

    fn poll_events(&self) -> bool {
        let base_changed = self.base.poll_events();
        self.refresh();
        let revision = self.monitor.borrow().revision;
        let changed = revision != self.seen_revision.replace(revision);
        base_changed || changed
    }
}

struct BodianSession {
    state: Arc<Mutex<Option<Snapshot>>>,
    pending_seek: Arc<Mutex<Option<(String, u64)>>>,
}

impl MediaSessionHandle for BodianSession {
    fn identity(&self) -> u64 {
        SESSION_IDENTITY
    }

    fn controls(&self) -> MediaCapabilities {
        MediaCapabilities {
            play: true,
            pause: true,
            next: true,
            previous: true,
            seek: true,
        }
    }

    fn source_app_id(&self) -> Option<String> {
        self.state
            .lock()
            .as_ref()
            .map(|_| SOURCE_APP_ID.to_string())
    }

    fn is_music(&self) -> bool {
        self.state.lock().is_some()
    }

    fn is_video(&self) -> bool {
        false
    }

    fn is_playing(&self) -> bool {
        self.state
            .lock()
            .as_ref()
            .is_some_and(|snapshot| snapshot.playing)
    }

    fn playback(&self) -> Result<bool, PlatformError> {
        self.state
            .lock()
            .as_ref()
            .map(|snapshot| snapshot.playing)
            .ok_or(PlatformError::Unavailable("Bodian Music session"))
    }

    fn track(&self) -> Result<TrackInfo, PlatformError> {
        self.state
            .lock()
            .as_ref()
            .map(|snapshot| TrackInfo {
                title: snapshot.title.clone(),
                artist: snapshot.artist.clone(),
                album: snapshot.album.clone(),
                thumbnail: None,
            })
            .ok_or(PlatformError::Unavailable("Bodian Music track"))
    }

    fn timeline(&self) -> Option<Timeline> {
        let state = self.state.lock();
        let snapshot = state.as_ref()?;
        let elapsed_ms = if snapshot.playing {
            snapshot.sampled_at.elapsed().as_millis() as u64
        } else {
            0
        };
        let mut position_ms = snapshot.position_ms.saturating_add(elapsed_ms);
        if snapshot.duration_ms > 0 {
            position_ms = position_ms.min(snapshot.duration_ms);
        }
        Some(Timeline {
            position: Duration::from_millis(position_ms),
            duration: Duration::from_millis(snapshot.duration_ms),
            duration_source: if snapshot.duration_ms > 0 {
                TimelineDurationSource::EndTime
            } else {
                TimelineDurationSource::Unknown
            },
        })
    }

    fn send(&self, command: MediaCommand) -> Result<bool, PlatformError> {
        let playing = self.is_playing();
        let key = match command {
            MediaCommand::Toggle => MediaKey::PlayPause,
            MediaCommand::Play if !playing => MediaKey::PlayPause,
            MediaCommand::Pause if playing => MediaKey::PlayPause,
            MediaCommand::Play | MediaCommand::Pause => return Ok(true),
            MediaCommand::Next => MediaKey::NextTrack,
            MediaCommand::Previous => MediaKey::PreviousTrack,
            MediaCommand::Seek(position) => return self.seek(position.as_millis() as u64),
        };
        crate::platform::shell().send_media_key(key).map(|()| true)
    }

    fn thumbnail(&self, expected_title: &str) -> Result<Vec<u8>, ThumbnailError> {
        let cover_url = {
            let state = self.state.lock();
            let Some(snapshot) = state.as_ref() else {
                return Err(ThumbnailError::Stale);
            };
            if snapshot.title != expected_title {
                return Err(ThumbnailError::Stale);
            }
            snapshot.cover_url.clone()
        };
        let Some(url) = cover_url else {
            return Err(ThumbnailError::Terminal);
        };
        let client = reqwest::blocking::Client::builder()
            .timeout(Duration::from_secs(8))
            .user_agent("WinIsland/BodianMusicFallback")
            .build()
            .map_err(|error| ThumbnailError::Backend(error.to_string()))?;
        let response = client
            .get(url)
            .send()
            .map_err(|error| ThumbnailError::Backend(error.to_string()))?;
        if !response.status().is_success() {
            return Err(ThumbnailError::Backend(format!(
                "cover download returned HTTP {}",
                response.status()
            )));
        }
        if response
            .content_length()
            .is_some_and(|length| length > MAX_COVER_BYTES)
        {
            return Err(ThumbnailError::Terminal);
        }
        let mut bytes = Vec::new();
        response
            .take(MAX_COVER_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|error| ThumbnailError::Backend(error.to_string()))?;
        if bytes.is_empty() || bytes.len() as u64 > MAX_COVER_BYTES {
            return Err(ThumbnailError::Terminal);
        }
        Ok(bytes)
    }
}

impl BodianSession {
    fn seek(&self, position_ms: u64) -> Result<bool, PlatformError> {
        let (track_key, duration_ms) = {
            let state = self.state.lock();
            let Some(snapshot) = state.as_ref() else {
                return Ok(false);
            };
            (snapshot.track_key.clone(), snapshot.duration_ms)
        };
        if duration_ms == 0 {
            return Ok(false);
        }
        let target_ms = position_ms.min(duration_ms);
        let fraction = target_ms as f32 / duration_ms as f32;
        let accepted = crate::platform::shell().seek_media_fallback(SOURCE_APP_ID, fraction)?;
        if !accepted {
            return Ok(false);
        }
        let mut state = self.state.lock();
        let Some(snapshot) = state.as_mut() else {
            return Ok(false);
        };
        if snapshot.track_key != track_key {
            return Ok(false);
        }
        *self.pending_seek.lock() = Some((track_key, target_ms));
        snapshot.position_ms = target_ms;
        snapshot.sampled_at = Instant::now();
        Ok(true)
    }
}

fn discover_paths() -> Option<BodianPaths> {
    let root = dirs::data_local_dir()?
        .join("cn.wenyu.bodian")
        .join("bodian_pc");
    let database = root.join("database").join("songDB.db");
    if !database.is_file() {
        return None;
    }
    Some(BodianPaths {
        database,
        log: root.join("bdlog").join("log_0.log"),
    })
}

fn read_latest_track(path: &Path) -> Option<TrackRecord> {
    let connection = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .ok()?;
    let _ = connection.busy_timeout(Duration::from_millis(100));
    let (json, time): (String, String) = connection
        .query_row(
            "SELECT json, time FROM hist_song ORDER BY ord DESC LIMIT 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .ok()?;
    let value: Value = serde_json::from_str(&json).ok()?;
    let title = text_field(&value, &["name", "songName", "title"]);
    if title.is_empty() {
        return None;
    }
    let artist = text_field(&value, &["artist"]);
    let album = text_field(&value, &["album"]);
    let duration_ms = value
        .get("duration")
        .and_then(Value::as_u64)
        .map(|seconds| seconds.saturating_mul(1000))
        .or_else(|| {
            value
                .get("duration")
                .and_then(Value::as_f64)
                .filter(|seconds| seconds.is_finite() && *seconds >= 0.0)
                .map(|seconds| (seconds * 1000.0) as u64)
        })
        .unwrap_or(0);
    let cover_url = ["albumPic", "albumPic120"]
        .into_iter()
        .filter_map(|key| value.get(key).and_then(Value::as_str))
        .find(|url| url.starts_with("http://") || url.starts_with("https://"))
        .map(str::to_owned);
    let row_time = parse_timestamp_prefix(&time)?;
    let id = value
        .get("id")
        .and_then(Value::as_u64)
        .map(|value| value.to_string())
        .or_else(|| value.get("id").and_then(Value::as_str).map(str::to_owned))
        .unwrap_or_default();
    Some(TrackRecord {
        key: format!("{id}|{time}"),
        title,
        artist,
        album,
        duration_ms,
        cover_url,
        row_time,
    })
}

fn text_field(value: &Value, keys: &[&str]) -> String {
    keys.iter()
        .find_map(|key| value.get(*key).and_then(Value::as_str))
        .unwrap_or_default()
        .trim()
        .to_owned()
}

fn reconstruct_clock(track: &TrackRecord, log: &Path) -> (PlaybackClock, u64) {
    let data = fs::read(log).unwrap_or_default();
    let complete_end = data
        .iter()
        .rposition(|byte| *byte == b'\n')
        .map_or(0, |index| index + 1);
    let events = parse_events(&data[..complete_end]);
    let anchor = events
        .iter()
        .enumerate()
        .fold(None, |selected, (index, event)| {
            let in_window = event.at >= track.row_time - ANCHOR_BEFORE_SECS
                && event.at <= track.row_time + ANCHOR_AFTER_SECS;
            if event.playing && in_window {
                Some(index)
            } else {
                selected
            }
        });
    let (mut clock, start) = match anchor {
        Some(index) => (
            PlaybackClock {
                playing: true,
                anchor_sec: events[index].at,
                base_ms: 0.0,
            },
            index + 1,
        ),
        None => (
            PlaybackClock {
                playing: false,
                anchor_sec: track.row_time,
                base_ms: 0.0,
            },
            events.partition_point(|event| event.at < track.row_time),
        ),
    };
    for event in &events[start..] {
        clock.apply(event.at, event.playing);
    }
    (clock, complete_end as u64)
}

fn parse_events(bytes: &[u8]) -> Vec<PlaybackEvent> {
    let mut events = Vec::new();
    for line in bytes.split(|byte| *byte == b'\n') {
        let Some(marker) = find_bytes(line, b"mpv playing event=") else {
            continue;
        };
        let Some(at) = parse_timestamp_prefix_bytes(&line[..line.len().min(23)]) else {
            continue;
        };
        let tail = &line[marker + b"mpv playing event=".len()..];
        let playing = if tail.starts_with(b"true") {
            true
        } else if tail.starts_with(b"false") {
            false
        } else {
            continue;
        };
        events.push(PlaybackEvent { at, playing });
    }
    events
}

fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

fn parse_timestamp_prefix(value: &str) -> Option<f64> {
    parse_timestamp_prefix_bytes(value.as_bytes())
}

fn parse_timestamp_prefix_bytes(value: &[u8]) -> Option<f64> {
    if value.len() < 19 {
        return None;
    }
    let text = std::str::from_utf8(&value[..value.len().min(23)]).ok()?;
    let year: i64 = text.get(0..4)?.parse().ok()?;
    let month: u32 = text.get(5..7)?.parse().ok()?;
    let day: u32 = text.get(8..10)?.parse().ok()?;
    let hour: u32 = text.get(11..13)?.parse().ok()?;
    let minute: u32 = text.get(14..16)?.parse().ok()?;
    let second: u32 = text.get(17..19)?.parse().ok()?;
    let millis = if value.len() >= 23 && value[19] == b'.' {
        text.get(20..23)?.parse::<u32>().ok()?
    } else {
        0
    };
    Some(
        days_from_civil(year, month, day) as f64 * 86_400.0
            + f64::from(hour) * 3600.0
            + f64::from(minute) * 60.0
            + f64::from(second)
            + f64::from(millis) / 1000.0,
    )
}

fn local_now_seconds() -> f64 {
    let time = crate::platform::shell().local_datetime();
    days_from_civil(
        i64::from(time.year),
        u32::from(time.month),
        u32::from(time.day),
    ) as f64
        * 86_400.0
        + f64::from(time.hour) * 3600.0
        + f64::from(time.minute) * 60.0
        + f64::from(time.second)
        + f64::from(time.millisecond) / 1000.0
}

fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let year = year - i64::from(month <= 2);
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let year_of_era = year - era * 400;
    let month = i64::from(month);
    let day_of_year = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5 + i64::from(day) - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}
