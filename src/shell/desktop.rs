//! The files on the desktop, as on the Mac: what is in the Desktop folder, in columns from
//! the top right corner down. A click chooses one, Shift or Ctrl adds to the choice, and
//! dragging over the desktop draws a box choosing what it touches; a double click opens.
//! What is chosen can be dragged into a folder, onto the Dock or into a window, renamed in
//! place, and opened, put in the Trash or shown in the file manager from the keyboard or
//! the menus a right click opens.

use std::{
    collections::HashSet,
    io::{Read, Write},
    os::fd::{FromRawFd, OwnedFd},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use cairo::ImageSurface;
use gio::prelude::*;
use smithay::{
    backend::renderer::{
        element::{memory::MemoryRenderBufferRenderElement, texture::TextureRenderElement, Id, Kind},
        gles::{GlesRenderer, GlesTexture},
        ErasedContextId, Renderer,
    },
    input::{
        dnd::{DnDGrab, DndAction, Source, SourceMetadata},
        keyboard::Keysym,
        keyboard::ModifiersState,
        pointer::{Focus, GrabStartData},
    },
    utils::{IsAlive, Logical, Physical, Point, Rectangle, Serial, Size, Transform},
    wayland::selection::{
        data_device::{
            current_data_device_selection_userdata, request_data_device_client_selection,
            set_data_device_selection, SelectionRequestError,
        },
        SelectionTarget,
    },
};

use crate::{
    appgrid::draw_candidates,
    config::{self, Sort},
    dock::{ask_file_manager, drop_into, move_into, open_path, reveal_path, uri_paths},
    ime::Candidates,
    menubar::{self, Command, Entry, MENU_BAR_HEIGHT},
    render::{SceneElement, BAND_EDGE_ALPHA, BAND_FILL_ALPHA, OUTLINE_COLOR},
    stacks::{self, Item},
    state::Nekoland,
    text::{self, Picture},
};

mod pointer;
mod keys;
mod draw;

pub(crate) use keys::*;
pub(crate) use draw::*;

const CELL_WIDTH: i32 = 96;
const CELL_HEIGHT: i32 = 100;
const ICON: i32 = 56;
const ICON_TOP: i32 = 6;
const LABEL_TOP: i32 = ICON_TOP + ICON + 6;
const LABEL_POINTS: f64 = 9.5;
/// From the screen's right edge and from under the menu bar.
const MARGIN: i32 = 12;
/// Two clicks on an item this close together open it.
const DOUBLE_CLICK: Duration = Duration::from_millis(400);
/// How far a press moves before it drags.
const DRAG_DISTANCE: f64 = 4.0;
/// Room under the last row for a name being typed that runs longer than two lines.
const RENAME_ROOM: i32 = 48;
/// The name a new folder is given, numbered after the first.
const NEW_FOLDER: &str = "未命名檔案夾";
const URI_LIST: &str = "text/uri-list";
/// How wide the badge counting what is dragged is; the picture leaves half of it above
/// the icon.
const DRAG_BADGE: f64 = 22.0;
/// How long, in seconds, what nothing took takes to go back.
const FLY_BACK_TIME: f64 = 0.3;
/// How long, in seconds, what a folder, the Trash or an application took takes to shrink
/// into it.
const SINK_TIME: f64 = 0.2;
/// What a program's drag offers when what it drags comes off where nothing takes it, as
/// a bookmark dragged out of Files' sidebar: let go there, its icon goes, not back.
const VANISHES: &str = "application/x-nekoland-vanishes";
/// Where the items were put, beside the configuration.
const PLACES: &str = "desktop-places.toml";
/// Quick Look's panel: its title strip, corners, the icon of what it has no picture of,
/// and how much of a text file it shows.
const LOOK_TITLE: i32 = 36;
const LOOK_RADIUS: f64 = crate::radius::WINDOW as f64;
const LOOK_ICON: i32 = 128;
const LOOK_TEXT_BYTES: u64 = 32 << 10;
const LOOK_TEXT_LINES: usize = 60;
/// How GNOME's file manager copies and cuts files: `copy` or `cut`, then a URI a line.
const COPIED_FILES: &str = "x-special/gnome-copied-files";
const PLAIN_TEXT: &str = "text/plain;charset=utf-8";
// evdev's BTN_LEFT
const BUTTON_LEFT: u32 = 0x110;

#[derive(Clone, Debug, PartialEq)]
pub enum DesktopCommand {
    Open(Vec<PathBuf>),
    /// With the application of this desktop entry.
    OpenWith(String, Vec<PathBuf>),
    Reveal(PathBuf),
    Trash(Vec<PathBuf>),
    Info(Vec<PathBuf>),
    Rename(PathBuf),
    /// Onto the clipboard, for pasting here or in the file manager.
    Copy(Vec<PathBuf>),
    /// What is on the clipboard, into the Desktop folder.
    Paste,
    /// A copy beside each one.
    Duplicate(Vec<PathBuf>),
    SelectAll,
    /// Shows the last item chosen in a panel, or puts the panel away.
    QuickLook,
    NewFolder,
    Sort(Sort),
    /// Items stay where they are dragged, starting from where they are now.
    KeepPlaces,
    Wallpaper,
}

#[derive(Default)]
pub struct Desktop {
    /// The items, as last read, and where each is.
    items: Vec<(Item, Rectangle<i32, Logical>)>,
    selected: Vec<PathBuf>,
    last_click: Option<(PathBuf, Instant)>,
    /// The items drawn, at the place of the first column's top, and what that picture
    /// showed, to know when to draw them again.
    picture: Option<(Picture, Point<i32, Logical>)>,
    drawn: Option<Drawn>,
    /// What the last refresh saw, so that a frame where none of it changed and no picture is
    /// being read does nothing.
    checked: Option<Checked>,
    /// The left button held down on the desktop.
    press: Option<Press>,
    /// The box being dragged out to choose items, and its picture.
    band: Option<(Rectangle<i32, Logical>, Picture)>,
    /// What Nekoland drags, off the desktop or out of a folder in the Dock, for whoever it
    /// is dropped on to ask for.
    dragged: Vec<PathBuf>,
    /// Whether Nekoland drags it now.
    dragging: bool,
    /// The icon following the pointer while dragging, and where it is from the pointer.
    drag_picture: Option<(Dragged, Point<i32, Logical>)>,
    /// The folder on the desktop what is dragged would go into, marked as chosen.
    drop_target: Option<PathBuf>,
    pointer: Point<f64, Logical>,
    pub renaming: Option<Rename>,
    pub candidates: Option<Candidates>,
    candidates_picture: Option<(Candidates, Picture)>,
    /// Whether the last item chosen is shown in Quick Look, and its panel as drawn for
    /// that item, theme and output.
    looking: bool,
    quick_look: Option<(Looked, Picture)>,
    /// A press on the Quick Look panel, which drags out what it shows once the pointer goes
    /// far enough: where, and its serial.
    look_press: Option<(Point<f64, Logical>, Serial)>,
    /// A picture being read for Quick Look away from the compositor's thread, which a
    /// camera's largest photos would hold up for half a second.
    reading: Option<(Looked, stacks::Reading)>,
    /// Whether Quick Look's panel was drawn while its kind's icon was still being decoded,
    /// and is to be drawn again.
    look_waiting: bool,
    /// Each item's icon as drawn, and the pictures being read for them on a thread, which
    /// would otherwise be read again at every click, holding the screen.
    icons: Vec<(Item, ImageSurface)>,
    icon_reads: Vec<(Item, stacks::Reading)>,
    /// Where the items were put, read once the desktop keeps them there.
    places: Option<Places>,
    /// Where the pointer was when the drag started, when it was off the desktop.
    drag_from: Option<Point<f64, Logical>>,
    /// Where the pointer was when Nekoland's drag started, for its icon to go back to.
    drag_start: Point<f64, Logical>,
    /// The icon of what nothing took, going back where it was taken from, and since when.
    flying_back: Option<(Dragged, Point<f64, Logical>, Point<f64, Logical>, Instant)>,
    /// The icon of what something on the desktop or the Dock took, shrinking into it at
    /// the pointer: the picture, the pointer, the picture's offset from it, and since when.
    sinking: Option<(Dragged, Point<f64, Logical>, Point<i32, Logical>, Instant)>,
    /// Whether the program's drag going on offers `VANISHES`.
    vanishes: bool,
}

/// What is shown of something dragged: drawn by Nekoland, or a program's drag icon as the
/// compositor last drew it, in a texture of each renderer, which outlasts the icon.
#[derive(Clone)]
pub enum Dragged {
    Drawn(Picture),
    Program {
        textures: Vec<(ErasedContextId, GlesTexture)>,
        size: Size<i32, Logical>,
        scale: i32,
    },
}

impl Dragged {
    fn size(&self) -> Size<i32, Logical> {
        match self {
            Dragged::Drawn(picture) => picture.size,
            Dragged::Program { size, .. } => *size,
        }
    }

    fn element(
        &self,
        renderer: &mut GlesRenderer,
        at: Point<f64, Physical>,
        alpha: f32,
        size: Size<i32, Logical>,
    ) -> Option<SceneElement> {
        match self {
            Dragged::Drawn(picture) => MemoryRenderBufferRenderElement::from_buffer(
                renderer,
                at,
                &picture.buffer,
                Some(alpha),
                None,
                Some(size),
                Kind::Unspecified,
            )
            .ok()
            .map(SceneElement::Picture),
            Dragged::Program { textures, scale, .. } => {
                let context = renderer.context_id();
                let (_, texture) = textures.iter().find(|(id, _)| *id == context.clone().erased())?;
                Some(SceneElement::Texture(TextureRenderElement::from_static_texture(
                    Id::new(),
                    context,
                    at,
                    texture.clone(),
                    *scale,
                    Transform::Normal,
                    Some(alpha),
                    None,
                    Some(size),
                    None,
                    Kind::Unspecified,
                )))
            }
        }
    }
}

type Looked = (PathBuf, bool, Size<i32, Logical>);

/// The folder's change and order, whether it and free places are shown, the choice, the
/// folder dropped on, the name typed and its candidates, Quick Look, the theme and the size.
type Checked = (
    i64,
    Sort,
    bool,
    bool,
    Vec<PathBuf>,
    Option<PathBuf>,
    Option<Rename>,
    Option<Candidates>,
    bool,
    bool,
    Size<i32, Logical>,
);

/// The cell each item was put in, by name, as column from the right and row from the top.
type Places = std::collections::BTreeMap<String, [i32; 2]>;

type Drawn = (
    Vec<Item>,
    Vec<PathBuf>,
    Option<Rename>,
    Size<i32, Logical>,
    Option<Places>,
);

struct Press {
    from: Point<f64, Logical>,
    item: Option<PathBuf>,
    serial: Serial,
    /// What was chosen before, which a box drawn with Shift or Ctrl adds to.
    kept: Vec<PathBuf>,
}

/// An item's name being typed in place.
#[derive(Clone, Debug, PartialEq)]
pub struct Rename {
    path: PathBuf,
    text: String,
    /// Where typing goes, in bytes.
    caret: usize,
    /// The end of the part chosen from the start, which typing replaces: at first, the
    /// name without its extension, as the Mac does.
    chosen: Option<usize>,
    pub preedit: String,
    pub ime_focused: bool,
}

impl Rename {
    fn insert(&mut self, typed: &str) {
        self.take_chosen();
        self.text.insert_str(self.caret, typed);
        self.caret += typed.len();
    }

    /// Removes what is chosen; returns whether there was something.
    fn take_chosen(&mut self) -> bool {
        let Some(end) = self.chosen.take() else {
            return false;
        };
        self.text.replace_range(..end, "");
        self.caret = 0;
        true
    }

    fn previous(&self) -> usize {
        self.text[..self.caret]
            .char_indices()
            .next_back()
            .map_or(0, |(at, _)| at)
    }

    fn next(&self) -> usize {
        self.text[self.caret..]
            .chars()
            .next()
            .map_or(self.caret, |character| self.caret + character.len_utf8())
    }

    /// A key that edits the name; false for one that does not.
    fn key(&mut self, sym: Keysym) -> bool {
        match sym {
            Keysym::BackSpace => {
                if !self.take_chosen() && self.caret > 0 {
                    let from = self.previous();
                    self.text.replace_range(from..self.caret, "");
                    self.caret = from;
                }
            }
            Keysym::Delete => {
                if !self.take_chosen() {
                    let to = self.next();
                    self.text.replace_range(self.caret..to, "");
                }
            }
            Keysym::Left => {
                self.caret = if self.chosen.take().is_some() {
                    0
                } else {
                    self.previous()
                };
            }
            Keysym::Right => {
                self.caret = match self.chosen.take() {
                    Some(end) => end,
                    None => self.next(),
                };
            }
            Keysym::Home | Keysym::Up => {
                self.chosen = None;
                self.caret = 0;
            }
            Keysym::End | Keysym::Down => {
                self.chosen = None;
                self.caret = self.text.len();
            }
            _ => return false,
        }
        true
    }
}

/// The user's Desktop folder; none when it would be the home folder itself, whose files
/// are not the desktop's.
fn desktop_folder() -> Option<PathBuf> {
    let folder = gio::glib::user_special_dir(gio::glib::UserDirectory::Desktop)?;
    (folder != gio::glib::home_dir()).then_some(folder)
}

/// Where each of `count` items goes on an output of `size`: down from the top right corner,
/// then down the column to the left of it.
fn cells(count: usize, size: Size<i32, Logical>) -> Vec<Rectangle<i32, Logical>> {
    let rows = grid(size)[1];
    (0..count as i32)
        .map(|index| cell_rect([index / rows, index % rows], size))
        .collect()
}

/// How many columns and rows of cells the desktop has room for.
fn grid(size: Size<i32, Logical>) -> [i32; 2] {
    [
        ((size.w - MARGIN * 2) / CELL_WIDTH).max(1),
        ((size.h - MENU_BAR_HEIGHT - MARGIN * 2) / CELL_HEIGHT).max(1),
    ]
}

/// The cell in `column` from the right and `row` from the top.
fn cell_rect([column, row]: [i32; 2], size: Size<i32, Logical>) -> Rectangle<i32, Logical> {
    let x = size.w - MARGIN - (column + 1) * CELL_WIDTH;
    let y = MENU_BAR_HEIGHT + MARGIN + row * CELL_HEIGHT;
    Rectangle::new(Point::from((x, y)), Size::from((CELL_WIDTH, CELL_HEIGHT)))
}

/// The column and row of the cell nearest to a cell's corner at `loc`.
fn cell_of(loc: Point<i32, Logical>, size: Size<i32, Logical>) -> [i32; 2] {
    let column = f64::from(size.w - MARGIN - CELL_WIDTH - loc.x) / f64::from(CELL_WIDTH);
    let row = f64::from(loc.y - MENU_BAR_HEIGHT - MARGIN) / f64::from(CELL_HEIGHT);
    [column.round() as i32, row.round() as i32]
}

/// Where items go when they stay where they were put: each in the cell kept for its name,
/// the rest in the free cells in order, in columns from the top right.
fn placed_cells(items: &[Item], places: &Places, size: Size<i32, Logical>) -> Vec<Rectangle<i32, Logical>> {
    let [columns, rows] = grid(size);
    let mut taken = std::collections::HashSet::new();
    let kept: Vec<Option<[i32; 2]>> = items
        .iter()
        .map(|item| {
            places
                .get(&item.name)
                .copied()
                .filter(|&[column, row]| column < columns && row < rows && taken.insert([column, row]))
        })
        .collect();
    let mut free = (0..)
        .map(|index| [index / rows, index % rows])
        .filter(|cell| !taken.contains(cell));
    kept.into_iter()
        .map(|cell| {
            cell_rect(
                cell.unwrap_or_else(|| free.next().expect("cells never run out")),
                size,
            )
        })
        .collect()
}

fn read_places() -> Places {
    config::config_file(PLACES)
        .and_then(|path| std::fs::read_to_string(path).ok())
        .and_then(|text| {
            toml::from_str(&text)
                .inspect_err(|err| tracing::warn!("{PLACES}: {err}"))
                .ok()
        })
        .unwrap_or_default()
}

fn write_places(places: &Places) {
    let Some(path) = config::config_file(PLACES) else {
        return;
    };
    let written = toml::to_string(places)
        .map_err(std::io::Error::other)
        .and_then(|text| config::write_whole(&path, &text));
    if let Err(err) = written {
        tracing::warn!("{}: {err}", path.display());
    }
}

/// The part of a cell that is drawn on: the icon and the name under it.
fn body(cell: Rectangle<i32, Logical>) -> Rectangle<i32, Logical> {
    Rectangle::new(
        cell.loc + Point::from(((CELL_WIDTH - ICON) / 2 - 4, ICON_TOP)),
        Size::from((ICON + 8, CELL_HEIGHT - ICON_TOP - 8)),
    )
}

/// The box between two points.
fn band(from: Point<f64, Logical>, to: Point<f64, Logical>) -> Rectangle<i32, Logical> {
    let (from, to): (Point<i32, Logical>, Point<i32, Logical>) = (from.to_i32_round(), to.to_i32_round());
    let loc = Point::from((from.x.min(to.x), from.y.min(to.y)));
    Rectangle::new(loc, Size::from(((from.x - to.x).abs(), (from.y - to.y).abs())))
}

/// How far into a name its extension starts, which renaming leaves out of the choice;
/// the whole name for a folder or a name with none.
fn stem_end(name: &str, is_dir: bool) -> usize {
    match name.rfind('.') {
        Some(dot) if !is_dir && dot > 0 => dot,
        _ => name.len(),
    }
}

impl Nekoland {
    /// Reads the Desktop folder again when it has changed and draws its items when they,
    /// the choice among them, a name being typed or the output's size have.
    pub fn refresh_desktop(&mut self) {
        let folder = desktop_folder().filter(|_| self.config.desktop_icons);
        let sort = self.config.desktop_sort;
        let changed = match &folder {
            Some(folder) => self.folder_items(folder, sort).0,
            None => i64::MIN,
        };
        let size = self.output_size();
        let dark = self.menu_bar_dark();
        let free = self.config.desktop_free;
        let desktop = &self.desktop;
        let checked = (
            changed,
            sort,
            folder.is_some(),
            free,
            desktop.selected.clone(),
            desktop.drop_target.clone(),
            desktop.renaming.clone(),
            desktop.candidates.clone(),
            desktop.looking,
            dark,
            size,
        );
        if desktop.icon_reads.is_empty()
            && desktop.reading.is_none()
            && !desktop.look_waiting
            && desktop.checked.as_ref() == Some(&checked)
        {
            return;
        }
        let items = match &folder {
            Some(folder) => self.folder_items(folder, sort).1.to_vec(),
            None => Vec::new(),
        };
        let desktop = &mut self.desktop;
        desktop.checked = Some(checked);
        if free && desktop.places.is_none() {
            desktop.places = Some(read_places());
        }
        // What went away is no longer chosen.
        let paths: HashSet<&PathBuf> = items.iter().map(|item| &item.path).collect();
        desktop.selected.retain(|path| paths.contains(path));
        refresh_icons(desktop, &items);
        let looked = desktop.selected.last().filter(|_| desktop.looking);
        desktop.looking = looked.is_some();
        match looked.and_then(|path| items.iter().find(|item| item.path == *path)) {
            None => desktop.quick_look = None,
            Some(item) => refresh_quick_look(desktop, item, (item.path.clone(), dark, size)),
        }
        if desktop.candidates.as_ref() != desktop.candidates_picture.as_ref().map(|(drawn, _)| drawn) {
            desktop.candidates_picture = desktop
                .candidates
                .as_ref()
                .and_then(|candidates| Some((candidates.clone(), draw_candidates(candidates)?)));
        }
        let marked = desktop
            .selected
            .iter()
            .chain(&desktop.drop_target)
            .cloned()
            .collect();
        let places = desktop.places.clone().filter(|_| free);
        let wanted = (items, marked, desktop.renaming.clone(), size, places);
        if desktop.drawn.as_ref() == Some(&wanted) {
            return;
        }
        let (items, selected, renaming, _, places) = &wanted;
        let places = match places {
            Some(places) => placed_cells(items, places, size),
            None => cells(items.len(), size),
        };
        desktop.items = items.iter().cloned().zip(places.iter().copied()).collect();
        desktop.picture = draw_items(&desktop.items, &desktop.icons, selected, renaming.as_ref());
        desktop.drawn = Some(wanted);
    }

    /// The desktop's items and the box choosing them, over the wallpaper and under every
    /// window, front to back.
    pub fn desktop_elements(
        &self,
        renderer: &mut GlesRenderer,
        output_loc: Point<i32, Logical>,
        scale: f64,
    ) -> Vec<SceneElement> {
        let candidates = self.desktop.candidates_picture.as_ref().and_then(|(_, picture)| {
            let path = &self.desktop.renaming.as_ref()?.path;
            let (_, cell) = self.desktop.items.iter().find(|(item, _)| item.path == *path)?;
            let x =
                (cell.loc.x + CELL_WIDTH / 2 - picture.size.w / 2).min(self.output_size().w - picture.size.w);
            Some((picture, Point::from((x, cell.loc.y + CELL_HEIGHT + RENAME_ROOM))))
        });
        candidates
            .into_iter()
            .chain(
                self.desktop
                    .band
                    .as_ref()
                    .map(|(rect, picture)| (picture, rect.loc)),
            )
            .chain(self.desktop.picture.as_ref().map(|(picture, at)| (picture, *at)))
            .filter_map(|(picture, at)| picture_element(renderer, picture, at - output_loc, scale))
            .collect()
    }

    /// The icon of what is being dragged off the desktop, and the Quick Look panel, over
    /// everything.
    pub fn desktop_front_elements(
        &self,
        renderer: &mut GlesRenderer,
        output_loc: Point<i32, Logical>,
        scale: f64,
    ) -> Vec<SceneElement> {
        let mut elements = Vec::new();
        let mut show = |dragged: &Dragged, at: Point<f64, Logical>, alpha: f64, size: Size<i32, Logical>| {
            let at = (at - output_loc.to_f64()).to_physical(scale);
            elements.extend(dragged.element(renderer, at, alpha as f32, size));
        };
        if let Some((dragged, offset)) = &self.desktop.drag_picture {
            show(dragged, (self.desktop.pointer.to_i32_round() + *offset).to_f64(), 1.0, dragged.size());
        }
        if let Some((dragged, from, to, since)) = &self.desktop.flying_back {
            let t = since.elapsed().as_secs_f64() / FLY_BACK_TIME;
            if t < 1.0 {
                let eased = crate::control::ease_out(t);
                show(dragged, (*from + (*to - *from).upscale(eased)).to_i32_round::<i32>().to_f64(), 1.0, dragged.size());
            }
        }
        let looked = self.desktop.quick_look.as_ref().zip(self.quick_look_area());
        if let Some(((_, picture), area)) = looked {
            elements.extend(picture_element(renderer, picture, area.loc - output_loc, scale));
        }
        if let Some((dragged, pointer, offset, since)) = &self.desktop.sinking {
            let t = since.elapsed().as_secs_f64() / SINK_TIME;
            if t < 1.0 {
                let left = 1.0 - crate::control::ease_out(t);
                let size = dragged.size().to_f64().upscale(left).to_i32_round();
                let at = *pointer + offset.to_f64().upscale(left);
                let at = (at - output_loc.to_f64()).to_physical(scale);
                elements.extend(dragged.element(renderer, at, left as f32, size));
            }
        }
        elements
    }

    /// Where the Quick Look panel is: in the middle of the output.
    fn quick_look_area(&self) -> Option<Rectangle<i32, Logical>> {
        let (_, picture) = self.desktop.quick_look.as_ref()?;
        let output = self.output_area()?;
        let loc = output.loc
            + Point::from((
                (output.size.w - picture.size.w) / 2,
                (output.size.h - picture.size.h) / 2,
            ));
        Some(Rectangle::new(loc, picture.size))
    }

}

/// Writes files copied or dragged off the desktop in the form `mime_type` asks for, on a
/// thread: the program reads it when it gets to its socket.
/// Files dragged off the desktop, as a window that they are dropped on asks for them; only
/// copied, when the second is true.
struct DesktopDrag(Vec<PathBuf>, bool);

impl IsAlive for DesktopDrag {
    fn alive(&self) -> bool {
        true
    }
}

impl Source for DesktopDrag {
    fn metadata(&self) -> Option<SourceMetadata> {
        Some(SourceMetadata {
            mime_types: vec![URI_LIST.to_string()],
            dnd_actions: if self.1 {
                std::iter::once(DndAction::Copy).collect()
            } else {
                [DndAction::Copy, DndAction::Move].into_iter().collect()
            },
        })
    }

    fn choose_action(&self, _action: DndAction) {}

    fn send(&self, mime_type: &str, fd: OwnedFd) {
        send_copied(mime_type, &self.0, fd);
    }

    fn drop_performed(&self) {}

    fn cancel(&self) {}

    fn finished(&self) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn items_fill_columns_from_the_top_right_corner() {
        let size = Size::from((1000, MENU_BAR_HEIGHT + MARGIN * 2 + CELL_HEIGHT * 3));
        let places = cells(4, size);
        let top = MENU_BAR_HEIGHT + MARGIN;
        let right = size.w - MARGIN - CELL_WIDTH;
        assert_eq!(places[0].loc, Point::from((right, top)));
        assert_eq!(places[2].loc, Point::from((right, top + CELL_HEIGHT * 2)));
        // The fourth starts the column to the left.
        assert_eq!(places[3].loc, Point::from((right - CELL_WIDTH, top)));
    }

    #[test]
    fn placed_items_keep_their_cells_and_the_rest_fill_the_free_ones() {
        let size = Size::from((1000, MENU_BAR_HEIGHT + MARGIN * 2 + CELL_HEIGHT * 3));
        let folder = std::env::temp_dir().join(format!("nekoland-places-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        for name in ["a", "b", "c"] {
            std::fs::write(folder.join(name), "").unwrap();
        }
        let items = stacks::read_folder(&folder, Sort::Name);
        std::fs::remove_dir_all(&folder).unwrap();
        // `c` asks for `a`'s cell, which `a` came first to; it goes where `a` would have.
        let places = Places::from([("a".into(), [0, 1]), ("c".into(), [0, 1])]);
        let cells = placed_cells(&items, &places, size);
        assert_eq!(cells[0], cell_rect([0, 1], size));
        assert_eq!(cells[1], cell_rect([0, 0], size));
        assert_eq!(cells[2], cell_rect([0, 2], size));
        assert_eq!(cell_of(cells[2].loc + Point::from((30, -30)), size), [0, 2]);
    }

    #[test]
    fn new_folders_are_numbered_after_the_first() {
        let folder = std::env::temp_dir().join(format!("nekoland-desktop-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        assert_eq!(new_folder_path(&folder), folder.join(NEW_FOLDER));
        std::fs::create_dir(folder.join(NEW_FOLDER)).unwrap();
        assert_eq!(new_folder_path(&folder), folder.join(format!("{NEW_FOLDER} 2")));
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn renaming_replaces_the_name_but_not_its_extension() {
        let text = "筆記.txt".to_string();
        let mut rename = Rename {
            path: PathBuf::from("/tmp/筆記.txt"),
            caret: text.len(),
            chosen: Some(stem_end(&text, false)),
            text,
            preedit: String::new(),
            ime_focused: false,
        };
        rename.insert("日");
        rename.insert("記");
        assert_eq!(rename.text, "日記.txt");
        assert!(rename.key(Keysym::BackSpace));
        assert_eq!(rename.text, "日.txt");
        assert!(rename.key(Keysym::End));
        assert!(rename.key(Keysym::BackSpace));
        assert_eq!(rename.text, "日.tx");
        assert_eq!(stem_end("資料夾.v2", true), "資料夾.v2".len());
        assert_eq!(stem_end(".bashrc", false), ".bashrc".len());
    }
}
