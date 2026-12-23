//! The Cover Beat visualizer's state (`Nokkvi.cover_beat`): the now-playing
//! cover swells on each kick the visualizer worker's kick detector reports
//! (`widgets/visualizer/kick.rs`). Stepped per frame by
//! `update::cover_beat::step`, read by the cover panels through
//! `Nokkvi::cover_beat_scale`.

use std::time::Instant;

/// Cover Beat's state: the last kick seen from the visualizer's detector and
/// the swell it started. The swell is a pure function of time
/// ([`CoverPulse::level`]), so it stays smooth at any display rate.
#[derive(Debug, Clone, Copy, Default)]
pub struct CoverPulse {
    /// The detector's kick sequence last read (`None`: nothing read yet, so
    /// the first read only syncs and never fires a stale kick).
    pub seen: Option<u32>,
    /// The swell in flight: when it began, the level it rose from, its peak.
    pub swell: Option<Swell>,
}

/// One kick's swell. See [`CoverPulse::level`].
#[derive(Debug, Clone, Copy)]
pub struct Swell {
    pub since: Instant,
    pub from: f32,
    pub peak: f32,
}

/// The swell's rise: quick, so the cover lands on the kick.
pub(crate) const SWELL_ATTACK_SECS: f32 = 0.022;
/// The fall's time constant after the peak.
const SWELL_RELEASE_SECS: f32 = 0.145;
/// Below this the swell is over.
const SWELL_DONE: f32 = 0.002;

impl CoverPulse {
    /// The swell's level (`0.0..=1.0`) at `now`: an ease-out rise from where
    /// the last one stood to the kick's strength over [`SWELL_ATTACK_SECS`],
    /// then an exponential fall. A kick landing mid-fall starts from the
    /// current level, so the cover never jumps.
    pub fn level(&self, now: Instant) -> f32 {
        let Some(s) = self.swell else {
            return 0.0;
        };
        let t = now.saturating_duration_since(s.since).as_secs_f32();
        let v = if t < SWELL_ATTACK_SECS {
            let x = t / SWELL_ATTACK_SECS;
            let ease = 1.0 - (1.0 - x) * (1.0 - x);
            s.from + (s.peak - s.from) * ease
        } else {
            s.peak * (-(t - SWELL_ATTACK_SECS) / SWELL_RELEASE_SECS).exp()
        };
        if v < SWELL_DONE {
            0.0
        } else {
            v.clamp(0.0, 1.0)
        }
    }

    /// Whether a swell is still moving at `now`.
    pub fn in_motion(&self, now: Instant) -> bool {
        self.swell.is_some_and(|s| {
            now.saturating_duration_since(s.since).as_secs_f32() < SWELL_ATTACK_SECS
        }) || self.level(now) > 0.0
    }

    /// The detector reported `(seq, strength)` at `now`. Starts a swell when
    /// `seq` is new and `live` (the Cover Beat visualizer on and the music
    /// playing); a new sequence is always marked seen.
    pub fn observe(&mut self, seq: u32, strength: f32, live: bool, now: Instant) {
        let fresh = self.seen.is_some_and(|seen| seen != seq);
        self.seen = Some(seq);
        if fresh && live {
            let from = self.level(now);
            let clamped = strength.clamp(0.0, 1.0);
            let peak = clamped.max((from + 0.15 * clamped).min(1.0));
            self.swell = Some(Swell {
                since: now,
                from,
                peak,
            });
        }
        if !self.in_motion(now) {
            self.swell = None;
        }
    }

    /// Clear the in-flight swell without forgetting the last-seen sequence,
    /// so a track change or stop never replays a stale kick.
    pub fn reset(&mut self) {
        self.swell = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(ms: u64) -> Instant {
        Instant::now() + std::time::Duration::from_millis(ms)
    }

    #[test]
    fn first_observe_only_syncs_seen_and_starts_no_swell() {
        let mut cp = CoverPulse::default();
        let now = ms(0);
        cp.observe(1, 1.0, true, now);
        assert!(cp.seen == Some(1));
        assert!(cp.swell.is_none());
    }

    #[test]
    fn full_strength_kick_reaches_1_0_at_attack_and_decays_to_zero() {
        let mut cp = CoverPulse::default();
        let t0 = ms(0);
        // First observe syncs seen, no swell.
        cp.observe(1, 1.0, true, t0);
        // Second observe with a new seq starts the swell.
        cp.observe(2, 1.0, true, t0);
        assert!(cp.swell.is_some());

        // At SWELL_ATTACK_SECS the level should be at peak (1.0).
        let t1 = t0 + std::time::Duration::from_secs_f32(SWELL_ATTACK_SECS);
        let level_at_peak = cp.level(t1);
        assert!(
            (level_at_peak - 1.0).abs() < 1e-6,
            "level at attack end = {level_at_peak}, expected 1.0"
        );

        // After release the level should decay to 0.0 and in_motion becomes false.
        let t2 = t1 + std::time::Duration::from_secs_f32(SWELL_RELEASE_SECS * 10.0);
        assert!(!cp.in_motion(t2));
        assert!(cp.level(t2) == 0.0);
    }

    #[test]
    fn mid_fall_retrigger_softer_kick_no_jump_and_rises_above_from() {
        let mut cp = CoverPulse::default();
        let t0 = ms(0);
        cp.observe(1, 1.0, true, t0);
        // Start a full swell.
        cp.observe(2, 1.0, true, t0);

        // Let it fall for a while.
        let fall_time = SWELL_ATTACK_SECS + SWELL_RELEASE_SECS * 2.0;
        let t_fall = t0 + std::time::Duration::from_secs_f32(fall_time);
        let from = cp.level(t_fall);
        assert!(from > 0.0 && from < 1.0, "from = {from}");

        // Re-trigger mid-fall with a softer kick (strength < from).
        let softer = from * 0.5;
        cp.observe(3, softer, true, t_fall);

        // At t1 (immediately) there should be no jump: level == from.
        let level_t1 = cp.level(t_fall);
        assert!(
            (level_t1 - from).abs() < 1e-6,
            "level at t1 = {level_t1}, expected no jump from {from}"
        );

        // By t1 + SWELL_ATTACK_SECS the level should be strictly above `from`
        // (no plateau).
        let t_rise_end = t_fall + std::time::Duration::from_secs_f32(SWELL_ATTACK_SECS);
        let level_rise_end = cp.level(t_rise_end);
        assert!(
            level_rise_end > from,
            "level at rise end = {level_rise_end}, expected > {from} (no plateau)"
        );
    }

    #[test]
    fn live_false_advances_seen_without_starting_swell() {
        let mut cp = CoverPulse::default();
        let now = ms(0);
        cp.observe(1, 1.0, true, now);
        // live = false: seen advances, no swell.
        cp.observe(2, 1.0, false, now);
        assert!(cp.seen == Some(2));
        assert!(cp.swell.is_none());
    }

    #[test]
    fn reset_clears_swell_keeps_seen_and_reobserve_same_seq_does_not_fire() {
        let mut cp = CoverPulse::default();
        let t0 = ms(0);
        cp.observe(1, 1.0, true, t0);
        cp.observe(2, 1.0, true, t0);
        assert!(cp.swell.is_some());

        cp.reset();
        assert!(cp.swell.is_none());
        assert!(cp.seen == Some(2));

        // Re-observing the same seq must not start a new swell.
        cp.observe(2, 1.0, true, t0);
        assert!(cp.swell.is_none());
    }
}
