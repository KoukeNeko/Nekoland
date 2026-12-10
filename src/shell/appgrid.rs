//! The overview's applications, as GNOME shows them: the desktops' bar stays open at the
//! top, a search field under it, and every application below, a page at a time. Typing
//! narrows them down; a click starts one on the desktop shown, and one dragged onto a
//! desktop in the bar starts there, onto the add button on a new desktop, onto the Dock
//! is kept in it.
//!
//! As on the Mac's Launchpad, the grid is arranged by dragging: an application dropped
//! between others goes there, onto another makes a folder of the two, onto a folder goes
//! into it. A folder opens in a strip under its row, as on Mac OS X, the rows parting for
//! it; its applications are reordered there or dragged
//! out of it, and its name is changed by clicking it. The arrangement is kept in
//! `app-grid.toml` beside the configuration.
//!
//! An icon held down, or 編輯 in the menu a right click opens, starts arranging: the icons
//! shake, and a click no longer starts anything until Escape or a click beside them ends
//! it. The same menu puts the arrangement back as it was at first.
//!
//! The pages are not a picture: each icon and each name is a sprite, as `tiles` has them,
//! which a frame only places, so that turning a page, pointing at an icon, dragging one
//! or shaking them all draws nothing again. The long page of the other two styles is
//! still drawn whole, in `list`.

use std::{collections::HashMap, sync::Mutex, time::Instant};

use cairo::{Context, Format, ImageSurface, LinearGradient};
use gio::prelude::*;
use serde::{Deserialize, Serialize};
use smithay::{
    backend::renderer::element::{solid::SolidColorBuffer, Id},
    utils::{Logical, Point, Rectangle, Size},
};

mod list;
mod tiles;

pub use tiles::Stock;
use tiles::{Arrival, Board, Glide, Wanted};

use crate::stacks::layout as text_layout;
use crate::{
    config::{self, AppsView},
    dock::paint_pane,
    glass::Tier,
    menubar::{colors, draw_field, Overlay, FIELD_HEIGHT},
    overview::{expanded_height, BarAction},
    sprite::Placed,
    text::{self, Picture},
    Nekoland,
};

mod grid;
mod scene;
mod input;
mod draw;

pub(crate) use draw::*;

// Every measure of the page is a multiple of 8, as the rest of the desktop's are: icons 80
// apart each way, with their names in between.
const CELL_WIDTH: i32 = 144;
const CELL_HEIGHT: i32 = 144;
const ICON: i32 = 64;
/// How far under the top of its place an icon is.
const ICON_TOP: i32 = 16;
/// How much the icon under the pointer grows, as on the iPad, its name staying as it is.
const HOVER_LIFT: f64 = 1.08;
/// How many seconds an icon takes to grow most of the way under the pointer, or to settle
/// back: each moment it goes a share of what is left, so it starts quick and lands softly.
const LIFT_TIME: f64 = 0.1;
/// Nearer its own size than this, an icon the pointer left is drawn at it.
const LIFT_AT_REST: f64 = 0.002;
const SEARCH_WIDTH: i32 = 360;
/// The corner of the search field: the design language's for a field.
const SEARCH_RADIUS: i32 = crate::radius::CONTROL;
/// Room under the grid for the dots that tell the pages.
const DOTS: i32 = 40;
/// How long the view and a folder take to fade in.
const FADE_TIME: f64 = 0.2;
/// How much of the pages shows behind an open folder.
const FOLDER_DIM: f32 = 0.3;
/// Nearer its size than this, the view is drawn at it.
const ZOOM_AT_REST: f64 = 0.0005;
/// How much the wheel has to turn, in its own units, to go a page on.
const PAGE_SCROLL: f64 = 10.0;
const DRAG_THRESHOLD: f64 = 6.0;
const HELD_SIZE: i32 = 72;
/// How long an icon is held down before the grid is being arranged.
const HOLD_TIME: f64 = 0.5;
/// How far an icon being arranged turns either way, in radians, and how often a second.
const SHAKE: f64 = 0.03;
const SHAKE_RATE: f64 = 4.0;
/// How long a dragged icon rests at the grid's edge before the page turns.
const EDGE_TIME: f64 = 0.6;
const EDGE: f64 = 28.0;
/// Within this of an icon's middle, a dragged application goes onto it, not beside it.
const ONTO: f64 = 30.0;
/// The design language's step between an open folder's strip and what is in it and
/// beside it: the names over it, its own name, its last names, the icons under it.
const FOLDER_PADDING: i32 = 24;
/// The band an open folder's name is in, over its applications: the padding and a line.
const FOLDER_TITLE: i32 = FOLDER_PADDING + 24;
/// How far under the top of its place a name ends: a line of 16 under where it starts.
const NAME_END: i32 = ICON_TOP + ICON + 8 + 16;
/// How far under the top of its row the pages part for an open folder.
const FOLDER_SPLIT: i32 = NAME_END + FOLDER_PADDING;
/// The point an open folder's strip has up at its icon: how tall, and half as wide again.
const FOLDER_NOTCH: i32 = 12;
/// How far in from an open folder's top and bottom edges its strip darkens, and how dark it
/// is at them.
const FOLDER_SHADE: i32 = 14;
const FOLDER_SHADE_ALPHA: f64 = 0.25;
const ARRANGEMENT: &str = "app-grid.toml";

#[derive(Clone)]
struct GridApp {
    /// The desktop entry's name without `.desktop`, as the Dock keeps it.
    id: String,
    name: String,
    /// Everything it can be found by, in lower case.
    words: String,
    icons: Vec<String>,
    icon_key: String,
    /// What a folder made with it is called.
    category: &'static str,
    /// Whether it came with the system, as Nekoland's own programs do.
    built_in: bool,
}

