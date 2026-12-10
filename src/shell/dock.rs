//! The Dock along the bottom, drawn by Nekoland on glass: a button for all applications,
//! the ones kept there, after a line the others that have windows open, and after another
//! the windows that are minimized. A dot under an icon says it runs, a longer one that it is
//! the active application.
//!
//! As on the Mac: icons grow as the pointer passes over them, and the one pointed at is
//! named; a click starts the application or brings its windows; the icon breathes until a started application shows a window; a
//! right click opens a menu of its windows and what can be done with it; kept icons are
//! dragged to reorder them, out of the Dock to take them off, and a running one dragged in
//! among them is kept. At the right end are the kept folders, which open as a fan, a grid or
//! a list, and the Trash; a folder dragged in from a file manager is kept there, files
//! dropped on the Trash go to it, on a kept folder move into it, and on an application
//! open in it. An application's icon shows the count and the progress it says, and jumps
//! while it asks for attention. As on Windows, resting on a running application shows a
//! picture of each of its windows, to pick one or close it.

use std::{
    collections::HashMap,
    io::Read,
    os::fd::{FromRawFd, OwnedFd},
    path::{Path, PathBuf},
    sync::{
        mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};

use cairo::{Context, ImageSurface, LineCap, LineJoin, Matrix, Operator};
use gio::prelude::*;
use smithay::{
    backend::renderer::element::Id,
    desktop::Window,
    input::{
        keyboard::Keysym,
        pointer::{CursorIcon, CursorImageStatus},
    },
    utils::{IsAlive, Logical, Point, Rectangle, Serial, Size},
    input::dnd::Source,
};

use crate::{
    config::{self, DockPosition, MinimizeEffect, Show, Sort, Stack, View},
    control::ease_out,
    dbus::LauncherUpdate,
    glass::Tier,
    kept::Kept,
    media::{self, Card, CardPart, NowPlaying},
    menubar::{close, text_size, Command, Entry, Overlay, MENU_BAR_HEIGHT},
    stacks::{self, Fan, Grid, Item},
    text::{self, Picture},
    windows::{is_managed, window_names, CONFIRM_APP_ID, KEYBOARD_APP_ID, LAUNCHER_APP_ID, SHOT_THUMBNAIL_APP_ID},
    Nekoland,
};

/// Every icon's art is trimmed of the margin its theme drew around it and fitted to this,
/// as the Mac's icon template makes every icon the same size; icon themes on Linux leave
/// different margins, and the same padding then looks cramped around some. The measures
/// below are those at this size, and grow and shrink with `dock_size`.
const ART: i32 = 40;
/// What a bookmark dragged out of Files' sidebar offers: its folder, as a `text/uri-list`.
const BOOKMARK: &str = "application/x-nekoland-bookmark";
/// The most read of the list of files a program drags or pastes: it writes as much as it
/// likes, and a megabyte names thousands of files.
pub const URI_LIST_LIMIT: u64 = 1 << 20;
/// How small and big `dock_size` makes the art.
pub const MIN_ART: i32 = 24;
pub const MAX_ART: i32 = 96;
const MARGIN: i32 = 8;
/// How far over the Dock what opens from it stands: names, window pictures and menus.
const POPUP_GAP: i32 = 8;
/// How near the output's edges what opens from the Dock comes.
const EDGE: i32 = 6;
const LIFT: f64 = 4.0;
const DOT: f64 = 4.0;
const ACTIVE_DOT: f64 = 14.0;
/// The dot growing into the active one's and back springs a little past its length.
const DOT_RATE: f64 = std::f64::consts::TAU / 0.36;
const DOT_DAMPING: f64 = 0.5;
/// A round icon looks bigger than a square one of the same width.
const ROUND_SCALE: f64 = 0.94;
const BADGE: i32 = 18;

/// The Dock's measures with its art `art` big: the padding grows with it, as on the Mac.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Sizes {
    art: i32,
    gap: i32,
    /// The same all around the art, the dot of a running application sitting in the bottom.
    pad: i32,
    height: i32,
    radius: i32,
}

impl Sizes {
    fn of(art: i32) -> Self {
        let art = art.clamp(MIN_ART, MAX_ART);
        let part = |at_art: i32| (f64::from(at_art * art) / f64::from(ART)).round() as i32;
        // Room under the art for the running dot however small it is.
        let pad = part(12).max(8);
        Sizes {
            art,
            gap: part(12),
            pad,
            height: pad + art + pad,
            // Round as the icons' corners, a fifth of the art, and the padding around them.
            radius: crate::radius::around(part(8), pad),
        }
    }
}

/// The output turned so that the Dock's edge is its bottom, where the Dock is laid out
/// along x, as at the bottom, and turned back onto the output: a side Dock runs from the
/// top down, its icons growing away from its edge.
#[derive(Clone, Copy)]
pub struct Frame {
    pub side: DockPosition,
    area: Rectangle<i32, Logical>,
}

impl Frame {
    fn size(&self) -> Size<i32, Logical> {
        match self.side {
            DockPosition::Bottom => self.area.size,
            _ => (self.area.size.h, self.area.size.w).into(),
        }
    }

    /// A rectangle in the turned output, on the output.
    pub fn rect(&self, rect: Rectangle<f64, Logical>) -> Rectangle<f64, Logical> {
        let area = self.area.to_f64();
        let turned = Size::from((rect.size.h, rect.size.w));
        match self.side {
            DockPosition::Bottom => Rectangle::new(area.loc + rect.loc, rect.size),
            DockPosition::Left => Rectangle::new(
                (
                    area.loc.x + area.size.w - rect.loc.y - rect.size.h,
                    area.loc.y + rect.loc.x,
                )
                    .into(),
                turned,
            ),
            DockPosition::Right => {
                Rectangle::new((area.loc.x + rect.loc.y, area.loc.y + rect.loc.x).into(), turned)
            }
        }
    }

    /// A rectangle on the output, in the turned output.
    pub fn unrect(&self, rect: Rectangle<f64, Logical>) -> Rectangle<f64, Logical> {
        let area = self.area.to_f64();
        let (x, y) = (rect.loc.x - area.loc.x, rect.loc.y - area.loc.y);
        let turned = Size::from((rect.size.h, rect.size.w));
        match self.side {
            DockPosition::Bottom => Rectangle::new((x, y).into(), rect.size),
            DockPosition::Left => Rectangle::new((y, area.size.w - x - rect.size.w).into(), turned),
            DockPosition::Right => Rectangle::new((y, x).into(), turned),
        }
    }

    /// A point on the output, in the turned output.
    fn point(&self, point: Point<f64, Logical>) -> Point<f64, Logical> {
        let area = self.area.to_f64();
        let (x, y) = (point.x - area.loc.x, point.y - area.loc.y);
        match self.side {
            DockPosition::Bottom => (x, y).into(),
            DockPosition::Left => (y, area.size.w - x).into(),
            DockPosition::Right => (y, x).into(),
        }
    }

    fn rect_i32(&self, rect: Rectangle<i32, Logical>) -> Rectangle<i32, Logical> {
        self.rect(rect.to_f64()).to_i32_round()
    }
}

/// Where a popup `size` big goes beside a Dock on `side` of `area`: in the middle of
/// `anchor` along the Dock, `gap` past its side away from the Dock's edge, on the output.
pub(crate) fn beside(
    side: DockPosition,
    area: Rectangle<i32, Logical>,
    anchor: Rectangle<i32, Logical>,
    size: Size<i32, Logical>,
    gap: i32,
) -> Point<i32, Logical> {
    let (center_x, center_y) = (anchor.loc.x + anchor.size.w / 2, anchor.loc.y + anchor.size.h / 2);
    let (x, y) = match side {
        DockPosition::Bottom => (center_x - size.w / 2, anchor.loc.y - gap - size.h),
        DockPosition::Left => (anchor.loc.x + anchor.size.w + gap, center_y - size.h / 2),
        DockPosition::Right => (anchor.loc.x - gap - size.w, center_y - size.h / 2),
    };
    Point::from((
        x.min(area.loc.x + area.size.w - EDGE - size.w)
            .max(area.loc.x + EDGE),
        y.min(area.loc.y + area.size.h - EDGE - size.h)
            .max(area.loc.y + MENU_BAR_HEIGHT + EDGE),
    ))
}

/// Undoes the Dock's turn about a point, so that what is drawn next stands upright.
fn stand_upright(cr: &Context, side: DockPosition, x: f64, y: f64) {
    let undo = match side {
        DockPosition::Bottom => return,
        DockPosition::Left => Matrix::new(0.0, -1.0, 1.0, 0.0, 0.0, 0.0),
        DockPosition::Right => Matrix::new(0.0, 1.0, 1.0, 0.0, 0.0, 0.0),
    };
    cr.translate(x, y);
    cr.transform(undo);
    cr.translate(-x, -y);
}

/// The height the Dock keeps at the bottom of the output for itself.
pub fn dock_space(dock_size: i32) -> i32 {
    Sizes::of(dock_size).height + MARGIN
}

const LIFT_TIME: f64 = 0.12;
/// How far from the pointer icons still grow, how fast they follow it, and how big the
/// one under it may grow at most.
const MAGNIFY_RANGE: f64 = 2.5;
const MAGNIFY_TIME: f64 = 0.05;
const MAX_MAGNIFY: f64 = 2.0;
const MOVE_TIME: f64 = 0.18;
/// How long an auto-hidden Dock takes to slide in or out.
const SLIDE_TIME: f64 = 0.25;
const PRESS_TIME: f64 = 0.09;
const BOUNCE_TIME: f64 = 0.18;
const PRESSED_SCALE: f64 = 0.92;
const BREATHE_TIME: f64 = 1.2;
/// How many applications quit lately the Dock keeps, as the Mac's.
const RECENTS: usize = 3;
/// Where they are kept, one application ID a line, beside the configuration.
const RECENTS_FILE: &str = "dock-recents";
/// How long dragged files are held over a folder before it opens, as the Mac's.
const SPRING_TIME: f64 = 0.7;
/// How long an icon asking for attention takes to jump and land, and how near its name it
/// may come: the design language's smallest step.
const HOP_TIME: f64 = 0.7;
const HOP_CLEARANCE: f64 = 4.0;
/// How tall an icon's badge is, and how far over its top it stands, in icons.
const BADGE_HEIGHT: f64 = 0.4;
const BADGE_OVERHANG: f64 = BADGE_HEIGHT * 0.3;
const LAUNCH_TIMEOUT: Duration = Duration::from_secs(10);
const PREVIEW_DELAY: Duration = Duration::from_millis(400);
const PREVIEW_LINGER: Duration = Duration::from_millis(300);
const DRAG_THRESHOLD: f64 = 6.0;
/// How far over the Dock a kept application is dragged to be taken off it.
const REMOVE_DISTANCE: f64 = 56.0;
const HELD_SCALE: f64 = 1.08;
/// How long a window takes to be drawn into its tile, or back out of it, as the Mac's
/// Genie effect does it.
const MINIMIZE_TIME: f64 = 0.5;
/// How long names and window pictures take to fade in, and an icon let go off the Dock
/// to fade away.
const FADE_IN_TIME: f64 = 0.14;
/// How long a fan takes to come out of its folder.
const FAN_TIME: f64 = 0.22;
/// How often a kept folder and the Trash are looked at again for changes.
const FOLDER_CHECK: Duration = Duration::from_secs(1);
/// How many of a folder's items its list shows, each subfolder's too.
const LIST_MAX: usize = 30;
const FADE_OUT_TIME: f64 = 0.2;

const CARD_WIDTH: i32 = 220;
const CARD_PADDING: i32 = 8;
const CARD_HEADER: i32 = 24;
const SHOT_HEIGHT: i32 = 132;
const PREVIEW_PADDING: i32 = 8;
const CARD_GAP: i32 = 4;
/// Its cards' lit backs are inner pieces, at the padding from its edge.
const PREVIEW_RADIUS: i32 = crate::radius::around(crate::radius::INNER, PREVIEW_PADDING);
const CLOSE: i32 = 20;
const LABEL_HEIGHT: i32 = 26;
const LABEL_RADIUS: i32 = crate::radius::CONTROL;

#[derive(Clone, PartialEq)]
enum Tile {
    Apps,
    App {
        app_id: String,
        name: String,
        icon: Option<String>,
        running: bool,
        active: bool,
        kept: bool,
        /// What the application said its icon shows: a count, how far something has come
        /// in thousandths, and since when it has asked for attention.
        badge: Option<String>,
        progress: Option<u16>,
        urgent: Option<Instant>,
    },
    Separator(&'static str),
    /// A minimized window.
    Window {
        window: Window,
        title: String,
        icon: Option<String>,
    },
    /// A kept folder, by its place among them, with the items its icon piles up.
    Stack {
        index: usize,
        path: PathBuf,
        name: String,
        show: Show,
        covers: Vec<Item>,
    },
    Trash {
        full: bool,
    },
    /// What plays, with its line of lyrics and the buttons to play.
    Media(media::Face),
}

/// What stays the same of a tile from frame to frame, for its animation.
#[derive(Clone, PartialEq)]
enum Key {
    Apps,
    App(String),
    Separator(&'static str),
    Window(Window),
    Stack(PathBuf),
    Trash,
    Media,
}

impl Tile {
    fn key(&self) -> Key {
        match self {
            Tile::Apps => Key::Apps,
            Tile::App { app_id, .. } => Key::App(app_id.clone()),
            Tile::Separator(name) => Key::Separator(name),
            Tile::Window { window, .. } => Key::Window(window.clone()),
            Tile::Stack { path, .. } => Key::Stack(path.clone()),
            Tile::Trash { .. } => Key::Trash,
            Tile::Media(_) => Key::Media,
        }
    }

    fn width(&self, art: i32) -> i32 {
        match self {
            Tile::Separator(_) => 1,
            Tile::Media(face) if face.side => art,
            Tile::Media(_) => (f64::from(media::TILE * art) / f64::from(ART)).round() as i32,
            _ => art,
        }
    }

    fn name(&self) -> Option<&str> {
        match self {
            Tile::Apps => Some("應用程式"),
            Tile::App { name, .. } | Tile::Stack { name, .. } => Some(name),
            Tile::Window { title, .. } => Some(title),
            Tile::Trash { .. } => Some("垃圾桶"),
            Tile::Separator(_) | Tile::Media(_) => None,
        }
    }

    /// What dragging it moves, and whether letting that go away from the Dock takes it
    /// off: an application, or a kept folder. Any other tile stays where it is.
    fn dragged(&self) -> Option<(Dragged, bool)> {
        match self {
            Tile::App { app_id, icon, kept, .. } => {
                Some((Dragged::App { app_id: app_id.clone(), icon: icon.clone() }, *kept))
            }
            Tile::Stack { index, path, .. } => Some((Dragged::Stack { index: *index, path: path.clone() }, true)),
            _ => None,
        }
    }
}

/// A kept folder's list, made on a thread: `None` until it is done.
type Listing = Arc<Mutex<Option<Vec<Entry>>>>;

/// What the Dock's menu for an application does.
#[derive(Clone, PartialEq)]
pub enum DockCommand {
    NewWindow(String),
    TogglePin(String),
    ToggleLogin(String),
    RevealApp(String),
    ShowWindows(String),
    Hide(String),
    Quit(String),
    ForceQuit(String),
    Open(PathBuf),
    StackSort(usize, Sort),
    StackShow(usize, Show),
    StackView(usize, View),
    RemoveStack(usize),
    RevealStack(usize),
    OpenTrash,
    EmptyTrash,
    ToggleMagnify,
    ToggleAutohide,
    Position(DockPosition),
    MinimizeEffect(MinimizeEffect),
}

/// What is in a kept folder, as last read.
struct Folder {
    path: PathBuf,
    sort: Sort,
    /// When the folder last changed as of its items, and when that was looked at.
    changed: i64,
    checked: Instant,
    items: Vec<Item>,
    /// The folder being looked at, and read when it changed, on a thread.
    reading: Option<stacks::FolderReading>,
}

/// A kept folder opened over the Dock.
struct OpenStack {
    folder: PathBuf,
    name: String,
    items: Vec<Item>,
    view: Opened,
    rect: Rectangle<i32, Logical>,
    opened: Instant,
    closed: Option<Instant>,
    hovered: Option<usize>,
    button_hovered: bool,
    picture: Option<Picture>,
    drawn: Option<(Option<usize>, bool, bool, usize, u8)>,
}

impl OpenStack {
    /// How far out it is, eased, over `time`: coming out since it opened and, once closed,
    /// going back the way it came.
    fn out(&self, time: f64) -> f64 {
        let opened = self.opened.elapsed().as_secs_f64();
        let t = match self.closed {
            None => opened / time,
            Some(closed) => {
                let since = closed.elapsed().as_secs_f64();
                ((opened - since) / time).min(1.0) - since / time
            }
        };
        ease_out(t)
    }
}

enum Opened {
    /// The items rising from the folder, newest nearest, and a line to open the folder;
    /// `anchor` is the top middle of the folder's icon.
    Fan {
        fan: Fan,
        anchor: Point<f64, Logical>,
        labels: Vec<String>,
    },
    /// A page of the items at a time, `scroll` rows down.
    Grid { grid: Grid, scroll: usize },
}

/// A window on its way into the Dock or back out: where it is when it is not minimized,
/// where its picture is in its tile, and how far in it is, 0 to 1.
pub struct Genie {
    pub frame: Frame,
    pub window: Window,
    pub from: Rectangle<i32, Logical>,
    pub into: Rectangle<i32, Logical>,
    pub progress: f64,
}

/// Where a tile is drawn now, on its way to where it goes.
struct Motion {
    key: Key,
    x: f64,
    lift: f64,
    /// How much bigger than its size it is drawn, under the pointer.
    zoom: f64,
    /// How long its running dot is, and how fast that is changing.
    dot: f64,
    dot_speed: f64,
}

struct Press {
    key: Key,
    tile: Tile,
    start: Point<f64, Logical>,
    at: Instant,
}

/// An icon being dragged within the Dock or out of it.
struct Drag {
    what: Dragged,
    /// Whether letting it go away from the Dock takes it off.
    kept: bool,
    /// Where in the icon it was taken.
    grab: Point<f64, Logical>,
    /// Among its kind, where it would go if let go now; none when it would be taken off
    /// the Dock instead.
    slot: Option<usize>,
}

enum Dragged {
    /// A kept or running application, which goes among the kept ones.
    App { app_id: String, icon: Option<String> },
    /// A kept folder, which goes among the folders.
    Stack { index: usize, path: PathBuf },
}

impl Dragged {
    fn key(&self) -> Key {
        match self {
            Dragged::App { app_id, .. } => Key::App(app_id.clone()),
            Dragged::Stack { path, .. } => Key::Stack(path.clone()),
        }
    }
}

/// The pictures of a running application's windows, over its icon.
struct Preview {
    app_id: String,
    windows: Vec<Window>,
    rect: Rectangle<i32, Logical>,
    cards: Vec<Rectangle<i32, Logical>>,
    /// Since when the pointer has been away from the icon and the pictures.
    away: Option<Instant>,
    opened: Instant,
    picture: Option<Picture>,
    drawn: Option<(Vec<String>, Option<usize>, bool, bool)>,
}

impl Preview {
    fn shot(card: Rectangle<i32, Logical>) -> Rectangle<i32, Logical> {
        Rectangle::new(
            card.loc + Point::from((CARD_PADDING, CARD_PADDING + CARD_HEADER + 6)),
            Size::from((CARD_WIDTH - CARD_PADDING * 2, SHOT_HEIGHT)),
        )
    }

    fn close_button(card: Rectangle<i32, Logical>) -> Rectangle<i32, Logical> {
        Rectangle::new(
            card.loc
                + Point::from((
                    card.size.w - CARD_PADDING - CLOSE,
                    CARD_PADDING + (CARD_HEADER - CLOSE) / 2,
                )),
            Size::from((CLOSE, CLOSE)),
        )
    }
}

/// What the Dock was last drawn as; it is drawn again when any of it changes.
#[derive(PartialEq)]
pub(crate) struct Drawn {
    dark: bool,
    glass: bool,
    art: i32,
    width: i32,
    rise: i32,
    /// Where each tile is, how lifted in quarter points, pressed, solid, magnified and how
    /// long its dot is in twentieths; the tiles themselves are `Dock::drawn_tiles`, cloned
    /// only when the Dock is drawn again.
    placed: Vec<(i32, u16, u8, u8, u16, u16)>,
    /// The tile files being dragged from a file manager would be dropped on.
    target: Option<Key>,
    /// The tile the keyboard is on.
    focused: Option<Key>,
    /// The folder open over the Dock, whose tile shows the button that closes it.
    opened: Option<PathBuf>,
    /// The day of the month, which Calendar's icon shows.
    day: i32,
}

/// Whether two sets of tiles draw the same icons: the media tile has its own picture, so
/// what it shows is not the icons', only whether it shows a cover or the cover and its text.
fn same_for_icons(a: &[Tile], b: &[Tile]) -> bool {
    a.len() == b.len()
        && a.iter().zip(b).all(|pair| match pair {
            (Tile::Media(a), Tile::Media(b)) => a.side == b.side,
            (a, b) => a == b,
        })
}

/// How far the media picture reaches out on each side of the tile, for a cover coming in.
fn media_pad(art: i32) -> i32 {
    (f64::from(art) * 0.4).round() as i32
}

/// The media tile's own picture, and what it was drawn from.
struct MediaLayer {
    picture: Picture,
    /// None when it was drawn while a picture was still being read, to be drawn again.
    drawn: Option<(media::Face, i32, bool, Option<String>)>,
}

struct Ids {
    dock: Id,
    icons: Id,
    label: Id,
    preview: Id,
    stack: Id,
    closing: Id,
    held: Id,
    tag: Id,
    card: Id,
    media: Id,
}

/// What an application said its Dock icon shows, from the bus name it said it from.
#[derive(Default)]
struct Launcher {
    sender: String,
    count: i64,
    count_visible: bool,
    progress: f64,
    progress_visible: bool,
    urgent: Option<Instant>,
}

impl Dock {
    pub fn new() -> Self {
        let recents = config::config_file(RECENTS_FILE)
            .and_then(|path| match std::fs::read_to_string(&path) {
                Ok(text) => Some(text),
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
                Err(err) => {
                    tracing::warn!("{}: {err}", path.display());
                    None
                }
            })
            .map(|text| text.lines().filter(|line| !line.is_empty()).map(String::from).collect())
            .unwrap_or_default();
        Self {
            recents,
            ..Self::default()
        }
    }

    /// The item pointed at in the folder opened from the Dock.
    fn hovered_item(&self) -> Option<&Item> {
        let stack = self.stack.as_ref()?;
        let index = match &stack.view {
            Opened::Fan { .. } => stack.hovered?,
            Opened::Grid { grid, scroll } => scroll * grid.columns + stack.hovered?,
        };
        stack.items.get(index)
    }

    /// The open folder, or the `closing` one.
    fn stack_mut(&mut self, closing: bool) -> Option<&mut OpenStack> {
        if closing {
            self.closing.as_mut()
        } else {
            self.stack.as_mut()
        }
    }
}

#[derive(Default)]
struct TrashWatcher {
    full: bool,
    rx: Option<Receiver<bool>>,
    poke: Option<Sender<()>>,
    retry_after: Option<Instant>,
}

impl TrashWatcher {
    fn read_trash_full() -> bool {
        let home = std::env::var("HOME").unwrap_or_default();
        std::fs::read_dir(format!("{home}/.local/share/Trash/files"))
            .is_ok_and(|mut entries| entries.next().is_some())
    }

