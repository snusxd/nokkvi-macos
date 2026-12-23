//! Theater Mode top-right Beat Debug overlay.
//!
//! A self-contained Iced widget: a collapsed translucent pill that expands
//! into a ~280 px dark card showing beat-detector counters, a big TAP PAD,
//! and transport actions (START PLAYING / RESET / SAVE).  The overlay is
//! anchored in the top-right corner of a full-window transparent layer so
//! clicks inside the panel never leak through to Theater Mode behind it.

use iced::{
    Alignment, Color, Element, Length, Padding, Widget as _,
    alignment::{Horizontal, Vertical},
    mouse,
    widget::{column, container, mouse_area, row, text},
};

use crate::theme;

/// Card width in the expanded state.
const CARD_WIDTH: f32 = 280.0;

/// Fixed height of the big TAP PAD.
const TAP_PAD_HEIGHT: f32 = 84.0;

/// Alpha of the translucent card fill (≈0.82).
const CARD_ALPHA: f32 = 0.82;

/// Alpha of the collapsed pill fill.
const PILL_ALPHA: f32 = 0.72;

/// Format `elapsed_secs` as `MM:SS.d`.
fn format_elapsed(elapsed_secs: f64) -> String {
    let total_tenths = (elapsed_secs * 10.0).round() as u64;
    let minutes = total_tenths / 600;
    let seconds = (total_tenths % 600) / 10;
    let tenths = total_tenths % 10;
    format!("{minutes:02}:{seconds:02}.{tenths}")
}

/// Extract the last path component (or the tail if no separator).
fn last_path_component(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// Props for the beat-debug overlay panel.
pub(crate) struct BeatDebugPanelProps<'a, Message> {
    pub open: bool,
    pub recording: bool,
    pub elapsed_secs: f64,
    pub tap_count: usize,
    pub detector_count: usize,
    pub overwrite_count: usize,
    pub last_replaced: Option<(usize, usize)>,
    pub estimated_bpm: Option<f32>,
    pub tap_flash: bool,
    pub has_data: bool,
    pub last_saved_path: Option<&'a str>,
    pub on_toggle: Message,
    pub on_start: Message,
    pub on_reset: Message,
    pub on_save: Message,
    pub on_tap: Message,
}

/// Render the Theater Mode top-right Beat Debug overlay.
///
/// Collapsed: a compact translucent pill ("BEAT DEBUG" + a red dot when
/// recording), clickable to expand.
///
/// Expanded: a dark translucent card (~280 px) with a header row (title,
/// REC/IDLE badge, elapsed time, collapse button), a counters row, a big
/// TAP PAD, three action buttons, and an optional saved-path footer.
pub(crate) fn theater_beat_debug_overlay<'a, Message: Clone + 'a>(
    props: BeatDebugPanelProps<'_, Message>,
) -> Element<'a, Message> {
    let inner: Element<'a, Message> = if !props.open {
        collapsed_pill(&props)
    } else {
        expanded_card(&props)
    };

    container(inner)
        .width(Length::Fill)
        .height(Length::Fill)
        .align_x(Horizontal::Right)
        .align_y(Vertical::Top)
        .padding(Padding {
            top: 16.0,
            right: 16.0,
            bottom: 16.0,
            left: 16.0,
        })
        .boxed()
}

// ---------------------------------------------------------------------------
// Collapsed pill
// ---------------------------------------------------------------------------

fn collapsed_pill<'a, Message: Clone + 'a>(
    props: &BeatDebugPanelProps<'_, Message>,
) -> Element<'a, Message> {
    let radius = theme::ui_radius_pill();

    let dot = if props.recording {
        Some(
            container(
                text("●")
                    .size(theme::fs(10))
                    .font(theme::ui_font())
                    .color(theme::danger()),
            )
            .align_x(Alignment::Center)
            .align_y(Alignment::Center)
            .width(Length::Fixed(14.0))
            .height(Length::Fixed(14.0)),
        )
    } else {
        None
    };

    let label = row![
        text("BEAT DEBUG")
            .size(theme::fs(12))
            .font(theme::ui_font())
            .color(theme::fg2()),
    ]
    .spacing(6)
    .align_y(Alignment::Center);

    let pill = if let Some(dot) = dot {
        row![dot, label].spacing(6).align_y(Alignment::Center)
    } else {
        label
    };

    mouse_area(
        container(pill)
            .padding(Padding {
                top: 6.0,
                right: 10.0,
                bottom: 6.0,
                left: 10.0,
            })
            .style(move |_| container::Style {
                background: Some(
                    Color {
                        a: PILL_ALPHA,
                        ..theme::bg0_hard()
                    }
                    .into(),
                ),
                border: iced::Border {
                    color: theme::border(),
                    width: 1.0,
                    radius,
                },
                ..Default::default()
            }),
    )
    .on_press(props.on_toggle.clone())
    .interaction(mouse::Interaction::Pointer)
    .boxed()
}

