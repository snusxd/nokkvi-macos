//! Theater Mode lyrics renderer — a `Widget` that draws the lyric column
//! centered on the live center position with Radiant Lyrics-inspired styling:
//! cover-tinted glow, velvet word/line sweeps, word lift/swell, instrumental
//! break dots, click-to-seek, and plain wheel scroll.
//!
//! This is the Theater Mode counterpart to [`lyrics_viewport::LyricViewport`].
//! Where the viewport draws a uniform slot-height column with a glyph halo,
//! the theater renderer draws variable-height shaped paragraphs with a soft
//! multi-pass radiant glow and a velvet sweep front.

use std::{
    sync::atomic::{AtomicU32, Ordering},
    time::Instant,
};

use iced::{
    Background, Color, Element, Event, Length, Pixels, Rectangle, Size, Theme, Widget as _,
    advanced::{
        Renderer as _, Shell, layout, renderer,
        text::{
            self as advanced_text, Paragraph as ParagraphTrait, Renderer as TextRenderer, Text,
            paragraph::Plain,
        },
        widget::{self, Widget},
    },
    mouse,
    widget::text::Wrapping,
};
use nokkvi_data::types::{
    lyrics::LrcLine,
    player_settings::{LyricsAlignment, LyricsOtherLines, LyricsWordHighlight},
};

use crate::{
    theme,
    widgets::{
        lyrics_viewport::LyricsPanelData,
        theater_backdrop::{
            BACKDROP_WAVE_DURATION, BackdropWaveState, backdrop_wave_side, current_backdrop_wave,
        },
        theater_lyrics_layout::{
            ACTIVE_ANCHOR_FRACTION, SweepFill, THEATER_FONT_SIZE, THEATER_H_PAD, THEATER_LINE_GAP,
            THEATER_LINE_HEIGHT, THEATER_SCROLL_DURATION_MS, TheaterLyricsColors,
            TheaterMeasuredLine, TheaterWordBox, VerticalLayout, break_dots_state, edge_fade_alpha,
            hit_test_line, staggered_camera_y, theater_line_alpha, theater_lyrics_palette,
            velvet_line_fills, velvet_word_fills,
        },
        theater_lyrics_scale::{
            ACTIVE_LINE_SCALE, LineScaleAnim, centered_line_top, invariant_wrap_width,
            quantize_scale, scale_ease,
        },
    },
};

// ---------------------------------------------------------------------------
// Manual mouse-wheel scroll on synced lyrics
// ---------------------------------------------------------------------------

/// How long the manual offset holds steady before returning, in milliseconds.
const MANUAL_SCROLL_HOLD_MS: f32 = 4_000.0;

/// How long the smooth return to the active line takes, in milliseconds.
const MANUAL_SCROLL_RETURN_MS: f32 = 520.0;

/// Exponential damping rate (s⁻¹) for smoothing wheel input toward its target.
const MANUAL_SCROLL_SMOOTH_RATE: f32 = 14.0;

/// Last live manual scroll offset (in `f32::to_bits()`), preserved across the
/// `theater_view` → `home_layout + theater_panel` tree remount on Theater Mode
/// exit so the lyric column blurs out from where the user scrolled rather than
/// snapping back to the active line.
static LAST_MANUAL_OFFSET_BITS: AtomicU32 = AtomicU32::new(0);

/// Tracks a user-driven wheel offset on the synced lyric column.
///
/// Wheel notches update `target_offset_y` immediately while `display_offset_y`
/// glides smoothly toward it. After [`MANUAL_SCROLL_HOLD_MS`] of inactivity,
/// the offset eases back to `0.0` over [`MANUAL_SCROLL_RETURN_MS`] using
/// [`scale_ease`].
#[derive(Debug, Clone, Default)]
struct ManualScrollState {
    target_offset_y: f32,
    display_offset_y: f32,
    last_step: Option<Instant>,
    last_wheel: Option<Instant>,
    return_from_y: Option<f32>,
}

impl ManualScrollState {
    /// Advance the smooth wheel damping / return animation to `now`.
    fn step(&mut self, now: Instant) {
        let dt = self.last_step.map_or(0.016, |prev| {
            now.saturating_duration_since(prev).as_secs_f32().min(0.05)
        });
        self.last_step = Some(now);

        let Some(start) = self.last_wheel else {
            return;
        };
        let elapsed_ms = now.saturating_duration_since(start).as_secs_f32() * 1000.0;
        if elapsed_ms < MANUAL_SCROLL_HOLD_MS {
            let alpha = 1.0 - (-dt * MANUAL_SCROLL_SMOOTH_RATE).exp();
            self.display_offset_y += (self.target_offset_y - self.display_offset_y) * alpha;
            if (self.target_offset_y - self.display_offset_y).abs() < 0.1 {
                self.display_offset_y = self.target_offset_y;
            }
            self.return_from_y = None;
        } else if elapsed_ms < MANUAL_SCROLL_HOLD_MS + MANUAL_SCROLL_RETURN_MS {
            let from = *self.return_from_y.get_or_insert(self.display_offset_y);
            let t =
                ((elapsed_ms - MANUAL_SCROLL_HOLD_MS) / MANUAL_SCROLL_RETURN_MS).clamp(0.0, 1.0);
            self.display_offset_y = from * (1.0 - scale_ease(t));
        } else {
            self.reset();
        }
    }

    /// The current animated offset at `now`.
    fn current_offset(&self, now: Instant) -> f32 {
        let Some(start) = self.last_wheel else {
            return 0.0;
        };
        let elapsed_ms = now.saturating_duration_since(start).as_secs_f32() * 1000.0;
        if elapsed_ms < MANUAL_SCROLL_HOLD_MS {
            return self.display_offset_y;
        }
        let return_elapsed = elapsed_ms - MANUAL_SCROLL_HOLD_MS;
        if return_elapsed >= MANUAL_SCROLL_RETURN_MS {
            return 0.0;
        }
        let from = self.return_from_y.unwrap_or(self.display_offset_y);
        let t = (return_elapsed / MANUAL_SCROLL_RETURN_MS).clamp(0.0, 1.0);
        from * (1.0 - scale_ease(t))
    }

    /// Apply a wheel delta, clamping to `[min_offset, max_offset]`.
    ///
    /// Captures the live eased offset if scrolling mid-return so the column
    /// glides smoothly from its current position without a jump.
    fn scroll_by(&mut self, delta_y: f32, min_offset: f32, max_offset: f32, now: Instant) {
        if let Some(start) = self.last_wheel {
            let elapsed_ms = now.saturating_duration_since(start).as_secs_f32() * 1000.0;
            if elapsed_ms >= MANUAL_SCROLL_HOLD_MS {
                let live = self.current_offset(now);
                self.display_offset_y = live;
                self.target_offset_y = live;
            }
        }
        let lo = min_offset.min(max_offset);
        let hi = min_offset.max(max_offset);
        self.target_offset_y = (self.target_offset_y + delta_y).clamp(lo, hi);
        self.return_from_y = None;
        if self.target_offset_y.abs() <= 0.01 && self.display_offset_y.abs() <= 0.01 {
            self.reset();
        } else {
            self.last_wheel = Some(now);
            if self.last_step.is_none() {
                self.last_step = Some(now);
            }
        }
    }

    /// `true` while the hold, damping, or return animation is still in flight.
    fn is_active(&self, now: Instant) -> bool {
        let Some(start) = self.last_wheel else {
            return false;
        };
        if self.target_offset_y.abs() <= 0.01 && self.display_offset_y.abs() <= 0.01 {
            return false;
        }
        let elapsed_ms = now.saturating_duration_since(start).as_secs_f32() * 1000.0;
        elapsed_ms < MANUAL_SCROLL_HOLD_MS + MANUAL_SCROLL_RETURN_MS
    }

    /// Clear the offset and timers.
    fn reset(&mut self) {
        self.target_offset_y = 0.0;
        self.display_offset_y = 0.0;
        self.last_step = None;
        self.last_wheel = None;
        self.return_from_y = None;
    }

    /// If the animation has settled, clear it.
    fn prune_if_settled(&mut self, now: Instant) {
        if !self.is_active(now) {
            self.reset();
        }
    }
}

/// Frozen active-line karaoke sweep snapshot for the outgoing tear sheet.
struct FrozenSweep {
    line: usize,
    rows: Vec<(f32, f32, f32, f32)>,
    fills: Vec<SweepFill>,
}

/// Frozen instrumental-break equalizer snapshot for the outgoing tear sheet.
#[derive(Clone, Copy)]
struct FrozenBreakEq {
    /// Center Y relative to `bounds.y`.
    local_center_y: f32,
    opacity: f32,
    progress: f32,
    clock_ms: u32,
}

/// Outgoing lyric sheet swept away along the backdrop shader's tear line.
///
/// Captures a complete, independent visual snapshot of the outgoing track's
/// paragraphs, active-line scale, palette, karaoke sweep, and break equalizer
/// so nothing mutates or vanishes before the tear seam sweeps over it.
struct TearTransition {
    wave: BackdropWaveState,
    using_backdrop_wave: bool,
    old_paragraphs: Vec<Plain<<iced::Renderer as TextRenderer>::Paragraph>>,
    old_scaled_paragraphs: [Option<ScaledParagraph>; 2],
    old_layout: VerticalLayout,
    old_scroll_y: f32,
    old_active_index: Option<usize>,
    old_synced: bool,
    old_sweep_enabled: bool,
    old_colors: TheaterLyricsColors,
    old_active_sweep: Option<FrozenSweep>,
    old_break_eq: Option<FrozenBreakEq>,
}

/// Horizontal tear-mask parameters evaluated per slice in full-window UV space.
#[derive(Clone, Copy)]
struct TearMask {
    eased: f32,
    clock: f32,
    seed: f32,
    flip: f32,
    window_origin: iced::Point,
    window_size: Size,
    show_old: bool,
}