    fn spawn() -> Option<(Receiver<bool>, Sender<()>)> {
        let (tx, rx) = mpsc::channel();
        let (poke_tx, poke_rx) = mpsc::channel();
        std::thread::Builder::new()
            .name("nekoland-trash".into())
            .spawn(move || {
                let mut prev = None;
                loop {
                    let full = Self::read_trash_full();
                    if prev != Some(full) {
                        if tx.send(full).is_err() {
                            break;
                        }
                        if prev.is_some() || full {
                            crate::text::redraw_soon();
                        }
                        prev = Some(full);
                    }
                    match poke_rx.recv_timeout(FOLDER_CHECK) {
                        Ok(()) => while poke_rx.try_recv().is_ok() {},
                        Err(RecvTimeoutError::Timeout) => {}
                        Err(RecvTimeoutError::Disconnected) => break,
                    }
                }
            })
            .inspect_err(|err| tracing::warn!("trash watcher: {err}"))
            .ok()?;
        Some((rx, poke_tx))
    }

    fn full(&mut self) -> bool {
        let now = Instant::now();
        if self.rx.is_none() && self.retry_after.is_none_or(|at| now >= at) {
            match Self::spawn() {
                Some((rx, poke)) => {
                    self.rx = Some(rx);
                    self.poke = Some(poke);
                    self.retry_after = None;
                }
                None => self.retry_after = Some(now + Duration::from_secs(5)),
            }
        }
        let mut disconnected = false;
        if let Some(rx) = self.rx.as_ref() {
            loop {
                match rx.try_recv() {
                    Ok(full) => self.full = full,
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        disconnected = true;
                        break;
                    }
                }
            }
        }
        if disconnected {
            self.rx = None;
            self.poke = None;
            self.retry_after = Some(now + Duration::from_secs(5));
        }
        self.full
    }

    fn recheck(&self) {
        if let Some(poke) = &self.poke {
            let _ = poke.send(());
        }
    }
}

#[derive(Default)]
pub struct Dock {
    /// What is shown, the dragged icon left out.
    tiles: Vec<Tile>,
    /// Where each tile goes across the Dock, and how wide the Dock is to be.
    spans: Vec<(i32, i32)>,
    width: i32,
    shown_width: f64,
    motions: Vec<Motion>,
    hovered: Option<usize>,
    hovered_since: Option<Instant>,
    /// The tile the keyboard is on, from Ctrl+F3 until it leaves the Dock.
    keyboard: Option<Key>,
    press: Option<Press>,
    bounce: Option<(Key, Instant)>,
    drag: Option<Drag>,
    /// The line between the icons dragged to size the Dock: where the pointer was pressed,
    /// and the size then.
    resizing: Option<(f64, i32)>,
    /// Whether the pointer is on such a line, showing it can be dragged.
    on_divider: bool,
    /// How far an auto-hidden Dock has slid off the bottom, from 0, all in, to 1, all out.
    hidden: f64,
    /// An application dragged from the applications' grid, and among the kept ones where
    /// it would go if let go now; none when it is not over the Dock.
    pub incoming: Option<(String, Option<usize>)>,
    /// Applications started from the Dock that have no window yet.
    launching: Vec<(String, Instant)>,
    /// Windows on their way into the Dock, from where they were.
    minimizing: Vec<(Window, Rectangle<i32, Logical>, Instant)>,
    /// Windows brought back from the Dock, growing out of the tile they were in.
    restoring: Vec<(Window, Rectangle<i32, Logical>, Instant)>,
    preview: Option<Preview>,
    /// The Dock's pane, and its icons over it, which grow out of it under the pointer.
    picture: Option<Picture>,
    icons_picture: Option<Picture>,
    /// The media tile, drawn apart from the icons: it changes many times a second, and the
    /// icons, which are many, would be drawn and sent to the screen again each time.
    media_layer: Option<MediaLayer>,
    label: Option<(Key, bool, Picture, Instant)>,
    held: Option<Picture>,
    /// An icon let go off the Dock, fading away where it was let go.
    poof: Option<(Picture, Point<i32, Logical>, Instant)>,
    tag: Option<(bool, Picture)>,
    /// By name, pixels across and theme.
    pub(crate) icons: Kept<(String, i32, bool), Option<ImageSurface>, 400>,
    /// By icon, theme and picture scale.
    pub(crate) badges: Vec<(Option<String>, (bool, i32), Option<Picture>)>,
    pub(crate) drawn: Option<Drawn>,
    drawn_tiles: Vec<Tile>,
    /// What the pane was drawn for: width, theme, glass, side, height and radius, so that
    /// icons hopping or pressed draw only their own picture again.
    pane_drawn: Option<(i32, bool, bool, DockPosition, i32, i32)>,
    ids: Option<Ids>,
    last_tick: Option<Instant>,
    folders: Vec<Folder>,
    trash: TrashWatcher,
    stack: Option<OpenStack>,
    /// A folder closed, on its way back into its tile.
    closing: Option<OpenStack>,
    /// What applications said their icons show, by application ID in lowercase.
    launchers: HashMap<String, Launcher>,
    /// The applications running when the tiles were last laid out, and those not kept
    /// that were quit since, the latest first, kept in `RECENTS_FILE` between sessions.
    was_running: Vec<String>,
    recents: Vec<String>,
    recents_writer: Option<Sender<(PathBuf, String)>>,
    /// The applications shown as running, in the order they started: raising a window does
    /// not move its icon, as on the Mac.
    started: Vec<String>,
    /// Pictures of files and folders, by path, theme and picture scale.
    pub(crate) file_icons: Kept<(PathBuf, (bool, i32)), Option<ImageSurface>, 400>,
    /// The pictures being read for them on a thread, as a large photo would hold the screen.
    file_icon_reads: Vec<(PathBuf, (bool, i32), stacks::Reading)>,
    /// The kept folder whose list is being made on a thread, and the list once made.
    listing: Option<(usize, Listing)>,
    /// What a file manager is dragging, once it has said: the paths of the files.
    dnd: Option<Arc<Mutex<Option<Vec<PathBuf>>>>>,
    /// Where the pointer last moved to.
    pointer: Option<Point<f64, Logical>>,
    /// The folder or application dragged files are held over, since when, and whether it
    /// was opened or brought forward.
    spring: Option<(Key, Instant, bool)>,
    /// Whether the program dragging lets go only of copies, as Preview of its open file.
    copy_only: bool,
    /// Whether it is a bookmark out of Files' sidebar, which the Dock only keeps.
    bookmark: bool,
    /// An item of the open folder pressed: let go where it was, it opens; moved, it is
    /// dragged out as a file.
    /// An item of the open folder pressed: where, and the middle of its icon there.
    stack_press: Option<(PathBuf, Point<f64, Logical>, Serial, Point<f64, Logical>)>,
    /// What plays, read from when the Dock is first drawn at the bottom, and what its tile
    /// shows now.
    media: Option<NowPlaying>,
    media_tried: bool,
    media_face: Option<media::Face>,
    /// The lyrics opened from it, and what on them was pressed.
    card: Option<Card>,
    card_press: Option<CardPart>,
}

type Rgb = (f64, f64, f64);

pub(crate) fn ink(dark: bool) -> Rgb {
    if dark {
        (0.945, 0.937, 0.918)
    } else {
        (0.090, 0.090, 0.102)
    }
}

pub(crate) fn ink_2(dark: bool) -> Rgb {
    if dark {
        (0.663, 0.655, 0.671)
    } else {
        (0.365, 0.361, 0.380)
    }
}

/// A rounded pane of tinted glass with its thin rim, the size of the surface.
pub(crate) fn paint_pane(cr: &Context, width: f64, height: f64, radius: f64, dark: bool, tier: Tier) {
    let (r, g, b, a) = crate::glass::tint(dark, tier);
    text::rounded_rectangle(cr, 0.5, 0.5, width - 1.0, height - 1.0, radius);
    cr.set_source_rgba(r, g, b, a);
    let _ = cr.fill_preserve();
    cr.set_source_rgba(1.0, 1.0, 1.0, if dark { 0.16 } else { 0.35 });
    cr.set_line_width(1.0);
    let _ = cr.stroke();
}

/// How much bigger an icon is drawn `t` of the way to where the pointer stops making it
/// grow, `most` at the pointer: a smooth bump, as the Mac's Dock has.
/// Whether the pointer went far enough from where a button went down to be dragging.
fn dragged_far(from: Point<f64, Logical>, to: Point<f64, Logical>) -> bool {
    (to.x - from.x).hypot(to.y - from.y) > DRAG_THRESHOLD
}

/// The art's size once the line between the icons, taken at `start_y` with the art at
/// `start`, is dragged to `y` in the turned output. The line stays under the pointer: the
/// Dock is as tall as its art times its height over its art.
fn resized_art(start: i32, start_y: f64, y: f64) -> i32 {
    let s = Sizes::of(start);
    let grown = (start_y - y) * f64::from(s.art) / f64::from(s.height);
    (start + grown.round() as i32).clamp(MIN_ART, MAX_ART)
}

/// The first of the tiles, each where it is drawn and how much it is enlarged, that `x` is
/// on: on the tile itself or the half of the gap on either side of it. One not drawn is none.
fn tile_under(
    x: f64,
    gap: i32,
    tiles: impl IntoIterator<Item = Option<(Rectangle<i32, Logical>, f64)>>,
) -> Option<usize> {
    tiles.into_iter().position(|tile| {
        tile.is_some_and(|(rect, zoom)| {
            let half_gap = f64::from(gap) * zoom / 2.0;
            x >= f64::from(rect.loc.x) - half_gap && x < f64::from(rect.loc.x + rect.size.w) + half_gap
        })
    })
}

/// What is kept once a dragged one is let go: the `others` with it at `slot` among them, or
/// last where there are fewer, and without it when it was let go away from the Dock.
fn kept_after<T>(mut others: Vec<T>, dragged: T, slot: Option<usize>) -> Vec<T> {
    if let Some(slot) = slot {
        others.insert(slot.min(others.len()), dragged);
    }
    others
}

fn magnification(t: f64, most: f64) -> f64 {
    if t >= 1.0 {
        return 1.0;
    }
    1.0 + (most - 1.0) * (1.0 + (std::f64::consts::PI * t).cos()) / 2.0
}

/// Paints an image with its top left at (`x`, `y`), scaled by `scale`.
fn paint_scaled(cr: &Context, image: &ImageSurface, x: f64, y: f64, scale: f64, alpha: f64) {
    let _ = cr.save();
    cr.translate(x, y);
    cr.scale(scale, scale);
    let _ = cr.set_source_surface(image, 0.0, 0.0);
    let _ = cr.paint_with_alpha(alpha);
    let _ = cr.restore();
}

/// Overshoots a little before it settles, for the icon coming back up after a press.
fn ease_out_back(t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0) - 1.0;
    1.0 + 2.7 * t.powi(3) + 1.7 * t.powi(2)
}

/// An icon's art without the empty margin around it, fitted to a square of `size`.
fn trimmed(mut surface: ImageSurface, size: i32) -> Option<ImageSurface> {
    let (width, height) = (surface.width(), surface.height());
    let stride = surface.stride() as usize;
    let (bounds, round) = {
        let data = surface.data().ok()?;
        let alpha = |x: i32, y: i32| {
            let at = y as usize * stride + x as usize * 4;
            u32::from_ne_bytes([data[at], data[at + 1], data[at + 2], data[at + 3]]) >> 24
        };
        let (mut left, mut top, mut right, mut bottom) = (width, height, 0, 0);
        for y in 0..height {
            for x in 0..width {
                if alpha(x, y) > 24 {
                    left = left.min(x);
                    right = right.max(x + 1);
                    top = top.min(y);
                    bottom = bottom.max(y + 1);
                }
            }
        }
        if right <= left || bottom <= top {
            return None;
        }
        let (w, h) = (right - left, bottom - top);
        // A circle leaves its corners empty a tenth of the way in; a rounded square does not.
        let corners = [(1, 1), (9, 1), (1, 9), (9, 9)].map(|(cx, cy)| {
            alpha(
                (left + w * cx / 10).min(width - 1),
                (top + h * cy / 10).min(height - 1),
            )
        });
        let square = (w as f64 / h as f64 - 1.0).abs() < 0.1;
        let round = square && corners.iter().all(|&a| a < 24);
        ((left, top, w, h), round)
    };
    let (left, top, w, h) = bounds;
    // The bounds are in the icon's pixels; it is drawn in its points.
    let pixels = surface.device_scale().0;
    let (left, top, w, h) = (
        f64::from(left) / pixels,
        f64::from(top) / pixels,
        f64::from(w) / pixels,
        f64::from(h) / pixels,
    );
    let fit = f64::from(size) * if round { ROUND_SCALE } else { 1.0 };
    let scale = fit / w.max(h);
    let out = text::canvas(size, size).ok()?;
    {
        let cr = Context::new(&out).ok()?;
        cr.translate(
            (f64::from(size) - w * scale) / 2.0,
            (f64::from(size) - h * scale) / 2.0,
        );
        cr.scale(scale, scale);
        cr.set_source_surface(&surface, -left, -top).ok()?;
        cr.source().set_filter(cairo::Filter::Good);
        cr.paint().ok()?;
    }
    Some(out)
}

/// An application without an icon: a tile with its initial.
fn draw_initial(cr: &Context, x: f64, y: f64, size: f64, name: &str, dark: bool) {
    let (r, g, b) = ink(dark);
    text::rounded_rectangle(cr, x, y, size, size, size * 0.23);
    cr.set_source_rgba(r, g, b, 0.16);
    let _ = cr.fill();
    let initial: String = name
        .chars()
        .next()
        .map(|c| c.to_uppercase().collect())
        .unwrap_or_default();
    let layout = text::new_layout(cr);
    layout.set_font_description(Some(&text::font(&format!("Bold {}", (size * 0.36).round()))));
    layout.set_text(&initial);
    let (width, height) = layout.pixel_size();
    cr.set_source_rgb(r, g, b);
    cr.move_to(
        x + (size - f64::from(width)) / 2.0,
        y + (size - f64::from(height)) / 2.0,
    );
    pangocairo::functions::show_layout(cr, &layout);
}

/// How far something has come, on a line across the bottom of an icon `size` big: ink
/// over the sheet, as the design language's sliders are, edged in the sheet to stand out
/// on any icon.
fn draw_progress(cr: &Context, x: f64, y: f64, size: f64, progress: f64, dark: bool) {
    let height = (size * 0.12).max(4.0);
    let (left, width, top) = (x + size * 0.1, size * 0.8, y + size * 0.86 - height);
    let (sheet, ink) = (ink(!dark), ink(dark));
    text::rounded_rectangle(cr, left, top, width, height, height / 2.0);
    cr.set_source_rgb(sheet.0, sheet.1, sheet.2);
    let _ = cr.fill();
    text::rounded_rectangle(cr, left, top, (width * progress).max(height), height, height / 2.0);
    cr.set_source_rgb(ink.0, ink.1, ink.2);
    let _ = cr.fill();
    text::rounded_rectangle(cr, left - 0.5, top - 0.5, width + 1.0, height + 1.0, height / 2.0 + 0.5);
    cr.set_source_rgb(sheet.0, sheet.1, sheet.2);
    cr.set_line_width(1.0);
    let _ = cr.stroke();
}

/// A count over the top right corner `(right, top)` of an icon `size` big: the design
/// language's solid badge.
fn draw_badge(cr: &Context, right: f64, top: f64, size: f64, text: &str, dark: bool) {
    let height = (size * BADGE_HEIGHT).round();
    let layout = text::new_layout(cr);
    layout.set_font_description(Some(&text::font(&format!("Medium {}", (height * 0.6).round()))));
    layout.set_text(text);
    let (text_width, text_height) = layout.pixel_size();
    let width = (f64::from(text_width) + height * 0.6).max(height);
    let (x, y) = (right - width + height * 0.3, top - size * BADGE_OVERHANG);
    text::rounded_rectangle(cr, x, y, width, height, height / 2.0);
    let (r, g, b) = ink(dark);
    cr.set_source_rgb(r, g, b);
    let _ = cr.fill();
    let (r, g, b) = ink(!dark);
    cr.set_source_rgb(r, g, b);
    cr.move_to(x + (width - f64::from(text_width)) / 2.0, y + (height - f64::from(text_height)) / 2.0);
    pangocairo::functions::show_layout(cr, &layout);
}

/// The button an open folder's tile becomes, in the icon's place `(x, y, size)`: a chevron
/// toward the Dock's edge on the fan's pill.
fn paint_close_chevron(cr: &Context, (ax, ay, size): (f64, f64, f64), alpha: f64, dark: bool) {
    let (r, g, b) = ink(dark);
    // Smaller than the icons around it, so it reads as a button rather than an icon.
    let side = size * 0.6;
    let (bx, by) = (ax + (size - side) / 2.0, ay + (size - side) / 2.0);
    text::rounded_rectangle(cr, bx, by, side, side, side * 0.25);
    let (fill, edge) = if dark {
        ((0.13, 0.13, 0.15, 0.88), 0.14)
    } else {
        ((0.98, 0.98, 0.97, 0.92), 0.5)
    };
    cr.set_source_rgba(fill.0, fill.1, fill.2, fill.3 * alpha);
    let _ = cr.fill_preserve();
    cr.set_source_rgba(1.0, 1.0, 1.0, edge * alpha);
    cr.set_line_width(1.0);
    let _ = cr.stroke();
    let (mid, arm) = (bx + side / 2.0, side * 0.16);
    let top = by + side / 2.0 - arm / 2.0;
    cr.move_to(mid - arm, top);
    cr.line_to(mid, top + arm);
    cr.line_to(mid + arm, top);
    cr.set_source_rgba(r, g, b, alpha);
    cr.set_line_width((side * 0.06).max(1.5));
    cr.set_line_cap(LineCap::Round);
    cr.set_line_join(LineJoin::Round);
    let _ = cr.stroke();
}

/// Rings the tile the keyboard is on and darkens the one dragged files would go to, its
/// icon at `(x, y, size)` in the Dock's picture.
fn mark_dock_tile(cr: &Context, (ax, ay, size): (f64, f64, f64), drawn: &Drawn, key: &Key) {
    let (r, g, b) = ink(drawn.dark);
    // Where dragged files would go darkens, as on the Mac: only the icon's own
    // pixels, which are all this picture has there.
    if drawn.focused.as_ref() == Some(key) {
        let ring = 1.5;
        let out = 3.0 + ring / 2.0;
        text::rounded_rectangle(
            cr,
            ax - out,
            ay - out,
            size + 2.0 * out,
            size + 2.0 * out,
            size * 0.25,
        );
        cr.set_source_rgb(r, g, b);
        cr.set_line_width(ring);
        let _ = cr.stroke();
    }
    if drawn.target.as_ref() == Some(key) {
        let _ = cr.save();
        cr.set_operator(Operator::Atop);
        cr.rectangle(ax, ay, size, size);
        cr.set_source_rgba(0.0, 0.0, 0.0, 0.35);
        let _ = cr.fill();
        let _ = cr.restore();
    }
}

/// A name on a small pane of glass, as shown over a pointed-at icon.
fn label_picture(name: &str, height: i32, radius: i32, points: f64, dark: bool) -> Option<Picture> {
    let font = text::font(&points.to_string());
    let (text_width, text_height) = text_size(name, &font);
    let width = text_width + 20;
    let surface = text::canvas(width, height).ok()?;
    {
        let cr = Context::new(&surface).ok()?;
        paint_pane(
            &cr,
            f64::from(width),
            f64::from(height),
            f64::from(radius),
            dark,
            Tier::Menu,
        );
        let layout = text::new_layout(&cr);
        layout.set_font_description(Some(&font));
        layout.set_text(name);
        let (r, g, b) = ink(dark);
        cr.set_source_rgb(r, g, b);
        cr.move_to(10.0, f64::from(height - text_height) / 2.0);
        pangocairo::functions::show_layout(&cr, &layout);
    }
    text::picture(surface)
}

/// The applications of `windows`, each once, in the order their windows come.
fn window_apps(windows: &mut dyn Iterator<Item = &Window>) -> Vec<String> {
    let mut apps: Vec<String> = Vec::new();
    for window in windows.filter(|window| is_managed(window)) {
        let app_id = window_names(window).1;
        // Nekoland's own launcher and dialogs are part of the desktop, not applications.
        let own = [LAUNCHER_APP_ID, CONFIRM_APP_ID, KEYBOARD_APP_ID, SHOT_THUMBNAIL_APP_ID]
            .contains(&app_id.as_str());
        if !app_id.is_empty() && !own && !apps.contains(&app_id) {
            apps.push(app_id);
        }
    }
    apps
}

impl Nekoland {
    /// The Dock's tiles: all applications, the ones kept, the others running, and the
    /// minimized windows.
    fn dock_tiles(&mut self) -> Vec<Tile> {
        let active = self
            .focused_window()
            .filter(is_managed)
            .map(|window| window_names(&window).1);
        // What runs at all, for what quit; and what the Dock shows as running.
        let anywhere = window_apps(&mut self.all_windows());
        let running = window_apps(&mut self.dock_windows().iter());
        let same = |one: &str, other: &str| one.eq_ignore_ascii_case(other);
        self.note_recents(&anywhere);
        self.dock.was_running = anywhere;
        // An application brought forward has been attended to.
        if let Some(launcher) = active
            .as_ref()
            .and_then(|active| self.dock.launchers.get_mut(&active.to_lowercase()))
        {
            launcher.urgent = None;
        }

        self.dock.started.retain(|app_id| running.iter().any(|now| same(now, app_id)));
        for app_id in &running {
            if !self.dock.started.iter().any(|started| same(started, app_id)) {
                self.dock.started.push(app_id.clone());
            }
        }

        let mut tile = |app_id: &str, is_running: bool, kept: bool| {
            let info = self.apps.info(app_id);
            let launcher = self.dock.launchers.get(&app_id.to_lowercase());
            Tile::App {
                app_id: app_id.to_string(),
                name: info
                    .name
                    .clone()
                    .unwrap_or_else(|| app_id.rsplit('.').next().unwrap_or(app_id).to_string()),
                icon: info.icon_name.clone(),
                running: is_running,
                active: active.as_deref().is_some_and(|active| same(active, app_id)),
                kept,
                badge: launcher
                    .filter(|launcher| launcher.count_visible && launcher.count > 0)
                    .map(|launcher| launcher.count.to_string()),
                progress: launcher
                    .filter(|launcher| launcher.progress_visible)
                    .map(|launcher| (launcher.progress.clamp(0.0, 1.0) * 1000.0).round() as u16),
                urgent: launcher.and_then(|launcher| launcher.urgent),
            }
        };
        let kept = &self.config.dock;
        let mut tiles = vec![Tile::Apps];
        for app_id in kept {
            let is_running = running.iter().any(|running| same(running, app_id));
            tiles.push(tile(app_id, is_running, true));
        }
        let others: Vec<String> = self
            .dock
            .started
            .iter()
            .filter(|app_id| !kept.iter().any(|kept| same(kept, app_id)))
            .cloned()
            .collect();
        let recents: Vec<String> = if self.config.dock_recents {
            self.dock
                .recents
                .iter()
                .filter(|app_id| !kept.iter().chain(&others).any(|shown| same(shown, app_id)))
                .cloned()
                .collect()
        } else {
            Vec::new()
        };
        if !others.is_empty() || !recents.is_empty() {
            tiles.push(Tile::Separator("running"));
            for app_id in others {
                tiles.push(tile(&app_id, true, false));
            }
            for app_id in recents {
                tiles.push(tile(&app_id, false, false));
            }
        }

        self.push_right_tiles(&mut tiles);
        // What plays, at the far end.
        if let Some(face) = self.dock.media_face.clone() {
            tiles.push(Tile::Separator("media"));
            tiles.push(Tile::Media(face));
        }
        tiles
    }

