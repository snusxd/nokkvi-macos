//! Active-line scale math for Theater Mode's lyrics viewport.
//!
//! While a line is active it grows from `1.0` to [`ACTIVE_LINE_SCALE`] over
//! [`SCALE_ANIM_DURATION_MS`] and, when another line takes over, the previous
//! one shrinks back to `1.0`. Two things must never happen while that runs:
//!
//! 1. **No re-wrap.** A paragraph's wrap width is `max_text_width` scaled by
//!    `current_scale / max_scale` ([`invariant_wrap_width`]), so
//!    `wrap_width / font_size` is the same constant at every scale in
//!    `1.0..=max_scale`. The line keeps the same wrapped rows as it grows and
//!    shrinks — only their rendered size changes.
//! 2. **No neighbor shift.** A line expands and contracts from its own
//!    vertical center: [`centered_line_top`] returns the top for a given
//!    `current_height` such that `top + current_height * 0.5` stays fixed, so a
//!    growing line never pushes the lines above or below it.
//!
//! [`LineScaleAnim`] tracks the two in-flight lines (the one growing toward
//! [`ACTIVE_LINE_SCALE`] and the one shrinking back to `1.0`), re-targets
//! mid-flight without a jump (it captures each line's current eased scale and
//! continues from there), and snaps instantly on document change. Its output is
//! pure: no timers, no redraw requests — the per-frame tick reads
//! [`LineScaleAnim::scale_for_line_at`] and lays each scaled paragraph at
//! [`centered_line_top`].

/// The enlarged scale an active line settles at.
pub(crate) const ACTIVE_LINE_SCALE: f32 = 1.24;

/// How long the smooth zoom transition takes, in milliseconds.
pub(crate) const SCALE_ANIM_DURATION_MS: f32 = 300.0;

/// Quantization factor for caching intermediate paragraph scales: a scale of
/// `1.24` caches under key `124`, so the eased steps between `1.0` and
/// [`ACTIVE_LINE_SCALE`] collapse onto a stable set of cache entries.
pub(crate) const SCALE_QUANT_STEP: f32 = 100.0;

/// Cubic ease-out for the scale transition, clamped to `0.0..=1.0`.
///
/// `scale_ease(0.0)` is `0.0`, `scale_ease(1.0)` is `1.0`, and values outside
/// the range clamp to the nearer endpoint.
pub(crate) fn scale_ease(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    (1.0 - (1.0 - t).powi(3)).clamp(0.0, 1.0)
}

/// Quantizes `scale` onto the [`SCALE_QUANT_STEP`] grid, bottoming out at `1`
/// so a cache key always exists even for scales at or below `1.0`.
pub(crate) fn quantize_scale(scale: f32) -> u32 {
    (scale * SCALE_QUANT_STEP).round().max(1.0) as u32
}

/// The wrap width that keeps `wrap_width / font_size` constant across scales.
///
/// With `max_scale` the largest scale the line can reach ([`ACTIVE_LINE_SCALE`]
/// for the active line), `current_scale / max_scale` shrinks the wrap width in
/// lockstep with the scale: the line wraps its text at `max_scale` exactly as
/// it does at `1.0`, and every intermediate scale renders the same rows larger
/// or smaller without ever reflowing them. Floors at `1.0` so a degenerate
/// `max_text_width` can never produce a zero-width wrap.
pub(crate) fn invariant_wrap_width(max_text_width: f32, current_scale: f32, max_scale: f32) -> f32 {
    (max_text_width * (current_scale / max_scale.max(1.0))).max(1.0)
}

/// The top of a line drawn at `current_height` centered on its own vertical
/// midpoint.
///
/// `anchor_y + (line_center_y - cam_y)` is the on-screen y of the line's
/// center; subtracting half of `current_height` puts the growing edge around
/// that center, so `top + current_height * 0.5` is invariant as
/// `current_height` changes and the line never pushes its neighbors.
pub(crate) fn centered_line_top(
    anchor_y: f32,
    line_center_y: f32,
    cam_y: f32,
    current_height: f32,
) -> f32 {
    anchor_y + (line_center_y - cam_y) - current_height * 0.5
}

