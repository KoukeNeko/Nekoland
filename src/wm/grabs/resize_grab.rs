use crate::Nekoland;
use smithay::{
    desktop::{Space, Window, WindowSurface},
    input::pointer::{
        AxisFrame, ButtonEvent, GestureHoldBeginEvent, GestureHoldEndEvent, GesturePinchBeginEvent,
        GesturePinchEndEvent, GesturePinchUpdateEvent, GestureSwipeBeginEvent, GestureSwipeEndEvent,
        GestureSwipeUpdateEvent, GrabStartData as PointerGrabStartData, MotionEvent, PointerGrab,
        PointerInnerHandle, RelativeMotionEvent,
    },
    reexports::{
        wayland_protocols::xdg::shell::server::xdg_toplevel, wayland_server::protocol::wl_surface::WlSurface,
    },
    utils::{Logical, Point, Rectangle, Size},
    wayland::compositor,
    xwayland::xwm,
};
use std::cell::RefCell;

bitflags::bitflags! {
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
    pub struct ResizeEdge: u32 {
        const TOP          = 0b0001;
        const BOTTOM       = 0b0010;
        const LEFT         = 0b0100;
        const RIGHT        = 0b1000;

        const TOP_LEFT     = Self::TOP.bits() | Self::LEFT.bits();
        const BOTTOM_LEFT  = Self::BOTTOM.bits() | Self::LEFT.bits();

        const TOP_RIGHT    = Self::TOP.bits() | Self::RIGHT.bits();
        const BOTTOM_RIGHT = Self::BOTTOM.bits() | Self::RIGHT.bits();
    }
}

impl From<xdg_toplevel::ResizeEdge> for ResizeEdge {
    #[inline]
    fn from(x: xdg_toplevel::ResizeEdge) -> Self {
        Self::from_bits_truncate(x as u32)
    }
}

impl From<xwm::ResizeEdge> for ResizeEdge {
    fn from(edge: xwm::ResizeEdge) -> Self {
        match edge {
            xwm::ResizeEdge::Top => Self::TOP,
            xwm::ResizeEdge::Bottom => Self::BOTTOM,
            xwm::ResizeEdge::Left => Self::LEFT,
            xwm::ResizeEdge::TopLeft => Self::TOP_LEFT,
            xwm::ResizeEdge::BottomLeft => Self::BOTTOM_LEFT,
            xwm::ResizeEdge::Right => Self::RIGHT,
            xwm::ResizeEdge::TopRight => Self::TOP_RIGHT,
            xwm::ResizeEdge::BottomRight => Self::BOTTOM_RIGHT,
        }
    }
}

/// Resizes a window, an X11 one too, which is configured as it moves rather than when its
/// program next draws.
pub struct ResizeSurfaceGrab {
    start_data: PointerGrabStartData<Nekoland>,
    window: Window,

    edges: ResizeEdge,

    initial_rect: Rectangle<i32, Logical>,
    last_window_size: Size<i32, Logical>,
}

impl ResizeSurfaceGrab {
    pub fn start(
        start_data: PointerGrabStartData<Nekoland>,
        window: Window,
        edges: ResizeEdge,
        initial_window_rect: Rectangle<i32, Logical>,
    ) -> Self {
        let initial_rect = initial_window_rect;

        if let Some(toplevel) = window.toplevel() {
            ResizeSurfaceState::with(toplevel.wl_surface(), |state| {
                *state = ResizeSurfaceState::Resizing { edges, initial_rect };
            });
        }

        Self {
            start_data,
            window,
            edges,
            initial_rect,
            last_window_size: initial_rect.size,
        }
    }

    /// Where the window is at the size last given it: its top or left edge, held, stays
    /// under the pointer as the far side moves.
    fn resized_rect(&self) -> Rectangle<i32, Logical> {
        let mut location = self.initial_rect.loc;
        if self.edges.intersects(ResizeEdge::LEFT) {
            location.x += self.initial_rect.size.w - self.last_window_size.w;
        }
        if self.edges.intersects(ResizeEdge::TOP) {
            location.y += self.initial_rect.size.h - self.last_window_size.h;
        }
        Rectangle::new(location, self.last_window_size)
    }
}

