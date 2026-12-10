//! The touchpad's gestures, as the Mac's: three fingers (or four, as set) swiped left or
//! right take the desktops along with them, up open the overview as far as they go, down
//! the windows of the application in front; the thumb and three fingers pinched bring the
//! applications in as far as they go, spread push the windows aside to show the desktop;
//! two fingers in from the right edge bring the Notification Center in; and, when set,
//! three fingers drag. What follows
//! the fingers goes on from where they let go at the speed they had, on to where they were
//! headed or back. Gestures Nekoland does not take, a two-finger pinch among them, go to
//! the window under the pointer, through `pointer-gestures`, for a browser or a picture
//! viewer to zoom with.

use std::collections::VecDeque;

use smithay::{
    backend::input::{
        ButtonState, Event, GestureBeginEvent, GestureEndEvent, GesturePinchUpdateEvent,
        GestureSwipeUpdateEvent, InputBackend,
    },
    input::pointer::{
        GestureHoldBeginEvent, GestureHoldEndEvent, GesturePinchBeginEvent, GesturePinchEndEvent,
        GesturePinchUpdateEvent as PinchUpdate, GestureSwipeBeginEvent, GestureSwipeEndEvent,
        GestureSwipeUpdateEvent as SwipeUpdate, RelativeMotionEvent,
    },
    reexports::calloop::timer::{TimeoutAction, Timer},
    utils::{Logical, Point, SERIAL_COUNTER},
};

use crate::{windows::app_id, Nekoland};

// The touchpad's units are libinput's unaccelerated ones: a thousandth of an inch slowed by
// libinput's 0.297 for touchpads, some 11.7 a millimetre, 10.5 as measured through it on a
// virtual touchpad of 40 a millimetre. The distances and speeds are libadwaita's, made to
// feel as the Mac's touchpads do.

/// How far the fingers go, in the touchpad's units, before what they do is decided from
/// the way they went.
const DECIDE: f64 = 16.0;
/// How far across the fingers go to take the view a whole desktop over, about 35 mm, and
/// how far up to open the overview all the way, about 26 mm.
const DESKTOP_DISTANCE: f64 = 400.0;
const OVERVIEW_DISTANCE: f64 = 300.0;
/// How far past the first or last desktop the view goes with the fingers, at most, in
/// desktops: it gives less the further it is pulled.
const PULL_MOST: f64 = 0.12;
/// Fingers let go faster than this, in the touchpad's units a second, about 50 mm, go on
/// that way however little they went; slower, they go on to whichever is nearer.
const FLICK: f64 = 600.0;
/// How far back the speed the fingers let go at is read from, in milliseconds.
const SPEED_WINDOW: u32 = 80;
/// How far a pinch's fingers come together, or apart, to show the applications or the desktop.
const PINCH_IN: f64 = 0.75;
const SPREAD_OUT: f64 = 1.4;
/// How far, as the log of the pinch's scale, the fingers come together or apart to take the
/// applications all the way in or out: to 0.61 times or 1.65 times as far apart. Before
/// it is a twentieth of that, which way they go is not told.
const PINCH_DISTANCE: f64 = 0.5;
const PINCH_DECIDE: f64 = PINCH_DISTANCE / 20.0;
/// A pinch let go faster than this, in the applications' way in a second, goes on that way:
/// as fast as a flick across.
const PINCH_FLICK: f64 = FLICK / DESKTOP_DISTANCE;

/// What a pinch took hold of, and from how far along.
enum Follows {
    Apps(f64),
    Aside(f64),
}

/// What a swipe was found to be.
enum Swipe {
    /// Not far enough yet to tell, with how far it has gone.
    Undecided(Point<f64, Logical>),
    /// The desktops follow it: where the view was when it started, how far across it went,
    /// and the view's place over the last moments.
    Desktops { from: f64, moved: f64, trail: Trail },
    /// The same in the overview, which goes from one desktop to the next as it lets go.
    DesktopsInOverview { moved: f64 },
    /// The overview opens or closes with it, from how open it was.
    Overview { from: f64, moved: f64, trail: Trail },
    /// Three fingers drag what is under the pointer, its left button held.
    Drag,
    /// The window under the pointer has it.
    Forwarded,
    /// Nothing, until the fingers lift.
    Ignored,
}

