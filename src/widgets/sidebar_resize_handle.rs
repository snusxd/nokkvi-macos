//! `SidebarResizeHandle`: the hairline between the Now Playing sidebar and the
//! content that the user drags to resize the sidebar.
//!
//! The widget is a thin vertical strip (`border_width` wide, fills its parent's
//! height). It publishes `on_resize(new_width)` while the user drags it
//! horizontally, clamping the live width to [`SIDEBAR_MIN_WIDTH`]..[`SIDEBAR_MAX_WIDTH`].
//! The actual window-capped clamp that a caller applies to the persisted width
//! is the pure [`clamp_sidebar_width`] helper; the drag math itself clamps to
//! the two constants so the cursor can keep dragging past a narrow window's cap
//! without the published value jumping.
//!
//! The hit zone is wider than the drawn hairline (3 px to the left, 4 px to the
//! right) so the 1 px line is easy to grab without adding visual padding.

use iced::{
    Event, Length, Rectangle, Size,
    advanced::{
        Layout, Shell, Widget, layout,
        renderer::{self, Quad},
        widget::{Tree, tree},
    },
    mouse, window,
};

/// Minimum sidebar width the drag will publish.
pub(crate) const SIDEBAR_MIN_WIDTH: f32 = 180.0;
/// Maximum sidebar width the drag will publish.
pub(crate) const SIDEBAR_MAX_WIDTH: f32 = 520.0;

/// The grab expansion applied left of the hairline.
const HIT_PAD_LEFT: f32 = 3.0;
/// The grab expansion applied right of the hairline.
const HIT_PAD_RIGHT: f32 = 4.0;

/// The drag state kept in the widget tree.
#[derive(Debug, Default)]
struct State {
    dragging: bool,
    hovered: bool,
    drag_start_x: f32,
    drag_start_width: f32,
}

/// A draggable hairline that reports a new sidebar width while dragged.
pub(crate) struct SidebarResizeHandle<Message> {
    current_width: f32,
    border_width: f32,
    on_resize: Box<dyn Fn(f32) -> Message>,
}

impl<Message> SidebarResizeHandle<Message> {
    /// Build a handle that publishes `on_resize` with the dragged width.
    pub(crate) fn new(
        current_width: f32,
        border_width: f32,
        on_resize: impl Fn(f32) -> Message + 'static,
    ) -> Self {
        Self {
            current_width,
            border_width,
            on_resize: Box::new(on_resize),
        }
    }
}

/// The hit rectangle for `bounds`: the hairline widened by
/// [`HIT_PAD_LEFT`] left and [`HIT_PAD_RIGHT`] right.
pub(crate) fn hit_rect(bounds: Rectangle) -> Rectangle {
    Rectangle {
        x: bounds.x - HIT_PAD_LEFT,
        y: bounds.y,
        width: bounds.width + HIT_PAD_LEFT + HIT_PAD_RIGHT,
        height: bounds.height,
    }
}

/// Clamp a sidebar `width` to the allowed range, capped by half of
/// `window_width` (when a positive, finite window width is given) but never
/// below [`SIDEBAR_MIN_WIDTH`]. Non-finite `width` collapses to the minimum.
pub(crate) fn clamp_sidebar_width(width: f32, window_width: f32) -> f32 {
    let max_w = if window_width > 0.0 && window_width.is_finite() {
        SIDEBAR_MAX_WIDTH.min((window_width * 0.5).max(SIDEBAR_MIN_WIDTH))
    } else {
        SIDEBAR_MAX_WIDTH
    };
    if !width.is_finite() {
        return SIDEBAR_MIN_WIDTH;
    }
    width.clamp(SIDEBAR_MIN_WIDTH, max_w)
}

impl<Message> iced::advanced::widget::Meta for SidebarResizeHandle<Message> {}