    /// As the Mac's recent applications: those not kept that ran and were quit, the
    /// latest first, if launchers list them. `anywhere` is what runs now; the list is
    /// written again when it changed.
    fn note_recents(&mut self, anywhere: &[String]) {
        let same = |one: &str, other: &str| one.eq_ignore_ascii_case(other);
        let mut recents_changed = false;
        for app_id in std::mem::take(&mut self.dock.was_running) {
            let quit = !anywhere.iter().any(|now| same(now, &app_id));
            let kept = self.config.dock.iter().any(|kept| same(kept, &app_id));
            // Read only for one that quit: this is every frame, and reading it is the disk.
            let listed = || {
                gio::DesktopAppInfo::new(&format!("{app_id}.desktop")).is_some_and(|info| info.should_show())
            };
            if quit && !kept && listed() {
                self.dock.recents.retain(|recent| !same(recent, &app_id));
                self.dock.recents.insert(0, app_id);
                self.dock.recents.truncate(RECENTS);
                recents_changed = true;
            }
        }
        if recents_changed {
            if let Some(path) = config::config_file(RECENTS_FILE) {
                let text = self.dock.recents.join("\n");
                let sent = self
                    .dock
                    .recents_writer
                    .as_ref()
                    .is_some_and(|tx| tx.send((path.clone(), text.clone())).is_ok());
                if !sent {
                    let (tx, rx) = mpsc::channel::<(PathBuf, String)>();
                    match std::thread::Builder::new().name("nekoland-recents".into()).spawn(move || {
                        while let Ok(mut pending) = rx.recv() {
                            while let Ok(newer) = rx.try_recv() {
                                pending = newer;
                            }
                            let (path, text) = pending;
                            let written = std::fs::create_dir_all(path.parent().unwrap_or(&path))
                                .and_then(|()| config::write_whole(&path, &text));
                            if let Err(err) = written {
                                tracing::warn!("{}: {err}", path.display());
                            }
                        }
                    }) {
                        Ok(_) => {
                            let _ = tx.send((path, text));
                            self.dock.recents_writer = Some(tx);
                        }
                        Err(err) => tracing::warn!("recents save: {err}"),
                    }
                }
            }
        }
    }

    /// The Dock's right end: kept folders, minimized windows, and the Trash last.
    fn push_right_tiles(&mut self, tiles: &mut Vec<Tile>) {
        tiles.push(Tile::Separator("right"));
        for index in 0..self.config.stacks.len() {
            let stack = &self.config.stacks[index];
            let (path, sort, show) = (stack.folder(), stack.sort, stack.show);
            let covers = self
                .folder_items(&path, sort)
                .1
                .iter()
                .take(3)
                .cloned()
                .collect();
            tiles.push(Tile::Stack {
                index,
                name: stacks::folder_name(&path),
                show,
                covers,
                path,
            });
        }
        self.minimized.retain(|(window, _)| window.alive());
        let minimized: Vec<Window> = self.minimized.iter().map(|(window, _)| window.clone()).collect();
        if !self.config.dock_minimize_into_app {
            for window in minimized {
                let (title, app_id) = window_names(&window);
                let info = self.apps.info(&app_id);
                tiles.push(Tile::Window {
                    title: if title.is_empty() {
                        info.name.clone().unwrap_or(app_id)
                    } else {
                        title
                    },
                    icon: info.icon_name.clone(),
                    window,
                });
            }
        }
        tiles.push(Tile::Trash {
            full: self.trash_full(),
        });
    }

    /// What is in a kept folder, read again on a thread when it has changed since it was last
    /// read, and when it changed as of the items given; until the first read is done it is
    /// empty.
    pub(crate) fn folder_items(&mut self, path: &Path, sort: Sort) -> (i64, &[Item]) {
        let index = match self.dock.folders.iter().position(|folder| folder.path == path) {
            Some(index) => index,
            None => {
                self.dock.folders.push(Folder {
                    path: path.to_path_buf(),
                    sort,
                    changed: i64::MIN,
                    checked: Instant::now() - FOLDER_CHECK,
                    items: Vec::new(),
                    reading: None,
                });
                self.dock.folders.len() - 1
            }
        };
        let folder = &mut self.dock.folders[index];
        if let Some(reading) = &folder.reading {
            if let Some((changed, items)) = reading.lock().ok().and_then(|mut read| read.take()) {
                if let Some(mut items) = items {
                    // The order may have been changed while it was read.
                    stacks::sort_items(&mut items, folder.sort);
                    folder.items = items;
                }
                folder.changed = changed;
                folder.reading = None;
            }
        }
        if folder.sort != sort {
            stacks::sort_items(&mut folder.items, sort);
            folder.sort = sort;
        }
        if folder.reading.is_none() && folder.checked.elapsed() >= FOLDER_CHECK {
            folder.reading = Some(stacks::read_folder_on_a_thread(
                path.to_path_buf(),
                sort,
                folder.changed,
            ));
            folder.checked = Instant::now();
        }
        let folder = &self.dock.folders[index];
        (folder.changed, &folder.items)
    }

    /// Whether anything is in the Trash, watched in the background so frames never block.
    fn trash_full(&mut self) -> bool {
        self.dock.trash.full()
    }

    /// A file's or folder's picture, kept for the next frame.
    fn file_icon(&mut self, item: &Item, dark: bool) -> Option<ImageSurface> {
        let look = (dark, text::picture_scale());
        let key = (item.path.clone(), look);
        if let Some(icon) = self.dock.file_icons.get(&key) {
            return icon.clone();
        }
        // Its kind's icon until its picture is read.
        let waits = text::icon_waits();
        let icon = stacks::kind_icon(item, 64, ink(dark));
        let picture = stacks::picture_path(item);
        if picture.is_none() && text::icon_waits() != waits {
            return icon;
        }
        self.dock.file_icons.insert(key, icon.clone());
        if let Some(picture) = picture {
            let size = 64 * look.1;
            let read = stacks::read_on_a_thread(picture, Size::from((size, size)));
            self.dock.file_icon_reads.push((item.path.clone(), look, read));
        }
        icon
    }

    /// Pictures read since the last frame take the place of their kinds' icons, and what
    /// shows them is drawn again.
    fn take_read_file_icons(&mut self) {
        let mut read = Vec::new();
        self.dock.file_icon_reads.retain(|(path, dark, reading)| {
            match reading.lock().ok().and_then(|mut reading| reading.take()) {
                Some(pixels) => {
                    read.push((path.clone(), *dark, pixels));
                    false
                }
                None => true,
            }
        });
        for (path, dark, pixels) in read {
            let Some(icon) = pixels.and_then(stacks::pixels_surface) else {
                continue;
            };
            if let Some(cached) = self.dock.file_icons.get(&(path, dark)) {
                *cached = Some(icon);
            }
            self.dock.drawn = None;
            if let Some(stack) = self.dock.stack.as_mut() {
                stack.drawn = None;
            }
        }
    }

    /// A folder's own icon, as its file manager shows it, trimmed as an application's is.
    fn folder_icon(&mut self, path: &Path, size: i32, dark: bool) -> Option<ImageSurface> {
        let names = stacks::icon_names(path).unwrap_or_default();
        names
            .iter()
            .chain(std::iter::once(&"folder".to_string()))
            .find_map(|name| self.dock_icon(name, size, dark))
    }

    fn dock_shown(&self) -> bool {
        self.fullscreen_window().is_none() && self.dock.hidden < 1.0
    }

    /// Whether an auto-hidden Dock is to be in: the pointer at the bottom edge or on it,
    /// or something of it in use.
    fn dock_wanted(&self, pointer: Option<Point<f64, Logical>>) -> bool {
        if !self.config.dock_autohide {
            return true;
        }
        let dock_menu = self
            .menu_bar
            .menu()
            .is_some_and(|open| open.title.is_none());
        let in_use = dock_menu
            || self.dock.drag.is_some()
            || self.dock.resizing.is_some()
            || self.dock.press.is_some()
            || self.dock.keyboard.is_some()
            || self.dock.stack.is_some()
            || self.dock.preview.is_some()
            || !self.dock.minimizing.is_empty()
            || !self.dock.restoring.is_empty()
            || self
                .dock
                .incoming
                .as_ref()
                .is_some_and(|(_, slot)| slot.is_some());
        let pointed = pointer.is_some_and(|pos| {
            let at_edge = self
                .dock_frame()
                .is_some_and(|frame| frame.point(pos).y >= f64::from(frame.size().h) - 1.0);
            at_edge || (self.dock.hidden < 1.0 && self.dock_covers(pos))
        });
        in_use || pointed
    }

    fn output_rect(&self) -> Option<Rectangle<i32, Logical>> {
        let output = self.space.outputs().next()?;
        self.space.output_geometry(output)
    }

    pub(crate) fn dock_frame(&self) -> Option<Frame> {
        Some(Frame {
            side: self.config.dock_position,
            area: self.output_rect()?,
        })
    }

    /// Where the Dock is in the turned output, `width` long.
    fn dock_rect_of(&self, width: i32) -> Option<Rectangle<i32, Logical>> {
        let size = self.dock_frame()?.size();
        let height = self.dock_sizes().height;
        let hidden = (ease_out(self.dock.hidden) * f64::from(height + MARGIN)).round() as i32;
        Some(Rectangle::new(
            ((size.w - width) / 2, size.h - MARGIN - height + hidden).into(),
            (width, height).into(),
        ))
    }

    /// Where the Dock is drawn now in the turned output, longer for its magnified icons.
    fn dock_rect(&self) -> Option<Rectangle<i32, Logical>> {
        let (_, extra) = self.magnified_offsets();
        self.dock_rect_of((self.dock.shown_width + extra).round() as i32)
    }

    fn dock_sizes(&self) -> Sizes {
        Sizes::of(self.config.dock_size)
    }

    /// How much bigger the icon under the pointer grows; 1 when they do not.
    fn magnify_scale(&self) -> f64 {
        if self.config.dock_magnify {
            self.config.dock_magnify_scale.clamp(1.0, MAX_MAGNIFY)
        } else {
            1.0
        }
    }

    /// How far each tile is pushed along by the magnified ones before it, and how much
    /// wider the Dock is for them all.
    fn magnified_offsets(&self) -> (Vec<f64>, f64) {
        let mut offsets = Vec::with_capacity(self.dock.motions.len());
        let mut extra = 0.0;
        let s = self.dock_sizes();
        for (tile, motion) in self.dock.tiles.iter().zip(&self.dock.motions) {
            offsets.push(extra);
            extra += f64::from(tile.width(s.art) + s.gap) * (motion.zoom - 1.0);
        }
        (offsets, extra)
    }

    /// How far the icons stand above the Dock: magnified, jumping, and with their badges.
    fn dock_rise(&self) -> i32 {
        let zoom = self
            .dock
            .motions
            .iter()
            .map(|motion| motion.zoom)
            .fold(1.0, f64::max);
        let art = f64::from(self.dock_sizes().art);
        let apps = self.dock.tiles.iter().filter_map(|tile| match tile {
            Tile::App { badge, urgent, .. } => Some((badge.is_some(), urgent.is_some())),
            _ => None,
        });
        let (badged, hopping) = apps.fold((false, false), |(badged, hopping), (badge, urgent)| {
            (badged || badge, hopping || urgent)
        });
        let hop = if hopping { self.hop_height(false) } else { 0.0 };
        // Room too for what stands over a magnified icon's top: its badge.
        let overhang = if badged { zoom * BADGE_OVERHANG } else { 0.0 };
        (art * (zoom - 1.0 + overhang) + hop).ceil() as i32
    }

    /// How high an icon asking for attention jumps: in the room between it, lifted or
    /// magnified, and its name over it, which stays where it is, with its badge.
    fn hop_height(&self, badged: bool) -> f64 {
        let s = self.dock_sizes();
        let overhang = if badged {
            f64::from(s.art) * self.magnify_scale() * BADGE_OVERHANG
        } else {
            0.0
        };
        (f64::from(s.pad + POPUP_GAP) - LIFT - overhang - HOP_CLEARANCE).max(0.0)
    }

    /// How high an icon asking for attention is in its jump: it jumps until its
    /// application is brought forward, as the Mac's do.
    fn hop(&self, tile: &Tile) -> f64 {
        let Tile::App { urgent: Some(since), badge, .. } = tile else {
            return 0.0;
        };
        let t = (since.elapsed().as_secs_f64() / HOP_TIME).fract();
        self.hop_height(badge.is_some()) * (std::f64::consts::PI * t).sin()
    }

    /// Takes what an application said its icon is to show.
    pub fn dock_launcher(&mut self, sender: String, app_id: &str, update: &LauncherUpdate) {
        let launcher = self.dock.launchers.entry(app_id.to_lowercase()).or_default();
        launcher.sender = sender;
        if let Some(count) = update.count {
            launcher.count = count;
        }
        if let Some(visible) = update.count_visible {
            launcher.count_visible = visible;
        }
        if let Some(progress) = update.progress {
            launcher.progress = progress;
        }
        if let Some(visible) = update.progress_visible {
            launcher.progress_visible = visible;
        }
        match update.urgent {
            Some(true) if launcher.urgent.is_none() => launcher.urgent = Some(Instant::now()),
            Some(false) => launcher.urgent = None,
            _ => {}
        }
    }

    /// How far along the downloads and updates the Dock shows are, the least done of them.
    pub fn dock_progress(&self) -> Option<f64> {
        self.dock
            .launchers
            .values()
            .filter(|launcher| launcher.progress_visible)
            .map(|launcher| launcher.progress.clamp(0.0, 1.0))
            .min_by(f64::total_cmp)
    }

    /// Forgets what the program that had the bus name `sender` said, now that it is gone.
    pub fn dock_launcher_gone(&mut self, sender: &str) {
        self.dock.launchers.retain(|_, launcher| launcher.sender != sender);
    }

    /// Where a tile is drawn now on the output.
    fn tile_rect(&self, index: usize) -> Option<Rectangle<i32, Logical>> {
        Some(self.dock_frame()?.rect_i32(self.turned_tile_rect(index)?))
    }

    /// Where a tile is drawn now in the turned output, art and all, lifted or magnified if
    /// it is: a magnified one grows up and out from the middle of its bottom.
    fn turned_tile_rect(&self, index: usize) -> Option<Rectangle<i32, Logical>> {
        let dock = self.dock_rect()?;
        let motion = self.dock.motions.get(index)?;
        let s = self.dock_sizes();
        let width = f64::from(self.dock.tiles.get(index)?.width(s.art)) * motion.zoom;
        let art = f64::from(s.art) * motion.zoom;
        let offset = self.magnified_offsets().0.get(index).copied().unwrap_or(0.0);
        Some(Rectangle::new(
            (
                dock.loc.x + (motion.x + offset).round() as i32,
                dock.loc.y + s.pad + s.art - art.round() as i32 - (motion.lift * LIFT).round() as i32,
            )
                .into(),
            (width.round() as i32, art.round() as i32).into(),
        ))
    }

    /// How far a fully magnified icon stands above the Dock, which everything that opens
    /// from a tile stands over, so that it opens as high however magnified the tile is.
    fn full_rise(&self) -> i32 {
        (f64::from(self.dock_sizes().art) * (self.magnify_scale() - 1.0)).ceil() as i32
    }

    /// The strip across the Dock at a tile, on the output, from its edge out to the Dock's
    /// far side or, `magnified`, as far as a fully magnified icon stands.
    fn dock_anchor(&self, index: usize, magnified: bool) -> Option<Rectangle<i32, Logical>> {
        let frame = self.dock_frame()?;
        let (along, width, out) = if magnified {
            let dock = self.dock_rect()?;
            let tile = self.turned_tile_rect(index)?;
            (tile.loc.x, tile.size.w, dock.loc.y - self.full_rise())
        } else {
            let dock = self.dock_rect_of(self.dock.width)?;
            let (start, width) = *self.dock.spans.get(index)?;
            (dock.loc.x + start, width, dock.loc.y)
        };
        let edge = frame.size().h;
        Some(frame.rect_i32(Rectangle::new((along, out).into(), (width, edge - out).into())))
    }

    /// Where a popup `size` big opens from a tile.
    fn popup_loc(
        &self,
        index: usize,
        magnified: bool,
        size: Size<i32, Logical>,
    ) -> Option<Point<i32, Logical>> {
        let area = self.output_rect()?;
        let anchor = self.dock_anchor(index, magnified)?;
        Some(beside(self.config.dock_position, area, anchor, size, POPUP_GAP))
    }

    /// An icon by name, its art trimmed and fitted to `size`, kept for the next frame.
    pub(crate) fn dock_icon(&mut self, name: &str, size: i32, dark: bool) -> Option<ImageSurface> {
        // Calendar's shows the day, so it is kept once for each day.
        let key = if name == text::CALENDAR_ICON {
            format!("{name}@{}", text::today())
        } else {
            name.to_string()
        };
        // Kept by its pixels: what is shown enlarged is drawn denser, and wants its own.
        let key = (key, size * text::picture_scale(), dark);
        if let Some(icon) = self.dock.icons.get(&key) {
            return icon.clone();
        }
        let waits = text::icon_waits();
        let icon =
            text::named_icon(name, "", (size * 3).max(96), ink(dark)).and_then(|icon| trimmed(icon, size));
        if text::icon_waits() == waits {
            self.dock.icons.insert(key, icon.clone());
        }
        icon
    }

    /// Lays the tiles out across the Dock, with room left at `gap` for a dragged icon.
    fn lay_out(tiles: &[Tile], gap: Option<usize>, s: Sizes) -> (Vec<(i32, i32)>, i32) {
        let mut spans = Vec::with_capacity(tiles.len());
        let mut x = s.pad;
        for (index, tile) in tiles.iter().enumerate() {
            if gap == Some(index) {
                x += s.art + s.gap;
            }
            spans.push((x, tile.width(s.art)));
            x += tile.width(s.art) + s.gap;
        }
        if gap == Some(tiles.len()) {
            x += s.art + s.gap;
        }
        (spans, x - s.gap + s.pad)
    }

    /// Brings the Dock up to date before a frame: what it shows, where everything is on
    /// its way, and what opens over it.
    pub fn refresh_dock(&mut self) {
        self.take_read_file_icons();
        self.open_listed_stack();
        let now = Instant::now();
        let dt = self
            .dock
            .last_tick
            .map_or(0.0, |last| now.duration_since(last).as_secs_f64().min(0.1));
        self.dock.last_tick = Some(now);
        let pointer = self.seat.get_pointer().map(|pointer| pointer.current_location());
        let turned = pointer
            .zip(self.dock_frame())
            .map(|(pos, frame)| frame.point(pos));
        let dark = self.menu_bar_dark();
        let menu_open = self.menu_bar.menu().is_some();
        self.refresh_media(now, dt);

        let mut tiles = self.dock_tiles();
        let running = |tiles: &[Tile], app_id: &str| {
            tiles.iter().any(|tile| {
                matches!(tile, Tile::App { app_id: id, running: true, .. } if id.eq_ignore_ascii_case(app_id))
            })
        };
        self.dock
            .launching
            .retain(|(app_id, at)| !running(&tiles, app_id) && at.elapsed() < LAUNCH_TIMEOUT);
        self.dock
            .minimizing
            .retain(|(window, _, at)| window.alive() && at.elapsed().as_secs_f64() < MINIMIZE_TIME);
        self.dock
            .restoring
            .retain(|(window, _, at)| window.alive() && at.elapsed().as_secs_f64() < MINIMIZE_TIME);

        let gap = self.make_room_for_drag(&mut tiles, turned);
        if self
            .dock
            .tiles
            .iter()
            .map(Tile::key)
            .ne(tiles.iter().map(Tile::key))
        {
            self.dock.hovered = None;
            self.dock.press = None;
        }
        let (spans, width) = Self::lay_out(&tiles, gap, self.dock_sizes());

        // Everything moves toward where it goes.
        let approach = 1.0 - (-dt / (MOVE_TIME / 3.0)).exp();
        if self.dock.shown_width == 0.0 {
            self.dock.shown_width = f64::from(width);
        }
        self.dock.shown_width += (f64::from(width) - self.dock.shown_width) * approach;
        let step = dt / SLIDE_TIME;
        self.dock.hidden = if self.dock_wanted(pointer) {
            (self.dock.hidden - step).max(0.0)
        } else {
            (self.dock.hidden + step).min(1.0)
        };
        if (self.dock.shown_width - f64::from(width)).abs() < 0.5 {
            self.dock.shown_width = f64::from(width);
        }
        self.move_tiles(&tiles, &spans, width, turned, menu_open, dt);
        self.dock.tiles = tiles;
        self.dock.spans = spans;
        self.dock.width = width;

        if menu_open || !self.dock_shown() {
            self.close_dock_stack();
            self.close_media_card();
        }
        self.refresh_card(dark, now, dt);
        self.refresh_preview(pointer, dark, menu_open, now);
        self.refresh_stack(pointer, dark, false);
        self.refresh_stack(None, dark, true);
        // A hidden Dock is drawn again as it comes back, against what it last showed.
        if self.dock_shown() {
            self.draw_dock(dark, now);
        }
        self.dock_badges();
        self.refresh_dock_popups(dark, menu_open);
    }

    /// A dragged icon leaves its place, and the others of its kind make room where it
    /// would go: kept applications after the button for all of them, folders after the
    /// line at the right end. Returns where the room is among `tiles`.
    fn make_room_for_drag(&mut self, tiles: &mut Vec<Tile>, turned: Option<Point<f64, Logical>>) -> Option<usize> {
        // One dragged from the grid leaves its place only to take a new one.
        let mut gap = None;
        let dragged = match &self.dock.drag {
            Some(drag) => Some((drag.what.key(), matches!(drag.what, Dragged::Stack { .. }), true)),
            None => self
                .dock
                .incoming
                .as_ref()
                .filter(|_| self.apps_shown())
                .map(|(app_id, _)| (Key::App(app_id.clone()), false, false)),
        };
        if let Some((key, stack, leaves)) = dragged {
            let kept = tiles.clone();
            tiles.retain(|tile| tile.key() != key);
            let (start, alike): (usize, fn(&Tile) -> bool) = match stack {
                false => (1, |tile| matches!(tile, Tile::App { kept: true, .. })),
                true => (
                    tiles
                        .iter()
                        .position(|tile| *tile == Tile::Separator("right"))
                        .map_or(tiles.len(), |at| at + 1),
                    |tile| matches!(tile, Tile::Stack { .. }),
                ),
            };
            let count = tiles[start..].iter().take_while(|tile| alike(tile)).count();
            let (spans, width) = Self::lay_out(tiles, None, self.dock_sizes());
            let slot = match (turned, self.dock_rect_of(width)) {
                (Some(pos), Some(rect)) if pos.y >= f64::from(rect.loc.y) - REMOVE_DISTANCE => {
                    let x = pos.x - f64::from(rect.loc.x);
                    Some(
                        spans[start..start + count]
                            .iter()
                            .filter(|(start, width)| f64::from(start + width / 2) < x)
                            .count(),
                    )
                }
                _ => None,
            };
            gap = slot.map(|slot| slot + start);
            if let Some(drag) = self.dock.drag.as_mut() {
                drag.slot = slot;
            }
            if let Some((_, incoming)) = self.dock.incoming.as_mut() {
                *incoming = slot;
            }
            if !leaves && slot.is_none() {
                *tiles = kept;
            }
        }
        gap
    }