enum Pinch {
    /// Thumb and three fingers, not yet far enough to tell which way.
    Undecided,
    /// The applications come in or go out with them, from how far in they were.
    Apps { from: f64, trail: Trail },
    /// The windows go aside to show the desktop, or come back, from how far aside they were.
    Aside { from: f64, trail: Trail },
    /// The applications or the desktop, once, as far as it goes: where they cannot follow,
    /// with animations off, or for the desktop.
    Once { done: bool },
    Forwarded,
}

#[derive(Default)]
pub struct Gestures {
    swipe: Option<(u32, Swipe)>,
    pinch: Option<Pinch>,
    hold: bool,
    /// Three fingers that dragged lifted: the button is let go unless they come back
    /// before this many lifts later, as the Mac's do, to drag on from a new place.
    drag_lifted: Option<u32>,
    lifts: u32,
    /// Two fingers scrolling, from the right edge or not, and when they last did.
    edge: Edge,
    scrolled_at: u32,
}

/// What two fingers scrolling are found to be.
#[derive(Default)]
enum Edge {
    /// Not scrolling, or not yet told.
    #[default]
    Fresh,
    /// Swiping in from the touchpad's right edge to open the Notification Center, or across
    /// it to close it: on which touchpad, from how far across it, and how far in the panel
    /// then was, while it follows them, with where it was over the last moments.
    Following { device: libc::dev_t, from: f64, close: bool, panel: Option<f64>, trail: Trail },
    /// It opened or closed: the rest of the scroll is taken too.
    Done,
    /// Any other scroll, which goes where scrolls go.
    Passed,
}

/// How far across the touchpad the rightmost of two fingers is, at least, to have come in
/// from its edge, once they have gone far enough to scroll; how far across it they then go
/// to open or close the Notification Center; and how long a scroll is still the same one.
const EDGE: f64 = 0.9;
const EDGE_DISTANCE: f64 = 0.12;
const SCROLL_GAP: u32 = 150;
/// How far across the touchpad two fingers go to bring the Notification Center all the
/// way in, some 20 mm, about the overview's; and how fast, in panels a second, they let go
/// to throw it on in or out: about the 50 mm a second of a flick across.
const PANEL_DISTANCE: f64 = 0.2;
const PANEL_FLICK: f64 = 2.5;

/// How long three fingers that dragged can be off the touchpad and drag on.
const DRAG_GRACE: std::time::Duration = std::time::Duration::from_millis(500);
const BTN_LEFT: u32 = 0x110;

/// Where something the fingers move was over the last moments, to tell how fast it went.
#[derive(Default)]
struct Trail(VecDeque<(u32, f64)>);

impl Trail {
    fn push(&mut self, time: u32, at: f64) {
        self.0.push_back((time, at));
        let old = |(then, _): &(u32, f64)| time.wrapping_sub(*then) > SPEED_WINDOW;
        while self.0.len() > 2 && self.0.front().is_some_and(old) {
            self.0.pop_front();
        }
    }

    /// How fast it went as the fingers lifted at `time`, a second: fingers that rested before
    /// lifting had sent nothing since, which is standing still.
    fn speed_at(&mut self, time: u32) -> f64 {
        if let Some(&(_, at)) = self.0.back() {
            self.push(time, at);
        }
        self.speed()
    }

    /// How fast it went, a second; none where it stood still or it is too soon to tell.
    fn speed(&self) -> f64 {
        match (self.0.front(), self.0.back()) {
            (Some((first, from)), Some((last, to))) if last.wrapping_sub(*first) > 0 => {
                (to - from) / f64::from(last.wrapping_sub(*first)) * 1000.0
            }
            _ => 0.0,
        }
    }
}

