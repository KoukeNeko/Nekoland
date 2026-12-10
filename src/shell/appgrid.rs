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

impl AppGrid {
    pub fn style(&self) -> AppsView {
        self.style
    }

    /// How long the view has been coming in, once its first page is there to come in with.
    pub fn shown_for(&self) -> Option<std::time::Duration> {
        self.arrived.then(|| self.opened.elapsed())
    }

    fn new(query: &str, style: AppsView) -> Self {
        let listed = LISTED.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone();
        let apps = listed.unwrap_or_else(installed);
        let kept: Arrangement = config::config_file(ARRANGEMENT)
            .and_then(|path| std::fs::read_to_string(path).ok())
            .and_then(|text| {
                toml::from_str(&text)
                    .inspect_err(|err| tracing::warn!("{ARRANGEMENT}: {err}"))
                    .ok()
            })
            .unwrap_or_default();
        let ids: Vec<String> = apps.iter().map(|app| app.id.clone()).collect();
        let (entries, folders) = arrange(&ids, &kept);
        Self {
            style,
            recent: kept.recent,
            scroll: 0.0,
            category: 0,
            focus: None,
            list_picture: None,
            list_drawn: None,
            sidebar_picture: None,
            apps,
            entries,
            folders,
            query: query.to_string(),
            preedit: String::new(),
            candidates: None,
            candidates_picture: None,
            ime_focused: false,
            page: 0,
            shown: 0.0,
            turning: 0.0,
            cells: Vec::new(),
            glides: HashMap::new(),
            glided_for: query.to_string(),
            arrived: false,
            hovered: None,
            lifts: Lifts::default(),
            press: None,
            pressed: Instant::now(),
            editing: None,
            held: None,
            target: Target::Nowhere,
            gap: None,
            edge: None,
            open: None,
            closed: None,
            leaving: false,
            opened: Instant::now(),
            last_tick: Instant::now(),
            scrolled: 0.0,
            layout: None,
            dots: None,
            search: None,
            held_picture: None,
            tint: SolidColorBuffer::new((0, 0), TINT),
            ids: std::array::from_fn(|_| Id::new()),
        }
    }

    /// Writes the arrangement where it is kept.
    fn save(&self) {
        let arrangement = Arrangement {
            order: self
                .entries
                .iter()
                .map(|entry| match entry {
                    Entry::App(app) => self.apps[*app].id.clone(),
                    Entry::Folder(folder) => format!("folder:{}", self.folders[*folder].id),
                })
                .collect(),
            folders: self
                .folders
                .iter()
                .filter(|folder| !folder.apps.is_empty())
                .map(|folder| SavedFolder {
                    id: folder.id.clone(),
                    name: folder.name.clone(),
                    apps: folder.apps.iter().map(|&app| self.apps[app].id.clone()).collect(),
                })
                .collect(),
            recent: self.recent.clone(),
        };
        let Some(path) = config::config_file(ARRANGEMENT) else {
            return;
        };
        enqueue_arrangement_save(path, arrangement);
    }

    fn matches(&self) -> Vec<usize> {
        let words: Vec<(&str, &str)> = self
            .apps
            .iter()
            .map(|app| (app.name.as_str(), app.words.as_str()))
            .collect();
        matching(&words, &self.query)
    }

    /// The entries as they stand, the one being dragged out of the grid left out.
    fn remaining(&self) -> Vec<Entry> {
        match &self.held {
            Some(held) => self.without(held.entry, held.from),
            None => self.entries.clone(),
        }
    }

    /// The grid's entries without one being dragged out of it.
    fn without(&self, entry: Entry, from: Source) -> Vec<Entry> {
        self.entries
            .iter()
            .copied()
            .filter(|other| !(from == Source::Grid && *other == entry))
            .collect()
    }

    /// What the pages show: what matches what was typed, or the arrangement with room
    /// kept where a dragged icon would go.
    fn cells(&self) -> Vec<Cell> {
        if !self.query.is_empty() {
            return self
                .matches()
                .into_iter()
                .map(|app| Cell::Entry(Entry::App(app)))
                .collect();
        }
        let mut cells: Vec<Cell> = self.remaining().into_iter().map(Cell::Entry).collect();
        if let (Some(_), Some(at)) = (&self.held, self.gap) {
            cells.insert(at.min(cells.len()), Cell::Gap);
        }
        cells
    }

    /// What an entry's sprites are drawn from.
    fn wanted(&self, entry: Entry) -> Wanted {
        match entry {
            Entry::App(app) => Wanted {
                name: self.apps[app].name.clone(),
                icons: vec![self.apps[app].icons.clone()],
                folder: false,
                icon_key: self.apps[app].icon_key.clone(),
            },
            Entry::Folder(folder) => {
                let folder = &self.folders[folder];
                let icons: Vec<Vec<String>> =
                    folder.apps.iter().take(9).map(|&app| self.apps[app].icons.clone()).collect();
                Wanted {
                    name: folder.name.clone(),
                    icon_key: tiles::icon_key(&icons, true),
                    icons,
                    folder: true,
                }
            }
        }
    }

    /// Where the pages' first place is on screen, turned as far as they are.
    fn pages_origin(&self, layout: &Layout) -> Point<f64, Logical> {
        layout.grid.loc.to_f64() - Point::from((self.shown * f64::from(layout.stride), 0.0))
    }

    /// Where the middle of the icon in a place of the pages is on screen.
    fn icon_middle(&self, layout: &Layout, index: usize) -> Point<f64, Logical> {
        self.pages_origin(layout)
            + tiles::place(index, layout.pitch, layout.columns, layout.per_page(), f64::from(layout.stride))
            + Point::from((f64::from(layout.pitch.w) / 2.0, f64::from(ICON_TOP + ICON / 2)))
    }

    /// The open folder's applications in their places, room kept where a dragged one
    /// would go.
    fn folder_cells(&self) -> Vec<Cell> {
        let Some(open) = &self.open else {
            return Vec::new();
        };
        let mut shown: Vec<usize> = self.folders[open.folder].apps.clone();
        let mut gap = None;
        if let Some(held) = &self.held {
            if let (Entry::App(app), Source::Folder(_)) = (held.entry, held.from) {
                shown.retain(|&other| other != app);
                if let Target::InFolder(at) = self.target {
                    gap = Some(at.min(shown.len()));
                }
            }
        }
        let mut cells: Vec<Cell> = shown.into_iter().map(|app| Cell::Entry(Entry::App(app))).collect();
        if let Some(at) = gap {
            cells.insert(at, Cell::Gap);
        }
        cells
    }

    fn pages(&self, layout: &Layout) -> usize {
        self.cells().len().div_ceil(layout.per_page()).max(1)
    }

    fn fade(&self) -> f32 {
        fade_since(self.opened)
    }

    /// Fingers that held the view `arrived` of the way in, 0 to 1, let it go in: it goes on
    /// from there as from its own opening.
    pub fn go_on_from(&mut self, arrived: f64) {
        if self.arrived {
            let since = std::time::Duration::from_secs_f64(crate::motion::apps_time_at(arrived));
            let now = Instant::now();
            self.opened = now.checked_sub(since).unwrap_or(now);
        }
    }

    /// For how many seconds the icons have been shaking, while the grid is arranged.
    fn shake(&self) -> Option<f64> {
        self.editing
            .filter(|_| self.query.is_empty())
            .map(|since| since.elapsed().as_secs_f64())
    }

    /// Puts every application back where it is with nothing arranged, out of its folder.
    fn reset(&mut self) {
        let ids: Vec<String> = self.apps.iter().map(|app| app.id.clone()).collect();
        (self.entries, self.folders) = arrange(&ids, &Arrangement::default());
        self.open = None;
        self.page = 0;
        self.save();
    }

    /// Closes the open folder, which goes back into its icon.
    fn close_folder(&mut self) {
        if let Some(open) = self.open.take() {
            self.closed = Some((open, Instant::now()));
        }
    }

