//! The overview, after Mission Control: the windows of the desktop spread apart where
//! they are, each named, under a bar that lists the desktops.

use std::time::{Duration, Instant};

use smithay::{
    backend::renderer::element::{solid::SolidColorBuffer, Id},
    desktop::Window,
    input::keyboard::Keysym,
    utils::{IsAlive, Logical, Point, Rectangle, Size},
};

use crate::{
    appgrid::AppGrid,
    glass::Tier,
    menubar::{text_size, Command, Entry, Overlay, MENU_BAR_HEIGHT},
    motion::lerp,
    text::{self, Picture},
    windows::{is_managed, window_names},
    Nekoland,
};

mod bar;
mod layout;
mod pointer;

pub(crate) use bar::*;

const DURATION: Duration = Duration::from_millis(240);
/// How dark the wallpaper gets behind the windows.
const DIM: f32 = 0.25;
/// Kept free under the desktops' bar, closed or opened up.
const BAR_GAP: i32 = 16;
const NAME_PADDING: i32 = 12;
const NAME_GAP: i32 = 8;
const NAME_PILL: i32 = 24;
/// How much of the screen's width a desktop's picture is in the opened-up bar: a tenth,
/// on a screen of any size, as the Mac's is the same share of any of its screens.
const THUMBNAIL_SHARE: i32 = 10;
/// Kept free at each end of the bar.
const BAR_EDGE: i32 = 48;
/// How far the add button stays in from the right edge.
const ADD_MARGIN: i32 = 24;
const THUMBNAIL_GAP: i32 = 32;
const EXPANDED_PADDING: i32 = 12;
const LABEL_HEIGHT: i32 = 24;
/// How fast a desktop glides to its place in the bar, as a spring's rate.
const BAR_GLIDE_RATE: f64 = 16.0;
/// The add button: a desktop's picture this much of the size of the others.
const ADD_SIZE: f64 = 0.62;
/// How dark the wallpaper is on the add button, under its plus.
const ADD_DIM: f64 = 0.45;
/// Around a desktop's picture on its frame, for the ring of the one shown.
const FRAME_MARGIN: i32 = 6;
/// How fast the bar opens up and closes, as springs' rates: it gets out of the way quicker
/// than it comes.
const BAR_OPEN_RATE: f64 = 30.0;
const BAR_CLOSE_RATE: f64 = 45.0;
/// How little the bar's spring is damped as it opens: it swings past and back, as a
/// phone's Dock does coming in.
const BAR_OPEN_DAMPING: f64 = 0.55;
/// How long the applications come in before the bar starts to open up over them.
const BAR_AFTER_APPS: Duration = Duration::from_millis(150);
/// How long the menu bar's content takes to slide up off the screen as the overview opens;
/// the desktops' names come in over its second half.
const MENU_SLIDE: Duration = Duration::from_millis(160);
/// How long the bar closes before the applications start to leave, by when most of it has.
const APPS_AFTER_BAR: Duration = Duration::from_millis(80);
const CLOSE_SIZE: i32 = 22;
/// How far the pointer moves with a button down before a click becomes a drag.
const DRAG_THRESHOLD: f64 = 6.0;
/// How wide a window being dragged gets over the desktops' bar, to show where it goes.
const DRAGGED_OVER_BAR_WIDTH: i32 = 160;
const MARGIN: i32 = 48;
/// Kept free around every window, for the name under it and to tell them apart.
const GAP: i32 = 64;
pub const ICON_SIZE: i32 = 56;
/// What the icon and the name take up below a window's bottom edge.
const BADGE_ROOM: i32 = 72;
/// How far two overlapping windows are moved apart in one pass.
const SPREAD_STEP: f64 = 12.0;
const SPREAD_PASSES: usize = 400;

pub struct Slot {
    pub window: Window,
    /// Where the window is on the desktop.
    pub from: Rectangle<i32, Logical>,
    /// Where it sits in the overview, and where when the desktops' bar is opened up and
    /// the windows make room for it.
    to: Rectangle<i32, Logical>,
    to_open: Rectangle<i32, Logical>,
    /// Where it is drawn right now, between the two.
    pub now: Rectangle<i32, Logical>,
    /// The application's icon and name.
    pub badge: Option<Picture>,
}

#[derive(Clone, Copy)]
pub(crate) enum BarAction {
    Switch(usize),
    /// A desktop's name under its picture, which is renamed where it is, as on Windows.
    Rename(usize),
    Add,
}