impl<Message, Theme, Renderer> Widget<Message, Theme, Renderer> for SidebarResizeHandle<Message>
where
    Renderer: iced::advanced::Renderer,
{
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::default())
    }

    fn size(&self) -> Size<Length> {
        Size {
            width: Length::Fixed(self.border_width),
            height: Length::Fill,
        }
    }

    fn layout(&mut self, tree: &mut Tree, _renderer: &Renderer, limits: &layout::Limits) {
        tree.size = limits.resolve(Length::Fixed(self.border_width), Length::Fill, Size::ZERO);
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout,
        cursor: mouse::Cursor,
        _renderer: &Renderer,
        shell: &mut Shell<'_, Message>,
        _viewport: &Rectangle,
    ) {
        let state = tree.state.downcast_mut::<State>();
        let bounds = layout.bounds();

        match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left))
                if cursor
                    .position()
                    .is_some_and(|p| hit_rect(bounds).contains(p)) =>
            {
                if let Some(p) = cursor.position() {
                    state.dragging = true;
                    state.drag_start_x = p.x;
                    state.drag_start_width = self.current_width;
                    shell.capture_event();
                    shell.request_redraw();
                }
            }
            Event::Mouse(mouse::Event::CursorMoved { position }) => {
                if state.dragging {
                    let new_width = (state.drag_start_width + (position.x - state.drag_start_x))
                        .clamp(SIDEBAR_MIN_WIDTH, SIDEBAR_MAX_WIDTH);
                    shell.publish((self.on_resize)(new_width));
                    shell.capture_event();
                    shell.request_redraw();
                } else {
                    let hovered = hit_rect(bounds).contains(*position);
                    if state.hovered != hovered {
                        state.hovered = hovered;
                        shell.request_redraw();
                    }
                }
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left))
            | Event::Window(window::Event::Unfocused)
                if state.dragging =>
            {
                state.dragging = false;
                shell.request_redraw();
            }
            Event::Mouse(mouse::Event::CursorLeft) if state.hovered && !state.dragging => {
                state.hovered = false;
                shell.request_redraw();
            }
            _ => {}
        }
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout,
        cursor: mouse::Cursor,
        _viewport: &Rectangle,
        _renderer: &Renderer,
    ) -> mouse::Interaction {
        let state = tree.state.downcast_ref::<State>();
        let bounds = layout.bounds();
        if state.dragging
            || cursor
                .position()
                .is_some_and(|p| hit_rect(bounds).contains(p))
        {
            mouse::Interaction::ResizingHorizontally
        } else {
            mouse::Interaction::None
        }
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        _theme: &Theme,
        _style: &renderer::Style,
        layout: Layout,
        _cursor: mouse::Cursor,
        _viewport: &Rectangle,
    ) {
        let state = tree.state.downcast_ref::<State>();
        let bounds = layout.bounds();

        if state.dragging || state.hovered {
            let alpha = if state.dragging { 0.85 } else { 0.55 };
            let accent = crate::theme::accent();
            let color = iced::Color { a: alpha, ..accent };
            let highlight = Rectangle {
                x: bounds.x - 0.5,
                y: bounds.y,
                width: 2.0,
                height: bounds.height,
            };
            renderer.fill_quad(
                Quad {
                    bounds: highlight,
                    border: iced::Border::default(),
                    shadow: iced::Shadow::default(),
                    snap: true,
                },
                color,
            );
        } else {
            renderer.fill_quad(
                Quad {
                    bounds,
                    border: iced::Border::default(),
                    shadow: iced::Shadow::default(),
                    snap: true,
                },
                crate::theme::border(),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use iced::{Point, Rectangle, Size};

    use super::*;

    fn hairline() -> Rectangle {
        Rectangle::new(Point::new(100.0, 20.0), Size::new(1.0, 400.0))
    }

    #[test]
    fn clamp_sidebar_width_in_range_passes_through() {
        assert_eq!(clamp_sidebar_width(300.0, 1000.0), 300.0);
    }

    #[test]
    fn clamp_sidebar_width_below_min_uses_min() {
        assert_eq!(clamp_sidebar_width(100.0, 1000.0), SIDEBAR_MIN_WIDTH);
    }

    #[test]
    fn clamp_sidebar_width_above_max_uses_max() {
        // A window wide enough that half of it exceeds SIDEBAR_MAX_WIDTH, so
        // the cap is the constant max itself.
        assert_eq!(clamp_sidebar_width(600.0, 2000.0), SIDEBAR_MAX_WIDTH);
    }

    #[test]
    fn clamp_sidebar_width_narrow_window_caps_at_half_window() {
        // window 400 → half is 200, which is > MIN (180), so cap is 200.
        assert_eq!(clamp_sidebar_width(300.0, 400.0), 200.0);
        // below the window cap but above min stays.
        assert_eq!(clamp_sidebar_width(190.0, 400.0), 190.0);
        // a window so narrow half falls below MIN still floors at MIN.
        assert_eq!(clamp_sidebar_width(300.0, 100.0), SIDEBAR_MIN_WIDTH);
    }

    #[test]
    fn clamp_sidebar_width_non_finite_window_uses_max() {
        assert_eq!(clamp_sidebar_width(600.0, 0.0), SIDEBAR_MAX_WIDTH);
        assert_eq!(clamp_sidebar_width(600.0, f32::INFINITY), SIDEBAR_MAX_WIDTH);
        assert_eq!(clamp_sidebar_width(600.0, f32::NAN), SIDEBAR_MAX_WIDTH);
        // negative window also falls back to the constant max.
        assert_eq!(clamp_sidebar_width(600.0, -100.0), SIDEBAR_MAX_WIDTH);
    }

    #[test]
    fn clamp_sidebar_width_non_finite_width_returns_min() {
        assert_eq!(clamp_sidebar_width(f32::NAN, 1000.0), SIDEBAR_MIN_WIDTH);
        assert_eq!(
            clamp_sidebar_width(f32::INFINITY, 1000.0),
            SIDEBAR_MIN_WIDTH
        );
        assert_eq!(
            clamp_sidebar_width(f32::NEG_INFINITY, 1000.0),
            SIDEBAR_MIN_WIDTH
        );
    }

    #[test]
    fn hit_rect_expands_left_and_right() {
        let rect = hit_rect(hairline());
        assert_eq!(rect.x, 97.0);
        assert_eq!(rect.y, 20.0);
        assert_eq!(rect.width, 8.0);
        assert_eq!(rect.height, 400.0);
    }

    #[test]
    fn hit_rect_contains_grab_zone_and_excludes_edges() {
        let rect = hit_rect(hairline());
        // inside the widened zone (left pad, hairline, right pad)
        assert!(rect.contains(Point::new(97.0, 20.0)));
        assert!(rect.contains(Point::new(100.0, 210.0)));
        assert!(rect.contains(Point::new(104.9, 419.9)));
        // right and bottom edges are excluded by Rectangle::contains
        assert!(!rect.contains(Point::new(105.0, 20.0)));
        assert!(!rect.contains(Point::new(97.0, 420.0)));
        // outside to the left / right
        assert!(!rect.contains(Point::new(96.9, 20.0)));
        assert!(!rect.contains(Point::new(105.1, 20.0)));
        // above / below
        assert!(!rect.contains(Point::new(100.0, 19.9)));
        assert!(!rect.contains(Point::new(100.0, 420.0)));
    }

    #[test]
    fn hit_rect_preserves_height_and_vertical_position() {
        let rect = hit_rect(Rectangle::new(Point::new(0.0, 0.0), Size::new(1.0, 0.0)));
        assert_eq!(rect.y, 0.0);
        assert_eq!(rect.height, 0.0);
    }
}