    /// Whether no folder is open or still closing.
    fn folder_gone(&self) -> bool {
        self.open.is_none()
            && (self.closed.as_ref())
                .is_none_or(|(open, closed)| crate::motion::folder_arrival(open.opened, Some(*closed)).is_none())
    }

    /// The folder to draw, open or on its way back in, and how far the pages have parted
    /// for it, 0 to 1.
    fn folder_shown(&self, layout: &Layout) -> Option<(&OpenFolder, FolderPlace, f64)> {
        let (open, closed) = match (&self.open, &self.closed) {
            (Some(open), _) => (open, None),
            (None, Some((open, closed))) => (open, Some(*closed)),
            (None, None) => return None,
        };
        let out = crate::motion::folder_arrival(open.opened, closed)?;
        Some((open, self.folder_place(open.folder, layout)?, out))
    }

    /// Where the open folder is, and its grid of applications.
    fn folder_layout(&self, layout: &Layout) -> Option<FolderPlace> {
        self.folder_place(self.open.as_ref()?.folder, layout)
    }

    fn folder_place(&self, folder: usize, layout: &Layout) -> Option<FolderPlace> {
        let count = self.folders.get(folder)?.apps.len();
        // Under its icon on the page, or, with no icon there, as while searching, the top row.
        let index = (self.cells.iter())
            .position(|cell| matches!(cell, Cell::Entry(Entry::Folder(other)) if *other == folder))
            .filter(|_| self.query.is_empty());
        let row = index.map_or(0, |index| index % layout.per_page().max(1) / layout.columns.max(1));
        let notch = index.map(|index| self.icon_middle(layout, index).x.round() as i32);
        Some(FolderPlace::under(layout, row, count, notch))
    }

    /// The tint under it all, as large as the output, and the search field.
    fn refresh_chrome(&mut self, layout: &Layout, output_size: Option<Size<i32, Logical>>) {
        if let Some(size) = output_size {
            self.tint.resize(size);
        }
        let typed = (self.query.clone(), self.preedit.clone());
        let stale = self
            .search
            .as_ref()
            .is_none_or(|(drawn, picture)| *drawn != typed || picture.size != layout.search.size);
        if stale {
            self.search = draw_search(&typed.0, &typed.1, layout.search.size).map(|picture| (typed, picture));
        }
        if self.candidates.as_ref() != self.candidates_picture.as_ref().map(|(drawn, _)| drawn) {
            self.candidates_picture = self
                .candidates
                .clone()
                .and_then(|candidates| Some((candidates.clone(), draw_candidates(&candidates)?)));
        }
    }

    /// Has an entry let go with the middle of its icon at `let_go` fly to its place from
    /// there, on the pages or in the open folder, shrinking back to its size as it goes.
    fn land(&mut self, entry: Entry, let_go: Point<f64, Logical>) {
        let Some(layout) = self.layout else {
            return;
        };
        let middle = Point::from((f64::from(layout.pitch.w) / 2.0, f64::from(ICON_TOP + ICON / 2)));
        let held_size = f64::from(HELD_SIZE) / f64::from(ICON);
        let in_folder = (self.open.as_ref())
            .is_some_and(|open| self.folders[open.folder].apps.iter().any(|&app| Entry::App(app) == entry));
        if let (true, Some(place)) = (in_folder, self.folder_layout(&layout)) {
            if let Some(open) = self.open.as_mut() {
                let at = let_go - place.grid.loc.to_f64() - middle;
                open.glides.insert(entry, Glide::new(at, held_size));
            }
        } else if self.entries.contains(&entry) {
            let at = let_go - self.pages_origin(&layout) - middle;
            self.glides.insert(entry, Glide::new(at, held_size));
        }
    }

    /// Lets a dragged icon go where it is aimed, and keeps the new arrangement.
    fn drop_held(&mut self, held: &Held) {
        let Held { entry, from, .. } = *held;
        if self.target == Target::Nowhere {
            return;
        }
        let Entry::App(app) = entry else {
            // A folder only moves among the others.
            if let Target::Between(at) = self.target {
                let mut entries = self.without(entry, from);
                entries.insert(at.min(entries.len()), entry);
                self.entries = entries;
                self.save();
            }
            return;
        };
        if let (Source::Folder(folder), Target::InFolder(at)) = (from, self.target) {
            let apps = &mut self.folders[folder].apps;
            apps.retain(|&other| other != app);
            apps.insert(at.min(apps.len()), app);
            self.save();
            return;
        }
        let mut entries = self.without(entry, from);
        if let Source::Folder(folder) = from {
            self.folders[folder].apps.retain(|&other| other != app);
        }
        match self.target {
            Target::Between(at) => entries.insert(at.min(entries.len()), entry),
            Target::Onto(at) => match entries.get(at).copied() {
                Some(Entry::Folder(folder)) => self.folders[folder].apps.push(app),
                Some(Entry::App(other)) => {
                    // One more name than there are folders: one of them is free.
                    let id = (0..=self.folders.len())
                        .map(|n| format!("folder-{n}"))
                        .find(|id| self.folders.iter().all(|folder| folder.id != *id))
                        .unwrap_or_default();
                    self.folders.push(Folder {
                        id,
                        name: self.apps[other].category.to_string(),
                        apps: vec![other, app],
                    });
                    entries[at] = Entry::Folder(self.folders.len() - 1);
                }
                None => entries.push(entry),
            },
            Target::InFolder(_) | Target::Nowhere => {}
        }
        // A folder its last application left goes too.
        entries
            .retain(|entry| !matches!(entry, Entry::Folder(folder) if self.folders[*folder].apps.is_empty()));
        self.entries = entries;
        self.save();
    }

    /// Turns the page toward the side of the grid a dragged icon has rested at long enough.
    fn turn_at_edge(&mut self, layout: &Layout, pointer: Option<Point<f64, Logical>>, pages: usize, now: Instant) {
        if let (Some(_), Some(pos), None) = (&self.held, pointer, &self.open) {
            let grid = layout.grid.to_f64();
            let side = if pos.x < grid.loc.x + EDGE {
                Some(false)
            } else if pos.x > grid.loc.x + grid.size.w - EDGE {
                Some(true)
            } else {
                None
            };
            self.edge = match (side, self.edge) {
                (Some(side), Some((was, since))) if side == was => {
                    if since.elapsed().as_secs_f64() >= EDGE_TIME {
                        self.page = if side {
                            (self.page + 1).min(pages)
                        } else {
                            self.page.saturating_sub(1)
                        };
                        Some((side, now))
                    } else {
                        Some((was, since))
                    }
                }
                (Some(side), _) => Some((side, now)),
                (None, _) => None,
            };
        }
    }

    /// The sprites wanted for what is on the pages in sight, and for what is held.
    fn wanted_near(&self, per_page: usize) -> Vec<Wanted> {
        let near = |index: usize| ((index / per_page.max(1)) as f64 - self.shown).abs() < 1.5;
        let mut wanted: Vec<Wanted> = (self.cells.iter().enumerate())
            .filter(|(index, _)| near(*index))
            .filter_map(|(_, cell)| match cell {
                Cell::Entry(entry) => Some(self.wanted(*entry)),
                Cell::Gap => None,
            })
            .collect();
        wanted.extend(self.held.as_ref().map(|held| self.wanted(held.entry)));
        wanted
    }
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

