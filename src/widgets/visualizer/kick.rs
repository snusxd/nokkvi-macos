//! Kick-drum onset detector for Theater Mode's Cover Beat.
//!
//! The spectrum-wide beat pulse (`VisualizerState::current_beat_pulse`) reacts
//! to any transient (a snare, a hi-hat run, a vocal entry) and only runs in
//! the spectrum modes. A kick is narrower: a sharp jump of energy below
//! ~150 Hz. This detector reads the raw PCM the FFT worker drains, in every
//! mode (MilkDrop included), and fires once per kick:
//!
//! 1. **Band.** Mono, high-passed at [`HIGH_PASS_HZ`] (rumble, DC) and
//!    low-passed by a 6th-order Butterworth at [`LOW_PASS_HZ`] (a 220 Hz snare
//!    body sits ~27 dB down), and a kick must carry at least
//!    [`MIN_BAND_SHARE`] of the whole signal's energy on its own peak hop, so
//!    the snare's leftover and the hats never read as kicks.
//! 2. **Energy.** Mean square over a [`WINDOW_HOPS`] x [`HOP_SECS`] window
//!    (15 ms), advanced every hop (5 ms). The window spans at least one full
//!    energy-ripple period of a ~33 Hz fundamental (sin^2 ripples at 2f), so
//!    the energy does not wobble with the waveform's phase, and a decaying
//!    kick tail reads as a falling edge instead of a run of onset peaks.
//! 3. **Onset function.** Log-energy rise above the local recent minimum over
//!    the prior 2..=4 reference windows, half-wave rectified and
//!    loudness-independent, so a quiet intro and a loud drop both read their
//!    kicks. The log carries a dynamic floor (~16 dB below the running bass
//!    level, bounded by [`SILENCE`]), so a near-silent bump cannot read as a
//!    jump and ripple inside the running level cancels to ~0.
//! 4. **Adaptive threshold.** EMA mean + [`THRESHOLD_K`] EMA mean-absolute
//!    deviations of the onset function (about [`STATS_SECS`] of memory), with
//!    outlier clamping so a single huge transient cannot deafen the following
//!    beats; never below [`MIN_RISE`]. A busy bass line raises the bar, a
//!    sparse four-on-the-floor lowers it.
//! 5. **Peak picking.** Fires on the hop after a strict local maximum of the
//!    onset function (`prev_onset >= prev_prev_onset && prev_onset > onset`),
//!    entered on a rising edge, and only after the onset has fallen back to
//!    the threshold since the previous fire (`armed`), so a sustained
//!    above-threshold tail or a descending slope never re-triggers. The peak
//!    hop's own band energy, full-band energy, threshold and onset decide —
//!    not the hop after it. At most once per [`MIN_GAP_SECS`].
//! 6. **Tempo awareness.** A zero-allocation online IOI tracker keeps the last
//!    8 beat intervals in the musical 60-190 BPM range, folds ~2x intervals,
//!    and derives a consensus period and confidence (0..=1). The effective
//!    threshold is lowered (down to x0.80) inside the predicted beat window
//!    and raised (up to x1.35) in off-beat zones, weighted by confidence —
//!    but a beat never fires without a real audio onset clearing the
//!    threshold.
//! 7. **Strength.** `0.45..=1.0`, saturating: `(rise/threshold) / (1 +
//!    rise/threshold)` mapped into the range, so ghost kicks feel gentle and
//!    heavy kicks hit 1.0 without hard-clipping everything in between.

use std::{cmp::Ordering, f64::consts::PI};

