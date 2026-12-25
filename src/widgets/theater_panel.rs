//! Theater Mode split layout: cover on the left, lyrics on the right.
//!
//! `compute_split_layout` turns the panel's `iced::Size` into the geometry the
//! split branch renders (horizontal padding, the cover/lyrics gap, the two
//! column widths and the cover square side). Pure and unit-tested.
//!
//! `theater_panel` builds the panel: when `lyrics` is `Some` the cover and the
//! lyric sheet sit side by side; with `None` the cover is centred on the
//! artwork background (the "no lyrics / lyrics off" centered branch). Either
//! branch is then wrapped in the artwork right-click menu.

use std::time::Instant;

use iced::{
    Length, Point, Widget as _,
    widget::{Space, Stack, container},
};

use crate::widgets::{
    base_slot_list_layout::{
        ArtworkPlaceholder, OverCoverBoat, PanelShape, single_artwork_panel_with_visualizer,
        wrap_with_panel_menu,
    },
    context_menu::PanelMenuEntry,
    lyrics_viewport::LyricsPanelData,
    overflow_pin::OverflowPin,
    theater_backdrop::TheaterBackdropProgram,
    theater_cover_fx::theater_cover_fx,
    theater_lyrics::theater_lyrics_layer,
};

/// Resolved geometry for the split (cover | lyrics) layout.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct TheaterSplitLayout {
    pub h_pad: f32,
    pub gap: f32,
    pub left_width: f32,
    pub right_width: f32,
    pub cover_side: f32,
    pub height: f32,
}

/// Turn a panel size into the split-layout geometry.
///
/// The cover column takes 45% of the inner width (after the horizontal
/// padding and the middle gap), the lyric column the remaining 55%; the cover
/// square is the shorter of the cover column and the vertically padded height.
/// Every dimension is clamped non-negative so a zero or negative size collapses
/// the panel instead of producing negative lengths.
pub(crate) fn compute_split_layout(size: iced::Size) -> TheaterSplitLayout {
    let width = size.width.max(0.0);
    let height = size.height.max(0.0);

    let h_pad = (width * 0.05).clamp(24.0, 72.0).min(width * 0.15);
    let gap = (width * 0.04).clamp(24.0, 64.0).min(width * 0.12);

    let inner_w = (width - h_pad * 2.0 - gap).max(0.0);
    let left_width = (inner_w * 0.45).max(0.0);
    let right_width = (inner_w - left_width).max(0.0);

    let v_pad = (height * 0.08).clamp(24.0, 72.0).min(height * 0.2);
    let cover_side = left_width.min((height - v_pad * 2.0).max(0.0)).max(0.0);

    TheaterSplitLayout {
        h_pad,
        gap,
        left_width,
        right_width,
        cover_side,
        height,
    }
}

/// Shared horizontal wave direction (`+1.0` = L→R, `-1.0` = R→L) derived
/// deterministically from the cover key so backdrop and cover waves always
/// sweep in the same direction on a track switch.
fn wave_flip_for_key(key: Option<&str>) -> f32 {
    let Some(key) = key else {
        return 1.0;
    };
    let mut h: u64 = 14_695_981_039_346_656_037;
    for &b in key.as_bytes() {
        h = h.wrapping_mul(1_099_511_628_211).wrapping_add(u64::from(b));
    }
    if (h & 1) == 0 { 1.0 } else { -1.0 }
}

