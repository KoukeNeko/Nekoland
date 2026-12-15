//! Where windows go and which one has the keyboard.

use std::{
    cell::{Cell, RefCell},
    time::Instant,
};

use smithay::{
    backend::renderer::element::Id,
    desktop::{find_popup_root_surface, layer_map_for_output, Window, WindowSurface},
    input::keyboard::Keysym,
    output::Output,
    reexports::{
        wayland_protocols::xdg::shell::server::xdg_toplevel::State as ToplevelState,
        wayland_server::{protocol::wl_surface::WlSurface, Resource},
    },
    utils::{IsAlive, Logical, Point, Rectangle, Size, SERIAL_COUNTER},
    wayland::{
        compositor::{get_parent, with_states},
        seat::WaylandFocus,
        shell::xdg::{SurfaceCachedState, ToplevelStateSet, ToplevelSurface, XdgToplevelSurfaceData},
    },
};

use crate::{
    arrange::{self, Arrangement, Direction, Part, Placed, Snap, MAX_GAP},
    config::DockPosition,
    dock::dock_space,
    focus::KeyFocus,
    menubar::MENU_BAR_HEIGHT,
    Nekoland,
};

mod focusing;
mod arranging;
mod moving;

/// The application ID of Nekoland's own launcher.
pub const LAUNCHER_APP_ID: &str = "nekoland-launcher";
/// The application ID of Nekoland's confirmation dialog, which leaves its shadow to the
/// compositor so that its glass ends at its card, as the launcher does.
pub const CONFIRM_APP_ID: &str = "nekoland-confirm";
/// The system's alerts, each a window of its own that asks before the session goes on, and the
/// launcher, which looks as they do: kept in front of every other window, as the Mac's.
pub const ALERT_APP_IDS: [&str; 5] = [
    CONFIRM_APP_ID,
    LAUNCHER_APP_ID,
    "io.github.koukeneko.Nekoland.Askpass",
    "io.github.koukeneko.Nekoland.KeyringPrompt",
    "io.github.koukeneko.Nekoland.ScreenShare",
];
/// The title of 截圖's full-screen window for choosing what to take: it shows a still
/// picture of the screen, so it appears and goes at once, without the windows' motion.
pub const SHOT_OVERLAY_TITLE: &str = "截圖範圍";
/// The titles browsers give a video's picture-in-picture window, in English and in Chinese:
/// it has the browser's application ID, and nothing else tells it from the browser's windows.
pub const PICTURE_IN_PICTURE_TITLES: [&str; 3] = ["Picture in picture", "Picture-in-Picture", "子母畫面"];
/// The application ID of the on-screen keyboard, kept in front and never given the keyboard.
pub const KEYBOARD_APP_ID: &str = "io.github.koukeneko.Nekoland.Keyboard";
/// The application ID of the thumbnail 截圖 shows of a picture just taken, in the bottom
/// right corner as the Mac's: like the on-screen keyboard, kept in front and never given the
/// keyboard, so that the window being worked in keeps it.
pub const SHOT_THUMBNAIL_APP_ID: &str = "io.github.koukeneko.Nekoland.ShotThumbnail";
/// The windows that never take the keyboard.
pub const UNFOCUSED_APP_IDS: [&str; 2] = [KEYBOARD_APP_ID, SHOT_THUMBNAIL_APP_ID];
/// A window's title without the application's name it ends in, for where the application is
/// already shown: "Cargo.toml - Text Editor" under Text Editor's icon or in its menu.
pub fn title_without_app(title: &str, app: &str) -> String {
    [" - ", " — "]
        .iter()
        .find_map(|dash| title.strip_suffix(&format!("{dash}{app}")))
        .unwrap_or(title)
        .to_string()
}

/// Between the on-screen keyboard and the Dock under it.
const KEYBOARD_GAP: i32 = 12;
/// Between 截圖's thumbnail and the corner of the free part of the display.
const SHOT_THUMBNAIL_GAP: i32 = 16;
/// The application ID of a picture 截圖 pinned to the screen, kept in front of the windows.
pub const PIN_APP_ID: &str = "io.github.koukeneko.Nekoland.ShotPin";

/// Whether a window is drawn with square corners: one maximized, fullscreen or tiled, as
/// GTK draws them, or an X11 window, which draws none.
/// The states a window last agreed to, as what it now draws shows them.
pub fn committed_states(toplevel: &ToplevelSurface) -> ToplevelStateSet {
    toplevel.with_committed_state(|state| state.map(|state| state.states.clone()).unwrap_or_default())
}

