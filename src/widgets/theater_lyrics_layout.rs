//! Theater Mode lyrics layout: pure layout, color, scroll-stagger, velvet
//! sweep, word-swell, instrumental break-dots, and hit-test logic for
//! Nokkvi's Radiant Lyrics-inspired Theater Mode.
//!
//! This module is deliberately self-contained: it owns no widget state, no
//! iced renderer calls, and no I/O. Every function is pure and testable.

use iced::Color;
use nokkvi_data::types::{
    lyrics::{LrcLine, WordCursor},
    player_settings::{LyricsOtherLines, LyricsWordHighlight},
};

// ---------------------------------------------------------------------------
// Constants
// ---------------------------------------------------------------------------

/// The shortest an instrumental gap between two lines may be for the break
/// dots to appear — gaps below this threshold draw no dots.
pub(crate) const BREAK_DOTS_MIN_MS: u32 = 7_000;

/// The active line sits centered vertically in the viewport (0.50).
pub(crate) const ACTIVE_ANCHOR_FRACTION: f32 = 0.50;

/// Base font size (logical px) for the Theater Mode lyric column.
pub(crate) const THEATER_FONT_SIZE: f32 = 24.0;
/// Fixed line height (absolute, so the slot math is exact).
pub(crate) const THEATER_LINE_HEIGHT: f32 = 33.0;
/// Vertical gap between consecutive line slots.
pub(crate) const THEATER_LINE_GAP: f32 = 20.0;
/// Horizontal inset of the text column from the panel edges.
pub(crate) const THEATER_H_PAD: f32 = 24.0;
/// Duration of a scroll glide between lines, in milliseconds.
pub(crate) const THEATER_SCROLL_DURATION_MS: f32 = 520.0;
/// Per-slot stagger added to a line's scroll delay, in milliseconds.
pub(crate) const THEATER_STAGGER_PER_SLOT_MS: f32 = 28.0;
/// Maximum total stagger a line can accumulate, in milliseconds.
pub(crate) const THEATER_MAX_STAGGER_MS: f32 = 160.0;

/// How far either side of the centre a PLAIN sheet stays at full
/// brightness, in slots. Mirrors `lyrics_viewport::PLAIN_BAND_LINES`.
const PLAIN_BAND_LINES: f32 = 2.0;

// ---------------------------------------------------------------------------
// Palette
// ---------------------------------------------------------------------------

/// The full set of colors the Theater Mode lyric column paints with.
///
/// Every color is derived from the album cover's accent so the column reads
/// as part of the artwork, not a layer on top of it. Dark and achromatic
/// accents are boosted before blending so the ink stays luminous on the dark
/// fBM backdrop.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct TheaterLyricsColors {
    /// Luminous bright ink softly tinted by the cover accent — crisp and
    /// readable over the dark backdrop while clearly carrying the album's
    /// color.
    pub active_ink: Color,
    /// The active line's unsung base: softly tinted light color at ~0.36 alpha.
    pub unsung_ink: Color,
    /// Already-sung inactive lines: softly tinted light color.
    pub past_ink: Color,
    /// Upcoming inactive lines: slightly brighter softly tinted light color.
    pub future_ink: Color,
    /// Subtle bright tint for a hovered seekable line.
    pub hover_ink: Color,
    /// Cover-tinted luminous color for the instrumental break dots.
    pub dot_color: Color,
}

/// Luminance of an sRGB color (per ITU-R BT.709).
fn luminance(c: Color) -> f32 {
    0.2126 * c.r + 0.7152 * c.g + 0.0722 * c.b
}

/// Boost the accent channel safely: if the accent is too dark (luminance <
/// 0.5) or achromatic (saturation near zero), brighten it so the blended
/// ink stays luminous.
fn brighten_accent(accent: Color) -> Color {
    let lum = luminance(accent);
    let chroma =
        (accent.r.max(accent.g).max(accent.b) - accent.r.min(accent.g).min(accent.b)).max(0.0);
    let needs_boost = lum < 0.5 || chroma < 0.05;
    if !needs_boost {
        return accent;
    }
    // Push luminance toward 0.72 while preserving the hue direction.
    let target = 0.72;
    let scale = if lum > 0.0 {
        (target / lum).min(2.5)
    } else {
        1.0
    };
    Color {
        r: (accent.r * scale).min(1.0),
        g: (accent.g * scale).min(1.0),
        b: (accent.b * scale).min(1.0),
        a: accent.a,
    }
}

