//! The macOS titlebar: a 52 px strip (51 px `bg0_hard()` content + a 1 px
//! `theme::border()` bottom separator, matching AppKit's unified toolbar
//! height) that, on macOS, replaces the in-view search field with a centered
//! capsule the traffic lights never overlap.

use iced::{
    Alignment, Element, Length, Widget as _,
    widget::{Space, container, mouse_area},
};

use crate::theme;

/// macOS titlebar height: 51 px of content plus a 1 px bottom border,
/// matching AppKit's `NSWindowToolbarStyle::Unified` height (52 pt) so the
/// traffic lights stay vertically centered.
pub(crate) const MACOS_TITLEBAR_HEIGHT: f32 = 52.0;

/// Left inset reserved for the traffic lights (red/amber/green), so the
/// centered search bar never overlaps them.
pub(crate) const MACOS_TRAFFIC_LIGHTS_INSET: f32 = 84.0;

/// The fixed width of the centered titlebar search bar.
pub(crate) const TITLEBAR_SEARCH_WIDTH: f32 = 300.0;

/// The titlebar only exists on macOS; every other platform gets no height.
pub(crate) const fn macos_titlebar_height() -> f32 {
    if cfg!(target_os = "macos") {
        MACOS_TITLEBAR_HEIGHT
    } else {
        0.0
    }
}

/// The macOS titlebar's centered search field, handed to [`macos_titlebar`] as
/// `Some(...)`. The field is never wrapped in the drag `mouse_area` — the drag
/// message belongs to the flanking areas only.
pub(crate) struct TitlebarSearch<'a, Message> {
    pub query: &'a str,
    pub placeholder: &'a str,
    pub input_id: &'static str,
    pub on_change: Box<dyn Fn(String) -> Message + 'a>,
}

/// The macOS titlebar: a 38 px column (37 px `bg0_hard()` content + a 1 px
/// `theme::border()` bottom separator). With `Some(search)`, a centered
/// [`TITLEBAR_SEARCH_WIDTH`] search bar sits between two draggable areas, with
/// symmetric [`MACOS_TRAFFIC_LIGHTS_INSET`] padding so the traffic lights never
/// overlap the field. With `None`, the whole strip is one draggable area.
pub(crate) fn macos_titlebar<'a, Message: Clone + 'a>(
    search: Option<TitlebarSearch<'a, Message>>,
    on_drag: Message,
) -> Element<'a, Message> {
    let inner: Element<'a, Message> = match search {
        Some(s) => {
            let left = mouse_area(
                container(Space::new())
                    .width(Length::Fill)
                    .height(Length::Fill),
            )
            .on_press(on_drag.clone());

            let center = container(super::search_bar::titlebar_search_bar(
                s.query,
                s.placeholder,
                s.input_id,
                s.on_change,
            ))
            .width(Length::Fixed(TITLEBAR_SEARCH_WIDTH))
            .align_y(Alignment::Center);

            let right = mouse_area(
                container(Space::new())
                    .width(Length::Fill)
                    .height(Length::Fill),
            )
            .on_press(on_drag);

            container(
                iced::widget::row![left, center, right]
                    .align_y(Alignment::Center)
                    .width(Length::Fill)
                    .height(Length::Fill),
            )
            .width(Length::Fill)
            .height(Length::Fill)
            .padding(iced::Padding {
                top: 0.0,
                right: MACOS_TRAFFIC_LIGHTS_INSET,
                bottom: 0.0,
                left: MACOS_TRAFFIC_LIGHTS_INSET,
            })
            .boxed()
        }
        None => mouse_area(
            container(Space::new())
                .width(Length::Fill)
                .height(Length::Fill),
        )
        .on_press(on_drag)
        .boxed(),
    };

    let content = container(inner)
        .width(Length::Fill)
        .height(Length::Fixed(MACOS_TITLEBAR_HEIGHT - 1.0))
        .style(|_| container::Style {
            background: Some(theme::bg0_hard().into()),
            ..Default::default()
        });

    let bottom = container(Space::new())
        .width(Length::Fill)
        .height(Length::Fixed(1.0))
        .style(|_| container::Style {
            background: Some(theme::border().into()),
            ..Default::default()
        });

    iced::widget::column![content, bottom]
        .width(Length::Fill)
        .height(Length::Fixed(MACOS_TITLEBAR_HEIGHT))
        .boxed()
}

/// Attach an empty `NSToolbar` with `NSWindowToolbarStyle::Unified` to the
/// macOS `NSWindow` so AppKit automatically expands the titlebar to 52 pt and
/// vertically centers the traffic light buttons across resizes and fullscreen.
#[cfg(target_os = "macos")]
pub(crate) fn configure_macos_window_toolbar(id: iced::window::Id) -> iced::Task<crate::Message> {
    iced::window::run(id, |window| {
        use objc2::MainThreadOnly as _;
        use objc2_app_kit::{NSTitlebarSeparatorStyle, NSToolbar, NSView, NSWindowToolbarStyle};
        use objc2_foundation::{MainThreadMarker, NSString};
        use raw_window_handle::RawWindowHandle;

        let Ok(handle) = window.window_handle() else {
            return;
        };
        let RawWindowHandle::AppKit(appkit) = handle.as_raw() else {
            return;
        };
        let Some(mtm) = MainThreadMarker::new() else {
            return;
        };
        // SAFETY: `iced::window::run` invokes this closure on the main thread
        // with a live AppKit window handle whose `ns_view` is a valid non-null
        // `NSView`.
        let ns_view: &NSView = unsafe { appkit.ns_view.cast::<NSView>().as_ref() };
        let Some(ns_window) = ns_view.window() else {
            return;
        };
        let identifier = NSString::from_str("org.nokkvi.titlebar");
        let toolbar = NSToolbar::initWithIdentifier(NSToolbar::alloc(mtm), &identifier);
        ns_window.setToolbar(Some(&toolbar));
        ns_window.setToolbarStyle(NSWindowToolbarStyle::Unified);
        ns_window.setTitlebarSeparatorStyle(NSTitlebarSeparatorStyle::None);
    })
    .discard()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn macos_titlebar_height_is_52_on_macos_and_0_elsewhere() {
        let height = macos_titlebar_height();
        if cfg!(target_os = "macos") {
            assert_eq!(height, 52.0);
        } else {
            assert_eq!(height, 0.0);
        }
        assert_eq!(MACOS_TITLEBAR_HEIGHT, 52.0);
        assert_eq!(MACOS_TRAFFIC_LIGHTS_INSET, 84.0);
        assert_eq!(TITLEBAR_SEARCH_WIDTH, 300.0);
    }

    #[test]
    fn macos_titlebar_builds_with_some_search() {
        let el = macos_titlebar(
            Some(TitlebarSearch {
                query: "",
                placeholder: "Search",
                input_id: "titlebar_search",
                on_change: Box::new(|q: String| q),
            }),
            "drag".to_string(),
        );
        // Builds without panicking and yields an Element.
        let _ = el;
    }

    #[test]
    fn macos_titlebar_builds_with_no_search() {
        let el: Element<'_, String> = macos_titlebar(None, "drag".to_string());
        let _ = el;
    }
}
