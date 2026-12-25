//! A compact two-line animated synced-lyrics strip for the Now Playing sidebar.
//!
//! Resolves the live `(current, next)` line pair from an `LrcLine` slice and
//! draws exactly two wrapped paragraphs: the active line (full `fg0`) and the
//! next line (dimmed to `NEXT_ALPHA`). On same-song line advances the strip
//! cross-fades/blurs between pairs — an *Advance* glide when the new current
//! line is the previous next line, and a *CrossBlur* on seek jumps — driven
//! by `RedrawRequested` frames so it costs zero frames when idle.
//!
//! Shaped `Plain` paragraphs live in the widget-tree `State` (never inside
//! `draw`): Iced `fill_paragraph` downgrades the paragraph and draws after
//! `draw()` returns, so the paragraph must outlive the draw call.

use std::time::{Duration, Instant};

use iced::{
    Color, Element, Event, Length, Rectangle, Size, Theme,
    advanced::{
        Renderer as _, Shell, layout, renderer,
        text::{Alignment, Renderer as TextRenderer, Text, paragraph::Plain},
        widget::{self, Widget as CoreWidget},
    },
    alignment::Vertical,
    font::Weight,
    mouse,
    widget::{
        Widget as _,
        text::{Ellipsis, LineHeight, Shaping, Wrapping},
    },
    window,
};
use nokkvi_data::types::lyrics::LrcLine;

use crate::theme;

/// The live input, borrowed from the app state each frame.
#[derive(Clone, Copy)]
pub(crate) struct SidebarLyricsData<'a> {
    pub song_id: Option<&'a str>,
    pub lines: &'a [LrcLine],
    pub synced: bool,
    pub active_index: Option<usize>,
}

/// Nominal text size (logical pixels) for both lines.
const FONT_SIZE: f32 = 14.0;
/// `LineHeight::Relative` factor shared by both lines.
const LINE_HEIGHT_FACTOR: f32 = 1.25;
/// Nominal single-line height: `FONT_SIZE * LINE_HEIGHT_FACTOR`.
const LINE_H: f32 = FONT_SIZE * LINE_HEIGHT_FACTOR;
/// Vertical gap between line 1 and line 2.
const LINE_GAP: f32 = 6.0;
/// Top/bottom vertical padding inside the widget (blur/slide room).
const V_PAD: f32 = 6.0;
/// Minimum content height when lyrics are present: two nominal lines, the
/// gap, and both paddings — keeps the sidebar from jittering on every change.
const MIN_CONTENT_H: f32 = 2.0 * LINE_H + LINE_GAP + 2.0 * V_PAD;
/// Dimmed alpha for the "next" line.
const NEXT_ALPHA: f32 = 0.42;
/// Cross-blur slide offset (logical pixels).
const CROSS_SLIDE: f32 = 14.0;
/// Transition duration.
const TRANSITION_DURATION: Duration = Duration::from_millis(420);

type LyricParagraph = Plain<<iced::Renderer as TextRenderer>::Paragraph>;

/// Resolve the `(current, next)` line pair to display.
///
/// Pure: no paragraph shaping, no state. Returns trimmed `&str` references into
/// `lines` (empty/whitespace-only lines are skipped).
pub(crate) fn resolve_lyric_pair(
    lines: &[LrcLine],
    synced: bool,
    active_index: Option<usize>,
) -> (Option<&str>, Option<&str>) {
    if !synced || lines.is_empty() {
        return (None, None);
    }
    match active_index {
        Some(idx) => {
            let current = lines
                .get(idx)
                .map(|l| l.text.trim())
                .filter(|s| !s.is_empty());
            let next = lines
                .get(idx + 1..)
                .and_then(|slice| slice.iter().map(|l| l.text.trim()).find(|s| !s.is_empty()));
            (current, next)
        }
        None => {
            let next = lines.iter().map(|l| l.text.trim()).find(|s| !s.is_empty());
            (None, next)
        }
    }
}