/// Smoothstep helper matching `theater_cover_fx.rs` (`smoothstep(0.0, 0.78, vis)`).
fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Draw `paragraph` with a Vogel-spiral optical defocus blur matching the cover
/// shader's `blur_t = (1.0 - reveal).powf(1.5)` curve. Zero extra draw calls
/// when `blur_t < 0.005`.
fn fill_paragraph_blurred(
    renderer: &mut iced::Renderer,
    paragraph: &<iced::Renderer as TextRenderer>::Paragraph,
    pos: iced::Point,
    color: Color,
    clip: Rectangle,
    blur_t: f32,
) {
    if color.a <= 0.004 {
        return;
    }
    if blur_t < 0.005 {
        renderer.fill_paragraph(paragraph, pos, color, clip);
        return;
    }
    const TAPS: usize = 10;
    const GOLDEN_ANGLE: f32 = 2.399_963_2;
    let radius = blur_t * 14.0;
    let mut weights = [0.0f32; TAPS];
    let mut w_sum = 0.0f32;
    for (i, slot) in weights.iter_mut().enumerate() {
        let r_norm = ((i as f32 + 0.5) / TAPS as f32).sqrt();
        let w = (-2.2 * r_norm * r_norm).exp();
        *slot = w;
        w_sum += w;
    }
    if w_sum <= 0.0 {
        return;
    }
    for (i, &w) in weights.iter().enumerate() {
        let r = ((i as f32 + 0.5) / TAPS as f32).sqrt() * radius;
        let angle = i as f32 * GOLDEN_ANGLE;
        let tap_pos = iced::Point::new(pos.x + angle.cos() * r, pos.y + angle.sin() * r);
        let tap_color = Color {
            a: color.a * (w / w_sum),
            ..color
        };
        if tap_color.a > 0.003 {
            renderer.fill_paragraph(paragraph, tap_pos, tap_color, clip);
        }
    }
}

/// Draw `paragraph` clipped and feathered along the active backdrop tear line
/// (or directly when no tear wave is in flight).
#[expect(
    clippy::too_many_arguments,
    reason = "per-line draw helper combining paragraph, position, color, clip, vertical center, blur, and optional tear mask"
)]
fn fill_paragraph_masked(
    renderer: &mut iced::Renderer,
    paragraph: &<iced::Renderer as TextRenderer>::Paragraph,
    pos: iced::Point,
    color: Color,
    bounds: Rectangle,
    clip: Rectangle,
    line_center_y: f32,
    blur_t: f32,
    tear_mask: Option<TearMask>,
) {
    let Some(mask) = tear_mask else {
        fill_paragraph_blurred(renderer, paragraph, pos, color, clip, blur_t);
        return;
    };
    const TEAR_SLICES: usize = 24;
    if bounds.width <= 0.0 {
        return;
    }
    let slice_w = bounds.width / TEAR_SLICES as f32;
    let win_w = mask.window_size.width.max(1.0);
    let win_h = mask.window_size.height.max(1.0);
    let v = (mask.window_origin.y + (line_center_y - bounds.y)) / win_h;

    let mut run_start: Option<f32> = None;
    let mut run_end: f32 = bounds.x;
    let flush_full = |renderer: &mut iced::Renderer, start: &mut Option<f32>, end: f32| {
        if let Some(x0) = start.take() {
            let rect = Rectangle {
                x: x0,
                y: bounds.y,
                width: (end - x0).max(0.0),
                height: bounds.height,
            };
            if let Some(inter) = rect.intersection(&clip) {
                fill_paragraph_blurred(renderer, paragraph, pos, color, inter, blur_t);
            }
        }
    };

    for s in 0..TEAR_SLICES {
        let x0 = bounds.x + s as f32 * slice_w;
        let x1 = if s + 1 == TEAR_SLICES {
            bounds.x + bounds.width
        } else {
            x0 + slice_w
        };
        let cx = (x0 + x1) * 0.5;
        let u = (mask.window_origin.x + (cx - bounds.x)) / win_w;
        let side = backdrop_wave_side([u, v], mask.eased, mask.clock, mask.seed, mask.flip);
        let weight = if mask.show_old { side } else { 1.0 - side };

        if weight >= 0.98 {
            if run_start.is_none() {
                run_start = Some(x0);
            }
            run_end = x1;
        } else {
            flush_full(renderer, &mut run_start, run_end);
            if weight > 0.02 {
                let rect = Rectangle {
                    x: x0,
                    y: bounds.y,
                    width: (x1 - x0).max(0.0),
                    height: bounds.height,
                };
                if let Some(inter) = rect.intersection(&clip) {
                    let strip_color = Color {
                        a: color.a * weight,
                        ..color
                    };
                    fill_paragraph_blurred(renderer, paragraph, pos, strip_color, inter, blur_t);
                }
            }
        }
    }
    flush_full(renderer, &mut run_start, run_end);
}

// ---------------------------------------------------------------------------
// Widget
// ---------------------------------------------------------------------------

/// Per-instance shaping cache, stored in the widget tree.
#[derive(Default)]
struct State {
    /// Shaped paragraphs for the current doc.
    paragraphs: Vec<Plain<<iced::Renderer as TextRenderer>::Paragraph>>,
    /// The doc, width, scale and alignment the cache was shaped for.
    cache_key: ShapeKey,
    /// The variable-height layout computed from the shaped paragraphs.
    layout: Option<VerticalLayout>,
    /// The text width the layout was computed at.
    layout_width: f32,
    /// Second cache for the dissolving outgoing sheet (empty when idle).
    out_paragraphs: Vec<Plain<<iced::Renderer as TextRenderer>::Paragraph>>,
    out_cache_key: ShapeKey,
    out_layout: Option<VerticalLayout>,
    /// The no-match note, shaped in `layout` and kept here like the lines.
    empty_paragraph: Plain<<iced::Renderer as TextRenderer>::Paragraph>,
    /// Smooth scale animation for incoming (`1.0 -> 1.24`) and outgoing (`1.24 -> 1.0`) lines.
    scale_anim: LineScaleAnim,
    /// Two-slot cache for the currently animating/enlarged line paragraphs
    /// (at most 1 growing + 1 shrinking line at any time).
    scaled_paragraphs: [Option<ScaledParagraph>; 2],
    /// Active line's measured words for the word-level highlight.
    active_words: Option<ActiveWordLayout>,
    /// Scroll transition state for the jelly-stagger glide.
    last_active: Option<usize>,
    scroll_from_y: f32,
    scroll_to_y: f32,
    scroll_started: Option<Instant>,
    scroll_duration_ms: f32,
    last_doc_hash: u64,
    /// Which synced line the cursor is over (for hover + click-to-seek).
    hovered_line: Option<usize>,
    /// Manual mouse-wheel offset on the synced column (hold + smooth return).
    manual_scroll: ManualScrollState,
    /// Cached metadata for blurring out when `data` becomes `None`.
    last_synced: bool,
    last_text_size: f32,
    last_align: LyricsAlignment,
    last_other_lines: LyricsOtherLines,
    /// Outgoing sheet swept out along the backdrop shader's tear line.
    tear_wave: Option<TearTransition>,
    /// Palette of the previous frame, frozen into `TearTransition` on track switch.
    last_colors: Option<TheaterLyricsColors>,
    /// Frozen active-line sweep of the previous frame for `TearTransition`.
    last_active_sweep: Option<FrozenSweep>,
    /// Whether word/line karaoke sweep was enabled on the previous frame.
    last_sweep_enabled: bool,
    /// Frozen break-equalizer state of the previous frame for `TearTransition`.
    last_break_eq: Option<FrozenBreakEq>,
    /// Last seen window-focus snap epoch; a change snaps lyrics immediately.
    last_snap_epoch: u64,
}

/// What a column's shaping depends on: `(content identity, shaped width,
/// text scale × 100, alignment)`.
type ShapeKey = (u64, u32, u32, LyricsAlignment);

/// The shaping key for a doc of `doc_hash` shaped at `text_width` and
/// `text_scale` with `align` (pure).
fn shape_key(doc_hash: u64, text_width: f32, text_scale: f32, align: LyricsAlignment) -> ShapeKey {
    (
        doc_hash,
        text_width as u32,
        (text_scale * 100.0).round() as u32,
        align,
    )
}

/// Cached scaled paragraph for a line currently enlarged or animating scale.
struct ScaledParagraph {
    line: usize,
    key: ShapeKey,
    scale_quant: u32,
    paragraph: Plain<<iced::Renderer as TextRenderer>::Paragraph>,
    height: f32,
}

/// The active line's measured words, rebuilt when the active line, shaping, or
/// quantized active-line scale changes.
#[derive(Debug)]
struct ActiveWordLayout {
    line: usize,
    /// The shaping cache key the boxes were measured against.
    key: ShapeKey,
    /// `words_hash` of the line's word timing the boxes were cut for.
    words_key: u64,
    /// Quantized scale of the active paragraph the boxes were measured against.
    scale_quant: u32,
    measured: TheaterMeasuredLine,
}