pub fn has_square_corners(window: &Window) -> bool {
    match window.underlying_surface() {
        WindowSurface::Wayland(toplevel) => {
            let states = committed_states(toplevel);
            PLACEMENT_STATES.iter().any(|state| states.contains(*state))
        }
        WindowSurface::X11(_) => true,
    }
}

/// What Waydroid's windows' application IDs start with. Each is the whole of Android's
/// screen, see-through but for the app's own window in it, which Android frames and places.
const WAYDROID_APP_ID_PREFIX: &str = "waydroid.";

/// Whether a window draws its own frame where the compositor cannot tell its body from what
/// is clear around it, so that glass, which is square behind the window, would show past its
/// body: an X11 one that draws its own decoration, its rounded corners and shadow its own,
/// and one of Waydroid's.
pub fn draws_own_frame(window: &Window) -> bool {
    match window.underlying_surface() {
        WindowSurface::X11(surface) => surface.is_decorated(),
        WindowSurface::Wayland(_) => app_id(window).starts_with(WAYDROID_APP_ID_PREFIX),
    }
}

/// How far past its body a window's own shadow reaches at least: libadwaita's reaches 15
/// without the focus.
const OWN_SHADOW_MIN: i32 = 10;

/// The smallest and largest size a window says it can be; 0 is no limit.
pub fn size_limits(window: &Window) -> (Size<i32, Logical>, Size<i32, Logical>) {
    match window.underlying_surface() {
        WindowSurface::Wayland(toplevel) => with_states(toplevel.wl_surface(), |states| {
            let mut cached = states.cached_state.get::<SurfaceCachedState>();
            let limits = cached.current();
            (limits.min_size, limits.max_size)
        }),
        WindowSurface::X11(surface) => (
            surface.min_size().unwrap_or_default(),
            surface.max_size().unwrap_or_default(),
        ),
    }
}

/// Whether a window has one size only, as a program's welcome or about window may: it is
/// left at that size, as macOS and GNOME leave it, not maximized, tiled or filled.
pub(crate) fn has_fixed_size(window: &Window) -> bool {
    let (min, max) = size_limits(window);
    max.w > 0 && max.h > 0 && min == max
}

/// The states that say where a window was put, as opposed to what it is doing.
const PLACEMENT_STATES: [ToplevelState; 6] = [
    ToplevelState::Maximized,
    ToplevelState::Fullscreen,
    ToplevelState::TiledLeft,
    ToplevelState::TiledRight,
    ToplevelState::TiledTop,
    ToplevelState::TiledBottom,
];

#[derive(Default)]
struct WindowData {
    /// Where the window was before it was maximized, tiled or made fullscreen.
    restore: RefCell<Option<Rectangle<i32, Logical>>>,
    /// Whether the window has been given its first position.
    placed: Cell<bool>,
    /// The part a window command last put the window in, to go on to the next size when
    /// the same command comes again.
    arranged: RefCell<Option<Arranged>>,
    /// Whether the window fills a part of the display, as a half or maximized, so that
    /// dragging it out brings back its earlier size.
    snapped: Cell<bool>,
    /// How round the corners the compositor draws for it are, on their way to round or square.
    corners: Cell<Option<Corners>>,
    /// Whether its program is Chromium or an Electron program, once looked up.
    chromium: std::cell::OnceCell<bool>,
}

#[derive(Clone, Copy)]
struct Corners {
    /// From 0, square, to 1, round.
    round: f64,
    speed: f64,
    goal: f64,
    ticked: Instant,
}

/// How quickly corners turn square or round, in radians a second of a spring that does not
/// swing past: there in about a quarter of a second.
const CORNER_RATE: f64 = std::f64::consts::TAU / 0.3;
const CORNER_SETTLED: f64 = 1e-3;

/// How round a window's corners are drawn now, from 0, square, to 1, and whether they are
/// still turning.
pub fn roundness(window: &Window) -> (f64, bool) {
    data(window)
        .corners
        .get()
        .map_or((1.0, false), |corners| (corners.round, corners.round != corners.goal))
}

struct Arranged {
    command: String,
    step: usize,
    at: Point<i32, Logical>,
    /// The part of the usable area it was put in, which the bar between it and the window
    /// beside it moves.
    part: Part,
}