    /// What the view puts on screen in front of the desktops' bar, front first, and the
    /// glass that goes behind everything.
    pub fn apps_scene(&self) -> AppsScene<'_> {
        let nothing = AppsScene {
            front: Vec::new(),
            backdrop: None,
        };
        let Some(apps) = self.overview.as_ref().and_then(|overview| overview.apps.as_ref()) else {
            return nothing;
        };
        let (Some(layout), Some(output)) = (apps.layout, self.output_area()) else {
            return nothing;
        };
        // The output as the view has it, before it is enlarged.
        let area = Rectangle::new(output.loc, output.size.to_f64().downscale(layout.zoom).to_i32_round());
        // Out as it came in: with the overview it is part of, as that closes.
        let leaving = self.overview.as_ref().and_then(crate::overview::Overview::leaving);
        let fade = apps.fade().min(leaving.map_or(1.0, |leaving| leaving as f32));
        let stock = &self.app_stock;
        let seen = (f64::from(area.loc.x), f64::from(area.loc.x + area.size.w));
        let mut front: Vec<Overlay<'_>> = Vec::new();
        let mut layers = Vec::new();
        let pointer = self.seat.get_pointer().map(|pointer| pointer.current_location());
        if let (true, Some(held), Some(picture), Some(pos)) =
            (apps.style.is_list(), &apps.held, &apps.held_picture, pointer)
        {
            front.push(Overlay {
                fade: 1.0,
                id: &apps.ids[0],
                rect: Rectangle::new((pos - held.grab).to_i32_round(), picture.size),
                glass: None,
                alpha: 1.0,
                picture,
            });
        }
        if let (false, Some(held)) = (apps.style.is_list(), &apps.held) {
            let wanted = apps.wanted(held.entry);
            layers.push(Layer::Sprites(
                stock.held(&wanted, &held.id, held.at, f64::from(HELD_SIZE)).into_iter().collect(),
            ));
        }
        if let (true, Some(picture)) = (apps.style.is_list(), &apps.list_picture) {
            front.push(Overlay {
                fade,
                id: &apps.ids[1],
                rect: Rectangle::new(layout.grid.loc, picture.size),
                glass: None,
                alpha: 1.0,
                picture,
            });
        }
        // How far the pages have parted for the open folder, which they go dim by.
        let animated = self.config.animations;
        let folder = (apps.folder_shown(&layout))
            .map(|(open, place, out)| (open, place, if animated { out.clamp(0.0, 1.0) } else { 1.0 }))
            // It closes as the grid leaves, shut by half way, while the icons are still there.
            .map(|(open, place, out)| {
                let left = leaving.map_or(1.0, |leaving| (leaving * 2.0 - 1.0).max(0.0));
                (open, place, out * left)
            });
        let folder_fade = folder.as_ref().map_or(0.0, |(.., out)| *out as f32);
        if let Some((open, place, out)) = &folder {
            self.apps_folder_strip(apps, (*open, place, *out), seen, &mut front, &mut layers);
        }
        if !apps.style.is_list() {
            layers.extend(front.drain(..).map(Layer::Overlay));
            let parted = folder.as_ref().map(|(_, place, out)| (place, *out));
            let (sprites, dots) = self.apps_pages(apps, &layout, area, parted, leaving, fade);
            layers.push(Layer::Sprites(sprites));
            front.extend(dots);
        }
        // Out of the way of the rows that went up over it for a folder.
        let search_shown = match &folder {
            Some((_, place, _)) if place.up > 0 => 1.0 - folder_fade,
            _ => 1.0,
        };
        self.apps_search_overlays(apps, &layout, area, fade * search_shown, leaving, &mut front);
        // Behind its search field.
        if let (Some(sidebar), Some((_, picture))) = (layout.sidebar, &apps.sidebar_picture) {
            front.push(Overlay {
                fade,
                id: &apps.ids[5],
                rect: sidebar,
                glass: Some((Tier::Menu, list::SIDEBAR_RADIUS)),
                alpha: 1.0,
                picture,
            });
        }
        let backdrop = Some(Backdrop {
            id: &apps.ids[3],
            rect: output,
            fade,
            tint: &apps.tint,
        });
        layers.extend(front.into_iter().map(Layer::Overlay));
        zoom_layers(&mut layers, &layout, &apps.ids[6]);
        AppsScene {
            front: layers,
            backdrop,
        }
    }

    /// The open folder's strip under its row, its applications within it, and its top
    /// and bottom, as far as the pages have parted for it.
    fn apps_folder_strip<'a>(
        &'a self,
        apps: &'a AppGrid,
        (open, place, out): (&'a OpenFolder, &FolderPlace, f64),
        seen: (f64, f64),
        front: &mut Vec<Overlay<'a>>,
        layers: &mut Vec<Layer<'a>>,
    ) {
        let stock = &self.app_stock;
        // There to see well before the pages have parted all the way.
        let alpha = (out as f32 * 3.0).min(1.0);
        layers.extend(front.drain(..).map(Layer::Overlay));
        // The strip goes up with the rows above it, and is as tall as the pages have
        // parted; its applications go with it, and show only within it.
        let risen = f64::from(place.up) * (1.0 - out);
        let top = f64::from(place.panel.loc.y) + risen;
        let height = f64::from(place.panel.size.h) * out;
        let (left, width) = (f64::from(place.panel.loc.x), f64::from(place.panel.size.w));
        let sprites = stock.board(
            &Board {
                origin: place.grid.loc.to_f64() + Point::from((0.0, risen)),
                pitch: place.pitch,
                seen,
                cells: &open.cells,
                glides: &open.glides,
                lifts: &open.lifts,
                pressed: match apps.press {
                    Some((Pressed::FolderCell(cell), _)) => Some(cell),
                    _ => None,
                },
                aimed: None,
                shake: apps.shake(),
                alpha,
            },
            None,
            |entry| apps.wanted(entry),
        );
        layers.push(Layer::Sprites(
            (sprites.into_iter())
                .map(|sprite| sprite.clipped(Rectangle::new((left, top).into(), (width, height).into())))
                .collect(),
        ));
        if let Some(picture) = &open.picture {
            front.push(Overlay {
                fade: alpha,
                id: &apps.ids[4],
                rect: Rectangle::new(
                    (place.panel.loc.x, top.round() as i32 - FOLDER_NOTCH).into(),
                    (place.panel.size.w, FOLDER_NOTCH + height.round() as i32).into(),
                ),
                glass: None,
                alpha: 1.0,
                picture,
            });
        }
        if let Some(picture) = open.bottom.as_ref().filter(|_| height >= f64::from(FOLDER_SHADE)) {
            front.push(Overlay {
                fade: alpha,
                id: &apps.ids[7],
                rect: Rectangle::new(
                    (place.panel.loc.x, (top + height).round() as i32 - FOLDER_SHADE).into(),
                    picture.size,
                ),
                glass: None,
                alpha: 1.0,
                picture,
            });
        }
    }

    /// The grid's icons, flying in and out, parted and dimmed for an open folder as far as
    /// `folder` says, and the pages' dots under them.
    fn apps_pages<'a>(
        &'a self,
        apps: &'a AppGrid,
        layout: &Layout,
        area: Rectangle<i32, Logical>,
        folder: Option<(&FolderPlace, f64)>,
        leaving: Option<f64>,
        fade: f32,
    ) -> (Vec<Placed<'a>>, Option<Overlay<'a>>) {
        let (stock, animated) = (&self.app_stock, self.config.animations);
        let seen = (f64::from(area.loc.x), f64::from(area.loc.x + area.size.w));
        let folder_fade = folder.map_or(0.0, |(_, out)| out as f32);
        let aimed = match apps.target {
            // Among the places shown, the room kept before it counts too.
            Target::Onto(at) => Some(match apps.gap {
                Some(gap) if at >= gap => at + 1,
                _ => at,
            }),
            _ => None,
        };
        let dimmed = 1.0 - (1.0 - FOLDER_DIM) * folder_fade;
        // The rows down to the open folder's go up for its strip and the rest down,
        // dim, all but the folder itself.
        let parted = folder.map(|(place, out)| {
            let (up, down) = (f64::from(place.up) * out, f64::from(place.down()) * out);
            // A row that would go up past the search field's top goes out of sight.
            let past = f64::from(layout.search.loc.y + place.up + ICON_TOP + ICON / 2);
            // So does one that would go down past the floor, behind the Dock.
            let sunk = f64::from(layout.floor - place.down() - (NAME_END - ICON_TOP - ICON / 2));
            (f64::from(place.split()), up, down, place.notch.map(f64::from), (past, sunk))
        });
        let gone = (1.0 - folder_fade * 2.0).max(0.0);
        // Each in from off the screen, the middle ones of the pages first, and out the
        // other way. On a screen much larger than the grid, from two places around
        // it: from the screen's edges they would cross most of it.
        let around = Rectangle::new(
            layout.grid.loc - Point::from((layout.pitch.w * 2, layout.pitch.h * 2)),
            layout.grid.size + Size::from((layout.pitch.w * 4, layout.pitch.h * 4)),
        );
        let from = around.intersection(area).unwrap_or(area).to_f64();
        let (opened, half) = (apps.opened, layout.grid.size.to_f64() / 2.0);
        let middle = layout.grid.loc.to_f64() + Point::from((half.w, half.h));
        let reach = half.w.hypot(half.h).max(1.0);
        let flight = |home: Point<f64, Logical>| {
            let from_middle = home - middle;
            let arrived = if animated {
                crate::motion::app_arrival(opened, leaving, from_middle.x.hypot(from_middle.y) / reach)
            } else {
                1.0
            };
            let (now, grown) = crate::motion::app_flight(home, f64::from(CELL_WIDTH), from, arrived);
            // Solid as they come in, which fading in would show as icons still loading;
            // faded as they leave, not to be left where the view goes.
            let shown = if leaving.is_some() { (arrived * 3.0).clamp(0.0, 1.0) as f32 } else { 1.0 };
            match parted {
                Some((split, up, _, notch, (past, _))) if home.y < split => {
                    let open = notch.is_some_and(|notch| (home.x - notch).abs() < 1.0)
                        && split - home.y < f64::from(CELL_HEIGHT);
                    let shown = if home.y < past { shown * gone } else { shown };
                    (now - Point::from((0.0, up)), grown, if open { shown } else { shown * dimmed })
                }
                Some((_, _, down, _, (_, sunk))) => {
                    let shown = if home.y > sunk { shown * gone } else { shown };
                    (now + Point::from((0.0, down)), grown, shown * dimmed)
                }
                None => (now, grown, shown),
            }
        };
        let sprites = stock.board(
            &Board {
                origin: apps.pages_origin(layout),
                pitch: layout.pitch,
                seen,
                cells: &apps.cells,
                glides: &apps.glides,
                lifts: &apps.lifts,
                pressed: match apps.press {
                    Some((Pressed::Cell(cell), _)) => Some(cell),
                    _ => None,
                },
                aimed,
                shake: apps.shake(),
                // Flying in, they come in solid rather than with the view's fade.
                alpha: if animated && leaving.is_none() { 1.0 } else { fade },
            },
            Some(&flight),
            |entry| apps.wanted(entry),
        );
        let dots = apps.dots.as_ref().map(|(_, picture)| Overlay {
            fade,
            id: &apps.ids[1],
            rect: Rectangle::new(
                layout.grid.loc + Point::from((0, layout.grid.size.h)),
                picture.size,
            ),
            glass: None,
            // Gone before the rows under the folder come down over them.
            alpha: 1.0 - (folder_fade * 3.0).min(1.0),
            picture,
        });
        (sprites, dots)
    }

    /// The search field, let down from above the screen as the view comes in, and the
    /// candidates of what is being typed in it under it.
    fn apps_search_overlays<'a>(
        &self,
        apps: &'a AppGrid,
        layout: &Layout,
        area: Rectangle<i32, Logical>,
        search_fade: f32,
        leaving: Option<f64>,
        front: &mut Vec<Overlay<'a>>,
    ) {
        if let Some((_, picture)) = &apps.search {
            // Let down from above the screen, and back up as the view leaves.
            let above = if self.config.animations {
                let way = f64::from(layout.search.loc.y + layout.search.size.h - area.loc.y);
                (way * (1.0 - crate::motion::apps_drop(apps.opened, leaving))).round() as i32
            } else {
                0
            };
            front.push(Overlay {
                // Its glass goes with it, out of the way of the rows.
                fade: search_fade,
                id: &apps.ids[2],
                rect: Rectangle::new(layout.search.loc - Point::from((0, above)), layout.search.size),
                glass: Some((Tier::Menu, SEARCH_RADIUS)),
                alpha: 1.0,
                picture,
            });
        }
        // shortcut: under the search field even while a folder is renamed, near enough there.
        if let Some((_, picture)) = &apps.candidates_picture {
            front.push(Overlay {
                fade: leaving.map_or(1.0, |leaving| leaving as f32),
                id: &apps.ids[6],
                rect: Rectangle::new(
                    (
                        layout.search.loc.x,
                        layout.search.loc.y + layout.search.size.h + 8,
                    )
                        .into(),
                    picture.size,
                ),
                glass: Some((Tier::Menu, CANDIDATES_RADIUS)),
                alpha: 1.0,
                picture,
            });
        }
    }

    /// A press in the view. In an open folder: an application, or its name to change it;
    /// outside it, the folder closes. On the grid: an entry, which may be started, opened
    /// or dragged; the search field, which is typed in from anywhere, so that a press on it
    /// does nothing; the pages' dots; anywhere else leaves.
    pub fn apps_press(&mut self, pos: Point<f64, Logical>) {
        if self.apps_style().is_some_and(AppsView::is_list) {
            return self.list_press(pos);
        }
        let pos = self.apps_within(pos);
        let Some(apps) = self.overview.as_mut().and_then(|overview| overview.apps.as_mut()) else {
            return;
        };
        let Some(layout) = apps.layout else {
            return;
        };
        if let Some(place) = apps.folder_layout(&layout) {
            let panel = place.panel;
            // Its name, and as much again beside it.
            let title = Rectangle::new(
                panel.loc + Point::from((place.title_x() - 12, 0)),
                Size::from((CELL_WIDTH * 2, FOLDER_TITLE)),
            );
            let count = apps
                .open
                .as_ref()
                .map_or(0, |open| apps.folders[open.folder].apps.len());
            if let Some(open) = apps.open.as_mut() {
                if title.to_f64().contains(pos) {
                    open.renaming = true;
                } else if let Some(cell) = place.cell_at(open.page, pos).filter(|cell| *cell < count) {
                    open.renaming = false;
                    apps.press = Some((Pressed::FolderCell(cell), pos));
                    apps.pressed = Instant::now();
                } else if !panel.to_f64().contains(pos) {
                    apps.close_folder();
                    apps.save();
                }
            }
            return;
        }
        if layout.search.to_f64().contains(pos) {
            return;
        }
        let cells = apps.cells().len();
        let index = layout
            .cell_at(pos)
            .map(|(cell, _)| apps.page * layout.per_page() + cell)
            .filter(|&index| index < cells);
        match index {
            Some(index) => {
                apps.press = Some((Pressed::Cell(index), pos));
                apps.pressed = Instant::now();
            }
            // Between the pages' dots: to that page.
            None if pos.y >= f64::from(layout.grid.loc.y + layout.grid.size.h) => {
                let pages = apps.pages(&layout);
                let center = f64::from(layout.grid.loc.x + layout.grid.size.w / 2);
                let first = center - f64::from(pages as i32 - 1) * 9.0;
                let page = ((pos.x - first) / 18.0).round();
                if page >= 0.0 && (page as usize) < pages && (pos.x - (first + page * 18.0)).abs() < 9.0 {
                    apps.page = page as usize;
                } else {
                    self.leave_apps();
                }
            }
            None => self.leave_apps(),
        }
    }

    /// A click beside the icons: arranging ends, or with nothing arranged the view closes.
    fn leave_apps(&mut self) {
        let editing = self
            .overview
            .as_mut()
            .and_then(|overview| overview.apps.as_mut())
            .and_then(|apps| apps.editing.take());
        if editing.is_none() {
            self.close_overview(None);
        }
    }

    /// A right click on the grid opens its menu. Returns whether it did.
    pub fn apps_menu(&mut self, pos: Point<f64, Logical>) -> bool {
        let (on_screen, pos) = (pos, self.apps_within(pos));
        let Some(apps) = self.overview.as_ref().and_then(|overview| overview.apps.as_ref()) else {
            return false;
        };
        // Under the desktops' bar only, and not among what was typed for.
        let below_bar = apps.layout.is_some_and(|layout| pos.y >= f64::from(layout.search.loc.y));
        if apps.style.is_list() || !apps.query.is_empty() || !below_bar {
            return false;
        }
        // On an application that came with the system the click is taken, and opens nothing.
        let under = apps.layout.and_then(|layout| layout.cell_at(pos)).and_then(|(cell, _)| {
            let per_page = apps.layout.map_or(1, |layout| layout.per_page());
            apps.cells.get(apps.page * per_page + cell).copied()
        });
        if matches!(under, Some(Cell::Entry(Entry::App(app))) if apps.apps[app].built_in) {
            return true;
        }
        let edit = if apps.editing.is_some() { "完成" } else { "編輯" };
        let command = |command| crate::menubar::Command::Apps(command);
        let mut entries = Vec::new();
        if let Some(Cell::Entry(Entry::App(app))) = under {
            let remove = AppsCommand::Remove(apps.apps[app].id.clone());
            entries.push(crate::menubar::Entry::item("移除", command(remove)));
            entries.push(crate::menubar::Entry::separator());
        }
        entries.push(crate::menubar::Entry::item(edit, command(AppsCommand::Edit)));
        entries.push(crate::menubar::Entry::item("還原預設", command(AppsCommand::Reset)));
        self.open_menu_at(entries, on_screen.to_i32_round());
        true
    }

    pub fn run_apps_command(&mut self, command: &AppsCommand) {
        if let AppsCommand::Remove(id) = command {
            let desktop_id = crate::config::quote(&format!("{id}.desktop"));
            crate::config::spawn(&format!("nekoland-store --remove {desktop_id}"));
            return;
        }
        let Some(apps) = self.overview.as_mut().and_then(|overview| overview.apps.as_mut()) else {
            return;
        };
        match command {
            AppsCommand::Edit => {
                apps.editing = match apps.editing {
                    Some(_) => None,
                    None => Some(Instant::now()),
                }
            }
            AppsCommand::Reset => apps.reset(),
            AppsCommand::Remove(_) => {}
        }
    }

    /// While an application is dragged, the Dock makes room for it as for its own icons.
    fn offer_to_dock(&mut self, id: String) {
        self.dock.incoming = Some((id, self.dock.incoming.take().and_then(|(_, slot)| slot)));
    }

    /// An application let go over the Dock is kept there, where the Dock made room for it;
    /// one kept already moves there. Returns whether it was over the Dock.
    fn drop_on_dock(&mut self, id: String, pos: Point<f64, Logical>) -> bool {
        let slot = self.dock.incoming.take().and_then(|(_, slot)| slot);
        if !self.dock_covers(pos) {
            return false;
        }
        self.config.dock.retain(|kept| !kept.eq_ignore_ascii_case(&id));
        let at = slot.unwrap_or(self.config.dock.len()).min(self.config.dock.len());
        self.config.dock.insert(at, id);
        config::save_dock(&self.config.dock);
        true
    }

    /// The pointer moved: a press far enough becomes a drag, and a dragged icon is aimed
    /// where the pointer is.
    pub fn apps_motion(&mut self, pos: Point<f64, Logical>) {
        if self.apps_style().is_some_and(AppsView::is_list) {
            return self.list_motion(pos);
        }
        let pos = self.apps_within(pos);
        let Some(apps) = self.overview.as_mut().and_then(|overview| overview.apps.as_mut()) else {
            return;
        };
        let Some(layout) = apps.layout else {
            return;
        };
        if let Some((pressed, start)) = apps.press {
            if (pos.x - start.x).hypot(pos.y - start.y) > DRAG_THRESHOLD {
                let held = match pressed {
                    // Dragging rearranges the whole grid only; among matches it starts.
                    Pressed::Cell(index) => match apps.cells().get(index) {
                        Some(Cell::Entry(entry)) => Some((*entry, Source::Grid)),
                        _ => None,
                    },
                    Pressed::FolderCell(index) => apps.open.as_ref().and_then(|open| {
                        let app = *apps.folders[open.folder].apps.get(index)?;
                        Some((Entry::App(app), Source::Folder(open.folder)))
                    }),
                    // The long page's are handled by its own motion.
                    Pressed::App(_) => None,
                };
                if let Some((entry, from)) = held {
                    apps.gap = match from {
                        Source::Grid => apps.entries.iter().position(|other| *other == entry),
                        Source::Folder(_) => None,
                    };
                    // It comes to the pointer from where its icon was.
                    let was = match pressed {
                        Pressed::Cell(index) => Some(apps.icon_middle(&layout, index)),
                        Pressed::FolderCell(index) => apps.folder_layout(&layout).map(|place| {
                            let icon = icon_rect(place.grid, place.pitch, place.columns, index % place.per_page()).to_f64();
                            icon.loc + Point::from((icon.size.w / 2.0, icon.size.h / 2.0))
                        }),
                        Pressed::App(_) => None,
                    };
                    apps.held = Some(Held::new(entry, from, was.unwrap_or(pos)));
                }
                apps.press = None;
            }
        }
        let Some(held) = &apps.held else {
            return;
        };
        let (entry, from) = (held.entry, held.from);
        if let Entry::App(app) = entry {
            let id = apps.apps[app].id.clone();
            self.offer_to_dock(id);
        }
        let Some(apps) = self.overview.as_mut().and_then(|overview| overview.apps.as_mut()) else {
            return;
        };
        // Inside the open folder, it moves among the folder's; out of it, the folder closes
        // and it goes back to the grid.
        if let Some(place) = apps.folder_layout(&layout) {
            if place.panel.to_f64().contains(pos) && matches!(from, Source::Folder(_)) {
                let (count, page) = (apps.open.as_ref())
                    .map_or((0, 0), |open| (apps.folders[open.folder].apps.len(), open.page));
                apps.target = place.cell_at(page, pos).map_or(Target::Nowhere, |cell| {
                    Target::InFolder(cell.min(count.saturating_sub(1)))
                });
                return;
            }
            apps.close_folder();
        }
        if !apps.query.is_empty() {
            apps.target = Target::Nowhere;
            return;
        }
        let remaining = apps.remaining().len();
        let Some((cell, distance)) = layout.cell_at(pos) else {
            apps.target = Target::Nowhere;
            return;
        };
        let shown = apps.page * layout.per_page() + cell;
        // Past the room kept, the places shown are one further than among the entries.
        let at = match apps.gap {
            Some(gap) if shown > gap => shown - 1,
            _ => shown,
        };
        apps.target =
            if apps.gap != Some(shown) && distance < ONTO && at < remaining && matches!(entry, Entry::App(_))
            {
                // The room stays where it was, so nothing moves under the pointer.
                Target::Onto(at)
            } else {
                let at = at.min(remaining);
                apps.gap = Some(at);
                Target::Between(at)
            };
    }

    /// A button came up: a press let go where it went down starts the application or
    /// opens the folder; a dragged one goes where it is aimed, or starts on a desktop it
    /// was dropped on, or is kept in the Dock.
    pub fn apps_release(&mut self, pos: Point<f64, Logical>) {
        if self.apps_style().is_some_and(AppsView::is_list) {
            return self.list_release(pos);
        }
        let (on_screen, pos) = (pos, self.apps_within(pos));
        let Some(apps) = self.overview.as_mut().and_then(|overview| overview.apps.as_mut()) else {
            return;
        };
        if let Some((pressed, _)) = apps.press.take() {
            let editing = apps.editing.is_some();
            match pressed {
                Pressed::Cell(index) => {
                    let here = apps.layout.and_then(|layout| {
                        layout
                            .cell_at(pos)
                            .map(|(cell, _)| apps.page * layout.per_page() + cell)
                    });
                    match apps.cells().get(index).copied().filter(|_| here == Some(index)) {
                        Some(Cell::Entry(Entry::App(_))) if editing => {}
                        Some(Cell::Entry(Entry::App(app))) => self.start_grid_app(app, None),
                        Some(Cell::Entry(Entry::Folder(folder))) => {
                            apps.open = Some(OpenFolder::new(folder));
                        }
                        _ => {}
                    }
                }
                Pressed::FolderCell(index) => {
                    let app = apps
                        .open
                        .as_ref()
                        .and_then(|open| apps.folders[open.folder].apps.get(index).copied());
                    if let Some(app) = app.filter(|_| !editing) {
                        self.start_grid_app(app, None);
                    }
                }
                Pressed::App(app) => self.start_grid_app(app, None),
            }
            return;
        }
        let Some(held) = apps.held.take() else {
            return;
        };
        apps.edge = None;
        apps.gap = None;
        if let Entry::App(app) = held.entry {
            let id = apps.apps[app].id.clone();
            if self.drop_on_dock(id, on_screen) {
                return;
            }
            match self.overview_bar_action(on_screen) {
                Some(BarAction::Switch(desktop) | BarAction::Rename(desktop)) => return self.start_grid_app(app, Some(desktop)),
                Some(BarAction::Add) => {
                    let desktop = self.workspaces.count();
                    self.add_workspace();
                    return self.start_grid_app(app, Some(desktop));
                }
                None => {}
            }
        }
        let Some(apps) = self.overview.as_mut().and_then(|overview| overview.apps.as_mut()) else {
            return;
        };
        let (entry, let_go) = (held.entry, held.at);
        apps.drop_held(&held);
        apps.target = Target::Nowhere;
        apps.gap = None;
        apps.land(entry, let_go);
    }

    /// Starts an application of the grid, on `desktop` if one is given, and leaves.
    fn start_grid_app(&mut self, index: usize, desktop: Option<usize>) {
        let Some(apps) = self.overview.as_ref().and_then(|overview| overview.apps.as_ref()) else {
            return;
        };
        let Some(app) = apps.apps.get(index) else {
            return;
        };
        let id = app.id.clone();
        if let Some(apps) = self.overview.as_mut().and_then(|overview| overview.apps.as_mut()) {
            apps.recent.retain(|recent| *recent != id);
            apps.recent.insert(0, id.clone());
            apps.recent.truncate(list::RECENT);
            apps.save();
        }
        if let Some(desktop) = desktop {
            self.switch_workspace(desktop);
        }
        crate::config::launch(&format!("{id}.desktop"), Vec::new());
        self.dock_launching(&id);
        // From an open folder, the folder shuts first, and the view leaves after it.
        let apps = self.overview.as_mut().and_then(|overview| overview.apps.as_mut());
        match apps.filter(|apps| apps.open.is_some() && self.config.animations) {
            Some(apps) => {
                apps.close_folder();
                apps.leaving = true;
            }
            None => self.close_overview(None),
        }
    }

    /// How many times its size the overlay named `id` is drawn, about its middle: the
    /// applications on their way in or out, which come in from a little larger and leave
    /// the same way.
    pub fn apps_zoom_of(&self, id: &Id) -> Option<f64> {
        let overview = self.overview.as_ref()?;
        let apps = overview.apps.as_ref()?;
        // All of the view but its backdrop is as large as the view is shown; the search
        // field and the input method's candidates half as much larger.
        if !apps.ids.contains(id) || &apps.ids[3] == id {
            return None;
        }
        let whole = apps.layout.map_or(1.0, |layout| layout.zoom);
        let whole = if &apps.ids[2] == id || &apps.ids[6] == id { field_zoom(whole) } else { whole };
        let arriving = if &apps.ids[1] == id && self.config.animations {
            crate::motion::apps_zoom(apps.opened, overview.leaving())
        } else {
            1.0
        };
        Some(whole * arriving).filter(|zoom| (zoom - 1.0).abs() > ZOOM_AT_REST)
    }

    /// How many times its size the view is shown, or will be when it is: its sprites are
    /// drawn for that before it is.
    fn apps_zoom(&self) -> f64 {
        let style = self.apps_style().unwrap_or(self.config.apps_view);
        self.layout_of(style).map_or(1.0, |layout| layout.zoom)
    }

    /// Where a point of the screen is in the view, before it is enlarged.
    fn apps_within(&self, on_screen: Point<f64, Logical>) -> Point<f64, Logical> {
        let layout = self.overview.as_ref().and_then(|overview| overview.apps.as_ref()?.layout);
        layout.map_or(on_screen, |layout| layout.within(on_screen))
    }

    /// A key in the view: typing narrows it down, or names the folder being renamed;
    /// Return starts the first match; the arrows turn the pages; Escape stops renaming,
    /// closes the folder, clears what was typed, or leaves. Returns whether it was taken.
    pub fn apps_key(&mut self, sym: smithay::input::keyboard::Keysym, typed: Option<char>) -> bool {
        use smithay::input::keyboard::Keysym;
        if self.apps_style().is_some_and(AppsView::is_list) {
            return self.list_key(sym, typed);
        }
        let Some(apps) = self.overview.as_mut().and_then(|overview| overview.apps.as_mut()) else {
            return false;
        };
        if let Some(open) = apps.open.as_mut() {
            let folder = open.folder;
            if open.renaming {
                let name = &mut apps.folders[folder].name;
                match (sym, typed) {
                    (Keysym::Return | Keysym::KP_Enter | Keysym::Escape, _) => {
                        open.renaming = false;
                        apps.save();
                    }
                    (Keysym::BackSpace, _) => {
                        name.pop();
                    }
                    (_, Some(character)) if !character.is_control() => name.push(character),
                    _ => return false,
                }
                return true;
            }
            if sym == Keysym::Escape {
                apps.close_folder();
                return true;
            }
            apps.close_folder();
        }
        let pages = apps.layout.map_or(1, |layout| apps.pages(&layout));
        match sym {
            Keysym::Escape if apps.editing.is_some() => apps.editing = None,
            Keysym::Escape if !apps.query.is_empty() => {
                apps.query.clear();
                apps.page = 0;
            }
            Keysym::Escape => self.close_overview(None),
            Keysym::BackSpace => {
                apps.query.pop();
                apps.page = 0;
            }
            Keysym::Return | Keysym::KP_Enter => {
                let cells = apps.cells();
                let first = apps.hovered.unwrap_or(0);
                match cells.get(first) {
                    Some(Cell::Entry(Entry::App(app))) => {
                        let app = *app;
                        self.start_grid_app(app, None);
                    }
                    _ => return false,
                }
            }
            Keysym::Left | Keysym::Page_Up => apps.page = apps.page.saturating_sub(1),
            Keysym::Right | Keysym::Page_Down => apps.page = (apps.page + 1).min(pages - 1),
            _ => match typed {
                Some(character) if !character.is_control() => {
                    apps.query.push(character);
                    apps.page = 0;
                }
                _ => return false,
            },
        }
        true
    }

    /// The wheel turns the pages. Returns whether it was taken.
    pub fn apps_scroll(&mut self, amount: f64) -> bool {
        if self.apps_style().is_some_and(AppsView::is_list) {
            return self.list_scroll(amount);
        }
        let Some(apps) = self.overview.as_mut().and_then(|overview| overview.apps.as_mut()) else {
            return false;
        };
        apps.scrolled += amount;
        if apps.scrolled.abs() >= PAGE_SCROLL {
            let on = apps.scrolled > 0.0;
            apps.scrolled = 0.0;
            // The open folder's pages, which it keeps within what it holds, or the grid's.
            if let Some(open) = apps.open.as_mut() {
                open.page = if on { open.page + 1 } else { open.page.saturating_sub(1) };
                return true;
            }
            let pages = apps.layout.map_or(1, |layout| apps.pages(&layout));
            apps.page = if on { (apps.page + 1).min(pages - 1) } else { apps.page.saturating_sub(1) };
        }
        true
    }
}