/// Where the fingers, `pulled` desktops from `from` and going at `speed` desktops a second,
/// take the view at rest: one desktop on, one back, or back where it was.
fn heading(pulled: f64, speed: f64) -> isize {
    let flicked = speed.abs() > FLICK / DESKTOP_DISTANCE;
    let way = if flicked { speed } else { pulled };
    if flicked || pulled.abs() > 0.5 {
        if way > 0.0 {
            1
        } else {
            -1
        }
    } else {
        0
    }
}

/// Whether what opens with the fingers, `at` of the way open and going at `speed` a second,
/// goes on open as they lift: thrown faster than `flick`, the way it was thrown; else, if
/// it was more than half open.
fn settles_open(at: f64, speed: f64, flick: f64) -> bool {
    if speed.abs() > flick {
        speed > 0.0
    } else {
        at >= 0.5
    }
}

/// Where the view is shown with the fingers taking it to `view`, on desktops from 0 to
/// `last`: as far as they go between, past either end less and less.
fn pulled_view(view: f64, last: f64) -> f64 {
    let give = |past: f64| PULL_MOST * (1.0 - 1.0 / (1.0 + past / PULL_MOST / 2.0));
    if view < 0.0 {
        -give(-view)
    } else if view > last {
        last + give(view - last)
    } else {
        view
    }
}

impl Nekoland {
    pub fn swipe_begin<I: InputBackend>(&mut self, event: &I::GestureSwipeBeginEvent, locked: bool) {
        let fingers = event.fingers();
        tracing::debug!("swipe of {fingers} fingers");
        let config = &self.config;
        let ours = [config.swipe_desktops, config.swipe_overview, config.swipe_app_windows];
        let drags = !locked && config.three_finger_drag && fingers == 3;
        let time = event.time_msec();
        // Back in time, three fingers drag on; anything else lets go first.
        let dragging_on = drags && self.gestures.drag_lifted.is_some();
        if !dragging_on {
            self.end_lifted_drag(time);
        }
        let config = &self.config;
        let swipe = if locked {
            Swipe::Ignored
        } else if drags {
            self.gestures.drag_lifted = None;
            if !dragging_on {
                self.press_button(BTN_LEFT, ButtonState::Pressed, time, false);
            }
            Swipe::Drag
        } else if ours.iter().any(|gesture| config.swipe_takes(*gesture, fingers)) {
            Swipe::Undecided(Point::default())
        } else {
            let Some(pointer) = self.seat.get_pointer() else {
                return;
            };
            pointer.gesture_swipe_begin(
                self,
                &GestureSwipeBeginEvent {
                    serial: SERIAL_COUNTER.next_serial(),
                    time: event.time_msec(),
                    fingers,
                },
            );
            Swipe::Forwarded
        };
        self.gestures.swipe = Some((fingers, swipe));
    }

    pub fn swipe_update<I: InputBackend>(&mut self, event: &I::GestureSwipeUpdateEvent) {
        // As far as the fingers went, however fast: what follows them stays under them.
        let delta = event.delta_unaccel();
        let time = event.time_msec();
        let Some((fingers, mut swipe)) = self.gestures.swipe.take() else {
            return;
        };
        if let Swipe::Forwarded = swipe {
            let Some(pointer) = self.seat.get_pointer() else {
                return;
            };
            pointer.gesture_swipe_update(self, &SwipeUpdate { time, delta: event.delta() });
        } else if let Swipe::Drag = swipe {
            // As far as one finger would take the pointer, at the speed set.
            let relative = RelativeMotionEvent { delta: event.delta(), delta_unaccel: delta, utime: event.time() };
            self.move_pointer(&relative, false);
        } else if let Swipe::Undecided(moved) = &mut swipe {
            *moved += delta;
            if moved.x.hypot(moved.y) < DECIDE {
                self.gestures.swipe = Some((fingers, swipe));
                return;
            }
            let moved = *moved;
            swipe = self.decide_swipe(fingers, moved);
            // What took it to be decided moves it too.
            self.move_swipe(&mut swipe, moved, time);
        } else {
            self.move_swipe(&mut swipe, delta, time);
        }
        self.gestures.swipe = Some((fingers, swipe));
    }