/// FNV-1a over the line texts — cheap doc-identity for the shaping cache.
fn doc_hash(lines: &[LrcLine]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for line in lines {
        for b in line.text.bytes() {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
        h ^= 0x2e;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

/// FNV-1a over a line's word starts, ends and texts — the word-timing half of
/// the active line's measuring key (`doc_hash` covers the text alone).
fn words_hash(line: &LrcLine) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let mut mix = |bytes: &[u8]| {
        for b in bytes {
            h ^= u64::from(*b);
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
    };
    for word in &line.words {
        mix(&word.start_ms.to_le_bytes());
        mix(&word.end_ms.unwrap_or(u32::MAX).to_le_bytes());
        mix(word.text.as_bytes());
        mix(&[0x1f]);
    }
    h
}

/// The text scale for a theater panel of `width` × `height`: the panel fit
/// times the Lyrics: Text Size multiplier, clamped.
fn theater_text_scale(width: f32, height: f32, text_size: f32) -> f32 {
    crate::widgets::lyrics_viewport::lyric_text_scale(width, height, text_size)
}

/// The paragraph alignment that lines a wrapped line's rows up like the line.
fn text_alignment(align: LyricsAlignment) -> advanced_text::Alignment {
    match align {
        LyricsAlignment::Left => advanced_text::Alignment::Left,
        LyricsAlignment::Center => advanced_text::Alignment::Center,
        LyricsAlignment::Right => advanced_text::Alignment::Right,
    }
}

/// Where a shaped line of `width` starts across `bounds`, kept `h_pad` in from
/// the edge it is aligned to (pure).
fn line_x(bounds: Rectangle, h_pad: f32, width: f32, align: LyricsAlignment) -> f32 {
    match align {
        LyricsAlignment::Left => bounds.x + h_pad,
        LyricsAlignment::Center => bounds.x + (bounds.width - width) / 2.0,
        LyricsAlignment::Right => bounds.x + bounds.width - h_pad - width,
    }
}

/// Shape a doc's lines at the scale-invariant wrap width so enlarging any line
/// up to `ACTIVE_LINE_SCALE` never changes its line breaks or pushes neighbors.
/// Returns the base-size paragraphs plus the per-line heights pre-reserved at
/// `ACTIVE_LINE_SCALE` (for `VerticalLayout::from_heights`).
fn shape_lines(
    lines: &[LrcLine],
    text_width: f32,
    scale_factor: Option<f32>,
    text_scale: f32,
    align: LyricsAlignment,
) -> (
    Vec<Plain<<iced::Renderer as TextRenderer>::Paragraph>>,
    Vec<f32>,
) {
    let font_size = THEATER_FONT_SIZE * text_scale;
    let line_height = THEATER_LINE_HEIGHT * text_scale;
    let base_wrap_width = invariant_wrap_width(text_width, 1.0, ACTIVE_LINE_SCALE);
    let font = theme::weighted_ui_font(iced::font::Weight::Bold);
    let mut paragraphs = Vec::with_capacity(lines.len());
    let mut heights = Vec::with_capacity(lines.len());
    for line in lines {
        let text = Text {
            content: line.text.as_str(),
            bounds: Size::new(base_wrap_width, f32::INFINITY),
            size: Pixels(font_size),
            line_height: advanced_text::LineHeight::Absolute(Pixels(line_height)),
            font,
            align_x: text_alignment(align),
            align_y: iced::alignment::Vertical::Top,
            shaping: advanced_text::Shaping::Advanced,
            wrapping: Wrapping::Word,
            ellipsis: advanced_text::Ellipsis::None,
            hint_factor: scale_factor,
        };
        let mut paragraph = Plain::default();
        paragraph.update(text);
        let base_height = paragraph.min_bounds().height.max(line_height);
        heights.push(base_height * ACTIVE_LINE_SCALE);
        paragraphs.push(paragraph);
    }
    (paragraphs, heights)
}

/// Measure the active line's rows (and word boxes when `words` is non-empty)
/// from its shaped paragraph.
fn measure_active_line(
    paragraph: &<iced::Renderer as TextRenderer>::Paragraph,
    text: &str,
    words: &[nokkvi_data::types::lyrics::WordSpan],
) -> Option<TheaterMeasuredLine> {
    let ranges = if words.is_empty() {
        None
    } else {
        word_byte_ranges(text, words)
    };
    let buffer = paragraph.buffer();
    let hint = paragraph.hint_factor().unwrap_or(1.0);
    let scale = if hint.is_finite() && hint > 0.0 {
        1.0 / hint
    } else {
        1.0
    };
    let mut boxes: Vec<Vec<TheaterWordBox>> = ranges
        .as_ref()
        .map_or_else(Vec::new, |r| vec![Vec::new(); r.len()]);
    let mut rows: Vec<(f32, f32, f32, f32)> = Vec::new();
    for (row, run) in buffer.layout_runs().enumerate() {
        if run.line_i != 0 {
            return None;
        }
        let mut row_x0 = f32::INFINITY;
        let mut row_x1 = f32::NEG_INFINITY;
        for glyph in run.glyphs {
            let (x0, x1) = (glyph.x * scale, (glyph.x + glyph.w) * scale);
            row_x0 = row_x0.min(x0);
            row_x1 = row_x1.max(x1);
            if let Some(ranges) = &ranges
                && let Some(word) = ranges.iter().position(|range| range.contains(&glyph.start))
            {
                match boxes.get_mut(word).and_then(|b| b.last_mut()) {
                    Some(last) if last.row == row => {
                        last.x0 = last.x0.min(x0);
                        last.x1 = last.x1.max(x1);
                    }
                    _ => {
                        if let Some(word_boxes) = boxes.get_mut(word) {
                            word_boxes.push(TheaterWordBox {
                                row,
                                x0,
                                x1,
                                rtl: glyph.level.is_rtl(),
                            });
                        }
                    }
                }
            }
        }
        if !row_x0.is_finite() || !row_x1.is_finite() {
            row_x0 = 0.0;
            row_x1 = run.line_w * scale;
        }
        rows.push((
            run.line_top * scale,
            run.line_height * scale,
            row_x0,
            row_x1,
        ));
    }
    if !boxes.is_empty() && boxes.iter().any(Vec::is_empty) {
        boxes.clear();
    }
    Some(TheaterMeasuredLine { words: boxes, rows })
}

/// Byte ranges of `words` inside `text`, found in order.
fn word_byte_ranges(
    text: &str,
    words: &[nokkvi_data::types::lyrics::WordSpan],
) -> Option<Vec<std::ops::Range<usize>>> {
    let mut ranges = Vec::with_capacity(words.len());
    let mut cursor = 0usize;
    for word in words {
        let needle = word.text.trim();
        if needle.is_empty() {
            return None;
        }
        let at = cursor + text.get(cursor..)?.find(needle)?;
        ranges.push(at..at + needle.len());
        cursor = at + needle.len();
    }
    Some(ranges)
}

/// Convert one wheel event into a LINE delta, positive = forward through the
/// sheet. Wheel DOWN (negative `y`) moves the sheet forward.
fn wheel_lines(delta: mouse::ScrollDelta, slot_height: f32) -> f32 {
    match delta {
        mouse::ScrollDelta::Lines { y, .. } => {
            -y * crate::widgets::lyrics_viewport::WHEEL_LINES_PER_NOTCH
        }
        mouse::ScrollDelta::Pixels { y, .. } => {
            if slot_height > 0.0 {
                -y / slot_height
            } else {
                0.0
            }
        }
    }
}

pub(crate) struct TheaterLyricViewport<'a, M> {
    data: Option<LyricsPanelData<'a>>,
    cover_accent: [f32; 4],
    beat_level: f32,
    reveal: f32,
    split_t: f32,
    window_origin: iced::Point,
    window_size: Size,
    wave_flip: f32,
    allow_transitions: bool,
    snap_epoch: u64,
    on_wheel: Option<fn(f32) -> M>,
    on_seek: Option<fn(f32) -> M>,
}

impl<'a, M> TheaterLyricViewport<'a, M> {
    #[expect(
        clippy::too_many_arguments,
        reason = "widget constructor receiving optional lyrics payload, theme/beat inputs, reveal/split blur progress, window geometry for tear-line UV alignment, focus snap state, and callbacks"
    )]
    pub(crate) fn new(
        data: Option<LyricsPanelData<'a>>,
        cover_accent: [f32; 4],
        beat_level: f32,
        reveal: f32,
        split_t: f32,
        window_origin: iced::Point,
        window_size: Size,
        wave_flip: f32,
        allow_transitions: bool,
        snap_epoch: u64,
        on_wheel: Option<fn(f32) -> M>,
        on_seek: Option<fn(f32) -> M>,
    ) -> Self {
        Self {
            data,
            cover_accent,
            beat_level,
            reveal: reveal.clamp(0.0, 1.0),
            split_t: split_t.clamp(0.0, 1.0),
            window_origin,
            window_size,
            wave_flip,
            allow_transitions,
            snap_epoch,
            on_wheel,
            on_seek,
        }
    }

    /// Combined enter/exit + split visibility in `0.0..=1.0`, matching the
    /// cover's blur-in/blur-out curve.
    fn visibility(&self) -> f32 {
        (self.reveal * self.split_t).clamp(0.0, 1.0)
    }

    /// The active line that participates in sweep/word highlighting this frame.
    fn highlight_active_line(&self) -> Option<usize> {
        let data = self.data.as_ref()?;
        if data.word_highlight == LyricsWordHighlight::Off || !data.synced {
            return None;
        }
        data.active_index.filter(|&i| i < data.lines.len())
    }

    /// The current visual camera Y from the previous transition (if any).
    fn current_camera_y(state: &State) -> f32 {
        match state.scroll_started {
            Some(start) if state.scroll_duration_ms > 0.0 => {
                let elapsed_ms = start.elapsed().as_secs_f32() * 1000.0;
                staggered_camera_y(
                    state.last_active.unwrap_or(0),
                    state.last_active.unwrap_or(0) as f32,
                    state.scroll_from_y,
                    state.scroll_to_y,
                    elapsed_ms,
                    state.scroll_duration_ms,
                )
            }
            _ => state.scroll_to_y,
        }
    }

    /// The accent fills over the active line for this frame — supports both
    /// word-timed lines (`velvet_word_fills`) and regular line-only `.lrc`
    /// (`velvet_line_fills`, Radiant Lyrics `normalizeLineData` style).
    fn active_sweep_fills(&self, state: &State, font_size: f32) -> Option<(usize, Vec<SweepFill>)> {
        let data = self.data.as_ref()?;
        let index = self.highlight_active_line()?;
        let line = data.lines.get(index)?;
        let layout = state.active_words.as_ref().filter(|l| l.line == index)?;
        if layout.measured.rows.is_empty() {
            return None;
        }
        let line_end = nokkvi_data::types::lyrics::line_end_ms(data.lines, data.synced, index);
        let edge_width_px = 0.7 * font_size;
        let fills = if !line.words.is_empty() && !layout.measured.words.is_empty() {
            let cursor = line.word_cursor(line_end, data.clock_ms);
            let elapsed_ms = cursor
                .current
                .and_then(|(word, _)| line.word_window(word, line_end))
                .map_or(0.0, |(start, _)| data.clock_ms.saturating_sub(start) as f32);
            velvet_word_fills(
                &layout.measured,
                cursor,
                data.word_highlight,
                elapsed_ms,
                edge_width_px,
            )
        } else {
            velvet_line_fills(
                &layout.measured,
                line.time_ms,
                line_end,
                line.text.chars().count(),
                data.clock_ms,
                edge_width_px,
            )
        };
        Some((index, fills))
    }
}

impl<M> iced::advanced::widget::Meta for TheaterLyricViewport<'_, M> {}

impl<M: 'static> Widget<M, Theme, iced::Renderer> for TheaterLyricViewport<'_, M> {
    fn tag(&self) -> widget::tree::Tag {
        widget::tree::Tag::of::<State>()
    }

    fn state(&self) -> widget::tree::State {
        widget::tree::State::new(State::default())
    }

    fn size(&self) -> Size<Length> {
        Size {
            width: Length::Fill,
            height: Length::Fill,
        }
    }