/// The search field, the design language's, with what was typed and what is being
/// composed, which is underlined, and the caret after them; or what the field is for. The
/// overview is dark, and so is its field.
fn draw_search(query: &str, preedit: &str, size: Size<i32, Logical>) -> Option<Picture> {
    let surface = text::canvas(size.w, size.h).ok()?;
    {
        let cr = Context::new(&surface).ok()?;
        let colors = colors(true);
        // On glass, as all that floats over the desktop is.
        paint_pane(&cr, f64::from(size.w), f64::from(size.h), f64::from(SEARCH_RADIUS), true, Tier::Menu);
        cr.set_source_rgb(colors.ink_3.0, colors.ink_3.1, colors.ink_3.2);
        cr.set_line_width(1.6);
        let (cx, cy) = (22.0, f64::from(size.h) / 2.0 - 1.0);
        cr.arc(cx, cy, 6.0, 0.0, std::f64::consts::TAU);
        cr.stroke().ok()?;
        cr.move_to(cx + 4.5, cy + 4.5);
        cr.line_to(cx + 9.0, cy + 9.0);
        cr.stroke().ok()?;
        let empty = query.is_empty() && preedit.is_empty();
        let (text, color) = if empty {
            ("搜尋應用程式".to_string(), colors.ink_3)
        } else {
            (format!("{query}{preedit}"), colors.ink)
        };
        let line = text_layout(&cr, &text, 11.0);
        let (width, height) = line.pixel_size();
        let top = f64::from(size.h - height) / 2.0;
        cr.set_source_rgb(color.0, color.1, color.2);
        cr.move_to(40.0, top);
        pangocairo::functions::show_layout(&cr, &line);
        if !preedit.is_empty() {
            let start = f64::from(text_layout(&cr, query, 11.0).pixel_size().0);
            cr.rectangle(
                40.0 + start,
                top + f64::from(height),
                f64::from(width) - start,
                1.0,
            );
            cr.fill().ok()?;
        }
        if !empty {
            cr.rectangle(41.0 + f64::from(width), f64::from(size.h) / 2.0 - 9.0, 1.5, 18.0);
            cr.fill().ok()?;
        }
    }
    text::picture(surface)
}

