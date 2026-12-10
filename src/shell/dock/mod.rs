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
    path::PathBuf,
    sync::{
        mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};

use cairo::{Context, ImageSurface, Matrix};
use smithay::{
    backend::renderer::element::Id,
    desktop::Window,
    utils::{Logical, Point, Rectangle, Serial, Size},
};

use crate::{
    config::{self, DockPosition, MinimizeEffect, Show, Sort, View},
    control::ease_out,
    glass::Tier,
    kept::Kept,
    media::{self, Card, CardPart, NowPlaying},
    menubar::{Entry, MENU_BAR_HEIGHT},
    stacks::{Fan, FolderReading, Grid, Item, Reading},
    text::{self, Picture},
};

mod draw;
mod input;
mod layout;
mod stacks;

pub(crate) use stacks::{
    ask_file_manager, drop_into, fit_window, move_into, open_path, reveal_path, uri_paths,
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
    reading: Option<FolderReading>,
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
    /// The dragged icon, and whether its picture was read: until it is, it is drawn again.
    held: Option<(Picture, bool)>,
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
    file_icon_reads: Vec<(PathBuf, (bool, i32), Reading)>,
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


#[cfg(test)]
mod tests {
    use super::draw::trimmed;
    use super::*;
    use crate::Nekoland;

    #[test]
    fn a_folders_list_has_each_item_then_a_line_and_the_way_to_open_it() {
        let dir = std::env::temp_dir().join(format!("nekoland-dock-list-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("inner")).unwrap();
        std::fs::write(dir.join("inner/note.txt"), "").unwrap();
        std::fs::write(dir.join("page.txt"), "").unwrap();
        let items = crate::stacks::read_folder(&dir, Sort::Name);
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