    /// What `fingers` that went `moved` so far do, which they then go on doing.
    fn decide_swipe(&mut self, fingers: u32, moved: Point<f64, Logical>) -> Swipe {
        let config = &self.config;
        let takes = |gesture| config.swipe_takes(gesture, fingers);
        let (desktops, overview, app_windows) =
            (takes(config.swipe_desktops), takes(config.swipe_overview), takes(config.swipe_app_windows));
        let open = self.overview.as_ref().is_some_and(|overview| !overview.closing);
        if moved.x.abs() > moved.y.abs() {
            if !desktops || self.apps_shown() {
                return Swipe::Ignored;
            }
            if self.overview.is_some() {
                return Swipe::DesktopsInOverview { moved: 0.0 };
            }
            return match self.hold_view() {
                Some(from) => Swipe::Desktops { from, moved: 0.0, trail: Trail::default() },
                // Without animations, the desktop changes as the fingers lift.
                None => Swipe::DesktopsInOverview { moved: 0.0 },
            };
        }
        let up = moved.y < 0.0;
        // Up opens the overview; down closes it, with either gesture's fingers.
        let opens = up && overview && !open;
        let closes = !up && open && (overview || app_windows);
        let held = if opens || closes {
            self.hold_overview(None)
        } else if !up && app_windows && !open {
            match self.focused_window() {
                Some(window) => self.hold_overview(Some(app_id(&window))),
                None => return Swipe::Ignored,
            }
        } else {
            return Swipe::Ignored;
        };
        match held {
            Some(from) => Swipe::Overview { from, moved: 0.0, trail: Trail::default() },
            None => {
                // Without animations it opens or closes at once.
                if !open && up {
                    self.toggle_overview();
                } else if open {
                    self.close_overview(None);
                } else if let Some(window) = self.focused_window() {
                    self.show_app_windows(&app_id(&window));
                }
                Swipe::Ignored
            }
        }
    }

    fn move_swipe(&mut self, swipe: &mut Swipe, delta: Point<f64, Logical>, time: u32) {
        match swipe {
            Swipe::Undecided(_) | Swipe::Ignored | Swipe::Drag | Swipe::Forwarded => {}
            Swipe::Desktops { from, moved, trail } => {
                // Fingers going left take the view right, to the next desktop, as a page dragged.
                *moved = (*moved - delta.x / DESKTOP_DISTANCE).clamp(-1.0, 1.0);
                let view = *from + *moved;
                trail.push(time, view);
                let last = self.workspaces.count().saturating_sub(1) as f64;
                self.move_held_view(pulled_view(view, last));
            }
            Swipe::DesktopsInOverview { moved } => *moved -= delta.x / DESKTOP_DISTANCE,
            Swipe::Overview { from, moved, trail } => {
                *moved -= delta.y / OVERVIEW_DISTANCE;
                let linear = (*from + *moved).clamp(0.0, 1.0);
                trail.push(time, linear);
                self.move_held_overview(linear);
            }
        }
    }