/// Build the Theater Mode palette from a cover accent.
///
/// `cover_accent` is the album-art dominant color (RGBA, 0..1). The palette
/// blends it with white so every ink stays crisp on the dark fBM backdrop
/// while still carrying the album's hue.
pub(crate) fn theater_lyrics_palette(cover_accent: [f32; 4]) -> TheaterLyricsColors {
    let accent = Color {
        r: cover_accent[0],
        g: cover_accent[1],
        b: cover_accent[2],
        a: cover_accent[3],
    };
    let bright = brighten_accent(accent);

    // active_ink: blend white ~0.78 with brightened cover_accent ~0.22
    let active_ink = Color {
        r: 1.0 * 0.78 + bright.r * 0.22,
        g: 1.0 * 0.78 + bright.g * 0.22,
        b: 1.0 * 0.78 + bright.b * 0.22,
        a: 1.0,
    };

    // unsung_ink: softly tinted light at ~0.36 alpha
    let unsung_ink = Color {
        r: 1.0 * 0.78 + bright.r * 0.22,
        g: 1.0 * 0.78 + bright.g * 0.22,
        b: 1.0 * 0.78 + bright.b * 0.22,
        a: 0.36,
    };

    // past_ink: softly tinted light color (same hue, slightly dimmer alpha)
    let past_ink = Color {
        r: 1.0 * 0.78 + bright.r * 0.22,
        g: 1.0 * 0.78 + bright.g * 0.22,
        b: 1.0 * 0.78 + bright.b * 0.22,
        a: 0.55,
    };

    // future_ink: slightly brighter softly tinted light color
    let future_ink = Color {
        r: 1.0 * 0.72 + bright.r * 0.28,
        g: 1.0 * 0.72 + bright.g * 0.28,
        b: 1.0 * 0.72 + bright.b * 0.28,
        a: 0.50,
    };

    // hover_ink: subtle bright tint
    let hover_ink = Color {
        r: 1.0 * 0.85 + bright.r * 0.15,
        g: 1.0 * 0.85 + bright.g * 0.15,
        b: 1.0 * 0.85 + bright.b * 0.15,
        a: 0.35,
    };

    // dot_color: cover-tinted luminous color for break dots
    let dot_color = Color {
        r: bright.r * 0.55 + 1.0 * 0.45,
        g: bright.g * 0.55 + 1.0 * 0.45,
        b: bright.b * 0.55 + 1.0 * 0.45,
        a: 0.8,
    };

    TheaterLyricsColors {
        active_ink,
        unsung_ink,
        past_ink,
        future_ink,
        hover_ink,
        dot_color,
    }
}

// ---------------------------------------------------------------------------
// Vertical layout
// ---------------------------------------------------------------------------

/// The vertical geometry of a Theater Mode lyric column: the top, height and
/// centre of every line slot, plus the total column height.
#[derive(Debug, Clone, Default)]
pub(crate) struct VerticalLayout {
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "slot tops verified in unit tests")
    )]
    pub tops: Vec<f32>,
    pub heights: Vec<f32>,
    pub centers: Vec<f32>,
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "total column span verified in unit tests")
    )]
    pub total_height: f32,
}

impl VerticalLayout {
    /// Lay out `heights` with `line_gap` between consecutive slots, starting
    /// at top 0.
    pub(crate) fn from_heights(heights: &[f32], line_gap: f32) -> Self {
        let mut tops = Vec::with_capacity(heights.len());
        let mut centers = Vec::with_capacity(heights.len());
        let mut cursor = 0.0;
        for &h in heights {
            tops.push(cursor);
            centers.push(cursor + h / 2.0);
            cursor += h + line_gap;
        }
        let total_height = if heights.is_empty() {
            0.0
        } else {
            cursor - line_gap
        };
        VerticalLayout {
            tops,
            heights: heights.to_vec(),
            centers,
            total_height,
        }
    }

    /// The y-position of the slot whose centre is `center_pos` in slot-index
    /// space (e.g. 2.4 = 40 % of the way from line 2 to line 3), linearly
    /// interpolated between the two nearest centres, clamped. Returns 0.0
    /// when the layout is empty.
    pub(crate) fn center_y_at(&self, center_pos: f32) -> f32 {
        if self.centers.is_empty() {
            return 0.0;
        }
        let max_idx = (self.centers.len() - 1) as f32;
        let clamped = center_pos.clamp(0.0, max_idx);
        let lo = clamped.floor() as usize;
        let hi = (lo + 1).min(self.centers.len() - 1);
        let frac = clamped - lo as f32;
        if lo == hi {
            self.centers[lo]
        } else {
            self.centers[lo] + (self.centers[hi] - self.centers[lo]) * frac
        }
    }

    /// The average slot pitch (centre-to-centre distance), or `fallback` when
    /// there are fewer than two slots.
    pub(crate) fn avg_pitch(&self, fallback: f32) -> f32 {
        if self.centers.len() < 2 {
            return fallback;
        }
        let sum: f32 = self.centers.windows(2).map(|w| (w[1] - w[0]).abs()).sum();
        sum / (self.centers.len() - 1) as f32
    }
}

// ---------------------------------------------------------------------------
// Scroll easing & per-line jelly stagger
// ---------------------------------------------------------------------------

/// Cubic-out ease with a gentle spring-settle: 0.0 at t <= 0.0, 1.0 at t >=
/// 1.0, monotonic (no harsh jump).
pub(crate) fn theater_scroll_ease(t: f32) -> f32 {
    if t <= 0.0 {
        return 0.0;
    }
    if t >= 1.0 {
        return 1.0;
    }
    // Cubic-out: 1 - (1-t)^3, then a tiny settle overshoot damped.
    let cubic = 1.0 - (1.0 - t).powi(3);
    // Gentle spring settle: a small damped sine near the end.
    let settle = if t > 0.85 {
        let s = (t - 0.85) / 0.15;
        let overshoot = (s * std::f32::consts::PI * 0.5).sin() * 0.015;
        cubic + overshoot * (1.0 - s)
    } else {
        cubic
    };
    settle.clamp(0.0, 1.0)
}

/// Per-line staggered camera y: each line's scroll is delayed by its
/// distance from the target line, producing the "jelly" stagger.
pub(crate) fn staggered_camera_y(
    line_index: usize,
    target_index: f32,
    from_y: f32,
    to_y: f32,
    elapsed_ms: f32,
    duration_ms: f32,
) -> f32 {
    if duration_ms <= 0.0 {
        return to_y;
    }
    let delay = ((line_index as f32 - target_index).abs() * THEATER_STAGGER_PER_SLOT_MS)
        .min(THEATER_MAX_STAGGER_MS);
    let local_t = ((elapsed_ms - delay) / duration_ms).clamp(0.0, 1.0);
    from_y + (to_y - from_y) * theater_scroll_ease(local_t)
}

// ---------------------------------------------------------------------------
// Line alpha & viewport edge fade
// ---------------------------------------------------------------------------

