//! Theater Mode lyrics renderer — a `Widget` that draws the lyric column
//! centered on the live center position with Radiant Lyrics-inspired styling:
//! cover-tinted glow, velvet word/line sweeps, word lift/swell, instrumental
//! break dots, click-to-seek, and plain wheel scroll.
//!
//! This is the Theater Mode counterpart to [`lyrics_viewport::LyricViewport`].
//! Where the viewport draws a uniform slot-height column with a glyph halo,
//! the theater renderer draws variable-height shaped paragraphs with a soft
//! multi-pass radiant glow and a velvet sweep front.

use std::time::Instant;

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
        theater_lyrics_layout::{
            ACTIVE_ANCHOR_FRACTION, SweepFill, THEATER_FONT_SIZE, THEATER_H_PAD, THEATER_LINE_GAP,
            THEATER_LINE_HEIGHT, THEATER_SCROLL_DURATION_MS, TheaterLyricsColors,
            TheaterMeasuredLine, TheaterWordBox, VerticalLayout, break_dots_state, edge_fade_alpha,
            hit_test_line, staggered_camera_y, theater_line_alpha, theater_lyrics_palette,
            velvet_line_fills, velvet_word_fills,
        },
        theater_lyrics_scale::{
            ACTIVE_LINE_SCALE, LineScaleAnim, centered_line_top, invariant_wrap_width,
            quantize_scale,
        },
    },
};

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
    data: LyricsPanelData<'a>,
    cover_accent: [f32; 4],
    beat_level: f32,
    on_wheel: Option<fn(f32) -> M>,
    on_seek: Option<fn(f32) -> M>,
}

impl<'a, M> TheaterLyricViewport<'a, M> {
    pub(crate) fn new(
        data: LyricsPanelData<'a>,
        cover_accent: [f32; 4],
        beat_level: f32,
        on_wheel: Option<fn(f32) -> M>,
        on_seek: Option<fn(f32) -> M>,
    ) -> Self {
        Self {
            data,
            cover_accent,
            beat_level,
            on_wheel,
            on_seek,
        }
    }