    pub fn swipe_end<I: InputBackend>(&mut self, event: &I::GestureSwipeEndEvent) {
        let Some((_, swipe)) = self.gestures.swipe.take() else {
            return;
        };
        let cancelled = event.cancelled();
        let time = event.time_msec();
        tracing::debug!("swipe ended{}", if cancelled { ", cancelled" } else { "" });
        // libinput calls a swipe cancelled when a finger lifts before the others, as fingers
        // mostly do: what follows them goes on as from any lifting, as GNOME's does too.
        match swipe {
            Swipe::Undecided(_) | Swipe::Ignored => {}
            Swipe::Drag => {
                self.gestures.lifts = self.gestures.lifts.wrapping_add(1);
                let lift = self.gestures.lifts;
                self.gestures.drag_lifted = Some(lift);
                let timer = Timer::from_duration(DRAG_GRACE);
                let added = self.loop_handle.insert_source(timer, move |_, _, data| {
                    if data.gestures.drag_lifted == Some(lift) {
                        data.end_lifted_drag(time.wrapping_add(DRAG_GRACE.as_millis() as u32));
                    }
                    TimeoutAction::Drop
                });
                if added.is_err() {
                    self.end_lifted_drag(time);
                }
            }
            Swipe::Forwarded => {
                let Some(pointer) = self.seat.get_pointer() else {
                    return;
                };
                pointer.gesture_swipe_end(
                    self,
                    &GestureSwipeEndEvent {
                        serial: SERIAL_COUNTER.next_serial(),
                        time,
                        cancelled,
                    },
                );
            }
            Swipe::Desktops { from, moved, mut trail } => {
                let speed = trail.speed_at(time);                let active = self.workspaces.active;
                let step = heading(from + moved - active as f64, speed);
                self.let_go_view(speed);
                // Past the first or last, it springs back from where it was pulled to.
                if let Some(index) = active.checked_add_signed(step).filter(|_| step != 0) {
                    self.switch_workspace(index);
                }
            }
            Swipe::DesktopsInOverview { moved } => {
                let step = heading(moved, 0.0);
                if step != 0 {
                    self.switch_workspace_by(step);
                }
            }
            Swipe::Overview { from, moved, mut trail } => {
                let at = (from + moved).clamp(0.0, 1.0);
                let open = settles_open(at, trail.speed_at(time), FLICK / OVERVIEW_DISTANCE);
                self.let_go_overview(open);
            }
        }
    }

    /// Two fingers scrolled `horizontal` and `vertical`, or stopped with none: from the
    /// touchpad's right edge in, they open the Notification Center, as the Mac's do, and
    /// across it to the right close it. Returns whether the scroll was taken for that.
    pub fn edge_scroll(&mut self, fingers: bool, horizontal: f64, vertical: f64, time: u32) -> bool {
        let gestures = &mut self.gestures;
        let mut stale = time.wrapping_sub(gestures.scrolled_at) > SCROLL_GAP;
        gestures.scrolled_at = time;
        let stopped = horizontal == 0.0 && vertical == 0.0;
        let off = !fingers || !self.config.swipe_notification_center;
        if let Edge::Following { device, from, panel: Some(start), trail, .. } = &mut gestures.edge {
            // Fingers held still a while and moving again: on from where they and it are now.
            if stale && !stopped && !off {
                *from = crate::touchpad::fingers_across(*device).unwrap_or(*from);
                *start = trail.0.back().map_or(*start, |&(_, at)| at);
                stale = false;
            }
        }
        // A scroll that stops, or a new one, is told anew; what followed it goes on.
        if off || stopped || stale {
            let was = std::mem::take(&mut gestures.edge);
            let taken = matches!(was, Edge::Following { .. } | Edge::Done);
            if let Edge::Following { mut trail, panel: Some(_), .. } = was {
                let at = trail.0.back().map_or(0.0, |&(_, at)| at);
                let speed = trail.speed_at(time);
                let open = settles_open(at, speed, PANEL_FLICK);
                tracing::debug!("two fingers let the Notification Center go {}", if open { "in" } else { "out" });
                self.let_go_notification_center(open, speed);
            }
            if off || stopped {
                return stopped && taken;
            }
        }
        if let Edge::Fresh = self.gestures.edge {
            let close = self.menu_bar.notification_center().is_some();
            let from_edge = |[a, b]: [f64; 2]| close || a.max(b) >= EDGE;
            self.gestures.edge = match crate::touchpad::two_fingers() {
                Some((device, at)) if horizontal.abs() > vertical.abs() && from_edge(at) => {
                    // With animations off it opens or closes once they have gone far enough.
                    let panel = self.hold_notification_center();
                    Edge::Following { device, from: (at[0] + at[1]) / 2.0, close, panel, trail: Trail::default() }
                }
                _ => Edge::Passed,
            };
        }
        let gestures = &mut self.gestures;
        match &mut gestures.edge {
            Edge::Fresh | Edge::Passed => false,
            Edge::Done => true,
            Edge::Following { device, from, close, panel, trail } => {
                // Fingers going left bring it in, right take it out.
                let moved = crate::touchpad::fingers_across(*device).map_or(0.0, |at| at - *from);
                if let Some(start) = *panel {
                    let at = (start - moved / PANEL_DISTANCE).clamp(0.0, 1.0);
                    trail.push(time, at);
                    self.move_held_notification_center(at);
                } else if (*close && moved > EDGE_DISTANCE) || (!*close && moved < -EDGE_DISTANCE) {
                    let close = *close;
                    gestures.edge = Edge::Done;
                    tracing::debug!("two fingers {} the Notification Center", if close { "closed" } else { "opened" });
                    self.toggle_notification_center();
                }
                true
            }
        }
    }