fn data(window: &Window) -> &WindowData {
    window.user_data().get_or_insert(WindowData::default)
}

/// Where a window being dragged will go if it is let go of where it is, shown under it on
/// the glass menus have.
pub struct SnapPreview {
    pub target: Option<SnapTarget>,
    /// What its glass goes by from frame to frame.
    pub id: Id,
    /// The menus' sheet and edge at the target's size, and whether it was drawn dark.
    pub picture: Option<(Size<i32, Logical>, bool, crate::text::Picture)>,
    /// The part the window being dragged came out of, offered to the others when it is let
    /// go of anywhere else.
    pub vacated: Option<(Output, Part)>,
}

pub struct SnapTarget {
    pub window: Window,
    pub command: &'static str,
    pub rect: Rectangle<i32, Logical>,
}

impl Default for SnapPreview {
    fn default() -> Self {
        Self {
            target: None,
            id: Id::new(),
            picture: None,
            vacated: None,
        }
    }
}

/// How a window was put on the display.
enum Placement {
    Fullscreen,
    Maximized,
    /// In a part of it, by a window command.
    Arranged,
    Free,
}

fn placement_of(window: &Window) -> Placement {
    let (fullscreen, maximized) = match window.underlying_surface() {
        WindowSurface::Wayland(toplevel) => {
            let states = committed_states(toplevel);
            (states.contains(ToplevelState::Fullscreen), states.contains(ToplevelState::Maximized))
        }
        WindowSurface::X11(surface) => (surface.is_fullscreen(), surface.is_maximized()),
    };
    if fullscreen {
        Placement::Fullscreen
    } else if maximized {
        Placement::Maximized
    } else if data(window).arranged.borrow().is_some() {
        Placement::Arranged
    } else {
        Placement::Free
    }
}

/// `rect` moved, and shrunk where it is larger, to lie inside `area`.
fn keep_inside(rect: Rectangle<i32, Logical>, area: Rectangle<i32, Logical>) -> Rectangle<i32, Logical> {
    let width = rect.size.w.min(area.size.w);
    let height = rect.size.h.min(area.size.h);
    let x = rect.loc.x.clamp(area.loc.x, area.loc.x + area.size.w - width);
    let y = rect.loc.y.clamp(area.loc.y, area.loc.y + area.size.h - height);
    Rectangle::new((x, y).into(), (width, height).into())
}

/// What gets the keyboard when a window does.
pub fn key_focus_of(window: &Window) -> KeyFocus {
    match window.underlying_surface() {
        WindowSurface::Wayland(toplevel) => KeyFocus::Wayland(toplevel.wl_surface().clone()),
        WindowSurface::X11(surface) => KeyFocus::X11(surface.clone()),
    }
}

/// A window's title and the identifier of its application.
pub fn window_names(window: &Window) -> (String, String) {
    match window.underlying_surface() {
        WindowSurface::Wayland(toplevel) => with_states(toplevel.wl_surface(), |states| {
            states
                .data_map
                .get::<XdgToplevelSurfaceData>()
                .map(|data| {
                    let data = data.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                    (
                        data.title.clone().unwrap_or_default(),
                        data.app_id.clone().unwrap_or_default(),
                    )
                })
                .unwrap_or_default()
        }),
        WindowSurface::X11(surface) => (surface.title(), surface.class()),
    }
}

/// The identifier of a window's application, without its title: what most callers want,
/// many of them at every frame.
pub fn app_id(window: &Window) -> String {
    match window.underlying_surface() {
        WindowSurface::Wayland(toplevel) => with_states(toplevel.wl_surface(), |states| {
            states
                .data_map
                .get::<XdgToplevelSurfaceData>()
                .and_then(|data| {
                    data.lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .app_id
                        .clone()
                })
                .unwrap_or_default()
        }),
        WindowSurface::X11(surface) => surface.class(),
    }
}

/// Menus and tooltips of X11 programs are windows too, but not ones to list, switch to or arrange.
/// Whether `piece` touches `body` from outside, at an edge or a corner.
fn is_beside(piece: Rectangle<i32, Logical>, body: Rectangle<i32, Logical>) -> bool {
    let around = Rectangle::new(piece.loc - Point::from((1, 1)), piece.size + Size::from((2, 2)));
    !piece.overlaps(body) && around.overlaps(body)
}