/// A desktop's name being typed in the bar.
pub(crate) struct Naming {
    index: usize,
    text: String,
    /// Whether the name is still all chosen, as when renaming starts, so that typing
    /// replaces it, as on Windows.
    chosen: bool,
    /// What the input method is composing, and what it offers to choose from.
    preedit: String,
    pub ime_focused: bool,
    candidates: Option<(crate::ime::Candidates, Picture)>,
    candidates_id: Id,
}

impl Naming {
    fn insert(&mut self, typed: &str) {
        if std::mem::take(&mut self.chosen) {
            self.text.clear();
        }
        self.text.push_str(typed);
    }
}

/// A desktop being dragged along the opened-up bar to another place.
struct DesktopDrag {
    index: usize,
    start: Point<f64, Logical>,
    /// How far from its picture's left edge it was taken, and where the pointer is now.
    grab: f64,
    x: f64,
    moving: bool,
}

pub struct BarItem {
    pub rect: Rectangle<i32, Logical>,
    action: BarAction,
}

/// A window being dragged in the overview, by the slot it is in.
struct Drag {
    slot: usize,
    start: Point<f64, Logical>,
    /// Where in the window it was taken, as a fraction of its size.
    grab: (f64, f64),
    moving: bool,
}

/// The desktops' bar, which takes the menu bar's place in the overview: closed, a strip of
/// their names as tall as the menu bar; opened up, the same glass grown down over pictures
/// of them. And where things are on each.
#[derive(Default)]
struct SpacesBar {
    /// The screen the bar is on.
    area: Rectangle<i32, Logical>,
    /// The names, without the glass under them.
    strip: Option<Picture>,
    /// The glass's tint, as tall as the bar opened up and shown as far as it has come.
    expanded: Option<Picture>,
    /// Nothing, to put the bar's glass under: its tint is drawn apart from it, short of
    /// the menu bar's content while that is still sliding away with a tint of its own.
    clear: Option<Picture>,
    strip_items: Vec<BarItem>,
    expanded_items: Vec<BarItem>,
    /// Where each desktop's live picture goes when the bar is opened up.
    thumbnails: Vec<Rectangle<i32, Logical>>,
    /// What goes around each: the ring of the one shown, and its name under it.
    frames: Vec<Picture>,
    /// The add button, which shows the wallpaper under its plus, and the plus.
    add: Rectangle<i32, Logical>,
    plus: Option<Picture>,
    /// The button that takes a desktop away, shown on the one the pointer is on.
    close: Option<Picture>,
    /// How far along the row of pictures is scrolled, when they do not all fit.
    scroll: f64,
    /// How far along it can be.
    scroll_end: f64,
    /// Whether a desktop's own wallpaper was still being read: the bar is drawn again until
    /// it is.
    waiting: bool,
}

struct BarColors {
    ink: (f64, f64, f64),
    on_ink: (f64, f64, f64),
    tint: (f64, f64, f64, f64),
}

pub struct Overview {
    started: Instant,
    pub(crate) closing: bool,
    /// The windows, bottom of the stack first, and the desktop they are on.
    pub slots: Vec<Slot>,
    desktop: usize,
    /// The windows of the desktops left, by desktop, while the view slides past them.
    pub passing: Vec<(usize, Vec<Slot>)>,
    pub dim: SolidColorBuffer,
    bar: SpacesBar,
    /// How far the desktops' bar is opened up, 0 to 1, how fast, and whether it is opening.
    expansion: f64,
    expansion_speed: f64,
    /// The same as it is drawn: a little past 1 while the bar swings at the end of its way.
    swing: f64,
    /// How much the desktops' names showed on the strip when the overview began to close,
    /// so that they only fade from there and do not come back as the bar closes.
    names_at_close: f64,
    /// How far the menu bar's content is off the screen, set once a frame: what is drawn
    /// by it is cut at one height, which reading the clock again for each would not give.
    menu_away: f64,
    expanding: bool,
    last_tick: Instant,
    strip_id: Id,
    expanded_id: Id,
    glass_id: Id,
    /// Where each desktop is along the opened-up bar on its way to its place, how fast,
    /// and what names its frame from one frame to the next.
    glides: Vec<(f64, f64, Id)>,
    drag: Option<Drag>,
    desktop_drag: Option<DesktopDrag>,
    /// How far along the bar's pictures are scrolled, once scrolled; till then, as far as
    /// shows the desktop shown.
    bar_scroll: Option<f64>,
    /// The desktop being renamed, and what is typed for it so far.
    pub(crate) renaming: Option<Naming>,
    /// The desktop in the opened-up bar the pointer is on, which shows its close button.
    hovered_desktop: Option<usize>,
    /// The slot under the pointer.
    pub hovered: Option<usize>,
    /// The four sides of the outline around it.
    pub outline: [Id; 4],
    /// The applications, shown in place of the windows.
    pub apps: Option<AppGrid>,
    /// Whether the overview came up with the applications, whose own glass covers the
    /// wallpaper: it is then not dimmed under them, which would blur it anew every frame.
    pub(crate) under_apps: bool,
    /// Only this application's windows, as the Dock's 顯示所有視窗 asks.
    only: Option<String>,
    /// How far open fingers on the touchpad hold it, 0 to 1 before easing, in place of the
    /// time since it started.
    held: Option<f64>,
}