/// Build the Theater Mode panel:
///
/// - Layer 0: Smooth domain-warped fBM backdrop colored from the playing cover's
///   accents, with a SapphireFX-style DissolveLuma enter/exit reveal.
/// - Layer 1: When `lyrics` is `Some`, cover on the left (with DeepGlow under
///   the cover and GPU blur-in/blur-out synchronized with `reveal`) and lyrics
///   on the right. When `lyrics` is `None`, cover centered in the window with
///   DeepGlow and blur-in/blur-out.
///
/// Either result is wrapped in the artwork context menu when `menu_entries` is
/// non-empty.
#[expect(
    clippy::too_many_arguments,
    reason = "one argument per optional panel layer (visualizer, boat, lyrics, wheel callback, backdrop colors, reveal state) plus the placeholder, shape, and panel menu state"
)]
pub(crate) fn theater_panel<'a, Message: Clone + 'a + 'static>(
    artwork_handle: Option<&'a iced::widget::image::Handle>,
    cover_key: Option<String>,
    over_art: Option<(
        crate::widgets::visualizer::Visualizer,
        crate::widgets::visualizer::VisualizationMode,
        f32,
    )>,
    boat: Option<OverCoverBoat<'a>>,
    lyrics: Option<LyricsPanelData<'a>>,
    split_t: f32,
    lyrics_on_wheel: Option<fn(f32) -> Message>,
    lyrics_on_seek: Option<fn(f32) -> Message>,
    placeholder: ArtworkPlaceholder,
    _centered_shape: PanelShape,
    backdrop_colors: [[f32; 4]; 4],
    started_at: Instant,
    reveal: f32,
    beat_level: f32,
    animate_backdrop: bool,
    playing: bool,
    snap_epoch: u64,
    menu_entries: Vec<PanelMenuEntry<Message>>,
    is_open: bool,
    open_position: Option<iced::Point>,
    on_open_change: impl Fn(Option<iced::Point>) -> Message + 'a,
) -> iced::Element<'a, Message> {
    let reveal = reveal.clamp(0.0, 1.0);
    let cover_hidden = matches!(placeholder, ArtworkPlaceholder::Backdrop);
    let corner_radius = crate::theme::ui_radius_lg().top_left;
    let fallback_glow = backdrop_colors[3];
    let wave_flip = wave_flip_for_key(cover_key.as_deref());

    let backdrop = TheaterBackdropProgram::theater_backdrop(
        backdrop_colors,
        started_at,
        reveal,
        beat_level,
        wave_flip,
        animate_backdrop,
        playing,
        snap_epoch,
    );

    let foreground = iced::widget::responsive(move |size| {
        let layout = compute_split_layout(size);
        let cover_side = layout.cover_side;
        let width = size.width.max(0.0);
        let height = size.height.max(0.0);
        let t = split_t.clamp(0.0, 1.0);
        let center_cx = width * 0.5;
        let left_cx = layout.h_pad + layout.left_width * 0.5;
        let cx = center_cx + (left_cx - center_cx) * t;
        let cy = height * 0.5;

        // Keep fixed stack slot positions across split/centered and track
        // changes so `TheaterCoverFxProgram`'s GPU pipeline and wave state
        // never reset mid-transition. Because `theater_cover_fx` fills the
        // whole window (`Length::Fill x Length::Fill`), the cover is always a
        // true 1:1 square at `(cx, cy)` and AE Deep Glow never gets clipped.
        let cover_layer: iced::Element<'a, Message> = if !cover_hidden && cover_side > 1.0 {
            let glow_pad = (cover_side * 0.65).clamp(48.0, 320.0);
            theater_cover_fx(
                artwork_handle.cloned(),
                cover_key.clone(),
                cx,
                cy,
                cover_side,
                glow_pad,
                reveal,
                beat_level,
                wave_flip,
                corner_radius,
                fallback_glow,
                animate_backdrop,
                snap_epoch,
            )
        } else {
            Space::new().boxed()
        };

        let viz_layer: iced::Element<'a, Message> =
            if over_art.is_some() && reveal > 0.5 && cover_side > 1.0 {
                let (viz_w, viz_h, viz_x, viz_y) = if cover_hidden && t < 0.5 {
                    (width, height, 0.0, 0.0)
                } else {
                    (
                        cover_side,
                        cover_side,
                        cx - cover_side * 0.5,
                        cy - cover_side * 0.5,
                    )
                };
                let viz = container(single_artwork_panel_with_visualizer(
                    None,
                    over_art.clone(),
                    boat,
                    None,
                    None,
                    ArtworkPlaceholder::Blank,
                    PanelShape::Fill,
                ))
                .width(Length::Fixed(viz_w))
                .height(Length::Fixed(viz_h));
                OverflowPin::new(viz)
                    .position(Point::new(viz_x, viz_y))
                    .boxed()
            } else {
                Space::new().boxed()
            };

        let lyrics_layer: iced::Element<'a, Message> =
            if layout.right_width > 1.0 && layout.height > 1.0 {
                let lyrics_origin = Point::new(layout.h_pad + layout.left_width + layout.gap, 0.0);
                let right = theater_lyrics_layer(
                    lyrics,
                    backdrop_colors[3],
                    beat_level,
                    reveal,
                    t,
                    lyrics_origin,
                    iced::Size::new(width, height),
                    wave_flip,
                    animate_backdrop,
                    snap_epoch,
                    lyrics_on_wheel,
                    lyrics_on_seek,
                    layout.right_width,
                    layout.height,
                );
                OverflowPin::new(right).position(lyrics_origin).boxed()
            } else {
                Space::new().boxed()
            };

        Stack::new()
            .width(Length::Fill)
            .height(Length::Fill)
            .push(
                Space::new()
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .boxed(),
            )
            .push(cover_layer)
            .push(viz_layer)
            .push(lyrics_layer)
            .boxed()
    })
    .width(Length::Fill)
    .height(Length::Fill)
    .boxed();

    let panel = Stack::new()
        .width(Length::Fill)
        .height(Length::Fill)
        .push(backdrop)
        .push(foreground)
        .boxed();

    wrap_with_panel_menu(panel, menu_entries, is_open, open_position, on_open_change)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn size(width: f32, height: f32) -> iced::Size {
        iced::Size { width, height }
    }

    fn assert_close(a: f32, b: f32) {
        assert!((a - b).abs() <= 1e-6, "expected {b}, got {a}");
    }

    #[test]
    fn split_layout_16_9_keeps_columns_and_cover_within_bounds() {
        let layout = compute_split_layout(size(1920.0, 1080.0));

        assert!(layout.h_pad >= 0.0);
        assert!(layout.gap >= 0.0);
        assert!(layout.left_width >= 0.0);
        assert!(layout.right_width >= 0.0);
        assert!(layout.cover_side >= 0.0);
        assert!(layout.height >= 0.0);

        // The columns and the gap fill the width between the side padding.
        assert_close(
            layout.h_pad * 2.0 + layout.left_width + layout.gap + layout.right_width,
            1920.0,
        );
        // The cover square fits its column and the padded height.
        assert!(layout.cover_side <= layout.left_width + 1e-6);
        assert!(layout.cover_side <= layout.height + 1e-6);
        // The lyric column is the wider of the two (45/55 split).
        assert!(layout.right_width > layout.left_width);
    }

    #[test]
    fn split_layout_4_3_keeps_columns_and_cover_within_bounds() {
        let layout = compute_split_layout(size(1600.0, 1200.0));

        assert!(layout.h_pad >= 0.0);
        assert!(layout.gap >= 0.0);
        assert!(layout.left_width >= 0.0);
        assert!(layout.right_width >= 0.0);
        assert!(layout.cover_side >= 0.0);
        assert!(layout.height >= 0.0);

        assert_close(
            layout.h_pad * 2.0 + layout.left_width + layout.gap + layout.right_width,
            1600.0,
        );
        assert!(layout.cover_side <= layout.left_width + 1e-6);
        assert!(layout.cover_side <= layout.height + 1e-6);
        assert!(layout.right_width > layout.left_width);
    }

    #[test]
    fn split_layout_ultra_wide_keeps_columns_and_cover_within_bounds() {
        let layout = compute_split_layout(size(3440.0, 1440.0));

        assert!(layout.h_pad >= 0.0);
        assert!(layout.gap >= 0.0);
        assert!(layout.left_width >= 0.0);
        assert!(layout.right_width >= 0.0);
        assert!(layout.cover_side >= 0.0);
        assert!(layout.height >= 0.0);

        assert_close(
            layout.h_pad * 2.0 + layout.left_width + layout.gap + layout.right_width,
            3440.0,
        );
        assert!(layout.cover_side <= layout.left_width + 1e-6);
        assert!(layout.cover_side <= layout.height + 1e-6);
        assert!(layout.right_width > layout.left_width);
    }

    #[test]
    fn split_layout_portrait_narrow_keeps_columns_and_cover_within_bounds() {
        let layout = compute_split_layout(size(720.0, 1280.0));

        assert!(layout.h_pad >= 0.0);
        assert!(layout.gap >= 0.0);
        assert!(layout.left_width >= 0.0);
        assert!(layout.right_width >= 0.0);
        assert!(layout.cover_side >= 0.0);
        assert!(layout.height >= 0.0);

        assert_close(
            layout.h_pad * 2.0 + layout.left_width + layout.gap + layout.right_width,
            720.0,
        );
        assert!(layout.cover_side <= layout.left_width + 1e-6);
        assert!(layout.cover_side <= layout.height + 1e-6);
        assert!(layout.right_width > layout.left_width);
    }

    #[test]
    fn split_layout_zero_size_collapses_to_zero() {
        let layout = compute_split_layout(size(0.0, 0.0));

        assert_close(layout.h_pad, 0.0);
        assert_close(layout.gap, 0.0);
        assert_close(layout.left_width, 0.0);
        assert_close(layout.right_width, 0.0);
        assert_close(layout.cover_side, 0.0);
        assert_close(layout.height, 0.0);
    }

    #[test]
    fn split_layout_negative_size_clamps_to_zero() {
        let layout = compute_split_layout(size(-640.0, -480.0));

        assert_close(layout.h_pad, 0.0);
        assert_close(layout.gap, 0.0);
        assert_close(layout.left_width, 0.0);
        assert_close(layout.right_width, 0.0);
        assert_close(layout.cover_side, 0.0);
        assert_close(layout.height, 0.0);
    }

    #[test]
    fn split_layout_cover_side_is_the_shorter_of_column_and_padded_height() {
        // A very tall window: the cover is limited by its column, not the height.
        let tall = compute_split_layout(size(1920.0, 4000.0));
        assert_close(tall.cover_side, tall.left_width);

        // A very wide, short window: the cover is limited by the padded height.
        let short = compute_split_layout(size(4000.0, 200.0));
        assert!(short.cover_side <= short.height + 1e-6);
        assert!(short.cover_side <= short.left_width + 1e-6);
    }
}