    /// Lets go of what three fingers dragged and lifted from, if they did.
    pub fn end_lifted_drag(&mut self, time: u32) {
        if self.gestures.drag_lifted.take().is_some() {
            self.press_button(BTN_LEFT, ButtonState::Released, time, false);
        }
    }

    pub fn pinch_begin<I: InputBackend>(&mut self, event: &I::GesturePinchBeginEvent, locked: bool) {
        let fingers = event.fingers();
        tracing::debug!("pinch of {fingers} fingers");
        let ours = fingers >= 4 && (self.config.pinch_apps || self.config.spread_desktop);
        self.gestures.pinch = if locked {
            None
        } else if ours {
            Some(Pinch::Undecided)
        } else {
            let Some(pointer) = self.seat.get_pointer() else {
                return;
            };
            pointer.gesture_pinch_begin(
                self,
                &GesturePinchBeginEvent {
                    serial: SERIAL_COUNTER.next_serial(),
                    time: event.time_msec(),
                    fingers,
                },
            );
            Some(Pinch::Forwarded)
        };
    }

    pub fn pinch_update<I: InputBackend>(&mut self, event: &I::GesturePinchUpdateEvent) {
        let (scale, time) = (event.scale(), event.time_msec());
        // Together is in, apart out, as much one way as the other.
        let closer = -scale.max(1e-3).ln();
        if let Some(Pinch::Undecided) = self.gestures.pinch {
            if closer.abs() < PINCH_DECIDE {
                return;
            }
            self.gestures.pinch = Some(self.decide_pinch(closer > 0.0));
        }
        match &mut self.gestures.pinch {
            None | Some(Pinch::Undecided | Pinch::Once { done: true }) => {}
            Some(Pinch::Apps { from, trail }) => {
                let linear = (*from + closer / PINCH_DISTANCE).clamp(0.0, 1.0);
                trail.push(time, linear);
                self.move_held_overview(linear);
            }
            Some(Pinch::Aside { from, trail }) => {
                let aside = (*from - closer / PINCH_DISTANCE).clamp(0.0, 1.0);
                trail.push(time, aside);
                self.move_held_aside(aside);
            }
            Some(Pinch::Forwarded) => {
                let Some(pointer) = self.seat.get_pointer() else {
                    return;
                };
                pointer.gesture_pinch_update(
                    self,
                    &PinchUpdate {
                        time: event.time_msec(),
                        delta: event.delta(),
                        scale: event.scale(),
                        rotation: event.rotation(),
                    },
                );
            }
            Some(Pinch::Once { done: false }) => {
                if (PINCH_IN..=SPREAD_OUT).contains(&scale) {
                    return;
                }
                self.gestures.pinch = Some(Pinch::Once { done: true });
                if scale < PINCH_IN {
                    self.pinched_in();
                } else {
                    self.spread_out();
                }
            }
        }
    }