pub fn is_managed(window: &Window) -> bool {
    !window
        .x11_surface()
        .is_some_and(smithay::xwayland::X11Surface::is_override_redirect)
}

impl Nekoland {
    /// The output `point` is on, or the main one off them all.
    pub fn output_at(&self, point: Point<f64, Logical>) -> Option<Output> {
        self.space.output_under(point).next().or_else(|| self.space.outputs().next()).cloned()
    }

    /// The output the middle of a window is on, or the main one.
    pub(crate) fn output_of(&self, window: &Window) -> Option<Output> {
        let frame = self.frame(window)?;
        self.output_at((frame.loc + frame.size.downscale(2).to_point()).to_f64())
    }

    /// The part of the output under the pointer that panels leave free, where new windows open.
    pub fn usable_area(&self) -> Option<Rectangle<i32, Logical>> {
        let pointer = self.seat.get_pointer()?.current_location();
        self.usable_area_on(&self.output_at(pointer)?)
    }

    /// The part of `output` that panels leave free; every output has a menu bar, the main
    /// one the Dock as well.
    pub fn usable_area_on(&self, output: &Output) -> Option<Rectangle<i32, Logical>> {
        let geometry = self.space.output_geometry(output)?;
        let zone = layer_map_for_output(output).non_exclusive_zone();
        let mut area = Rectangle::new(geometry.loc + zone.loc, zone.size);
        // The menu bar keeps the top for itself, the Dock the bottom.
        let below_bar = geometry.loc.y + MENU_BAR_HEIGHT;
        if area.loc.y < below_bar {
            area.size.h -= below_bar - area.loc.y;
            area.loc.y = below_bar;
        }
        if self.space.outputs().next() != Some(output) {
            return Some(area);
        }
        // A Dock that hides leaves its edge to windows, as on the Mac.
        let dock = if self.config.dock_autohide {
            0
        } else {
            dock_space(self.config.dock_size)
        };
        match self.config.dock_position {
            DockPosition::Bottom => {
                let above_dock = geometry.loc.y + geometry.size.h - dock;
                if area.loc.y + area.size.h > above_dock {
                    area.size.h = above_dock - area.loc.y;
                }
            }
            DockPosition::Left => {
                let right_of_dock = geometry.loc.x + dock;
                if area.loc.x < right_of_dock {
                    area.size.w -= right_of_dock - area.loc.x;
                    area.loc.x = right_of_dock;
                }
            }
            DockPosition::Right => {
                let left_of_dock = geometry.loc.x + geometry.size.w - dock;
                if area.loc.x + area.size.w > left_of_dock {
                    area.size.w = left_of_dock - area.loc.x;
                }
            }
        }
        Some(area)
    }

    /// Centers a window once its size is known, and gives it the keyboard.
    pub fn place_new_window(&mut self, window: &Window) {
        let size = window.geometry().size;
        // An X11 window is placed when it asks to be shown.
        if window.x11_surface().is_some() || data(window).placed.get() || size.w == 0 || size.h == 0 {
            return;
        }
        data(window).placed.set(true);

        // One that asked to be fullscreen or maximized before it was shown is in place already.
        let free = matches!(placement_of(window), Placement::Free | Placement::Arranged);
        if let Some(area) = self.usable_area().filter(|_| free) {
            let app_id = app_id(window);
            // The launcher opens where it was last dragged to, kept on the screen.
            let dragged = self.launcher_place.filter(|_| app_id == LAUNCHER_APP_ID).map(|place| {
                let x = place.x.clamp(area.loc.x, area.loc.x + (area.size.w - size.w).max(0));
                let y = place.y.clamp(area.loc.y, area.loc.y + (area.size.h - size.h).max(0));
                (x, y)
            });
            let x = if let Some((x, _)) = dragged {
                x
            } else if app_id == SHOT_THUMBNAIL_APP_ID {
                area.loc.x + (area.size.w - size.w - SHOT_THUMBNAIL_GAP).max(0)
            } else {
                area.loc.x + (area.size.w - size.w).max(0) / 2
            };
            // The launcher opens down from a fifth of the way, as its results come; the
            // on-screen keyboard sits at the bottom, over the Dock.
            let y = if let Some((_, y)) = dragged {
                y
            } else if app_id == LAUNCHER_APP_ID {
                area.loc.y + area.size.h / 5
            } else if app_id == KEYBOARD_APP_ID {
                area.loc.y + (area.size.h - size.h - KEYBOARD_GAP).max(0)
            } else if app_id == SHOT_THUMBNAIL_APP_ID {
                area.loc.y + (area.size.h - size.h - SHOT_THUMBNAIL_GAP).max(0)
            } else {
                area.loc.y + (area.size.h - size.h).max(0) / 2
            };
            self.space.map_element(window.clone(), (x, y), false);
            // One larger than the room there is would have its bottom under the Dock: it is
            // asked to fit, as Windows fits a new window to the work area.
            let fitted = Size::from((size.w.min(area.size.w), size.h.min(area.size.h)));
            if let Some(toplevel) = window.toplevel().filter(|_| fitted != size && !has_fixed_size(window)) {
                toplevel.with_pending_state(|pending| pending.size = Some(fitted));
                toplevel.send_pending_configure();
            }
        }
        self.focus_window(window);
        self.motion_open(window);
    }

