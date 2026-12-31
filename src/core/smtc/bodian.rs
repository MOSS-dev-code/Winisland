// Modified by MOSS-dev-code, 2026-12;
use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use parking_lot::Mutex;
use rusqlite::{Connection, OpenFlags};
use serde_json::Value;
use winisland_platform::{
    MediaCapabilities, MediaCommand, MediaContext, MediaKey, MediaPlaybackMode, MediaSessionHandle,
    PlatformError, ThumbnailError, Timeline, TimelineDurationSource, TrackInfo,
};

pub(super) const SOURCE_APP_ID: &str = "bodian_pc.exe";

const PROCESS_NAME_FRAGMENT: &str = "bodian";
const SESSION_IDENTITY: u64 = 0xB0D1_0000_0000_0001;
const REFRESH_INTERVAL: Duration = Duration::from_millis(250);
const ANCHOR_BEFORE_SECS: f64 = 1.0;
const ANCHOR_AFTER_SECS: f64 = 2.0;
const MAX_COVER_BYTES: u64 = 16 * 1024 * 1024;
const MODE_CONFIRM_TIMEOUT: Duration = Duration::from_millis(900);

#[derive(Clone)]
struct BodianPaths {
    database: PathBuf,
    logs: PathBuf,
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
    mode: MediaPlaybackMode,
}

#[derive(Clone, Copy)]
struct PlaybackEvent {
    at: f64,
    playing: bool,
}

#[derive(Clone, Copy)]
struct ModeEvent {
    at: f64,
    mode: MediaPlaybackMode,
}

type PendingMode = Arc<Mutex<Option<(MediaPlaybackMode, Instant)>>>;

struct PlaybackClock {
    playing: bool,
    anchor_sec: f64,
    base_ms: f64,
}