/// A place on the grid: an application, or a folder of them.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Entry {
    App(usize),
    Folder(usize),
}

/// What is drawn in a place on the page: an entry, or the room kept for a dragged one.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Cell {
    Entry(Entry),
    Gap,
}

struct Folder {
    id: String,
    name: String,
    apps: Vec<usize>,
}

/// The arrangement as kept between sessions, by the applications' IDs.
#[derive(Serialize, Deserialize, Default)]
struct Arrangement {
    /// Applications and `folder:ID`s, in the grid's order.
    #[serde(default)]
    order: Vec<String>,
    #[serde(default)]
    folders: Vec<SavedFolder>,
    /// The applications last started from here, the latest first.
    #[serde(default)]
    recent: Vec<String>,
}

#[derive(Serialize, Deserialize)]
struct SavedFolder {
    id: String,
    name: String,
    apps: Vec<String>,
}

/// Where the parts of the view are on the output.
#[derive(Clone, Copy, PartialEq)]
struct Layout {
    search: Rectangle<i32, Logical>,
    /// The pages' grid; for the long page, the part of it in view.
    grid: Rectangle<i32, Logical>,
    columns: usize,
    rows: usize,
    /// How far each place is from the next, across and down: the icons keep their size on
    /// a larger output, and are further apart.
    pitch: Size<i32, Logical>,
    /// How many times its size the view is shown, about `pivot`, the output's corner: on
    /// an output with room for more than seven by five, it is enlarged to fill it, as
    /// Launchpad is. Everything else here is as it is before that.
    zoom: f64,
    pivot: Point<i32, Logical>,
    /// How far down an open folder may reach: its padding over the Dock.
    floor: i32,
    /// How far apart the pages are: the output's width, so that one leaves by a side of
    /// the screen as the next comes in by the other.
    stride: i32,
    /// The list of kinds beside the icons, in the sidebar style.
    sidebar: Option<Rectangle<i32, Logical>>,
}

impl Layout {
    /// Where a point of the screen is in the view, before it is enlarged.
    fn within(&self, on_screen: Point<f64, Logical>) -> Point<f64, Logical> {
        let pivot = self.pivot.to_f64();
        pivot + (on_screen - pivot).downscale(self.zoom)
    }

    fn per_page(&self) -> usize {
        self.columns * self.rows
    }

    /// Which place on the page a point is on, and how far from that place's icon middle.
    fn cell_at(&self, pos: Point<f64, Logical>) -> Option<(usize, f64)> {
        cell_at(self.grid, self.pitch, self.columns, self.rows, pos)
    }
}

/// Which place of a grid of `columns` by `rows` at `grid`, its places `pitch` apart, a
/// point is on, and how far from that place's icon middle.
fn cell_at(
    grid: Rectangle<i32, Logical>,
    pitch: Size<i32, Logical>,
    columns: usize,
    rows: usize,
    pos: Point<f64, Logical>,
) -> Option<(usize, f64)> {
    let x = pos.x - f64::from(grid.loc.x);
    let y = pos.y - f64::from(grid.loc.y);
    if x < 0.0 || y < 0.0 {
        return None;
    }
    let (column, row) = (
        (x / f64::from(pitch.w)) as usize,
        (y / f64::from(pitch.h)) as usize,
    );
    if column >= columns || row >= rows {
        return None;
    }
    let middle = (
        (column as f64 + 0.5) * f64::from(pitch.w),
        row as f64 * f64::from(pitch.h) + f64::from(ICON_TOP) + f64::from(ICON) / 2.0,
    );
    Some((row * columns + column, (x - middle.0).hypot(y - middle.1)))
}

/// Where the icon of a grid's place is on screen.
fn icon_rect(
    grid: Rectangle<i32, Logical>,
    pitch: Size<i32, Logical>,
    columns: usize,
    cell: usize,
) -> Rectangle<i32, Logical> {
    let (column, row) = ((cell % columns.max(1)) as i32, (cell / columns.max(1)) as i32);
    Rectangle::new(
        grid.loc + Point::from((column * pitch.w + (pitch.w - ICON) / 2, row * pitch.h + ICON_TOP)),
        Size::from((ICON, ICON)),
    )
}

/// Where an icon being dragged came from.
#[derive(Clone, Copy, PartialEq)]
enum Source {
    Grid,
    Folder(usize),
}

struct Held {
    entry: Entry,
    from: Source,
    grab: Point<f64, Logical>,
    /// Where the middle of its icon is on screen, on its way to the pointer, and how fast.
    at: Point<f64, Logical>,
    speed: Point<f64, Logical>,
    id: Id,
}

impl Held {
    /// An entry taken up, the middle of its icon at `at` to begin with.
    fn new(entry: Entry, from: Source, at: Point<f64, Logical>) -> Self {
        let half = f64::from(HELD_SIZE) / 2.0;
        Self {
            entry,
            from,
            grab: Point::from((half, half)),
            at,
            speed: Point::default(),
            id: Id::new(),
        }
    }
}

/// Where a dragged icon would go if let go now.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Target {
    Nowhere,
    /// Between the grid's entries, before the one at this place among those left.
    Between(usize),
    /// Onto the entry at this place among those left.
    Onto(usize),
    /// Among the open folder's applications.
    InFolder(usize),
}

/// How far each icon lately under the pointer has grown, from 0 to 1, by its place.
#[derive(Clone, Debug, Default, PartialEq)]
struct Lifts(Vec<(usize, f64)>);