    /// Moves each tile on its way: toward its place across the Dock, lifted or grown by
    /// how near the pointer is, and its dot toward the size it has.
    fn move_tiles(
        &mut self,
        tiles: &[Tile],
        spans: &[(i32, i32)],
        width: i32,
        turned: Option<Point<f64, Logical>>,
        menu_open: bool,
        dt: f64,
    ) {
        let approach = 1.0 - (-dt / (MOVE_TIME / 3.0)).exp();
        let hovered_key = self
            .dock
            .hovered
            .filter(|_| !menu_open && self.dock.drag.is_none())
            .and_then(|index| self.dock.tiles.get(index))
            .map(Tile::key);
        // As on the Mac, icons grow by how near the pointer is to where each would be at
        // its size, while it is over the Dock or the icons grown out of it.
        let magnify = self.magnify_scale();
        let rise = f64::from(self.dock_rise());
        let pointed = turned.filter(|pos| {
            magnify > 1.0
                && !menu_open
                && self.dock.drag.is_none()
                && self.dock.resizing.is_none()
                && self.dock.stack.is_none()
                && self.dock_shown()
                && self.dock_rect().is_some_and(|rect| {
                    let rect = rect.to_f64();
                    pos.x >= rect.loc.x
                        && pos.x < rect.loc.x + rect.size.w
                        && pos.y >= rect.loc.y - rise
                        && pos.y < rect.loc.y + rect.size.h
                })
        });
        let base = self.dock_rect_of(width).map(|rect| f64::from(rect.loc.x));
        let s = self.dock_sizes();
        let range = MAGNIFY_RANGE * f64::from(s.art + s.gap);
        let zoom_to = |start: i32, tile_width: i32| match (pointed, base) {
            (Some(pos), Some(left)) => {
                let distance = (pos.x - (left + f64::from(start) + f64::from(tile_width) / 2.0)).abs();
                magnification(distance / range, magnify)
            }
            _ => 1.0,
        };
        // While a menu or a stack opened from the Dock is open, its icons stay as they were,
        // as on the Mac.
        let held = self.dock.stack.is_some()
            || self.dock.card.as_ref().is_some_and(|card| card.closing.is_none())
            || self
                .menu_bar
                .menu()
                .is_some_and(|open| open.title.is_none());
        let follow = if held {
            0.0
        } else {
            1.0 - (-dt / MAGNIFY_TIME).exp()
        };
        let old = std::mem::take(&mut self.dock.motions);
        self.dock.motions = tiles
            .iter()
            .zip(spans)
            .map(|(tile, (target, tile_width))| {
                let key = tile.key();
                // Magnified icons grow instead of lifting.
                // What plays is not an icon: it neither lifts nor grows.
                let icon = !matches!(tile, Tile::Media(_));
                let lift_to = if Some(&key) == hovered_key.as_ref() && magnify <= 1.0 && icon {
                    1.0
                } else {
                    0.0
                };
                let zoom_to = if icon { zoom_to(*target, *tile_width) } else { 1.0 };
                let dot_to = match tile {
                    Tile::App { active: true, .. } => ACTIVE_DOT,
                    _ => DOT,
                };
                match old.iter().find(|motion| motion.key == key) {
                    Some(motion) => {
                        let mut x = motion.x + (f64::from(*target) - motion.x) * approach;
                        if (x - f64::from(*target)).abs() < 0.5 {
                            x = f64::from(*target);
                        }
                        let step = dt / LIFT_TIME;
                        let lift = if lift_to > motion.lift {
                            (motion.lift + step).min(1.0)
                        } else {
                            (motion.lift - step).max(0.0)
                        };
                        let mut zoom = motion.zoom + (zoom_to - motion.zoom) * follow;
                        if (zoom - zoom_to).abs() < 0.002 {
                            zoom = zoom_to;
                        }
                        let (mut dot, mut dot_speed) = (motion.dot, motion.dot_speed);
                        crate::motion::swing(&mut dot, &mut dot_speed, dot_to, DOT_RATE, DOT_DAMPING, dt);
                        if !self.config.animations || ((dot - dot_to).abs() < 0.01 && dot_speed.abs() < 0.1) {
                            (dot, dot_speed) = (dot_to, 0.0);
                        }
                        Motion { key, x, lift, zoom, dot, dot_speed }
                    }
                    None => Motion {
                        key,
                        x: f64::from(*target),
                        lift: 0.0,
                        zoom: 1.0,
                        dot: dot_to,
                        dot_speed: 0.0,
                    },
                }
            })
            .collect();
    }

    /// How big a tile is drawn now, and how solid: smaller while pressed, coming back with
    /// a little bounce, and breathing while its application starts.
    fn tile_scale(&self, tile: &Tile) -> (f64, f64) {
        let key = tile.key();
        if let Some(press) = self.dock.press.as_ref().filter(|press| press.key == key) {
            let t = press.at.elapsed().as_secs_f64() / PRESS_TIME;
            return (1.0 - (1.0 - PRESSED_SCALE) * ease_out(t), 1.0);
        }
        if let Some((_, at)) = self.dock.bounce.as_ref().filter(|(bounced, _)| *bounced == key) {
            let t = at.elapsed().as_secs_f64() / BOUNCE_TIME;
            if t < 1.0 {
                return (PRESSED_SCALE + (1.0 - PRESSED_SCALE) * ease_out_back(t), 1.0);
            }
        }
        if let Tile::App { app_id, .. } = tile {
            if let Some((_, at)) = self.dock.launching.iter().find(|(id, _)| id == app_id) {
                let phase = at.elapsed().as_secs_f64() / BREATHE_TIME * std::f64::consts::TAU;
                let breath = (1.0 - phase.cos()) / 2.0;
                return (1.0 - 0.1 * breath, 1.0 - 0.4 * breath);
            }
        }
        (1.0, 1.0)
    }

    /// Draws the media tile in a picture of its own, where it changed.
    fn draw_media(&mut self, dark: bool) {
        let Some(index) = self
            .dock
            .tiles
            .iter()
            .position(|tile| matches!(tile, Tile::Media(_)))
        else {
            self.dock.media_layer = None;
            return;
        };
        let Tile::Media(face) = &self.dock.tiles[index] else {
            return;
        };
        let art = self.dock_sizes().art;
        let cover_of = self
            .dock
            .media
            .as_ref()
            .and_then(|media| media.player.as_ref())
            .and_then(|player| player.art.clone());
        let drawn = (face.clone(), art, dark, cover_of);
        if self
            .dock
            .media_layer
            .as_ref()
            .is_some_and(|layer| layer.drawn.as_ref() == Some(&drawn))
        {
            return;
        }
        let face = face.clone();
        let width = self.dock.tiles[index].width(art);
        let pad = media_pad(art);
        let Ok(surface) = text::canvas(width + 2 * pad, art) else {
            return;
        };
        let waits = text::icon_waits();
        let cover = self.dock.media.as_mut().and_then(|media| {
            media
                .cover(64 * text::picture_scale())
                .map(|(cover, _)| cover.clone())
        });
        if let Ok(cr) = Context::new(&surface) {
            media::draw_tile(
                &cr,
                (f64::from(pad), 0.0, f64::from(art)),
                &face,
                cover.as_ref(),
                dark,
            );
        }
        self.dock.media_layer = text::picture(surface).map(|picture| MediaLayer {
            picture,
            drawn: (text::icon_waits() == waits).then_some(drawn),
        });
    }

    /// Spring-loading: files held over a folder open it in the file manager, and over an
    /// application bring its windows forward, where the drag goes on. `target` is the tile
    /// they are held over.
    fn spring_load(&mut self, target: Option<Key>) {
        let held = target.filter(|key| matches!(key, Key::Stack(_) | Key::App(_)));
        let mut sprung = None;
        match (&mut self.dock.spring, held) {
            (Some((was, at, opened)), Some(held)) if *was == held => {
                if !*opened && at.elapsed().as_secs_f64() >= SPRING_TIME {
                    *opened = true;
                    sprung = Some(held);
                }
            }
            (spring, held) => *spring = held.map(|held| (held, Instant::now(), false)),
        }
        match sprung {
            Some(Key::Stack(folder)) => open_path(&folder),
            Some(Key::App(app_id)) => self.bring_app(&app_id),
            _ => {}
        }
    }

    /// Where each tile is drawn, as `Drawn::placed` keeps it, `offsets` being how far
    /// magnified icons push each aside.
    fn placed_tiles(&self, offsets: &[f64]) -> Vec<(i32, u16, u8, u8, u16, u16)> {
        self.dock
            .tiles
            .iter()
            .zip(&self.dock.motions)
            .zip(offsets)
            .map(|((tile, motion), offset)| {
                let (scale, alpha) = self.tile_scale(tile);
                (
                    ((motion.x + offset) * 2.0).round() as i32,
                    ((motion.lift * LIFT + self.hop(tile)) * 4.0).round() as u16,
                    (scale * 200.0).round() as u8,
                    (alpha * 100.0).round() as u8,
                    (motion.zoom * 1000.0).round() as u16,
                    (motion.dot * 20.0).round() as u16,
                )
            })
            .collect()
    }

    /// Draws the Dock's pane `width` long again when what it is drawn as changed. Returns
    /// `None` when there was no picture to draw it in.
    fn draw_dock_pane(&mut self, width: i32, dark: bool, s: Sizes) -> Option<()> {
        let (glass, side) = (self.config.dock_glass, self.config.dock_position);
        let turn = |long: i32, high: i32| match side {
            DockPosition::Bottom => (long, high),
            _ => (high, long),
        };
        let pane_drawn = (width, dark, glass, side, s.height, s.radius);
        // Whatever forgot what was drawn, as a change of scale, forgets the pane too.
        if self.dock.drawn.is_none()
            || self.dock.pane_drawn != Some(pane_drawn)
            || self.dock.picture.is_none()
        {
            let (pane_width, pane_height) = turn(width.max(1), s.height);
            let pane = text::canvas(pane_width, pane_height).ok()?;
            if let Ok(cr) = Context::new(&pane) {
                // Without glass under it, its tint is the more solid one, to read on.
                paint_pane(
                    &cr,
                    f64::from(pane_width),
                    f64::from(pane_height),
                    f64::from(s.radius),
                    dark,
                    if glass { Tier::Bar } else { Tier::Menu },
                );
            }
            self.dock.picture = text::picture(pane);
            self.dock.pane_drawn = Some(pane_drawn);
        }
        Some(())
    }

    fn draw_dock(&mut self, dark: bool, now: Instant) {
        if self
            .dock
            .bounce
            .as_ref()
            .is_some_and(|(_, at)| now.duration_since(*at).as_secs_f64() > BOUNCE_TIME)
        {
            self.dock.bounce = None;
        }
        let width = self.dock_rect().map_or(0, |rect| rect.size.w);
        let glass = self.config.dock_glass;
        let s = self.dock_sizes();
        let rise = self.dock_rise();
        let offsets = self.magnified_offsets().0;
        let target = self
            .dock
            .dnd
            .as_ref()
            .and(self.dock.pointer)
            .and_then(|pos| self.dock_tile_at(pos))
            .and_then(|index| self.dock.tiles.get(index))
            .filter(|tile| matches!(tile, Tile::App { .. } | Tile::Stack { .. } | Tile::Trash { .. }))
            .map(Tile::key);
        self.spring_load(target.clone());
        let drawn = Drawn {
            target,
            focused: self.dock_keyboard_index().map(|index| self.dock.tiles[index].key()),
            // Until a folder has gone all the way back in, its tile is still the button that
            // closed it: the folder's own icon returns where the last item lands.
            opened: (self.dock.stack.as_ref())
                .or(self.dock.closing.as_ref())
                .map(|stack| stack.folder.clone()),
            day: text::today(),
            dark,
            glass,
            art: s.art,
            width,
            rise,
            placed: self.placed_tiles(&offsets),
        };
        self.draw_media(dark);
        if self.dock.drawn.as_ref() == Some(&drawn)
            && same_for_icons(&self.dock.drawn_tiles, &self.dock.tiles)
            && self.dock.picture.is_some()
        {
            return;
        }

        let side = self.config.dock_position;
        let turn = |long: i32, high: i32| match side {
            DockPosition::Bottom => (long, high),
            _ => (high, long),
        };
        if self.draw_dock_pane(width, dark, s).is_none() {
            return;
        }
        // Icons are read at the biggest they grow to, and drawn down to the size they are.
        // While the Dock is resized its icons are scaled from the size it started at, rather
        // than made again at each size it passes; they are made once more when it is let go.
        let art = self.dock.resizing.map_or(s.art, |(_, start)| start);
        let big = (f64::from(art) * self.magnify_scale()).ceil() as i32;
        let (icons_width, icons_height) = turn(width.max(1), s.height + rise);
        let Ok(surface) = text::canvas(icons_width, icons_height) else {
            return;
        };
        let tiles = self.dock.tiles.clone();
        let waits = text::icon_waits();
        {
            let Ok(cr) = Context::new(&surface) else {
                return;
            };
            // Drawn as at the bottom, and turned onto the side.
            match side {
                DockPosition::Bottom => {}
                DockPosition::Left => {
                    cr.transform(Matrix::new(0.0, 1.0, -1.0, 0.0, f64::from(icons_width), 0.0))
                }
                DockPosition::Right => cr.transform(Matrix::new(0.0, 1.0, 1.0, 0.0, 0.0, 0.0)),
            }
            for (tile, placed) in tiles.iter().zip(&drawn.placed) {
                let (ax, ay, size) = self.paint_dock_tile(&cr, tile, placed, &drawn, s, big);
                mark_dock_tile(&cr, (ax, ay, size), &drawn, &tile.key());
            }
        }
        self.dock.icons_picture = text::picture(surface);
        self.dock.drawn = (text::icon_waits() == waits).then_some(drawn);
        self.dock.drawn_tiles = tiles;
    }

    /// Paints a tile of the Dock where `placed` has it, as at the bottom, and returns
    /// where its icon is and how large, in the Dock's own picture.
    fn paint_dock_tile(
        &mut self,
        cr: &Context,
        tile: &Tile,
        &(x, lift, scale, alpha, zoom, dot): &(i32, u16, u8, u8, u16, u16),
        drawn: &Drawn,
        s: Sizes,
        big: i32,
    ) -> (f64, f64, f64) {
        let (side, dark, rise) = (self.config.dock_position, drawn.dark, drawn.rise);
        let (r, g, b) = ink(dark);
        let x = f64::from(x) / 2.0;
        let zoom = f64::from(zoom) / 1000.0;
        let art = f64::from(s.art) * zoom;
        let y = f64::from(rise + s.pad + s.art) - art - f64::from(lift) / 4.0;
        let (scale, alpha) = (f64::from(scale) / 200.0, f64::from(alpha) / 100.0);
        // Pressed and breathing icons shrink around their middle.
        let inset = art * (1.0 - scale) / 2.0;
        let (ax, ay, size) = (x + inset, y + inset, art * scale);
        match tile {
            Tile::Apps => {
                cr.set_source_rgba(r, g, b, alpha);
                for row in -1..=1 {
                    for column in -1..=1 {
                        cr.arc(
                            x + art / 2.0 + f64::from(column) * art * 0.3 * scale,
                            y + art / 2.0 + f64::from(row) * art * 0.3 * scale,
                            art * 0.075 * scale,
                            0.0,
                            std::f64::consts::TAU,
                        );
                        let _ = cr.fill();
                    }
                }
            }
            Tile::Separator(_) => {
                let line = f64::from(s.art) * 0.8;
                cr.set_source_rgba(r, g, b, 0.18);
                cr.rectangle(
                    x,
                    f64::from(rise + s.pad) + (f64::from(s.art) - line) / 2.0,
                    1.0,
                    line,
                );
                let _ = cr.fill();
            }
            Tile::App {
                name,
                icon,
                running,
                badge,
                progress,
                ..
            } => {
                let image = icon.as_deref().and_then(|icon| self.dock_icon(icon, big, dark));
                let _ = cr.save();
                stand_upright(cr, side, ax + size / 2.0, ay + size / 2.0);
                match image {
                    Some(image) => paint_scaled(cr, &image, ax, ay, size / f64::from(big), alpha),
                    None => draw_initial(cr, ax, ay, size, name, dark),
                }
                if let Some(progress) = progress {
                    draw_progress(cr, ax, ay, size, f64::from(*progress) / 1000.0, dark);
                }
                if let Some(badge) = badge {
                    draw_badge(cr, ax + size, ay, size, badge, dark);
                }
                let _ = cr.restore();
                if *running && self.config.dock_indicators {
                    let dot = f64::from(dot) / 20.0;
                    text::rounded_rectangle(
                        cr,
                        x + art / 2.0 - dot / 2.0,
                        f64::from(rise + s.height) - 4.0 - DOT,
                        dot,
                        DOT,
                        DOT / 2.0,
                    );
                    cr.set_source_rgb(r, g, b);
                    let _ = cr.fill();
                }
            }
            // A window's picture is drawn over the Dock on its own, with nothing behind it;
            // what plays is drawn apart, in its own picture.
            Tile::Window { .. } | Tile::Media(_) => {}
            // An open folder's tile closes it, as the Mac's does: a chevron toward the
            // Dock's edge, on the fan's pill.
            Tile::Stack { path, .. } if drawn.opened.as_ref() == Some(path) => {
                paint_close_chevron(cr, (ax, ay, size), alpha, dark);
            }
            Tile::Stack {
                path, show, covers, ..
            } => {
                // As a stack, its newest items piled up, the newest on top.
                let piled: &[Item] = if *show == Show::Stack { covers } else { &[] };
                self.paint_stack_tile(cr, (path, piled), (ax, ay, size), (zoom, alpha), big, dark);
            }
            Tile::Trash { full } => {
                let name = if *full { "user-trash-full" } else { "user-trash" };
                if let Some(icon) = self.dock_icon(name, big, dark) {
                    let _ = cr.save();
                    stand_upright(cr, side, ax + size / 2.0, ay + size / 2.0);
                    paint_scaled(cr, &icon, ax, ay, size / f64::from(big), alpha);
                    let _ = cr.restore();
                }
            }
        }
        (ax, ay, size)
    }

    /// A kept folder's tile at `(x, y, size)`: the items `piled` up, the newest on top, or
    /// the folder's own icon when there are none to pile.
    fn paint_stack_tile(
        &mut self,
        cr: &Context,
        (path, piled): (&Path, &[Item]),
        (ax, ay, size): (f64, f64, f64),
        (zoom, alpha): (f64, f64),
        big: i32,
        dark: bool,
    ) {
        let _ = cr.save();
        stand_upright(cr, self.config.dock_position, ax + size / 2.0, ay + size / 2.0);
        let images: Vec<ImageSurface> = piled.iter().filter_map(|item| self.file_icon(item, dark)).collect();
        if images.is_empty() {
            if let Some(icon) = self.folder_icon(path, big, dark) {
                let _ = cr.save();
                cr.translate(ax, ay);
                stacks::paint_fitted(cr, &icon, size, alpha);
                let _ = cr.restore();
            }
        }
        for (index, image) in images.iter().enumerate().rev() {
            let (turn, shrink) = [(0.0, 1.0), (-0.08, 0.9), (0.08, 0.82)][index];
            let piece = size * shrink;
            let _ = cr.save();
            cr.translate(ax + size / 2.0, ay + size / 2.0 - index as f64 * 2.0 * zoom);
            cr.rotate(turn);
            cr.translate(-piece / 2.0, -piece / 2.0);
            stacks::paint_fitted(cr, image, piece, alpha);
            let _ = cr.restore();
        }
        let _ = cr.restore();
    }

    /// Opens, keeps or closes the pictures of the pointed-at application's windows.
    fn refresh_preview(
        &mut self,
        pointer: Option<Point<f64, Logical>>,
        dark: bool,
        menu_open: bool,
        now: Instant,
    ) {
        let quiet = !menu_open
            && self.dock.press.is_none()
            && self.dock.drag.is_none()
            && self.dock.stack.is_none()
            && self.dock.dnd.is_none()
            && self.overview.is_none()
            && self.dock_shown();
        let candidate =
            self.dock
                .hovered
                .filter(|_| quiet)
                .and_then(|index| match self.dock.tiles.get(index) {
                    Some(Tile::App {
                        app_id,
                        running: true,
                        ..
                    }) => Some((index, app_id.clone())),
                    _ => None,
                });
        let showing = self.dock.preview.as_ref().map(|preview| preview.app_id.clone());
        let dock_top = f64::from(self.dock_rect().map_or(0, |rect| rect.loc.y));
        let frame = self.dock_frame();
        let target = match (&candidate, showing) {
            _ if !quiet => None,
            // Resting long enough on an icon, or moving to another while pictures show.
            (Some((_, app_id)), showing)
                if showing.is_some()
                    || self
                        .dock
                        .hovered_since
                        .is_some_and(|since| now.duration_since(since) >= PREVIEW_DELAY) =>
            {
                Some(app_id.clone())
            }
            (_, Some(showing)) => {
                let Some(preview) = self.dock.preview.as_mut() else {
                    return;
                };
                // Over the pictures, or on the way down to the icon.
                let inside = pointer.zip(frame).is_some_and(|(pos, frame)| {
                    let (pos, rect) = (frame.point(pos), frame.unrect(preview.rect.to_f64()));
                    pos.x >= rect.loc.x
                        && pos.x < rect.loc.x + rect.size.w
                        && pos.y >= rect.loc.y
                        && pos.y < dock_top
                });
                if inside {
                    preview.away = None;
                    Some(showing)
                } else {
                    let away = *preview.away.get_or_insert(now);
                    (now.duration_since(away) < PREVIEW_LINGER).then_some(showing)
                }
            }
            _ => None,
        };
        let Some(app_id) = target else {
            self.dock.preview = None;
            return;
        };
        // Moving to another icon while pictures show changes them without fading in again.
        let opened = self.dock.preview.as_ref().map_or(now, |preview| preview.opened);
        if self
            .dock
            .preview
            .as_ref()
            .is_some_and(|preview| preview.app_id != app_id)
        {
            self.dock.preview = None;
        }
        self.show_preview(app_id, pointer, dark, opened, candidate.is_some());
    }

    /// Shows the pictures of `app_id`'s windows over its icon, drawn again where they
    /// changed; `opened` is when they first showed, and `pointed` whether its icon is
    /// pointed at, which keeps them from going away.
    fn show_preview(
        &mut self,
        app_id: String,
        pointer: Option<Point<f64, Logical>>,
        dark: bool,
        opened: Instant,
        pointed: bool,
    ) {
        let windows: Vec<Window> = self
            .dock_windows()
            .into_iter()
            .filter(|window| is_managed(window) && window_names(window).1 == app_id)
            .collect();
        let (Some(output), Some(index)) = (
            self.output_rect(),
            self.dock
                .tiles
                .iter()
                .position(|tile| matches!(tile, Tile::App { app_id: id, .. } if *id == app_id)),
        ) else {
            self.dock.preview = None;
            return;
        };
        let fits =
            ((output.size.w - 24 - PREVIEW_PADDING * 2 + CARD_GAP) / (CARD_WIDTH + CARD_GAP)).max(1) as usize;
        let windows: Vec<Window> = windows.into_iter().take(fits).collect();
        if windows.is_empty() {
            self.dock.preview = None;
            return;
        }
        let count = windows.len() as i32;
        let size = Size::from((
            PREVIEW_PADDING * 2 + count * CARD_WIDTH + (count - 1) * CARD_GAP,
            PREVIEW_PADDING * 2 + CARD_PADDING * 2 + CARD_HEADER + 6 + SHOT_HEIGHT,
        ));
        let Some(loc) = self.popup_loc(index, true, size) else {
            return;
        };
        let rect = Rectangle::new(loc, size);
        let cards: Vec<Rectangle<i32, Logical>> = (0..count)
            .map(|i| {
                Rectangle::new(
                    (
                        rect.loc.x + PREVIEW_PADDING + i * (CARD_WIDTH + CARD_GAP),
                        rect.loc.y + PREVIEW_PADDING,
                    )
                        .into(),
                    (CARD_WIDTH, size.h - PREVIEW_PADDING * 2).into(),
                )
            })
            .collect();
        let hovered = pointer.and_then(|pos| cards.iter().position(|card| card.to_f64().contains(pos)));
        let close_hovered = hovered
            .zip(pointer)
            .is_some_and(|(index, pos)| Preview::close_button(cards[index]).to_f64().contains(pos));
        let titles: Vec<String> = windows.iter().map(|window| window_names(window).0).collect();
        let key = (titles.clone(), hovered, close_hovered, dark);
        let icon = self.apps.info(&app_id).icon_name.clone();
        let stale = self
            .dock
            .preview
            .as_ref()
            .is_none_or(|preview| preview.drawn.as_ref() != Some(&key) || preview.picture.is_none());
        let waits = text::icon_waits();
        let picture = if stale {
            let header_icon = icon.as_deref().and_then(|icon| self.dock_icon(icon, 16, dark));
            draw_preview(
                size,
                &cards,
                rect.loc,
                &titles,
                header_icon.as_ref(),
                hovered,
                close_hovered,
                dark,
            )
        } else {
            self.dock
                .preview
                .as_mut()
                .and_then(|preview| preview.picture.take())
        };
        let away = self.dock.preview.as_ref().and_then(|preview| preview.away);
        self.dock.preview = Some(Preview {
            app_id,
            windows,
            rect,
            cards,
            away: if pointed { None } else { away },
            opened,
            picture,
            drawn: (text::icon_waits() == waits).then_some(key),
        });
    }