/// The alpha falloff steps for a Lyrics: Other Lines choice, mirrored from
/// `lyrics_viewport::falloff_steps` so this module stays self-contained.
fn falloff_steps(other_lines: LyricsOtherLines) -> (f32, f32, f32) {
    match other_lines {
        LyricsOtherLines::Bright => (0.85, 0.7, 0.56),
        LyricsOtherLines::Normal => (0.72, 0.5, 0.32),
        LyricsOtherLines::Dim => (0.58, 0.33, 0.16),
        LyricsOtherLines::Faint => (0.44, 0.18, 0.06),
    }
}

/// Continuous alpha falloff by distance (in slots) from the column centre.
fn falloff_at(distance: f32, steps: (f32, f32, f32)) -> f32 {
    let (near, mid, far) = steps;
    if distance <= 1.0 {
        near + (1.0 - distance) * (1.0 - near)
    } else if distance <= 2.0 {
        mid + (2.0 - distance) * (near - mid)
    } else if distance <= 3.0 {
        far + (3.0 - distance) * (mid - far)
    } else {
        far
    }
}

/// The alpha a line at `signed_offset` slots from the active line should
/// paint at.
///
/// - Synced: the active line (offset 0) is 1.0; past lines (offset < 0) are
///   dimmed by a 0.78× multiplier relative to upcoming lines (offset > 0),
///   respecting the `LyricsOtherLines` choice.
/// - Plain: a flat band `PLAIN_BAND_LINES` wide either side of the centre,
///   then the same smooth falloff.
pub(crate) fn theater_line_alpha(
    signed_offset: f32,
    synced: bool,
    other_lines: LyricsOtherLines,
) -> f32 {
    let steps = falloff_steps(other_lines);
    if synced {
        if signed_offset == 0.0 {
            return 1.0;
        }
        let distance = signed_offset.abs();
        let base = falloff_at(distance, steps);
        // Past lines (behind the active one) are slightly dimmer.
        if signed_offset < 0.0 {
            base * 0.78
        } else {
            base
        }
    } else {
        let distance = (signed_offset.abs() - PLAIN_BAND_LINES).max(0.0);
        falloff_at(distance, steps)
    }
}

/// Smooth fade to 0.0 within the top 12 % and bottom 16 % of the viewport
/// (smoothstep), so lines entering or leaving the viewport dissolve rather
/// than clip.
pub(crate) fn edge_fade_alpha(line_center_y: f32, bounds_top: f32, bounds_height: f32) -> f32 {
    if bounds_height <= 0.0 {
        return 0.0;
    }
    let top_fade = bounds_height * 0.12;
    let bottom_fade = bounds_height * 0.16;

    let from_top = line_center_y - bounds_top;
    let from_bottom = (bounds_top + bounds_height) - line_center_y;

    let top_factor = if from_top < top_fade {
        (from_top / top_fade).clamp(0.0, 1.0)
    } else {
        1.0
    };
    let bottom_factor = if from_bottom < bottom_fade {
        (from_bottom / bottom_fade).clamp(0.0, 1.0)
    } else {
        1.0
    };
    // Smoothstep
    let ss = |x: f32| x * x * (3.0 - 2.0 * x);
    ss(top_factor) * ss(bottom_factor)
}

// ---------------------------------------------------------------------------
// Sweep & Word Swell
// ---------------------------------------------------------------------------

/// One word's footprint on one wrapped row of its line, in logical px from
/// the paragraph's origin.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct TheaterWordBox {
    pub row: usize,
    pub x0: f32,
    pub x1: f32,
    pub rtl: bool,
}

/// A line's words as measured in its shaped paragraph: per-word boxes (one
/// per wrapped row the word touches) and per-row geometry.
#[derive(Debug, Default, Clone)]
pub(crate) struct TheaterMeasuredLine {
    pub words: Vec<Vec<TheaterWordBox>>,
    pub rows: Vec<(f32, f32, f32, f32)>,
}

/// One accent fill over the active line: the sung part of one row, or one
/// step of the sweep front's velvet edge.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct SweepFill {
    pub row: usize,
    pub x0: f32,
    pub x1: f32,
    pub alpha: f32,
}

/// Smoothstep helper.
fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// The 12-step velvet edge: each step is one logical pixel further past the
/// sweep front and fainter, so the front reads as a bloom rather than a hard
/// cut. Returns the fills for the current word's sweep front.
fn velvet_edge(row: usize, front: f32, rtl: bool, edge_width_px: f32) -> Vec<SweepFill> {
    const EDGE_STEPS: [(f32, f32); 12] = [
        (1.0, 0.55),
        (2.0, 0.46),
        (3.0, 0.38),
        (4.0, 0.31),
        (5.0, 0.25),
        (6.0, 0.20),
        (7.0, 0.16),
        (8.0, 0.13),
        (9.0, 0.10),
        (10.0, 0.08),
        (11.0, 0.06),
        (12.0, 0.04),
    ];
    let step = edge_width_px.max(0.0);
    EDGE_STEPS
        .iter()
        .map(|&(offset, alpha)| {
            let (near, far) = ((offset - 1.0) * step, offset * step);
            let (x0, x1) = if rtl {
                (front - far, front - near)
            } else {
                (front + near, front + far)
            };
            SweepFill { row, x0, x1, alpha }
        })
        .collect()
}