const HIGH_PASS_HZ: f64 = 40.0;
const LOW_PASS_HZ: f64 = 125.0;
/// Snare/clap crack bandpass (isolates crisp wires/snap, rejects 8 kHz hats).
const CRACK_HIGH_PASS_HZ: f64 = 1_200.0;
const CRACK_LOW_PASS_HZ: f64 = 4_500.0;
/// Snare body bandpass (present in snares/claps, absent in pure hi-hats).
const BODY_HIGH_PASS_HZ: f64 = 150.0;
const BODY_LOW_PASS_HZ: f64 = 350.0;
/// One analysis hop (in seconds of audio; counted in stereo frames).
const HOP_SECS: f64 = 0.005;
/// Hops per energy window (15 ms at a 5 ms hop — spans a full ripple period
/// of sin²(2πft) down to ~33 Hz).
const WINDOW_HOPS: usize = 3;
/// About how much of the onset function the threshold statistics remember.
const STATS_SECS: f64 = 1.5;
/// Fast rise time constant for the running bass level (log-power domain).
const LEVEL_RISE_SECS: f64 = 0.25;
/// Moderate fall time constant for the running bass level (log-power domain).
const LEVEL_FALL_SECS: f64 = 1.2;
/// Slow song-level reference (fast rise 0.5 s, slow fall 18 s) so quiet
/// -20 dB bass rumble in drumless sections cannot masquerade as kicks, while
/// -10 dB breakdowns and naturally quiet songs still work cleanly.
const SONG_RISE_SECS: f64 = 0.5;
const SONG_FALL_SECS: f64 = 18.0;
/// Maximum drop below the song's recent bass level (power dB) a kick may sit.
const MAX_DROP_BELOW_SONG_DB: f64 = 14.5;
/// Time constant for the local bass bed (~120 ms) used to separate sharp
/// percussive kick impacts from sustained basslines.
const BED_SECS: f64 = 0.12;
/// Decay time constant for the running peak-onset tracker (~2.5 s) so real
/// kicks set the bar above weaker bassline note attacks, while breakdowns
/// still adapt cleanly.
const PEAK_DECAY_SECS: f64 = 2.5;
/// Candidate peaks must reach at least this share of the running kick peak
/// onset to fire (rejects bassline plucks sitting at 25–40% of kick strength).
const PEAK_SHARE: f64 = 0.45;
/// Standard deviations above the mean the onset must clear (clamped variance
/// so a single huge drop cannot explode the bar).
const THRESHOLD_STDS: f64 = 1.8;
/// The smallest sharp 10 ms log-power rise that may count as a kick (~+2.5 dB
/// in 10 ms; rejects slow bass swells and vibrato while catching compressed
/// kicks).
const MIN_RISE: f64 = 0.58;
/// A kick's peak band energy must exceed the local 120 ms bass bed by at least
/// this factor (percussive crest; sustained/rolling basslines hover near ~1.0–1.3x).
const MIN_CREST: f64 = 1.45;
/// The band's least share of the full signal's energy for a kick (a kick
/// carries >=3% even under dense horns/vocals; a 220 Hz snare leftover is ~0.2%).
const MIN_BAND_SHARE: f64 = 0.03;
/// Snare/clap backbeat thresholds (only active on metric beats once tempo locks).
const SNARE_MIN_RISE: f64 = 0.70;
const SNARE_MIN_CREST: f64 = 1.55;
const SNARE_BODY_RATIO: f64 = 0.12;
const SNARE_STRENGTH_MAX: f32 = 0.82;
/// The log-power floor sits this many dB below the running log-power level
/// (power dB: 10·log10).
const LOG_FLOOR_DB: f64 = 16.0;
/// Below this mean square (about -70 dBFS) the band is silence.
const SILENCE: f64 = 1e-7;
/// The shortest gap between two kicks (220 ms ≈ 272 BPM max; blocks 16th-note
/// basslines and bass bounces while still allowing double kicks).
const MIN_GAP_SECS: f64 = 0.22;
/// Strength range of a fired kick.
const STRENGTH_MIN: f32 = 0.45;
/// Smallest tempo period the tracker accepts (190 BPM ≈ 0.315 s).
const TEMPO_MIN_SECS: f64 = 0.315;
/// Largest tempo period the tracker accepts (60 BPM = 1.0 s).
const TEMPO_MAX_SECS: f64 = 1.0;
/// Beat intervals within this fraction of twice the estimate are folded in half.
const DOUBLE_INTERVAL_TOL: f64 = 0.15;
/// Intervals within this fraction of the median count toward the consensus.
const CONSENSUS_TOL: f64 = 0.12;
/// How many recent intervals must agree before the tempo estimate is trusted.
const MIN_CONSENSUS_INTERVALS: usize = 3;
/// Ring of recent beat intervals.
const INTERVAL_RING: usize = 8;
/// Ring of per-hop energies (must exceed the longest lookback used below).
const RING: usize = 16;
/// Sharp attack lookback (2 hops = 10 ms) so only steep drum impacts score
/// high, not gradual 20–40 ms bass swells.
const ATTACK_HOPS: usize = 2;

/// A transposed direct form II biquad.
#[derive(Debug, Clone, Copy, Default)]
struct Biquad {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
    z1: f64,
    z2: f64,
}

impl Biquad {
    /// RBJ cookbook low- or high-pass at `hz` with quality `q`.
    fn new(rate: f64, hz: f64, q: f64, high: bool) -> Self {
        let w0 = 2.0 * PI * (hz / rate).min(0.49);
        let (sin, cos) = w0.sin_cos();
        let alpha = sin / (2.0 * q);
        let a0 = 1.0 + alpha;
        let (b0, b1, b2) = if high {
            ((1.0 + cos) / 2.0, -(1.0 + cos), (1.0 + cos) / 2.0)
        } else {
            ((1.0 - cos) / 2.0, 1.0 - cos, (1.0 - cos) / 2.0)
        };
        Self {
            b0: b0 / a0,
            b1: b1 / a0,
            b2: b2 / a0,
            a1: -2.0 * cos / a0,
            a2: (1.0 - alpha) / a0,
            z1: 0.0,
            z2: 0.0,
        }
    }

    fn run(&mut self, x: f64) -> f64 {
        let y = self.b0 * x + self.z1;
        self.z1 = self.b1 * x - self.a1 * y + self.z2;
        self.z2 = self.b2 * x - self.a2 * y;
        y
    }
}

/// See the module docs. Fed interleaved stereo in `-1.0..=1.0`.
pub(crate) struct KickDetector {
    rate: u32,
    filters: [Biquad; 4],
    /// Snare/clap crack band (1.2–4.5 kHz) and snare body band (150–350 Hz).
    crack_filters: [Biquad; 2],
    body_filters: [Biquad; 2],
    hop_len: usize,
    hop_fill: usize,
    hop_sum: f64,
    /// The full signal's energy over the same hop.
    hop_full: f64,
    hop_crack: f64,
    hop_body: f64,
    /// Per-hop band energies, newest at slot (hop_count - 1) % RING.
    band: [f64; RING],
    /// Per-hop full-signal energies, same indexing.
    full: [f64; RING],
    crack: [f64; RING],
    body: [f64; RING],
    hop_count: usize,
    /// Natural log of the running band energy (asymmetric adaptation).
    log_level: f64,
    /// Slow song-level bass reference (fast rise, 18 s fall) to reject quiet
    /// bass rumble in drumless sections.
    song_log_level: f64,
    /// Short-term (~120 ms) local bass energy bed for percussive crest check.
    bed: f64,
    /// Running peak kick onset (fast rise, slow decay) so basslines sitting
    /// well below the kick's impact strength are rejected.
    peak_onset: f64,
    mean: f64,
    var: f64,
    onset: f64,
    prev_onset: f64,
    prev_prev_onset: f64,
    /// The previous hop's own band energy, full energy, bass bed and threshold
    /// — captured each hop so a confirmed peak fires on *its own* values, never
    /// the hop after it and never a stale candidate.
    prev_band: f64,
    prev_full: f64,
    prev_bed: f64,
    prev_threshold: f64,
    /// Snare/clap backbeat tracking state (mirrors the kick peak picker).
    crack_log_level: f64,
    crack_bed: f64,
    crack_onset: f64,
    prev_crack_onset: f64,
    prev_prev_crack_onset: f64,
    prev_crack_band: f64,
    prev_crack_bed: f64,
    prev_body_band: f64,
    crack_rising: bool,
    crack_armed: bool,
    /// True while the onset function was climbing (set at the end of each
    /// hop, read on the next hop as "was the previous hop climbing").
    rising: bool,
    /// True once the onset has fallen back to (or below) the threshold since
    /// the last fire, so a sustained above-threshold tail (a kick's decay or
    /// a bass bounce) can never re-arm a peak until the level actually
    /// resets.
    armed: bool,
    hops_since_kick: usize,
    /// Beat intervals (seconds) in arrival order, wrapped by intervals_head.
    intervals: [f64; INTERVAL_RING],
    intervals_head: usize,
    intervals_count: usize,
    est_period: f64,
    confidence: f64,
    last_kick_hop: usize,
    stats_alpha: f64,
    level_rise_alpha: f64,
    level_fall_alpha: f64,
    song_rise_alpha: f64,
    song_fall_alpha: f64,
    bed_alpha: f64,
    peak_decay: f64,
    min_gap_hops: usize,
}

