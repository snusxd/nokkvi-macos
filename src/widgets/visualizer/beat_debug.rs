//! Beat Debug recorder for Theater Mode.
//!
//! Captures PCM audio, user taps and detector fires into a bounded in-memory
//! buffer, and can write them to disk as a WAV + JSON session for offline
//! beat-debug analysis.

use std::{
    path::PathBuf,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

use anyhow::Context;
use parking_lot::Mutex;
use serde::Serialize;

/// Maximum PCM samples (interleaved stereo) kept in memory: 96 kHz × 2 × 600 s
/// = 10 minutes.
const PCM_CAP: usize = 96_000 * 2 * 600;

/// A user tap event.
#[derive(Debug, Clone, Serialize)]
pub(crate) struct TapEvent {
    /// Exact offset in `audio.wav` (seconds).
    pub audio_secs: f64,
    /// Estimated position in the song accounting for seeks (seconds).
    pub track_secs: f64,
    pub wall_secs: f64,
    pub source: String,
}

/// A detector fire event.
#[derive(Debug, Clone, Serialize)]
pub(crate) struct DetectorEvent {
    /// Exact offset in `audio.wav` (seconds).
    pub audio_secs: f64,
    /// Estimated position in the song accounting for seeks (seconds).
    pub track_secs: f64,
    pub strength: f32,
}

/// A seek discontinuity recorded while capturing PCM, so offline analysis
/// knows the exact splice point in `audio.wav`, the new track position, and
/// whether the user rewound to overwrite mistaken taps.
#[derive(Debug, Clone, Serialize)]
pub(crate) struct SeekEvent {
    pub audio_secs: f64,
    pub from_track_secs: f64,
    pub to_track_secs: f64,
    /// `"rewind_overwrite"` when seeking backwards (drops earlier taps/fires at
    /// `track_secs >= to_track_secs`), or `"forward_skip"` when jumping ahead.
    pub kind: &'static str,
    pub replaced_taps: usize,
    pub replaced_detector_fires: usize,
}

/// A snapshot of the recorder's current state for UI rendering.
#[derive(Debug, Clone)]
pub(crate) struct BeatDebugSnapshot {
    pub recording: bool,
    pub elapsed_secs: f64,
    pub tap_count: usize,
    pub detector_count: usize,
    pub overwrite_count: usize,
    pub last_replaced: Option<(usize, usize)>,
    pub estimated_bpm: Option<f32>,
    pub tap_flash: bool,
    pub has_data: bool,
    pub last_saved_path: Option<String>,
}

struct RecorderInner {
    sample_rate: u32,
    pcm: Vec<f32>,
    started_at: Option<Instant>,
    last_audio_instant: Option<Instant>,
    last_audio_secs: f64,
    /// Track position (seconds) at the start of the current contiguous segment.
    track_base_secs: f64,
    /// Offset in `audio.wav` (seconds) where the current contiguous segment began.
    audio_base_secs: f64,
    user_taps: Vec<TapEvent>,
    detector_fires: Vec<DetectorEvent>,
    seeks: Vec<SeekEvent>,
    overwrite_count: usize,
    last_replaced: Option<(usize, usize)>,
    track_id: String,
    track_title: String,
    track_artist: String,
    last_tap_at: Option<Instant>,
    last_saved_path: Option<String>,
}

/// Records PCM audio, taps and detector fires for the Beat Debug mode.
pub(crate) struct BeatDebugRecorder {
    recording: AtomicBool,
    inner: Mutex<RecorderInner>,
}

impl Default for BeatDebugRecorder {
    fn default() -> Self {
        Self::new()
    }
}

impl BeatDebugRecorder {
    pub(crate) fn new() -> Self {
        Self {
            recording: AtomicBool::new(false),
            inner: Mutex::new(RecorderInner {
                sample_rate: 48_000,
                pcm: Vec::new(),
                started_at: None,
                last_audio_instant: None,
                last_audio_secs: 0.0,
                track_base_secs: 0.0,
                audio_base_secs: 0.0,
                user_taps: Vec::new(),
                detector_fires: Vec::new(),
                seeks: Vec::new(),
                overwrite_count: 0,
                last_replaced: None,
                track_id: String::new(),
                track_title: String::new(),
                track_artist: String::new(),
                last_tap_at: None,
                last_saved_path: None,
            }),
        }
    }

    /// Lock-free fast-path check for the FFT worker.
    pub(crate) fn is_recording(&self) -> bool {
        self.recording.load(Ordering::Relaxed)
    }

    /// Start a new recording session. Clears previous buffers.
    pub(crate) fn start(&self, track_id: String, track_title: String, track_artist: String) {
        let mut inner = self.inner.lock();
        inner.pcm.clear();
        inner.user_taps.clear();
        inner.detector_fires.clear();
        inner.seeks.clear();
        inner.overwrite_count = 0;
        inner.last_replaced = None;
        inner.last_saved_path = None;
        inner.started_at = Some(Instant::now());
        inner.last_audio_instant = None;
        inner.last_audio_secs = 0.0;
        inner.track_base_secs = 0.0;
        inner.audio_base_secs = 0.0;
        inner.track_id = track_id;
        inner.track_title = track_title;
        inner.track_artist = track_artist;
        self.recording.store(true, Ordering::Release);
    }

    /// Stop recording and clear all buffers.
    pub(crate) fn reset(&self) {
        let mut inner = self.inner.lock();
        self.recording.store(false, Ordering::Release);
        inner.pcm.clear();
        inner.user_taps.clear();
        inner.detector_fires.clear();
        inner.seeks.clear();
        inner.overwrite_count = 0;
        inner.last_replaced = None;
        inner.started_at = None;
        inner.last_audio_instant = None;
        inner.last_audio_secs = 0.0;
        inner.track_base_secs = 0.0;
        inner.audio_base_secs = 0.0;
        inner.last_tap_at = None;
        inner.last_saved_path = None;
    }

    /// Record a seek discontinuity while recording. When seeking backwards
    /// (`to_track_secs < current_track_secs`), drops previously recorded taps
    /// and detector fires at or after `to_track_secs` so the user can fix a
    /// mistake without restarting from 0:00, and logs the overwrite.
    pub(crate) fn record_seek(&self, to_track_secs: f64) {
        if !self.is_recording() {
            return;
        }
        let mut inner = self.inner.lock();
        let audio_secs = inner.last_audio_secs;
        let to_track_secs = to_track_secs.max(0.0);
        // Ignore the initial 0.0 seek emitted right when START PLAYING begins
        // before any audio has been captured.
        if audio_secs == 0.0 && to_track_secs == 0.0 && inner.seeks.is_empty() {
            return;
        }
        let from_track_secs = inner.track_base_secs + (audio_secs - inner.audio_base_secs).max(0.0);
        let is_rewind = to_track_secs + 0.05 < from_track_secs;

        let (kind, replaced_taps, replaced_detector_fires) = if is_rewind {
            let taps_before = inner.user_taps.len();
            inner.user_taps.retain(|t| t.track_secs < to_track_secs);
            let replaced_taps = taps_before - inner.user_taps.len();

            let det_before = inner.detector_fires.len();
            inner
                .detector_fires
                .retain(|d| d.track_secs < to_track_secs);
            let replaced_det = det_before - inner.detector_fires.len();

            inner.overwrite_count += 1;
            inner.last_replaced = Some((replaced_taps, replaced_det));
            tracing::info!(
                "Beat debug rewind overwrite: {from_track_secs:.2}s -> {to_track_secs:.2}s (replaced {replaced_taps} taps, {replaced_det} det)"
            );
            ("rewind_overwrite", replaced_taps, replaced_det)
        } else {
            tracing::info!("Beat debug forward skip: {from_track_secs:.2}s -> {to_track_secs:.2}s");
            ("forward_skip", 0, 0)
        };

        inner.track_base_secs = to_track_secs;
        inner.audio_base_secs = audio_secs;
        inner.seeks.push(SeekEvent {
            audio_secs,
            from_track_secs,
            to_track_secs,
            kind,
            replaced_taps,
            replaced_detector_fires,
        });
    }

    /// Append interleaved stereo PCM samples. Fast-path returns immediately
    /// when not recording or the slice is empty.
    pub(crate) fn push_audio(&self, stereo_samples: &[f32], sample_rate: u32) {
        if !self.is_recording() || stereo_samples.is_empty() {
            return;
        }
        let mut inner = self.inner.lock();
        if sample_rate > 0 {
            inner.sample_rate = sample_rate;
        }
        let cap = PCM_CAP;
        let available = cap.saturating_sub(inner.pcm.len());
        let to_append = stereo_samples.len().min(available);
        if to_append > 0 {
            inner.pcm.extend_from_slice(&stereo_samples[..to_append]);
        }
        inner.last_audio_secs = (inner.pcm.len() / 2) as f64 / f64::from(inner.sample_rate.max(1));
        inner.last_audio_instant = Some(Instant::now());
    }

    /// Record a detector fire. Fast-path returns immediately when not recording.
    pub(crate) fn record_detector_fire(&self, strength: f32) {
        if !self.is_recording() {
            return;
        }
        let mut inner = self.inner.lock();
        let audio_secs = inner.last_audio_secs;
        let track_secs = inner.track_base_secs + (audio_secs - inner.audio_base_secs).max(0.0);
        inner.detector_fires.push(DetectorEvent {
            audio_secs,
            track_secs,
            strength,
        });
    }

    /// Record a user tap. Returns `true` when the tap was captured.
    pub(crate) fn record_tap(&self, source: &str) -> bool {
        if !self.is_recording() {
            return false;
        }
        let mut inner = self.inner.lock();
        let now = Instant::now();
        let wall_secs = inner
            .started_at
            .map_or(0.0, |s| now.saturating_duration_since(s).as_secs_f64());
        let audio_secs = match inner.last_audio_instant {
            Some(at) => {
                inner.last_audio_secs + now.saturating_duration_since(at).as_secs_f64().min(0.25)
            }
            None => wall_secs,
        };
        let track_secs = inner.track_base_secs + (audio_secs - inner.audio_base_secs).max(0.0);
        inner.user_taps.push(TapEvent {
            audio_secs,
            track_secs,
            wall_secs,
            source: source.to_string(),
        });
        inner.last_tap_at = Some(now);
        true
    }

    /// Write the recorded session to disk as `audio.wav` + `session.json`.
    ///
    /// Returns the directory containing the written files.
    pub(crate) fn save_to_disk(&self) -> anyhow::Result<PathBuf> {
        self.recording.store(false, Ordering::Release);
        let mut inner = self.inner.lock();

        static SAVE_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or(Duration::from_secs(0))
            .as_secs();
        let seq = SAVE_SEQ.fetch_add(1, Ordering::Relaxed);

        let slug = slugify(&inner.track_title);
        let folder_name = format!("{now}_{seq}_{slug}");

        let dir = state_dir().join("beat_debug").join(folder_name);
        std::fs::create_dir_all(&dir).context("failed to create beat_debug directory")?;

        // --- audio.wav: RIFF/WAVE 16-bit signed LE PCM stereo ---
        let wav_path = dir.join("audio.wav");
        write_wav(&wav_path, &inner.pcm, inner.sample_rate)?;

        // --- session.json ---
        let total_frames = inner.pcm.len() / 2;
        let duration_secs = total_frames as f64 / f64::from(inner.sample_rate.max(1));
        let estimated_tap_bpm = estimate_bpm(&inner.user_taps);

        let session = SessionJson {
            track_id: &inner.track_id,
            track_title: &inner.track_title,
            track_artist: &inner.track_artist,
            sample_rate: inner.sample_rate,
            channels: 2,
            total_frames,
            duration_secs,
            estimated_tap_bpm,
            tap_count: inner.user_taps.len(),
            detector_count: inner.detector_fires.len(),
            seek_count: inner.seeks.len(),
            overwrite_count: inner.overwrite_count,
            seeks: &inner.seeks,
            user_taps: &inner.user_taps,
            detector_fires: &inner.detector_fires,
        };

        let json_path = dir.join("session.json");
        let json_text = serde_json::to_string_pretty(&session)?;
        std::fs::write(&json_path, json_text).context("failed to write session.json")?;

        inner.last_saved_path = Some(dir.display().to_string());
        Ok(dir)
    }

    /// Snapshot the current recorder state for UI rendering.
    pub(crate) fn snapshot(&self, now: Instant) -> BeatDebugSnapshot {
        let inner = self.inner.lock();
        let recording = self.is_recording();
        let elapsed_secs = if inner.last_audio_secs > 0.0 {
            inner.last_audio_secs
        } else if recording {
            inner
                .started_at
                .map_or(0.0, |s| now.saturating_duration_since(s).as_secs_f64())
        } else {
            0.0
        };
        let estimated_bpm = estimate_bpm(&inner.user_taps);
        let tap_flash = inner
            .last_tap_at
            .is_some_and(|t| now.saturating_duration_since(t) <= Duration::from_millis(130));
        let has_data = !inner.pcm.is_empty() || !inner.user_taps.is_empty();
        BeatDebugSnapshot {
            recording,
            elapsed_secs,
            tap_count: inner.user_taps.len(),
            detector_count: inner.detector_fires.len(),
            overwrite_count: inner.overwrite_count,
            last_replaced: inner.last_replaced,
            estimated_bpm,
            tap_flash,
            has_data,
            last_saved_path: inner.last_saved_path.clone(),
        }
    }
}

/// Return the application state directory via `nokkvi_data::utils::paths`
/// (hermetic temp dir in tests, `~/.local/state/nokkvi` at runtime).
fn state_dir() -> PathBuf {
    nokkvi_data::utils::paths::get_log_path()
        .ok()
        .and_then(|p| p.parent().map(PathBuf::from))
        .unwrap_or_else(|| std::env::temp_dir().join("nokkvi-beat-debug"))
}

/// Sanitize a track title into an ASCII-alphanumeric slug (max 40 chars).
fn slugify(title: &str) -> String {
    let mut out = String::with_capacity(title.len().min(40));
    let mut prev_underscore = true;
    for c in title.chars() {
        if out.len() >= 40 {
            break;
        }
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
            prev_underscore = false;
        } else if !prev_underscore {
            out.push('_');
            prev_underscore = true;
        }
    }
    let trimmed = out.trim_matches('_');
    if trimmed.is_empty() {
        "track".to_string()
    } else {
        trimmed.to_string()
    }
}