    /// What thumb and three fingers coming together, or going apart, then do: take the
    /// applications in or out with them, or the windows aside and back, where they can;
    /// else what they do once far enough.
    fn decide_pinch(&mut self, together: bool) -> Pinch {
        tracing::debug!("pinch {}", if together { "in" } else { "out" });
        let config = &self.config;
        let (pinch_apps, spread_desktop) = (config.pinch_apps, config.spread_desktop);
        let held = if self.apps_shown() {
            // Apart, the applications go; together, nothing more.
            (!together && pinch_apps).then(|| self.hold_apps().map(Follows::Apps)).flatten()
        } else if together && self.windows_going_aside() {
            spread_desktop.then(|| self.hold_aside().map(Follows::Aside)).flatten()
        } else if together {
            // The windows Show Desktop put in the Dock come back once, as before.
            let minimized = !self.desktop_shown.is_empty() && spread_desktop;
            (pinch_apps && !minimized).then(|| self.hold_apps().map(Follows::Apps)).flatten()
        } else {
            (spread_desktop && self.overview.is_none()).then(|| self.hold_aside().map(Follows::Aside)).flatten()
        };
        match held {
            Some(Follows::Apps(from)) => Pinch::Apps { from, trail: Trail::default() },
            Some(Follows::Aside(from)) => Pinch::Aside { from, trail: Trail::default() },
            None => Pinch::Once { done: false },
        }
    }

    /// The thumb and three fingers came together far enough, where nothing follows them:
    /// the windows back, from aside or the Dock, or the applications, as Launchpad.
    fn pinched_in(&mut self) {
        if self.windows_going_aside() && self.config.spread_desktop {
            self.put_windows_aside(false);
        } else if !self.desktop_shown.is_empty() && self.config.spread_desktop {
            self.toggle_show_desktop();
        } else if self.config.pinch_apps && !self.apps_shown() {
            self.show_apps("");
        }
    }

    /// The thumb and three fingers spread far enough: the applications go, or the windows
    /// aside, to show the desktop.
    fn spread_out(&mut self) {
        if self.apps_shown() {
            if self.config.pinch_apps {
                self.close_overview(None);
            }
        } else if self.config.spread_desktop && self.overview.is_none() {
            self.put_windows_aside(true);
        }
    }

    pub fn pinch_end<I: InputBackend>(&mut self, event: &I::GesturePinchEndEvent) {
        let time = event.time_msec();
        match self.gestures.pinch.take() {
            Some(Pinch::Forwarded) => {
                let Some(pointer) = self.seat.get_pointer() else {
                    return;
                };
                pointer.gesture_pinch_end(
                    self,
                    &GesturePinchEndEvent {
                        serial: SERIAL_COUNTER.next_serial(),
                        time,
                        cancelled: event.cancelled(),
                    },
                );
            }
            // Cancelled or not, as a swipe's: fingers mostly lift one by one.
            Some(Pinch::Apps { mut trail, .. }) => {
                let at = trail.0.back().map_or(0.0, |&(_, at)| at);
                let speed = trail.speed_at(time);
                let open = settles_open(at, speed, PINCH_FLICK);
                tracing::debug!("pinch let go at {at:.2}, {speed:.2}/s: {}", if open { "in" } else { "out" });
                self.let_go_overview(open);
            }
            Some(Pinch::Aside { mut trail, .. }) => {
                let at = trail.0.back().map_or(0.0, |&(_, at)| at);
                let speed = trail.speed_at(time);
                self.let_go_aside(settles_open(at, speed, PINCH_FLICK), speed);
            }
            _ => {}
        }
    }