impl Overview {
    /// The slot of the window being dragged, which is drawn over the others.
    pub fn dragged(&self) -> Option<usize> {
        self.drag
            .as_ref()
            .filter(|drag| drag.moving)
            .map(|drag| drag.slot)
    }

    /// 0 on the desktop, 1 in the overview, eased.
    pub fn progress(&self) -> f64 {
        let linear = self.linear();
        linear * linear * (3.0 - 2.0 * linear)
    }

    /// How far the applications in it are in, from 1 down to 0, while they go with it
    /// rather than on their own: as it closes, or as fingers hold it.
    pub fn leaving(&self) -> Option<f64> {
        (self.closing || self.held.is_some()).then(|| self.progress())
    }

    /// 0 on the desktop, 1 in the overview, before easing.
    fn linear(&self) -> f64 {
        if let Some(held) = self.held {
            return held;
        }
        let linear = (self.started.elapsed().as_secs_f64() / DURATION.as_secs_f64()).clamp(0.0, 1.0);
        if self.closing {
            1.0 - linear
        } else {
            linear
        }
    }

    /// Whether the desktops' bar is opening up or closing, with the pointer at `pos`.
    fn update_expanding(
        &mut self,
        pos: Point<f64, Logical>,
        output: Rectangle<i32, Logical>,
        settled: bool,
        dragging: bool,
    ) {
        let y = pos.y - f64::from(output.loc.y);
        // With the applications shown in the overview, the bar stays open over them; shown
        // any other way, it is not there.
        let apps = self.apps.as_ref();
        if self.closing || apps.is_some_and(|apps| apps.style() != crate::config::AppsView::Overview) {
            self.expanding = false;
        } else if dragging
            || self.renaming.is_some()
            || self.desktop_drag.as_ref().is_some_and(|drag| drag.moving)
            || (settled && y < f64::from(MENU_BAR_HEIGHT))
        {
            self.expanding = true;
        } else if let Some(apps) = apps {
            // Over the applications it opens up once they have mostly come in.
            self.expanding = apps.shown_for().is_some_and(|shown| shown >= BAR_AFTER_APPS);
        } else if y > f64::from(expanded_height(output) + 8) || !settled {
            self.expanding = false;
        }
    }

    /// Swings the desktops' bar on toward open or closed, and glides each desktop's picture
    /// along it toward its place, by the time since the last frame.
    fn move_bar(&mut self, animations: bool) {
        let now = Instant::now();
        let seconds = now.duration_since(self.last_tick).as_secs_f64();
        self.last_tick = now;
        let (goal, rate) = if self.expanding {
            (1.0, BAR_OPEN_RATE)
        } else {
            (0.0, BAR_CLOSE_RATE)
        };
        if animations {
            // A frame late by much is not taken as a jump.
            let seconds = seconds.min(0.05);
            let (swing, speed) = (&mut self.swing, &mut self.expansion_speed);
            if self.expanding {
                crate::motion::swing(swing, speed, goal, rate, BAR_OPEN_DAMPING, seconds);
            } else {
                crate::motion::settle(swing, speed, goal, rate, seconds);
            }
        }
        if !animations || ((self.swing - goal).abs() < 0.002 && self.expansion_speed.abs() < 0.05) {
            (self.swing, self.expansion_speed) = (goal, 0.0);
        }
        self.swing = self.swing.max(0.0);
        self.expansion = self.swing.min(1.0);

        for ((x, speed, _), place) in self.glides.iter_mut().zip(&self.bar.thumbnails) {
            let goal = f64::from(place.loc.x);
            if animations && seconds < 0.1 {
                crate::motion::settle(x, speed, goal, BAR_GLIDE_RATE, seconds);
            }
            if !animations || seconds >= 0.1 || ((*x - goal).abs() < 0.3 && speed.abs() < 1.0) {
                (*x, *speed) = (goal, 0.0);
            }
        }
    }