/// Estimate BPM from the median of the last up-to-8 tap intervals in
/// `0.25..=1.5` seconds. Returns `None` when fewer than 2 valid intervals
/// exist.
fn estimate_bpm(taps: &[TapEvent]) -> Option<f32> {
    if taps.len() < 2 {
        return None;
    }
    let window: Vec<&TapEvent> = taps.iter().rev().take(8).collect();
    let mut intervals: Vec<f64> = Vec::new();
    for w in window.windows(2) {
        let delta = (w[0].audio_secs - w[1].audio_secs).abs();
        if (0.25..=1.5).contains(&delta) {
            intervals.push(delta);
        }
    }
    if intervals.len() < 2 {
        return None;
    }
    intervals.sort_unstable_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let median = if intervals.len().is_multiple_of(2) {
        (intervals[intervals.len() / 2 - 1] + intervals[intervals.len() / 2]) / 2.0
    } else {
        intervals[intervals.len() / 2]
    };
    Some((60.0 / median) as f32)
}

/// Write a valid RIFF/WAVE 16-bit signed LE PCM stereo file.
fn write_wav(path: &PathBuf, pcm: &[f32], sample_rate: u32) -> anyhow::Result<()> {
    use std::io::Write;

    let data_bytes = (pcm.len() * 2) as u32;
    let byte_rate = sample_rate * 2 * 2;
    let block_align: u16 = 2 * 2;
    let riff_size = 36 + data_bytes;

    let mut buf = Vec::with_capacity(44 + pcm.len() * 2);
    buf.extend_from_slice(b"RIFF");
    buf.extend_from_slice(&riff_size.to_le_bytes());
    buf.extend_from_slice(b"WAVE");
    buf.extend_from_slice(b"fmt ");
    buf.extend_from_slice(&16u32.to_le_bytes());
    buf.extend_from_slice(&1u16.to_le_bytes());
    buf.extend_from_slice(&2u16.to_le_bytes());
    buf.extend_from_slice(&sample_rate.to_le_bytes());
    buf.extend_from_slice(&byte_rate.to_le_bytes());
    buf.extend_from_slice(&block_align.to_le_bytes());
    buf.extend_from_slice(&16u16.to_le_bytes());
    buf.extend_from_slice(b"data");
    buf.extend_from_slice(&data_bytes.to_le_bytes());

    for &s in pcm {
        let clamped = (s.clamp(-1.0, 1.0) * 32767.0).round() as i16;
        buf.extend_from_slice(&clamped.to_le_bytes());
    }

    let mut file = std::fs::File::create(path).context("failed to create WAV file")?;
    file.write_all(&buf).context("failed to write WAV data")?;
    Ok(())
}