impl Lifts {
    /// Moves every icon on, `seconds` later: the one at `hovered` toward its larger size,
    /// the others back, all at once where nothing is `animated`.
    fn step(&mut self, hovered: Option<usize>, seconds: f64, animated: bool) {
        if let Some(index) = hovered.filter(|index| self.0.iter().all(|(at, _)| at != index)) {
            self.0.push((index, 0.0));
        }
        let share = if animated { 1.0 - (-seconds / LIFT_TIME).exp() } else { 1.0 };
        for (index, lifted) in &mut self.0 {
            let goal = if Some(*index) == hovered { 1.0 } else { 0.0 };
            *lifted += (goal - *lifted) * share;
        }
        self.0
            .retain(|(index, lifted)| Some(*index) == hovered || *lifted > LIFT_AT_REST);
    }

    /// How many times its size the icon at a place is drawn.
    fn of(&self, index: usize) -> f64 {
        let lifted = self.0.iter().find(|(at, _)| *at == index).map_or(0.0, |(_, lifted)| *lifted);
        1.0 + (HOVER_LIFT - 1.0) * lifted
    }
}

/// What a press went down on.
#[derive(Clone, Copy, PartialEq)]
enum Pressed {
    Cell(usize),
    FolderCell(usize),
    /// An application on the long page.
    App(usize),
}

/// What a folder's strip was drawn with: its size, its name, whether it was being renamed,
/// and how far along it its name starts and its point is.
type FolderDrawn = (Size<i32, Logical>, String, bool, i32, Option<i32>, (usize, usize));

/// Where an open folder is, as on Mac OS X: a strip across the screen under its icon's row,
/// which the rows above and below part for. Its strip, its grid, and the grid's columns
/// and rows.
#[derive(Clone, Copy, Debug, PartialEq)]
struct FolderPlace {
    panel: Rectangle<i32, Logical>,
    grid: Rectangle<i32, Logical>,
    columns: usize,
    rows: usize,
    pitch: Size<i32, Logical>,
    /// How far the rows down to its icon's go up for it; those below go down by the rest
    /// of its height.
    up: i32,
    /// Where across the screen its point is: the middle of its icon, if that is on the page.
    notch: Option<i32>,
}

impl FolderPlace {
    /// The strip under the row `row` of the page, for a folder of `count` applications:
    /// as many rows of them as there is room for down to the Dock, the rows above going
    /// up to the search field at most.
    fn under(layout: &Layout, row: usize, count: usize, notch: Option<i32>) -> Self {
        let pitch = layout.pitch;
        let split = layout.grid.loc.y + row as i32 * pitch.h + FOLDER_SPLIT;
        // What a place has under its name, more than the padding: it ends that much short.
        let trim = pitch.h - NAME_END - FOLDER_PADDING;
        let bottom = layout.floor;
        let room = bottom - (layout.search.loc.y + FOLDER_SPLIT) - FOLDER_TITLE + trim;
        let columns = layout.columns.max(1);
        let rows = count.max(1).div_ceil(columns).min((room / pitch.h).max(1) as usize);
        let height = FOLDER_TITLE + rows as i32 * pitch.h - trim;
        let up = (split + height - bottom).max(0);
        let left = layout.grid.loc.x + layout.grid.size.w / 2 - layout.stride / 2;
        let panel = Rectangle::new((left, split - up).into(), (layout.stride, height).into());
        Self {
            panel,
            grid: Rectangle::new(
                (layout.grid.loc.x, panel.loc.y + FOLDER_TITLE).into(),
                (columns as i32 * pitch.w, rows as i32 * pitch.h).into(),
            ),
            columns,
            rows,
            pitch,
            up,
            notch,
        }
    }

    /// Where the pages part, at rest.
    fn split(&self) -> i32 {
        self.panel.loc.y + self.up
    }

    /// How many applications it shows at once: the rest are on further pages of it.
    fn per_page(&self) -> usize {
        self.columns * self.rows
    }

    /// Which of a folder's applications a point is on, with its page `page` shown.
    fn cell_at(&self, page: usize, pos: Point<f64, Logical>) -> Option<usize> {
        cell_at(self.grid, self.pitch, self.columns, self.rows, pos).map(|(cell, _)| page * self.per_page() + cell)
    }

    /// How far the rows under it go down for it: until their icons are the padding under it.
    fn down(&self) -> i32 {
        self.panel.size.h - self.up - (self.pitch.h - FOLDER_SPLIT + ICON_TOP - FOLDER_PADDING)
    }

    /// Where its name starts, along the strip: over the first icon's side.
    fn title_x(&self) -> i32 {
        self.grid.loc.x - self.panel.loc.x + (self.pitch.w - ICON) / 2
    }
}

struct OpenFolder {
    folder: usize,
    renaming: bool,
    opened: Instant,
    /// Which page of its applications is shown, where it holds more than fit.
    page: usize,
    hovered: Option<usize>,
    lifts: Lifts,
    /// Its applications in their places, room kept where a dragged one would go, and
    /// where each is on its way to its own.
    cells: Vec<Cell>,
    glides: HashMap<Entry, Glide>,
    picture: Option<Picture>,
    /// Its bottom edge, apart from the strip, to go with the strip's bottom as it opens: the
    /// strip's picture shows only its top while it is shorter.
    bottom: Option<Picture>,
    drawn: Option<FolderDrawn>,
}

impl OpenFolder {
    fn new(folder: usize) -> Self {
        Self {
            folder,
            renaming: false,
            opened: Instant::now(),
            page: 0,
            hovered: None,
            lifts: Lifts::default(),
            cells: Vec::new(),
            glides: HashMap::new(),
            picture: None,
            bottom: None,
            drawn: None,
        }
    }
}