    /// A window being dragged follows the pointer, and shrinks over the bar.
    fn follow_drag(&mut self, pointer: Option<Point<f64, Logical>>, output: Option<Rectangle<i32, Logical>>) {
        if let (Some(drag), Some(pos)) = (self.drag.as_ref().filter(|drag| drag.moving), pointer) {
            if let Some(slot) = self.slots.get_mut(drag.slot) {
                let over_bar =
                    output.is_some_and(|output| pos.y < f64::from(output.loc.y + expanded_height(output)));
                let size = if over_bar {
                    let height = DRAGGED_OVER_BAR_WIDTH * slot.to.size.h / slot.to.size.w.max(1);
                    Size::from((DRAGGED_OVER_BAR_WIDTH, height.max(1)))
                } else {
                    slot.now.size
                };
                let loc = Point::from((
                    pos.x - drag.grab.0 * f64::from(size.w),
                    pos.y - drag.grab.1 * f64::from(size.h),
                ));
                slot.now = Rectangle::new(loc.to_i32_round(), size);
            }
        }
    }
}

/// Moves overlapping windows apart, then shrinks the lot to fit `area`, so that every
/// window ends up near where it was. The result is in the order of `windows`.
fn spread(
    windows: &[Rectangle<i32, Logical>],
    area: Rectangle<i32, Logical>,
) -> Vec<Rectangle<i32, Logical>> {
    // Centers, and half sizes with the gap around them.
    let mut centers: Vec<(f64, f64)> = windows
        .iter()
        .map(|rect| {
            (
                f64::from(rect.loc.x) + f64::from(rect.size.w) / 2.0,
                f64::from(rect.loc.y) + f64::from(rect.size.h) / 2.0,
            )
        })
        .collect();
    let halves: Vec<(f64, f64)> = windows
        .iter()
        .map(|rect| {
            (
                f64::from(rect.size.w + GAP) / 2.0,
                f64::from(rect.size.h + GAP) / 2.0,
            )
        })
        .collect();

    let (width, height) = (f64::from(area.size.w.max(1)), f64::from(area.size.h.max(1)));
    for _ in 0..SPREAD_PASSES {
        let mut moved = false;
        for i in 0..centers.len() {
            for j in i + 1..centers.len() {
                let (dx, dy) = (centers[i].0 - centers[j].0, centers[i].1 - centers[j].1);
                if dx.abs() >= halves[i].0 + halves[j].0 || dy.abs() >= halves[i].1 + halves[j].1 {
                    continue;
                }
                // Parted in proportion to the area, so that a wide screen fills sideways
                // before it stacks. Windows right on top of each other have no direction
                // to part in; each pair gets its own.
                let (nx, ny) = (dx / width, dy / height);
                let length = nx.hypot(ny);
                let (ux, uy) = if length < 1e-3 {
                    let angle = (i * 7 + j * 3) as f64;
                    (angle.cos(), angle.sin())
                } else {
                    (nx / length, ny / length)
                };
                let (step_x, step_y) = (ux * SPREAD_STEP * width / height, uy * SPREAD_STEP);
                centers[i].0 += step_x;
                centers[i].1 += step_y;
                centers[j].0 -= step_x;
                centers[j].1 -= step_y;
                moved = true;
            }
        }
        if !moved {
            break;
        }
    }

    let bounds =
        centers
            .iter()
            .zip(&halves)
            .fold(None, |bounds: Option<(f64, f64, f64, f64)>, (center, half)| {
                let (left, top, right, bottom) = (
                    center.0 - half.0,
                    center.1 - half.1,
                    center.0 + half.0,
                    center.1 + half.1,
                );
                Some(match bounds {
                    None => (left, top, right, bottom),
                    Some(b) => (b.0.min(left), b.1.min(top), b.2.max(right), b.3.max(bottom)),
                })
            });
    let Some((left, top, right, bottom)) = bounds else {
        return Vec::new();
    };
    let scale = f64::min(
        f64::from(area.size.w) / (right - left).max(1.0),
        f64::from(area.size.h) / (bottom - top).max(1.0),
    )
    .min(1.0);
    let (bounds_x, bounds_y) = ((left + right) / 2.0, (top + bottom) / 2.0);
    let (area_x, area_y) = (
        f64::from(area.loc.x) + f64::from(area.size.w) / 2.0,
        f64::from(area.loc.y) + f64::from(area.size.h) / 2.0,
    );

    windows
        .iter()
        .zip(&centers)
        .map(|(window, center)| {
            let size = Size::<i32, Logical>::from((
                (f64::from(window.size.w) * scale).round() as i32,
                (f64::from(window.size.h) * scale).round() as i32,
            ));
            let loc = Point::from((
                (area_x + (center.0 - bounds_x) * scale - f64::from(size.w) / 2.0).round() as i32,
                (area_y + (center.1 - bounds_y) * scale - f64::from(size.h) / 2.0).round() as i32,
            ));
            Rectangle::new(loc, size)
        })
        .collect()
}