impl PointerGrab<Nekoland> for ResizeSurfaceGrab {
    fn motion(
        &mut self,
        data: &mut Nekoland,
        handle: &mut PointerInnerHandle<'_, Nekoland>,
        _focus: Option<(WlSurface, Point<f64, Logical>)>,
        event: &MotionEvent,
    ) {
        // While the grab is active, no client has pointer focus
        handle.motion(data, None, event);

        let mut delta = event.location - self.start_data.location;

        let mut new_window_width = self.initial_rect.size.w;
        let mut new_window_height = self.initial_rect.size.h;

        if self.edges.intersects(ResizeEdge::LEFT | ResizeEdge::RIGHT) {
            if self.edges.intersects(ResizeEdge::LEFT) {
                delta.x = -delta.x;
            }

            new_window_width = (self.initial_rect.size.w as f64 + delta.x) as i32;
        }

        if self.edges.intersects(ResizeEdge::TOP | ResizeEdge::BOTTOM) {
            if self.edges.intersects(ResizeEdge::TOP) {
                delta.y = -delta.y;
            }

            new_window_height = (self.initial_rect.size.h as f64 + delta.y) as i32;
        }

        let (min_size, max_size) = crate::windows::size_limits(&self.window);

        let min_width = min_size.w.max(1);
        let min_height = min_size.h.max(1);

        let max_width = if max_size.w == 0 { i32::MAX } else { max_size.w };
        let max_height = if max_size.h == 0 { i32::MAX } else { max_size.h };

        self.last_window_size = Size::from((
            new_window_width.max(min_width).min(max_width),
            new_window_height.max(min_height).min(max_height),
        ));

        match self.window.underlying_surface() {
            WindowSurface::Wayland(xdg) => {
                xdg.with_pending_state(|state| {
                    state.states.set(xdg_toplevel::State::Resizing);
                    state.size = Some(self.last_window_size);
                });

                xdg.send_pending_configure();
            }
            WindowSurface::X11(surface) => {
                let rect = self.resized_rect();
                let _ = surface.configure(rect);
                data.space.map_element(self.window.clone(), rect.loc, false);
            }
        }
    }

    fn relative_motion(
        &mut self,
        data: &mut Nekoland,
        handle: &mut PointerInnerHandle<'_, Nekoland>,
        focus: Option<(WlSurface, Point<f64, Logical>)>,
        event: &RelativeMotionEvent,
    ) {
        handle.relative_motion(data, focus, event);
    }

    fn button(
        &mut self,
        data: &mut Nekoland,
        handle: &mut PointerInnerHandle<'_, Nekoland>,
        event: &ButtonEvent,
    ) {
        handle.button(data, event);

        // The button is a button code as defined in the
        // Linux kernel's linux/input-event-codes.h header file, e.g. BTN_LEFT.
        const BTN_LEFT: u32 = 0x110;

        if !handle.current_pressed().contains(&BTN_LEFT) {
            // No more buttons are pressed, release the grab.
            handle.unset_grab(self, data, event.serial, event.time, true);
            // Snapped, it stays snapped at its new size, as Windows' does.
            data.resized_in_part(&self.window, self.initial_rect, self.resized_rect());

            if let Some(xdg) = self.window.toplevel() {
                xdg.with_pending_state(|state| {
                    state.states.unset(xdg_toplevel::State::Resizing);
                    state.size = Some(self.last_window_size);
                });

                xdg.send_pending_configure();

                ResizeSurfaceState::with(xdg.wl_surface(), |state| {
                    *state = ResizeSurfaceState::WaitingForLastCommit {
                        edges: self.edges,
                        initial_rect: self.initial_rect,
                    };
                });
            }
        }
    }

    fn axis(
        &mut self,
        data: &mut Nekoland,
        handle: &mut PointerInnerHandle<'_, Nekoland>,
        details: AxisFrame,
    ) {
        handle.axis(data, details)
    }

    fn frame(&mut self, data: &mut Nekoland, handle: &mut PointerInnerHandle<'_, Nekoland>) {
        handle.frame(data);
    }

    fn gesture_swipe_begin(
        &mut self,
        data: &mut Nekoland,
        handle: &mut PointerInnerHandle<'_, Nekoland>,
        event: &GestureSwipeBeginEvent,
    ) {
        handle.gesture_swipe_begin(data, event)
    }