pub struct AppGrid {
    style: AppsView,
    apps: Vec<GridApp>,
    /// The latest started, by ID.
    recent: Vec<String>,
    /// How far down the long page is scrolled, and the kind chosen in the sidebar.
    scroll: f64,
    category: usize,
    /// The application the arrow keys have come to on the long page.
    focus: Option<usize>,
    list_picture: Option<Picture>,
    list_drawn: Option<list::ListDrawn>,
    sidebar_picture: Option<(list::SidebarDrawn, Picture)>,
    entries: Vec<Entry>,
    folders: Vec<Folder>,
    query: String,
    /// What the input method is composing, shown after the query until it is committed;
    /// and what it offers to choose from.
    pub preedit: String,
    pub candidates: Option<crate::ime::Candidates>,
    candidates_picture: Option<(crate::ime::Candidates, Picture)>,
    /// Whether the input method has been told that this view takes keys.
    pub ime_focused: bool,
    page: usize,
    /// The page shown, on its way to `page`, and how fast it is turning.
    shown: f64,
    turning: f64,
    /// The places as they are now, and where each entry is on its way to its own.
    cells: Vec<Cell>,
    glides: HashMap<Entry, Glide>,
    /// What was typed when the entries last took their places.
    glided_for: String,
    /// Whether the first page's sprites were there for a frame yet.
    arrived: bool,
    hovered: Option<usize>,
    lifts: Lifts,
    press: Option<(Pressed, Point<f64, Logical>)>,
    pressed: Instant,
    /// Since when the grid is being arranged.
    editing: Option<Instant>,
    held: Option<Held>,
    target: Target,
    /// Where room is kept for a dragged icon among the grid's entries: first where it was,
    /// then where it was last aimed between others.
    gap: Option<usize>,
    /// Since when a dragged icon has rested at an edge of the grid, and which.
    edge: Option<(bool, Instant)>,
    open: Option<OpenFolder>,
    /// The folder that was open, going back into its icon since it was closed.
    closed: Option<(OpenFolder, Instant)>,
    /// An application was started from the open folder: the view leaves once that is shut.
    leaving: bool,
    opened: Instant,
    last_tick: Instant,
    scrolled: f64,
    layout: Option<Layout>,
    /// The dots that tell the pages, drawn for so many with this one lit.
    dots: Option<((usize, usize), Picture)>,
    search: Option<((String, String), Picture)>,
    held_picture: Option<Picture>,
    /// The tint over the glass behind it all, as large as the output.
    tint: SolidColorBuffer,
    ids: [Id; 8],
}

/// The glass behind the applications: the desktop blurred, under a dark tint.
pub struct Backdrop<'a> {
    pub id: &'a Id,
    pub rect: Rectangle<i32, Logical>,
    pub fade: f32,
    pub tint: &'a SolidColorBuffer,
}

/// The tint: a dark sheet over the blurred desktop, which the applications show on.
const TINT: [f32; 4] = [0.059, 0.059, 0.074, 0.565];

/// What the applications put on screen: overlays and sprites in front of the desktops'
/// bar, front first, and the glass behind everything.
pub struct AppsScene<'a> {
    pub front: Vec<Layer<'a>>,
    pub backdrop: Option<Backdrop<'a>>,
}

pub enum Layer<'a> {
    Overlay(Overlay<'a>),
    Sprites(Vec<Placed<'a>>),
}

/// What the menu a right click on the grid opens offers.
#[derive(Clone, Debug, PartialEq)]
pub enum AppsCommand {
    Edit,
    Reset,
    /// Asks Market to remove the app of this desktop ID, as its page does.
    Remove(String),
}

/// The kind of application a desktop entry says it is, as a folder of it is named.
fn category(info: &gio::DesktopAppInfo) -> &'static str {
    let categories = info.categories().map(|text| text.to_string()).unwrap_or_default();
    let has = |names: &[&str]| categories.split(';').any(|category| names.contains(&category));
    if has(&["Game"]) {
        "遊戲"
    } else if has(&["WebBrowser", "InstantMessaging", "Chat", "Email", "Network"]) {
        "網際網路"
    } else if has(&["Graphics", "Audio", "Video", "AudioVideo"]) {
        "圖片與影音"
    } else if has(&["Office"]) {
        "辦公"
    } else if has(&["Development"]) {
        "開發"
    } else if has(&[
        "System",
        "Settings",
        "HardwareSettings",
        "PackageManager",
        "Security",
    ]) {
        "系統"
    } else if has(&["Utility"]) {
        "工具程式"
    } else {
        "資料夾"
    }
}

/// What the desktop IDs of Nekoland's own programs begin with.
const OWN_APPS: &str = "io.github.koukeneko.Nekoland.";

/// Whether an application came with the system rather than being put there by its user:
/// Nekoland's own, or one that runs in a terminal. A right click on one opens no menu.
pub(crate) fn is_built_in(id: &str, in_terminal: bool) -> bool {
    id.starts_with(OWN_APPS) || in_terminal
}

/// The applications as last listed on a thread, for the grid to open with at once: listing
/// them reads every desktop entry, a few milliseconds. None until they are, or since they
/// changed.
static LISTED: Mutex<Option<Vec<GridApp>>> = Mutex::new(None);

/// Has the applications listed again when the grid next opens: one was installed or removed.
pub(crate) fn forget_listed() {
    *LISTED.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = None;
}

/// `installed`, kept for the grid to open with; for a thread of its own.
fn list_installed() -> Vec<GridApp> {
    let apps = installed();
    *LISTED.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(apps.clone());
    apps
}

static SAVE_TX: Mutex<Option<std::sync::mpsc::Sender<(std::path::PathBuf, Arrangement)>>> =
    Mutex::new(None);

fn run_arrangement_saver<T>(rx: &std::sync::mpsc::Receiver<T>, mut write_one: impl FnMut(T)) {
    while let Ok(mut pending) = rx.recv() {
        while let Ok(newer) = rx.try_recv() {
            pending = newer;
        }
        write_one(pending);
    }
}