#[derive(Serialize)]
struct SessionJson<'a> {
    track_id: &'a str,
    track_title: &'a str,
    track_artist: &'a str,
    sample_rate: u32,
    channels: u8,
    total_frames: usize,
    duration_secs: f64,
    estimated_tap_bpm: Option<f32>,
    tap_count: usize,
    detector_count: usize,
    seek_count: usize,
    overwrite_count: usize,
    seeks: &'a [SeekEvent],
    user_taps: &'a [TapEvent],
    detector_fires: &'a [DetectorEvent],
}

#[cfg(test)]
mod tests {
    use super::*;

    fn silence(samples: usize) -> Vec<f32> {
        vec![0.0f32; samples]
    }

    #[test]
    fn wav_header_and_sample_encoding() {
        let pcm: Vec<f32> = vec![0.0, 1.0, -1.0, 0.5, -0.5];
        let dir = std::env::temp_dir().join(format!("beat_debug_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let wav_path = dir.join("test.wav");
        write_wav(&wav_path, &pcm, 48_000).unwrap();

        let bytes = std::fs::read(&wav_path).unwrap();
        assert_eq!(&bytes[0..4], b"RIFF");
        assert_eq!(&bytes[8..12], b"WAVE");
        assert_eq!(&bytes[12..16], b"fmt ");
        assert_eq!(
            u32::from_le_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]),
            16
        );
        assert_eq!(u16::from_le_bytes([bytes[20], bytes[21]]), 1);
        assert_eq!(u16::from_le_bytes([bytes[22], bytes[23]]), 2);
        assert_eq!(
            u32::from_le_bytes([bytes[24], bytes[25], bytes[26], bytes[27]]),
            48_000
        );
        assert_eq!(&bytes[36..40], b"data");
        let data_size = u32::from_le_bytes([bytes[40], bytes[41], bytes[42], bytes[43]]);
        assert_eq!(data_size, (pcm.len() * 2) as u32);
        assert_eq!(bytes.len(), 44 + data_size as usize);

        let s0 = i16::from_le_bytes([bytes[44], bytes[45]]);
        let s1 = i16::from_le_bytes([bytes[46], bytes[47]]);
        let s2 = i16::from_le_bytes([bytes[48], bytes[49]]);
        assert_eq!(s0, 0);
        assert_eq!(s1, 32767);
        assert_eq!(s2, -32767);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn start_push_audio_record_tap_detector_and_save() {
        let rec = BeatDebugRecorder::new();
        rec.start("id1".into(), "Test Title".into(), "Test Artist".into());
        assert!(rec.is_recording());

        rec.push_audio(&silence(48_000 * 2), 48_000);
        assert_eq!(rec.inner.lock().pcm.len(), 48_000 * 2);

        assert!(rec.record_tap("keyboard"));
        assert_eq!(rec.inner.lock().user_taps.len(), 1);

        rec.record_detector_fire(0.85);
        assert_eq!(rec.inner.lock().detector_fires.len(), 1);

        let dir = rec.save_to_disk().unwrap();
        assert!(dir.join("audio.wav").exists());
        assert!(dir.join("session.json").exists());

        let json_text = std::fs::read_to_string(dir.join("session.json")).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&json_text).unwrap();
        assert_eq!(parsed["track_id"], "id1");
        assert_eq!(parsed["track_title"], "Test Title");
        assert_eq!(parsed["track_artist"], "Test Artist");
        assert_eq!(parsed["channels"], 2);
        assert_eq!(parsed["tap_count"], 1);
        assert_eq!(parsed["detector_count"], 1);

        let wav_bytes = std::fs::read(dir.join("audio.wav")).unwrap();
        assert_eq!(wav_bytes.len(), 44 + (48_000 * 2 * 2));

        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn reset_clears_all_data() {
        let rec = BeatDebugRecorder::new();
        rec.start("id".into(), "t".into(), "a".into());
        rec.push_audio(&silence(100), 48_000);
        rec.record_tap("k");
        rec.record_detector_fire(0.5);
        let dir = rec.save_to_disk().unwrap();
        let _ = std::fs::remove_dir_all(dir);

        rec.reset();
        let inner = rec.inner.lock();
        assert!(!rec.is_recording());
        assert!(inner.pcm.is_empty());
        assert!(inner.user_taps.is_empty());
        assert!(inner.detector_fires.is_empty());
        assert_eq!(inner.last_audio_secs, 0.0);
        assert!(inner.started_at.is_none());
        assert!(inner.last_audio_instant.is_none());
        assert!(inner.last_tap_at.is_none());
        assert!(inner.last_saved_path.is_none());
    }

    #[test]
    fn estimated_bpm_from_tap_intervals() {
        let rec = BeatDebugRecorder::new();
        rec.start("id".into(), "t".into(), "a".into());
        let t0 = Instant::now();
        // Simulate 120 BPM = 0.5 s intervals via direct inner manipulation.
        {
            let mut inner = rec.inner.lock();
            inner.last_audio_instant = Some(t0);
            inner.last_audio_secs = 0.0;
        }
        rec.record_tap("k");
        {
            let mut inner = rec.inner.lock();
            inner.last_audio_secs = 0.5;
            inner.last_audio_instant = Some(t0 + Duration::from_secs_f64(0.5));
        }
        rec.record_tap("k");
        {
            let mut inner = rec.inner.lock();
            inner.last_audio_secs = 1.0;
            inner.last_audio_instant = Some(t0 + Duration::from_secs_f64(1.0));
        }
        rec.record_tap("k");

        let snap = rec.snapshot(Instant::now());
        let bpm = snap.estimated_bpm.unwrap_or(0.0);
        assert!(bpm > 100.0 && bpm < 140.0, "expected ~120 BPM, got {bpm}");
    }

    #[test]
    fn slugify_collapses_and_falls_back() {
        assert_eq!(slugify("Hello World!"), "hello_world");
        assert_eq!(slugify("!!!"), "track");
        assert_eq!(slugify("A_B_C"), "a_b_c");
        assert_eq!(slugify("a__b"), "a_b");
        let long = "x".repeat(50);
        assert!(slugify(&long).len() <= 40);
    }

    #[test]
    fn snapshot_has_data_and_flash() {
        let rec = BeatDebugRecorder::new();
        rec.start("id".into(), "t".into(), "a".into());
        rec.push_audio(&silence(10), 48_000);
        rec.record_tap("k");
        let now = Instant::now();
        let snap = rec.snapshot(now);
        assert!(snap.recording);
        assert!(snap.has_data);
        assert!(snap.tap_flash);
    }

    #[test]
    fn seeks_are_recorded_and_offset_track_secs() {
        let rec = BeatDebugRecorder::new();
        rec.start("id".into(), "t".into(), "a".into());
        // Initial 0.0 seek before audio is ignored.
        rec.record_seek(0.0);
        assert!(rec.inner.lock().seeks.is_empty());

        // 1 second of audio captured, then user seeks to 42.0 s in the track.
        rec.push_audio(&silence(48_000 * 2), 48_000);
        rec.record_seek(42.0);
        rec.push_audio(&silence(48_000 * 2), 48_000);
        rec.record_detector_fire(0.9);
        assert!(rec.record_tap("key_j"));

        let dir = rec.save_to_disk().unwrap();
        let json_text = std::fs::read_to_string(dir.join("session.json")).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&json_text).unwrap();
        assert_eq!(parsed["seek_count"], 1);
        assert_eq!(parsed["seeks"][0]["audio_secs"], 1.0);
        assert_eq!(parsed["seeks"][0]["to_track_secs"], 42.0);
        // After 1 more second of audio, detector_fire is at audio_secs=2.0, track_secs=43.0.
        assert_eq!(parsed["detector_fires"][0]["audio_secs"], 2.0);
        assert_eq!(parsed["detector_fires"][0]["track_secs"], 43.0);
        let tap_track = parsed["user_taps"][0]["track_secs"].as_f64().unwrap();
        assert!(
            (43.0..43.3).contains(&tap_track),
            "tap track_secs should follow seek: {tap_track}"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn rewind_overwrites_earlier_taps_and_detector_fires() {
        let rec = BeatDebugRecorder::new();
        rec.start("id".into(), "rew".into(), "a".into());

        // Capture 1 s (track 0..1 s), tap & detect at ~1.0 s.
        rec.push_audio(&silence(48_000 * 2), 48_000);
        rec.record_detector_fire(0.8);
        assert!(rec.record_tap("key_j"));

        // Capture 2 more seconds (track 1..3 s), tap & detect at ~3.0 s (mistake).
        rec.push_audio(&silence(48_000 * 2 * 2), 48_000);
        rec.record_detector_fire(0.7);
        assert!(rec.record_tap("key_j"));
        assert_eq!(rec.snapshot(Instant::now()).tap_count, 2);
        assert_eq!(rec.snapshot(Instant::now()).detector_count, 2);

        // Rewind back to 2.0 s — drops the mistake at 3.0 s, keeps the 1.0 s tap/fire.
        rec.record_seek(2.0);
        let snap = rec.snapshot(Instant::now());
        assert_eq!(snap.tap_count, 1);
        assert_eq!(snap.detector_count, 1);
        assert_eq!(snap.overwrite_count, 1);
        assert_eq!(snap.last_replaced, Some((1, 1)));

        // Re-record clean tap/fire at track 2.5 s.
        rec.push_audio(&silence(24_000 * 2), 48_000);
        rec.record_detector_fire(0.95);
        assert!(rec.record_tap("click"));

        let dir = rec.save_to_disk().unwrap();
        let json_text = std::fs::read_to_string(dir.join("session.json")).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&json_text).unwrap();
        assert_eq!(parsed["overwrite_count"], 1);
        assert_eq!(parsed["tap_count"], 2);
        assert_eq!(parsed["detector_count"], 2);
        assert_eq!(parsed["seeks"][0]["kind"], "rewind_overwrite");
        assert_eq!(parsed["seeks"][0]["replaced_taps"], 1);
        assert_eq!(parsed["seeks"][0]["replaced_detector_fires"], 1);
        let _ = std::fs::remove_dir_all(dir);
    }
}