    /// The name over the pointed-at icon, and the icon being dragged with its tag.
    fn refresh_dock_popups(&mut self, dark: bool, menu_open: bool) {
        let named = self
            .dock_keyboard_index()
            .or(self.dock.hovered)
            .filter(|_| {
                !menu_open
                    && self.dock.drag.is_none()
                    && self.dock.preview.is_none()
                    && self.dock.stack.is_none()
            })
            .and_then(|index| self.dock.tiles.get(index))
            .and_then(|tile| Some((tile.key(), tile.name()?.to_string())));
        self.dock.label = match named {
            Some((key, name)) => match self.dock.label.take() {
                Some(label) if label.0 == key && label.1 == dark => Some(label),
                // From one icon's name to the next's, without fading in again.
                previous => {
                    let opened = previous.map_or_else(Instant::now, |label| label.3);
                    label_picture(&name, LABEL_HEIGHT, LABEL_RADIUS, 9.75, dark)
                        .map(|picture| (key, dark, picture, opened))
                }
            },
            None => None,
        };
        if self
            .dock
            .poof
            .as_ref()
            .is_some_and(|(_, _, at)| at.elapsed().as_secs_f64() >= FADE_OUT_TIME)
        {
            self.dock.poof = None;
        }

        let Some(drag) = &self.dock.drag else {
            self.dock.held = None;
            self.dock.tag = None;
            return;
        };
        let removing = drag.slot.is_none() && drag.kept;
        if self.dock.held.is_none() {
            let size = (f64::from(self.dock_sizes().art) * HELD_SCALE).round() as i32;
            let (image, name) = match &drag.what {
                Dragged::App { app_id, icon } => {
                    let (icon, name) = (icon.clone(), app_id.clone());
                    (
                        icon.as_deref().and_then(|icon| self.dock_icon(icon, size, dark)),
                        name,
                    )
                }
                Dragged::Stack { path, .. } => {
                    let path = path.clone();
                    (self.folder_icon(&path, size, dark), stacks::folder_name(&path))
                }
            };
            self.dock.held = text::canvas(size, size).ok().and_then(|surface| {
                {
                    let cr = Context::new(&surface).ok()?;
                    match &image {
                        Some(image) => {
                            cr.set_source_surface(image, 0.0, 0.0).ok()?;
                            cr.paint_with_alpha(0.9).ok()?;
                        }
                        None => draw_initial(&cr, 0.0, 0.0, f64::from(size), &name, dark),
                    }
                }
                text::picture(surface)
            });
        }
        self.dock.tag = match self.dock.tag.take() {
            Some(tag) if removing && tag.0 == dark => Some(tag),
            _ if removing => label_picture("移除", 24, LABEL_RADIUS, 9.0, dark).map(|picture| (dark, picture)),
            _ => None,
        };
    }