    fn layout(
        &mut self,
        tree: &mut widget::Tree,
        renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) {
        let bounds = limits.bounds();
        let state = tree.state.downcast_mut::<State>();
        let now = Instant::now();
        let vis = self.visibility();
        let vis_alpha = smoothstep(0.0, 0.78, vis);

        let snap = !self.allow_transitions || self.snap_epoch != state.last_snap_epoch;
        state.last_snap_epoch = self.snap_epoch;
        if snap {
            state.tear_wave = None;
        }

        // Advance active tear transition (locking onto the backdrop wave as
        // soon as the GPU pipeline publishes it on the next frame).
        if let Some(tear) = state.tear_wave.as_mut() {
            if !tear.using_backdrop_wave
                && let Some(bw) = current_backdrop_wave()
            {
                tear.wave = bw;
                tear.using_backdrop_wave = true;
            }
            if now.saturating_duration_since(tear.wave.start).as_secs_f32() >= tear.wave.duration {
                state.tear_wave = None;
            }
        }

        // When lyrics are hidden (`None`), keep cached paragraphs intact while
        // the blur-out animation runs (`vis_alpha > 0.004`), then clear.
        let Some(data) = &self.data else {
            if vis_alpha <= 0.004 {
                LAST_MANUAL_OFFSET_BITS.store(0.0_f32.to_bits(), Ordering::Relaxed);
                if !state.paragraphs.is_empty() {
                    state.paragraphs.clear();
                    state.layout = None;
                    state.cache_key = ShapeKey::default();
                    state.scaled_paragraphs = [None, None];
                    state.active_words = None;
                    state.tear_wave = None;
                    state.last_doc_hash = 0;
                    state.manual_scroll.reset();
                }
            }
            tree.size = bounds;
            return;
        };
        if vis_alpha <= 0.004 {
            LAST_MANUAL_OFFSET_BITS.store(0.0_f32.to_bits(), Ordering::Relaxed);
        }

        let prev_synced = state.last_synced;
        let prev_sweep_enabled = state.last_sweep_enabled;
        state.last_synced = data.synced;
        state.last_sweep_enabled = data.synced && data.word_highlight != LyricsWordHighlight::Off;
        state.last_text_size = data.text_size;
        state.last_align = data.align;
        state.last_other_lines = data.other_lines;

        let text_scale = theater_text_scale(bounds.width, bounds.height, data.text_size);
        let h_pad = THEATER_H_PAD * text_scale;
        let text_width = (bounds.width - 2.0 * h_pad).max(1.0);
        let scale = renderer.hint_factor();
        let align = data.align;
        let new_doc_hash = doc_hash(data.lines);
        let key = shape_key(new_doc_hash, text_width, text_scale, align);

        let doc_changed = state.last_doc_hash != 0 && state.last_doc_hash != new_doc_hash;
        if !snap
            && doc_changed
            && !state.paragraphs.is_empty()
            && !data.lines.is_empty()
            && let Some(old_layout) = state.layout.take()
        {
            let old_max = (state.paragraphs.len().saturating_sub(1)) as f32;
            let old_plain =
                crate::widgets::lyrics_viewport::lyrics_center_pos().clamp(0.0, old_max);
            let old_scroll_y = if prev_synced {
                Self::current_camera_y(state) + state.manual_scroll.current_offset(now)
            } else {
                old_layout.center_y_at(old_plain)
            };
            let (wave, using_backdrop_wave) = if let Some(bw) = current_backdrop_wave() {
                (bw, true)
            } else {
                (
                    BackdropWaveState {
                        start: now,
                        duration: BACKDROP_WAVE_DURATION,
                        seed: (new_doc_hash % 1000) as f32,
                        flip: self.wave_flip,
                    },
                    false,
                )
            };
            let old_colors = state
                .last_colors
                .unwrap_or_else(|| theater_lyrics_palette(self.cover_accent));
            state.tear_wave = Some(TearTransition {
                wave,
                using_backdrop_wave,
                old_paragraphs: std::mem::take(&mut state.paragraphs),
                old_scaled_paragraphs: std::mem::take(&mut state.scaled_paragraphs),
                old_layout,
                old_scroll_y,
                old_active_index: state.last_active,
                old_synced: prev_synced,
                old_sweep_enabled: prev_sweep_enabled,
                old_colors,
                old_active_sweep: state.last_active_sweep.take(),
                old_break_eq: state.last_break_eq.take(),
            });
        }

        if state.cache_key != key {
            state.cache_key = key;
            let (paragraphs, heights) =
                shape_lines(data.lines, text_width, scale, text_scale, align);
            state.paragraphs = paragraphs;
            state.layout = Some(VerticalLayout::from_heights(
                &heights,
                THEATER_LINE_GAP * text_scale,
            ));
            state.layout_width = text_width;
        }

        // Scroll & smooth scale transitions: when synced and the active index
        // changes on the same doc, start a staggered glide and smooth zoom
        // (`1.0 -> ACTIVE_LINE_SCALE` incoming, `ACTIVE_LINE_SCALE -> 1.0`
        // outgoing). On doc change or a plain sheet, snap cleanly.
        if data.synced {
            let new_active = data.active_index;
            let is_new_doc = state.last_doc_hash != new_doc_hash;
            if is_new_doc {
                let first_mount = state.last_doc_hash == 0;
                state.last_doc_hash = new_doc_hash;
                state.scroll_started = None;
                let snap_y = new_active
                    .zip(state.layout.as_ref())
                    .map_or(0.0, |(idx, layout)| layout.center_y_at(idx as f32));
                state.scroll_from_y = snap_y;
                state.scroll_to_y = snap_y;
                state.scale_anim.snap(new_active);
                state.last_active = new_active;
                // On Theater Mode exit, `theater_view` swaps to the home-layout
                // overlay so iced constructs a fresh `State`; restore the live
                // manual scroll offset so the blur-out doesn't snap back.
                if first_mount && self.reveal < 0.999 {
                    let preserved = f32::from_bits(LAST_MANUAL_OFFSET_BITS.load(Ordering::Relaxed));
                    if preserved.abs() > 0.01 {
                        state.manual_scroll.target_offset_y = preserved;
                        state.manual_scroll.display_offset_y = preserved;
                        state.manual_scroll.last_wheel = Some(now);
                        state.manual_scroll.last_step = Some(now);
                        state.manual_scroll.return_from_y = None;
                    } else {
                        state.manual_scroll.reset();
                    }
                } else {
                    state.manual_scroll.reset();
                }
            } else if new_active != state.last_active {
                if let Some(idx) = new_active
                    && let Some(layout) = &state.layout
                {
                    let current_y = Self::current_camera_y(state);
                    state.scroll_from_y = current_y;
                    state.scroll_to_y = layout.center_y_at(idx as f32);
                    state.scroll_duration_ms = THEATER_SCROLL_DURATION_MS;
                    state.scroll_started = Some(now);
                }
                state.scale_anim.retarget(new_active, now);
                state.last_active = new_active;
            }
        } else {
            state.scroll_started = None;
            state.scale_anim.snap(None);
            state.last_active = data.active_index;
            state.last_doc_hash = new_doc_hash;
            state.manual_scroll.reset();
        }
        state.manual_scroll.step(now);
        state.manual_scroll.prune_if_settled(now);
        if self.reveal >= 0.999 {
            LAST_MANUAL_OFFSET_BITS.store(
                state.manual_scroll.current_offset(now).to_bits(),
                Ordering::Relaxed,
            );
        }

        // Refresh the 2-slot scaled paragraph cache for whichever lines are
        // currently enlarged or smoothly animating scale (at most 1 growing +
        // 1 shrinking). Uses `invariant_wrap_width` so line breaks never shift.
        let anim_slots = if data.synced {
            state.scale_anim.animating_lines(now)
        } else {
            [None, None]
        };
        let mut next_scaled: [Option<ScaledParagraph>; 2] = [None, None];
        for (slot_idx, entry) in anim_slots.into_iter().enumerate() {
            let Some((line_idx, line_scale)) = entry else {
                continue;
            };
            let Some(line) = data.lines.get(line_idx) else {
                continue;
            };
            let sq = quantize_scale(line_scale);
            // Reuse an existing cached slot if `(line, key, scale_quant)` matches.
            let reused = state.scaled_paragraphs.iter_mut().find_map(|slot| {
                slot.take_if(|sp| (sp.line, sp.key, sp.scale_quant) == (line_idx, key, sq))
            });
            if let Some(sp) = reused {
                next_scaled[slot_idx] = Some(sp);
            } else {
                let scaled = text_scale * line_scale;
                let s_font_size = THEATER_FONT_SIZE * scaled;
                let s_line_height = THEATER_LINE_HEIGHT * scaled;
                let s_wrap_width = invariant_wrap_width(text_width, line_scale, ACTIVE_LINE_SCALE);
                let mut paragraph = Plain::default();
                paragraph.update(Text {
                    content: line.text.as_str(),
                    bounds: Size::new(s_wrap_width, f32::INFINITY),
                    size: Pixels(s_font_size),
                    line_height: advanced_text::LineHeight::Absolute(Pixels(s_line_height)),
                    font: theme::weighted_ui_font(iced::font::Weight::Bold),
                    align_x: text_alignment(align),
                    align_y: iced::alignment::Vertical::Top,
                    shaping: advanced_text::Shaping::Advanced,
                    wrapping: Wrapping::Word,
                    ellipsis: advanced_text::Ellipsis::None,
                    hint_factor: scale,
                });
                let height = paragraph.min_bounds().height.max(s_line_height);
                next_scaled[slot_idx] = Some(ScaledParagraph {
                    line: line_idx,
                    key,
                    scale_quant: sq,
                    paragraph,
                    height,
                });
            }
        }
        state.scaled_paragraphs = next_scaled;

        // Measure the active line's rows (and word boxes if present) against
        // its current smoothly-scaled paragraph so sweep & swell track the zoom.
        match self.highlight_active_line() {
            Some(i) => {
                let words_key = data.lines.get(i).map_or(0, words_hash);
                let active_scale = state.scale_anim.scale_for_line_at(i, now);
                let sq = quantize_scale(active_scale);
                if state.active_words.as_ref().is_none_or(|layout| {
                    (
                        layout.line,
                        layout.key,
                        layout.words_key,
                        layout.scale_quant,
                    ) != (i, key, words_key, sq)
                }) {
                    let active_para = state
                        .scaled_paragraphs
                        .iter()
                        .flatten()
                        .find(|sp| sp.line == i)
                        .map(|sp| &sp.paragraph)
                        .or_else(|| state.paragraphs.get(i));
                    let measured = active_para
                        .zip(data.lines.get(i))
                        .and_then(|(paragraph, line)| {
                            measure_active_line(paragraph.raw(), &line.text, &line.words)
                        })
                        .unwrap_or_default();
                    state.active_words = Some(ActiveWordLayout {
                        line: i,
                        key,
                        words_key,
                        scale_quant: sq,
                        measured,
                    });
                }
            }
            None => state.active_words = None,
        }

        // Snapshot current palette, active sweep, and break equalizer so an
        // upcoming track switch can freeze the outgoing sheet in its exact
        // pre-switch appearance. While a backdrop wave is already in flight
        // ahead of async lyrics, keep all three frozen for the outgoing doc so
        // nothing flashes or disappears before the tear line sweeps over it.
        let freeze_pre_wave =
            state.tear_wave.is_none() && !doc_changed && !snap && current_backdrop_wave().is_some();
        if state.last_colors.is_none() || !freeze_pre_wave {
            state.last_colors = Some(theater_lyrics_palette(self.cover_accent));
        }
        if !freeze_pre_wave {
            let active_line_scale = data
                .active_index
                .map_or(1.0, |i| state.scale_anim.scale_for_line_at(i, now));
            state.last_active_sweep = self
                .active_sweep_fills(state, THEATER_FONT_SIZE * text_scale * active_line_scale)
                .and_then(|(line_idx, fills)| {
                    state
                        .active_words
                        .as_ref()
                        .filter(|l| l.line == line_idx)
                        .map(|l| FrozenSweep {
                            line: line_idx,
                            rows: l.measured.rows.clone(),
                            fills,
                        })
                });
            state.last_break_eq = state.layout.as_ref().and_then(|layout| {
                let dots_state =
                    break_dots_state(data.lines, data.synced, data.active_index, data.clock_ms)?;
                let target_idx = data.active_index.unwrap_or(0) as f32;
                let elapsed_ms = state
                    .scroll_started
                    .map_or(0.0, |s| s.elapsed().as_secs_f32() * 1000.0);
                let manual_offset_y = if data.synced {
                    state.manual_scroll.current_offset(now)
                } else {
                    0.0
                };
                let local_anchor_y = bounds.height * ACTIVE_ANCHOR_FRACTION;
                let local_center_y = break_eq_center_y(
                    data.lines,
                    layout,
                    &state.paragraphs,
                    &state.scaled_paragraphs,
                    dots_state.before_line,
                    local_anchor_y,
                    ColumnScroll {
                        target_idx,
                        from_y: state.scroll_from_y,
                        to_y: state.scroll_to_y,
                        elapsed_ms,
                        duration_ms: state.scroll_duration_ms,
                        manual_offset_y,
                    },
                    text_scale,
                );
                let progress = (dots_state.dots[0] + dots_state.dots[1] + dots_state.dots[2]) / 3.0;
                Some(FrozenBreakEq {
                    local_center_y,
                    opacity: dots_state.opacity,
                    progress,
                    clock_ms: data.clock_ms,
                })
            });
        }

        // The no-match note.
        if data.lines.is_empty()
            && let Some(message) = data.empty_message
        {
            let font_size = (THEATER_FONT_SIZE - 2.0) * text_scale;
            let line_height = THEATER_LINE_HEIGHT * text_scale;
            state.empty_paragraph.update(Text {
                content: message,
                bounds: Size::new(text_width, f32::INFINITY),
                size: Pixels(font_size),
                line_height: advanced_text::LineHeight::Absolute(Pixels(line_height)),
                font: theme::weighted_ui_font(iced::font::Weight::Bold),
                align_x: text_alignment(align),
                align_y: iced::alignment::Vertical::Top,
                shaping: advanced_text::Shaping::Advanced,
                wrapping: Wrapping::Word,
                ellipsis: advanced_text::Ellipsis::None,
                hint_factor: scale,
            });
        }

        // Dissolving outgoing sheet.
        if let Some(dissolve) = &data.dissolve {
            let out_key = shape_key(doc_hash(dissolve.lines), text_width, text_scale, align);
            if state.out_cache_key != out_key {
                state.out_cache_key = out_key;
                let (paragraphs, heights) =
                    shape_lines(dissolve.lines, text_width, scale, text_scale, align);
                state.out_paragraphs = paragraphs;
                state.out_layout = Some(VerticalLayout::from_heights(
                    &heights,
                    THEATER_LINE_GAP * text_scale,
                ));
            }
        } else if !state.out_paragraphs.is_empty() {
            state.out_paragraphs = Vec::new();
            state.out_cache_key = ShapeKey::default();
            state.out_layout = None;
        }

        tree.size = bounds;
    }