/// `1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(3)`.
fn ease_out_cubic(t: f32) -> f32 {
    1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(3)
}

/// One line's draw placement: top y-offset, animation alpha (multiplied on the
/// line's base colour), and optical-defocus blur factor.
#[derive(Clone, Copy)]
struct Placement {
    y: f32,
    alpha: f32,
    blur: f32,
}

/// Advance transition: old line 1 lifts out, old line 2 (== new line 1) glides
/// up and brightens, new line 2 rises from below.
///
/// Returns `[out_line1, in_line1, in_line2]`. `out_line1_h` is the previous
/// line-1 height (drives the glide origin `prev_y2`); `line1_h`/`line2_h` are
/// the incoming measured heights.
fn advance_placements(e: f32, y1: f32, y2: f32, out_line1_h: f32, line2_h: f32) -> [Placement; 3] {
    let shift_up = out_line1_h + LINE_GAP;
    let out_line1 = Placement {
        y: y1 - shift_up * e,
        alpha: 1.0 - e,
        blur: e.powf(1.5),
    };
    let prev_y2 = y1 + out_line1_h + LINE_GAP;
    let in_line1 = Placement {
        y: prev_y2 + (y1 - prev_y2) * e,
        alpha: NEXT_ALPHA + (1.0 - NEXT_ALPHA) * e,
        blur: 0.0,
    };
    let shift_down = line2_h.max(20.0) + LINE_GAP;
    let in_line2 = Placement {
        y: y2 + shift_down * (1.0 - e),
        alpha: e,
        blur: (1.0 - e).powf(1.5),
    };
    [out_line1, in_line1, in_line2]
}

/// Cross-blur transition (seek jump on the same song): old lines slide up and
/// blur out, new lines rise from below and unblur.
///
/// Returns `[out_line1, out_line2, in_line1, in_line2]`.
fn crossblur_placements(e: f32, y1: f32, y2: f32, out_line1_h: f32) -> [Placement; 4] {
    let prev_y2 = y1 + out_line1_h + LINE_GAP;
    let out_line1 = Placement {
        y: y1 - CROSS_SLIDE * e,
        alpha: 1.0 - e,
        blur: e.powf(1.5),
    };
    let out_line2 = Placement {
        y: prev_y2 - CROSS_SLIDE * e,
        alpha: 1.0 - e,
        blur: e.powf(1.5),
    };
    let in_line1 = Placement {
        y: y1 + CROSS_SLIDE * (1.0 - e),
        alpha: e,
        blur: (1.0 - e).powf(1.5),
    };
    let in_line2 = Placement {
        y: y2 + CROSS_SLIDE * (1.0 - e),
        alpha: e,
        blur: (1.0 - e).powf(1.5),
    };
    [out_line1, out_line2, in_line1, in_line2]
}

/// Vogel-spiral optical defocus blur, matched to `theater_lyrics::
/// fill_paragraph_blurred` (10 taps, `GOLDEN_ANGLE`, Gaussian weights), with
/// radius `blur_t * 10.0`. Zero extra draw calls when `blur_t < 0.005`.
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
    let radius = blur_t * 10.0;
    let mut weights = [0.0_f32; TAPS];
    let mut w_sum = 0.0_f32;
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

/// Shaped paragraph + measured height for a single line.
fn shape_line(renderer: &iced::Renderer, text: &str, width: f32) -> (LyricParagraph, f32) {
    let mut paragraph = LyricParagraph::default();
    paragraph.update(Text {
        content: text,
        bounds: Size::new(width, f32::INFINITY),
        size: theme::fs(FONT_SIZE),
        line_height: LineHeight::Relative(LINE_HEIGHT_FACTOR),
        font: theme::weighted_ui_font(Weight::Bold),
        align_x: Alignment::Left,
        align_y: Vertical::Top,
        shaping: Shaping::Advanced,
        wrapping: Wrapping::WordOrGlyph,
        ellipsis: Ellipsis::None,
        hint_factor: renderer.hint_factor(),
    });
    let height = paragraph.min_bounds().height;
    (paragraph, height)
}