    /// What the Dock puts on screen, front first.
    pub fn dock_overlays(&self) -> Vec<Overlay<'_>> {
        if !self.dock_shown() {
            return Vec::new();
        }
        let (Some(frame), Some(turned), Some(area), Some(picture), Some(ids)) = (
            self.dock_frame(),
            self.dock_rect(),
            self.dock_area(),
            &self.dock.picture,
            &self.dock.ids,
        ) else {
            return Vec::new();
        };
        let rect = frame.rect_i32(turned);
        let mut overlays = Vec::new();
        if let Some((card, picture)) = self
            .dock
            .card
            .as_ref()
            .and_then(|card| Some((card, card.picture.as_ref()?)))
        {
            let (shown, _, fade) = card.shown(self.config.animations);
            overlays.push(Overlay {
                fade,
                id: &ids.card,
                rect: shown,
                glass: Some((Tier::Menu, media::CARD_RADIUS)),
                alpha: 1.0,
                picture,
            });
        }
        for (stack, picture, id) in [(&self.dock.closing, &ids.closing), (&self.dock.stack, &ids.stack)]
            .into_iter()
            .filter_map(|(stack, id)| Some((stack.as_ref()?, stack.as_ref()?.picture.as_ref()?, id)))
        {
            let grid = matches!(stack.view, Opened::Grid { .. });
            overlays.push(Overlay {
                fade: if grid { stack.out(FADE_IN_TIME) as f32 } else { 1.0 },
                id,
                rect: stack.rect,
                glass: grid.then_some((Tier::Menu, stacks::GRID_RADIUS)),
                alpha: 1.0,
                picture,
            });
        }
        self.dock_drag_overlays(ids, &mut overlays);
        self.dock_popup_overlays(ids, &mut overlays);
        if let Some(icons) = &self.dock.icons_picture {
            overlays.push(Overlay {
                fade: 1.0,
                id: &ids.icons,
                rect: Rectangle::new(frame.rect_i32(area).loc, icons.size),
                glass: None,
                alpha: 1.0,
                picture: icons,
            });
        }
        overlays.push(Overlay {
            fade: 1.0,
            id: &ids.dock,
            rect,
            glass: self
                .config
                .dock_glass
                .then_some((Tier::Bar, self.dock_sizes().radius)),
            alpha: 1.0,
            picture,
        });
        overlays
    }

    /// The icon being dragged off the Dock with its tag, and the puff of one let go off it.
    fn dock_drag_overlays<'a>(&'a self, ids: &'a Ids, overlays: &mut Vec<Overlay<'a>>) {
        let pointer = self.seat.get_pointer().map(|pointer| pointer.current_location());
        if let (Some(drag), Some(held), Some(pos)) = (&self.dock.drag, &self.dock.held, pointer) {
            let at = Point::from((
                (pos.x - drag.grab.x * HELD_SCALE).round() as i32,
                (pos.y - drag.grab.y * HELD_SCALE).round() as i32,
            ));
            if let Some((_, tag)) = &self.dock.tag {
                overlays.push(Overlay {
                    fade: 1.0,
                    id: &ids.tag,
                    rect: Rectangle::new(
                        (at.x + held.size.w / 2 - tag.size.w / 2, at.y - 8 - tag.size.h).into(),
                        tag.size,
                    ),
                    glass: Some((Tier::Menu, LABEL_RADIUS)),
                    alpha: 1.0,
                    picture: tag,
                });
            }
            overlays.push(Overlay {
                fade: 1.0,
                id: &ids.held,
                rect: Rectangle::new(at, held.size),
                glass: None,
                alpha: 1.0,
                picture: held,
            });
        }
        if let Some((picture, at, gone)) = &self.dock.poof {
            overlays.push(Overlay {
                fade: (1.0 - gone.elapsed().as_secs_f64() / FADE_OUT_TIME).max(0.0) as f32,
                id: &ids.held,
                rect: Rectangle::new(*at, picture.size),
                glass: None,
                alpha: 1.0,
                picture,
            });
        }
    }

    /// The name over the pointed-at icon, the pictures of its application's windows, and
    /// what plays in its tile.
    fn dock_popup_overlays<'a>(&'a self, ids: &'a Ids, overlays: &mut Vec<Overlay<'a>>) {
        let fade_in = |opened: &Instant| ease_out(opened.elapsed().as_secs_f64() / FADE_IN_TIME) as f32;
        if let Some((key, _, label, opened)) = &self.dock.label {
            if let Some(loc) = self
                .dock
                .tiles
                .iter()
                .position(|tile| tile.key() == *key)
                .and_then(|index| self.popup_loc(index, true, label.size))
            {
                overlays.push(Overlay {
                    fade: fade_in(opened),
                    id: &ids.label,
                    rect: Rectangle::new(loc, label.size),
                    glass: Some((Tier::Menu, LABEL_RADIUS)),
                    alpha: 1.0,
                    picture: label,
                });
            }
        }
        if let Some((preview, picture)) = self
            .dock
            .preview
            .as_ref()
            .and_then(|preview| Some((preview, preview.picture.as_ref()?)))
        {
            overlays.push(Overlay {
                fade: fade_in(&preview.opened),
                id: &ids.preview,
                rect: preview.rect,
                glass: Some((Tier::Menu, PREVIEW_RADIUS)),
                alpha: 1.0,
                picture,
            });
        }
        if let (Some(layer), Some(index)) = (
            &self.dock.media_layer,
            self.dock
                .tiles
                .iter()
                .position(|tile| matches!(tile, Tile::Media(_))),
        ) {
            if let Some(tile) = self.tile_rect(index) {
                let pad = media_pad(self.dock_sizes().art);
                overlays.push(Overlay {
                    fade: 1.0,
                    id: &ids.media,
                    rect: Rectangle::new((tile.loc.x - pad, tile.loc.y).into(), layer.picture.size),
                    glass: None,
                    alpha: 1.0,
                    picture: &layer.picture,
                });
            }
        }
    }

    /// The windows pictured on the Dock, live: each minimized one in its tile and, while
    /// they show, the pointed-at application's in their cards. Each is fitted to its rectangle.
    pub fn dock_thumbnails(&self) -> Vec<(Window, Rectangle<i32, Logical>)> {
        if !self.dock_shown() {
            return Vec::new();
        }
        let mut thumbnails = Vec::new();
        if let Some(preview) = &self.dock.preview {
            for (window, card) in preview.windows.iter().zip(&preview.cards) {
                thumbnails.push((window.clone(), Preview::shot(*card)));
            }
        }
        for (index, tile) in self.dock.tiles.iter().enumerate() {
            if let (Tile::Window { window, .. }, Some(rect)) = (tile, self.tile_rect(index)) {
                // A window on its way in is drawn by its Genie until it is there.
                if self
                    .dock
                    .minimizing
                    .iter()
                    .any(|(minimizing, ..)| minimizing == window)
                {
                    continue;
                }
                thumbnails.push((window.clone(), tile_picture(rect)));
            }
        }
        thumbnails
    }

    /// The windows on their way into the Dock or out of it: each with where it is when it
    /// is not minimized, where its picture is in its tile, and how far it has gone in.
    pub fn dock_genies(&self) -> Vec<Genie> {
        let mut genies = Vec::new();
        let Some(frame) = self.dock_frame() else {
            return genies;
        };
        for (window, from, at) in &self.dock.minimizing {
            let tile = self.minimized_tile(window).and_then(|index| self.tile_rect(index));
            if let Some(tile) = tile {
                let progress = at.elapsed().as_secs_f64() / MINIMIZE_TIME;
                genies.push(Genie {
                    frame,
                    window: window.clone(),
                    from: *from,
                    into: fit_window(window, tile_picture(tile)),
                    progress,
                });
            }
        }
        for (window, into, at) in &self.dock.restoring {
            if let Some(location) = self.space.element_location(window) {
                let rect = Rectangle::new(location, window.geometry().size);
                let progress = 1.0 - at.elapsed().as_secs_f64() / MINIMIZE_TIME;
                genies.push(Genie {
                    frame,
                    window: window.clone(),
                    from: rect,
                    into: *into,
                    progress,
                });
            }
        }
        genies
    }

    /// The application's icon at the corner of each minimized window's tile, drawn over
    /// its picture.
    pub fn dock_badges(&mut self) {
        let dark = self.menu_bar_dark();
        let look = (dark, text::picture_scale());
        let wanted: Vec<Option<String>> = self
            .dock
            .tiles
            .iter()
            .filter_map(|tile| match tile {
                Tile::Window { icon, .. } => Some(icon.clone()),
                _ => None,
            })
            .collect();
        for icon in wanted {
            if self
                .dock
                .badges
                .iter()
                .any(|(cached, cached_look, _)| *cached == icon && *cached_look == look)
            {
                continue;
            }
            // A picture takes the surface's pixels, which cairo gives out only for a surface
            // nothing else holds; the cached icon is held by the cache.
            let waits = text::icon_waits();
            let picture = icon
                .as_deref()
                .and_then(|icon| self.dock_icon(icon, BADGE, dark))
                .and_then(|icon| text::picture(text::copy_of(&icon)?));
            if text::icon_waits() == waits {
                self.dock.badges.push((icon, look, picture));
            }
        }
    }

    /// The badges [`Self::dock_badges`] made, and where they go.
    pub fn dock_badge_pictures(&self) -> Vec<(&Picture, Point<i32, Logical>)> {
        if !self.dock_shown() {
            return Vec::new();
        }
        let look = (self.menu_bar_dark(), text::picture_scale());
        self.dock
            .tiles
            .iter()
            .enumerate()
            .filter_map(|(index, tile)| {
                let Tile::Window { icon, .. } = tile else {
                    return None;
                };
                let rect = self.tile_rect(index)?;
                let picture = self
                    .dock
                    .badges
                    .iter()
                    .find(|(cached, cached_look, _)| cached == icon && *cached_look == look)?
                    .2
                    .as_ref()?;
                Some((
                    picture,
                    rect.loc + Point::from((rect.size.w - BADGE + 4, rect.size.h - BADGE + 4)),
                ))
            })
            .collect()
    }

    /// Makes the ids the Dock's elements go by; called once the renderer is up.
    pub fn dock_ids(&mut self) {
        if self.dock.ids.is_none() {
            self.dock.ids = Some(Ids {
                dock: Id::new(),
                icons: Id::new(),
                label: Id::new(),
                preview: Id::new(),
                stack: Id::new(),
                closing: Id::new(),
                held: Id::new(),
                tag: Id::new(),
                card: Id::new(),
                media: Id::new(),
            });
        }
    }

    /// Whether the Dock, or the pictures over it, are at a position, so that it is not a
    /// window's.
    pub(crate) fn stack_hovered_item(&self) -> Option<Item> {
        self.dock.hovered_item().cloned()
    }

    pub fn dock_covers(&self, pos: Point<f64, Logical>) -> bool {
        self.dock_shown()
            && (self
                .dock_area()
                .zip(self.dock_frame())
                .is_some_and(|(rect, frame)| rect.to_f64().contains(frame.point(pos)))
                || self
                    .dock
                    .preview
                    .as_ref()
                    .is_some_and(|preview| preview.rect.to_f64().contains(pos))
                || self
                    .dock
                    .stack
                    .as_ref()
                    .is_some_and(|stack| stack.rect.to_f64().contains(pos))
                || self
                    .dock
                    .card
                    .as_ref()
                    .is_some_and(|card| card.closing.is_none() && card.rect.to_f64().contains(pos)))
    }

    /// The Dock with the icons grown out of the top of it, in the turned output.
    fn dock_area(&self) -> Option<Rectangle<i32, Logical>> {
        let rect = self.dock_rect()?;
        let rise = self.dock_rise();
        Some(Rectangle::new(
            (rect.loc.x, rect.loc.y - rise).into(),
            (rect.size.w, rect.size.h + rise).into(),
        ))
    }

    /// The tile drawn where the pointer is, with half the gap on each side of it.
    fn dock_tile_at(&self, pos: Point<f64, Logical>) -> Option<usize> {
        self.dock_hit(pos)
            .filter(|&index| !matches!(self.dock.tiles[index], Tile::Separator(_)))
    }

    /// Whether a position is on a line between the Dock's icons.
    fn dock_divider_at(&self, pos: Point<f64, Logical>) -> bool {
        self.dock_hit(pos)
            .is_some_and(|index| matches!(self.dock.tiles[index], Tile::Separator(_)))
    }

    fn dock_hit(&self, pos: Point<f64, Logical>) -> Option<usize> {
        let pos = self.dock_frame()?.point(pos);
        if !self.dock_area()?.to_f64().contains(pos) {
            return None;
        }
        let drawn = (0..self.dock.tiles.len())
            .map(|index| Some((self.turned_tile_rect(index)?, self.dock.motions.get(index)?.zoom)));
        tile_under(pos.x, self.dock_sizes().gap, drawn)
    }

    /// The pointer moved: the icon under it lifts and is named, a press far enough becomes
    /// a drag.
    pub fn dock_motion(&mut self, pos: Point<f64, Logical>) {
        self.dock.pointer = Some(pos);
        if let Some(card) = self.dock.card.as_mut() {
            let on_bar = self
                .dock
                .media
                .as_ref()
                .and_then(|media| card.part_at(pos, media))
                .is_some_and(|part| matches!(part, CardPart::Bar(_)));
            card.hover_bar = on_bar && card.rect.to_f64().contains(pos);
            if card.scrub.is_some() {
                card.scrub = Some(card.through_at(pos));
                return;
            }
        }
        if let Some((_, from, ..)) = &self.dock.stack_press {
            if dragged_far(*from, pos) {
                self.drag_out_of_stack();
                return;
            }
        }
        if let (Some((start_y, start)), Some(frame)) = (self.dock.resizing, self.dock_frame()) {
            self.config.dock_size = resized_art(start, start_y, frame.point(pos).y);
            return;
        }
        let on_divider = self.dock_shown() && self.menu_bar.menu().is_none() && self.dock_divider_at(pos);
        if on_divider != self.dock.on_divider {
            self.dock.on_divider = on_divider;
            self.cursor_status = if on_divider && self.config.dock_position == DockPosition::Bottom {
                CursorImageStatus::Named(CursorIcon::NsResize)
            } else if on_divider {
                CursorImageStatus::Named(CursorIcon::EwResize)
            } else {
                CursorImageStatus::default_named()
            };
        }
        let hovered = if self.dock_shown() && self.menu_bar.menu().is_none() {
            self.dock_tile_at(pos)
        } else {
            None
        };
        if hovered != self.dock.hovered {
            self.dock.hovered_since = Some(Instant::now());
        }
        self.dock.hovered = hovered;

        let Some(press) = &self.dock.press else {
            return;
        };
        if !dragged_far(press.start, pos) {
            return;
        }
        if let Some((what, kept)) = press.tile.dragged() {
            let grab = self
                .dock
                .tiles
                .iter()
                .position(|tile| tile.key() == press.key)
                .and_then(|index| self.tile_rect(index))
                .map_or_else(
                    || {
                        Point::from((
                            f64::from(self.dock_sizes().art) / 2.0,
                            f64::from(self.dock_sizes().art) / 2.0,
                        ))
                    },
                    |rect| press.start - rect.loc.to_f64(),
                );
            self.dock.drag = Some(Drag {
                what,
                kept,
                grab,
                slot: None,
            });
            self.dock.press = None;
            self.dock.preview = None;
        }
    }

    /// A button went down. Returns whether the Dock took it.
    pub fn dock_press(&mut self, pos: Point<f64, Logical>, right: bool, serial: Serial) -> bool {
        self.dock.keyboard = None;
        if !self.dock_shown() {
            return false;
        }
        // The lyrics: a line, the bar or a button on them; anywhere else only closes them.
        if let Some(card) = self.dock.card.as_mut().filter(|card| card.closing.is_none()) {
            if card.rect.to_f64().contains(pos) {
                if !right {
                    let part = self
                        .dock
                        .media
                        .as_ref()
                        .and_then(|media| card.part_at(pos, media));
                    if let Some(CardPart::Bar(through)) = part {
                        card.scrub = Some(through);
                    }
                    self.dock.card_press = part;
                }
                return true;
            }
            let own = self.media_part_at(pos) == Some(media::Part::Cover);
            self.close_media_card();
            if own || !self.dock_covers(pos) {
                return true;
            }
        }
        if self.press_open_stack(pos, right, serial) {
            return true;
        }
        // On the pictures of the windows: the close button, or a picture to go to it.
        if let Some(preview) = self
            .dock
            .preview
            .as_ref()
            .filter(|preview| preview.rect.to_f64().contains(pos))
        {
            let picked = preview
                .cards
                .iter()
                .position(|card| card.to_f64().contains(pos))
                .map(|index| {
                    let on_close = Preview::close_button(preview.cards[index]).to_f64().contains(pos);
                    (preview.windows[index].clone(), on_close)
                });
            match picked {
                Some((window, true)) => close(&window),
                Some((window, false)) if !right => {
                    self.dock.preview = None;
                    self.reveal_window(&window);
                }
                _ => {}
            }
            return true;
        }
        if !self.dock_covers(pos) {
            self.dock.listing = None;
            return false;
        }
        if self.dock_divider_at(pos) {
            if right {
                let entries = self.dock_divider_menu();
                if let Some(index) = self.dock_hit(pos) {
                    self.open_tile_menu(index, entries);
                }
            } else if let Some(frame) = self.dock_frame() {
                self.dock.resizing = Some((frame.point(pos).y, self.dock_sizes().art));
            }
            return true;
        }
        let Some(index) = self.dock_tile_at(pos) else {
            return true;
        };
        let tile = self.dock.tiles[index].clone();
        self.dock.preview = None;
        if right {
            self.open_menu_of_tile(index);
            return true;
        }
        if matches!(tile, Tile::Media(_)) {
            let part = self.media_part_at(pos);
            if let Some(media) = self.dock.media.as_mut() {
                media.press = part.map(|part| (part, Instant::now()));
            }
        }
        self.dock.press = Some(Press {
            key: tile.key(),
            tile,
            start: pos,
            at: Instant::now(),
        });
        true
    }

    /// A press while a folder is open from the Dock: an item opens, or is dragged out, and
    /// the folder closes; anywhere else only closes it. Returns whether the press was taken
    /// with that, and goes no further.
    fn press_open_stack(&mut self, pos: Point<f64, Logical>, right: bool, serial: Serial) -> bool {
        if let Some(stack) = self.dock.stack.take() {
            if stack.rect.to_f64().contains(pos) && !right {
                // What is there, and, for one of the folder's items, the middle of its icon.
                let open = match &stack.view {
                    Opened::Fan { fan, anchor, .. } => fan.hit(pos - *anchor).map(|index| {
                        let (x, y, _) = fan.places[index];
                        stack
                            .items
                            .get(index)
                            .filter(|_| index < stacks::FAN_MAX)
                            .map_or_else(
                                || (stack.folder.clone(), None),
                                |item| (item.path.clone(), Some(*anchor + Point::from((x, y)))),
                            )
                    }),
                    Opened::Grid { grid, scroll } => {
                        let local = (pos - stack.rect.loc.to_f64()).to_i32_round();
                        if grid.button(&open_label(&stack.name)).contains(local) {
                            Some((stack.folder.clone(), None))
                        } else {
                            (0..grid.columns * grid.rows)
                                .find(|&index| grid.cell(index).contains(local))
                                .and_then(|index| {
                                    let item = stack.items.get(scroll * grid.columns + index)?;
                                    let cell = grid.cell(index).loc + stack.rect.loc;
                                    let middle = (stacks::CELL_WIDTH / 2, 6 + stacks::GRID_ICON / 2);
                                    Some((item.path.clone(), Some((cell + Point::from(middle)).to_f64())))
                                })
                        }
                    }
                };
                match open {
                    Some((path, Some(middle))) => {
                        self.dock.stack_press = Some((path, pos, serial, middle));
                        self.dock.stack = Some(stack);
                    }
                    Some((path, None)) => {
                        open_path(&path);
                        self.put_stack_away(stack);
                    }
                    // Between the items of a fan, or on the grid's glass: it stays open.
                    None if matches!(stack.view, Opened::Grid { .. }) => self.dock.stack = Some(stack),
                    None => self.put_stack_away(stack),
                }
                return true;
            }
            // A click on the folder's own icon only closes it.
            let own = self
                .dock_tile_at(pos)
                .and_then(|index| self.dock.tiles.get(index))
                .is_some_and(|tile| matches!(tile, Tile::Stack { path, .. } if *path == stack.folder));
            self.put_stack_away(stack);
            if own || !self.dock_covers(pos) {
                return true;
            }
        }
        false
    }

    /// The menu a right click on the Dock's divider opens: how it magnifies, hides, where
    /// it is and how windows go into it.
    fn dock_divider_menu(&self) -> Vec<Entry> {
        vec![
            Entry::item("放大", Command::Dock(DockCommand::ToggleMagnify)).checked(self.config.dock_magnify),
            Entry::item("自動隱藏", Command::Dock(DockCommand::ToggleAutohide))
                .checked(self.config.dock_autohide),
            Entry::submenu(
                "位置",
                [
                    ("左", DockPosition::Left),
                    ("下", DockPosition::Bottom),
                    ("右", DockPosition::Right),
                ]
                .into_iter()
                .map(|(label, side)| {
                    Entry::item(label, Command::Dock(DockCommand::Position(side)))
                        .checked(self.config.dock_position == side)
                })
                .collect(),
            ),
            Entry::submenu(
                "最小化效果",
                [("精靈效果", MinimizeEffect::Genie), ("縮放效果", MinimizeEffect::Scale)]
                    .into_iter()
                    .map(|(label, effect)| {
                        Entry::item(label, Command::Dock(DockCommand::MinimizeEffect(effect)))
                            .checked(self.config.dock_minimize_effect == effect)
                    })
                    .collect(),
            ),
            Entry::separator(),
            Entry::item("Dock 設定⋯", Command::Settings),
        ]
    }

    /// Where the keyboard is on the Dock, unless the overview came over it.
    fn dock_keyboard_index(&self) -> Option<usize> {
        let key = self.dock.keyboard.as_ref().filter(|_| self.overview.is_none())?;
        self.dock.tiles.iter().position(|tile| &tile.key() == key)
    }

    /// Ctrl+F3: the keyboard moves onto the Dock's first icon.
    pub fn focus_dock(&mut self) {
        self.dock.keyboard = self
            .dock
            .tiles
            .iter()
            .find(|tile| !matches!(tile, Tile::Separator(_)))
            .map(Tile::key);
    }

    /// A key while the keyboard is on the Dock: along it moves between icons, outward
    /// opens the icon's menu, Return or space does what a click does, and Escape leaves.
    /// Every key stays with the Dock until then. Returns whether the keyboard is on it.
    pub fn dock_key(&mut self, sym: Keysym) -> bool {
        if self.dock.keyboard.is_none() {
            return false;
        }
        // The tile went away, or the overview came over the Dock: the keyboard goes back.
        let Some(index) = self.dock_keyboard_index() else {
            self.dock.keyboard = None;
            return false;
        };
        let (back, forward, outward) = match self.config.dock_position {
            DockPosition::Bottom => (Keysym::Left, Keysym::Right, Keysym::Up),
            DockPosition::Left => (Keysym::Up, Keysym::Down, Keysym::Right),
            DockPosition::Right => (Keysym::Up, Keysym::Down, Keysym::Left),
        };
        let tiles = &self.dock.tiles;
        let along = |step: isize| {
            let mut at = index as isize + step;
            while let Some(tile) = usize::try_from(at).ok().and_then(|at| tiles.get(at)) {
                if !matches!(tile, Tile::Separator(_)) {
                    return Some(tile.key());
                }
                at += step;
            }
            None
        };
        match sym {
            Keysym::Escape => self.dock.keyboard = None,
            _ if sym == back => self.dock.keyboard = along(-1).or_else(|| self.dock.keyboard.take()),
            _ if sym == forward => self.dock.keyboard = along(1).or_else(|| self.dock.keyboard.take()),
            _ if sym == outward => self.open_menu_of_tile(index),
            Keysym::Return | Keysym::KP_Enter | Keysym::space => {
                self.dock.keyboard = None;
                let tile = self.dock.tiles[index].clone();
                self.open_tile(tile);
            }
            _ => {}
        }
        true
    }

    /// Opens the menu of the tile at `index`, as a right click on it does.
    fn open_menu_of_tile(&mut self, index: usize) {
        let Some(tile) = self.dock.tiles.get(index).cloned() else {
            return;
        };
        let entries = match &tile {
            Tile::App {
                app_id,
                running,
                kept,
                ..
            } => self.dock_menu(app_id, *running, *kept),
            Tile::Stack { index: stack, .. } => self.stack_menu(*stack),
            Tile::Trash { full } => vec![
                Entry::item("打開", Command::Dock(DockCommand::OpenTrash)),
                Entry::separator(),
                Entry::item("清空垃圾桶", Command::Dock(DockCommand::EmptyTrash)).enabled(*full),
            ],
            Tile::Apps | Tile::Window { .. } | Tile::Separator(_) | Tile::Media(_) => return,
        };
        self.open_tile_menu(index, entries);
    }

    /// A button came up: a press let go where it went down is a click; a dragged icon is
    /// put where it was let go, or taken off the Dock.
    pub fn dock_release(&mut self, pos: Point<f64, Logical>) {
        if let Some((path, ..)) = self.dock.stack_press.take() {
            open_path(&path);
            if let Some(stack) = self.dock.stack.take() {
                self.put_stack_away(stack);
            }
            return;
        }
        if self.dock.resizing.take().is_some() {
            if let Err(err) = config::set(&format!("dock_size = {}", self.config.dock_size)) {
                tracing::warn!("{err}");
            }
            return;
        }
        if let Some(drag) = self.dock.drag.take() {
            self.drop_dock_drag(drag, pos);
            return;
        }
        if let Some(part) = self.dock.card_press.take() {
            self.press_card(part, pos);
            return;
        }
        let pressed = self.dock.media.as_mut().and_then(|media| media.press.take());
        let Some(press) = self.dock.press.take() else {
            return;
        };
        if let Tile::Media(_) = press.tile {
            // Let go on what it was pressed on: the cover opens the lyrics, a button plays.
            match pressed
                .map(|(part, _)| part)
                .filter(|part| self.media_part_at(pos) == Some(*part))
            {
                Some(media::Part::Cover) => self.toggle_media_card(),
                Some(part) => {
                    if let Some(media) = self.dock.media.as_mut() {
                        media.command(part);
                    }
                }
                None => {}
            }
            return;
        }
        let here = self
            .dock_tile_at(pos)
            .and_then(|index| self.dock.tiles.get(index))
            .is_some_and(|tile| tile.key() == press.key);
        if !here {
            return;
        }
        // With Super held, as with Command on the Mac: where it is, in the file manager.
        let logo = self
            .seat
            .get_keyboard()
            .is_some_and(|keyboard| keyboard.modifier_state().logo);
        if logo {
            match &press.tile {
                Tile::App { app_id, .. } => {
                    if let Some(path) = desktop_file(app_id) {
                        reveal_path(&path);
                    }
                    return;
                }
                Tile::Stack { path, .. } => {
                    reveal_path(path);
                    return;
                }
                _ => {}
            }
        }
        if self.config.dock_bounce {
            self.dock.bounce = Some((press.key, Instant::now()));
        }
        self.open_tile(press.tile);
    }

    /// A dragged icon let go at `pos`: put where the Dock made room for it, or, let go away
    /// from the Dock, a kept one comes off it, fading where it was let go, and another stays
    /// as it was.
    fn drop_dock_drag(&mut self, drag: Drag, pos: Point<f64, Logical>) {
        if drag.slot.is_none() {
            if !drag.kept {
                return;
            }
            let at = Point::from((
                (pos.x - drag.grab.x * HELD_SCALE).round() as i32,
                (pos.y - drag.grab.y * HELD_SCALE).round() as i32,
            ));
            self.dock.poof = self.dock.held.take().map(|held| (held, at, Instant::now()));
        }
        match drag.what {
            Dragged::App { app_id, .. } => {
                let others: Vec<String> = self
                    .config
                    .dock
                    .iter()
                    .filter(|kept| !kept.eq_ignore_ascii_case(&app_id))
                    .cloned()
                    .collect();
                let kept = kept_after(others, app_id, drag.slot);
                if kept != self.config.dock {
                    self.config.dock = kept;
                    config::save_dock(&self.config.dock);
                }
            }
            Dragged::Stack { index, .. } if index < self.config.stacks.len() => {
                let mut others = self.config.stacks.clone();
                let stack = others.remove(index);
                let stacks = kept_after(others, stack, drag.slot);
                if stacks != self.config.stacks {
                    self.config.stacks = stacks;
                    config::save_stacks(&self.config.stacks);
                }
            }
            Dragged::Stack { .. } => {}
        }
    }

    /// Does what a click on the `number`th application in the Dock does, counted from 1 as
    /// Super with a digit counts them on Windows.
    pub fn open_dock_app(&mut self, number: usize) {
        let tile = self
            .dock_tiles()
            .into_iter()
            .filter(|tile| matches!(tile, Tile::App { .. }))
            .nth(number.saturating_sub(1));
        if let Some(tile) = tile {
            self.open_tile(tile);
        }
    }

    /// Opens the menu of what a computer is looked after with over the Dock's applications
    /// tile, as Super+X does over Windows' Start button.
    pub fn open_quick_link_menu(&mut self) {
        let settings = |label: &str, page| Entry::item(label, Command::SettingsPage(page));
        let run = |label: &str, command: &str| Entry::item(label, Command::Spawn(command.into()));
        let entries = vec![
            settings("應用程式", "一般"),
            settings("電源選項", "電源"),
            settings("系統", "關於"),
            settings("裝置管理員", "裝置管理員"),
            settings("網路連線", "網路"),
            run("磁碟管理", "nekoland-disks"),
            Entry::separator(),
            run("終端機", &self.config.terminal),
            run("工作管理員", "nekoland-tasks"),
            Entry::item("設定", Command::Settings),
            run("檔案", "nekoland-files"),
            run("搜尋", "nekoland-launcher"),
            Entry::separator(),
            Entry::submenu(
                "關機或登出",
                vec![
                    Entry::item("登出", Command::LogOut),
                    Entry::item("睡眠", Command::Sleep).enabled(!self.remote),
                    Entry::item("關機", Command::ShutDown),
                    Entry::item("重新開機", Command::Restart),
                ],
            ),
            Entry::item("顯示桌面", Command::ShowDesktop),
        ];
        let apps = self.dock.tiles.iter().position(|tile| matches!(tile, Tile::Apps));
        match apps {
            Some(index) => self.open_tile_menu(index, entries),
            None => self.open_menu_at(entries, Point::from((0, MENU_BAR_HEIGHT))),
        }
        self.highlight_first_entry();
    }

    /// Opens another window of the `number`th application in the Dock, as Shift+Super+N
    /// does on Windows, or its menu, as Alt+Super+N does.
    pub fn dock_app_command(&mut self, number: usize, menu: bool) {
        let app_id = self
            .dock_tiles()
            .into_iter()
            .filter_map(|tile| match tile {
                Tile::App { app_id, .. } => Some(app_id),
                _ => None,
            })
            .nth(number.saturating_sub(1));
        let Some(app_id) = app_id else {
            return;
        };
        if !menu {
            self.launch_app(&app_id);
            return;
        }
        let index = self
            .dock
            .tiles
            .iter()
            .position(|tile| matches!(tile, Tile::App { app_id: id, .. } if *id == app_id));
        if let Some(index) = index {
            self.open_menu_of_tile(index);
            self.highlight_first_entry();
        }
    }

    /// Does what a click on `tile` does.
    // The windows to minimize are gathered first: minimizing one changes the space listing them.
    #[allow(clippy::needless_collect)]
    fn open_tile(&mut self, tile: Tile) {
        if !matches!(tile, Tile::Stack { .. }) {
            self.dock.listing = None;
        }
        match tile {
            Tile::Apps => self.show_apps(""),
            Tile::App { app_id, running, .. } => {
                // Already in front with the keyboard: a click puts its windows away, as on
                // Windows' taskbar.
                let in_front = self
                    .focused_window()
                    .is_some_and(|window| window_names(&window).1.eq_ignore_ascii_case(&app_id));
                if in_front {
                    let same = |window: &&Window| window_names(window).1.eq_ignore_ascii_case(&app_id);
                    for window in self.space.elements().filter(same).cloned().collect::<Vec<_>>() {
                        self.minimize(&window);
                    }
                } else if running {
                    self.bring_app(&app_id);
                } else {
                    self.launch_app(&app_id);
                    self.dock.launching.retain(|(id, _)| *id != app_id);
                    self.dock.launching.push((app_id, Instant::now()));
                }
            }
            Tile::Window { window, .. } => self.restore_from_dock(&window),
            Tile::Stack { index, .. } => self.open_stack(index),
            Tile::Trash { .. } => config::open_uri("trash:///"),
            Tile::Media(_) => self.toggle_media_card(),
            Tile::Separator(_) => {}
        }
    }

    /// The menu for an application in the Dock: its windows, then what can be done with it.
    fn dock_menu(&mut self, app_id: &str, running: bool, kept: bool) -> Vec<Entry> {
        let focused = self.focused_window();
        let windows: Vec<Window> = self
            .dock_windows()
            .into_iter()
            .filter(|window| is_managed(window) && window_names(window).1 == app_id)
            .collect();
        let mut entries = Vec::new();
        if !windows.is_empty() {
            entries.push(Entry::note("視窗"));
            for window in windows {
                let title = window_names(&window).0;
                let title = if title.is_empty() {
                    self.apps
                        .info(app_id)
                        .name
                        .clone()
                        .unwrap_or_else(|| app_id.to_string())
                } else {
                    title
                };
                let checked = focused.as_ref() == Some(&window);
                entries.push(Entry::item(title, Command::Focus(window)).checked(checked));
            }
            entries.push(Entry::separator());
        }
        let id = app_id.to_string();
        if running {
            entries.push(Entry::item(
                "新增視窗",
                Command::Dock(DockCommand::NewWindow(id.clone())),
            ));
            entries.push(Entry::separator());
        }
        let command = self.launch_command(app_id);
        let at_login = self.config.autostart.contains(&command);
        let mut options = vec![
            Entry::item("釘選到 Dock", Command::Dock(DockCommand::TogglePin(id.clone()))).checked(kept),
            Entry::item("登入時打開", Command::Dock(DockCommand::ToggleLogin(id.clone()))).checked(at_login),
        ];
        if desktop_file(app_id).is_some() {
            options.push(Entry::item("在檔案中顯示", Command::Dock(DockCommand::RevealApp(id.clone()))));
            if !crate::appgrid::is_built_in(app_id, false) {
                let remove = crate::appgrid::AppsCommand::Remove(id.clone());
                options.push(Entry::item("移除", Command::Apps(remove)));
            }
        }
        entries.push(Entry::submenu("選項", options));
        if running {
            entries.push(Entry::separator());
            entries.push(Entry::item(
                "顯示所有視窗",
                Command::Dock(DockCommand::ShowWindows(id.clone())),
            ));
            entries.push(Entry::item("隱藏", Command::Dock(DockCommand::Hide(id.clone()))));
            // With Option held, as on the Mac: an application that does not answer ends anyway.
            let alt = self
                .seat
                .get_keyboard()
                .is_some_and(|keyboard| keyboard.modifier_state().alt);
            entries.push(if alt {
                Entry::item("強制結束", Command::Dock(DockCommand::ForceQuit(id)))
            } else {
                Entry::item("結束", Command::Dock(DockCommand::Quit(id)))
            });
        }
        entries
    }

    /// Option pressed or let go while an application's menu is open: 結束 and 強制結束
    /// trade places, as on the Mac.
    pub fn dock_menu_alt(&mut self, alt: bool) {
        if self.menu_bar.menu().is_none_or(|open| open.title.is_some()) {
            return;
        }
        self.change_open_menu(|command| match command {
            Some(Command::Dock(DockCommand::Quit(id))) if alt => Some(Entry::item(
                "強制結束",
                Command::Dock(DockCommand::ForceQuit(id.clone())),
            )),
            Some(Command::Dock(DockCommand::ForceQuit(id))) if !alt => {
                Some(Entry::item("結束", Command::Dock(DockCommand::Quit(id.clone()))))
            }
            _ => None,
        });
    }

    pub fn run_dock_command(&mut self, command: DockCommand) {
        // Chosen from the keyboard too: the keyboard goes back to the window.
        self.dock.keyboard = None;
        match command {
            DockCommand::NewWindow(app_id) => self.launch_app(&app_id),
            DockCommand::TogglePin(app_id) => {
                let before = self.config.dock.len();
                self.config
                    .dock
                    .retain(|kept| !kept.eq_ignore_ascii_case(&app_id));
                if self.config.dock.len() == before {
                    self.config.dock.push(app_id);
                }
                config::save_dock(&self.config.dock);
            }
            DockCommand::ToggleLogin(app_id) => {
                let command = self.launch_command(&app_id);
                let before = self.config.autostart.len();
                self.config.autostart.retain(|kept| *kept != command);
                if self.config.autostart.len() == before {
                    self.config.autostart.push(command);
                }
                config::save_autostart(&self.config.autostart);
            }
            DockCommand::RevealApp(app_id) => {
                if let Some(path) = desktop_file(&app_id) {
                    reveal_path(&path);
                }
            }
            DockCommand::ShowWindows(app_id) => self.show_app_windows(&app_id),
            DockCommand::Hide(app_id) => {
                for window in self.app_windows(&app_id) {
                    self.minimize(&window);
                }
            }
            DockCommand::Quit(app_id) => self.quit_app(&app_id),
            DockCommand::ForceQuit(app_id) => self.force_quit_app(&app_id),
            DockCommand::Open(path) => open_path(&path),
            DockCommand::StackSort(index, sort) => self.change_stack(index, |stack| stack.sort = sort),
            DockCommand::StackShow(index, show) => self.change_stack(index, |stack| stack.show = show),
            DockCommand::StackView(index, view) => self.change_stack(index, |stack| stack.view = view),
            DockCommand::RemoveStack(index) => {
                if index < self.config.stacks.len() {
                    self.config.stacks.remove(index);
                    config::save_stacks(&self.config.stacks);
                }
            }
            DockCommand::RevealStack(index) => {
                if let Some(stack) = self.config.stacks.get(index) {
                    reveal_path(&stack.folder());
                }
            }
            DockCommand::OpenTrash => config::open_uri("trash:///"),
            // Asked first, in a dialog of its own: what is in the Trash cannot come back.
            DockCommand::EmptyTrash => config::spawn("nekoland-confirm empty-trash"),
            DockCommand::Position(side) => {
                self.config.dock_position = side;
                self.dock.drawn = None;
                if let Err(err) = config::set(&format!("dock_position = {:?}", side.name())) {
                    tracing::warn!("{err}");
                }
            }
            DockCommand::ToggleAutohide => {
                self.config.dock_autohide = !self.config.dock_autohide;
                if let Err(err) = config::set(&format!("dock_autohide = {}", self.config.dock_autohide)) {
                    tracing::warn!("{err}");
                }
            }
            DockCommand::MinimizeEffect(effect) => {
                self.config.dock_minimize_effect = effect;
                if let Err(err) = config::set(&format!("dock_minimize_effect = {:?}", effect.name())) {
                    tracing::warn!("{err}");
                }
            }
            DockCommand::ToggleMagnify => {
                self.config.dock_magnify = !self.config.dock_magnify;
                if let Err(err) = config::set(&format!("dock_magnify = {}", self.config.dock_magnify)) {
                    tracing::warn!("{err}");
                }
            }
        }
    }

    /// Whether a window is drawn by the Dock for now, growing out of it, and not where it is.
    pub fn dock_draws(&self, window: &Window) -> bool {
        self.dock
            .restoring
            .iter()
            .any(|(restoring, ..)| restoring == window)
    }

    /// An application was started elsewhere; its icon breathes until its window shows.
    pub(crate) fn dock_launching(&mut self, app_id: &str) {
        self.dock.launching.retain(|(id, _)| id != app_id);
        self.dock.launching.push((app_id.to_string(), Instant::now()));
    }

    /// The tile a minimized window goes into: its own, or its application's.
    fn minimized_tile(&self, window: &Window) -> Option<usize> {
        let app_id = window_names(window).1;
        let tiles = &self.dock.tiles;
        tiles
            .iter()
            .position(|tile| tile.key() == Key::Window(window.clone()))
            .or_else(|| {
                tiles
                    .iter()
                    .position(|tile| matches!(tile, Tile::App { app_id: id, .. } if id.eq_ignore_ascii_case(&app_id)))
            })
    }

    /// Brings a window forward; a minimized one is drawn growing out of the tile it went into.
    pub fn restore_from_dock(&mut self, window: &Window) {
        let minimized = self.minimized.iter().any(|(minimized, _)| minimized == window);
        if let Some(rect) = self
            .minimized_tile(window)
            .filter(|_| minimized)
            .and_then(|index| self.tile_rect(index))
        {
            let into = fit_window(window, tile_picture(rect));
            self.dock.restoring.retain(|(restoring, ..)| restoring != window);
            self.dock.restoring.push((window.clone(), into, Instant::now()));
        }
        self.reveal_window(window);
    }

    /// A window was minimized from `rect`; it is drawn shrinking into the Dock.
    pub fn dock_minimizing(&mut self, window: &Window, rect: Rectangle<i32, Logical>) {
        self.dock
            .minimizing
            .retain(|(minimizing, ..)| minimizing != window);
        self.dock.minimizing.push((window.clone(), rect, Instant::now()));
    }

    fn change_stack(&mut self, index: usize, change: impl FnOnce(&mut Stack)) {
        if let Some(stack) = self.config.stacks.get_mut(index) {
            change(stack);
            config::save_stacks(&self.config.stacks);
        }
    }

    /// Opens a menu over a tile of the Dock, as high as its name and windows open.
    fn open_tile_menu(&mut self, index: usize, entries: Vec<Entry>) {
        self.dock.listing = None;
        // The Dock's tiles are where they are in the whole layout; menus are placed on the
        // menu bar's display, which need not start at its top left.
        if let (Some(anchor), Some(bar)) = (self.dock_anchor(index, false), self.bar_area()) {
            let anchor = Rectangle::new(anchor.loc - bar.loc, anchor.size);
            self.open_dock_menu(entries, anchor, self.full_rise() + POPUP_GAP);
        }
    }

    /// The menu of a kept folder: how its items are sorted, how it shows in the Dock and
    /// how it opens, and the way to open it.
    fn stack_menu(&self, index: usize) -> Vec<Entry> {
        let Some(stack) = self.config.stacks.get(index).cloned() else {
            return Vec::new();
        };
        let item = |label: &str, command: DockCommand, checked: bool| {
            Entry::item(label, Command::Dock(command)).checked(checked)
        };
        let mut entries = vec![Entry::note("排序方式")];
        for (sort, label) in [
            (Sort::Name, "名稱"),
            (Sort::Added, "加入日期"),
            (Sort::Modified, "修改日期"),
            (Sort::Created, "建立日期"),
            (Sort::Kind, "種類"),
        ] {
            entries.push(item(
                label,
                DockCommand::StackSort(index, sort),
                stack.sort == sort,
            ));
        }
        entries.push(Entry::separator());
        entries.push(Entry::note("顯示為"));
        for (show, label) in [(Show::Folder, "檔案夾"), (Show::Stack, "疊放")] {
            entries.push(item(
                label,
                DockCommand::StackShow(index, show),
                stack.show == show,
            ));
        }
        entries.push(Entry::separator());
        entries.push(Entry::note("檢視內容為"));
        for (view, label) in [
            (View::Fan, "扇形"),
            (View::Grid, "格狀"),
            (View::List, "列表"),
            (View::Auto, "自動"),
        ] {
            entries.push(item(
                label,
                DockCommand::StackView(index, view),
                stack.view == view,
            ));
        }
        entries.push(Entry::separator());
        entries.push(Entry::submenu(
            "選項",
            vec![
                Entry::item("從 Dock 移除", Command::Dock(DockCommand::RemoveStack(index))),
                Entry::item("在檔案中顯示", Command::Dock(DockCommand::RevealStack(index))),
            ],
        ));
        entries.push(Entry::separator());
        let folder = stack.folder();
        entries.push(Entry::item(
            open_label(&stacks::folder_name(&folder)),
            Command::Dock(DockCommand::Open(folder)),
        ));
        entries
    }

    /// Opens a kept folder over its icon, as its view asks.
    fn open_stack(&mut self, index: usize) {
        let Some(stack) = self.config.stacks.get(index).cloned() else {
            return;
        };
        let folder = stack.folder();
        let items = self.folder_items(&folder, stack.sort).1.to_vec();
        let name = stacks::folder_name(&folder);
        let Some(tile) = self
            .dock
            .tiles
            .iter()
            .position(|tile| matches!(tile, Tile::Stack { index: at, .. } if *at == index))
        else {
            return;
        };
        let Some(anchor) = self.dock_anchor(tile, true) else {
            return;
        };
        self.dock.preview = None;
        // A fan rises only from a Dock at the bottom; at a side it opens as a grid, as the
        // Mac's does.
        let bottom = self.config.dock_position == DockPosition::Bottom;
        let view = match stack.view {
            View::Auto | View::Fan if !bottom => View::Grid,
            View::Auto if items.len() <= stacks::AUTO_FAN => View::Fan,
            View::Auto => View::Grid,
            view => view,
        };
        let (opened, rect) = match view {
            View::List => {
                if self.dock.listing.as_ref().is_some_and(|(at, _)| *at == index) {
                    self.dock.listing = None;
                    return;
                }
                // Each item's icon is asked of GIO and each subfolder read: on a thread, as a
                // network folder that stopped answering would hold the screen.
                let listing = Listing::default();
                let into = listing.clone();
                let sort = stack.sort;
                let spawned = std::thread::Builder::new().name("nekoland-list".into()).spawn(move || {
                    let entries = Self::list_entries(&items, &folder, &name, sort);
                    if let Ok(mut listed) = into.lock() {
                        *listed = Some(entries);
                    }
                    text::redraw_soon();
                });
                match spawned {
                    Ok(_) => self.dock.listing = Some((index, listing)),
                    Err(err) => tracing::warn!("a folder is not listed: {err}"),
                }
                return;
            }
            View::Fan => {
                self.dock.listing = None;
                let shown = items.len().min(stacks::FAN_MAX);
                let mut labels: Vec<String> = items[..shown].iter().map(|item| item.name.clone()).collect();
                labels.push(if items.len() > shown {
                    format!(
                        "在檔案中打開其他 {} 個項目",
                        stacks::count_text(items.len() - shown)
                    )
                } else {
                    "在檔案中打開".to_string()
                });
                // As high as the tile's name stands: over the fully magnified icon.
                let anchor = Point::from((
                    f64::from(anchor.loc.x + anchor.size.w / 2),
                    f64::from(anchor.loc.y - POPUP_GAP),
                ));
                let Some(icon) = self.tile_rect(tile) else {
                    return;
                };
                let middle = icon.to_f64().loc + icon.to_f64().size.to_point().downscale(2.0) - anchor;
                let fan = Fan::new(&labels, (middle.x, middle.y));
                let rect = Rectangle::new((anchor + fan.origin).to_i32_round(), fan.size);
                (Opened::Fan { fan, anchor, labels }, rect)
            }
            View::Grid | View::Auto => {
                self.dock.listing = None;
                let grid = Grid::new(items.len());
                let Some(loc) = self.popup_loc(tile, false, grid.size) else {
                    return;
                };
                let rect = Rectangle::new(loc, grid.size);
                (Opened::Grid { grid, scroll: 0 }, rect)
            }
        };
        self.dock.stack = Some(OpenStack {
            folder,
            name,
            items,
            view: opened,
            rect,
            opened: Instant::now(),
            closed: None,
            hovered: None,
            button_hovered: false,
            picture: None,
            drawn: None,
        });
    }

    /// Opens the list a thread has made of a kept folder over its icon, if it is still there.
    fn open_listed_stack(&mut self) {
        if self.dock.listing.is_none() {
            return;
        }
        if self.is_locked() || self.overview.is_some() || self.menu_bar.menu().is_some() || !self.dock_shown() {
            self.dock.listing = None;
            return;
        }
        let Some((index, listing)) = &self.dock.listing else {
            return;
        };
        let Some(entries) = listing.lock().ok().and_then(|mut listed| listed.take()) else {
            return;
        };
        let index = *index;
        self.dock.listing = None;
        let tile = self
            .dock
            .tiles
            .iter()
            .position(|tile| matches!(tile, Tile::Stack { index: at, .. } if *at == index));
        if let Some(tile) = tile {
            self.open_tile_menu(tile, entries);
        }
    }

    /// A folder's items as menu entries with their icons, a subfolder's as its submenu.
    fn list_entries(items: &[Item], folder: &Path, name: &str, sort: Sort) -> Vec<Entry> {
        let mut entries: Vec<Entry> = items
            .iter()
            .take(LIST_MAX)
            .map(|item| {
                let icon = stacks::icon_names_now(&item.path);
                if item.is_dir {
                    let mut children = vec![
                        Entry::item(
                            open_label(&item.name),
                            Command::Dock(DockCommand::Open(item.path.clone())),
                        ),
                        Entry::separator(),
                    ];
                    children.extend(
                        stacks::read_folder(&item.path, sort)
                            .into_iter()
                            .take(LIST_MAX)
                            .map(|child| {
                                Entry::item(
                                    child.name.clone(),
                                    Command::Dock(DockCommand::Open(child.path.clone())),
                                )
                                .with_icon(stacks::icon_names_now(&child.path))
                            }),
                    );
                    Entry::submenu(item.name.clone(), children).with_icon(icon)
                } else {
                    Entry::item(
                        item.name.clone(),
                        Command::Dock(DockCommand::Open(item.path.clone())),
                    )
                    .with_icon(icon)
                }
            })
            .collect();
        if !entries.is_empty() {
            entries.push(Entry::separator());
        }
        let rest = items.len().saturating_sub(LIST_MAX);
        let open = if rest > 0 {
            format!("在檔案中打開其他 {} 個項目", stacks::count_text(rest))
        } else {
            open_label(name)
        };
        entries.push(Entry::item(
            open,
            Command::Dock(DockCommand::Open(folder.to_path_buf())),
        ));
        entries
    }

    /// Lights what the pointer is on in the open folder, or the `closing` one, and draws it
    /// again when that, or how far it has come out, changed. A closed one is let go once it
    /// is back in its tile.
    fn refresh_stack(&mut self, pointer: Option<Point<f64, Logical>>, dark: bool, closing: bool) {
        if closing
            && self
                .dock
                .closing
                .as_ref()
                .and_then(|stack| stack.closed)
                .is_some_and(|closed| closed.elapsed().as_secs_f64() >= FAN_TIME)
        {
            self.dock.closing = None;
        }
        let Some(stack) = self.dock.stack_mut(closing) else {
            return;
        };
        let progress = stack.out(FAN_TIME);
        let (hovered, button_hovered, scroll) = match &stack.view {
            Opened::Fan { fan, anchor, .. } => (pointer.and_then(|pos| fan.hit(pos - *anchor)), false, 0),
            Opened::Grid { grid, scroll } => {
                let local = pointer.map(|pos| (pos - stack.rect.loc.to_f64()).to_i32_round());
                let cell = local.and_then(|local| {
                    (0..grid.columns * grid.rows)
                        .find(|&index| grid.cell(index).contains(local))
                        .filter(|index| scroll * grid.columns + index < stack.items.len())
                });
                let on_button =
                    local.is_some_and(|local| grid.button(&open_label(&stack.name)).contains(local));
                (cell, on_button, *scroll)
            }
        };
        stack.hovered = hovered;
        stack.button_hovered = button_hovered;
        let key = (
            hovered,
            button_hovered,
            dark,
            scroll,
            (progress * 40.0).round() as u8,
        );
        if stack.drawn == Some(key) && stack.picture.is_some() {
            return;
        }
        stack.drawn = Some(key);
        let fan_folder = matches!(stack.view, Opened::Fan { .. }).then(|| stack.folder.clone());
        let shown: Vec<Item> = match &stack.view {
            Opened::Fan { labels, .. } => stack.items.iter().take(labels.len() - 1).cloned().collect(),
            Opened::Grid { grid, scroll } => stack
                .items
                .iter()
                .skip(scroll * grid.columns)
                .take(grid.columns * grid.rows)
                .cloned()
                .collect(),
        };
        let waits = text::icon_waits();
        let mut icons: Vec<Option<ImageSurface>> = shown.iter().map(|item| self.file_icon(item, dark)).collect();
        // The fan's last line opens the folder, beside the folder's own icon.
        if let Some(folder) = fan_folder {
            icons.push(self.folder_icon(&folder, 64, dark));
        }
        let Some(stack) = self.dock.stack_mut(closing) else {
            return;
        };
        if text::icon_waits() != waits {
            stack.drawn = None;
        }
        stack.picture = match &stack.view {
            Opened::Fan { fan, labels, .. } => fan.draw(labels, &icons, progress, hovered, dark),
            Opened::Grid { grid, .. } => {
                let cells: Vec<(String, Option<ImageSurface>)> =
                    shown.iter().map(|item| item.name.clone()).zip(icons).collect();
                grid.draw(
                    &stack.name,
                    &open_label(&stack.name),
                    &cells,
                    hovered,
                    button_hovered,
                    dark,
                )
            }
        };
    }

    /// The wheel over an open grid turns its pages, a row at a time. Returns whether it
    /// was taken.
    pub fn dock_scroll(&mut self, pos: Point<f64, Logical>, amount: f64) -> bool {
        if let Some(card) = self
            .dock
            .card
            .as_mut()
            .filter(|card| card.rect.to_f64().contains(pos))
        {
            card.wheel(amount);
            return true;
        }
        let Some(stack) = self
            .dock
            .stack
            .as_mut()
            .filter(|stack| stack.rect.to_f64().contains(pos))
        else {
            return false;
        };
        if let Opened::Grid { grid, scroll } = &mut stack.view {
            let rows = stack.items.len().div_ceil(grid.columns);
            let last = rows.saturating_sub(grid.rows);
            *scroll = if amount > 0.0 {
                (*scroll + 1).min(last)
            } else if amount < 0.0 {
                scroll.saturating_sub(1)
            } else {
                *scroll
            };
        }
        true
    }

    /// Where on the media tile a position is.
    fn media_part_at(&self, pos: Point<f64, Logical>) -> Option<media::Part> {
        let index = self.dock_tile_at(pos)?;
        let Tile::Media(face) = self.dock.tiles.get(index)? else {
            return None;
        };
        if face.side {
            return Some(media::Part::Cover);
        }
        let rect = self.turned_tile_rect(index)?;
        let pos = self.dock_frame()?.point(pos);
        media::part_at(pos.x - f64::from(rect.loc.x), f64::from(self.dock_sizes().art))
    }

    /// Reads what plays, from the first time the Dock is shown.
    fn refresh_media(&mut self, now: Instant, dt: f64) {
        if !self.dock.media_tried {
            self.dock.media_tried = true;
            self.dock.media = NowPlaying::start();
        }
        let animations = self.config.animations;
        self.dock.media_face = self.dock.media.as_mut().and_then(|media| {
            media.refresh(now);
            media.face(now, animations, dt)
        });
        if let Some(face) = self.dock.media_face.as_mut() {
            face.side = self.config.dock_position != DockPosition::Bottom;
        }
    }

    /// The card over the media tile, its cover in the middle of what of the tile shows.
    fn card_place(&self) -> Option<(Rectangle<i32, Logical>, Point<i32, Logical>)> {
        let index = self
            .dock
            .tiles
            .iter()
            .position(|tile| matches!(tile, Tile::Media(_)))?;
        let mode = self.dock.media.as_ref()?.lyrics().map(|lyrics| lyrics.mode());
        let size = Card::size(mode);
        let loc = self.popup_loc(index, false, size)?;
        let tile = self.tile_rect(index)?;
        let art = self.dock_sizes().art;
        let cover = tile.loc + Point::from((art / 2, art / 2));
        Some((Rectangle::new(loc, size), cover))
    }

    fn toggle_media_card(&mut self) {
        if self.dock.card.as_ref().is_some_and(|card| card.closing.is_none()) {
            self.close_media_card();
            return;
        }
        let Some(song) = self
            .dock
            .media
            .as_ref()
            .and_then(|media| media.player.as_ref())
            .map(media::song_key)
        else {
            return;
        };
        if let Some((rect, cover)) = self.card_place() {
            self.dock.card = Some(Card::new(song, rect, cover));
        }
    }

    /// Puts the lyrics away into the cover. Returns whether they were open.
    pub fn close_media_card(&mut self) -> bool {
        let Some(card) = self.dock.card.as_mut().filter(|card| card.closing.is_none()) else {
            return false;
        };
        card.closing = Some(Instant::now());
        card.scrub = None;
        self.dock.card_press = None;
        true
    }

    /// Escape: leaves aligning the lyrics first, then puts them away.
    pub fn media_card_escape(&mut self) -> bool {
        if let Some(card) = self.dock.card.as_mut().filter(|card| card.closing.is_none()) {
            if card.menu.take().is_some() {
                return true;
            }
            if card.aligning {
                card.aligning = false;
                return true;
            }
        }
        self.close_media_card()
    }

    fn refresh_card(&mut self, dark: bool, now: Instant, dt: f64) {
        let animations = self.config.animations;
        let place = self.card_place();
        let (Some(card), Some(media)) = (self.dock.card.as_mut(), self.dock.media.as_mut()) else {
            return;
        };
        if card.openness(animations).1 {
            self.dock.card = None;
            return;
        }
        // Another song, or none: the card is put away.
        let same = media.player.as_ref().map(media::song_key);
        match place {
            Some((rect, cover)) if card.closing.is_none() => {
                if same.as_deref() != Some(card.song()) {
                    card.closing = Some(now);
                }
                card.rect = rect;
                card.from = cover;
            }
            None if card.closing.is_none() => card.closing = Some(now),
            _ => {}
        }
        card.refresh(media, now, dt, dark, animations);
    }

    /// Lets go of a press on the lyrics: a line is played from, or tapped while sung to align
    /// them; the bar plays from where it was let go.
    fn press_card(&mut self, part: CardPart, pos: Point<f64, Logical>) {
        let (Some(card), Some(media)) = (self.dock.card.as_mut(), self.dock.media.as_mut()) else {
            return;
        };
        match part {
            CardPart::Bar(_) => {
                let through = card.scrub.take().unwrap_or_else(|| card.through_at(pos));
                if let Some(length) = media.player.as_ref().and_then(|player| player.length) {
                    media.seek(through * length);
                }
            }
            CardPart::Cancel => card.aligning = false,
            CardPart::Realign => card.aligning = true,
            CardPart::Away => card.menu = None,
            CardPart::Source => {
                // It opens on the version chosen.
                let checked = media.lyrics().and_then(|lyrics| {
                    let player = media.player.as_ref()?;
                    media::menu(&lyrics, player)
                        .1
                        .iter()
                        .position(|entry| entry.checked)
                });
                card.menu = if card.menu.is_some() {
                    None
                } else {
                    Some(checked.unwrap_or(0))
                };
            }
            CardPart::Menu(action) => self.choose_in_card_menu(action),
            CardPart::Row(row) => {
                if card.part_at(pos, media) == Some(part) {
                    self.activate_card_row(row);
                }
            }
        }
    }

    fn choose_in_card_menu(&mut self, action: media::MenuAction) {
        let (Some(card), Some(media)) = (self.dock.card.as_mut(), self.dock.media.as_mut()) else {
            return;
        };
        card.menu = None;
        match action {
            media::MenuAction::Choose(index) => {
                media.set(|_, choice| *choice = Some(media::Choice::Candidate(index)))
            }
            media::MenuAction::Plain => media.set(|_, choice| *choice = Some(media::Choice::Plain)),
            media::MenuAction::Align => {
                media.set(|_, choice| {
                    if *choice == Some(media::Choice::Plain) {
                        *choice = None;
                    }
                });
                card.aligning = true;
            }
            media::MenuAction::ResetAlignment => {
                media.set(|alignment, _| alignment.anchors.clear());
                card.aligning = false;
            }
            media::MenuAction::Earlier => media.set(|alignment, _| alignment.offset -= 0.5),
            media::MenuAction::Later => media.set(|alignment, _| alignment.offset += 0.5),
        }
    }

    /// A line of the lyrics chosen: played from, or, while aligning or unaligned, the line
    /// heard now.
    fn activate_card_row(&mut self, row: usize) {
        let (Some(card), Some(media)) = (self.dock.card.as_mut(), self.dock.media.as_mut()) else {
            return;
        };
        let Some(lyrics) = media.lyrics() else {
            return;
        };
        let mode = lyrics.mode();
        let Some(start) = lyrics.rows().get(row).map(|row| row.start) else {
            return;
        };
        if mode == media::Mode::Plain {
            return;
        }
        if card.aligning || mode == media::Mode::Unaligned {
            let Some(position) = media.position(Instant::now()) else {
                return;
            };
            media.set(|alignment, _| alignment.tap(start, position));
            card.aligning = false;
        } else {
            let to = lyrics.playback_time(start);
            media.seek(to);
        }
    }

    /// Keys while the lyrics are open: up and down along the lines or the menu, Return to
    /// choose, left and right 5 seconds, Page Up and Page Down 30, Home and End.
    pub fn media_card_key(&mut self, sym: Keysym) -> bool {
        let Some(card) = self.dock.card.as_mut().filter(|card| card.closing.is_none()) else {
            return false;
        };
        if let Some(focused) = card.menu {
            let entries = card.menu_entries();
            let step = |from: usize, by: isize| {
                let mut at = from as isize;
                loop {
                    at += by;
                    match entries.get(usize::try_from(at).ok()?) {
                        Some(entry) if entry.enabled => return Some(at as usize),
                        Some(_) => {}
                        None => return None,
                    }
                }
            };
            match sym {
                Keysym::Up => card.menu = Some(step(focused, -1).unwrap_or(focused)),
                Keysym::Down => card.menu = Some(step(focused, 1).unwrap_or(focused)),
                Keysym::Tab => card.menu = None,
                Keysym::Return | Keysym::KP_Enter | Keysym::space => {
                    if let Some(entry) = entries.get(focused).filter(|entry| entry.enabled) {
                        let action = entry.action;
                        self.choose_in_card_menu(action);
                    }
                }
                _ => return false,
            }
            return true;
        }
        let rows = card.row_count();
        let from = card.focus.or(card.active);
        let by = match sym {
            Keysym::Up => Some(-1),
            Keysym::Down => Some(1),
            _ => None,
        };
        if let Some(by) = by {
            if rows > 0 {
                let row = match from {
                    Some(from) if card.focus.is_some() => from.saturating_add_signed(by).min(rows - 1),
                    Some(from) => from,
                    None => 0,
                };
                card.focus = Some(row);
                card.show_row(row);
            }
            return true;
        }
        let Some(media) = self.dock.media.as_mut() else {
            return false;
        };
        let position = media.position(Instant::now()).unwrap_or(0.0);
        let length = media
            .player
            .as_ref()
            .and_then(|player| player.length)
            .unwrap_or(0.0);
        let to = match sym {
            Keysym::Return | Keysym::KP_Enter | Keysym::space => {
                if let Some(row) = card.focus {
                    self.activate_card_row(row);
                }
                return true;
            }
            Keysym::Left => position - 5.0,
            Keysym::Right => position + 5.0,
            Keysym::Page_Up => position - 30.0,
            Keysym::Page_Down => position + 30.0,
            Keysym::Home => 0.0,
            Keysym::End => length,
            _ => return false,
        };
        media.seek(to.clamp(0.0, length.max(0.0)));
        true
    }

    /// How large the lyrics are drawn while they grow out of the cover and back into it.
    pub fn dock_zoom_of(&self, id: &Id) -> Option<f64> {
        let card = self.dock.card.as_ref()?;
        let ids = self.dock.ids.as_ref()?;
        (ids.card == *id && self.config.animations).then(|| card.shown(true).1)
    }

    /// Closes an open folder, which goes back into its tile. Returns whether one was open.
    pub fn close_dock_stack(&mut self) -> bool {
        let had_listing = self.dock.listing.take().is_some();
        let Some(stack) = self.dock.stack.take() else {
            return had_listing;
        };
        self.put_stack_away(stack);
        true
    }

    fn put_stack_away(&mut self, mut stack: OpenStack) {
        stack.closed = Some(Instant::now());
        stack.hovered = None;
        stack.button_hovered = false;
        self.dock.closing = Some(stack);
    }

    /// The pressed item of the open folder is dragged out of it, as a file, and the
    /// folder closes.
    fn drag_out_of_stack(&mut self) {
        let Some((path, from, serial, middle)) = self.dock.stack_press.take() else {
            return;
        };
        let Some(stack) = self.dock.stack.take() else {
            return;
        };
        let item = stack.items.iter().find(|item| item.path == path).cloned();
        let dark = self.menu_bar_dark();
        let picture = item
            .and_then(|item| self.file_icon(&item, dark))
            .and_then(|icon| crate::desktop::dragged_alone(&icon, (middle - from).to_i32_round()));
        self.put_stack_away(stack);
        self.start_file_drag(vec![path], picture, from, serial, false);
    }

    /// A file manager started dragging: what it drags is asked for at once, as a list of
    /// files, so that the Dock knows it if it is dropped there.
    pub fn dock_drag_started(&mut self, source: &impl Source) {
        self.dock.dnd = None;
        self.dock.copy_only = source.metadata().is_some_and(|meta| {
            !meta.dnd_actions.is_empty() && !meta.dnd_actions.contains(&smithay::input::dnd::DndAction::Move)
        });
        self.dock.bookmark = source
            .metadata()
            .is_some_and(|meta| meta.mime_types.iter().any(|mime| mime == BOOKMARK));
        let offers = source.metadata().is_some_and(|meta| {
            (meta.mime_types.iter())
                .any(|mime| mime == "text/uri-list" || mime == BOOKMARK || dragged_data_name(mime).is_some())
        });
        if offers {
            self.read_dragged_files(source);
        }
    }

    /// Asks what is dragged for its files, as a `text/uri-list`, which comes when the
    /// program gets to it; an X11 program's drag is asked before it says what it offers.
    pub(crate) fn read_dragged_files(&mut self, source: &impl Source) {
        let mimes = source.metadata().map(|meta| meta.mime_types).unwrap_or_default();
        // What X11 programs offer is not known yet: their files are asked for regardless.
        // A bookmark says its folder as a `text/uri-list` under a type of its own.
        let list = match mimes.iter().find(|mime| *mime == "text/uri-list" || *mime == BOOKMARK) {
            Some(mime) => Some(mime.as_str()),
            None => mimes.is_empty().then_some("text/uri-list"),
        };
        let uris = list.and_then(|mime| asked(source, mime));
        // A picture dragged out of a web page comes as its bytes, with no file to it.
        let data = mimes
            .iter()
            .find_map(|mime| Some((mime, dragged_data_name(mime)?)))
            .and_then(|(mime, name)| Some((asked(source, mime)?, name)));
        let found = Arc::new(Mutex::new(None));
        let into = found.clone();
        // The program writes them when it reads its socket, after this frame's events go out.
        std::thread::spawn(move || {
            let mut paths = if let Some(read) = uris {
                let mut text = String::new();
                if let Err(err) = std::fs::File::from(read).take(URI_LIST_LIMIT).read_to_string(&mut text) {
                    tracing::warn!("reading a drag's files: {err}");
                }
                uri_paths(&text)
            } else {
                Vec::new()
            };
            if let Some((read, name)) = data.filter(|_| paths.is_empty()) {
                match save_dragged_data(read, &name) {
                    Ok(path) => paths.push(path),
                    Err(err) => tracing::warn!("keeping a dragged {name}: {err}"),
                }
            }
            if let Ok(mut found) = into.lock() {
                *found = Some(paths);
            }
        });
        self.dock.dnd = Some(found);
    }

    /// A drag ended. Dropped on the Dock, where no program took it, the files go where
    /// `drop_files_on_dock` puts them.
    pub fn dock_dropped(&mut self, validated: bool) {
        let found = self.dock.dnd.take();
        if validated {
            return;
        }
        let paths = found
            .and_then(|found| found.lock().ok().and_then(|found| found.clone()))
            .unwrap_or_default();
        // A bookmark's folder is kept on the Dock and nothing else: never moved, trashed or
        // opened by where it is let go. Files takes the bookmark off when the Dock did not.
        if std::mem::take(&mut self.dock.bookmark) {
            let pos = self.desktop_pointer();
            if self.dock_covers(pos) && self.dock_keeps_at(pos) {
                self.keep_folders(&paths);
            }
            return;
        }
        self.files_dropped_here(&paths);
    }

    /// Nekoland itself drags `paths`, known from the start.
    pub(crate) fn dock_files_dragged(&mut self, paths: Vec<PathBuf>) {
        self.dock.dnd = Some(Arc::new(Mutex::new(Some(paths))));
    }

    /// Whether files are being dragged, by Nekoland or a program, once it has said which.
    pub(crate) fn dock_files_dragged_now(&self) -> bool {
        self.dock.dnd.as_ref().is_some_and(|found| {
            found
                .lock()
                .is_ok_and(|found| found.as_ref().is_some_and(|paths| !paths.is_empty()))
        })
    }

    /// Whether what is dropped is copied: with Ctrl held, or when its source lets go only
    /// of copies.
    pub(crate) fn copying(&self) -> bool {
        self.modifiers().ctrl || self.dock.copy_only
    }

    /// Nekoland's own drag lets go only of copies, as the launcher's.
    pub(crate) fn dock_copy_only(&mut self, copy: bool) {
        self.dock.copy_only = copy;
    }

    pub(crate) fn dock_drag_ended(&mut self) {
        self.dock.copy_only = false;
        self.dock.bookmark = false;
        self.dock.dnd = None;
        self.dock.spring = None;
    }

    /// Files dropped at `pos`: on an application, they open in it; on the Trash, they go
    /// there; on a kept folder, into it; elsewhere on the Dock, folders are kept. Returns
    /// whether the Dock was there to take them.
    pub(crate) fn drop_files_on_dock(&mut self, pos: Point<f64, Logical>, paths: &[PathBuf]) -> bool {
        if paths.is_empty() || !self.dock_covers(pos) {
            return false;
        }
        let tile = self
            .dock_tile_at(pos)
            .and_then(|index| self.dock.tiles.get(index))
            .cloned();
        match tile {
            Some(Tile::App { app_id, .. }) => config::launch(&format!("{app_id}.desktop"), paths.to_vec()),
            Some(Tile::Trash { .. }) => {
                config::trash(paths.to_vec());
                self.dock.trash.recheck();
            }
            // Into a kept folder, as onto a folder in a file manager.
            Some(Tile::Stack { path: folder, .. }) => drop_into(paths, &folder, self.copying()),
            _ => self.keep_folders(paths),
        }
        true
    }

    /// Whether what is let go at `pos` is kept there as a folder, not given to a tile.
    fn dock_keeps_at(&self, pos: Point<f64, Logical>) -> bool {
        let tile = self.dock_tile_at(pos).and_then(|index| self.dock.tiles.get(index));
        !matches!(tile, Some(Tile::App { .. } | Tile::Trash { .. } | Tile::Stack { .. }))
    }

    /// Keeps the folders among `paths` on the Dock, after those it keeps.
    fn keep_folders(&mut self, paths: &[PathBuf]) {
        let home = std::env::var("HOME").unwrap_or_default();
        let before = self.config.stacks.len();
        for path in paths.iter().filter(|path| path.is_dir()) {
            let written = match path.strip_prefix(&home) {
                Ok(rest) if !home.is_empty() => format!("~/{}", rest.display()),
                _ => path.display().to_string(),
            };
            if !self.config.stacks.iter().any(|stack| stack.folder() == *path) {
                self.config.stacks.push(Stack::new(written));
            }
        }
        if self.config.stacks.len() != before {
            config::save_stacks(&self.config.stacks);
        }
    }

    /// Starts an application from its desktop entry, or by its ID when it has none.
    pub fn launch_app(&mut self, app_id: &str) {
        config::spawn_asked(&self.launch_command(app_id));
    }

    /// The command that starts an application: its desktop entry's, or its ID.
    fn launch_command(&mut self, app_id: &str) -> String {
        self.apps.info(app_id).exec.clone().unwrap_or_else(|| app_id.to_string())
    }

    /// Brings an application's windows forward, on whichever desktop they are, and gives
    /// the keyboard to the one on top.
    fn bring_app(&mut self, app_id: &str) {
        let same = |window: &Window| window_names(window).1.eq_ignore_ascii_case(app_id);
        let on_screen: Vec<Window> = self
            .space
            .elements()
            .filter(|window| same(window))
            .cloned()
            .collect();
        if let Some(top) = on_screen.last().cloned() {
            for window in &on_screen {
                self.space.raise_element(window, false);
            }
            self.focus_window(&top);
            return;
        }
        let elsewhere = self.all_windows().find(|window| same(window)).cloned();
        if let Some(window) = elsewhere {
            self.restore_from_dock(&window);
        }
    }
}