impl Nekoland {
    pub fn toggle_overview(&mut self) {
        match &self.overview {
            Some(overview) if overview.closing => {}
            Some(_) => self.close_overview(None),
            None => self.open_overview(None),
        }
    }

    /// The overview of only `app_id`'s windows, as the Mac's App Exposé.
    pub fn show_app_windows(&mut self, app_id: &str) {
        if self.overview.is_none() {
            self.open_overview(Some(app_id.to_string()));
        }
    }

    /// Fingers on the touchpad take hold of the overview: opening it, of only `only`'s
    /// windows when given, or as it is when already open. How far open it then is, before
    /// easing; none with animations off, or while the applications are shown.
    pub fn hold_overview(&mut self, only: Option<String>) -> Option<f64> {
        self.hold(|nekoland| nekoland.open_overview(only), false)
    }

    /// The same for the applications, as fingers pinching show them or put them away; none
    /// while the overview's windows are shown.
    pub fn hold_apps(&mut self) -> Option<f64> {
        self.hold(|nekoland| nekoland.show_apps(""), true)
    }

    fn hold(&mut self, open: impl FnOnce(&mut Self), apps: bool) -> Option<f64> {
        if !self.config.animations {
            return None;
        }
        if self.overview.is_none() {
            open(self);
            if let Some(overview) = &mut self.overview {
                overview.held = Some(0.0);
            }
        }
        let overview = self.overview.as_mut().filter(|overview| overview.apps.is_some() == apps)?;
        let linear = overview.linear();
        overview.held = Some(linear);
        overview.closing = false;
        Some(linear)
    }

    /// Opens the overview held as far as the fingers have taken it, 0 to 1.
    pub fn move_held_overview(&mut self, linear: f64) {
        if let Some(overview) = self.overview.as_mut().filter(|overview| overview.held.is_some()) {
            overview.held = Some(linear.clamp(0.0, 1.0));
        }
    }

    /// The fingers let go of the overview: it goes on from where they left it, open or closed.
    pub fn let_go_overview(&mut self, open: bool) {
        let Some(linear) = self.overview.as_mut().and_then(|overview| overview.held.take()) else {
            return;
        };
        if open {
            // As when it opens: what is typed starts a search.
            self.set_keyboard_focus(None);
        } else {
            self.close_overview(None);
        }
        if let Some(overview) = &mut self.overview {
            let done = if open { linear } else { 1.0 - linear };
            let now = Instant::now();
            overview.started = now.checked_sub(DURATION.mul_f64(done)).unwrap_or(now);
            // The applications go on in on their own spring, from where they were held.
            let arrived = overview.progress();
            if let Some(apps) = overview.apps.as_mut().filter(|_| open) {
                apps.go_on_from(arrived);
            }
        }
    }