impl KickDetector {
    pub(crate) fn new(rate: u32) -> Self {
        let r = f64::from(rate.max(8_000));
        let hop_len = (r * HOP_SECS).round().max(1.0) as usize;
        let log_silence = SILENCE.ln();
        let q_bw = std::f64::consts::FRAC_1_SQRT_2;
        Self {
            rate,
            filters: [
                Biquad::new(r, HIGH_PASS_HZ, q_bw, true),
                // A 6th-order Butterworth is three biquads at these Qs.
                Biquad::new(r, LOW_PASS_HZ, 0.517_638_1, false),
                Biquad::new(r, LOW_PASS_HZ, q_bw, false),
                Biquad::new(r, LOW_PASS_HZ, 1.931_851_7, false),
            ],
            crack_filters: [
                Biquad::new(r, CRACK_HIGH_PASS_HZ, q_bw, true),
                Biquad::new(r, CRACK_LOW_PASS_HZ, q_bw, false),
            ],
            body_filters: [
                Biquad::new(r, BODY_HIGH_PASS_HZ, q_bw, true),
                Biquad::new(r, BODY_LOW_PASS_HZ, q_bw, false),
            ],
            hop_len,
            hop_fill: 0,
            hop_sum: 0.0,
            hop_full: 0.0,
            hop_crack: 0.0,
            hop_body: 0.0,
            band: [0.0; RING],
            full: [0.0; RING],
            crack: [0.0; RING],
            body: [0.0; RING],
            hop_count: 0,
            log_level: log_silence,
            song_log_level: log_silence,
            bed: 0.0,
            peak_onset: 0.0,
            mean: 0.0,
            var: 0.0,
            onset: 0.0,
            prev_onset: 0.0,
            prev_prev_onset: 0.0,
            prev_band: 0.0,
            prev_full: 0.0,
            prev_bed: 0.0,
            prev_threshold: MIN_RISE,
            crack_log_level: log_silence,
            crack_bed: 0.0,
            crack_onset: 0.0,
            prev_crack_onset: 0.0,
            prev_prev_crack_onset: 0.0,
            prev_crack_band: 0.0,
            prev_crack_bed: 0.0,
            prev_body_band: 0.0,
            crack_rising: false,
            crack_armed: true,
            rising: false,
            armed: true,
            hops_since_kick: usize::MAX / 2,
            intervals: [0.0; INTERVAL_RING],
            intervals_head: 0,
            intervals_count: 0,
            est_period: 0.0,
            confidence: 0.0,
            last_kick_hop: 0,
            stats_alpha: HOP_SECS / STATS_SECS,
            level_rise_alpha: HOP_SECS / LEVEL_RISE_SECS,
            level_fall_alpha: HOP_SECS / LEVEL_FALL_SECS,
            song_rise_alpha: HOP_SECS / SONG_RISE_SECS,
            song_fall_alpha: HOP_SECS / SONG_FALL_SECS,
            bed_alpha: HOP_SECS / BED_SECS,
            peak_decay: (-HOP_SECS / PEAK_DECAY_SECS).exp(),
            min_gap_hops: (MIN_GAP_SECS / HOP_SECS).round() as usize,
        }
    }

    /// The stream rate this detector was built for.
    pub(crate) fn rate(&self) -> u32 {
        self.rate
    }

    /// Forget the signal history (a track change), keeping the rate.
    pub(crate) fn reset(&mut self) {
        *self = Self::new(self.rate);
    }

    /// Run interleaved stereo through the detector. Returns the strength of
    /// the strongest kick that fired in it, if any.
    pub(crate) fn push_stereo(&mut self, samples: impl Iterator<Item = f32>) -> Option<f32> {
        let mut fired: Option<f32> = None;
        let mut left: Option<f32> = None;
        for s in samples {
            let Some(l) = left.take() else {
                left = Some(s);
                continue;
            };
            let raw = f64::from(l + s) * 0.5;
            self.hop_full += raw * raw;
            let mut x = raw;
            for f in &mut self.filters {
                x = f.run(x);
            }
            self.hop_sum += x * x;

            let mut xc = raw;
            for f in &mut self.crack_filters {
                xc = f.run(xc);
            }
            self.hop_crack += xc * xc;

            let mut xb = raw;
            for f in &mut self.body_filters {
                xb = f.run(xb);
            }
            self.hop_body += xb * xb;

            self.hop_fill += 1;
            if self.hop_fill >= self.hop_len {
                let n = self.hop_fill as f64;
                let energy = self.hop_sum / n;
                let full = self.hop_full / n;
                let crack = self.hop_crack / n;
                let body = self.hop_body / n;
                self.hop_sum = 0.0;
                self.hop_full = 0.0;
                self.hop_crack = 0.0;
                self.hop_body = 0.0;
                self.hop_fill = 0;
                if let Some(strength) = self.hop(energy, full, crack, body) {
                    fired = Some(fired.map_or(strength, |f| f.max(strength)));
                }
            }
        }
        fired
    }