/// Where a minimized window's picture goes in its tile, inside its rounded backing.
fn tile_picture(tile: Rectangle<i32, Logical>) -> Rectangle<i32, Logical> {
    let inset = 3;
    Rectangle::new(
        tile.loc + Point::from((inset, inset)),
        tile.size - Size::from((inset * 2, inset * 2)),
    )
}

/// The part of `rect` a window fills when fitted to it, in the middle.
pub(crate) fn fit_window(window: &Window, rect: Rectangle<i32, Logical>) -> Rectangle<i32, Logical> {
    let size = window.geometry().size;
    if size.w <= 0 || size.h <= 0 {
        return rect;
    }
    let scale = (f64::from(rect.size.w) / f64::from(size.w)).min(f64::from(rect.size.h) / f64::from(size.h));
    let fitted = Size::from((
        (f64::from(size.w) * scale).round() as i32,
        (f64::from(size.h) * scale).round() as i32,
    ));
    Rectangle::new(
        rect.loc + Point::from(((rect.size.w - fitted.w) / 2, (rect.size.h - fitted.h) / 2)),
        fitted,
    )
}

/// The menu entry and button that open a folder in the file manager.
fn open_label(name: &str) -> String {
    format!("打開「{name}」")
}

/// Where an application's desktop entry is, to show it in the file manager.
fn desktop_file(app_id: &str) -> Option<PathBuf> {
    gio::DesktopAppInfo::new(&format!("{app_id}.desktop"))?.filename()
}