    fn open_overview(&mut self, only: Option<String>) {
        self.close_menu();
        self.windows_back_at_once();
        let Some(output) = self
            .space
            .outputs()
            .next()
            .and_then(|output| self.space.output_geometry(output))
        else {
            return;
        };
        self.overview = Some(Overview {
            started: Instant::now(),
            closing: false,
            slots: Vec::new(),
            desktop: self.workspaces.active,
            passing: Vec::new(),
            dim: SolidColorBuffer::new(output.size, [0.0, 0.0, 0.0, 0.0]),
            bar: SpacesBar::default(),
            expansion: 0.0,
            expansion_speed: 0.0,
            swing: 0.0,
            names_at_close: 1.0,
            menu_away: 0.0,
            expanding: false,
            last_tick: Instant::now(),
            strip_id: Id::new(),
            expanded_id: Id::new(),
            glass_id: Id::new(),
            glides: Vec::new(),
            drag: None,
            desktop_drag: None,
            bar_scroll: None,
            renaming: None,
            hovered_desktop: None,
            hovered: None,
            outline: [Id::new(), Id::new(), Id::new(), Id::new()],
            apps: None,
            under_apps: false,
            only,
            held: None,
        });
        self.rebuild_overview();
        // Nothing has the keyboard in the overview; what is typed starts a search.
        self.set_keyboard_focus(None);
    }

    /// Lays the overview out again for the desktop that is shown now.
    pub fn rebuild_overview(&mut self) {
        let Some(main) = self.space.outputs().next().cloned() else {
            return;
        };
        let Some(output) = self.space.output_geometry(&main) else {
            return;
        };
        // Under the bar, above whatever a dock keeps free at the bottom.
        let bottom = self
            .usable_area_on(&main)
            .map_or(output.loc.y + output.size.h, |area| area.loc.y + area.size.h);
        let area_under = |top: i32| {
            Rectangle::new(
                Point::from((output.loc.x + MARGIN, top + MARGIN / 2)),
                Size::from((output.size.w - MARGIN * 2, bottom - top - MARGIN)),
            )
        };
        let area = area_under(output.loc.y + MENU_BAR_HEIGHT + BAR_GAP);
        let open_area = area_under(output.loc.y + expanded_height(output) + BAR_GAP);
        let only = self.overview.as_ref().and_then(|overview| overview.only.clone());

        let windows: Vec<(Window, Rectangle<i32, Logical>)> = self
            .space
            .elements()
            .filter(|window| is_managed(window))
            .filter(|window| {
                only.as_deref()
                    .is_none_or(|app_id| window_names(window).1.eq_ignore_ascii_case(app_id))
            })
            .filter_map(|window| {
                let location = self.space.element_location(window)?;
                Some((window.clone(), Rectangle::new(location, window.geometry().size)))
            })
            .collect();
        // Spread with room under each window for its icon and name.
        let rects: Vec<_> = windows
            .iter()
            .map(|(_, rect)| Rectangle::new(rect.loc, rect.size + Size::from((0, BADGE_ROOM))))
            .collect();
        // The padded rectangle back to the window's own proportions.
        let unpad = |from: Rectangle<i32, Logical>, padded: Rectangle<i32, Logical>| {
            let scale = f64::from(padded.size.w) / f64::from(from.size.w.max(1));
            let height = (f64::from(from.size.h) * scale).round() as i32;
            Rectangle::new(padded.loc, Size::from((padded.size.w, height)))
        };
        let slots = windows
            .into_iter()
            .zip(spread(&rects, area).into_iter().zip(spread(&rects, open_area)))
            .map(|((window, from), (padded, padded_open))| {
                let to = unpad(from, padded);
                let (title, app_id) = window_names(&window);
                Slot {
                    badge: self.apps.badge(&app_id, &title, ICON_SIZE),
                    window,
                    from,
                    to,
                    to_open: unpad(from, padded_open),
                    now: to,
                }
            })
            .collect();

        let bar = self.spaces_bar(output);
        let sliding = self.desktop_slide().is_some();
        let active = self.workspaces.active;
        if let Some(overview) = &mut self.overview {
            let left = std::mem::replace(&mut overview.slots, slots);
            let from = std::mem::replace(&mut overview.desktop, active);
            if sliding && from != active {
                overview.passing.push((from, left));
            }
            overview.passing.retain(|(desktop, _)| *desktop != active);
            // Those shown on every desktop, or brought along, are on the one shown alone.
            for (_, passing) in &mut overview.passing {
                passing.retain(|slot| !overview.slots.iter().any(|shown| shown.window == slot.window));
            }
            // A desktop more comes out of the add button; the first ones are in place.
            let first = overview.glides.is_empty();
            overview.glides.truncate(bar.thumbnails.len());
            for place in bar.thumbnails.iter().skip(overview.glides.len()) {
                let from = if first { place.loc.x } else { bar.add.loc.x };
                overview.glides.push((f64::from(from), 0.0, Id::new()));
            }
            overview.bar = bar;
            overview.hovered = None;
            overview.drag = None;
            overview.hovered_desktop = None;
        }
        self.tick_overview();
    }