/// The velvet word fills for one frame: the union of fully-sung words per
/// row, plus the current word's sweep front with its 12-step velvet edge.
/// `Word` pop mode and `Off` return empty.
pub(crate) fn velvet_word_fills(
    measured: &TheaterMeasuredLine,
    cursor: WordCursor,
    mode: LyricsWordHighlight,
    elapsed_ms: f32,
    edge_width_px: f32,
) -> Vec<SweepFill> {
    let mut fills = Vec::new();
    if mode == LyricsWordHighlight::Off {
        return fills;
    }

    // Union of fully-lit boxes per row.
    let mut by_row: Vec<Option<(f32, f32)>> = vec![None; measured.rows.len()];
    let extend = |by_row: &mut Vec<Option<(f32, f32)>>, row: usize, x0: f32, x1: f32| {
        if let Some(slot) = by_row.get_mut(row) {
            let (lo, hi) = slot.get_or_insert((x0, x1));
            *lo = lo.min(x0);
            *hi = hi.max(x1);
        }
    };

    for word in measured.words.iter().take(cursor.sung) {
        for b in word {
            extend(&mut by_row, b.row, b.x0, b.x1);
        }
    }

    let current = cursor
        .current
        .and_then(|(index, fraction)| measured.words.get(index).map(|boxes| (boxes, fraction)));

    match (mode, current) {
        (LyricsWordHighlight::Sweep, Some((boxes, fraction))) => {
            // Spread the word's progress across its boxes by width.
            let total: f32 = boxes.iter().map(|b| (b.x1 - b.x0).max(0.0)).sum();
            let mut filled = fraction.clamp(0.0, 1.0) * total;
            let mut edge: Option<(usize, f32, bool)> = None;
            for b in boxes {
                let width = (b.x1 - b.x0).max(0.0);
                let take = filled.min(width);
                filled -= take;
                if take > 0.0 {
                    let (x0, x1) = if b.rtl {
                        (b.x1 - take, b.x1)
                    } else {
                        (b.x0, b.x0 + take)
                    };
                    extend(&mut by_row, b.row, x0, x1);
                }
                if take < width {
                    let front = if b.rtl { b.x1 - take } else { b.x0 + take };
                    edge = Some((b.row, front, b.rtl));
                    break;
                }
            }
            // Emit the union fills.
            for (row, span) in by_row.iter().enumerate() {
                if let Some((x0, x1)) = span
                    && (x1 - x0) > 0.0
                {
                    fills.push(SweepFill {
                        row,
                        x0: *x0,
                        x1: *x1,
                        alpha: 1.0,
                    });
                }
            }
            // Emit the 12-step velvet edge.
            if let Some((row, front, rtl)) = edge {
                fills.extend(velvet_edge(row, front, rtl, edge_width_px));
            }
        }
        (LyricsWordHighlight::Word, Some((boxes, _))) => {
            let alpha = (elapsed_ms / 150.0).clamp(0.0, 1.0);
            for b in boxes {
                fills.push(SweepFill {
                    row: b.row,
                    x0: b.x0,
                    x1: b.x1,
                    alpha,
                });
            }
        }
        (LyricsWordHighlight::Off | LyricsWordHighlight::Sweep | LyricsWordHighlight::Word, _) => {}
    }

    fills
}

/// The Radiant Lyrics `normalizeLineData`-style line sweep: the accent
/// floods smoothly across all rows of the line, proportional to each row's
/// width, with a 12-step velvet edge past the front.
///
/// Duration: `next_line_ms - line_start_ms`, capped when the instrumental
/// gap is excessive (>= 9500 ms) to `((text_char_count as f32 * 140.0)
/// .clamp(2500.0, 9000.0))`. When `next_line_ms` is `None`, the duration is
/// `(text_char_count as f32 * 120.0).clamp(2500.0, 6500.0)`.
pub(crate) fn velvet_line_fills(
    measured: &TheaterMeasuredLine,
    line_start_ms: u32,
    next_line_ms: Option<u32>,
    text_char_count: usize,
    clock_ms: u32,
    edge_width_px: f32,
) -> Vec<SweepFill> {
    let gap = next_line_ms.map_or(0, |n| n.saturating_sub(line_start_ms));
    let raw_duration = if let Some(next) = next_line_ms {
        next.saturating_sub(line_start_ms)
    } else {
        0
    };

    let duration_ms = if next_line_ms.is_none() {
        (text_char_count as f32 * 120.0).clamp(2500.0, 6500.0) as u32
    } else if gap >= 9500 {
        ((text_char_count as f32 * 140.0).clamp(2500.0, 9000.0)) as u32
    } else {
        raw_duration
    };

    if duration_ms == 0 {
        return Vec::new();
    }

    let progress =
        ((clock_ms.saturating_sub(line_start_ms)) as f32 / duration_ms as f32).clamp(0.0, 1.0);
    if progress <= 0.0 {
        return Vec::new();
    }

    let mut fills = Vec::new();

    // Total width across all rows.
    let total_width: f32 = measured
        .rows
        .iter()
        .map(|(_, _, x0, x1)| (x1 - x0).max(0.0))
        .sum();

    if total_width <= 0.0 {
        return Vec::new();
    }

    let mut remaining = progress * total_width;
    let mut edge: Option<(usize, f32, bool)> = None;

    for (row_idx, (_, _, x0, x1)) in measured.rows.iter().enumerate() {
        let row_width = (x1 - x0).max(0.0);
        if row_width <= 0.0 {
            continue;
        }
        let take = remaining.min(row_width);
        remaining -= take;
        if take > 0.0 {
            fills.push(SweepFill {
                row: row_idx,
                x0: *x0,
                x1: x0 + take,
                alpha: 1.0,
            });
        }
        if take < row_width {
            let front = x0 + take;
            // Check if any word on this row is RTL.
            let rtl = measured
                .words
                .iter()
                .flatten()
                .any(|b| b.row == row_idx && b.rtl);
            edge = Some((row_idx, front, rtl));
            break;
        }
    }

    // 12-step velvet edge.
    if let Some((row, front, rtl)) = edge {
        fills.extend(velvet_edge(row, front, rtl, edge_width_px));
    }

    fills
}