/// Widget-tree state: every shaped paragraph lives here (never in `draw`).
#[derive(Default)]
struct State {
    line1: Option<LyricParagraph>,
    line1_h: f32,
    line2: Option<LyricParagraph>,
    line2_h: f32,
    out_line1: Option<LyricParagraph>,
    out_line1_h: f32,
    out_line2: Option<LyricParagraph>,
    out_line2_h: f32,
    last_song_id: Option<String>,
    last_current: Option<String>,
    last_next: Option<String>,
    last_width: f32,
    transition: Option<Transition>,
}

#[derive(Clone, Copy)]
enum TransitionKind {
    Advance,
    CrossBlur,
}

struct Transition {
    started: Instant,
    kind: TransitionKind,
}

/// The sidebar lyrics strip. Owns no paragraph data — everything shaped lives
/// in the tree `State` keyed by song/pair/width.
pub(crate) struct SidebarLyrics<'a> {
    data: SidebarLyricsData<'a>,
}

impl<'a> SidebarLyrics<'a> {
    pub(crate) fn new(data: SidebarLyricsData<'a>) -> Self {
        Self { data }
    }
}

impl<'a> iced::advanced::widget::Meta for SidebarLyrics<'a> {}

impl<'a, Message: 'a> CoreWidget<Message, Theme, iced::Renderer> for SidebarLyrics<'a> {
    fn tag(&self) -> widget::tree::Tag {
        widget::tree::Tag::of::<State>()
    }

    fn state(&self) -> widget::tree::State {
        widget::tree::State::new(State::default())
    }

    fn size(&self) -> Size<Length> {
        Size {
            width: Length::Fill,
            height: Length::Shrink,
        }
    }

    fn update(
        &mut self,
        tree: &mut widget::Tree,
        event: &Event,
        _layout: layout::Layout,
        _cursor: mouse::Cursor,
        _renderer: &iced::Renderer,
        shell: &mut Shell<'_, Message>,
        _viewport: &Rectangle,
    ) {
        let Event::Window(window::Event::RedrawRequested(now)) = event else {
            return;
        };
        let state = tree.state.downcast_mut::<State>();
        let Some(transition) = &state.transition else {
            return;
        };
        if *now < transition.started + TRANSITION_DURATION {
            shell.request_redraw();
        } else {
            state.transition = None;
            state.out_line1 = None;
            state.out_line2 = None;
            state.out_line1_h = 0.0;
            state.out_line2_h = 0.0;
        }
    }

    fn layout(
        &mut self,
        tree: &mut widget::Tree,
        renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) {
        let max = limits.bounds();
        let width = max.width;
        let state = tree.state.downcast_mut::<State>();
        let data = &self.data;

        let resolved = resolve_lyric_pair(data.lines, data.synced, data.active_index);

        // Song change → snap immediately (no animation across tracks).
        let song_changed = match (data.song_id, state.last_song_id.as_deref()) {
            (Some(a), Some(b)) => a != b,
            (None, None) => false,
            _ => true,
        };
        if song_changed {
            state.last_song_id = data.song_id.map(str::to_owned);
            state.transition = None;
            state.out_line1 = None;
            state.out_line2 = None;
            state.out_line1_h = 0.0;
            state.out_line2_h = 0.0;
            state.last_current = resolved.0.map(str::to_owned);
            state.last_next = resolved.1.map(str::to_owned);
            state.last_width = width;
            reshape(state, renderer, resolved.0, resolved.1, width);
            tree.size = size_for(state);
            return;
        }

        // Unsynced / empty → snap to empty (height 0, no transition).
        if resolved.0.is_none() && resolved.1.is_none() {
            state.transition = None;
            state.out_line1 = None;
            state.out_line2 = None;
            state.out_line1_h = 0.0;
            state.out_line2_h = 0.0;
            state.last_current = None;
            state.last_next = None;
            state.line1 = None;
            state.line1_h = 0.0;
            state.line2 = None;
            state.line2_h = 0.0;
            state.last_width = width;
            tree.size = Size::new(width, 0.0);
            return;
        }

        let pair_changed =
            resolved.0 != state.last_current.as_deref() || resolved.1 != state.last_next.as_deref();
        let width_changed = (width - state.last_width).abs() > 0.5;
        if pair_changed {
            state.out_line1 = state.line1.take();
            state.out_line1_h = state.line1_h;
            state.out_line2 = state.line2.take();
            state.out_line2_h = state.line2_h;
            let kind = if resolved.0.is_some() && resolved.0 == state.last_next.as_deref() {
                TransitionKind::Advance
            } else {
                TransitionKind::CrossBlur
            };
            state.transition = Some(Transition {
                started: Instant::now(),
                kind,
            });
            state.last_current = resolved.0.map(str::to_owned);
            state.last_next = resolved.1.map(str::to_owned);
        }
        let needs_shape = pair_changed
            || width_changed
            || (resolved.0.is_some() && state.line1.is_none())
            || (resolved.1.is_some() && state.line2.is_none());
        if needs_shape {
            reshape(state, renderer, resolved.0, resolved.1, width);
            state.last_width = width;
        }
        tree.size = size_for(state);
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
        if state.line1.is_none() && state.line2.is_none() && state.transition.is_none() {
            return;
        }

        let fg = theme::fg0();
        let line2_color = Color {
            a: NEXT_ALPHA,
            ..fg
        };
        let x = bounds.x;
        let y1 = bounds.y + V_PAD;
        let y2 = y1 + state.line1_h + LINE_GAP;

        renderer.with_layer(bounds, |renderer| {
            let Some(transition) = &state.transition else {
                if let Some(p) = &state.line1 {
                    fill_paragraph_blurred(
                        renderer,
                        p.raw(),
                        iced::Point::new(x, y1),
                        fg,
                        bounds,
                        0.0,
                    );
                }
                if let Some(p) = &state.line2 {
                    fill_paragraph_blurred(
                        renderer,
                        p.raw(),
                        iced::Point::new(x, y2),
                        line2_color,
                        bounds,
                        0.0,
                    );
                }
                return;
            };

            let elapsed = transition
                .started
                .elapsed()
                .as_secs_f32()
                .min(TRANSITION_DURATION.as_secs_f32());
            let e = ease_out_cubic(elapsed / TRANSITION_DURATION.as_secs_f32());
            let place = |color: Color, placement: Placement| {
                let pos = iced::Point::new(x, placement.y);
                let color = Color {
                    a: color.a * placement.alpha,
                    ..color
                };
                (pos, color, placement.blur)
            };
            match transition.kind {
                TransitionKind::Advance => {
                    let [out1, in1, in2] =
                        advance_placements(e, y1, y2, state.out_line1_h, state.line2_h);
                    if let Some(p) = &state.out_line1 {
                        let (pos, color, blur) = place(fg, out1);
                        fill_paragraph_blurred(renderer, p.raw(), pos, color, bounds, blur);
                    }
                    if let Some(p) = &state.line1 {
                        let (pos, color, blur) = place(fg, in1);
                        fill_paragraph_blurred(renderer, p.raw(), pos, color, bounds, blur);
                    }
                    if let Some(p) = &state.line2 {
                        let (pos, color, blur) = place(line2_color, in2);
                        fill_paragraph_blurred(renderer, p.raw(), pos, color, bounds, blur);
                    }
                }
                TransitionKind::CrossBlur => {
                    let [out1, out2, in1, in2] = crossblur_placements(e, y1, y2, state.out_line1_h);
                    if let Some(p) = &state.out_line1 {
                        let (pos, color, blur) = place(fg, out1);
                        fill_paragraph_blurred(renderer, p.raw(), pos, color, bounds, blur);
                    }
                    if let Some(p) = &state.out_line2 {
                        let (pos, color, blur) = place(line2_color, out2);
                        fill_paragraph_blurred(renderer, p.raw(), pos, color, bounds, blur);
                    }
                    if let Some(p) = &state.line1 {
                        let (pos, color, blur) = place(fg, in1);
                        fill_paragraph_blurred(renderer, p.raw(), pos, color, bounds, blur);
                    }
                    if let Some(p) = &state.line2 {
                        let (pos, color, blur) = place(line2_color, in2);
                        fill_paragraph_blurred(renderer, p.raw(), pos, color, bounds, blur);
                    }
                }
            }
        });
    }
}