    /// Leaves the overview, bringing `selected` to the front if there is one.
    pub fn close_overview(&mut self, selected: Option<Window>) {
        let Some(overview) = &mut self.overview else {
            return;
        };
        if overview.closing {
            return;
        }
        overview.closing = true;
        overview.started = Instant::now();
        overview.names_at_close = 1.0 - overview.expansion;
        // The bar over the applications gets out of the way first, and they leave as it
        // nearly has: until then the overview is held where it is.
        let under_bar = (overview.apps.as_ref()).is_some_and(|apps| apps.style() == crate::config::AppsView::Overview);
        if under_bar && self.config.animations {
            overview.started += APPS_AFTER_BAR;
        }
        overview.hovered = None;

        match selected {
            Some(window) => self.raise_and_focus(&window),
            None => {
                let top = self
                    .space
                    .elements()
                    .rev()
                    .find(|window| is_managed(window))
                    .cloned();
                match top {
                    Some(window) => self.raise_and_focus(&window),
                    None => self.set_keyboard_focus(None),
                }
            }
        }
    }

    /// Moves the overview's animation on; called before each frame.
    pub fn tick_overview(&mut self) {
        if self.overview.as_ref().is_some_and(|overview| overview.bar.waiting) {
            self.refresh_overview_bar();
        }
        let pointer = self.seat.get_pointer().map(|pointer| pointer.current_location());
        let output = self
            .space
            .outputs()
            .next()
            .and_then(|output| self.space.output_geometry(output));
        let desktops = self.workspaces.count();
        let thumbnails = self.overview_thumbnails();
        let slide = self.desktop_slide();
        let Some(overview) = &mut self.overview else {
            return;
        };
        let progress = overview.progress();
        if overview.closing && progress <= 0.0 {
            self.overview = None;
            return;
        }
        overview.menu_away = if !self.config.animations {
            1.0
        } else if overview.closing || overview.held.is_some() {
            (progress * 2.0).min(1.0)
        } else {
            let t = (overview.started.elapsed().as_secs_f64() / MENU_SLIDE.as_secs_f64()).min(1.0);
            t * (2.0 - t)
        };
        // A window gone moves the ones after it up the list, where the drag and the
        // hovered slot are held by position: they are let go rather than point at another.
        let before = overview.slots.len();
        overview.slots.retain(|slot| slot.window.alive());
        if overview.slots.len() != before {
            overview.drag = None;
            overview.hovered = None;
        }
        if slide.is_none() {
            overview.passing.clear();
        }
        for (_, passing) in &mut overview.passing {
            passing.retain(|slot| slot.window.alive());
        }
        let fade = if overview.under_apps { 0.0 } else { progress as f32 };
        overview.dim.set_color([0.0, 0.0, 0.0, DIM * fade]);

        let settled = !overview.closing && progress >= 1.0;
        let dragging = overview.drag.as_ref().is_some_and(|drag| drag.moving);
        // The bar opens up when the pointer comes onto the strip or a window is dragged, and
        // closes when the pointer leaves the opened-up bar.
        if let (Some(pos), Some(output)) = (pointer, output) {
            overview.update_expanding(pos, output, settled, dragging);
        }
        overview.move_bar(self.config.animations);

        // The windows make room as the bar opens up; under the applications, whose glass
        // they show through blurred, they stay where they are.
        let open = overview.expansion;
        let spread = if overview.under_apps { 0.0 } else { progress };
        // Each desktop's windows slide with it, as they do outside the overview.
        let slide_x = |desktop| slide.as_ref().map_or(0, |x| x(desktop));
        let shown = std::iter::once((overview.desktop, &mut overview.slots));
        let passing = overview.passing.iter_mut().map(|(desktop, slots)| (*desktop, slots));
        for (desktop, slots) in shown.chain(passing) {
            for slot in slots.iter_mut() {
                let target = lerp(slot.to, slot.to_open, open);
                slot.now = lerp(slot.from, target, spread);
                slot.now.loc.x += slide_x(desktop);
            }
        }
        overview.follow_drag(pointer, output);

        overview.hovered = pointer.filter(|_| settled && !dragging && slide.is_none()).and_then(|pos| {
            overview
                .slots
                .iter()
                .rposition(|slot| slot.now.to_f64().contains(pos))
        });
        // The desktop under the pointer in the opened-up bar shows its close button, when
        // there is another desktop for its windows to go to.
        overview.hovered_desktop = pointer
            .filter(|_| open >= 0.5 && desktops > 1 && !dragging && overview.desktop_drag.is_none())
            .and_then(|pos| {
                thumbnails
                    .iter()
                    .find(|(_, rect)| {
                        let reach = Rectangle::new(
                            rect.loc - Point::from((CLOSE_SIZE / 2, CLOSE_SIZE / 2)),
                            rect.size + Size::from((CLOSE_SIZE, CLOSE_SIZE)),
                        );
                        reach.to_f64().contains(pos)
                    })
                    .map(|(index, _)| *index)
            });
    }

}