    /// Mean of the `WINDOW_HOPS` entries in `ring` ending `k` hops back.
    fn ring_window(ring: &[f64; RING], h: usize, k: usize) -> f64 {
        let mut s = 0.0;
        for j in 0..WINDOW_HOPS {
            s += ring[(h - 1 - (k + j)) % RING];
        }
        s / WINDOW_HOPS as f64
    }

    /// One hop's band energies in; a beat's strength out on the hop it fires.
    fn hop(&mut self, energy: f64, full: f64, crack: f64, body: f64) -> Option<f32> {
        self.hop_count += 1;
        let h = self.hop_count;
        let slot = (h - 1) % RING;
        self.band[slot] = energy;
        self.full[slot] = full;
        self.crack[slot] = crack;
        self.body[slot] = body;
        self.hops_since_kick = self.hops_since_kick.saturating_add(1);

        // Need enough history to form W_h and W_{h - ATTACK_HOPS}.
        if h - 1 < ATTACK_HOPS + WINDOW_HOPS {
            return None;
        }

        let now_band = Self::ring_window(&self.band, h, 0);
        let now_full = Self::ring_window(&self.full, h, 0);
        let now_crack = Self::ring_window(&self.crack, h, 0);
        let now_body = Self::ring_window(&self.body, h, 0);

        let floor_nepers = LOG_FLOOR_DB * std::f64::consts::LN_10 / 10.0;
        let log_floor = (self.log_level - floor_nepers).max(SILENCE.ln());
        let log_now = now_band.max(SILENCE).ln().max(log_floor);
        // Sharp 10 ms attack derivative: real kick impacts jump steeply over
        // 10 ms, whereas sustained bass notes and slow synth swells rise gently.
        // Clamped to `floor_nepers` so a cold start from digital silence never
        // produces a 14-neper spike that inflates `peak_onset` and `var`.
        let log_prev = Self::ring_window(&self.band, h, ATTACK_HOPS)
            .max(SILENCE)
            .ln()
            .max(log_floor);
        self.onset = (log_now - log_prev).clamp(0.0, floor_nepers);

        // Snare/clap crack onset (1.2–4.5 kHz, 10 ms sharp rise).
        let crack_floor = (self.crack_log_level - floor_nepers).max(SILENCE.ln());
        let log_crack_now = now_crack.max(SILENCE).ln().max(crack_floor);
        let log_crack_prev = Self::ring_window(&self.crack, h, ATTACK_HOPS)
            .max(SILENCE)
            .ln()
            .max(crack_floor);
        self.crack_onset = (log_crack_now - log_crack_prev).clamp(0.0, floor_nepers);

        // Snapshot local 120 ms beds before updating them with this hop so the
        // drum's own impulse doesn't inflate its own bed comparison.
        let bed_before = self.bed;
        self.bed += self.bed_alpha * (now_band - self.bed);
        let crack_bed_before = self.crack_bed;
        self.crack_bed += self.bed_alpha * (now_crack - self.crack_bed);

        // Running bass level, asymmetric: fast rise, moderate fall. On the
        // first non-silent audio after silence/reset, jump straight to `log_now`
        // instead of taking seconds to climb out of `-70 dBFS`.
        if now_band > SILENCE && self.log_level <= SILENCE.ln() + 0.5 {
            self.log_level = now_band.ln();
        } else {
            let level_alpha = if log_now > self.log_level {
                self.level_rise_alpha
            } else {
                self.level_fall_alpha
            };
            self.log_level += level_alpha * (log_now - self.log_level);
        }

        // Slow song-level bass reference: rejects quiet -20 dB bass rumble in
        // drumless intros/interludes while keeping -10 dB breakdowns alive.
        if now_band > SILENCE && self.song_log_level <= SILENCE.ln() + 0.5 {
            self.song_log_level = now_band.ln();
        } else if now_band > SILENCE {
            let raw_log = now_band.ln();
            let alpha = if raw_log > self.song_log_level {
                self.song_rise_alpha
            } else {
                self.song_fall_alpha
            };
            self.song_log_level += alpha * (raw_log - self.song_log_level);
        }

        if now_crack > SILENCE && self.crack_log_level <= SILENCE.ln() + 0.5 {
            self.crack_log_level = now_crack.ln();
        } else {
            let alpha = if log_crack_now > self.crack_log_level {
                self.level_rise_alpha
            } else {
                self.level_fall_alpha
            };
            self.crack_log_level += alpha * (log_crack_now - self.crack_log_level);
        }

        // Decay running peak kick onset gently so breakdowns adapt without
        // letting weaker bassline notes pass during a groove.
        self.peak_onset *= self.peak_decay;

        // Adaptive threshold: clamped-std statistics + peak-onset relative
        // gate + hard minimum rise.
        let stat_threshold = self.mean + THRESHOLD_STDS * self.var.sqrt();
        let peak_threshold = self.peak_onset * PEAK_SHARE;
        let threshold = stat_threshold.max(peak_threshold).max(MIN_RISE);
        // Phase-weighted modulation: lower inside the predicted beat window
        // (and after one missed beat), higher in off-beat gaps. Never fires
        // without a real onset.
        let phase = if self.est_period > 0.0 {
            self.hops_since_kick as f64 * HOP_SECS / self.est_period
        } else {
            0.0
        };
        let mult = if (0.82..=1.18).contains(&phase) || (1.82..=2.18).contains(&phase) {
            0.85
        } else if (0.15..0.38).contains(&phase) || (0.62..0.78).contains(&phase) {
            1.35
        } else if (0.38..0.62).contains(&phase) {
            1.15
        } else {
            1.0
        };
        let effective_threshold =
            (threshold * (1.0 + self.confidence * (mult - 1.0))).max(MIN_RISE);

        let min_song_log =
            self.song_log_level - MAX_DROP_BELOW_SONG_DB * std::f64::consts::LN_10 / 10.0;

        let mut fired = None;
        // 1. Primary path: Kick drum (40–125 Hz) peak.
        if self.armed
            && self.rising
            && self.prev_onset >= self.prev_prev_onset
            && self.prev_onset > self.onset
            && self.hops_since_kick >= self.min_gap_hops
            && self.prev_onset > self.prev_threshold
            && self.prev_band > SILENCE
            && self.prev_band.ln() >= min_song_log
            && self.prev_band > self.prev_bed * MIN_CREST
            && self.prev_band > self.prev_full * MIN_BAND_SHARE
        {
            let over = (self.prev_onset - self.prev_threshold) / self.prev_threshold.max(MIN_RISE);
            let t = ((over / (over + 1.0)).clamp(0.0, 1.0)) as f32;
            let strength = STRENGTH_MIN + (1.0 - STRENGTH_MIN) * t;
            self.hops_since_kick = 0;
            self.armed = false;
            // Smoothly track typical kick onset strength (not a single cold-start
            // spike) so basslines stay below `PEAK_SHARE * peak_onset` while
            // compressed/low-contrast kicks still register immediately.
            self.peak_onset = if self.peak_onset == 0.0 {
                self.prev_onset * 0.5
            } else {
                self.peak_onset + 0.45 * (self.prev_onset - self.peak_onset)
            };
            self.record_interval();
            fired = Some(strength);
        }

        // 2. Backbeat path: Snare / clap (beats 2 & 4 in kick-snare grooves).
        // Only active once a groove is locked (`confidence >= 0.30`) and the
        // transient lands on a predicted beat (`phase` near 0.5, 1.0, or 2.0),
        // requiring both crisp 1.2–4.5 kHz crack AND 150–350 Hz snare body so
        // pure hi-hats and vocals never fire.
        let on_backbeat_grid = self.confidence >= 0.30
            && self.est_period > 0.0
            && ((0.80..=1.20).contains(&phase)
                || (1.80..=2.20).contains(&phase)
                || (self.est_period >= 0.65 && (0.42..=0.58).contains(&phase)));
        if fired.is_none()
            && on_backbeat_grid
            && self.crack_armed
            && self.crack_rising
            && self.prev_crack_onset >= self.prev_prev_crack_onset
            && self.prev_crack_onset > self.crack_onset
            && self.hops_since_kick >= self.min_gap_hops
            && self.prev_crack_onset > SNARE_MIN_RISE
            && self.prev_crack_band > SILENCE * 10.0
            && self.prev_crack_band > self.prev_full * 0.015
            && self.prev_crack_band > self.prev_crack_bed * SNARE_MIN_CREST
            && self.prev_body_band > SILENCE * 10.0
            && self.prev_body_band > self.prev_crack_band * SNARE_BODY_RATIO
        {
            let over = (self.prev_crack_onset - SNARE_MIN_RISE) / SNARE_MIN_RISE;
            let t = ((over / (over + 1.0)).clamp(0.0, 1.0)) as f32;
            let strength = STRENGTH_MIN + (SNARE_STRENGTH_MAX - STRENGTH_MIN) * t;
            self.hops_since_kick = 0;
            self.crack_armed = false;
            self.record_interval();
            fired = Some(strength);
        }

        // Re-arm only once the onset has actually come back down to the
        // threshold; a sustained above-threshold tail never re-arms.
        if self.onset <= effective_threshold {
            self.armed = true;
        }
        if self.crack_onset <= SNARE_MIN_RISE {
            self.crack_armed = true;
        }

        // Remember this hop's own values for the next hop's peak decision
        // (the peak is always confirmed one hop late, on the hop after it).
        self.prev_band = now_band;
        self.prev_full = now_full;
        self.prev_bed = bed_before;
        self.prev_threshold = effective_threshold;

        self.prev_crack_band = now_crack;
        self.prev_crack_bed = crack_bed_before;
        self.prev_body_band = now_body;

        // Preserve `rising` across a flat top (e.g. clamped onset) so a 2-hop
        // plateau still fires once when it drops, while a descending slope
        // immediately clears `rising`.
        if self.onset > self.prev_onset {
            self.rising = true;
        } else if self.onset < self.prev_onset {
            self.rising = false;
        }
        self.prev_prev_onset = self.prev_onset;
        self.prev_onset = self.onset;

        if self.crack_onset > self.prev_crack_onset {
            self.crack_rising = true;
        } else if self.crack_onset < self.prev_crack_onset {
            self.crack_rising = false;
        }
        self.prev_prev_crack_onset = self.prev_crack_onset;
        self.prev_crack_onset = self.crack_onset;

        // Confidence decays toward 0 once we are silent past 2.5x the period.
        if self.est_period > 0.0 && self.hops_since_kick as f64 * HOP_SECS > 2.5 * self.est_period {
            self.confidence = (self.confidence * 0.97).max(0.0);
        }

        // Statistics after the decision, so a kick does not raise its own bar,
        // with outlier clamping so one huge transient cannot blow up variance.
        let std_floor = self.var.sqrt().max(MIN_RISE);
        let cap = 3.5 * std_floor;
        let delta = (self.onset - self.mean).clamp(-cap, cap);
        self.mean += self.stats_alpha * delta;
        self.var = (1.0 - self.stats_alpha) * (self.var + self.stats_alpha * delta * delta);

        fired
    }