/// The lit one is set in from the edge as a menu's rows are, so the row is as round as a menu.
const CANDIDATES_RADIUS: i32 = crate::radius::MENU;

/// The input method's candidates in a row, each after the number that picks it, the lit
/// one on solid ink; then its note, such as the page.
pub(crate) fn draw_candidates((candidates, lit, note): &crate::ime::Candidates) -> Option<Picture> {
    const PAD: f64 = crate::radius::MENU_GAP as f64;
    const HEIGHT: i32 = 36;
    let measure = ImageSurface::create(Format::ARgb32, 1, 1).ok()?;
    let labels: Vec<String> = candidates
        .iter()
        .enumerate()
        .map(|(index, text)| format!("{} {text}", (index + 1) % 10))
        .collect();
    let widths: Vec<f64> = {
        let cr = Context::new(&measure).ok()?;
        labels
            .iter()
            .map(|label| f64::from(text_layout(&cr, label, 11.0).pixel_size().0) + 20.0)
            .chain(std::iter::once(if note.is_empty() {
                0.0
            } else {
                f64::from(text_layout(&cr, note, 9.5).pixel_size().0) + 20.0
            }))
            .collect()
    };
    let width = (widths.iter().sum::<f64>() + PAD * 2.0).ceil() as i32;
    let surface = text::canvas(width, HEIGHT).ok()?;
    {
        let cr = Context::new(&surface).ok()?;
        paint_pane(
            &cr,
            f64::from(width),
            f64::from(HEIGHT),
            f64::from(CANDIDATES_RADIUS),
            true,
            Tier::Menu,
        );
        let mut x = PAD;
        for (index, label) in labels.iter().enumerate() {
            let cell = widths[index];
            let on = *lit == Some(index);
            if on {
                text::rounded_rectangle(&cr, x, PAD, cell, f64::from(HEIGHT) - PAD * 2.0, f64::from(crate::radius::INNER));
                cr.set_source_rgba(0.945, 0.937, 0.918, 1.0);
                cr.fill().ok()?;
            }
            let line = text_layout(&cr, label, 11.0);
            let (_, height) = line.pixel_size();
            if on {
                cr.set_source_rgba(0.09, 0.09, 0.1, 1.0);
            } else {
                cr.set_source_rgba(1.0, 1.0, 1.0, 1.0);
            }
            cr.move_to(x + 10.0, f64::from(HEIGHT - height) / 2.0);
            pangocairo::functions::show_layout(&cr, &line);
            x += cell;
        }
        if !note.is_empty() {
            let line = text_layout(&cr, note, 9.5);
            let (_, height) = line.pixel_size();
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.6);
            cr.move_to(x + 10.0, f64::from(HEIGHT - height) / 2.0);
            pangocairo::functions::show_layout(&cr, &line);
        }
    }
    text::picture(surface)
}