    /// Fingers resting on the touchpad, which a window may take to stop scrolling with.
    pub fn hold_begin<I: InputBackend>(&mut self, event: &I::GestureHoldBeginEvent, locked: bool) {
        self.gestures.hold = !locked;
        if locked {
            return;
        }
        let Some(pointer) = self.seat.get_pointer() else {
            return;
        };
        pointer.gesture_hold_begin(
            self,
            &GestureHoldBeginEvent {
                serial: SERIAL_COUNTER.next_serial(),
                time: event.time_msec(),
                fingers: event.fingers(),
            },
        );
    }

    pub fn hold_end<I: InputBackend>(&mut self, event: &I::GestureHoldEndEvent) {
        if !std::mem::take(&mut self.gestures.hold) {
            return;
        }
        let Some(pointer) = self.seat.get_pointer() else {
            return;
        };
        pointer.gesture_hold_end(
            self,
            &GestureHoldEndEvent {
                serial: SERIAL_COUNTER.next_serial(),
                time: event.time_msec(),
                cancelled: event.cancelled(),
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fingers_let_go_slowly_go_to_the_nearer_desktop() {
        assert_eq!(heading(0.3, 0.1), 0);
        assert_eq!(heading(0.6, 0.1), 1);
        assert_eq!(heading(-0.7, -0.2), -1);
    }

    #[test]
    fn a_flick_goes_on_however_little_it_went() {
        assert_eq!(heading(0.1, 2.0), 1);
        assert_eq!(heading(-0.05, -2.5), -1);
        // Thrown back, it goes back, though it was past halfway.
        assert_eq!(heading(0.7, -2.0), -1);
        // A desktop and a quarter a second, 500 units, is not yet thrown.
        assert_eq!(heading(0.1, 1.25), 0);
    }

    #[test]
    fn what_opens_goes_on_the_way_it_was_thrown_or_to_the_nearer_end() {
        let flick = FLICK / OVERVIEW_DISTANCE;
        assert!(settles_open(0.6, 0.0, flick));
        assert!(!settles_open(0.4, 0.5, flick));
        assert!(settles_open(0.1, 3.0, flick));
        assert!(!settles_open(0.9, -3.0, flick));
    }

    #[test]
    fn three_finger_drag_moves_swipes_of_three_to_four() {
        let mut config = crate::config::Config::default();
        assert!(config.swipe_takes(crate::config::Fingers::Three, 3));
        config.three_finger_drag = true;
        assert!(!config.swipe_takes(crate::config::Fingers::Three, 3));
        assert!(config.swipe_takes(crate::config::Fingers::Three, 4));
        assert!(config.swipe_takes(crate::config::Fingers::Four, 4));
        assert!(!config.swipe_takes(crate::config::Fingers::Off, 4));
    }

    #[test]
    fn past_the_ends_the_view_gives_less_and_less() {
        assert_eq!(pulled_view(0.4, 3.0), 0.4);
        let little = pulled_view(-0.05, 3.0);
        let more = pulled_view(-0.5, 3.0);
        let most = pulled_view(-10.0, 3.0);
        assert!(little < 0.0 && more < little && most < more);
        assert!(most > -PULL_MOST);
        assert!(pulled_view(3.5, 3.0) > 3.0 && pulled_view(3.5, 3.0) < 3.0 + PULL_MOST);
    }

    #[test]
    fn the_speed_is_read_from_the_last_moments() {
        let mut trail = Trail::default();
        // Slow at first, then half a desktop in 50 ms.
        trail.push(0, 0.0);
        trail.push(200, 0.05);
        trail.push(250, 0.3);
        trail.push(300, 0.55);
        assert!((trail.speed() - 5.0).abs() < 1e-9, "{}", trail.speed());
        assert_eq!(Trail::default().speed(), 0.0);
        // Rested a while before lifting: standing still.
        assert_eq!(trail.speed_at(500), 0.0);
    }

    #[test]
    fn fingers_lifted_as_they_go_keep_their_speed() {
        let mut trail = Trail::default();
        trail.push(0, 0.0);
        trail.push(40, 0.2);
        assert!((trail.speed_at(50) - 4.0).abs() < 1e-9, "{}", trail.speed());
    }
}