/// Build the sidebar lyrics strip element.
pub(crate) fn sidebar_lyrics<'a, Message: 'a>(data: SidebarLyricsData<'a>) -> Element<'a, Message> {
    SidebarLyrics::new(data).boxed()
}

/// Reshape the incoming pair paragraphs (and heights) in `state`.
fn reshape(
    state: &mut State,
    renderer: &iced::Renderer,
    current: Option<&str>,
    next: Option<&str>,
    width: f32,
) {
    state.line1 = None;
    state.line1_h = 0.0;
    state.line2 = None;
    state.line2_h = 0.0;
    if let Some(text) = current {
        let (paragraph, height) = shape_line(renderer, text, width);
        state.line1 = Some(paragraph);
        state.line1_h = height;
    }
    if let Some(text) = next {
        let (paragraph, height) = shape_line(renderer, text, width);
        state.line2 = Some(paragraph);
        state.line2_h = height;
    }
}

/// The widget height: 0 when idle-empty, otherwise the measured pair height
/// floored at `MIN_CONTENT_H` so the sidebar never jitters.
fn size_for(state: &State) -> Size<f32> {
    if state.line1.is_none() && state.line2.is_none() && state.transition.is_none() {
        return Size::new(state.last_width, 0.0);
    }
    let h1 = state.line1_h.max(state.out_line1_h);
    let h2 = state.line2_h.max(state.out_line2_h);
    let measured = h1 + LINE_GAP + h2 + 2.0 * V_PAD;
    Size::new(state.last_width, measured.max(MIN_CONTENT_H))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(text: &str) -> LrcLine {
        LrcLine {
            time_ms: 0,
            text: text.into(),
            words: Vec::new(),
        }
    }

    #[test]
    fn resolve_empty_lines() {
        let empty: Vec<LrcLine> = Vec::new();
        assert_eq!(resolve_lyric_pair(&empty, true, Some(0)), (None, None));
    }

    #[test]
    fn resolve_unsynced_returns_none() {
        let lines = vec![line("hello"), line("world")];
        assert_eq!(resolve_lyric_pair(&lines, false, Some(0)), (None, None));
    }

    #[test]
    fn resolve_preroll_none() {
        let lines = vec![line("hello"), line("world")];
        assert_eq!(
            resolve_lyric_pair(&lines, true, None),
            (None, Some("hello"))
        );
    }

    #[test]
    fn resolve_mid_song() {
        let lines = vec![line("hello"), line("world"), line("end")];
        assert_eq!(
            resolve_lyric_pair(&lines, true, Some(1)),
            (Some("world"), Some("end"))
        );
    }

    #[test]
    fn resolve_skips_empty_instrumental_lines() {
        let lines = vec![line("hello"), line(""), line("   "), line("world")];
        assert_eq!(
            resolve_lyric_pair(&lines, true, Some(0)),
            (Some("hello"), Some("world"))
        );
        assert_eq!(
            resolve_lyric_pair(&lines, true, Some(1)),
            (None, Some("world"))
        );
        assert_eq!(
            resolve_lyric_pair(&lines, true, Some(2)),
            (None, Some("world"))
        );
    }

    #[test]
    fn resolve_last_line_has_no_next() {
        let lines = vec![line("hello"), line("world")];
        assert_eq!(
            resolve_lyric_pair(&lines, true, Some(1)),
            (Some("world"), None)
        );
    }

    #[test]
    fn ease_out_cubic_endpoints_and_midpoint() {
        assert_eq!(ease_out_cubic(0.0), 0.0);
        assert_eq!(ease_out_cubic(1.0), 1.0);
        // t=0.5: 1 - (0.5)^3 = 1 - 0.125 = 0.875
        assert!((ease_out_cubic(0.5) - 0.875).abs() < 1e-6);
        // clamping: negative and >1 inputs clamp to the curve endpoints
        assert_eq!(ease_out_cubic(-0.3), 0.0);
        assert_eq!(ease_out_cubic(1.7), 1.0);
    }

    #[test]
    fn advance_placements_endpoints() {
        let y1 = V_PAD;
        let line1_h = LINE_H;
        let y2 = y1 + line1_h + LINE_GAP;
        // t=0: old line1 home, new line1 at prev_y2 (below), new line2 below y2.
        let f0 = advance_placements(0.0, y1, y2, line1_h, LINE_H);
        assert!((f0[0].y - y1).abs() < 1e-6);
        assert!((f0[0].alpha - 1.0).abs() < 1e-6);
        assert!(f0[0].blur < 1e-6);
        let prev_y2 = y1 + line1_h + LINE_GAP;
        assert!((f0[1].y - prev_y2).abs() < 1e-6);
        assert!((f0[1].alpha - NEXT_ALPHA).abs() < 1e-6);
        assert!(f0[1].blur < 1e-6);
        let shift_down = LINE_H.max(20.0) + LINE_GAP;
        assert!((f0[2].y - (y2 + shift_down)).abs() < 1e-6);
        assert!(f0[2].alpha < 1e-6);
        assert!((f0[2].blur - 1.0).abs() < 1e-6);

        // t=1: old line1 off the top, new line1 home (y1) full bright crisp,
        // new line2 home (y2) dim crisp.
        let f1 = advance_placements(1.0, y1, y2, line1_h, LINE_H);
        assert!((f1[0].y - (y1 - (line1_h + LINE_GAP))).abs() < 1e-6);
        assert!(f1[0].alpha < 1e-6);
        assert!((f1[0].blur - 1.0).abs() < 1e-6);
        assert!((f1[1].y - y1).abs() < 1e-6);
        assert!((f1[1].alpha - 1.0).abs() < 1e-6);
        assert!(f1[1].blur < 1e-6);
        assert!((f1[2].y - y2).abs() < 1e-6);
        assert!((f1[2].alpha - 1.0).abs() < 1e-6);
        assert!(f1[2].blur < 1e-6);
    }

    #[test]
    fn advance_placements_midpoint_consistency() {
        let y1 = V_PAD;
        let line1_h = LINE_H;
        let y2 = y1 + line1_h + LINE_GAP;
        let e = ease_out_cubic(0.5);
        let f = advance_placements(e, y1, y2, line1_h, LINE_H);
        // midpoint: old line1 halfway up, half-faded, half-blurred
        assert!(f[0].y < y1);
        assert!((f[0].alpha - (1.0 - e)).abs() < 1e-6);
        assert!((f[0].blur - e.powf(1.5)).abs() < 1e-6);
        // new line1 glides between prev_y2 and y1, brightened
        let prev_y2 = y1 + line1_h + LINE_GAP;
        assert!(f[1].y > y1 - 1e-6 && f[1].y < prev_y2 + 1e-6);
        assert!((f[1].alpha - (NEXT_ALPHA + (1.0 - NEXT_ALPHA) * e)).abs() < 1e-6);
        assert!(f[1].blur < 1e-6);
        // new line2 rising from below, unblurring
        let shift_down = LINE_H.max(20.0) + LINE_GAP;
        assert!(f[2].y > y2 - 1e-6 && f[2].y < y2 + shift_down + 1e-6);
        assert!((f[2].alpha - e).abs() < 1e-6);
        assert!((f[2].blur - (1.0 - e).powf(1.5)).abs() < 1e-6);
    }

    #[test]
    fn crossblur_placements_endpoints() {
        let y1 = V_PAD;
        let line1_h = LINE_H;
        let y2 = y1 + line1_h + LINE_GAP;
        let f0 = crossblur_placements(0.0, y1, y2, line1_h);
        // old lines home, crisp, fully opaque
        assert!((f0[0].y - y1).abs() < 1e-6);
        assert!((f0[0].alpha - 1.0).abs() < 1e-6);
        assert!(f0[0].blur < 1e-6);
        assert!((f0[1].y - (y1 + line1_h + LINE_GAP)).abs() < 1e-6);
        assert!((f0[1].alpha - 1.0).abs() < 1e-6);
        // new lines 14px below, invisible, fully blurred
        assert!((f0[2].y - (y1 + CROSS_SLIDE)).abs() < 1e-6);
        assert!(f0[2].alpha < 1e-6);
        assert!((f0[2].blur - 1.0).abs() < 1e-6);
        assert!((f0[3].y - (y2 + CROSS_SLIDE)).abs() < 1e-6);
        assert!(f0[3].alpha < 1e-6);

        let f1 = crossblur_placements(1.0, y1, y2, line1_h);
        // old lines 14px up, gone, fully blurred
        assert!((f1[0].y - (y1 - CROSS_SLIDE)).abs() < 1e-6);
        assert!(f1[0].alpha < 1e-6);
        assert!((f1[0].blur - 1.0).abs() < 1e-6);
        // new lines home, crisp, fully opaque (line2 alpha multiplier 1 → dim base)
        assert!((f1[2].y - y1).abs() < 1e-6);
        assert!((f1[2].alpha - 1.0).abs() < 1e-6);
        assert!(f1[2].blur < 1e-6);
        assert!((f1[3].y - y2).abs() < 1e-6);
        assert!((f1[3].alpha - 1.0).abs() < 1e-6);
        assert!(f1[3].blur < 1e-6);
    }

    #[test]
    fn crossblur_placements_midpoint_blur_fade_consistency() {
        let y1 = V_PAD;
        let line1_h = LINE_H;
        let y2 = y1 + line1_h + LINE_GAP;
        let e = ease_out_cubic(0.5);
        let f = crossblur_placements(e, y1, y2, line1_h);
        assert!((f[0].y - (y1 - CROSS_SLIDE * e)).abs() < 1e-6);
        assert!((f[0].alpha - (1.0 - e)).abs() < 1e-6);
        assert!((f[0].blur - e.powf(1.5)).abs() < 1e-6);
        assert!((f[1].y - (y1 + line1_h + LINE_GAP - CROSS_SLIDE * e)).abs() < 1e-6);
        assert!((f[1].alpha - (1.0 - e)).abs() < 1e-6);
        assert!((f[2].y - (y1 + CROSS_SLIDE * (1.0 - e))).abs() < 1e-6);
        assert!((f[2].alpha - e).abs() < 1e-6);
        assert!((f[2].blur - (1.0 - e).powf(1.5)).abs() < 1e-6);
        assert!((f[3].y - (y2 + CROSS_SLIDE * (1.0 - e))).abs() < 1e-6);
        assert!((f[3].alpha - e).abs() < 1e-6);
        assert!((f[3].blur - (1.0 - e).powf(1.5)).abs() < 1e-6);
    }
}