/// Incremental reader for the log file Bodian is currently writing. Rotated
/// files are kept separately and are read again only when the clock has to be
/// rebuilt; tailing every historical log on every tick would rescan the whole
/// history forever.
struct ActiveLog {
    path: PathBuf,
    offset: u64,
    pending: Vec<u8>,
    created: Option<SystemTime>,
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
    active_log: Option<ActiveLog>,
    last_event_at: Option<f64>,
    last_observed: Option<(String, bool)>,
    revision: u64,
    last_refresh: Option<Instant>,
    playback_mode: MediaPlaybackMode,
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
            active_log: None,
            last_event_at: None,
            last_observed: None,
            revision: 0,
            last_refresh: None,
            playback_mode: MediaPlaybackMode::default(),
        }
    }

    fn refresh(
        &mut self,
        shared: &Arc<Mutex<Option<Snapshot>>>,
        pending_seek: &Arc<Mutex<Option<(String, u64)>>>,
        pending_mode: &PendingMode,
    ) {
        let now = Instant::now();
        if self
            .last_refresh
            .is_some_and(|last| now.duration_since(last) < REFRESH_INTERVAL)
        {
            return;
        }
        self.last_refresh = Some(now);

        if !crate::platform::shell().process_running_matching(PROCESS_NAME_FRAGMENT) {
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
            self.track = Some(track.clone());
            self.rebuild_logs(&paths.logs, &track);
        } else {
            self.follow_logs(&paths.logs, &track);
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
            mode: displayed_mode(self.playback_mode, pending_mode),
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
        self.active_log = None;
        self.last_event_at = None;
        let mode_changed = self.playback_mode != MediaPlaybackMode::default();
        self.playback_mode = MediaPlaybackMode::default();
        if removed || mode_changed || self.last_observed.take().is_some() {
            self.revision = self.revision.wrapping_add(1);
            log::info!("Bodian Music fallback: cleared");
        }
    }

    /// Replays every available log segment from the start. This is only needed
    /// when the database selects another track or the active segment changes
    /// underneath the incremental reader; either case may have skipped lines
    /// between two polls.
    fn rebuild_logs(&mut self, directory: &Path, track: &TrackRecord) {
        let (clock, active_log, last_event_at, playback_mode) = reconstruct_clock(track, directory);
        self.clock = clock;
        self.active_log = active_log;
        self.last_event_at = last_event_at;
        if playback_mode != self.playback_mode {
            self.playback_mode = playback_mode;
            self.revision = self.revision.wrapping_add(1);
            log::info!(
                "Bodian Music fallback: playback mode -> {:?}",
                self.playback_mode
            );
        }
    }

    /// Follows the log currently being written. Rotation, truncation, replacement
    /// or an out-of-order append makes the incremental state ambiguous, so that
    /// single tick rebuilds the clock from every retained segment instead of
    /// patching a possibly stale clock.
    fn follow_logs(&mut self, directory: &Path, track: &TrackRecord) {
        let Some(path) = active_log(directory) else {
            // Rotation may briefly leave the directory without a match. A new
            // active file will take the rebuild path below on its first tick.
            self.active_log = None;
            return;
        };
        let Some(cursor) = self.active_log.as_ref() else {
            self.rebuild_logs(directory, track);
            return;
        };
        if cursor.path != path {
            self.rebuild_logs(directory, track);
            return;
        }
        let Ok(mut file) = fs::File::open(&path) else {
            return;
        };
        let Ok(metadata) = file.metadata() else {
            return;
        };
        let created = metadata.created().ok();
        let replaced = matches!(
            (cursor.created, created),
            (Some(previous), Some(current)) if previous != current
        );
        if metadata.len() < cursor.offset || replaced {
            self.rebuild_logs(directory, track);
            return;
        }
        if metadata.len() == cursor.offset {
            return;
        }
        let offset = cursor.offset;
        if file.seek(SeekFrom::Start(offset)).is_err() {
            self.rebuild_logs(directory, track);
            return;
        }
        let mut bytes = Vec::new();
        if file.read_to_end(&mut bytes).is_err() || bytes.is_empty() {
            return;
        }
        let end_offset = offset.saturating_add(bytes.len() as u64);
        if file.metadata().is_ok_and(|after| after.len() < end_offset) {
            // The file was truncated while it was being read.
            self.rebuild_logs(directory, track);
            return;
        }
        let Some(cursor) = self.active_log.as_mut() else {
            return;
        };
        cursor.offset = end_offset;
        let mut pending = std::mem::take(&mut cursor.pending);
        pending.extend_from_slice(&bytes);
        let Some(end) = pending
            .iter()
            .rposition(|byte| *byte == b'\n')
            .map(|index| index + 1)
        else {
            cursor.pending = pending;
            return;
        };
        let complete = &pending[..end];
        let mut events = parse_events(complete);
        let mut mode_events = parse_mode_events(complete);
        cursor.pending = pending[end..].to_vec();
        ordered_events(&mut events);
        mode_events.sort_by(|left, right| left.at.total_cmp(&right.at));
        let out_of_order = self.last_event_at.is_some_and(|last| {
            events.first().is_some_and(|event| event.at < last)
                || mode_events.first().is_some_and(|event| event.at < last)
        });
        if out_of_order {
            // A line appended later carried an earlier timestamp. Applying it
            // now would move the clock or mode backwards; replay all segments in order.
            self.rebuild_logs(directory, track);
            return;
        }
        if let Some(last) = events.last().map(|event| event.at) {
            self.last_event_at = Some(self.last_event_at.map_or(last, |seen| seen.max(last)));
        }
        for event in events {
            self.clock.apply(event.at, event.playing);
        }
        let old_mode = self.playback_mode;
        if let Some(event) = mode_events.last() {
            self.playback_mode = event.mode;
        }
        if self.playback_mode != old_mode {
            self.revision = self.revision.wrapping_add(1);
            log::info!(
                "Bodian Music fallback: playback mode -> {:?}",
                self.playback_mode
            );
        }
    }
}

pub(super) struct FallbackMediaContext {
    base: Box<dyn MediaContext>,
    state: Arc<Mutex<Option<Snapshot>>>,
    pending_seek: Arc<Mutex<Option<(String, u64)>>>,
    pending_mode: PendingMode,
    monitor: RefCell<BodianMonitor>,
    seen_revision: Cell<u64>,
}