/// What can be done to a desktop from its menu in the overview.
#[derive(Clone, Debug, PartialEq)]
pub enum WorkspaceCommand {
    Rename(usize),
    /// A wallpaper of its own, or, with none, the one of them all.
    Wallpaper(usize, Option<String>),
    /// From one place along the row to another.
    Move(usize, usize),
    Close(usize),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ten_desktops_fit_left_of_the_add_button() {
        let (width, first, scroll, end) = bar_row(2000, 10, 0, None);
        let last_end = first + (width + THUMBNAIL_GAP) * 10 - THUMBNAIL_GAP;
        assert!(width < full_width(2000) && width >= least_width(2000));
        assert!(first >= BAR_EDGE && last_end <= 2000 - add_width(2000) - ADD_MARGIN - THUMBNAIL_GAP);
        assert_eq!((scroll, end), (0.0, 0.0));
    }

    #[test]
    fn a_few_desktops_keep_their_size_and_are_centered() {
        let (width, first, ..) = bar_row(2000, 2, 0, None);
        // The same share of a screen of any width.
        assert_eq!((width, full_width(1280)), (200, 128));
        assert_eq!(first, (2000 - (width * 2 + THUMBNAIL_GAP)) / 2);
    }

    #[test]
    fn too_many_desktops_scroll_to_the_one_shown_and_no_further_than_the_end() {
        let (width, first, scroll, end) = bar_row(1280, 30, 29, None);
        assert_eq!(width, least_width(1280));
        assert!(end > 0.0 && scroll == end);
        assert_eq!(first, BAR_EDGE - end.round() as i32);
        let (.., scroll, _) = bar_row(1280, 30, 29, Some(-50.0));
        assert_eq!(scroll, 0.0);
    }

    #[test]
    fn a_long_strip_keeps_the_desktop_shown_on_screen() {
        let start = strip_start(1280, 3000, 2900, 80);
        assert!(start + 2900 + 80 <= 1280 - MENU_BAR_HEIGHT - 16);
        assert_eq!(strip_start(1280, 400, 0, 80), 440);
    }

    fn rect(x: i32, y: i32, w: i32, h: i32) -> Rectangle<i32, Logical> {
        Rectangle::new(Point::from((x, y)), Size::from((w, h)))
    }

    #[test]
    fn spread_parts_stacked_windows_and_keeps_them_inside() {
        let area = rect(48, 88, 1824, 880);
        // Three windows opened one after another all sit in the middle of the screen.
        let windows = vec![
            rect(612, 270, 696, 500),
            rect(780, 214, 360, 616),
            rect(560, 240, 800, 560),
        ];
        let spread = spread(&windows, area);
        assert_eq!(spread.len(), 3);
        for (index, placed) in spread.iter().enumerate() {
            assert!(area.contains_rect(*placed), "window {index} at {placed:?}");
            assert!(spread[..index].iter().all(|other| !other.overlaps(*placed)));
        }
    }

    #[test]
    fn spread_leaves_a_lone_window_its_size() {
        let area = rect(48, 88, 1824, 880);
        let spread = spread(&[rect(100, 200, 640, 480)], area);
        assert_eq!(spread[0].size, Size::from((640, 480)));
    }

    #[test]
    fn spread_keeps_left_of_and_above() {
        let area = rect(0, 0, 1920, 1000);
        let spread = spread(&[rect(0, 0, 1200, 900), rect(700, 100, 1200, 900)], area);
        assert!(spread[0].loc.x < spread[1].loc.x);
        assert!(spread[0].loc.y <= spread[1].loc.y);
    }
}