/// A folder's square: translucent, its first applications in three rows of three.
fn paint_folder(cr: &Context, x: f64, y: f64, size: f64, minis: &[Option<ImageSurface>]) {
    text::rounded_rectangle(cr, x, y, size, size, size * 0.24);
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.2);
    let _ = cr.fill_preserve();
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.3);
    cr.set_line_width(1.0);
    let _ = cr.stroke();
    let inset = 7.0;
    let step = (size - inset * 2.0) / 3.0;
    for (index, mini) in minis.iter().enumerate().take(9) {
        let Some(mini) = mini else {
            continue;
        };
        let (row, column) = ((index / 3) as f64, (index % 3) as f64);
        let _ = cr.save();
        cr.translate(x + inset + column * step + 1.0, y + inset + row * step + 1.0);
        crate::stacks::paint_fitted(cr, mini, step - 2.0, 1.0);
        let _ = cr.restore();
    }
}

/// An application's icon or a folder's square at the top of a place `width` wide, its name
/// under it; the icon `lift` times its size about its middle.
fn paint_tile_in(
    cr: &Context,
    x: f64,
    y: f64,
    tile: &Tile,
    width: i32,
    icon_size: i32,
    lift: f64,
) -> Option<()> {
    let size = f64::from(icon_size) * lift;
    let grown = (size - f64::from(icon_size)) / 2.0;
    let left = x + f64::from(width - icon_size) / 2.0 - grown;
    let top = y + 12.0 - grown;
    match &tile.icon {
        Some(icon) => {
            cr.save().ok()?;
            cr.translate(left, top);
            crate::stacks::paint_fitted(cr, icon, size, 1.0);
            cr.restore().ok()?;
        }
        None if !tile.minis.is_empty() => paint_folder(cr, left, top, size, &tile.minis),
        None => {}
    }
    let label = text_layout(cr, &tile.name, if icon_size < ICON { 9.0 } else { 10.0 });
    label.set_width((width - 14) * pango::SCALE);
    label.set_ellipsize(pango::EllipsizeMode::End);
    let (text_width, _) = label.pixel_size();
    cr.set_source_rgb(1.0, 1.0, 1.0);
    cr.move_to(
        x + f64::from(width - text_width.min(width - 14)) / 2.0,
        y + f64::from(icon_size) + 20.0,
    );
    pangocairo::functions::show_layout(cr, &label);
    Some(())
}