    fn draw(
        &self,
        tree: &widget::Tree,
        renderer: &mut iced::Renderer,
        _theme: &Theme,
        _style: &renderer::Style,
        layout: layout::Layout,
        _cursor: mouse::Cursor,
        _viewport: &Rectangle,
    ) {
        let vis = self.visibility();
        let vis_alpha = smoothstep(0.0, 0.78, vis);
        if vis_alpha <= 0.004 {
            return;
        }
        let blur_t = (1.0 - vis).powf(1.5);

        let state = tree.state.downcast_ref::<State>();
        let bounds = layout.bounds();
        let text_size = self
            .data
            .as_ref()
            .map_or_else(|| state.last_text_size.max(0.5), |d| d.text_size);
        let align = self.data.as_ref().map_or(state.last_align, |d| d.align);
        let other_lines = self
            .data
            .as_ref()
            .map_or(state.last_other_lines, |d| d.other_lines);
        let synced = self.data.as_ref().map_or(state.last_synced, |d| d.synced);
        let active_index = self
            .data
            .as_ref()
            .map_or(state.last_active, |d| d.active_index);

        let text_scale = theater_text_scale(bounds.width, bounds.height, text_size);
        let h_pad = THEATER_H_PAD * text_scale;
        let font_size = THEATER_FONT_SIZE * text_scale;

        let colors = if state.tear_wave.is_none() && current_backdrop_wave().is_some() {
            state
                .last_colors
                .unwrap_or_else(|| theater_lyrics_palette(self.cover_accent))
        } else {
            theater_lyrics_palette(self.cover_accent)
        };

        // Empty state (only when live data is present and empty).
        if let Some(data) = &self.data
            && data.lines.is_empty()
            && data.dissolve.is_none()
            && state.tear_wave.is_none()
        {
            if data.empty_message.is_some() {
                let paragraph = state.empty_paragraph.raw();
                let size = paragraph.min_bounds();
                let pos = iced::Point::new(
                    line_x(bounds, h_pad, size.width, align),
                    bounds.y + (bounds.height - size.height) / 2.0,
                );
                let color = Color {
                    a: colors.future_ink.a * vis_alpha,
                    ..colors.future_ink
                };
                renderer.with_layer(bounds, |renderer| {
                    fill_paragraph_blurred(renderer, paragraph, pos, color, bounds, blur_t);
                });
            }
            return;
        }

        if state.paragraphs.is_empty() && state.tear_wave.is_none() {
            return;
        }

        let layout_ref = state.layout.as_ref();
        let max_idx = (state.paragraphs.len().saturating_sub(1)) as f32;
        let plain_center = if !synced || active_index.is_some() {
            crate::widgets::lyrics_viewport::lyrics_center_pos().clamp(0.0, max_idx)
        } else {
            0.0
        };

        let target_idx = active_index.unwrap_or(0) as f32;
        let elapsed_ms = state
            .scroll_started
            .map_or(0.0, |s| s.elapsed().as_secs_f32() * 1000.0);
        let scroll_duration = state.scroll_duration_ms;

        let anchor_y = bounds.y + bounds.height * ACTIVE_ANCHOR_FRACTION;
        let dissolve_opt = if state.tear_wave.is_some() {
            None
        } else {
            self.data.as_ref().and_then(|d| d.dissolve)
        };
        let incoming_factor = dissolve_opt.map_or(1.0, |d| d.progress) * vis_alpha;

        renderer.with_layer(bounds, |renderer| {
            let now = Instant::now();
            let manual_offset_y = if synced {
                state.manual_scroll.current_offset(now)
            } else {
                0.0
            };

            let (old_tear_mask, new_tear_mask) = if let Some(tear) = &state.tear_wave {
                let clock = now.saturating_duration_since(tear.wave.start).as_secs_f32();
                let lin = (clock / tear.wave.duration.max(0.001)).clamp(0.0, 1.0);
                let eased = lin * lin * (3.0 - 2.0 * lin);
                let base = TearMask {
                    eased,
                    clock,
                    seed: tear.wave.seed,
                    flip: tear.wave.flip,
                    window_origin: self.window_origin,
                    window_size: self.window_size,
                    show_old: true,
                };
                (
                    Some(base),
                    Some(TearMask {
                        show_old: false,
                        ..base
                    }),
                )
            } else {
                (None, None)
            };

            // Outgoing sheet along the backdrop shader's tear line.
            if let Some(tear) = &state.tear_wave {
                let old_target = tear.old_active_index.unwrap_or(0) as f32;
                let old_scroll = ColumnScroll {
                    target_idx: old_target,
                    from_y: tear.old_scroll_y,
                    to_y: tear.old_scroll_y,
                    elapsed_ms: 0.0,
                    duration_ms: 0.0,
                    manual_offset_y: 0.0,
                };
                let old_sweep = tear.old_active_sweep.as_ref().map(|fs| ActiveSweepFrame {
                    line: fs.line,
                    rows: &fs.rows,
                    fills: &fs.fills,
                });
                draw_theater_column(
                    renderer,
                    &tear.old_paragraphs,
                    &tear.old_scaled_paragraphs,
                    bounds,
                    &tear.old_layout,
                    anchor_y,
                    old_scroll,
                    vis_alpha,
                    tear.old_active_index,
                    None,
                    tear.old_synced,
                    tear.old_sweep_enabled,
                    &tear.old_colors,
                    text_scale,
                    align,
                    other_lines,
                    old_sweep,
                    blur_t,
                    old_tear_mask,
                );
            } else if let Some(dissolve) = dissolve_opt
                && let Some(out_layout) = &state.out_layout
            {
                let out_max = (dissolve.lines.len().saturating_sub(1)) as f32;
                let out_center = dissolve.center.clamp(0.0, out_max);
                let out_y = out_layout.center_y_at(out_center);
                let out_scroll = ColumnScroll {
                    target_idx: out_center,
                    from_y: out_y,
                    to_y: out_y,
                    elapsed_ms: 0.0,
                    duration_ms: 0.0,
                    manual_offset_y: 0.0,
                };
                draw_theater_column(
                    renderer,
                    &state.out_paragraphs,
                    &[None, None],
                    bounds,
                    out_layout,
                    anchor_y,
                    out_scroll,
                    (1.0 - dissolve.progress) * vis_alpha,
                    None,
                    None,
                    dissolve.synced,
                    false,
                    &colors,
                    text_scale,
                    align,
                    other_lines,
                    None,
                    blur_t,
                    None,
                );
            }

            // Incoming / active sheet.
            if let Some(layout) = layout_ref {
                let sweep_enabled = self.data.as_ref().map_or(state.last_sweep_enabled, |d| {
                    d.synced && d.word_highlight != LyricsWordHighlight::Off
                });
                let use_frozen_pre_wave =
                    state.tear_wave.is_none() && current_backdrop_wave().is_some();
                let live_sweep_fills = if use_frozen_pre_wave {
                    None
                } else {
                    let active_line_scale =
                        active_index.map_or(1.0, |i| state.scale_anim.scale_for_line_at(i, now));
                    self.active_sweep_fills(state, font_size * active_line_scale)
                };
                let active_sweep = if use_frozen_pre_wave {
                    state.last_active_sweep.as_ref().map(|fs| ActiveSweepFrame {
                        line: fs.line,
                        rows: &fs.rows,
                        fills: &fs.fills,
                    })
                } else {
                    live_sweep_fills.as_ref().and_then(|(line_idx, fills)| {
                        state
                            .active_words
                            .as_ref()
                            .filter(|l| l.line == *line_idx)
                            .map(|l| ActiveSweepFrame {
                                line: *line_idx,
                                rows: &l.measured.rows,
                                fills,
                            })
                    })
                };
                let scroll = if synced {
                    ColumnScroll {
                        target_idx,
                        from_y: state.scroll_from_y,
                        to_y: state.scroll_to_y,
                        elapsed_ms,
                        duration_ms: scroll_duration,
                        manual_offset_y,
                    }
                } else {
                    let y = layout.center_y_at(plain_center);
                    ColumnScroll {
                        target_idx: plain_center,
                        from_y: y,
                        to_y: y,
                        elapsed_ms: 0.0,
                        duration_ms: 0.0,
                        manual_offset_y: 0.0,
                    }
                };
                draw_theater_column(
                    renderer,
                    &state.paragraphs,
                    &state.scaled_paragraphs,
                    bounds,
                    layout,
                    anchor_y,
                    scroll,
                    incoming_factor,
                    active_index,
                    if self.data.is_some() {
                        state.hovered_line
                    } else {
                        None
                    },
                    synced,
                    sweep_enabled,
                    &colors,
                    text_scale,
                    align,
                    other_lines,
                    active_sweep,
                    blur_t,
                    new_tear_mask,
                );
            }

            // Outgoing instrumental break mini-equalizer swept along the old
            // side of the tear line so the 3 dots stay until the tear passes.
            if let Some(tear) = &state.tear_wave
                && let Some(old_eq) = tear.old_break_eq
                && blur_t < 0.5
            {
                let eq_center_y = bounds.y + old_eq.local_center_y;
                let tear_weight = if let Some(mask) = old_tear_mask {
                    let eq_cx = match align {
                        LyricsAlignment::Left => bounds.x + h_pad + 20.0 * text_scale,
                        LyricsAlignment::Center => bounds.center_x(),
                        LyricsAlignment::Right => {
                            bounds.x + bounds.width - h_pad - 20.0 * text_scale
                        }
                    };
                    let u = (mask.window_origin.x + (eq_cx - bounds.x))
                        / mask.window_size.width.max(1.0);
                    let v = (mask.window_origin.y + (eq_center_y - bounds.y))
                        / mask.window_size.height.max(1.0);
                    backdrop_wave_side([u, v], mask.eased, mask.clock, mask.seed, mask.flip)
                } else {
                    1.0
                };
                draw_break_equalizer(
                    renderer,
                    bounds,
                    eq_center_y,
                    old_eq.opacity * vis_alpha * tear_weight,
                    old_eq.progress,
                    old_eq.clock_ms,
                    self.beat_level,
                    h_pad,
                    text_scale,
                    align,
                    &tear.old_colors,
                );
            }

            // Instrumental break mini-equalizer (active center, positioned cleanly
            // at the vertical midpoint between the surrounding lines).
            if state.tear_wave.is_none()
                && current_backdrop_wave().is_some()
                && let Some(old_eq) = state.last_break_eq
                && blur_t < 0.5
            {
                draw_break_equalizer(
                    renderer,
                    bounds,
                    bounds.y + old_eq.local_center_y,
                    old_eq.opacity * vis_alpha,
                    old_eq.progress,
                    old_eq.clock_ms,
                    self.beat_level,
                    h_pad,
                    text_scale,
                    align,
                    &colors,
                );
            } else if let Some(data) = &self.data
                && let Some(layout) = layout_ref
                && blur_t < 0.5
                && let Some(dots_state) =
                    break_dots_state(data.lines, data.synced, data.active_index, data.clock_ms)
            {
                let eq_center_y = break_eq_center_y(
                    data.lines,
                    layout,
                    &state.paragraphs,
                    &state.scaled_paragraphs,
                    dots_state.before_line,
                    anchor_y,
                    ColumnScroll {
                        target_idx,
                        from_y: state.scroll_from_y,
                        to_y: state.scroll_to_y,
                        elapsed_ms,
                        duration_ms: scroll_duration,
                        manual_offset_y,
                    },
                    text_scale,
                );
                let break_progress =
                    (dots_state.dots[0] + dots_state.dots[1] + dots_state.dots[2]) / 3.0;
                let tear_weight = if let Some(mask) = new_tear_mask {
                    let eq_cx = match align {
                        LyricsAlignment::Left => bounds.x + h_pad + 20.0 * text_scale,
                        LyricsAlignment::Center => bounds.center_x(),
                        LyricsAlignment::Right => {
                            bounds.x + bounds.width - h_pad - 20.0 * text_scale
                        }
                    };
                    let u = (mask.window_origin.x + (eq_cx - bounds.x))
                        / mask.window_size.width.max(1.0);
                    let v = (mask.window_origin.y + (eq_center_y - bounds.y))
                        / mask.window_size.height.max(1.0);
                    let side =
                        backdrop_wave_side([u, v], mask.eased, mask.clock, mask.seed, mask.flip);
                    1.0 - side
                } else {
                    1.0
                };
                draw_break_equalizer(
                    renderer,
                    bounds,
                    eq_center_y,
                    dots_state.opacity * vis_alpha * tear_weight,
                    break_progress,
                    data.clock_ms,
                    self.beat_level,
                    h_pad,
                    text_scale,
                    align,
                    &colors,
                );
            }
        });
    }