    fn gesture_swipe_update(
        &mut self,
        data: &mut Nekoland,
        handle: &mut PointerInnerHandle<'_, Nekoland>,
        event: &GestureSwipeUpdateEvent,
    ) {
        handle.gesture_swipe_update(data, event)
    }

    fn gesture_swipe_end(
        &mut self,
        data: &mut Nekoland,
        handle: &mut PointerInnerHandle<'_, Nekoland>,
        event: &GestureSwipeEndEvent,
    ) {
        handle.gesture_swipe_end(data, event)
    }

    fn gesture_pinch_begin(
        &mut self,
        data: &mut Nekoland,
        handle: &mut PointerInnerHandle<'_, Nekoland>,
        event: &GesturePinchBeginEvent,
    ) {
        handle.gesture_pinch_begin(data, event)
    }

    fn gesture_pinch_update(
        &mut self,
        data: &mut Nekoland,
        handle: &mut PointerInnerHandle<'_, Nekoland>,
        event: &GesturePinchUpdateEvent,
    ) {
        handle.gesture_pinch_update(data, event)
    }

    fn gesture_pinch_end(
        &mut self,
        data: &mut Nekoland,
        handle: &mut PointerInnerHandle<'_, Nekoland>,
        event: &GesturePinchEndEvent,
    ) {
        handle.gesture_pinch_end(data, event)
    }

    fn gesture_hold_begin(
        &mut self,
        data: &mut Nekoland,
        handle: &mut PointerInnerHandle<'_, Nekoland>,
        event: &GestureHoldBeginEvent,
    ) {
        handle.gesture_hold_begin(data, event)
    }

    fn gesture_hold_end(
        &mut self,
        data: &mut Nekoland,
        handle: &mut PointerInnerHandle<'_, Nekoland>,
        event: &GestureHoldEndEvent,
    ) {
        handle.gesture_hold_end(data, event)
    }

    fn start_data(&self) -> &PointerGrabStartData<Nekoland> {
        &self.start_data
    }

    fn unset(&mut self, _data: &mut Nekoland) {}
}

/// State of the resize operation.
///
/// It is stored inside of WlSurface,
/// and can be accessed using [`ResizeSurfaceState::with`]
#[derive(Debug, Clone, Copy, Eq, PartialEq, Default)]
enum ResizeSurfaceState {
    #[default]
    Idle,
    Resizing {
        edges: ResizeEdge,
        /// The initial window size and location.
        initial_rect: Rectangle<i32, Logical>,
    },
    /// Resize is done, we are now waiting for last commit, to do the final move
    WaitingForLastCommit {
        edges: ResizeEdge,
        /// The initial window size and location.
        initial_rect: Rectangle<i32, Logical>,
    },
}

impl ResizeSurfaceState {
    fn with<F, T>(surface: &WlSurface, cb: F) -> T
    where
        F: FnOnce(&mut Self) -> T,
    {
        compositor::with_states(surface, |states| {
            states.data_map.insert_if_missing(RefCell::<Self>::default);
            let state = states
                .data_map
                .get::<RefCell<Self>>()
                .expect("inserted above");

            cb(&mut state.borrow_mut())
        })
    }

    fn commit(&mut self) -> Option<(ResizeEdge, Rectangle<i32, Logical>)> {
        match *self {
            Self::Resizing { edges, initial_rect } => Some((edges, initial_rect)),
            Self::WaitingForLastCommit { edges, initial_rect } => {
                // The resize is done, let's go back to idle
                *self = Self::Idle;

                Some((edges, initial_rect))
            }
            Self::Idle => None,
        }
    }
}