// ---------------------------------------------------------------------------
// Instrumental break dots
// ---------------------------------------------------------------------------

/// The state of the instrumental break dots for one frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct BreakDotsState {
    /// The line index the dots precede.
    pub before_line: usize,
    /// The fill level of each of the 3 dots (0.0..1.0).
    pub dots: [f32; 3],
    /// Overall opacity of the dots row (fade-in/out).
    pub opacity: f32,
}

/// Whether the break dots should show, and if so their per-dot fill and
/// opacity.
///
/// Returns `Some` when `synced` is true and either:
/// (a) `active_index` is `None` and the first line's `time_ms >=
///     BREAK_DOTS_MIN_MS` and `clock_ms < lines[0].time_ms` (pre-roll), or
/// (b) `active_index == Some(i)` and the gap to the next line is >=
///     `BREAK_DOTS_MIN_MS` and the playhead is past the line's singing
///     window but before the next line.
pub(crate) fn break_dots_state(
    lines: &[LrcLine],
    synced: bool,
    active_index: Option<usize>,
    clock_ms: u32,
) -> Option<BreakDotsState> {
    if !synced {
        return None;
    }

    // (a) Pre-roll: before the first line.
    if active_index.is_none() {
        let first = lines.first()?;
        if first.time_ms >= BREAK_DOTS_MIN_MS && clock_ms < first.time_ms {
            let gap = first.time_ms;
            let elapsed = clock_ms;
            let remaining = gap.saturating_sub(elapsed);
            return Some(compute_dots(0, elapsed, remaining, gap));
        }
        return None;
    }

    let i = active_index?;
    let current = lines.get(i)?;

    // (b) Explicit empty / whitespace-only LRC line marking an instrumental break.
    if current.text.trim().is_empty() {
        let next_idx = ((i + 1)..lines.len())
            .find(|&j| !lines[j].text.trim().is_empty())
            .unwrap_or(i + 1);
        let next = lines.get(next_idx)?;
        let total_break = next.time_ms.saturating_sub(current.time_ms);
        if total_break < 1_200 || clock_ms < current.time_ms || clock_ms >= next.time_ms {
            return None;
        }
        let elapsed = clock_ms.saturating_sub(current.time_ms);
        let remaining = next.time_ms.saturating_sub(clock_ms);
        return Some(compute_dots(next_idx, elapsed, remaining, total_break));
    }

    let next = lines.get(i + 1)?;

    let gap = next.time_ms.saturating_sub(current.time_ms);
    if gap < BREAK_DOTS_MIN_MS {
        return None;
    }

    // Estimate the singing window for this line.
    let singing_est_ms = if let Some(last_word) = current.words.last() {
        if let Some(end) = last_word.end_ms {
            end.saturating_sub(current.time_ms)
        } else {
            let n = current.words.len() as u32;
            let pace = if n >= 2 {
                let first_start = current.words.first().map_or(0, |w| w.start_ms);
                (last_word.start_ms.saturating_sub(first_start) / (n - 1)).clamp(250, 1500)
            } else {
                800
            };
            last_word
                .start_ms
                .saturating_sub(current.time_ms)
                .saturating_add(pace)
        }
    } else {
        let char_count = current.text.chars().count() as u32;
        (char_count * 120).clamp(2000, 6000)
    };

    let line_end_ms = current.time_ms.saturating_add(singing_est_ms);
    if clock_ms < line_end_ms {
        return None;
    }
    if clock_ms >= next.time_ms {
        return None;
    }

    // The remaining gap after the singing window must be >= 3500 ms.
    let remaining_gap = next.time_ms.saturating_sub(clock_ms);
    if remaining_gap < 3500 {
        return None;
    }

    let elapsed = clock_ms.saturating_sub(line_end_ms);
    let total_break = next.time_ms.saturating_sub(line_end_ms);
    Some(compute_dots(
        i + 1,
        elapsed,
        total_break.saturating_sub(elapsed),
        total_break,
    ))
}