// ---------------------------------------------------------------------------
// Expanded card
// ---------------------------------------------------------------------------

fn expanded_card<'a, Message: Clone + 'a>(
    props: &BeatDebugPanelProps<'_, Message>,
) -> Element<'a, Message> {
    let radius = theme::ui_radius_md();

    let header = header_row(props);
    let counters = counters_row(props);
    let tap_pad = tap_pad(props);
    let actions = action_buttons(props);
    let footer = props.last_saved_path.map(footer_line);

    let content: Element<'a, Message> = if let Some(footer) = footer {
        column![header, counters, tap_pad, actions, footer]
            .spacing(10)
            .padding(12)
            .boxed()
    } else {
        column![header, counters, tap_pad, actions]
            .spacing(10)
            .padding(12)
            .boxed()
    };

    mouse_area(
        container(content)
            .width(Length::Fixed(CARD_WIDTH))
            .style(move |_| container::Style {
                background: Some(
                    Color {
                        a: CARD_ALPHA,
                        ..theme::bg0_hard()
                    }
                    .into(),
                ),
                border: iced::Border {
                    color: theme::border(),
                    width: 1.0,
                    radius,
                },
                ..Default::default()
            }),
    )
    .interaction(mouse::Interaction::Idle)
    .boxed()
}

// --- Header row ------------------------------------------------------------

fn header_row<'a, Message: Clone + 'a>(
    props: &BeatDebugPanelProps<'_, Message>,
) -> Element<'a, Message> {
    let title = text("BEAT DEBUG")
        .size(theme::fs(13))
        .font(theme::ui_font())
        .color(theme::fg0());

    let badge_text = if props.recording { "REC" } else { "IDLE" };
    let badge_color = if props.recording {
        theme::danger()
    } else {
        theme::fg4()
    };

    let badge = container(
        text(badge_text)
            .size(theme::fs(10))
            .font(theme::ui_font())
            .color(badge_color),
    )
    .padding(Padding {
        top: 2.0,
        right: 6.0,
        bottom: 2.0,
        left: 6.0,
    })
    .style(move |_| container::Style {
        background: Some(
            Color {
                a: 0.35,
                ..theme::bg2()
            }
            .into(),
        ),
        border: iced::Border {
            color: theme::border(),
            width: 1.0,
            radius: theme::ui_radius_sm(),
        },
        ..Default::default()
    });

    let elapsed = text(format_elapsed(props.elapsed_secs))
        .size(theme::fs(11))
        .font(theme::ui_font())
        .color(theme::fg2());

    let collapse_btn = mouse_area(
        container(
            text("–")
                .size(theme::fs(14))
                .font(theme::ui_font())
                .color(theme::fg2()),
        )
        .align_x(Alignment::Center)
        .align_y(Alignment::Center)
        .width(Length::Fixed(24.0))
        .height(Length::Fixed(24.0)),
    )
    .on_press(props.on_toggle.clone())
    .interaction(mouse::Interaction::Pointer);

    row![title, badge, elapsed, collapse_btn]
        .spacing(8)
        .align_y(Alignment::Center)
        .boxed()
}

// --- Counters row ----------------------------------------------------------