    /// The launcher grows down as its results come: one dragged low is lifted, so that its
    /// bottom stays above the Dock, unless it is being dragged.
    pub fn keep_launcher_on_screen(&mut self, window: &Window) {
        if self.seat.get_pointer().is_some_and(|pointer| pointer.is_grabbed()) || app_id(window) != LAUNCHER_APP_ID {
            return;
        }
        let (Some(area), Some(at)) = (self.usable_area(), self.space.element_location(window)) else {
            return;
        };
        let lowest = (area.loc.y + area.size.h - window.geometry().size.h).max(area.loc.y);
        if at.y > lowest {
            self.space.map_element(window.clone(), (at.x, lowest), false);
        }
    }

    fn remember_place(&self, window: &Window) {
        let mut restore = data(window).restore.borrow_mut();
        if restore.is_none() {
            if let Some(location) = self.space.element_location(window) {
                *restore = Some(self.with_title(window, Rectangle::new(location, window.geometry().size)));
            }
        }
    }

    /// Whether a Wayland window is Chromium's or an Electron program's: it keeps a clear
    /// margin around its body, as if for a shadow, but draws its corners square and no
    /// shadow there, so the compositor draws them. Each of them keeps V8's snapshot beside
    /// its program.
    // shortcut: one in a sandbox, whose program is not where its path says, is left as it is.
    fn is_chromium(&self, window: &Window) -> bool {
        window.toplevel().is_some()
            && *data(window).chromium.get_or_init(|| {
                self.window_pid(window)
                    .and_then(|pid| std::fs::read_link(format!("/proc/{pid}/exe")).ok())
                    .and_then(|exe| Some(exe.parent()?.join("v8_context_snapshot.bin").exists()))
                    .unwrap_or(false)
            })
    }

    /// Whether the compositor cuts a window's corners, round or square, its program drawing
    /// them square: an X11 program's own window, framed by itself or by the compositor's bar,
    /// unless it draws its shadow itself, and Chromium's.
    pub fn cuts_corners(&self, window: &Window) -> bool {
        match window.underlying_surface() {
            WindowSurface::X11(surface) => {
                crate::frame::is_own_window(surface) && !self.has_shadow_windows(surface)
            }
            WindowSurface::Wayland(_) => self.is_chromium(window),
        }
    }

    /// Whether an X11 program draws a window's shadow in windows of its own around it, as
    /// LINE does through Wine: unmanaged ones, said to be for it, just outside its edges and
    /// none over it, as a menu would be.
    fn has_shadow_windows(&self, surface: &smithay::xwayland::X11Surface) -> bool {
        self.space.elements().filter_map(Window::x11_surface).any(|other| {
            other.is_override_redirect()
                && other.is_transient_for() == Some(surface.window_id())
                && is_beside(other.geometry(), surface.geometry())
        })
    }