/// Opens a file or folder in the program the desktop opens it with.
/// Moves files into a folder, as pasting what was cut does.
pub(crate) fn move_into(paths: &[PathBuf], folder: &Path) {
    file_op("move", paths, folder);
}

/// Files dropped on a folder: moved there on the same disk and copied to another, as the
/// Finder does, so that the only copy does not leave for a removable drive unasked; all
/// copied with `copy`, as Ctrl held does in the file manager.
pub(crate) fn drop_into(paths: &[PathBuf], folder: &Path, copy: bool) {
    if copy {
        file_op("copy", paths, folder);
        return;
    }
    use std::os::unix::fs::MetadataExt;
    let disk = |path: &Path| std::fs::metadata(path).map(|meta| meta.dev()).ok();
    let (same, other): (Vec<PathBuf>, Vec<PathBuf>) = paths
        .iter()
        .cloned()
        .partition(|path| disk(path).is_some() && disk(path) == disk(folder));
    file_op("move", &same, folder);
    file_op("copy", &other, folder);
}

/// A program of its own copies or moves, which shows how far it is and asks when a name is
/// taken there.
fn file_op(verb: &str, paths: &[PathBuf], folder: &Path) {
    let paths: Vec<&PathBuf> = paths
        .iter()
        .filter(|path| *path != folder && path.parent() != Some(folder))
        .collect();
    if paths.is_empty() {
        return;
    }
    let spawned = config::reaped(
        std::process::Command::new("nekoland-fileop")
            .arg(verb)
            .arg(folder)
            .args(paths),
    );
    if let Err(err) = spawned {
        tracing::warn!("nekoland-fileop: {err}");
    }
}

/// Has the file manager show `path` selected in the folder it is in.
pub(crate) fn reveal_path(path: &Path) {
    ask_file_manager("ShowItems", &[path.to_path_buf()]);
}

/// Calls a method of the file manager's D-Bus interface on `paths`: `ShowItems` or
/// `ShowItemProperties`. The names go as a GVariant, never through a shell, as a file may
/// be named anything.
pub(crate) fn ask_file_manager(method: &str, paths: &[PathBuf]) {
    let uris: Vec<String> = paths.iter().map(|path| gio::File::for_path(path).uri().into()).collect();
    config::mark_started();
    let spawned = config::reaped(
        std::process::Command::new("gdbus")
            .args(["call", "--session", "--dest", "org.freedesktop.FileManager1"])
            .args(["--object-path", "/org/freedesktop/FileManager1"])
            .args(["--method", &format!("org.freedesktop.FileManager1.{method}")])
            .args([uris.to_variant().print(false).as_str(), "''"]),
    );
    if let Err(err) = spawned {
        tracing::warn!("gdbus: {err}");
    }
}

pub(crate) fn open_path(path: &Path) {
    config::open_uri(&gio::File::for_path(path).uri());
}

/// The local files in a `text/uri-list`, as dragged out of a file manager.
/// Asks a drag's source for `mime`, which comes through the returned pipe.
fn asked(source: &impl Source, mime: &str) -> Option<OwnedFd> {
    let mut fds = [0; 2];
    if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
        tracing::warn!("pipe: {}", std::io::Error::last_os_error());
        return None;
    }
    // SAFETY: pipe2 just made these two descriptors, which nothing else owns.
    let (read, write) = unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) };
    source.send(mime, write);
    Some(read)
}

/// The file name for data a drag offers as `mime`, when it is a file's bytes or a picture:
/// Chromium names the file, `application/octet-stream;name="cat.png"`.
fn dragged_data_name(mime: &str) -> Option<String> {
    if let Some(name) = mime.strip_prefix("application/octet-stream;name=") {
        let name = name.trim_matches('"');
        // Only a name: the program says it, not where it goes.
        return Path::new(name).file_name().map(|name| name.to_string_lossy().into_owned());
    }
    let kind = mime.strip_prefix("image/")?.split(';').next()?;
    let extension = match kind {
        "jpeg" => "jpg",
        "svg+xml" => "svg",
        "x-icon" | "vnd.microsoft.icon" => "ico",
        kind if kind.chars().all(|c| c.is_ascii_alphanumeric()) => kind,
        _ => return None,
    };
    Some(format!("圖片.{extension}"))
}

/// Writes what was dragged into a folder of its own under the runtime directory, as a
/// file for the Dock and the desktop to take as any other. Folders of earlier drags go
/// once they are old enough for whatever took their files to have copied them.
fn save_dragged_data(read: OwnedFd, name: &str) -> std::io::Result<PathBuf> {
    const KEPT: std::time::Duration = std::time::Duration::from_secs(600);
    const LARGEST: u64 = 1 << 30;
    let dragged = gio::glib::user_runtime_dir().join("nekoland-dragged");
    if let Ok(entries) = std::fs::read_dir(&dragged) {
        for entry in entries.flatten() {
            let old = entry
                .metadata()
                .and_then(|meta| meta.modified())
                .is_ok_and(|at| at.elapsed().is_ok_and(|age| age > KEPT));
            if old {
                let _ = std::fs::remove_dir_all(entry.path());
            }
        }
    }
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_nanos());
    let folder = dragged.join(nanos.to_string());
    std::fs::create_dir_all(&folder)?;
    let path = folder.join(name);
    let mut file = std::fs::File::create(&path)?;
    std::io::copy(&mut std::fs::File::from(read).take(LARGEST), &mut file)?;
    Ok(path)
}

pub(crate) fn uri_paths(text: &str) -> Vec<PathBuf> {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .filter_map(|uri| gio::File::for_uri(uri).path())
        .collect()
}

/// The pane of window pictures: a card for each window with its icon and title, the card
/// under the pointer shaded with its close button showing. The pictures themselves are
/// drawn live over it.
fn draw_preview(
    size: Size<i32, Logical>,
    cards: &[Rectangle<i32, Logical>],
    origin: Point<i32, Logical>,
    titles: &[String],
    icon: Option<&ImageSurface>,
    hovered: Option<usize>,
    close_hovered: bool,
    dark: bool,
) -> Option<Picture> {
    let surface = text::canvas(size.w, size.h).ok()?;
    {
        let cr = Context::new(&surface).ok()?;
        paint_pane(
            &cr,
            f64::from(size.w),
            f64::from(size.h),
            f64::from(PREVIEW_RADIUS),
            dark,
            Tier::Menu,
        );
        let (r, g, b) = ink(dark);
        let font = text::font("9.75");
        for (index, (card, title)) in cards.iter().zip(titles).enumerate() {
            let card = Rectangle::<i32, Logical>::new(card.loc - origin, card.size);
            let (x, y) = (f64::from(card.loc.x), f64::from(card.loc.y));
            let lit = hovered == Some(index);
            if lit {
                text::rounded_rectangle(&cr, x, y, f64::from(card.size.w), f64::from(card.size.h), f64::from(crate::radius::INNER));
                cr.set_source_rgba(r, g, b, 0.10);
                cr.fill().ok()?;
            }
            let header_y = y + f64::from(CARD_PADDING);
            if let Some(icon) = icon {
                cr.set_source_surface(icon, x + f64::from(CARD_PADDING) + 2.0, header_y + 4.0)
                    .ok()?;
                cr.paint().ok()?;
            }
            let layout = text::new_layout(&cr);
            layout.set_font_description(Some(&font));
            layout.set_text(title);
            layout.set_width((CARD_WIDTH - CARD_PADDING * 2 - 16 - 12 - CLOSE - 6) * pango::SCALE);
            layout.set_ellipsize(pango::EllipsizeMode::End);
            let text_height = layout.pixel_size().1;
            cr.set_source_rgb(r, g, b);
            cr.move_to(
                x + f64::from(CARD_PADDING + 2 + 16 + 6),
                header_y + f64::from(CARD_HEADER - text_height) / 2.0,
            );
            pangocairo::functions::show_layout(&cr, &layout);

            let shot = Preview::shot(card);
            text::rounded_rectangle(
                &cr,
                f64::from(shot.loc.x),
                f64::from(shot.loc.y),
                f64::from(shot.size.w),
                f64::from(shot.size.h),
                6.0,
            );
            cr.set_source_rgba(0.0, 0.0, 0.0, if dark { 0.25 } else { 0.10 });
            cr.fill().ok()?;

            if lit {
                let button = Preview::close_button(card);
                let (cx, cy) = (
                    f64::from(button.loc.x) + f64::from(CLOSE) / 2.0,
                    f64::from(button.loc.y) + f64::from(CLOSE) / 2.0,
                );
                cr.arc(cx, cy, f64::from(CLOSE) / 2.0, 0.0, std::f64::consts::TAU);
                cr.set_source_rgba(r, g, b, if close_hovered { 0.22 } else { 0.10 });
                cr.fill().ok()?;
                let (r2, g2, b2) = ink_2(dark);
                cr.set_source_rgb(r2, g2, b2);
                cr.set_line_width(1.6);
                cr.set_line_cap(cairo::LineCap::Round);
                cr.move_to(cx - 3.5, cy - 3.5);
                cr.line_to(cx + 3.5, cy + 3.5);
                cr.move_to(cx + 3.5, cy - 3.5);
                cr.line_to(cx - 3.5, cy + 3.5);
                cr.stroke().ok()?;
            }
        }
    }
    text::picture(surface)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folders_list_has_each_item_then_a_line_and_the_way_to_open_it() {
        let dir = std::env::temp_dir().join(format!("nekoland-dock-list-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("inner")).unwrap();
        std::fs::write(dir.join("inner/note.txt"), "").unwrap();
        std::fs::write(dir.join("page.txt"), "").unwrap();
        let items = stacks::read_folder(&dir, Sort::Name);
        assert_eq!(items.len(), 2);
        // The folder and the file, a separator, and the folder itself in Files.
        assert_eq!(Nekoland::list_entries(&items, &dir, "list", Sort::Name).len(), 4);
        // More than a list shows: as many as it shows, then the same two.
        let many: Vec<Item> = items.iter().cycle().take(LIST_MAX + 5).cloned().collect();
        assert_eq!(Nekoland::list_entries(&many, &dir, "list", Sort::Name).len(), LIST_MAX + 2);
        assert_eq!(Nekoland::list_entries(&[], &dir, "list", Sort::Name).len(), 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn icons_grow_most_under_the_pointer_and_not_past_the_range() {
        assert_eq!(magnification(0.0, 1.6), 1.6);
        assert!((magnification(0.5, 1.6) - 1.3).abs() < 1e-9);
        assert_eq!(magnification(1.0, 1.6), 1.0);
        assert_eq!(magnification(3.0, 1.6), 1.0);
        assert!(magnification(0.2, 2.0) > magnification(0.4, 2.0));
    }

    #[test]
    fn the_pointer_is_on_a_tile_or_half_the_gap_beside_it() {
        let tile = |x: i32| Some((Rectangle::new((x, 0).into(), (40, 40).into()), 1.0));
        // Two tiles 12 apart, and one between them not drawn.
        let tiles = [tile(12), None, tile(64)];
        assert_eq!(tile_under(5.9, 12, tiles), None);
        assert_eq!(tile_under(6.0, 12, tiles), Some(0));
        assert_eq!(tile_under(57.9, 12, tiles), Some(0));
        assert_eq!(tile_under(58.0, 12, tiles), Some(2));
        assert_eq!(tile_under(110.0, 12, tiles), None);
        // Enlarged, the gap beside it is as much wider.
        assert_eq!(tile_under(0.5, 12, [Some((Rectangle::new((12, 0).into(), (40, 40).into()), 2.0))]), Some(0));
    }

    #[test]
    fn the_line_between_the_icons_is_dragged_for_the_docks_size() {
        let height = f64::from(Sizes::of(ART).height);
        assert_eq!(resized_art(ART, 500.0, 500.0), ART);
        // Up by the Dock's height, it is twice as tall.
        assert_eq!(resized_art(ART, 500.0, 500.0 - height), ART * 2);
        assert_eq!(resized_art(ART, 500.0, 0.0), MAX_ART);
        assert_eq!(resized_art(ART, 500.0, 900.0), MIN_ART);
    }

    #[test]
    fn a_press_becomes_a_drag_past_a_few_points() {
        let from = Point::from((100.0, 100.0));
        assert!(!dragged_far(from, (104.0, 104.0).into()));
        assert!(dragged_far(from, (105.0, 105.0).into()));
    }

    #[test]
    fn applications_and_folders_are_dragged_and_nothing_else() {
        let app = |kept| Tile::App {
            app_id: "org.gnome.Nautilus".into(),
            name: "檔案".into(),
            icon: None,
            running: true,
            active: false,
            kept,
            badge: None,
            progress: None,
            urgent: None,
        };
        // One only running is not taken off the Dock by being let go away from it.
        assert!(matches!(app(false).dragged(), Some((Dragged::App { app_id, .. }, false)) if app_id == "org.gnome.Nautilus"));
        assert!(matches!(app(true).dragged(), Some((Dragged::App { .. }, true))));
        assert!(Tile::Apps.dragged().is_none());
        assert!(Tile::Trash { full: false }.dragged().is_none());
        assert!(Tile::Separator("running").dragged().is_none());
    }

    #[test]
    fn a_dragged_one_is_kept_where_it_is_let_go() {
        assert_eq!(kept_after(vec!["a", "b"], "c", Some(1)), ["a", "c", "b"]);
        // Past the last of them, it is the last.
        assert_eq!(kept_after(vec!["a", "b"], "c", Some(9)), ["a", "b", "c"]);
        // Let go away from the Dock, it is kept no more.
        assert_eq!(kept_after(vec!["a", "b"], "c", None), ["a", "b"]);
    }

    #[test]
    fn tiles_are_laid_out_with_room_for_a_dragged_icon() {
        let tiles = [Tile::Apps, Tile::Separator("running"), Tile::Apps];
        let s = Sizes::of(ART);
        let (spans, width) = Nekoland::lay_out(&tiles, None, s);
        assert_eq!(spans, [(12, 40), (64, 1), (77, 40)]);
        assert_eq!(width, 129);
        let (spans, width_with_gap) = Nekoland::lay_out(&tiles, Some(1), s);
        assert_eq!(spans[1].0, 12 + (40 + 12) * 2);
        assert_eq!(width_with_gap, width + 40 + 12);
    }

    #[test]
    fn a_side_dock_is_turned_onto_its_edge_and_back() {
        let area = Rectangle::new((0, 0).into(), (1920, 1080).into());
        // The Dock's strip, 64 high at the turned bottom, 100 to 300 along.
        let strip = Rectangle::<f64, Logical>::new((100.0, 1856.0).into(), (200.0, 64.0).into());
        let left = Frame {
            side: DockPosition::Left,
            area,
        };
        assert_eq!(left.size(), Size::from((1080, 1920)));
        assert_eq!(
            left.rect(strip),
            Rectangle::new((0.0, 100.0).into(), (64.0, 200.0).into())
        );
        let right = Frame {
            side: DockPosition::Right,
            area,
        };
        assert_eq!(
            right.rect(strip),
            Rectangle::new((1856.0, 100.0).into(), (64.0, 200.0).into())
        );
        for frame in [
            left,
            right,
            Frame {
                side: DockPosition::Bottom,
                area,
            },
        ] {
            assert_eq!(frame.unrect(frame.rect(strip)), strip);
            // A point at the output's edge is at the turned bottom.
            let edge = frame.rect(strip).loc + Point::from((1.0, 1.0));
            assert!(strip.contains(frame.point(edge)));
        }
        // A popup opens past the far side of a left Dock's strip, kept on the output.
        let anchor = Rectangle::new((0, 100).into(), (64, 40).into());
        let at = beside(DockPosition::Left, area, anchor, Size::from((80, 20)), 10);
        assert_eq!(at, Point::from((74, 110)));
        let at = beside(
            DockPosition::Bottom,
            area,
            Rectangle::new((0, 1016).into(), (40, 64).into()),
            Size::from((80, 20)),
            10,
        );
        assert_eq!(at, Point::from((EDGE, 986)));
    }

    #[test]
    fn the_dock_grows_with_its_art_within_its_range() {
        assert_eq!(Sizes::of(ART).height, 64);
        let big = Sizes::of(80);
        assert_eq!(
            (big.art, big.gap, big.pad, big.height, big.radius),
            (80, 24, 24, 128, 40)
        );
        let small = Sizes::of(10);
        assert_eq!((small.art, small.pad, small.height), (MIN_ART, 8, 40));
        assert_eq!(Sizes::of(500).art, MAX_ART);
    }

    #[test]
    fn dragged_files_are_read_from_their_uris() {
        let text =
            "# from a file manager\r\nfile:///home/neko/%E4%B8%8B%E8%BC%89\r\nfile:///tmp/a%20b.txt\r\n";
        assert_eq!(
            uri_paths(text),
            [PathBuf::from("/home/neko/下載"), PathBuf::from("/tmp/a b.txt")]
        );
    }

    #[test]
    fn an_icon_is_trimmed_to_its_art() {
        let surface = ImageSurface::create(cairo::Format::ARgb32, 100, 100).unwrap();
        {
            let cr = Context::new(&surface).unwrap();
            cr.set_source_rgb(1.0, 0.0, 0.0);
            cr.rectangle(30.0, 40.0, 40.0, 20.0);
            cr.fill().unwrap();
        }
        let mut out = trimmed(surface, 40).unwrap();
        let stride = out.stride() as usize;
        let data = out.data().unwrap();
        let alpha = |x: usize, y: usize| data[y * stride + x * 4 + 3];
        // 40 by 20 of art fills the width and sits in the middle.
        assert!(alpha(0, 20) > 200 && alpha(39, 20) > 200);
        assert!(alpha(20, 5) < 10 && alpha(20, 34) < 10);
    }
}