    fn update(
        &mut self,
        tree: &mut widget::Tree,
        event: &Event,
        layout: layout::Layout,
        cursor: mouse::Cursor,
        _renderer: &iced::Renderer,
        shell: &mut Shell<'_, M>,
        _viewport: &Rectangle,
    ) {
        let state = tree.state.downcast_mut::<State>();
        let bounds = layout.bounds();

        if let Event::Window(iced::window::Event::RedrawRequested(_)) = event {
            let now = Instant::now();
            // Step smooth manual wheel damping here (as well as in `layout`)
            // so scrolling while paused runs at full display FPS rather than
            // being throttled to the 10 Hz layout tick.
            state.manual_scroll.step(now);
            let scroll_active = state.scroll_started.is_some_and(|start| {
                start.elapsed().as_secs_f32() * 1000.0 < state.scroll_duration_ms + 180.0
            });
            if scroll_active
                || state.scale_anim.is_animating(now)
                || state.manual_scroll.is_active(now)
                || state.tear_wave.is_some()
            {
                shell.request_redraw();
            }
            return;
        }

        let Some(data) = &self.data else {
            return;
        };
        if self.visibility() < 0.5 {
            return;
        }

        let text_scale = theater_text_scale(bounds.width, bounds.height, data.text_size);
        let manual_offset_y = if data.synced {
            state.manual_scroll.current_offset(Instant::now())
        } else {
            0.0
        };
        let line_spans = compute_line_spans(
            state,
            data.synced,
            data.active_index,
            bounds,
            text_scale,
            manual_offset_y,
        );

        match event {
            Event::Mouse(mouse::Event::CursorMoved { .. } | mouse::Event::CursorLeft) => {
                let new_hover = if data.synced && self.on_seek.is_some() {
                    cursor
                        .position()
                        .and_then(|pos| hit_test_line(pos.y, &line_spans))
                } else {
                    None
                };
                if new_hover != state.hovered_line {
                    state.hovered_line = new_hover;
                    shell.request_redraw();
                }
            }
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                if data.synced
                    && let Some(on_seek) = self.on_seek
                    && let Some(pos) = cursor.position()
                    && let Some(i) = hit_test_line(pos.y, &line_spans)
                    && let Some(line) = data.lines.get(i)
                {
                    // Fold the live manual scroll offset into the camera origin
                    // so clicking a scrolled-to line glides smoothly from where
                    // the user is looking rather than snapping back first.
                    let now = Instant::now();
                    let visual_y =
                        Self::current_camera_y(state) + state.manual_scroll.current_offset(now);
                    state.scroll_from_y = visual_y;
                    state.scroll_to_y = visual_y;
                    state.scroll_started = None;
                    state.manual_scroll.reset();
                    shell.publish(on_seek(line.time_ms as f32 / 1000.0));
                    shell.capture_event();
                    shell.request_redraw();
                }
            }
            Event::Mouse(mouse::Event::WheelScrolled { delta }) => {
                if !cursor.is_over(bounds) {
                    return;
                }
                if data.synced && !data.lines.is_empty() {
                    let slot_h = drawn_slot_height(state, text_scale);
                    let delta_y = wheel_lines(*delta, slot_h) * slot_h;
                    if delta_y != 0.0
                        && let Some(layout) = &state.layout
                    {
                        let base_cam_y = Self::current_camera_y(state);
                        let first_y = layout.centers.first().copied().unwrap_or(0.0);
                        let last_y = layout.centers.last().copied().unwrap_or(0.0);
                        let min_offset = first_y - base_cam_y;
                        let max_offset = last_y - base_cam_y;
                        state.manual_scroll.scroll_by(
                            delta_y,
                            min_offset,
                            max_offset,
                            Instant::now(),
                        );
                        shell.capture_event();
                        shell.request_redraw();
                    }
                } else {
                    let (Some(on_wheel), false) = (self.on_wheel, data.lines.is_empty()) else {
                        return;
                    };
                    let slot_h = drawn_slot_height(state, text_scale);
                    let lines = wheel_lines(*delta, slot_h);
                    if lines != 0.0 {
                        shell.publish(on_wheel(lines));
                        shell.capture_event();
                        shell.request_redraw();
                    }
                }
            }
            _ => {}
        }
    }

    fn mouse_interaction(
        &self,
        tree: &widget::Tree,
        layout: layout::Layout,
        cursor: mouse::Cursor,
        _viewport: &Rectangle,
        _renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        if self.data.is_none() || self.visibility() < 0.5 {
            return mouse::Interaction::default();
        }
        let state = tree.state.downcast_ref::<State>();
        if state.hovered_line.is_some() && cursor.is_over(layout.bounds()) {
            mouse::Interaction::Pointer
        } else {
            mouse::Interaction::default()
        }
    }
}