/// Smooth scale animation for the active lyrics line and its predecessor.
///
/// `growing` is the line animating from its captured start scale up to
/// [`ACTIVE_LINE_SCALE`]; `shrinking` is the previous active line animating
/// from its captured start scale down to `1.0`. Both captures happen at
/// re-target time ([`LineScaleAnim::retarget`]) so a quick switch between
/// lines continues from wherever the eased scale already was — no jump.
#[derive(Debug, Clone, Default)]
pub(crate) struct LineScaleAnim {
    /// `(line index, start scale when this transition began)`.
    growing: Option<(usize, f32)>,
    /// `(previous line index, start scale when this transition began)`.
    shrinking: Option<(usize, f32)>,
    /// When the current transition began; `None` after [`LineScaleAnim::snap`].
    started: Option<std::time::Instant>,
    /// Length of the current transition in milliseconds; `0.0` after a snap.
    duration_ms: f32,
}

impl LineScaleAnim {
    /// Settle immediately: the active line (if any) is at full scale and
    /// nothing is animating. Used on document change / initial load, where a
    /// smooth hand-off has nothing to blend from.
    pub(crate) fn snap(&mut self, active: Option<usize>) {
        self.growing = active.map(|index| (index, ACTIVE_LINE_SCALE));
        self.shrinking = None;
        self.started = None;
        self.duration_ms = 0.0;
    }

    /// Begin (or re-target) a transition to `new_active` at `now`.
    ///
    /// The previous growing line becomes the shrinking line from its current
    /// mid-flight scale (only while it is still visibly scaled, above `1.001`),
    /// and the new growing line starts from its own current scale — captured
    /// via [`LineScaleAnim::scale_for_line_at`] so a rapid switch never jumps.
    pub(crate) fn retarget(&mut self, new_active: Option<usize>, now: std::time::Instant) {
        // Capture the mid-flight scales before any field is overwritten, so
        // both the outgoing growing line and a line currently shrinking are
        // read from the state the animation had before this re-target.
        let previous_growing = self.growing.map(|(index, _)| index).and_then(|index| {
            let scale = self.scale_for_line_at(index, now);
            if Some(index) != new_active && scale > 1.001 {
                Some((index, scale))
            } else {
                None
            }
        });
        let new_growing = new_active.map(|index| (index, self.scale_for_line_at(index, now)));
        self.shrinking = previous_growing;
        self.growing = new_growing;
        self.started = Some(now);
        self.duration_ms = SCALE_ANIM_DURATION_MS;
    }

    /// The current eased scale for `line` at `now`, always in
    /// `1.0..=ACTIVE_LINE_SCALE`.
    pub(crate) fn scale_for_line_at(&self, line: usize, now: std::time::Instant) -> f32 {
        if let Some((index, start)) = self.growing
            && index == line
        {
            return start + (ACTIVE_LINE_SCALE - start) * scale_ease(self.progress(now));
        }
        if let Some((index, start)) = self.shrinking
            && index == line
        {
            return start + (1.0 - start) * scale_ease(self.progress(now));
        }
        1.0
    }

    /// `true` while a transition is in flight: `started` is set, the duration
    /// is positive, and less than [`SCALE_ANIM_DURATION_MS`] has elapsed.
    pub(crate) fn is_animating(&self, now: std::time::Instant) -> bool {
        match self.started {
            Some(start) if self.duration_ms > 0.0 => {
                now.saturating_duration_since(start).as_secs_f32() * 1000.0 < self.duration_ms
            }
            Some(_) | None => false,
        }
    }