fn compute_dots(before_line: usize, elapsed: u32, remaining: u32, total: u32) -> BreakDotsState {
    let total_f = total as f32;
    let elapsed_f = elapsed as f32;

    // Fade-in: first 500 ms.
    let fade_in = if total_f > 0.0 {
        (elapsed_f / 500.0).clamp(0.0, 1.0)
    } else {
        0.0
    };
    // Fade-out: last 450 ms.
    let fade_out = if total_f > 0.0 {
        (remaining as f32 / 450.0).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let opacity = fade_in.min(fade_out);

    // Each of the 3 dots fills sequentially over the break window.
    let segment = total_f / 3.0;
    let mut dots = [0.0f32; 3];
    for (idx, dot) in dots.iter_mut().enumerate() {
        let seg_start = idx as f32 * segment;
        let seg_end = (idx + 1) as f32 * segment;
        let t = if elapsed_f <= seg_start {
            0.0
        } else if elapsed_f >= seg_end {
            1.0
        } else if segment > 0.0 {
            ((elapsed_f - seg_start) / segment).clamp(0.0, 1.0)
        } else {
            0.0
        };
        *dot = smoothstep(0.0, 1.0, t);
    }

    BreakDotsState {
        before_line,
        dots,
        opacity,
    }
}

// ---------------------------------------------------------------------------
// Hit testing
// ---------------------------------------------------------------------------

/// Find the line index whose slot contains `cursor_y`, given a list of
/// `(line_index, top_y, bottom_y)` spans. Returns `None` when no span
/// contains the cursor.
pub(crate) fn hit_test_line(cursor_y: f32, line_spans: &[(usize, f32, f32)]) -> Option<usize> {
    for &(idx, top, bottom) in line_spans {
        if cursor_y >= top && cursor_y < bottom {
            return Some(idx);
        }
    }
    None
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    // --- palette ---

    #[test]
    fn palette_produces_luminous_ink_for_a_dark_accent() {
        let colors = theater_lyrics_palette([0.05, 0.05, 0.08, 1.0]);
        // Active ink must be bright (luminance > 0.7).
        let lum = luminance(colors.active_ink);
        assert!(lum > 0.7, "dark accent produced dim ink: {lum}");
    }

    #[test]
    fn palette_handles_achromatic_accent() {
        let colors = theater_lyrics_palette([0.3, 0.3, 0.3, 1.0]);
        let lum = luminance(colors.active_ink);
        assert!(lum > 0.7, "achromatic accent produced dim ink: {lum}");
    }

    #[test]
    fn palette_preserves_a_vivid_accent() {
        let colors = theater_lyrics_palette([0.8, 0.2, 0.1, 1.0]);
        // The tint should still carry the accent's hue (r > g > b).
        assert!(colors.active_ink.r > colors.active_ink.g);
        assert!(colors.active_ink.g > colors.active_ink.b);
    }

    #[test]
    fn palette_dot_color_is_tinted_and_luminous() {
        let colors = theater_lyrics_palette([0.1, 0.4, 0.8, 1.0]);
        assert!(colors.dot_color.a > 0.5);
        assert!(luminance(colors.dot_color) > 0.5);
    }

    // --- VerticalLayout ---

    #[test]
    fn from_heights_empty() {
        let layout = VerticalLayout::from_heights(&[], 20.0);
        assert!(layout.tops.is_empty());
        assert_eq!(layout.total_height, 0.0);
        assert_eq!(layout.center_y_at(0.0), 0.0);
        assert_eq!(layout.avg_pitch(17.0), 17.0);
    }

    #[test]
    fn from_heights_single() {
        let layout = VerticalLayout::from_heights(&[33.0], 20.0);
        assert_eq!(layout.tops, vec![0.0]);
        assert_eq!(layout.centers, vec![16.5]);
        assert_eq!(layout.total_height, 33.0);
        assert_eq!(layout.avg_pitch(17.0), 17.0);
    }

    #[test]
    fn from_heights_multiple() {
        let layout = VerticalLayout::from_heights(&[33.0, 33.0, 33.0], 20.0);
        assert_eq!(layout.tops, vec![0.0, 53.0, 106.0]);
        assert_eq!(layout.centers, vec![16.5, 69.5, 122.5]);
        // total = sum(heights) + (n-1)*gap = 99 + 40 = 139.
        assert_eq!(layout.total_height, 139.0);
        // avg pitch = (69.5-16.5 + 122.5-69.5) / 2 = 53.0
        assert_eq!(layout.avg_pitch(0.0), 53.0);
    }

    #[test]
    fn center_y_at_interpolates_and_clamps() {
        let layout = VerticalLayout::from_heights(&[33.0, 33.0, 33.0], 20.0);
        assert_eq!(layout.center_y_at(0.0), 16.5);
        assert_eq!(layout.center_y_at(1.0), 69.5);
        assert_eq!(layout.center_y_at(2.0), 122.5);
        // Halfway between line 0 and 1.
        assert_eq!(layout.center_y_at(0.5), (16.5 + 69.5) / 2.0);
        // Clamped above.
        assert_eq!(layout.center_y_at(5.0), 122.5);
        // Clamped below.
        assert_eq!(layout.center_y_at(-3.0), 16.5);
    }

    // --- scroll easing & stagger ---

    #[test]
    fn theater_scroll_ease_endpoints() {
        assert_eq!(theater_scroll_ease(0.0), 0.0);
        assert_eq!(theater_scroll_ease(1.0), 1.0);
        assert_eq!(theater_scroll_ease(-0.5), 0.0);
        assert_eq!(theater_scroll_ease(1.5), 1.0);
    }

    #[test]
    fn theater_scroll_ease_monotonic() {
        let mut prev = 0.0;
        for step in 1..=100 {
            let t = step as f32 / 100.0;
            let v = theater_scroll_ease(t);
            assert!(v >= prev, "ease not monotonic at t={t}");
            prev = v;
        }
    }

    #[test]
    fn staggered_camera_y_no_duration_jumps_to_target() {
        assert_eq!(staggered_camera_y(0, 0.0, 100.0, 200.0, 0.0, 0.0), 200.0);
        assert_eq!(
            staggered_camera_y(5, 2.0, 100.0, 200.0, 1000.0, -1.0),
            200.0
        );
    }

    #[test]
    fn staggered_camera_y_delay_increases_with_distance() {
        // Close line: at t=0.5 (260 ms into a 520 ms glide) it should be
        // well past the start.
        let close = staggered_camera_y(0, 0.0, 0.0, 100.0, 260.0, 520.0);
        // Far line (5 slots away): delay = 5*28 = 140, capped at 160.
        // local_t = (260-160)/520 = 0.192, so it should be near the start.
        let far = staggered_camera_y(5, 0.0, 0.0, 100.0, 260.0, 520.0);
        assert!(
            close > far,
            "close line {close} should be ahead of far line {far}"
        );
    }

    #[test]
    fn staggered_camera_y_monotonic_in_elapsed() {
        let prev = staggered_camera_y(2, 0.0, 0.0, 100.0, 100.0, 520.0);
        let next = staggered_camera_y(2, 0.0, 0.0, 100.0, 200.0, 520.0);
        assert!(next >= prev, "stagger must not move backwards");
    }

    // --- line alpha & edge fade ---

    #[test]
    fn theater_line_alpha_synced_active_is_full() {
        assert_eq!(theater_line_alpha(0.0, true, LyricsOtherLines::Normal), 1.0);
    }

    #[test]
    fn theater_line_alpha_synced_past_is_dimmer_than_upcoming() {
        let normal = LyricsOtherLines::Normal;
        let past = theater_line_alpha(-1.0, true, normal);
        let upcoming = theater_line_alpha(1.0, true, normal);
        assert!(
            past < upcoming,
            "past {past} should be dimmer than upcoming {upcoming}"
        );
        assert!((past - upcoming * 0.78).abs() < 0.01);
    }

    #[test]
    fn theater_line_alpha_respects_other_lines_choices() {
        // Bright >= Normal >= Dim >= Faint at every distance.
        let order = [
            LyricsOtherLines::Bright,
            LyricsOtherLines::Normal,
            LyricsOtherLines::Dim,
            LyricsOtherLines::Faint,
        ];
        for offset in [-3.0, -2.0, -1.0, 1.0, 2.0, 3.0] {
            let alphas: Vec<f32> = order
                .iter()
                .map(|&o| theater_line_alpha(offset, true, o))
                .collect();
            for pair in alphas.windows(2) {
                assert!(pair[0] >= pair[1], "at {offset}: {alphas:?} must not rise");
            }
        }
    }

    #[test]
    fn theater_line_alpha_plain_flat_band_then_falloff() {
        // Within the band: full brightness.
        assert_eq!(
            theater_line_alpha(0.0, false, LyricsOtherLines::Normal),
            1.0
        );
        assert_eq!(
            theater_line_alpha(1.0, false, LyricsOtherLines::Normal),
            1.0
        );
        assert_eq!(
            theater_line_alpha(2.0, false, LyricsOtherLines::Normal),
            1.0
        );
        // Past the band: falloff.
        let past = theater_line_alpha(3.0, false, LyricsOtherLines::Normal);
        assert!(past < 1.0);
        assert!(past > 0.0);
    }

    #[test]
    fn edge_fade_alpha_inside_viewport_is_full() {
        assert_eq!(edge_fade_alpha(500.0, 0.0, 1000.0), 1.0);
    }

    #[test]
    fn edge_fade_alpha_fades_at_top_and_bottom() {
        // Top 12 % of a 1000 px viewport = 120 px.
        assert!(edge_fade_alpha(60.0, 0.0, 1000.0) < 1.0);
        assert!(edge_fade_alpha(0.0, 0.0, 1000.0) == 0.0);
        // Bottom 16 % = 160 px.
        assert!(edge_fade_alpha(940.0, 0.0, 1000.0) < 1.0);
        assert!(edge_fade_alpha(1000.0, 0.0, 1000.0) == 0.0);
    }

    #[test]
    fn edge_fade_zero_height_is_zero() {
        assert_eq!(edge_fade_alpha(0.0, 0.0, 0.0), 0.0);
    }

    // --- velvet word fills ---

    fn two_word_layout() -> TheaterMeasuredLine {
        TheaterMeasuredLine {
            words: vec![
                vec![TheaterWordBox {
                    row: 0,
                    x0: 10.0,
                    x1: 40.0,
                    rtl: false,
                }],
                vec![TheaterWordBox {
                    row: 0,
                    x0: 50.0,
                    x1: 90.0,
                    rtl: false,
                }],
            ],
            rows: vec![(0.0, 22.0, 0.0, 100.0)],
        }
    }

    fn fill(row: usize, x0: f32, x1: f32, alpha: f32) -> SweepFill {
        SweepFill { row, x0, x1, alpha }
    }

    #[test]
    fn velvet_word_fills_off_returns_empty() {
        let layout = two_word_layout();
        let cursor = WordCursor {
            sung: 2,
            current: None,
        };
        assert!(velvet_word_fills(&layout, cursor, LyricsWordHighlight::Off, 0.0, 1.0).is_empty());
    }

    #[test]
    fn velvet_word_fills_sweep_union_and_edge() {
        let layout = two_word_layout();
        let cursor = WordCursor {
            sung: 0,
            current: Some((0, 0.5)),
        };
        let fills = velvet_word_fills(&layout, cursor, LyricsWordHighlight::Sweep, 0.0, 1.0);
        // First word half-lit: 10..25, then 12 edge steps.
        assert_eq!(fills[0], fill(0, 10.0, 25.0, 1.0));
        assert_eq!(fills.len(), 1 + 12);
        // Edge alphas descend.
        for window in fills[1..].windows(2) {
            assert!(window[0].alpha >= window[1].alpha, "edge must descend");
        }
    }

    #[test]
    fn velvet_word_fills_word_mode_pops_current_word() {
        let layout = two_word_layout();
        let cursor = WordCursor {
            sung: 1,
            current: Some((1, 0.9)),
        };
        let fills = velvet_word_fills(&layout, cursor, LyricsWordHighlight::Word, 75.0, 1.0);
        // Sung word full, current word at half pop ramp (75/150 = 0.5).
        assert_eq!(fills.len(), 1);
        assert_eq!(fills[0], fill(0, 50.0, 90.0, 0.5));
    }

    #[test]
    fn velvet_word_fills_word_mode_full_after_ramp() {
        let layout = two_word_layout();
        let cursor = WordCursor {
            sung: 1,
            current: Some((1, 0.9)),
        };
        let fills = velvet_word_fills(&layout, cursor, LyricsWordHighlight::Word, 300.0, 1.0);
        assert_eq!(fills[0].alpha, 1.0);
    }

    // --- velvet line fills ---

    #[test]
    fn velvet_line_fills_empty_when_no_progress() {
        let measured = TheaterMeasuredLine {
            words: vec![],
            rows: vec![(0.0, 22.0, 0.0, 100.0)],
        };
        let fills = velvet_line_fills(&measured, 0, Some(5000), 10, 0, 1.0);
        assert!(fills.is_empty());
    }

    #[test]
    fn velvet_line_fills_caps_excessive_instrumental_gap() {
        let measured = TheaterMeasuredLine {
            words: vec![],
            rows: vec![(0.0, 22.0, 0.0, 100.0)],
        };
        // Gap of 20000 ms (> 9500) should be capped.
        let fills = velvet_line_fills(&measured, 0, Some(20000), 10, 10000, 1.0);
        // At 10000 ms into a capped duration of (10*140).clamp(2500,9000)=2500,
        // progress should be 1.0 (full sweep).
        assert!(!fills.is_empty());
        // The union fill should cover the whole row.
        assert!(
            fills
                .iter()
                .any(|f| f.alpha == 1.0 && f.x0 == 0.0 && f.x1 == 100.0)
        );
    }

    #[test]
    fn velvet_line_fills_no_next_line_uses_char_count_duration() {
        let measured = TheaterMeasuredLine {
            words: vec![],
            rows: vec![(0.0, 22.0, 0.0, 100.0)],
        };
        // No next line: duration = (10 * 120).clamp(2500, 6500) = 2500.
        let fills = velvet_line_fills(&measured, 0, None, 10, 2500, 1.0);
        assert!(!fills.is_empty());
    }

    #[test]
    fn velvet_line_fills_12_step_edge() {
        let measured = TheaterMeasuredLine {
            words: vec![],
            rows: vec![(0.0, 22.0, 0.0, 100.0)],
        };
        let fills = velvet_line_fills(&measured, 0, Some(5000), 10, 2500, 1.0);
        // At exactly 50 % progress, half the row is lit + 12 edge steps.
        let union: Vec<&SweepFill> = fills.iter().filter(|f| f.alpha == 1.0).collect();
        let edge: Vec<&SweepFill> = fills.iter().filter(|f| f.alpha < 1.0).collect();
        assert_eq!(union.len(), 1);
        assert_eq!(edge.len(), 12);
    }

    // --- break dots ---

    fn line(time_ms: u32, text: &str) -> LrcLine {
        LrcLine {
            time_ms,
            text: text.to_string(),
            words: vec![],
        }
    }

    #[test]
    fn break_dots_pre_roll() {
        let lines = vec![line(10_000, "First"), line(20_000, "Second")];
        let state = break_dots_state(&lines, true, None, 5_000).expect("pre-roll dots");
        assert_eq!(state.before_line, 0);
        assert!(state.opacity > 0.0);
    }

    #[test]
    fn break_dots_no_pre_roll_when_first_line_is_soon() {
        let lines = vec![line(5_000, "First")];
        assert!(break_dots_state(&lines, true, None, 2_000).is_none());
    }

    #[test]
    fn break_dots_mid_song_gap() {
        let lines = vec![line(0, "A"), line(10_000, "B"), line(30_000, "C")];
        // Active line 0, clock at 5000 (past the 2000ms singing window,
        // before the next line at 10000; remaining gap = 5000 >= 3500).
        let state = break_dots_state(&lines, true, Some(0), 5_000).expect("mid-song dots");
        assert_eq!(state.before_line, 1);
    }

    #[test]
    fn break_dots_not_synced_returns_none() {
        let lines = vec![line(10_000, "First")];
        assert!(break_dots_state(&lines, false, None, 5_000).is_none());
    }

    #[test]
    fn break_dots_empty_line_shows_immediately() {
        let lines = vec![
            line(10_000, "Before"),
            line(14_000, ""),
            line(18_000, "After"),
        ];
        let state = break_dots_state(&lines, true, Some(1), 15_500).expect("empty-line break");
        assert_eq!(state.before_line, 2);
        assert!(state.opacity > 0.9);
    }

    #[test]
    fn break_dots_three_dots_fill_sequentially() {
        let lines = vec![line(10_000, "First")];
        let state = break_dots_state(&lines, true, None, 5_000).expect("dots");
        // At 5000 ms into a 10000 ms gap: dot 0 full, dot 1 half, dot 2 empty.
        assert!(state.dots[0] > 0.9);
        assert!(state.dots[1] < 0.6);
        assert!(state.dots[2] < 0.1);
    }

    #[test]
    fn break_dots_fade_in_and_out() {
        let lines = vec![line(10_000, "First")];
        // At 100 ms: fade-in not complete.
        let early = break_dots_state(&lines, true, None, 100).expect("early");
        assert!(early.opacity < 1.0);
        // At 9800 ms (200 ms before end): fade-out started.
        let late = break_dots_state(&lines, true, None, 9_800).expect("late");
        assert!(late.opacity < 1.0);
    }

    // --- hit testing ---

    #[test]
    fn hit_test_line_finds_containing_span() {
        let spans = vec![(0, 0.0, 50.0), (1, 50.0, 100.0), (2, 100.0, 150.0)];
        assert_eq!(hit_test_line(25.0, &spans), Some(0));
        assert_eq!(hit_test_line(75.0, &spans), Some(1));
        assert_eq!(hit_test_line(125.0, &spans), Some(2));
    }

    #[test]
    fn hit_test_line_returns_none_outside() {
        let spans = vec![(0, 0.0, 50.0)];
        assert_eq!(hit_test_line(-1.0, &spans), None);
        assert_eq!(hit_test_line(50.0, &spans), None);
        assert_eq!(hit_test_line(100.0, &spans), None);
    }

    #[test]
    fn hit_test_line_empty_spans() {
        assert_eq!(hit_test_line(0.0, &[]), None);
    }
}