/// The drawn slot pitch: the shaped layout's average line pitch, floored at one
/// scaled line.
fn drawn_slot_height(state: &State, text_scale: f32) -> f32 {
    let fallback = THEATER_LINE_HEIGHT * text_scale;
    state
        .layout
        .as_ref()
        .map_or(fallback, |l| l.avg_pitch(fallback))
}

/// Recompute the line spans for hit-testing (same math as `draw`).
fn compute_line_spans(
    state: &State,
    synced: bool,
    active_index: Option<usize>,
    bounds: Rectangle,
    text_scale: f32,
    manual_offset_y: f32,
) -> Vec<(usize, f32, f32)> {
    let Some(layout) = &state.layout else {
        return Vec::new();
    };
    let max_idx = (state.paragraphs.len().saturating_sub(1)) as f32;
    let plain_center = if !synced || active_index.is_some() {
        crate::widgets::lyrics_viewport::lyrics_center_pos().clamp(0.0, max_idx)
    } else {
        0.0
    };
    let target_idx = active_index.unwrap_or(0) as f32;
    let elapsed_ms = state
        .scroll_started
        .map_or(0.0, |s| s.elapsed().as_secs_f32() * 1000.0);
    let scroll_duration = state.scroll_duration_ms;
    let anchor_y = bounds.y + bounds.height * ACTIVE_ANCHOR_FRACTION;
    let line_height = THEATER_LINE_HEIGHT * text_scale * ACTIVE_LINE_SCALE;

    let mut spans = Vec::new();
    for i in 0..state.paragraphs.len() {
        let Some(&center_y) = layout.centers.get(i) else {
            continue;
        };
        let cam_y = if synced {
            staggered_camera_y(
                i,
                target_idx,
                state.scroll_from_y,
                state.scroll_to_y,
                elapsed_ms,
                scroll_duration,
            ) + manual_offset_y
        } else {
            layout.center_y_at(plain_center)
        };
        let slot_h = layout.heights.get(i).copied().unwrap_or(line_height);
        let line_top = centered_line_top(anchor_y, center_y, cam_y, slot_h);
        spans.push((i, line_top, line_top + slot_h));
    }
    spans
}

/// Draw one theater lyric column (paragraphs at variable heights) centered on
/// `center_pos`, with the per-line alpha falloff and the active-line glow.
/// Scroll state passed to [`draw_theater_column`] so each line computes its own
/// staggered camera Y and signed slot distance from the active line.
#[derive(Clone, Copy)]
struct ColumnScroll {
    target_idx: f32,
    from_y: f32,
    to_y: f32,
    elapsed_ms: f32,
    duration_ms: f32,
    /// Manual wheel offset added to `cam_y` when the sheet is synced.
    manual_offset_y: f32,
}

/// Borrowed active-line sweep data for one frame.
struct ActiveSweepFrame<'a> {
    line: usize,
    rows: &'a [(f32, f32, f32, f32)],
    fills: &'a [SweepFill],
}

/// Draw one lyric column for Theater Mode.
#[expect(
    clippy::too_many_arguments,
    reason = "the per-frame draw helper; its one caller passes that frame's layout, scroll, and colors"
)]
fn draw_theater_column(
    renderer: &mut iced::Renderer,
    paragraphs: &[Plain<<iced::Renderer as TextRenderer>::Paragraph>],
    scaled_paragraphs: &[Option<ScaledParagraph>; 2],
    bounds: Rectangle,
    layout: &VerticalLayout,
    anchor_y: f32,
    scroll: ColumnScroll,
    alpha_factor: f32,
    active_index: Option<usize>,
    hovered_line: Option<usize>,
    synced: bool,
    sweep_enabled: bool,
    colors: &TheaterLyricsColors,
    text_scale: f32,
    align: LyricsAlignment,
    other_lines: LyricsOtherLines,
    active_sweep: Option<ActiveSweepFrame<'_>>,
    blur_t: f32,
    tear_mask: Option<TearMask>,
) {
    let h_pad = THEATER_H_PAD * text_scale;
    let fallback_h = THEATER_LINE_HEIGHT * text_scale;
    for (i, base_paragraph) in paragraphs.iter().enumerate() {
        let Some(&center_y) = layout.centers.get(i) else {
            continue;
        };
        let cam_y = if synced {
            staggered_camera_y(
                i,
                scroll.target_idx,
                scroll.from_y,
                scroll.to_y,
                scroll.elapsed_ms,
                scroll.duration_ms,
            ) + scroll.manual_offset_y
        } else {
            scroll.to_y
        };
        let is_active = active_index == Some(i);
        let (paragraph, line_height) =
            if let Some(sp) = scaled_paragraphs.iter().flatten().find(|sp| sp.line == i) {
                (&sp.paragraph, sp.height)
            } else {
                let h = base_paragraph.min_bounds().height.max(fallback_h);
                (base_paragraph, h)
            };
        let line_top = centered_line_top(anchor_y, center_y, cam_y, line_height);
        let line_center_y = line_top + line_height * 0.5;

        if line_top + line_height < bounds.y || line_top > bounds.y + bounds.height {
            continue;
        }

        let signed_offset = i as f32 - scroll.target_idx;
        let base_alpha = theater_line_alpha(signed_offset, synced, other_lines)
            * alpha_factor.clamp(0.0, 1.0)
            * edge_fade_alpha(line_center_y, bounds.y, bounds.height);

        let is_hovered = !is_active && hovered_line == Some(i);
        let alpha = if is_hovered {
            (base_alpha + 0.22).min(1.0)
        } else {
            base_alpha
        };

        if alpha <= 0.008 {
            continue;
        }

        let sweep_frame = active_sweep
            .as_ref()
            .filter(|frame| is_active && frame.line == i);

        let base_ink = if is_active {
            if sweep_frame.is_some() || sweep_enabled {
                colors.unsung_ink
            } else {
                colors.active_ink
            }
        } else if is_hovered {
            colors.hover_ink
        } else if i < active_index.unwrap_or(usize::MAX) {
            colors.past_ink
        } else {
            colors.future_ink
        };

        let color = Color {
            a: alpha * base_ink.a,
            ..base_ink
        };

        let pos = iced::Point::new(
            line_x(bounds, h_pad, paragraph.min_bounds().width, align),
            line_top,
        );

        fill_paragraph_masked(
            renderer,
            paragraph.raw(),
            pos,
            color,
            bounds,
            bounds,
            line_center_y,
            blur_t,
            tear_mask,
        );

        // Velvet karaoke sweep over the active line.
        if let Some(frame) = sweep_frame {
            for fill in frame.fills {
                let Some(&(top, height, _x0, _x1)) = frame.rows.get(fill.row) else {
                    continue;
                };
                let fill_alpha = fill.alpha * alpha;
                if fill_alpha < 0.008 {
                    continue;
                }
                let rect = Rectangle {
                    x: pos.x + fill.x0,
                    y: pos.y + top,
                    width: (fill.x1 - fill.x0).max(0.0),
                    height,
                };
                let Some(clip) = rect.intersection(&bounds) else {
                    continue;
                };
                fill_paragraph_masked(
                    renderer,
                    paragraph.raw(),
                    pos,
                    Color {
                        a: fill_alpha,
                        ..colors.active_ink
                    },
                    bounds,
                    clip,
                    line_center_y,
                    blur_t,
                    tear_mask,
                );
            }
        }
    }
}

/// Compute the vertical center Y for the instrumental break equalizer so it
/// sits squarely in the visual gap between the nearest visible (non-empty) line
/// above `before_line` and the nearest visible line at or after `before_line`
/// (or cleanly above the first visible line during a pre-roll intro).
#[expect(
    clippy::too_many_arguments,
    reason = "geometry helper computing the midpoint between the nearest visible lines"
)]
fn break_eq_center_y(
    lines: &[LrcLine],
    layout: &VerticalLayout,
    paragraphs: &[Plain<<iced::Renderer as TextRenderer>::Paragraph>],
    scaled_paragraphs: &[Option<ScaledParagraph>; 2],
    before_line: usize,
    anchor_y: f32,
    scroll: ColumnScroll,
    text_scale: f32,
) -> f32 {
    let fallback_h = THEATER_LINE_HEIGHT * text_scale;
    let line_span = |idx: usize| -> Option<(f32, f32)> {
        let &center_y = layout.centers.get(idx)?;
        let cam_y = staggered_camera_y(
            idx,
            scroll.target_idx,
            scroll.from_y,
            scroll.to_y,
            scroll.elapsed_ms,
            scroll.duration_ms,
        ) + scroll.manual_offset_y;
        let h = scaled_paragraphs
            .iter()
            .flatten()
            .find(|sp| sp.line == idx)
            .map_or_else(
                || {
                    paragraphs
                        .get(idx)
                        .map_or(fallback_h, |p| p.min_bounds().height.max(fallback_h))
                },
                |sp| sp.height,
            );
        let top = centered_line_top(anchor_y, center_y, cam_y, h);
        Some((top, top + h))
    };

    let prev_visible = (0..before_line.min(lines.len()))
        .rev()
        .find(|&j| !lines[j].text.trim().is_empty());
    let next_visible =
        (before_line.min(lines.len())..lines.len()).find(|&j| !lines[j].text.trim().is_empty());

    match (
        prev_visible.and_then(line_span),
        next_visible.and_then(line_span),
    ) {
        (Some((_, prev_bottom)), Some((next_top, _))) => (prev_bottom + next_top) * 0.5,
        (None, Some((next_top, _))) => next_top - 36.0 * text_scale,
        (Some((_, prev_bottom)), None) => prev_bottom + 32.0 * text_scale,
        (None, None) => anchor_y,
    }
}