    /// The active line that participates in sweep/word highlighting this frame.
    fn highlight_active_line(&self) -> Option<usize> {
        if self.data.word_highlight == LyricsWordHighlight::Off || !self.data.synced {
            return None;
        }
        self.data
            .active_index
            .filter(|&i| i < self.data.lines.len())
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
        let index = self.highlight_active_line()?;
        let line = self.data.lines.get(index)?;
        let layout = state.active_words.as_ref().filter(|l| l.line == index)?;
        if layout.measured.rows.is_empty() {
            return None;
        }
        let line_end =
            nokkvi_data::types::lyrics::line_end_ms(self.data.lines, self.data.synced, index);
        let edge_width_px = 0.7 * font_size;
        let fills = if !line.words.is_empty() && !layout.measured.words.is_empty() {
            let cursor = line.word_cursor(line_end, self.data.clock_ms);
            let elapsed_ms = cursor
                .current
                .and_then(|(word, _)| line.word_window(word, line_end))
                .map_or(0.0, |(start, _)| {
                    self.data.clock_ms.saturating_sub(start) as f32
                });
            velvet_word_fills(
                &layout.measured,
                cursor,
                self.data.word_highlight,
                elapsed_ms,
                edge_width_px,
            )
        } else {
            velvet_line_fills(
                &layout.measured,
                line.time_ms,
                line_end,
                line.text.chars().count(),
                self.data.clock_ms,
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

        let text_scale = theater_text_scale(bounds.width, bounds.height, self.data.text_size);
        let h_pad = THEATER_H_PAD * text_scale;
        let text_width = (bounds.width - 2.0 * h_pad).max(1.0);
        let scale = renderer.hint_factor();
        let align = self.data.align;
        let key = shape_key(doc_hash(self.data.lines), text_width, text_scale, align);

        if state.cache_key != key {
            state.cache_key = key;
            let (paragraphs, heights) =
                shape_lines(self.data.lines, text_width, scale, text_scale, align);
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
        let now = Instant::now();
        if self.data.synced {
            let new_active = self.data.active_index;
            let doc_changed = state.last_doc_hash != doc_hash(self.data.lines);
            if doc_changed {
                state.last_doc_hash = doc_hash(self.data.lines);
                state.scroll_started = None;
                let snap_y = new_active
                    .zip(state.layout.as_ref())
                    .map_or(0.0, |(idx, layout)| layout.center_y_at(idx as f32));
                state.scroll_from_y = snap_y;
                state.scroll_to_y = snap_y;
                state.scale_anim.snap(new_active);
                state.last_active = new_active;
            } else if new_active != state.last_active {
                if let Some(idx) = new_active
                    && let Some(layout) = &state.layout
                {
                    let current_y = Self::current_camera_y(state);
                    state.scroll_from_y = current_y;
                    state.scroll_to_y = layout.center_y_at(idx as f32);
                    let delta = (idx as isize - state.last_active.unwrap_or(0) as isize).abs();
                    state.scroll_duration_ms = if delta > 4 {
                        0.0
                    } else {
                        THEATER_SCROLL_DURATION_MS
                    };
                    state.scroll_started = Some(now);
                }
                state.scale_anim.retarget(new_active, now);
                state.last_active = new_active;
            }
        } else {
            state.scroll_started = None;
            state.scale_anim.snap(None);
            state.last_active = self.data.active_index;
            state.last_doc_hash = doc_hash(self.data.lines);
        }

        // Refresh the 2-slot scaled paragraph cache for whichever lines are
        // currently enlarged or smoothly animating scale (at most 1 growing +
        // 1 shrinking). Uses `invariant_wrap_width` so line breaks never shift.
        let anim_slots = if self.data.synced {
            state.scale_anim.animating_lines(now)
        } else {
            [None, None]
        };
        let mut next_scaled: [Option<ScaledParagraph>; 2] = [None, None];
        for (slot_idx, entry) in anim_slots.into_iter().enumerate() {
            let Some((line_idx, line_scale)) = entry else {
                continue;
            };
            let Some(line) = self.data.lines.get(line_idx) else {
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
                let words_key = self.data.lines.get(i).map_or(0, words_hash);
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
                        .zip(self.data.lines.get(i))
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

        // The no-match note.
        if self.data.lines.is_empty()
            && let Some(message) = self.data.empty_message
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
        if let Some(dissolve) = &self.data.dissolve {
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
        let state = tree.state.downcast_ref::<State>();
        let bounds = layout.bounds();
        let text_scale = theater_text_scale(bounds.width, bounds.height, self.data.text_size);
        let h_pad = THEATER_H_PAD * text_scale;
        let font_size = THEATER_FONT_SIZE * text_scale;

        let colors = theater_lyrics_palette(self.cover_accent);

        // Empty state.
        if self.data.lines.is_empty() && self.data.dissolve.is_none() {
            if self.data.empty_message.is_some() {
                let paragraph = state.empty_paragraph.raw();
                let size = paragraph.min_bounds();
                let pos = iced::Point::new(
                    line_x(bounds, h_pad, size.width, self.data.align),
                    bounds.y + (bounds.height - size.height) / 2.0,
                );
                renderer.with_layer(bounds, |renderer| {
                    renderer.fill_paragraph(paragraph, pos, colors.future_ink, bounds);
                });
            }
            return;
        }

        let layout_ref = state.layout.as_ref();
        let max_idx = (self.data.lines.len().saturating_sub(1)) as f32;
        let plain_center = if !self.data.synced || self.data.active_index.is_some() {
            crate::widgets::lyrics_viewport::lyrics_center_pos().clamp(0.0, max_idx)
        } else {
            0.0
        };

        let target_idx = self.data.active_index.unwrap_or(0) as f32;
        let elapsed_ms = state
            .scroll_started
            .map_or(0.0, |s| s.elapsed().as_secs_f32() * 1000.0);
        let scroll_duration = state.scroll_duration_ms;

        let anchor_y = bounds.y + bounds.height * ACTIVE_ANCHOR_FRACTION;

        let incoming_factor = self.data.dissolve.map_or(1.0, |d| d.progress);

        renderer.with_layer(bounds, |renderer| {
            // Dissolve outgoing sheet.
            if let Some(dissolve) = self.data.dissolve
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
                };
                draw_theater_column(
                    renderer,
                    &state.out_paragraphs,
                    &[None, None],
                    bounds,
                    out_layout,
                    anchor_y,
                    out_scroll,
                    1.0 - dissolve.progress,
                    None,
                    None,
                    dissolve.synced,
                    &colors,
                    text_scale,
                    self.data.align,
                    self.data.other_lines,
                    None,
                );
            }

            // Incoming sheet.
            if let Some(layout) = layout_ref {
                let now = Instant::now();
                let active_line_scale = self
                    .data
                    .active_index
                    .map_or(1.0, |i| state.scale_anim.scale_for_line_at(i, now));
                let sweep_fills = self.active_sweep_fills(state, font_size * active_line_scale);
                let active_sweep = sweep_fills.as_ref().and_then(|(line_idx, fills)| {
                    state
                        .active_words
                        .as_ref()
                        .filter(|l| l.line == *line_idx)
                        .map(|l| ActiveSweepFrame {
                            line: *line_idx,
                            rows: &l.measured.rows,
                            fills,
                        })
                });
                let scroll = if self.data.synced {
                    ColumnScroll {
                        target_idx,
                        from_y: state.scroll_from_y,
                        to_y: state.scroll_to_y,
                        elapsed_ms,
                        duration_ms: scroll_duration,
                    }
                } else {
                    let y = layout.center_y_at(plain_center);
                    ColumnScroll {
                        target_idx: plain_center,
                        from_y: y,
                        to_y: y,
                        elapsed_ms: 0.0,
                        duration_ms: 0.0,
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
                    self.data.active_index,
                    state.hovered_line,
                    self.data.synced,
                    &colors,
                    text_scale,
                    self.data.align,
                    self.data.other_lines,
                    active_sweep,
                );
            }

            // Instrumental break mini-equalizer (active center, positioned cleanly
            // at the vertical midpoint between the surrounding lines).
            if let Some(layout) = layout_ref
                && let Some(dots_state) = break_dots_state(
                    self.data.lines,
                    self.data.synced,
                    self.data.active_index,
                    self.data.clock_ms,
                )
            {
                let eq_center_y = break_eq_center_y(
                    self.data.lines,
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
                    },
                    text_scale,
                );
                let break_progress =
                    (dots_state.dots[0] + dots_state.dots[1] + dots_state.dots[2]) / 3.0;
                draw_break_equalizer(
                    renderer,
                    bounds,
                    eq_center_y,
                    dots_state.opacity,
                    break_progress,
                    self.data.clock_ms,
                    self.beat_level,
                    h_pad,
                    text_scale,
                    self.data.align,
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

        let text_scale = theater_text_scale(bounds.width, bounds.height, self.data.text_size);
        let line_spans = compute_line_spans(
            state,
            self.data.synced,
            self.data.active_index,
            bounds,
            text_scale,
        );

        match event {
            Event::Mouse(mouse::Event::CursorMoved { .. } | mouse::Event::CursorLeft) => {
                let new_hover = if self.data.synced && self.on_seek.is_some() {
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
                if self.data.synced
                    && let Some(on_seek) = self.on_seek
                    && let Some(pos) = cursor.position()
                    && let Some(i) = hit_test_line(pos.y, &line_spans)
                    && let Some(line) = self.data.lines.get(i)
                {
                    shell.publish(on_seek(line.time_ms as f32 / 1000.0));
                    shell.capture_event();
                    shell.request_redraw();
                }
            }
            Event::Mouse(mouse::Event::WheelScrolled { delta }) => {
                let (Some(on_wheel), false, false) =
                    (self.on_wheel, self.data.synced, self.data.lines.is_empty())
                else {
                    return;
                };
                if !cursor.is_over(bounds) {
                    return;
                }
                let slot_h = drawn_slot_height(state, text_scale);
                let lines = wheel_lines(*delta, slot_h);
                if lines != 0.0 {
                    shell.publish(on_wheel(lines));
                    shell.capture_event();
                    shell.request_redraw();
                }
            }
            Event::Window(iced::window::Event::RedrawRequested(_)) => {
                let scroll_active = state.scroll_started.is_some_and(|start| {
                    start.elapsed().as_secs_f32() * 1000.0 < state.scroll_duration_ms + 180.0
                });
                if scroll_active || state.scale_anim.is_animating(Instant::now()) {
                    shell.request_redraw();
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
            )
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
    colors: &TheaterLyricsColors,
    text_scale: f32,
    align: LyricsAlignment,
    other_lines: LyricsOtherLines,
    active_sweep: Option<ActiveSweepFrame<'_>>,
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
            )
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

        if line_top + line_height < bounds.y || line_top > bounds.y + bounds.height {
            continue;
        }

        let signed_offset = i as f32 - scroll.target_idx;
        let base_alpha = theater_line_alpha(signed_offset, synced, other_lines)
            * alpha_factor.clamp(0.0, 1.0)
            * edge_fade_alpha(line_top + line_height * 0.5, bounds.y, bounds.height);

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
            if sweep_frame.is_some() {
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

        renderer.fill_paragraph(paragraph.raw(), pos, color, bounds);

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
                renderer.fill_paragraph(
                    paragraph.raw(),
                    pos,
                    Color {
                        a: fill_alpha,
                        ..colors.active_ink
                    },
                    clip,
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
        );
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
pub(crate) fn theater_lyrics_layer<'a, Message: 'a + 'static>(
    data: LyricsPanelData<'a>,
    cover_accent: [f32; 4],
    beat_level: f32,
    on_wheel: Option<fn(f32) -> Message>,
    on_seek: Option<fn(f32) -> Message>,
    width: f32,
    height: f32,
) -> Element<'a, Message> {
    use iced::widget::container;

    container(Element::<Message>::from(
        TheaterLyricViewport::new(data, cover_accent, beat_level, on_wheel, on_seek).boxed(),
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
}