    /// The corners of the shadow the compositor draws around a window, as libadwaita draws
    /// GTK's, for one left where it was put that has none of its own: those whose corners it
    /// cuts, Nekoland's alerts that leave theirs to it, and a Wayland program's with no
    /// shadow outside its body.
    pub fn shadow_radius(&self, window: &Window, radius: i32) -> Option<i32> {
        if !matches!(placement_of(window), Placement::Free) {
            return None;
        }
        if self.cuts_corners(window) {
            return Some(radius);
        }
        window.toplevel()?;
        let id = app_id(window);
        if [CONFIRM_APP_ID, LAUNCHER_APP_ID].contains(&id.as_str()) {
            return Some(radius);
        }
        let (bbox, geometry) = (window.bbox(), window.geometry());
        let margin = [
            geometry.loc.x - bbox.loc.x,
            geometry.loc.y - bbox.loc.y,
            bbox.loc.x + bbox.size.w - geometry.loc.x - geometry.size.w,
            bbox.loc.y + bbox.size.h - geometry.loc.y - geometry.size.h,
        ];
        // Less than a shadow: only the clear edges foot and its like are resized by.
        let edge_to_edge = margin.into_iter().max().unwrap_or(0) < OWN_SHADOW_MIN;
        // Their corners are not known: square ones are covered whole.
        (edge_to_edge && id != KEYBOARD_APP_ID && window_names(window).0 != SHOT_OVERLAY_TITLE).then_some(0)
    }

    /// Before each frame: turns the corners the compositor draws toward square or round.
    pub fn refresh_corners(&mut self) {
        let now = Instant::now();
        let windows: Vec<Window> = self.space.elements().cloned().collect();
        for window in windows {
            // Round where it was put, as GTK's are; square only maximized, fullscreen or tiled.
            let goal = if self.cuts_corners(&window) {
                matches!(placement_of(&window), Placement::Free)
            } else {
                window.x11_surface().is_some() || !has_square_corners(&window)
            };
            let goal = f64::from(u8::from(goal));
            let corners = &data(&window).corners;
            let mut next = corners.get().unwrap_or(Corners { round: goal, speed: 0.0, goal, ticked: now });
            next.goal = goal;
            if self.config.animations {
                let seconds = (now - next.ticked).as_secs_f64();
                crate::motion::settle(&mut next.round, &mut next.speed, goal, CORNER_RATE, seconds);
            }
            let settled = (next.round - goal).abs() < CORNER_SETTLED
                && next.speed.abs() < CORNER_SETTLED * CORNER_RATE;
            if !self.config.animations || settled {
                (next.round, next.speed) = (goal, 0.0);
            }
            next.ticked = now;
            corners.set(Some(next));
        }
    }

    /// Takes an arrow key, Return or Esc for the window being moved or resized with the
    /// keyboard: ten points a press, one with Ctrl. Returns whether there is one.
    pub fn keyboard_frame_key(&mut self, sym: Keysym, ctrl: bool) -> bool {
        let Some(frame) = self.keyboard_frame.as_ref() else {
            return false;
        };
        let (window, resize, start) = (frame.window.clone(), frame.resize, frame.start);
        let step = if ctrl { 1 } else { 10 };
        let (dx, dy) = match sym {
            Keysym::Left => (-step, 0),
            Keysym::Right => (step, 0),
            Keysym::Up => (0, -step),
            Keysym::Down => (0, step),
            Keysym::Escape => {
                self.keyboard_frame = None;
                self.reframe(&window, start, false);
                return true;
            }
            _ => {
                // Return, or any other key, keeps it where it is.
                self.keyboard_frame = None;
                return matches!(sym, Keysym::Return | Keysym::KP_Enter | Keysym::space);
            }
        };
        let Some(mut rect) = self.frame(&window).filter(|_| window.alive()) else {
            self.keyboard_frame = None;
            return false;
        };
        if resize {
            let (least, most) = size_limits(&window);
            let limit = |length: i32, least: i32, most: i32| length.max(least.max(1)).min(if most > 0 { most } else { i32::MAX });
            rect.size = Size::from((limit(rect.size.w + dx, least.w, most.w), limit(rect.size.h + dy, least.h, most.h)));
        } else {
            rect.loc += Point::from((dx, dy));
        }
        self.reframe(&window, rect, false);
        true
    }

    /// Forgets the window of a surface whose client is gone.
    pub fn window_closed(&mut self, surface: &WlSurface) {
        let window = self
            .all_windows()
            .find(|window| window.wl_surface().as_deref() == Some(surface))
            .cloned();
        if let Some(window) = window {
            self.forget_window(&window);
        }
    }