/// Draw a 3-bar bold pill equalizer (same thickness as the 3 break dots, with
/// an active center bar) during instrumental breaks, reacting smoothly to both
/// `beat_level` and `clock_ms`.
#[expect(
    clippy::too_many_arguments,
    reason = "per-frame break equalizer draw helper carrying bounds, y, opacity, progress, clock, beat, padding, scale, alignment, and palette"
)]
fn draw_break_equalizer(
    renderer: &mut iced::Renderer,
    bounds: Rectangle,
    center_y: f32,
    opacity: f32,
    break_progress: f32,
    clock_ms: u32,
    beat_level: f32,
    h_pad: f32,
    text_scale: f32,
    align: LyricsAlignment,
    colors: &TheaterLyricsColors,
) {
    const WEIGHTS: [f32; 3] = [0.62, 1.0, 0.62];
    const CENTER_IDX: f32 = 1.0;

    let opacity = opacity.clamp(0.0, 1.0);
    if opacity < 0.008 {
        return;
    }

    let bar_w = 8.0 * text_scale;
    let bar_gap = 8.0 * text_scale;
    let step = bar_w + bar_gap;
    let total_w = (WEIGHTS.len() as f32) * bar_w + ((WEIGHTS.len() - 1) as f32) * bar_gap;
    let min_h = bar_w;
    let max_h = 26.0 * text_scale;

    let start_x = match align {
        LyricsAlignment::Left => bounds.x + h_pad,
        LyricsAlignment::Center => bounds.center_x() - total_w * 0.5,
        LyricsAlignment::Right => bounds.x + bounds.width - h_pad - total_w,
    };

    let t = clock_ms as f32 * 0.001;
    let beat = beat_level.clamp(0.0, 1.0);
    let anticipation = 0.85 + 0.25 * break_progress.clamp(0.0, 1.0);

    for (i, &weight) in WEIGHTS.iter().enumerate() {
        let idx = i as f32;
        let dist = (idx - CENTER_IDX).abs();
        let center_focus = (1.0 - dist * 0.55).clamp(0.0, 1.0);

        let w1 = (t * 4.8 - dist * 1.05 + idx * 0.45).sin() * 0.5 + 0.5;
        let w2 = (t * 7.4 + dist * 1.25 - idx * 0.35).sin() * 0.5 + 0.5;
        let wave = 0.62 * w1 + 0.38 * w2;
        let beat_boost = beat * if i == 1 { 1.0 } else { 0.58 };
        let energy = ((0.22 + 0.50 * wave + 0.60 * beat_boost) * anticipation).clamp(0.0, 1.25);

        let bar_h = (min_h + (max_h - min_h) * weight * energy).clamp(min_h, max_h * 1.12);
        let x = start_x + idx * step;
        let y = center_y - bar_h * 0.5;
        let alpha = (0.48 + 0.52 * center_focus) * opacity;

        let bar_color = Color {
            r: colors.dot_color.r + (colors.active_ink.r - colors.dot_color.r) * center_focus * 0.5,
            g: colors.dot_color.g + (colors.active_ink.g - colors.dot_color.g) * center_focus * 0.5,
            b: colors.dot_color.b + (colors.active_ink.b - colors.dot_color.b) * center_focus * 0.5,
            a: alpha,
        };
        renderer.fill_quad(
            renderer::Quad {
                bounds: Rectangle {
                    x,
                    y,
                    width: bar_w,
                    height: bar_h,
                },
                border: iced::Border {
                    radius: iced::border::Radius::from(bar_w * 0.5),
                    ..Default::default()
                },
                shadow: iced::Shadow::default(),
                snap: true,
            },
            Background::Color(bar_color),
        );
    }
}

// ---------------------------------------------------------------------------
// Layer composition
// ---------------------------------------------------------------------------

/// The theater-mode lyric text layer. Sized by the caller to the visible art
/// rect.
#[expect(
    clippy::too_many_arguments,
    reason = "layer builder forwarding optional lyrics payload, theme/beat inputs, reveal/split progress, window geometry for tear-line UV alignment, callbacks, and size"
)]
pub(crate) fn theater_lyrics_layer<'a, Message: 'a + 'static>(
    data: Option<LyricsPanelData<'a>>,
    cover_accent: [f32; 4],
    beat_level: f32,
    reveal: f32,
    split_t: f32,
    window_origin: iced::Point,
    window_size: Size,
    wave_flip: f32,
    allow_transitions: bool,
    snap_epoch: u64,
    on_wheel: Option<fn(f32) -> Message>,
    on_seek: Option<fn(f32) -> Message>,
    width: f32,
    height: f32,
) -> Element<'a, Message> {
    use iced::widget::container;

    container(Element::<Message>::from(
        TheaterLyricViewport::new(
            data,
            cover_accent,
            beat_level,
            reveal,
            split_t,
            window_origin,
            window_size,
            wave_flip,
            allow_transitions,
            snap_epoch,
            on_wheel,
            on_seek,
        )
        .boxed(),
    ))
    .width(Length::Fixed(width))
    .height(Length::Fixed(height))
    .boxed()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn doc_hash_distinguishes_lines() {
        let a = [LrcLine {
            time_ms: 0,
            text: "hello".into(),
            words: vec![],
        }];
        let b = [LrcLine {
            time_ms: 0,
            text: "world".into(),
            words: vec![],
        }];
        assert_ne!(doc_hash(&a), doc_hash(&b));
        assert_eq!(doc_hash(&a), doc_hash(&a));
    }

    #[test]
    fn shape_key_changes_with_width_and_scale_and_align() {
        let a = shape_key(7, 400.0, 1.0, LyricsAlignment::Center);
        let b = shape_key(7, 401.0, 1.0, LyricsAlignment::Center);
        assert_ne!(a, b);
        let c = shape_key(7, 400.0, 1.05, LyricsAlignment::Center);
        assert_ne!(a, c);
        let d = shape_key(7, 400.0, 1.0, LyricsAlignment::Left);
        assert_ne!(a, d);
    }

    #[test]
    fn line_x_places_lines_by_alignment() {
        let bounds = Rectangle {
            x: 100.0,
            y: 0.0,
            width: 400.0,
            height: 300.0,
        };
        let pad = 18.0;
        assert_eq!(line_x(bounds, pad, 120.0, LyricsAlignment::Left), 118.0);
        assert_eq!(line_x(bounds, pad, 120.0, LyricsAlignment::Center), 240.0);
        assert_eq!(line_x(bounds, pad, 120.0, LyricsAlignment::Right), 362.0);
    }

    fn at(start: std::time::Instant, ms: f32) -> std::time::Instant {
        start + std::time::Duration::from_secs_f32(ms / 1000.0)
    }

    fn approx_eq(value: f32, expected: f32, tolerance: f32) -> bool {
        (value - expected).abs() <= tolerance
    }

    fn settle_scroll(state: &mut ManualScrollState, start: std::time::Instant) {
        for frame in 1..=60 {
            state.step(at(start, frame as f32 * 16.0));
        }
    }

    #[test]
    fn manual_scroll_damps_smoothly_and_holds_for_4000_ms() {
        let mut state = ManualScrollState::default();
        let start = std::time::Instant::now();
        state.scroll_by(100.0, -500.0, 500.0, start);
        // On frame 0 before stepping, display_offset starts at 0.0 and glides smoothly.
        assert!(approx_eq(state.current_offset(start), 0.0, 1e-6));
        state.step(at(start, 16.0));
        let first_step = state.current_offset(at(start, 16.0));
        assert!(
            first_step > 0.0 && first_step < 100.0,
            "expected smooth partial step, got {first_step}"
        );
        // After ~1s of stepping it settles onto the target 100.0 and holds through 3999 ms.
        settle_scroll(&mut state, start);
        assert!(approx_eq(
            state.current_offset(at(start, 2000.0)),
            100.0,
            0.2
        ));
        assert!(approx_eq(
            state.current_offset(at(start, 3999.0)),
            100.0,
            0.2
        ));
        assert!(state.is_active(at(start, 3999.0)));
    }

    #[test]
    fn manual_scroll_returns_smoothly_over_520_ms_using_scale_ease() {
        let mut state = ManualScrollState::default();
        let start = std::time::Instant::now();
        state.scroll_by(100.0, -500.0, 500.0, start);
        settle_scroll(&mut state, start);
        // Midpoint of the return: 4000 + 260 ms.
        let mid = at(start, 4000.0 + 260.0);
        let expected = 100.0 * (1.0 - scale_ease(0.5));
        assert!(approx_eq(state.current_offset(mid), expected, 0.2));
        // Settled at 4520 ms (4000 + 520).
        let done = at(start, 4520.0);
        assert!(approx_eq(state.current_offset(done), 0.0, 1e-4));
        assert!(!state.is_active(done));
    }

    #[test]
    fn manual_scroll_mid_return_wheel_captures_eased_offset_without_jump() {
        let mut state = ManualScrollState::default();
        let start = std::time::Instant::now();
        state.scroll_by(100.0, -500.0, 500.0, start);
        settle_scroll(&mut state, start);
        // Scroll again mid-return: at 4000 + 260 ms the eased offset is
        // `100 * (1 - scale_ease(0.5))`.
        let mid = at(start, 4000.0 + 260.0);
        let eased = state.current_offset(mid);
        state.scroll_by(50.0, -500.0, 500.0, mid);
        // Immediately at `mid`, display_offset stays at `eased` (no jump),
        // and target_offset becomes `eased + 50`.
        assert!(approx_eq(state.current_offset(mid), eased, 1e-4));
        settle_scroll(&mut state, mid);
        assert!(approx_eq(
            state.current_offset(at(mid, 2000.0)),
            eased + 50.0,
            0.2
        ));
        assert!(state.is_active(at(mid, 2000.0)));
    }

    #[test]
    fn manual_scroll_clamps_to_bounds_and_reset() {
        let mut state = ManualScrollState::default();
        let start = std::time::Instant::now();
        // Clamp to [min, max].
        state.scroll_by(1000.0, -200.0, 200.0, start);
        settle_scroll(&mut state, start);
        assert!(approx_eq(
            state.current_offset(at(start, 1000.0)),
            200.0,
            0.2
        ));
        state.scroll_by(-1000.0, -200.0, 200.0, at(start, 1000.0));
        settle_scroll(&mut state, at(start, 1000.0));
        assert!(approx_eq(
            state.current_offset(at(start, 2000.0)),
            -200.0,
            0.2
        ));
        // Explicit reset.
        state.reset();
        assert!(!state.is_active(at(start, 2000.0)));
        assert!(approx_eq(
            state.current_offset(at(start, 2000.0)),
            0.0,
            1e-6
        ));
        assert!(state.last_wheel.is_none());
    }

    #[test]
    fn manual_scroll_prune_if_settled_clears_when_inactive() {
        let mut state = ManualScrollState::default();
        let start = std::time::Instant::now();
        state.scroll_by(100.0, -500.0, 500.0, start);
        assert!(state.is_active(start));
        // After the full hold + return, pruning should clear.
        let done = at(start, 5000.0);
        state.prune_if_settled(done);
        assert!(!state.is_active(done));
        assert!(approx_eq(state.current_offset(done), 0.0, 1e-6));
    }
}