    /// Fold the inter-onset interval into the tempo ring and recompute the
    /// consensus period and confidence.
    fn record_interval(&mut self) {
        let dt = (self.hop_count - self.last_kick_hop) as f64 * HOP_SECS;
        self.last_kick_hop = self.hop_count;
        let folded = if self.est_period > 0.0
            && (dt / (2.0 * self.est_period) - 1.0).abs() <= DOUBLE_INTERVAL_TOL
        {
            dt / 2.0
        } else {
            dt
        };
        if folded < TEMPO_MIN_SECS || folded > TEMPO_MAX_SECS {
            return;
        }
        self.intervals[self.intervals_head] = folded;
        self.intervals_head = (self.intervals_head + 1) % INTERVAL_RING;
        self.intervals_count = (self.intervals_count + 1).min(INTERVAL_RING);
        if self.intervals_count < MIN_CONSENSUS_INTERVALS {
            self.confidence = 0.0;
            return;
        }
        let mut buf = [0.0f64; INTERVAL_RING];
        let n = self.intervals_count;
        for i in 0..n {
            buf[i] =
                self.intervals[(self.intervals_head + INTERVAL_RING - (i + 1)) % INTERVAL_RING];
        }
        buf[..n].sort_by(|a, b| {
            if a < b {
                Ordering::Less
            } else if a > b {
                Ordering::Greater
            } else {
                Ordering::Equal
            }
        });
        let median = buf[n / 2];
        let agree = buf[..n]
            .iter()
            .filter(|&&v| (v - median).abs() <= CONSENSUS_TOL * median)
            .count();
        self.est_period = median;
        self.confidence = (agree as f64 / n as f64).clamp(0.0, 1.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 48_000;

    /// `secs` of mono rendered `f` duplicated to interleaved stereo.
    fn render(secs: f64, f: impl Fn(f64) -> f64) -> Vec<f32> {
        let n = (secs * f64::from(RATE)) as usize;
        let mut out = Vec::with_capacity(n * 2);
        for i in 0..n {
            let s = f(i as f64 / f64::from(RATE)) as f32;
            out.push(s);
            out.push(s);
        }
        out
    }

    /// A synthetic kick: a 55 Hz sine with a pitch drop and a fast decay.
    fn kick(t: f64) -> f64 {
        if t < 0.0 {
            return 0.0;
        }
        let freq = 55.0 + 90.0 * (-t * 40.0).exp();
        (2.0 * PI * freq * t).sin() * (-t * 9.0).exp() * 0.8
    }

    fn track(secs: f64, period: f64, bed: impl Fn(f64) -> f64) -> Vec<f32> {
        render(secs, |t| kick(t % period) + bed(t))
    }

    fn fire_times(samples: &[f32]) -> Vec<f64> {
        let mut d = KickDetector::new(RATE);
        let chunk = (RATE as usize * 2) / 60;
        let mut times = Vec::new();
        for (i, c) in samples.chunks(chunk).enumerate() {
            if d.push_stereo(c.iter().copied()).is_some() {
                times.push((i * chunk) as f64 / 2.0 / f64::from(RATE));
            }
        }
        times
    }

    fn fire_strengths(samples: &[f32]) -> Vec<f32> {
        let mut d = KickDetector::new(RATE);
        let chunk = (RATE as usize * 2) / 60;
        let mut out = Vec::new();
        for c in samples.chunks(chunk) {
            if let Some(s) = d.push_stereo(c.iter().copied()) {
                out.push(s);
            }
        }
        out
    }

    #[test]
    fn fires_once_per_kick_on_a_four_on_the_floor() {
        let times = fire_times(&track(6.0, 0.5, |_| 0.0));
        assert!(
            (11..=12).contains(&times.len()),
            "about one fire per kick, got {times:?}"
        );
        for pair in times.windows(2) {
            let gap = pair[1] - pair[0];
            assert!(
                (0.45..0.55).contains(&gap),
                "fires sit on the beat: {times:?}"
            );
        }
    }

    #[test]
    fn ignores_hats_and_snares_above_the_bass() {
        let times = fire_times(&render(4.0, |t| {
            let hat_t = t % 0.125;
            let snare_t = (t + 0.25) % 0.5;
            (2.0 * PI * 8_000.0 * t).sin() * (-hat_t * 60.0).exp() * 0.5
                + (2.0 * PI * 220.0 * t).sin() * (-snare_t * 20.0).exp() * 0.5
        }));
        assert!(times.len() <= 1, "no kicks in hats and snares: {times:?}");
    }

    #[test]
    fn a_steady_bass_note_is_no_kick() {
        let times = fire_times(&render(4.0, |t| (2.0 * PI * 60.0 * t).sin() * 0.5));
        assert!(
            times.len() <= 1,
            "a held note fires at most its start: {times:?}"
        );
    }

    #[test]
    fn reads_quiet_kicks_as_well_as_loud_ones() {
        let quiet: Vec<f32> = track(4.0, 0.5, |_| 0.0).iter().map(|s| s * 0.03).collect();
        let times = fire_times(&quiet);
        assert!(times.len() >= 6, "a -30 dB kick still fires: {times:?}");
    }

    #[test]
    fn silence_never_fires() {
        assert!(fire_times(&render(2.0, |_| 0.0)).is_empty());
    }

    #[test]
    fn kicks_over_a_busy_mix_still_fire() {
        let times = fire_times(&track(6.0, 0.5, |t| {
            (2.0 * PI * 440.0 * t).sin() * 0.2
                + (2.0 * PI * 660.0 * t).sin() * 0.15
                + (2.0 * PI * 9_000.0 * t).sin() * (-(t % 0.125) * 60.0).exp() * 0.3
        }));
        assert!(times.len() >= 10, "kicks fire through the mix: {times:?}");
    }

    #[test]
    fn strength_stays_in_range() {
        let mut d = KickDetector::new(RATE);
        let samples = track(3.0, 0.5, |_| 0.0);
        for c in samples.chunks(1600) {
            if let Some(s) = d.push_stereo(c.iter().copied()) {
                assert!((STRENGTH_MIN..=1.0).contains(&s), "strength {s}");
            }
        }
    }

    #[test]
    fn loud_drop_then_breakdown_does_not_starve() {
        let loud = track(2.0, 0.5, |t| (2.0 * PI * 200.0 * t).sin() * 0.5);
        let quiet: Vec<f32> = track(3.0, 0.5, |t| (2.0 * PI * 200.0 * t).sin() * 0.5)
            .iter()
            .map(|s| s * 0.316)
            .collect();
        let mut mix = loud;
        mix.extend(quiet);
        let times = fire_times(&mix);
        assert!(
            times.len() >= 8,
            "kicks keep firing after the drop: {times:?}"
        );
    }

    #[test]
    fn kicks_over_a_sustained_808_still_fire() {
        let times = fire_times(&track(6.0, 0.5, |t| (2.0 * PI * 55.0 * t).sin() * 0.5));
        assert!(times.len() >= 10, "kicks fire over the 808: {times:?}");
    }

    #[test]
    fn brickwall_compressed_low_contrast_kicks_still_fire() {
        // A continuous low bed (compression makeup) with kicks riding on top:
        // the kick is only modestly above the bed, so the onset rise is small
        // but must still register.
        let times = fire_times(&render(6.0, |t| {
            let bed = (2.0 * PI * 60.0 * t).sin() * 0.25;
            bed + kick(t % 0.5) * 0.5
        }));
        assert!(times.len() >= 8, "low-contrast kicks still fire: {times:?}");
    }

    #[test]
    fn no_double_trigger_on_descending_slope_after_gated_peak() {
        let times = fire_times(&render(3.0, |t| {
            let k = kick(t % 0.5);
            let ramp = (1.0 - t.min(0.4) / 0.4).max(0.0) * 0.4;
            k + ramp
        }));
        for pair in times.windows(2) {
            let gap = pair[1] - pair[0];
            assert!(
                gap > 0.14,
                "no double-trigger within the refractory gap: {times:?}"
            );
        }
        assert!(times.len() >= 4, "still fires the real kicks: {times:?}");
    }

    #[test]
    fn tempo_change_relocks_cleanly() {
        let mut acc: Vec<f32> = render(3.0, |t| kick(t % 0.6));
        let fast: Vec<f32> = render(3.0, |t| kick(t % 0.428_571));
        acc.extend(fast);
        let times = fire_times(&acc);
        let mut fast_gaps = Vec::new();
        for pair in times.windows(2) {
            let gap = pair[1] - pair[0];
            if gap < 0.5 {
                fast_gaps.push(gap);
            }
        }
        assert!(
            !fast_gaps.is_empty() && fast_gaps.iter().all(|&g| (0.40..0.50).contains(&g)),
            "re-locks to the faster tempo: {times:?}"
        );
    }

    #[test]
    fn heavy_kicks_louder_than_soft_ones() {
        // Within the same track, alternating heavy downbeats (1.0) and softer
        // ghost kicks (0.28) over a light bed: heavy kicks must produce a
        // stronger beat pulse than ghost kicks.
        let mix = render(6.0, |t| {
            let beat_idx = (t / 0.5).floor() as usize;
            let amp = if beat_idx.is_multiple_of(2) {
                1.0
            } else {
                0.28
            };
            let bed = (2.0 * PI * 60.0 * t).sin() * 0.08;
            kick(t % 0.5) * amp + bed
        });
        let strengths = fire_strengths(&mix);
        assert!(
            strengths.len() >= 8,
            "both heavy and ghost kicks fire: {strengths:?}"
        );
        let min_s = strengths.iter().copied().fold(f32::INFINITY, f32::min);
        let max_s = strengths.iter().copied().fold(0.0f32, f32::max);
        assert!(
            max_s > min_s + 0.05,
            "heavy kicks hit harder than ghost kicks ({max_s} vs {min_s}): {strengths:?}"
        );
        assert!(
            (STRENGTH_MIN..=1.0).contains(&max_s) && (STRENGTH_MIN..=1.0).contains(&min_s),
            "strengths stay in range: {strengths:?}"
        );
    }

    #[test]
    fn tempo_tracker_locks_onto_true_beat_period() {
        let mut d = KickDetector::new(RATE);
        let samples = track(6.0, 0.5, |_| 0.0);
        let chunk = (RATE as usize * 2) / 60;
        for c in samples.chunks(chunk) {
            let _ = d.push_stereo(c.iter().copied());
        }
        assert!(
            (d.est_period - 0.5).abs() < 0.03,
            "expected ~0.5 s period for 120 BPM, got {:.4} s",
            d.est_period
        );
        assert!(
            d.confidence >= 0.8,
            "expected high tempo confidence, got {:.2}",
            d.confidence
        );
    }

    #[test]
    fn locks_onto_kick_drum_and_ignores_eighth_note_bassline() {
        // 120 BPM kicks (every 0.5 s) plus a plucked 8th-note bassline (every
        // 0.25 s, softer attack / longer sustain in 70-100 Hz). Must lock onto
        // the kick drum (~11-12 fires at ~0.5 s), NOT every bass note (~24).
        let times = fire_times(&render(6.0, |t| {
            let k = kick(t % 0.5);
            let note_t = t % 0.25;
            let note_idx = (t / 0.25).floor() as usize;
            let freq = [73.4, 82.4, 98.0, 87.3][note_idx % 4];
            // Bass guitar / synth bass envelope: 18 ms attack, long sustain.
            let attack = (note_t / 0.018).min(1.0);
            let bass = (2.0 * PI * freq * t).sin() * attack * (-note_t * 2.5).exp() * 0.40;
            k + bass
        }));
        assert!(
            (10..=13).contains(&times.len()),
            "should fire on kicks (~12), not every bassline note: {times:?}"
        );
        for pair in times.windows(2) {
            let gap = pair[1] - pair[0];
            assert!(
                (0.42..0.58).contains(&gap),
                "gaps should follow the 0.5 s kick, not the 0.25 s bassline: {times:?}"
            );
        }
    }

    #[test]
    fn ignores_rolling_synth_bass_with_no_kick() {
        // A rolling 8th-note synth bassline (65-95 Hz) with smooth 25 ms
        // attack and no kick drum: should not machine-gun beat triggers.
        let times = fire_times(&render(4.0, |t| {
            let note_t = t % 0.25;
            let note_idx = (t / 0.25).floor() as usize;
            let freq = [65.4, 73.4, 82.4, 92.5][note_idx % 4];
            let attack = (note_t / 0.025).min(1.0);
            (2.0 * PI * freq * t).sin() * attack * (-note_t * 1.8).exp() * 0.45
        }));
        assert!(
            times.len() <= 2,
            "rolling synth bass without kick should not trigger beats: {times:?}"
        );
    }

    #[test]
    fn rejects_quiet_bass_rumble_after_loud_kicks() {
        // 3 s of full-level kicks, followed by 3 s of -20 dB quiet bass plucks
        // (0.10 amplitude = -20 dB power). Song-relative gate must suppress
        // the quiet bass section.
        let mut mix = track(3.0, 0.5, |_| 0.0);
        let quiet_bass = render(3.0, |t| {
            let note_t = t % 0.5;
            (2.0 * PI * 60.0 * t).sin() * (-note_t * 6.0).exp() * 0.08
        });
        mix.extend(quiet_bass);
        let times = fire_times(&mix);
        let late_fires: Vec<f64> = times.into_iter().filter(|&t| t > 3.2).collect();
        assert!(
            late_fires.len() <= 1,
            "quiet -20 dB bass rumble after loud kicks should not fire: {late_fires:?}"
        );
    }

    #[test]
    fn tracks_kick_snare_backbeat_in_groove() {
        // 120 BPM (0.5 s per beat): 4-on-the-floor kicks for 2 s to lock tempo,
        // then Kick on beats 1 & 3 and realistic Snare (200 Hz body + 2.2 kHz
        // crack) on beats 2 & 4 for 4 s. Both kicks and snares should fire!
        let mix = render(6.0, |t| {
            let beat = (t / 0.5).floor() as usize;
            let bt = t % 0.5;
            if t < 2.0 || beat.is_multiple_of(2) {
                kick(bt)
            } else {
                let body = (2.0 * PI * 200.0 * t).sin() * (-bt * 18.0).exp() * 0.45;
                let crack = ((2.0 * PI * 2_200.0 * t).sin() + 0.7 * (2.0 * PI * 3_100.0 * t).sin())
                    * (-bt * 35.0).exp()
                    * 0.35;
                body + crack
            }
        });
        let times = fire_times(&mix);
        assert!(
            (10..=13).contains(&times.len()),
            "should fire on both kicks and backbeat snares (~12 beats): {times:?}"
        );
    }

    /// Optional offline benchmark against a Beat Debug session directory
    /// (`BEAT_DEBUG_DIR=/path/to/session cargo test -p nokkvi bench_beat_debug_session -- --ignored --nocapture`).
    #[test]
    #[ignore = "reads local BEAT_DEBUG_DIR recording when explicitly invoked"]
    fn bench_beat_debug_session() {
        let dir = std::env::var("BEAT_DEBUG_DIR").expect("set BEAT_DEBUG_DIR");
        let json_text = std::fs::read_to_string(format!("{dir}/session.json")).unwrap();
        let sess: serde_json::Value = serde_json::from_str(&json_text).unwrap();
        let sr = sess["sample_rate"].as_u64().unwrap() as u32;
        let taps: Vec<f64> = sess["user_taps"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["audio_secs"].as_f64().unwrap())
            .collect();
        let wav = std::fs::read(format!("{dir}/audio.wav")).unwrap();
        let samples: Vec<f32> = wav[44..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&b| f32::from(i16::from_le_bytes(b)) / 32768.0)
            .collect();

        let mut d = KickDetector::new(sr);
        let chunk = (sr as usize * 2) / 60;
        let mut dets = Vec::new();
        for (i, c) in samples.chunks(chunk).enumerate() {
            if d.push_stereo(c.iter().copied()).is_some() {
                dets.push((i * chunk) as f64 / 2.0 / f64::from(sr));
            }
        }

        // Offset-adjusted matching at +-85ms (same metric as forensic script).
        let mut diffs: Vec<f64> = taps
            .iter()
            .filter_map(|&t| {
                let best = dets
                    .iter()
                    .copied()
                    .min_by(|a, b| (a - t).abs().total_cmp(&(b - t).abs()))?;
                ((best - t).abs() <= 0.20).then_some(best - t)
            })
            .collect();
        diffs.sort_by(f64::total_cmp);
        let offset = if diffs.is_empty() {
            0.0
        } else {
            diffs[diffs.len() / 2]
        };

        let mut used = vec![false; dets.len()];
        let mut tp = 0usize;
        for &t in &taps {
            let tgt = t + offset;
            if let Some((idx, _)) = dets
                .iter()
                .enumerate()
                .filter(|&(i, &x)| !used[i] && (x - tgt).abs() <= 0.085)
                .min_by(|a, b| (a.1 - tgt).abs().total_cmp(&(b.1 - tgt).abs()))
            {
                used[idx] = true;
                tp += 1;
            }
        }
        // Active spans (gaps < 1.2s)
        let mut t_adj: Vec<f64> = taps.iter().map(|&t| t + offset).collect();
        t_adj.sort_by(f64::total_cmp);
        let mut segs = Vec::new();
        if !t_adj.is_empty() {
            let mut s = t_adj[0] - 0.15;
            let mut prev = t_adj[0];
            for &t in &t_adj[1..] {
                if t - prev > 1.2 {
                    segs.push((s, prev + 0.15));
                    s = t - 0.15;
                }
                prev = t;
            }
            segs.push((s, prev + 0.15));
        }
        let active_dets = dets
            .iter()
            .filter(|&&x| segs.iter().any(|&(s, e)| (s..=e).contains(&x)))
            .count();
        let p_all = tp as f64 / dets.len().max(1) as f64;
        let r_all = tp as f64 / taps.len().max(1) as f64;
        let f1_all = 2.0 * p_all * r_all / (p_all + r_all).max(1e-9);
        let p_act = tp as f64 / active_dets.max(1) as f64;
        let f1_act = 2.0 * p_act * r_all / (p_act + r_all).max(1e-9);
        eprintln!(
            "BENCH v2: taps={} dets={} active_dets={} offset={:+.1}ms | ALL: TP={} FP={} FN={} P={:.3} R={:.3} F1={:.3} | ACTIVE: FP={} P={:.3} R={:.3} F1={:.3}",
            taps.len(),
            dets.len(),
            active_dets,
            offset * 1000.0,
            tp,
            dets.len().saturating_sub(tp),
            taps.len().saturating_sub(tp),
            p_all,
            r_all,
            f1_all,
            active_dets.saturating_sub(tp),
            p_act,
            r_all,
            f1_act,
        );
    }
}