impl FallbackMediaContext {
    pub(super) fn new(base: Box<dyn MediaContext>) -> Self {
        Self {
            base,
            state: Arc::new(Mutex::new(None)),
            pending_seek: Arc::new(Mutex::new(None)),
            pending_mode: Arc::new(Mutex::new(None)),
            monitor: RefCell::new(BodianMonitor::new()),
            seen_revision: Cell::new(0),
        }
    }

    fn refresh(&self) {
        self.monitor
            .borrow_mut()
            .refresh(&self.state, &self.pending_seek, &self.pending_mode);
    }

    fn session(&self) -> Option<Arc<dyn MediaSessionHandle>> {
        self.state.lock().as_ref().map(|_| {
            Arc::new(BodianSession {
                state: Arc::clone(&self.state),
                pending_seek: Arc::clone(&self.pending_seek),
                pending_mode: Arc::clone(&self.pending_mode),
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
    pending_mode: PendingMode,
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

    fn playback_mode(&self) -> Option<MediaPlaybackMode> {
        self.state.lock().as_ref().map(|snapshot| snapshot.mode)
    }

    fn set_playback_mode(&self, mode: MediaPlaybackMode) -> Result<bool, PlatformError> {
        let mut current = match self.playback_mode() {
            Some(mode) => mode,
            None => return Ok(false),
        };
        while current != mode {
            if !crate::platform::shell().cycle_playback_mode_fallback(SOURCE_APP_ID)? {
                return Ok(false);
            }
            current = current.next();
            let mut state = self.state.lock();
            let Some(snapshot) = state.as_mut() else {
                return Ok(false);
            };
            snapshot.mode = current;
            drop(state);
            *self.pending_mode.lock() = Some((current, Instant::now()));
        }
        Ok(true)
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

/// Keeps a requested mode visible until its log line arrives or the short confirmation window
/// expires. Without this, a poll just before Bodian flushes the log would publish the old mode
/// over the optimistic one and make the button appear to bounce back.
fn displayed_mode(actual: MediaPlaybackMode, pending: &PendingMode) -> MediaPlaybackMode {
    let mut pending = pending.lock();
    let Some((requested, at)) = *pending else {
        return actual;
    };
    if actual == requested || at.elapsed() >= MODE_CONFIRM_TIMEOUT {
        *pending = None;
        actual
    } else {
        requested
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
        logs: root.join("bdlog"),
    })
}

/// Bodian ships both a Start-menu client and a local W1 client. Either can own
/// the installation, so expose the option when any known executable or its
/// local database is present.
pub(super) fn available() -> bool {
    if discover_paths().is_some() {
        return true;
    }
    let local = dirs::data_local_dir().is_some_and(|root| {
        root.join("cn.wenyu.bodian")
            .join("bodian_pc")
            .join("BoDian_W1.exe")
            .is_file()
    });
    let installed = ["ProgramFiles(x86)", "ProgramFiles"]
        .into_iter()
        .filter_map(std::env::var_os)
        .any(|root| {
            Path::new(&root)
                .join("bodian")
                .join("bodian_pc.exe")
                .is_file()
        });
    local || installed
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

fn log_index(name: &str) -> Option<u64> {
    let digits = name.strip_prefix("log_")?.strip_suffix(".log")?;
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

fn log_files(directory: &Path) -> Vec<(u64, PathBuf)> {
    let Ok(entries) = fs::read_dir(directory) else {
        return Vec::new();
    };
    let mut files = Vec::new();
    for entry in entries.flatten() {
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if !file_type.is_file() {
            continue;
        }
        let path = entry.path();
        let Some(index) = path
            .file_name()
            .and_then(|name| name.to_str())
            .and_then(log_index)
        else {
            continue;
        };
        files.push((index, path));
    }
    // Bodian numbers rotated segments upward. Ordering by that number keeps
    // equal-timestamp lines in their original segment order before the stable
    // sort in `ordered_events`; the timestamp remains the primary key.
    files.sort_by_key(|(index, _)| *index);
    files
}

fn active_log(directory: &Path) -> Option<PathBuf> {
    log_files(directory)
        .into_iter()
        .filter_map(|(index, path)| {
            let modified = fs::metadata(&path)
                .ok()?
                .modified()
                .ok()?
                .max(SystemTime::UNIX_EPOCH);
            Some(((modified, index), path))
        })
        .max_by_key(|(order, _)| *order)
        .map(|(_, path)| path)
}

fn reconstruct_clock(
    track: &TrackRecord,
    directory: &Path,
) -> (
    PlaybackClock,
    Option<ActiveLog>,
    Option<f64>,
    MediaPlaybackMode,
) {
    let active = active_log(directory);
    let mut events = Vec::new();
    let mut mode_events = Vec::new();
    let mut cursor = None;
    // A rotation may copy or overlap tail lines into the new segment. Suppress
    // only repeats coming from a *different* file: true/false/true within one
    // millisecond is a legitimate sequence and must keep its order.
    let mut seen_in_earlier_files = HashSet::new();
    for (_, path) in log_files(directory) {
        let Ok(mut file) = fs::File::open(&path) else {
            continue;
        };
        let created = file
            .metadata()
            .ok()
            .and_then(|metadata| metadata.created().ok());
        let mut data = Vec::new();
        if file.read_to_end(&mut data).is_err() {
            continue;
        }
        let complete_end = data
            .iter()
            .rposition(|byte| *byte == b'\n')
            .map_or(0, |index| index + 1);
        let complete = &data[..complete_end];
        let mut file_events = parse_events(complete);
        mode_events.extend(parse_mode_events(complete));
        file_events
            .retain(|event| !seen_in_earlier_files.contains(&(event.at.to_bits(), event.playing)));
        for event in &file_events {
            seen_in_earlier_files.insert((event.at.to_bits(), event.playing));
        }
        events.extend(file_events);
        if active.as_ref() == Some(&path) {
            // Keep the trailing partial line so the next append can finish it;
            // all complete events above are already included in the rebuild.
            cursor = Some(ActiveLog {
                path,
                offset: data.len() as u64,
                pending: data[complete_end..].to_vec(),
                created,
            });
        }
    }
    ordered_events(&mut events);
    mode_events.sort_by(|left, right| left.at.total_cmp(&right.at));
    let playback_mode = mode_events
        .last()
        .map_or(MediaPlaybackMode::default(), |event| event.mode);
    let last_event_at = events.last().map(|event| event.at);
    (
        clock_from_events(track, &events),
        cursor,
        last_event_at,
        playback_mode,
    )
}

fn clock_from_events(track: &TrackRecord, events: &[PlaybackEvent]) -> PlaybackClock {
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
    clock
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

fn parse_mode_events(bytes: &[u8]) -> Vec<ModeEvent> {
    let mut events = Vec::new();
    for line in bytes.split(|byte| *byte == b'\n') {
        let Some(mode) = parse_mode_line(line) else {
            continue;
        };
        let Some(at) = parse_timestamp_prefix_bytes(&line[..line.len().min(23)]) else {
            continue;
        };
        events.push(ModeEvent { at, mode });
    }
    events
}

fn parse_mode_line(line: &[u8]) -> Option<MediaPlaybackMode> {
    let changed = "更新播放模式=".as_bytes();
    let stat = b"|PLAY_MODE:";
    let tail = find_bytes(line, changed)
        .map(|marker| &line[marker + changed.len()..])
        .or_else(|| find_bytes(line, stat).map(|marker| &line[marker + stat.len()..]))?;
    match *tail.first()? {
        b'0' => Some(MediaPlaybackMode::ListLoop),
        b'1' => Some(MediaPlaybackMode::SingleLoop),
        b'2' => Some(MediaPlaybackMode::Shuffle),
        _ => None,
    }
}

/// Segments are read independently and can overlap after a rotation. Timestamp
/// order is authoritative; the stable sort keeps original line order for events
/// that share a millisecond. Exact repeated state transitions are collapsed.
fn ordered_events(events: &mut Vec<PlaybackEvent>) {
    events.sort_by(|left, right| left.at.total_cmp(&right.at));
    events.dedup_by(|later, earlier| {
        earlier.playing == later.playing && (earlier.at - later.at).abs() < 0.0005
    });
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