    /// Up to two `(line index, current scale)` pairs for lines whose scale is
    /// still visibly above rest (`> 1.001`): the growing line first, then the
    /// shrinking line. A settled active line stays reported at
    /// [`ACTIVE_LINE_SCALE`] until the next re-target.
    pub(crate) fn animating_lines(&self, now: std::time::Instant) -> [Option<(usize, f32)>; 2] {
        let mut lines: [Option<(usize, f32)>; 2] = [None, None];
        let mut slot = 0;
        if let Some((index, _)) = self.growing {
            let scale = self.scale_for_line_at(index, now);
            if scale > 1.001 {
                lines[slot] = Some((index, scale));
                slot += 1;
            }
        }
        if slot < 2
            && let Some((index, _)) = self.shrinking
        {
            let scale = self.scale_for_line_at(index, now);
            if scale > 1.001 {
                lines[slot] = Some((index, scale));
            }
        }
        lines
    }

    /// The eased `0.0..=1.0` progress of the current transition at `now`; `1.0`
    /// once settled (no start, or a zero-length snap).
    fn progress(&self, now: std::time::Instant) -> f32 {
        match self.started {
            Some(start) if self.duration_ms > 0.0 => {
                let elapsed_ms = now.saturating_duration_since(start).as_secs_f32() * 1000.0;
                (elapsed_ms / self.duration_ms).clamp(0.0, 1.0)
            }
            Some(_) | None => 1.0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(start: std::time::Instant, ms: f32) -> std::time::Instant {
        start + std::time::Duration::from_secs_f32(ms / 1000.0)
    }

    fn approx_eq(value: f32, expected: f32, tolerance: f32) -> bool {
        (value - expected).abs() <= tolerance
    }

    #[test]
    fn scale_ease_endpoints_and_monotonicity() {
        assert!(approx_eq(scale_ease(0.0), 0.0, 1e-6));
        assert!(approx_eq(scale_ease(1.0), 1.0, 1e-6));
        // Out-of-range inputs clamp to the nearer endpoint.
        assert!(approx_eq(scale_ease(-0.5), 0.0, 1e-6));
        assert!(approx_eq(scale_ease(1.7), 1.0, 1e-6));
        // The midpoint of a cubic ease-out is 1 - (1 - 0.5)^3 = 0.875.
        assert!(approx_eq(scale_ease(0.5), 0.875, 1e-6));
        // Monotonic across the whole range.
        let mut previous = scale_ease(0.0);
        for i in 1..=100 {
            let value = scale_ease(i as f32 / 100.0);
            assert!(
                value >= previous - 1e-9,
                "scale_ease regressed at t = {i}: {previous} -> {value}"
            );
            previous = value;
        }
        assert!(approx_eq(previous, 1.0, 1e-6));
    }

    #[test]
    fn quantize_scale_rounds_onto_the_step_grid() {
        assert_eq!(quantize_scale(1.0), 100);
        assert_eq!(quantize_scale(1.24), 124);
        assert_eq!(quantize_scale(1.235), 124);
        assert_eq!(quantize_scale(1.234), 123);
        // Rest quantizes to 100; the `max(1.0)` is a cache-key floor, not a scale floor.
        assert_eq!(quantize_scale(1.0), 100);
        assert_eq!(quantize_scale(1.001), 100);
        assert_eq!(quantize_scale(0.5), 50);
        assert_eq!(quantize_scale(0.0), 1);
        assert_eq!(quantize_scale(-3.0), 1);
    }

    #[test]
    fn invariant_wrap_width_keeps_ratio_constant_across_scales() {
        let max_text_width = 640.0;
        let base_font = 28.0;
        let max_scale = ACTIVE_LINE_SCALE;
        let expected_ratio = max_text_width / (base_font * max_scale);
        for i in 0..=24 {
            let scale = 1.0 + i as f32 * 0.01;
            let wrap = invariant_wrap_width(max_text_width, scale, max_scale);
            let ratio = wrap / (base_font * scale);
            assert!(
                (ratio - expected_ratio).abs() < 1e-5,
                "wrap_width / font stayed {expected_ratio} up to scale {scale}, got {ratio}"
            );
        }
        // A degenerate width floors at 1.0 instead of collapsing to zero.
        assert!(invariant_wrap_width(0.0, 1.0, ACTIVE_LINE_SCALE) >= 1.0);
    }

    #[test]
    fn centered_line_top_keeps_the_vertical_midpoint_invariant() {
        let anchor_y = 120.0;
        let line_center_y = 400.0;
        let cam_y = 300.0;
        let midpoint = anchor_y + (line_center_y - cam_y);
        for height in [18.0, 24.0, 36.0, 48.0, 60.0, 90.0, 120.0] {
            let top = centered_line_top(anchor_y, line_center_y, cam_y, height);
            let mid = top + height * 0.5;
            assert!(
                approx_eq(mid, midpoint, 1e-5),
                "midpoint drifted at height {height}: {midpoint} -> {mid}"
            );
        }
    }

    #[test]
    fn snap_settles_immediately() {
        let mut anim = LineScaleAnim::default();
        let now = std::time::Instant::now();
        anim.snap(Some(3));
        assert!(!anim.is_animating(now));
        assert!(approx_eq(
            anim.scale_for_line_at(3, now),
            ACTIVE_LINE_SCALE,
            1e-6
        ));
        assert!(approx_eq(anim.scale_for_line_at(2, now), 1.0, 1e-6));
        let lines = anim.animating_lines(now);
        assert_eq!(lines[0].map(|(index, _)| index), Some(3));
        assert!(lines[0].is_none_or(|(_, scale)| approx_eq(scale, ACTIVE_LINE_SCALE, 1e-6)));
        assert!(lines[1].is_none());
    }

    #[test]
    fn snap_none_clears_every_line() {
        let mut anim = LineScaleAnim::default();
        let now = std::time::Instant::now();
        anim.retarget(Some(0), now);
        anim.snap(None);
        assert!(!anim.is_animating(now));
        for line in 0..4 {
            assert!(approx_eq(anim.scale_for_line_at(line, now), 1.0, 1e-6));
        }
        let lines = anim.animating_lines(now);
        assert!(lines[0].is_none() && lines[1].is_none());
    }

    #[test]
    fn retarget_grows_the_new_line_and_shrinks_the_old_one() {
        let mut anim = LineScaleAnim::default();
        let start = std::time::Instant::now();
        anim.retarget(Some(0), start);
        // In flight from the very first instant: line 0 starts at rest.
        assert!(approx_eq(anim.scale_for_line_at(0, start), 1.0, 1e-6));
        assert!(anim.is_animating(start));
        // Uninvolved lines stay at rest.
        assert!(approx_eq(anim.scale_for_line_at(5, start), 1.0, 1e-6));

        let mid = at(start, 150.0);
        let growing_mid = 1.0 + (ACTIVE_LINE_SCALE - 1.0) * scale_ease(0.5);
        assert!(approx_eq(anim.scale_for_line_at(0, mid), growing_mid, 1e-4));
        assert!(anim.is_animating(mid));
        let lines = anim.animating_lines(mid);
        assert_eq!(lines[0].map(|(index, _)| index), Some(0));
        assert!(lines[1].is_none());

        // Re-target mid-flight: line 0 becomes the shrinking line from its
        // current scale, line 1 becomes the growing line from rest.
        let before_line_0 = anim.scale_for_line_at(0, mid);
        assert!(before_line_0 > 1.001);
        anim.retarget(Some(1), mid);
        // No jump: the captured scales equal the scales read an instant before.
        assert!(approx_eq(
            anim.scale_for_line_at(0, mid),
            before_line_0,
            1e-6
        ));
        assert!(approx_eq(anim.scale_for_line_at(1, mid), 1.0, 1e-6));
        assert!(anim.is_animating(mid));
        let lines = anim.animating_lines(mid);
        assert_eq!(lines[0].map(|(index, _)| index), Some(0));
        assert!(lines[0].is_some_and(|(_, scale)| approx_eq(scale, before_line_0, 1e-4)));
        assert!(lines[1].is_none());

        // After the full duration the hand-off completes.
        let done = at(mid, 300.0);
        assert!(approx_eq(anim.scale_for_line_at(0, done), 1.0, 1e-4));
        assert!(approx_eq(
            anim.scale_for_line_at(1, done),
            ACTIVE_LINE_SCALE,
            1e-4
        ));
        assert!(!anim.is_animating(done));
        let lines = anim.animating_lines(done);
        assert_eq!(lines[0].map(|(index, _)| index), Some(1));
        assert!(lines[0].is_some_and(|(_, scale)| approx_eq(scale, ACTIVE_LINE_SCALE, 1e-4)));
        assert!(lines[1].is_none());
    }

    #[test]
    fn rapid_mid_flight_retarget_is_continuous() {
        let mut anim = LineScaleAnim::default();
        let start = std::time::Instant::now();
        anim.retarget(Some(0), start);
        let t1 = at(start, 100.0);
        let scale_before = anim.scale_for_line_at(0, t1);
        // Re-target the same line: the captured start scale is the current one.
        anim.retarget(Some(0), t1);
        assert!(approx_eq(anim.scale_for_line_at(0, t1), scale_before, 1e-6));
        assert!(anim.is_animating(t1));

        // Switch away and back again in quick succession: every step continues
        // from the scale the line already had.
        let t2 = at(t1, 40.0);
        let scale_at_t2 = anim.scale_for_line_at(0, t2);
        anim.retarget(Some(2), t2);
        assert!(approx_eq(anim.scale_for_line_at(0, t2), scale_at_t2, 1e-6));
        assert!(approx_eq(anim.scale_for_line_at(2, t2), 1.0, 1e-6));
        anim.retarget(Some(0), t2);
        assert!(approx_eq(anim.scale_for_line_at(0, t2), scale_at_t2, 1e-6));

        // And the line still reaches full scale after its last transition.
        let done = at(t2, 300.0);
        assert!(approx_eq(
            anim.scale_for_line_at(0, done),
            ACTIVE_LINE_SCALE,
            1e-4
        ));
        assert!(!anim.is_animating(done));
    }

    #[test]
    fn a_retarget_to_nothing_shrinks_the_active_line() {
        let mut anim = LineScaleAnim::default();
        let start = std::time::Instant::now();
        anim.retarget(Some(0), start);
        let mid = at(start, 150.0);
        let scale_at_mid = anim.scale_for_line_at(0, mid);
        anim.retarget(None, mid);
        assert!(approx_eq(
            anim.scale_for_line_at(0, mid),
            scale_at_mid,
            1e-6
        ));
        assert!(anim.growing.is_none());
        assert!(anim.is_animating(mid));
        let done = at(mid, 300.0);
        assert!(approx_eq(anim.scale_for_line_at(0, done), 1.0, 1e-4));
        assert!(!anim.is_animating(done));
        let lines = anim.animating_lines(done);
        assert!(lines[0].is_none() && lines[1].is_none());
    }

    #[test]
    fn scale_for_line_stays_within_the_contract_range() {
        let mut anim = LineScaleAnim::default();
        let start = std::time::Instant::now();
        anim.retarget(Some(0), start);
        anim.retarget(Some(1), at(start, 70.0));
        anim.retarget(Some(0), at(start, 130.0));
        for ms in [0, 30, 70, 130, 200, 300, 450, 900] {
            let now = at(start, ms as f32);
            for line in 0..3 {
                let scale = anim.scale_for_line_at(line, now);
                assert!(
                    (1.0..=ACTIVE_LINE_SCALE).contains(&scale),
                    "scale {scale} for line {line} at {ms}ms left the 1.0..={ACTIVE_LINE_SCALE} range"
                );
            }
        }
    }
}