fn counters_row<'a, Message: 'a>(props: &BeatDebugPanelProps<'_, Message>) -> Element<'a, Message> {
    let taps = text(format!("Taps: {}", props.tap_count))
        .size(theme::fs(11))
        .font(theme::ui_font())
        .color(theme::fg2());

    let det = text(format!("Det: {}", props.detector_count))
        .size(theme::fs(11))
        .font(theme::ui_font())
        .color(theme::fg2());

    let bpm_text = props
        .estimated_bpm
        .map(|bpm| format!("{bpm:.0} BPM"))
        .unwrap_or_default();

    let bpm = if !bpm_text.is_empty() {
        Some(
            text(bpm_text)
                .size(theme::fs(11))
                .font(theme::ui_font())
                .color(theme::accent()),
        )
    } else {
        None
    };

    let mut r = row![taps, det].spacing(10);
    if let Some(b) = bpm {
        r = r.push(b.boxed());
    }
    if props.overwrite_count > 0 {
        let rew_label = match props.last_replaced {
            Some((t, d)) => format!("Rew:{} (-{t}/-{d})", props.overwrite_count),
            None => format!("Rew:{}", props.overwrite_count),
        };
        r = r.push(
            text(rew_label)
                .size(theme::fs(10))
                .font(theme::ui_font())
                .color(theme::warning())
                .boxed(),
        );
    }
    r.align_y(Alignment::Center).boxed()
}

// --- Big TAP PAD -----------------------------------------------------------

fn tap_pad<'a, Message: Clone + 'a>(
    props: &BeatDebugPanelProps<'_, Message>,
) -> Element<'a, Message> {
    let (label, sublabel) = if props.recording {
        ("TAP IN BEAT", "Click here or press [J]")
    } else {
        ("Press START PLAYING", "then tap here or press [J]")
    };

    let tap_flash = props.tap_flash;
    let border_color = if tap_flash {
        theme::accent_bright()
    } else {
        theme::border()
    };

    let bg = if tap_flash {
        Color {
            a: 0.25,
            ..theme::accent()
        }
    } else {
        Color {
            a: 0.20,
            ..theme::bg2()
        }
    };

    let content = column![
        text(label)
            .size(theme::fs(13))
            .font(theme::ui_font())
            .color(theme::fg0()),
        text(sublabel)
            .size(theme::fs(10))
            .font(theme::ui_font())
            .color(theme::fg4()),
    ]
    .spacing(4)
    .align_x(Alignment::Center);

    mouse_area(
        container(content)
            .width(Length::Fill)
            .height(Length::Fixed(TAP_PAD_HEIGHT))
            .align_x(Alignment::Center)
            .align_y(Alignment::Center)
            .padding(10)
            .style(move |_| container::Style {
                background: Some(bg.into()),
                border: iced::Border {
                    color: border_color,
                    width: if tap_flash { 2.0 } else { 1.0 },
                    radius: theme::ui_radius_md(),
                },
                ..Default::default()
            }),
    )
    .on_press(props.on_tap.clone())
    .interaction(mouse::Interaction::Pointer)
    .boxed()
}

// --- Action buttons row ----------------------------------------------------

fn action_buttons<'a, Message: Clone + 'a>(
    props: &BeatDebugPanelProps<'_, Message>,
) -> Element<'a, Message> {
    let start = action_button("START PLAYING", &props.on_start, theme::success(), true);

    let reset = action_button("RESET", &props.on_reset, theme::danger(), false);

    let save_tinted = props.has_data;
    let save = action_button("SAVE", &props.on_save, theme::accent(), save_tinted);

    row![start, reset, save]
        .spacing(6)
        .align_y(Alignment::Center)
        .boxed()
}

fn action_button<'a, Message: Clone + 'a>(
    label: &'static str,
    on_press: &Message,
    tint: Color,
    tinted: bool,
) -> Element<'a, Message> {
    let bg = if tinted {
        Color { a: 0.35, ..tint }
    } else {
        Color {
            a: 0.15,
            ..theme::bg2()
        }
    };

    let text_color = if tinted { theme::fg0() } else { theme::fg2() };

    mouse_area(
        container(
            text(label)
                .size(theme::fs(11))
                .font(theme::ui_font())
                .color(text_color),
        )
        .align_x(Alignment::Center)
        .align_y(Alignment::Center)
        .padding(Padding {
            top: 6.0,
            right: 8.0,
            bottom: 6.0,
            left: 8.0,
        })
        .style(move |_| container::Style {
            background: Some(bg.into()),
            border: iced::Border {
                color: if tinted { tint } else { theme::border() },
                width: 1.0,
                radius: theme::ui_radius_sm(),
            },
            ..Default::default()
        }),
    )
    .on_press(on_press.clone())
    .interaction(mouse::Interaction::Pointer)
    .boxed()
}

// --- Footer ----------------------------------------------------------------

fn footer_line<'a, Message: 'a>(path: &str) -> Element<'a, Message> {
    let name = last_path_component(path);
    let chars: Vec<char> = name.chars().collect();
    let display = if chars.len() > 28 {
        let tail: String = chars[chars.len() - 27..].iter().collect();
        format!("…{tail}")
    } else {
        name.to_string()
    };

    container(
        text(display)
            .size(theme::fs(9))
            .font(theme::ui_font())
            .color(theme::fg4()),
    )
    .align_x(Alignment::Center)
    .boxed()
}