/// How many times its size the search field is shown where the view is shown `zoom`
/// times its own: half as much larger, as a field that large would be out of scale.
fn field_zoom(zoom: f64) -> f64 {
    1.0 + (zoom - 1.0) / 2.0
}

/// Enlarges what the view puts on screen about the output's corner. An overlay keeps its
/// size here and is drawn larger about its middle, which is put where it belongs;
/// `candidates` is the one that stays under the search field's corner.
fn zoom_layers(layers: &mut [Layer<'_>], layout: &Layout, candidates: &Id) {
    let (pivot, zoom) = (layout.pivot.to_f64(), layout.zoom);
    if zoom != 1.0 {
        // The search field is in the middle of the room it has, not as much larger as
        // the rest; the candidates stay under its corner.
        let (field, grown) = (layout.search.to_f64(), field_zoom(zoom));
        let field_middle = field.loc + Point::from((field.size.w / 2.0, field.size.h / 2.0));
        let under_field = pivot + (field_middle - pivot).upscale(zoom)
            + Point::from((-field.size.w / 2.0, field.size.h / 2.0)).upscale(grown)
            + Point::from((0.0, 8.0));
        for layer in layers {
            match layer {
                Layer::Sprites(sprites) => {
                    *sprites = std::mem::take(sprites)
                        .into_iter()
                        .map(|sprite| sprite.scaled_about(pivot, zoom))
                        .collect();
                }
                Layer::Overlay(overlay) if std::ptr::eq(overlay.id, candidates) => {
                    // Drawn larger about its middle: its corner is that much further in.
                    let half = overlay.rect.size.to_f64().downscale(2.0);
                    let inset = Point::from((half.w, half.h)).upscale(grown - 1.0);
                    overlay.rect.loc = (under_field + inset).to_i32_round();
                }
                Layer::Overlay(overlay) => {
                    let half = overlay.rect.size.to_f64().downscale(2.0);
                    let middle = overlay.rect.loc.to_f64() + Point::from((half.w, half.h));
                    let shown = pivot + (middle - pivot).upscale(zoom) - Point::from((half.w, half.h));
                    overlay.rect.loc = shown.to_i32_round();
                }
            }
        }
    }
}

/// The dots that tell the pages, the one shown lit, in the middle of the grid's width.
fn draw_dots(width: i32, pages: usize, lit: usize) -> Option<Picture> {
    let surface = text::canvas(width, DOTS).ok()?;
    if pages > 1 {
        let cr = Context::new(&surface).ok()?;
        let first = f64::from(width) / 2.0 - f64::from(pages as i32 - 1) * 9.0;
        for page in 0..pages {
            cr.arc(first + page as f64 * 18.0, 20.0, 3.5, 0.0, std::f64::consts::TAU);
            cr.set_source_rgba(1.0, 1.0, 1.0, if page == lit { 1.0 } else { 0.35 });
            cr.fill().ok()?;
        }
    }
    text::picture(surface)
}

/// The open folder's pane: its name, in a field while it is changed. Its applications are
/// sprites over it.
fn draw_folder((size, name, renaming, title_x, notch, (pages, lit)): &FolderDrawn) -> Option<Picture> {
    let (width, top) = (f64::from(size.w), f64::from(FOLDER_NOTCH));
    let bottom = top + f64::from(size.h);
    let surface = text::canvas(size.w, size.h + FOLDER_NOTCH).ok()?;
    {
        let cr = Context::new(&surface).ok()?;
        // Its top edge, up to a point at its icon.
        let edge = || {
            cr.move_to(0.0, top);
            if let Some(notch) = notch.map(f64::from) {
                cr.line_to(notch - top, top);
                cr.line_to(notch, 0.0);
                cr.line_to(notch + top, top);
            }
            cr.line_to(width, top);
        };
        edge();
        cr.line_to(width, bottom);
        cr.line_to(0.0, bottom);
        cr.close_path();
        cr.clip_preserve();
        // Let into the pages: darker than they are, and darker yet under its top edge, in one
        // smooth fall rather than steps that show as bands. Its bottom edge is drawn apart.
        cr.set_source_rgba(0.0, 0.0, 0.0, 0.34);
        cr.fill().ok()?;
        let shade = LinearGradient::new(0.0, top, 0.0, top + f64::from(FOLDER_SHADE));
        shade.add_color_stop_rgba(0.0, 0.0, 0.0, 0.0, FOLDER_SHADE_ALPHA);
        shade.add_color_stop_rgba(1.0, 0.0, 0.0, 0.0, 0.0);
        cr.set_source(&shade).ok()?;
        cr.rectangle(0.0, top, width, f64::from(FOLDER_SHADE));
        cr.fill().ok()?;
        cr.set_line_width(2.0);
        cr.set_source_rgba(0.0, 0.0, 0.0, 0.4);
        edge();
        cr.stroke().ok()?;

        let title = text_layout(&cr, name, 14.0);
        title.set_font_description(Some(&text::font("Bold 14")));
        let (width, height) = title.pixel_size();
        let (x, y) = (f64::from(*title_x), top + f64::from(FOLDER_PADDING + FOLDER_TITLE - height) / 2.0);
        if *renaming {
            // The design language's field around the name, dark as the overview is.
            let colors = colors(true);
            let field = f64::from(FIELD_HEIGHT);
            let top = y + f64::from(height) / 2.0 - field / 2.0;
            draw_field(&cr, (x - 12.0, top, f64::from(width) + 24.0, field), &colors);
            cr.set_source_rgb(colors.ink.0, colors.ink.1, colors.ink.2);
            cr.rectangle(x + f64::from(width) + 2.0, y, 1.5, f64::from(height));
            cr.fill().ok()?;
        }
        cr.set_source_rgb(1.0, 1.0, 1.0);
        cr.move_to(x, y);
        pangocairo::functions::show_layout(&cr, &title);
        // Its pages' dots, as the grid's are, on its name's line at the other side.
        if *pages > 1 {
            let last = f64::from(size.w - *title_x) - 3.5;
            for page in 0..*pages {
                let x = last - (*pages - 1 - page) as f64 * 18.0;
                cr.arc(x, top + f64::from(FOLDER_PADDING) + 12.0, 3.5, 0.0, std::f64::consts::TAU);
                cr.set_source_rgba(1.0, 1.0, 1.0, if page == *lit { 1.0 } else { 0.35 });
                cr.fill().ok()?;
            }
        }
    }
    text::picture(surface)
}

/// An open folder's bottom edge: the strip darkening down to it, and a line of light along it.
fn draw_folder_bottom(width: i32) -> Option<Picture> {
    let surface = text::canvas(width, FOLDER_SHADE).ok()?;
    {
        let cr = Context::new(&surface).ok()?;
        let (width, height) = (f64::from(width), f64::from(FOLDER_SHADE));
        let shade = LinearGradient::new(0.0, 0.0, 0.0, height);
        shade.add_color_stop_rgba(0.0, 0.0, 0.0, 0.0, 0.0);
        shade.add_color_stop_rgba(1.0, 0.0, 0.0, 0.0, FOLDER_SHADE_ALPHA);
        cr.set_source(&shade).ok()?;
        cr.paint().ok()?;
        cr.set_source_rgba(1.0, 1.0, 1.0, 0.18);
        cr.rectangle(0.0, height - 1.0, width, 1.0);
        cr.fill().ok()?;
    }
    text::picture(surface)
}

/// The dragged entry's icon, a little bigger, as it follows the pointer.
fn draw_held(tile: &Tile) -> Option<Picture> {
    let surface = text::canvas(HELD_SIZE, HELD_SIZE).ok()?;
    {
        let cr = Context::new(&surface).ok()?;
        match &tile.icon {
            Some(icon) => crate::stacks::paint_fitted(&cr, icon, f64::from(HELD_SIZE), 0.92),
            None => paint_folder(&cr, 0.0, 0.0, f64::from(HELD_SIZE), &tile.minis),
        }
    }
    text::picture(surface)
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