/// Should be called on `WlSurface::commit`
pub fn handle_commit(space: &mut Space<Window>, surface: &WlSurface) -> Option<()> {
    let window = space
        .elements()
        .find(|w| {
            w.toplevel()
                .is_some_and(|toplevel| toplevel.wl_surface() == surface)
        })
        .cloned()?;

    let mut window_loc = space.element_location(&window)?;
    let geometry = window.geometry();

    let new_loc: Point<Option<i32>, Logical> = ResizeSurfaceState::with(surface, |state| {
        state
            .commit()
            .and_then(|(edges, initial_rect)| {
                // If the window is being resized by top or left, its location must be adjusted
                // accordingly.
                edges.intersects(ResizeEdge::TOP_LEFT).then(|| {
                    let new_x = edges
                        .intersects(ResizeEdge::LEFT)
                        .then_some(initial_rect.loc.x + (initial_rect.size.w - geometry.size.w));

                    let new_y = edges
                        .intersects(ResizeEdge::TOP)
                        .then_some(initial_rect.loc.y + (initial_rect.size.h - geometry.size.h));

                    (new_x, new_y).into()
                })
            })
            .unwrap_or_default()
    });

    if let Some(new_x) = new_loc.x {
        window_loc.x = new_x;
    }
    if let Some(new_y) = new_loc.y {
        window_loc.y = new_y;
    }

    if new_loc.x.is_some() || new_loc.y.is_some() {
        // If TOP or LEFT side of the window got resized, we have to move it
        space.map_element(window, window_loc, false);
    }

    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resize_edge_conversions_and_truncation_match_bitflags() {
        assert_eq!(ResizeEdge::from(xdg_toplevel::ResizeEdge::None), ResizeEdge::empty());
        assert_eq!(ResizeEdge::from(xdg_toplevel::ResizeEdge::Top), ResizeEdge::TOP);
        assert_eq!(ResizeEdge::from(xdg_toplevel::ResizeEdge::Bottom), ResizeEdge::BOTTOM);
        assert_eq!(ResizeEdge::from(xdg_toplevel::ResizeEdge::Left), ResizeEdge::LEFT);
        assert_eq!(ResizeEdge::from(xdg_toplevel::ResizeEdge::Right), ResizeEdge::RIGHT);
        assert_eq!(ResizeEdge::from(xdg_toplevel::ResizeEdge::TopLeft), ResizeEdge::TOP_LEFT);
        assert_eq!(ResizeEdge::from(xdg_toplevel::ResizeEdge::BottomRight), ResizeEdge::BOTTOM_RIGHT);
        assert_eq!(ResizeEdge::from_bits_truncate(0b1111_0101), ResizeEdge::TOP_LEFT);

        assert_eq!(ResizeEdge::from(xwm::ResizeEdge::Top), ResizeEdge::TOP);
        assert_eq!(ResizeEdge::from(xwm::ResizeEdge::Bottom), ResizeEdge::BOTTOM);
        assert_eq!(ResizeEdge::from(xwm::ResizeEdge::Left), ResizeEdge::LEFT);
        assert_eq!(ResizeEdge::from(xwm::ResizeEdge::Right), ResizeEdge::RIGHT);
        assert_eq!(ResizeEdge::from(xwm::ResizeEdge::TopLeft), ResizeEdge::TOP_LEFT);
        assert_eq!(ResizeEdge::from(xwm::ResizeEdge::BottomLeft), ResizeEdge::BOTTOM_LEFT);
        assert_eq!(ResizeEdge::from(xwm::ResizeEdge::TopRight), ResizeEdge::TOP_RIGHT);
        assert_eq!(ResizeEdge::from(xwm::ResizeEdge::BottomRight), ResizeEdge::BOTTOM_RIGHT);
    }

    #[test]
    fn resize_surface_state_commit_transitions() {
        let rect = Rectangle::new((10, 20).into(), (640, 480).into());

        let mut idle = ResizeSurfaceState::Idle;
        assert_eq!(idle.commit(), None);
        assert_eq!(idle, ResizeSurfaceState::Idle);

        let mut resizing = ResizeSurfaceState::Resizing {
            edges: ResizeEdge::TOP_LEFT,
            initial_rect: rect,
        };
        assert_eq!(resizing.commit(), Some((ResizeEdge::TOP_LEFT, rect)));
        assert_eq!(
            resizing,
            ResizeSurfaceState::Resizing {
                edges: ResizeEdge::TOP_LEFT,
                initial_rect: rect,
            }
        );

        let mut waiting = ResizeSurfaceState::WaitingForLastCommit {
            edges: ResizeEdge::BOTTOM_RIGHT,
            initial_rect: rect,
        };
        assert_eq!(waiting.commit(), Some((ResizeEdge::BOTTOM_RIGHT, rect)));
        assert_eq!(waiting, ResizeSurfaceState::Idle);
        assert_eq!(waiting.commit(), None);
    }
}