    /// Takes a window off the desktop, and passes the keyboard on if it had it.
    pub fn forget_window(&mut self, window: &Window) {
        let had_focus = self.focused_window().as_ref() == Some(window);
        self.agent.forget_window(window);
        self.motion_close(window);
        self.minimized.retain(|(minimized, _)| minimized != window);
        self.workspaces.forget(window);
        self.space.unmap_elem(window);
        if had_focus {
            self.focus_top_window();
        }
        self.repick_pointer();
    }
}

/// How far the pointer goes from where a button went down on a window before what its
/// program asks counts as the start of a drag, not a double-click.
const DRAG_START_DISTANCE: f64 = 4.0;

/// What a window command does besides putting the window in a part of the display.
pub(crate) const OTHER_COMMANDS: [&str; 11] = [
    "restore",
    "minimize",
    "fullscreen",
    "close",
    "restore-or-minimize",
    "display-left",
    "display-right",
    "display-up",
    "display-down",
    "move",
    "resize",
];

/// A window moved or resized with the arrow keys, as Alt+F7 and Alt+F8 start, and where it
/// was, for Esc to put it back.
pub struct KeyboardFrame {
    pub window: Window,
    pub resize: bool,
    start: Rectangle<i32, Logical>,
}

fn mark(window: &Window, arranged: Option<Arranged>, snapped: bool) {
    *data(window).arranged.borrow_mut() = arranged;
    data(window).snapped.set(snapped);
}

/// The step a command given to a window goes on to: the next, when the same command last
/// put the window where it still is, or the first.
fn next_step(window: &Window, command: &str, at: Point<i32, Logical>) -> usize {
    data(window)
        .arranged
        .borrow()
        .as_ref()
        .filter(|last| last.command == command && last.at == at)
        .map_or(0, |last| last.step + 1)
}

/// The tiled states for the sides of `area` that `rect` is against.
fn tiled_states(area: Rectangle<i32, Logical>, rect: Rectangle<i32, Logical>) -> Vec<ToplevelState> {
    let sides = [
        (rect.loc.x == area.loc.x, ToplevelState::TiledLeft),
        (rect.loc.x + rect.size.w == area.loc.x + area.size.w, ToplevelState::TiledRight),
        (rect.loc.y == area.loc.y, ToplevelState::TiledTop),
        (rect.loc.y + rect.size.h == area.loc.y + area.size.h, ToplevelState::TiledBottom),
    ];
    sides.into_iter().filter(|(against, _)| *against).map(|(_, state)| state).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_is_kept_inside_a_display_turned_on_its_side() {
        let rect = |x, y, width, height| Rectangle::<i32, Logical>::new((x, y).into(), (width, height).into());
        let portrait = rect(0, 30, 1440, 2460);
        assert_eq!(keep_inside(rect(1600, 200, 1200, 800), portrait), rect(240, 200, 1200, 800));
        assert_eq!(keep_inside(rect(100, 100, 2400, 1300), portrait), rect(0, 100, 1440, 1300));
        assert_eq!(keep_inside(rect(100, 100, 400, 300), portrait), rect(100, 100, 400, 300));
        assert_eq!(keep_inside(rect(-50, 0, 400, 300), portrait), rect(0, 30, 400, 300));
    }

    #[test]
    fn line_s_shadow_windows_are_beside_it_and_a_menu_over_it_is_not() {
        let rect = |x, y, width, height| Rectangle::<i32, Logical>::new((x, y).into(), (width, height).into());
        // Where LINE puts its window and the shadow around it, in X11's dots.
        let body = rect(2328, 588, 1112, 720);
        assert!(is_beside(rect(2328, 572, 1112, 16), body));
        assert!(is_beside(rect(2312, 572, 16, 16), body));
        assert!(is_beside(rect(3440, 588, 16, 720), body));
        assert!(!is_beside(rect(2400, 600, 200, 300), body));
        assert!(!is_beside(rect(2400, 1300, 200, 300), body));
        assert!(!is_beside(rect(100, 100, 16, 16), body));
    }
}

#[cfg(test)]
mod title_tests {
    use super::title_without_app;

    #[test]
    fn drops_only_the_trailing_app_name() {
        assert_eq!(title_without_app("Cargo.toml (~/Nekoland) - Text Editor", "Text Editor"), "Cargo.toml (~/Nekoland)");
        assert_eq!(title_without_app("Text Editor - notes", "Text Editor"), "Text Editor - notes");
        assert_eq!(title_without_app("Calculator", "Calculator"), "Calculator");
    }
}