fn enqueue_arrangement_save(path: std::path::PathBuf, arrangement: Arrangement) {
    let mut slot = SAVE_TX.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let pending = match slot.as_ref() {
        Some(tx) => match tx.send((path, arrangement)) {
            Ok(()) => return,
            Err(err) => {
                *slot = None;
                err.0
            }
        },
        None => (path, arrangement),
    };
    let (tx, rx) = std::sync::mpsc::channel();
    if let Err(err) = tx.send(pending) {
        let (path, _) = err.0;
        tracing::warn!("{}: save channel closed", path.display());
        return;
    }
    match std::thread::Builder::new().name("nekoland-apps-save".into()).spawn(move || {
        run_arrangement_saver(&rx, |(path, arrangement)| {
            let written = toml::to_string(&arrangement)
                .map_err(std::io::Error::other)
                .and_then(|text| config::write_whole(&path, &text));
            if let Err(err) = written {
                tracing::warn!("{}: {err}", path.display());
            }
        });
    }) {
        Ok(_) => *slot = Some(tx),
        Err(err) => tracing::warn!("appgrid save: {err}"),
    }
}

/// Every application the desktop shows, A to Z by name.
fn installed() -> Vec<GridApp> {
    let mut apps: Vec<GridApp> = gio::AppInfo::all()
        .into_iter()
        .filter(gio::prelude::AppInfoExt::should_show)
        .filter_map(|app| app.downcast::<gio::DesktopAppInfo>().ok())
        .filter_map(|info| {
            let id = info.id()?.trim_end_matches(".desktop").to_string();
            let name = info.display_name().to_string();
            let words = [
                name.clone(),
                info.name().to_string(),
                info.generic_name()
                    .map(|name| name.to_string())
                    .unwrap_or_default(),
                info.keywords()
                    .iter()
                    .map(std::string::ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(" "),
                info.executable().display().to_string(),
                id.clone(),
            ]
            .join(" ")
            .to_lowercase();
            let icons = info.icon().map(crate::text::gio_icon_names).unwrap_or_default();
            Some(GridApp {
                built_in: is_built_in(&id, info.boolean("Terminal")),
                id,
                name,
                words,
                icon_key: tiles::icon_key(std::slice::from_ref(&icons), false),
                icons,
                category: category(&info),
            })
        })
        .collect();
    apps.sort_by_key(|app| app.name.to_lowercase());
    apps
}

/// The applications for what was typed: names starting with it first, then the rest
/// that mention it anywhere, as indexes into `words`, which are in lower case.
fn matching(words: &[(&str, &str)], query: &str) -> Vec<usize> {
    let query = query.trim().to_lowercase();
    let mut found: Vec<usize> = (0..words.len())
        .filter(|&i| query.is_empty() || words[i].1.contains(&query))
        .collect();
    if !query.is_empty() {
        found.sort_by_key(|&i| !words[i].0.to_lowercase().starts_with(&query));
    }
    found
}

/// The grid's entries and folders from what was kept: kept places first, then the
/// applications installed since, in the order they come.
fn arrange(ids: &[String], kept: &Arrangement) -> (Vec<Entry>, Vec<Folder>) {
    let index = |id: &str| ids.iter().position(|known| known == id);
    let folders: Vec<Folder> = kept
        .folders
        .iter()
        .map(|folder| Folder {
            id: folder.id.clone(),
            name: folder.name.clone(),
            apps: folder.apps.iter().filter_map(|id| index(id)).collect(),
        })
        .collect();
    let in_folder = |app: usize| folders.iter().any(|folder| folder.apps.contains(&app));
    let mut entries = Vec::new();
    for id in &kept.order {
        let entry = match id.strip_prefix("folder:") {
            Some(id) => folders
                .iter()
                .position(|folder| folder.id == id)
                .map(Entry::Folder),
            None => index(id).filter(|&app| !in_folder(app)).map(Entry::App),
        };
        if let Some(entry) = entry.filter(|entry| !entries.contains(entry)) {
            entries.push(entry);
        }
    }
    for folder in 0..folders.len() {
        if !entries.contains(&Entry::Folder(folder)) {
            entries.push(Entry::Folder(folder));
        }
    }
    for app in 0..ids.len() {
        if !in_folder(app) && !entries.contains(&Entry::App(app)) {
            entries.push(Entry::App(app));
        }
    }
    entries.retain(|entry| !matches!(entry, Entry::Folder(folder) if folders[*folder].apps.is_empty()));
    (entries, folders)
}

fn fade_since(at: Instant) -> f32 {
    crate::control::ease_out(at.elapsed().as_secs_f64() / FADE_TIME) as f32
}

/// What a page's place shows, to be drawn: an application's icon and name, or a folder's
/// first applications in a square, with its name.
struct Tile {
    name: String,
    icon: Option<ImageSurface>,
    minis: Vec<Option<ImageSurface>>,
}

impl Nekoland {
    /// Opens the overview on its applications, with `query` typed already; a second time,
    /// with nothing typed, closes it again.
    pub fn show_apps(&mut self, query: &str) {
        let came_with_it = self.overview.is_none();
        if let Some(overview) = &self.overview {
            if overview.apps.is_some() && query.is_empty() {
                self.close_overview(None);
                return;
            }
        } else {
            self.toggle_overview();
        }
        if let Some(overview) = self.overview.as_mut() {
            match overview.apps.as_mut() {
                Some(apps) => {
                    apps.query.push_str(query);
                    apps.page = 0;
                    apps.open = None;
                }
                None => {
                    overview.apps = Some(AppGrid::new(query, self.config.apps_view));
                    overview.under_apps = came_with_it;
                    self.app_stock.cool();
                }
            }
        }
    }

    /// How the applications are shown, while they are.
    pub fn apps_style(&self) -> Option<AppsView> {
        Some(self.overview.as_ref()?.apps.as_ref()?.style)
    }

    pub fn apps_shown(&self) -> bool {
        self.overview
            .as_ref()
            .is_some_and(|overview| overview.apps.is_some())
    }

    fn apps_layout(&self) -> Option<Layout> {
        self.layout_of(self.overview.as_ref()?.apps.as_ref()?.style)
    }

    /// Where the parts of the view are in a style, shown or not.
    fn layout_of(&self, style: AppsView) -> Option<Layout> {
        let output = self.space.outputs().next()?;
        let area = self.space.output_geometry(output)?;
        if style.is_list() {
            return Some(list::layout(
                style,
                area,
                crate::dock::dock_space(self.config.dock_size),
            ));
        }
        // Launchpad has the whole output; in the overview, the desktops' bar is above.
        let top = match style {
            AppsView::Launchpad => area.loc.y + 56,
            _ => area.loc.y + expanded_height(area) + 24,
        };
        let dock = area.loc.y + area.size.h - crate::dock::dock_space(self.config.dock_size);
        // With room for more than seven by five, all of it is enlarged to fill the room,
        // and laid out here as on the smaller output that makes it.
        let zoom = (f64::from(dock - top) / f64::from(FIELD_HEIGHT + 32 + 5 * CELL_HEIGHT + DOTS + 8))
            .min(f64::from(area.size.w) / f64::from(7 * CELL_WIDTH + 160))
            .max(1.0);
        let before = |length: i32| (f64::from(length) / zoom).round() as i32;
        let (top, dock) = (area.loc.y + before(top - area.loc.y), area.loc.y + before(dock - area.loc.y));
        let width = before(area.size.w);
        let bottom = dock - DOTS - 8;
        let columns = ((width - 160) / CELL_WIDTH).clamp(4, 7) as usize;
        let rows = ((bottom - top - FIELD_HEIGHT - 32) / CELL_HEIGHT).clamp(2, 5) as usize;
        // On an output with room for more than its seven by five, the places are further
        // apart to fill it, the icons as large as ever: no more than a quarter wider than
        // they are high.
        let high = if rows == 5 { (bottom - top - FIELD_HEIGHT - 32) / 5 } else { CELL_HEIGHT };
        let wide = if columns == 7 { ((width - 160) / 7).min(high * 5 / 4) } else { CELL_WIDTH };
        let pitch = Size::from((wide.max(CELL_WIDTH), high.max(CELL_HEIGHT)));
        let size = Size::from((columns as i32 * pitch.w, rows as i32 * pitch.h));
        let search = Rectangle::new(
            (area.loc.x + (width - SEARCH_WIDTH) / 2, top).into(),
            (SEARCH_WIDTH, FIELD_HEIGHT).into(),
        );
        let grid_top = top + FIELD_HEIGHT + 32;
        let grid = Rectangle::new((area.loc.x + (width - size.w) / 2, grid_top).into(), size);
        Some(Layout {
            search,
            grid,
            columns,
            rows,
            pitch,
            zoom,
            pivot: area.loc,
            floor: dock - FOLDER_PADDING,
            stride: width,
            sidebar: None,
        })
    }

    /// An application's icon at a size, or a folder's square of its first ones.
    fn grid_tile(&mut self, entry: Entry, size: i32) -> Option<Tile> {
        let apps = self.overview.as_ref()?.apps.as_ref()?;
        let (name, icons, minis): (String, Vec<String>, Vec<Vec<String>>) = match entry {
            Entry::App(app) => (
                apps.apps[app].name.clone(),
                apps.apps[app].icons.clone(),
                Vec::new(),
            ),
            Entry::Folder(folder) => {
                let folder = &apps.folders[folder];
                (
                    folder.name.clone(),
                    Vec::new(),
                    folder
                        .apps
                        .iter()
                        .take(9)
                        .map(|&app| apps.apps[app].icons.clone())
                        .collect(),
                )
            }
        };
        let mini_size = (size - 14) / 3 - 2;
        Some(Tile {
            name,
            icon: icons.iter().find_map(|name| self.dock_icon(name, size, true)),
            minis: minis
                .iter()
                .map(|names| {
                    names
                        .iter()
                        .find_map(|name| self.dock_icon(name, mini_size, true))
                })
                .collect(),
        })
    }

    /// Brings the view up to date before a frame: where a dragged icon is aimed, the page
    /// sliding into place, and what is drawn again when it changed.
    pub fn refresh_apps(&mut self) {
        // What is drawn here is shown enlarged: drawn that much denser, it stays sharp.
        let _denser = text::Denser::new(self.apps_zoom().ceil() as i32);
        let apps = self.overview.as_ref().and_then(|overview| overview.apps.as_ref());
        if apps.is_some_and(|apps| apps.leaving && apps.folder_gone()) {
            self.close_overview(None);
        }
        let layout = self.apps_layout();
        let animated = self.config.animations;
        let pointer = self.seat.get_pointer().map(|pointer| pointer.current_location());
        let output_size = self
            .space
            .outputs()
            .next()
            .and_then(|output| self.space.output_geometry(output))
            .map(|area| area.size);
        let Some(apps) = self.overview.as_mut().and_then(|overview| overview.apps.as_mut()) else {
            self.warm_stock();
            return;
        };
        let Some(layout) = layout else {
            return;
        };
        let pointer = pointer.map(|pointer| layout.within(pointer));
        apps.layout = Some(layout);
        let now = Instant::now();
        let dt = now.duration_since(apps.last_tick).as_secs_f64().min(0.1);
        apps.last_tick = now;
        apps.refresh_chrome(&layout, output_size);
        if apps.style.is_list() {
            self.refresh_list(&layout, pointer);
            return;
        }

        // A dragged icon resting at the grid's side turns the page that way.
        let mut pages = apps.pages(&layout);
        apps.turn_at_edge(&layout, pointer, pages, now);
        pages = pages.max(apps.page + 1);
        apps.page = apps.page.min(pages - 1);
        let target = apps.page as f64;
        if animated {
            crate::motion::settle(&mut apps.shown, &mut apps.turning, target, tiles::GLIDE_RATE, dt);
        }
        if !animated || ((apps.shown - target).abs() < 0.0005 && apps.turning.abs() < 0.01) {
            (apps.shown, apps.turning) = (target, 0.0);
        }
        if apps.press.is_some() && apps.pressed.elapsed().as_secs_f64() >= HOLD_TIME && apps.query.is_empty() {
            apps.editing.get_or_insert(now);
        }
        let cells = apps.cells();
        let first = apps.page * layout.per_page();
        apps.hovered = pointer
            .filter(|_| apps.held.is_none() && apps.open.is_none() && apps.shown == target)
            .and_then(|pos| layout.cell_at(pos))
            .map(|(cell, _)| first + cell)
            .filter(|&index| index < cells.len());
        apps.lifts.step(apps.hovered, dt, animated);

        // Other entries altogether take their places at once; the same ones glide there.
        let arrival = if animated && apps.glided_for == apps.query {
            Arrival::Gliding
        } else {
            Arrival::AtOnce
        };
        apps.glided_for = apps.query.clone();
        let (columns, per_page, stride) = (layout.columns, layout.per_page(), f64::from(layout.stride));
        let pitch = layout.pitch;
        tiles::glide(
            &mut apps.glides,
            &cells,
            |index| tiles::place(index, pitch, columns, per_page, stride),
            dt,
            arrival,
        );
        apps.cells = cells;
        if let (Some(held), Some(pos)) = (apps.held.as_mut(), pointer) {
            if animated {
                crate::motion::settle(&mut held.at.x, &mut held.speed.x, pos.x, tiles::FOLLOW_RATE, dt);
                crate::motion::settle(&mut held.at.y, &mut held.speed.y, pos.y, tiles::FOLLOW_RATE, dt);
            } else {
                held.at = pos;
            }
        }
        let lit = (apps.shown.round() as usize).min(pages - 1);
        if apps.dots.as_ref().map(|(drawn, _)| *drawn) != Some((pages, lit)) {
            apps.dots = draw_dots(layout.grid.size.w, pages, lit).map(|picture| ((pages, lit), picture));
        }

        // The sprites of what is on the pages in sight, and of what is held.
        let wanted = apps.wanted_near(per_page);
        for wanted in &wanted {
            self.stock(wanted);
        }
        self.refresh_folder(&layout, pointer, dt);
        // The view comes in once its first page is there to come in with.
        if let Some(apps) = self.overview.as_mut().and_then(|overview| overview.apps.as_mut()) {
            if !apps.arrived {
                apps.arrived = true;
                apps.opened = Instant::now();
                apps.last_tick = apps.opened;
            }
        }
    }

    /// Brings the open folder up to date: its applications gliding to their places, and
    /// its pane drawn again when its name changed.
    fn refresh_folder(&mut self, layout: &Layout, pointer: Option<Point<f64, Logical>>, dt: f64) -> Option<()> {
        let animated = self.config.animations;
        let apps = self.overview.as_mut()?.apps.as_mut()?;
        let place = apps.folder_layout(layout)?;
        let FolderPlace {
            panel,
            columns,
            rows,
            ..
        } = place;
        let cells = apps.folder_cells();
        let pages = cells.len().div_ceil(place.per_page()).max(1);
        let page = apps.open.as_ref()?.page.min(pages - 1);
        let hovered = pointer
            .filter(|_| apps.held.is_none())
            .and_then(|pos| place.cell_at(page, pos))
            .filter(|&cell| cell < cells.len());
        let wanted: Vec<Wanted> = (cells.iter())
            .filter_map(|cell| match cell {
                Cell::Entry(entry) => Some(apps.wanted(*entry)),
                Cell::Gap => None,
            })
            .collect();
        let open = apps.open.as_mut()?;
        let name = apps.folders[open.folder].name.clone();
        open.page = page;
        open.hovered = hovered;
        open.lifts.step(hovered, dt, animated);
        let arrival = if animated { Arrival::Gliding } else { Arrival::AtOnce };
        let stride = f64::from(panel.size.w);
        tiles::glide(
            &mut open.glides,
            &cells,
            // Its pages side by side, the one shown in the strip.
            |index| {
                tiles::place(index, place.pitch, columns, columns * rows, stride)
                    - Point::from((page as f64 * stride, 0.0))
            },
            dt,
            arrival,
        );
        open.cells = cells;
        let notch = place.notch.map(|notch| notch - panel.loc.x);
        let key = (panel.size, name, open.renaming, place.title_x(), notch, (pages, page));
        if open.drawn.as_ref() != Some(&key) || open.picture.is_none() {
            open.picture = draw_folder(&key);
            open.bottom = draw_folder_bottom(key.0.w);
            open.drawn = Some(key);
        }
        for wanted in &wanted {
            self.stock(wanted);
        }
        Some(())
    }

}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_opens_under_its_row_and_the_rows_part_for_it() {
        let layout = Layout {
            search: Rectangle::new((460, 56).into(), (SEARCH_WIDTH, 32).into()),
            grid: Rectangle::new((136, 120).into(), (7 * CELL_WIDTH, 4 * CELL_HEIGHT).into()),
            columns: 7,
            rows: 4,
            pitch: Size::from((CELL_WIDTH, CELL_HEIGHT)),
            zoom: 1.0,
            pivot: Point::from((0, 0)),
            floor: 120 + 4 * CELL_HEIGHT + DOTS,
            stride: 1280,
            sidebar: None,
        };
        // With room under its row, nothing goes up: the strip is right under the names.
        let top = FolderPlace::under(&layout, 0, 9, Some(640));
        assert_eq!((top.rows, top.up), (2, 0));
        assert_eq!(top.panel, Rectangle::new((0, 120 + FOLDER_SPLIT).into(), (1280, FOLDER_TITLE + 2 * CELL_HEIGHT - (CELL_HEIGHT - NAME_END - FOLDER_PADDING)).into()));
        // The next row's icons are as far under it as the names over it are: 24.
        assert_eq!(120 + CELL_HEIGHT + ICON_TOP + top.down(), top.panel.loc.y + top.panel.size.h + 24);
        assert_eq!(top.panel.loc.y, 120 + NAME_END + 24);
        // What does not fit is on its next page, a point on a place there being that one.
        assert_eq!(top.cell_at(1, top.grid.loc.to_f64() + Point::from((150.0, 10.0))), Some(15));
        // In the last row, the rows go up for it, and it ends where the dots do.
        let last = FolderPlace::under(&layout, 3, 9, Some(640));
        assert!(last.up > 0);
        assert_eq!(last.panel.loc.y + last.panel.size.h, 120 + 4 * CELL_HEIGHT + DOTS);
        assert_eq!(last.split(), 120 + 3 * CELL_HEIGHT + FOLDER_SPLIT);
        // However many it holds, its row stays under the top of the search field.
        let full = FolderPlace::under(&layout, 3, 200, None);
        assert!(full.split() - full.up - FOLDER_SPLIT >= layout.search.loc.y);
        // As many rows as there is height for: only what is past those is on a next page.
        assert_eq!(full.rows, 3);
    }

    #[test]
    fn an_icon_grows_under_the_pointer_and_settles_back_when_it_leaves() {
        let frame = 1.0 / 60.0;
        let mut lifts = Lifts::default();
        lifts.step(Some(3), frame, true);
        let first = lifts.of(3);
        assert!(first > 1.0 && first < HOVER_LIFT, "one frame is part of the way: {first}");
        for _ in 0..60 {
            lifts.step(Some(3), frame, true);
        }
        assert!((lifts.of(3) - HOVER_LIFT).abs() < 0.001);
        // On to the next: the one left comes down as the other goes up.
        lifts.step(Some(4), frame, true);
        assert!(lifts.of(3) < HOVER_LIFT && lifts.of(3) > 1.0);
        assert!(lifts.of(4) > 1.0);
        for _ in 0..120 {
            lifts.step(None, frame, true);
        }
        assert_eq!(lifts, Lifts::default());
        assert_eq!(lifts.of(3), 1.0);
    }

    #[test]
    fn with_nothing_animated_an_icon_is_at_its_size_at_once() {
        let mut lifts = Lifts::default();
        lifts.step(Some(1), 1.0 / 60.0, false);
        assert_eq!(lifts.of(1), HOVER_LIFT);
        lifts.step(None, 1.0 / 60.0, false);
        assert_eq!(lifts, Lifts::default());
    }

    #[test]
    fn a_grid_finds_the_cell_and_how_near_its_icon() {
        let grid = Rectangle::new((100, 200).into(), (CELL_WIDTH * 4, CELL_HEIGHT * 2).into());
        let pitch = Size::from((CELL_WIDTH, CELL_HEIGHT));
        let (cell, _) = cell_at(grid, pitch, 4, 2, Point::from((101.0, 201.0))).unwrap();
        assert_eq!(cell, 0);
        let middle = Point::from((
            100.0 + f64::from(CELL_WIDTH) * 2.5,
            200.0 + f64::from(CELL_HEIGHT) + f64::from(ICON_TOP) + f64::from(ICON) / 2.0,
        ));
        assert_eq!(cell_at(grid, pitch, 4, 2, middle), Some((6, 0.0)));
        assert_eq!(cell_at(grid, pitch, 4, 2, Point::from((99.0, 201.0))), None);
        assert_eq!(
            cell_at(
                grid,
                pitch,
                4,
                2,
                Point::from((101.0, 200.0 + f64::from(CELL_HEIGHT) * 2.0 + 1.0))
            ),
            None
        );
    }

    #[test]
    fn typing_finds_names_that_start_with_it_first() {
        let words = [
            ("Text Editor", "text editor gedit"),
            ("Terminal", "terminal foot"),
            ("Files", "files terminal"),
        ];
        assert_eq!(matching(&words, "ter"), [1, 2]);
        assert_eq!(matching(&words, ""), [0, 1, 2]);
    }

    #[test]
    fn nekolands_own_programs_and_those_of_a_terminal_came_with_the_system() {
        assert!(!is_built_in("org.mozilla.firefox", false));
        assert!(is_built_in("io.github.koukeneko.Nekoland.Settings", false));
        assert!(is_built_in("vim", true));
    }

    #[test]
    fn an_arrangement_keeps_its_order_and_puts_new_applications_last() {
        let kept: Arrangement = toml::from_str(
            r#"
            order = ["b", "folder:f", "gone"]
            [[folders]]
            id = "f"
            name = "工具程式"
            apps = ["c", "a"]
            "#,
        )
        .unwrap();
        let ids: Vec<String> = ["a", "b", "c", "d"].map(String::from).to_vec();
        let (entries, folders) = arrange(&ids, &kept);
        // "gone" is no longer installed; "d" was installed since and comes last.
        assert_eq!(entries, [Entry::App(1), Entry::Folder(0), Entry::App(3)]);
        assert_eq!(folders[0].apps, [2, 0]);
        assert_eq!(folders[0].name, "工具程式");
    }
}
