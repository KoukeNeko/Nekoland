//! The hover panel, after FinderHover on the Mac: resting the pointer on a file on the
//! desktop, in a folder opened from the Dock or in a Files or Nautilus window, shows beside
//! it, on glass, what the file is and holds, without opening it. Moving off the file puts
//! the panel away. Holding Alt keeps it where it is, to move into it and copy any value
//! with a click. A note typed in it is kept with the file.

use std::{
    collections::HashMap,
    path::PathBuf,
    sync::mpsc::{self, Receiver, TryRecvError},
    time::{Duration, Instant},
};

use cairo::{Context, Format, ImageSurface};
use gio::prelude::*;
use smithay::{
    backend::renderer::element::Id,
    input::keyboard::Keysym,
    reexports::wayland_server::{protocol::wl_surface::WlSurface, Resource},
    utils::{IsAlive, Logical, Point, Rectangle, Size},
    wayland::selection::{data_device::set_data_device_selection, SelectionTarget},
};

use crate::{
    appgrid::draw_candidates,
    config::HoverStyle,
    fileinfo::{self, Block, Facts, Field, Part, Rgb, Shade, Spec, GREEN, RED},
    glass::Tier,
    ime::Candidates,
    menubar::{self, Overlay, MENU_BAR_HEIGHT},
    nautilus,
    render::OUTLINE_COLOR,
    stacks::{self, Item},
    state::Nekoland,
    text::{self, Picture},
};

mod draw;

use draw::*;

const PADDING: f64 = 12.0;
const RADIUS: i32 = crate::radius::WINDOW;
const ICON: i32 = 36;
/// Room between sections, above and below the line between them.
const GAP: f64 = 8.0;
/// The tighter padding, room and icon of compact mode.
const COMPACT_PADDING: f64 = 8.0;
const COMPACT_GAP: f64 = 4.0;
const COMPACT_ICON: f64 = 28.0;
/// The text size the panel is laid out at; `hover_font_size` scales it.
const FONT_POINTS: f64 = 11.0;
/// From the output's edges.
const EDGE: i32 = 8;
/// A note grows with its lines up to this many, then is cut off.
const NOTE_LINES: i32 = 12;
const PLACEHOLDER: &str = "輸入備註⋯";
/// How long the pointer rests in a Nautilus window before Nautilus is asked what is under it.
const NAUTILUS_REST: Duration = Duration::from_millis(50);
/// What text copied out of the panel is offered as.
const TEXT_TYPES: [&str; 5] = [
    "text/plain;charset=utf-8",
    "text/plain",
    "UTF8_STRING",
    "STRING",
    "TEXT",
];

pub struct Hover {
    /// The file the pointer rests on, and when it last moved.
    resting: Option<(Item, Instant)>,
    /// The file being read on a thread, and where what is read comes back.
    reading: Option<(PathBuf, Receiver<Facts>)>,
    shown: Option<Shown>,
    pointer: Point<f64, Logical>,
    /// Alt is held over a panel: it stays, and its values are copied with a click.
    locked: bool,
    /// The value last copied, marked as copied.
    copied: Option<String>,
    pub candidates: Option<Candidates>,
    candidates_picture: Option<(Candidates, Picture)>,
    id: Id,
    candidates_id: Id,
    /// Since when the pointer has rested in a Nautilus window, not yet asked about.
    nautilus_rest: Option<Instant>,
    /// Which file is at a point in a Nautilus window, asked of a thread, and since when the
    /// pointer has rested there.
    asking: Option<(Point<f64, Logical>, Instant, Receiver<Option<nautilus::Answer>>)>,
    /// The file Nautilus showed under the pointer, the window it is in, and where in that
    /// window its cell is.
    pointed: Option<(smithay::desktop::Window, Rectangle<f64, Logical>, Item)>,
    nautilus: Option<nautilus::Asker>,
    /// What GTK calls each window on the bus, which Nautilus says the folders of.
    gtk_windows: HashMap<WlSurface, String>,
    /// What keeps the notes typed, once one was.
    notes: Option<NoteKeeper>,
}

/// Notes are kept with their files by a thread of their own, in the order typed: on a
/// network folder that takes as long as the network does, and typing does not wait for it.
struct NoteKeeper {
    typed: mpsc::Sender<(PathBuf, String)>,
    /// Each note kept, or not: its file, and whether keeping it failed.
    kept: Receiver<(PathBuf, bool)>,
}

impl NoteKeeper {
    fn start() -> Option<Self> {
        let (typed, notes) = mpsc::channel::<(PathBuf, String)>();
        let (keeping, kept) = mpsc::channel();
        std::thread::Builder::new()
            .name("nekoland-notes".into())
            .spawn(move || keep_notes(&notes, &keeping, fileinfo::save_note, text::redraw_soon))
            .inspect_err(|err| tracing::warn!("notes are not kept: {err}"))
            .ok()?;
        Some(Self { typed, kept })
    }
}

fn keep_notes<E: std::fmt::Display>(
    notes: &Receiver<(PathBuf, String)>,
    keeping: &mpsc::Sender<(PathBuf, bool)>,
    mut save: impl FnMut(&std::path::Path, &str) -> Result<(), E>,
    mut notify: impl FnMut(),
) {
    let mut pending: Option<(PathBuf, String)> = None;
    loop {
        let Some((path, mut note)) = pending.take().or_else(|| notes.recv().ok()) else {
            return;
        };
        // Fast typing on a slow mount stays one write per pause instead of queuing every key.
        while let Ok((next_path, next_note)) = notes.try_recv() {
            if next_path == path {
                note = next_note;
            } else {
                pending = Some((next_path, next_note));
                break;
            }
        }
        let failed = save(&path, &note)
            .inspect_err(|err| tracing::warn!("{}: {err}", path.display()))
            .is_err();
        if keeping.send((path, failed)).is_err() {
            return;
        }
        notify();
    }
}

impl Default for Hover {
    fn default() -> Self {
        Self {
            resting: None,
            reading: None,
            shown: None,
            pointer: Point::default(),
            locked: false,
            copied: None,
            candidates: None,
            candidates_picture: None,
            id: Id::new(),
            candidates_id: Id::new(),
            nautilus_rest: None,
            asking: None,
            pointed: None,
            nautilus: None,
            gtk_windows: HashMap::new(),
            notes: None,
        }
    }
}

struct Shown {
    item: Item,
    facts: Facts,
    /// The kind's icon until the picture the file is, or its thumbnail, is read.
    icon: Option<ImageSurface>,
    /// Whether the kind's icon is still being decoded, and is to be asked for again.
    icon_waiting: bool,
    icon_read: Option<stacks::Reading>,
    /// Where the pointer was when the panel came.
    anchor: Point<i32, Logical>,
    picture: Option<Picture>,
    drawn: Option<Look>,
    /// What a click in the panel reaches, from its top left corner.
    spots: Vec<(Rectangle<f64, Logical>, Spot)>,
    note: Note,
}

#[derive(Clone, Debug, PartialEq)]
enum Spot {
    Copy(String),
    Note,
}

/// The file's note, and its field while it takes keys; a notification's reply field too.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Note {
    pub(crate) text: String,
    /// Where typing goes, in bytes; none while the field does not take keys.
    pub(crate) caret: Option<usize>,
    pub preedit: String,
    pub ime_focused: bool,
    error: Option<String>,
}

/// What the panel was drawn with, to know when to draw it again.
#[derive(Clone, Debug, PartialEq)]
struct Look {
    dark: bool,
    style: HoverStyle,
    hidden: Vec<String>,
    locked: bool,
    /// Which of the values to copy the pointer is on.
    hot: Option<usize>,
    copied: Option<String>,
    note: Note,
    width: i32,
    font_scale: f64,
    compact: bool,
    glass: bool,
    opacity: f64,
}

impl Hover {
    /// A GTK window said what it is called on the bus.
    pub fn set_gtk_window(&mut self, surface: &WlSurface, path: String) {
        self.gtk_windows.retain(|surface, _| surface.alive());
        self.gtk_windows.insert(surface.clone(), path);
    }

    /// Whether a surface is a GTK application's window, which draws a header bar itself.
    pub fn is_gtk_window(&self, surface: &WlSurface) -> bool {
        self.gtk_windows.contains_key(surface)
    }

    /// The note being typed, if one is.
    pub fn note_mut(&mut self) -> Option<&mut Note> {
        self.shown
            .as_mut()
            .map(|shown| &mut shown.note)
            .filter(|note| note.caret.is_some())
    }

    fn hide(&mut self) {
        self.shown = None;
        self.reading = None;
        self.candidates = None;
    }
}

impl Note {
    pub(crate) fn insert(&mut self, typed: &str) {
        let caret = self.caret.unwrap_or(self.text.len());
        self.text.insert_str(caret, typed);
        self.caret = Some(caret + typed.len());
    }

    /// A key that edits the note; false for one that does not.
    pub(crate) fn key(&mut self, sym: Keysym) -> bool {
        let Some(caret) = self.caret else {
            return false;
        };
        let previous = self.text[..caret]
            .char_indices()
            .next_back()
            .map_or(0, |(at, _)| at);
        let next = self.text[caret..]
            .chars()
            .next()
            .map_or(caret, |character| caret + character.len_utf8());
        let line_start = self.text[..caret].rfind('\n').map_or(0, |at| at + 1);
        let line_end = self.text[caret..]
            .find('\n')
            .map_or(self.text.len(), |at| caret + at);
        self.caret = Some(match sym {
            Keysym::BackSpace => {
                self.text.replace_range(previous..caret, "");
                previous
            }
            Keysym::Delete => {
                self.text.replace_range(caret..next, "");
                caret
            }
            Keysym::Left => previous,
            Keysym::Right => next,
            Keysym::Home => line_start,
            Keysym::End => line_end,
            Keysym::Up => 0,
            Keysym::Down => self.text.len(),
            Keysym::Return | Keysym::KP_Enter => {
                self.text.insert(caret, '\n');
                caret + 1
            }
            _ => return false,
        });
        true
    }
}

impl Nekoland {
    /// The file under `pos` the panel may be for: one on the desktop with nothing over it
    /// and nothing going on there, one pointed at in a folder opened from the Dock, or the
    /// one Nautilus showed there.
    fn hover_target(&self, pos: Point<f64, Logical>) -> Option<Item> {
        if self.hover_blocked() {
            return None;
        }
        self.stack_hovered_item()
            .or_else(|| self.desktop_resting_item(pos))
            .or_else(|| {
                // The cell is in its window: one that moved took it along, and one that is
                // gone or covered there has no file under the pointer, which need not move.
                let (window, cell, item) = self.hover.pointed.as_ref()?;
                let (under, _) = self.space.element_under(pos)?;
                let local = pos - self.space.element_location(window)?.to_f64();
                (under == window && cell.contains(local)).then(|| item.clone())
            })
    }

    /// What to ask about `pos`, when a Nautilus or Files window is the topmost there, and
    /// where that window is.
    fn nautilus_question(
        &self,
        pos: Point<f64, Logical>,
    ) -> Option<(nautilus::Question, Point<f64, Logical>)> {
        if self.hover_blocked() || self.menu_bar_covers(pos) {
            return None;
        }
        let (window, _) = self.space.element_under(pos)?;
        // GTK gives places from the window's visible corner, inside its shadow.
        let location = self.space.element_location(window)?;
        let (title, app_id) = crate::windows::window_names(window);
        if app_id != nautilus::APP_ID && app_id != nautilus::FILES_APP_ID {
            return None;
        }
        let surface = window.toplevel()?.wl_surface();
        let pid = surface.client()?.get_credentials(&self.display_handle).ok()?.pid;
        let local = pos - location.to_f64();
        let question = nautilus::Question {
            app_id,
            pid: u32::try_from(pid).ok()?,
            title,
            window: self.hover.gtk_windows.get(surface).cloned(),
            point: (local.x.floor() as i32, local.y.floor() as i32),
        };
        Some((question, location.to_f64()))
    }

    /// Once the pointer has rested in a Nautilus window, asks which file is under it; the
    /// answer, for where the pointer still is, is the file it rests on.
    fn ask_nautilus(&mut self) {
        let pos = self.hover.pointer;
        if let Some((at, since, receiver)) = &self.hover.asking {
            let answer = match receiver.try_recv() {
                Ok(answer) => answer,
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => None,
            };
            let (at, since) = (*at, *since);
            self.hover.asking = None;
            if at != pos {
                return;
            }
            if let Some((item, (left, top, width, height))) = answer {
                if self.nautilus_question(pos).is_none() {
                    return;
                }
                let Some((window, _)) = self.space.element_under(pos) else {
                    return;
                };
                let cell = Rectangle::new(
                    Point::from((f64::from(left), f64::from(top))),
                    Size::from((f64::from(width), f64::from(height))),
                );
                self.hover.pointed = Some((window.clone(), cell, item.clone()));
                if self.hover.resting.as_ref().map(|(resting, _)| &resting.path) != Some(&item.path) {
                    self.hover.resting = Some((item, since));
                }
            }
            return;
        }
        let Some(since) = self
            .hover
            .nautilus_rest
            .filter(|since| since.elapsed() >= NAUTILUS_REST)
        else {
            return;
        };
        self.hover.nautilus_rest = None;
        let Some((question, _)) = self.nautilus_question(pos) else {
            return;
        };
        let asker = self.hover.nautilus.get_or_insert_with(nautilus::start);
        let (sender, receiver) = mpsc::channel();
        if asker.send((question, sender)).is_ok() {
            self.hover.asking = Some((pos, since, receiver));
        }
    }

    fn hover_blocked(&self) -> bool {
        // A held pointer is a press, a drag or an application's open menu: the panel would
        // lie over what is being done.
        let held = self.seat.get_pointer().is_some_and(|pointer| pointer.is_grabbed());
        !self.config.hover_info || held || self.menu_bar.menu().is_some() || self.overview.is_some()
    }

    /// Whether the panel goes when the pointer is on no file: always unless auto-hide is
    /// off, and then still when a menu or the overview comes.
    fn hover_leaves(&self) -> bool {
        self.config.hover_auto_hide || self.hover_blocked()
    }

    /// Where the panel is: beside the pointer, below and to the right of it unless the
    /// output's edge is nearer than the panel is big.
    fn hover_area(&self) -> Option<Rectangle<i32, Logical>> {
        let shown = self.hover.shown.as_ref()?;
        let size = shown.picture.as_ref()?.size;
        let output = self.output_area()?;
        let anchor = if self.config.hover_follow && !self.hover.locked && shown.note.caret.is_none() {
            self.hover.pointer.to_i32_round()
        } else {
            shown.anchor
        };
        let (dx, dy) = (self.config.hover_offset_x, self.config.hover_offset_y);
        let (left, top) = (output.loc.x + EDGE, output.loc.y + MENU_BAR_HEIGHT + EDGE);
        let (right, bottom) = (
            output.loc.x + output.size.w - EDGE,
            output.loc.y + output.size.h - EDGE,
        );
        let mut x = anchor.x + dx;
        if x + size.w > right {
            x = anchor.x - dx - size.w;
        }
        let mut y = anchor.y + dy;
        if y + size.h > bottom {
            y = anchor.y - dy - size.h;
        }
        Some(Rectangle::new(
            (x.min(right - size.w).max(left), y.min(bottom - size.h).max(top)).into(),
            size,
        ))
    }

    /// Whether the panel stays where it is whatever is under the pointer and takes the
    /// pointer itself: Alt is held or its note takes keys. Otherwise clicks go through it.
    fn hover_keeps(&self) -> bool {
        self.hover
            .shown
            .as_ref()
            .is_some_and(|shown| self.hover.locked || shown.note.caret.is_some())
    }

    pub fn hover_covers(&self, pos: Point<f64, Logical>) -> bool {
        self.hover_keeps() && self.hover_area().is_some_and(|area| area.to_f64().contains(pos))
    }

    /// The pointer moved: the panel waits for it to rest again, and goes when it leaves
    /// the panel's file.
    pub fn hover_motion(&mut self, pos: Point<f64, Logical>) {
        self.hover.pointer = pos;
        if self.hover_keeps() {
            return;
        }
        let target = self.hover_target(pos);
        let shown = self.hover.shown.as_ref().map(|shown| &shown.item.path);
        if shown.is_some() && shown == target.as_ref().map(|item| &item.path) {
            return;
        }
        if target.is_some() || self.hover_leaves() {
            self.hover.hide();
        }
        // Off the file Nautilus showed, Nautilus is asked again once the pointer rests.
        if target.is_none() {
            self.hover.pointed = None;
        }
        self.hover.nautilus_rest = target.is_none().then(Instant::now);
        self.hover.resting = target.map(|item| (item, Instant::now()));
    }

    /// Each frame: a file rested on long enough is read; what is read is shown; a panel
    /// whose file is no longer pointed at, or covered, goes; and it is drawn again when
    /// what it shows has changed.
    pub fn refresh_hover(&mut self) {
        let alt = self
            .seat
            .get_keyboard()
            .is_some_and(|keyboard| keyboard.modifier_state().alt);
        let was_locked = self.hover.locked;
        self.hover.locked = alt && self.hover.shown.is_some();
        self.ask_nautilus();
        let pos = self.hover.pointer;
        if !self.hover_keeps() {
            let target = self.hover_target(pos).map(|item| item.path);
            let shown = self.hover.shown.as_ref().map(|shown| shown.item.path.clone());
            if shown.is_some() && shown != target && (target.is_some() || self.hover_leaves()) {
                self.hover.hide();
            }
            if self.hover.resting.as_ref().map(|(item, _)| &item.path) != target.as_ref() {
                self.hover.resting = None;
            }
            if was_locked && !self.hover.locked {
                self.hover.copied = None;
            }
        }

        let delay = Duration::from_secs_f64(self.config.hover_delay.clamp(0.0, 5.0));
        if let Some((item, since)) = &self.hover.resting {
            let waiting = self.hover.reading.as_ref().map(|(path, _)| path) == Some(&item.path)
                || self.hover.shown.as_ref().map(|shown| &shown.item.path) == Some(&item.path);
            if !waiting && since.elapsed() >= delay {
                let (sender, receiver) = mpsc::channel();
                let (path, kind) = (item.path.clone(), item.kind.clone());
                let protect = self.config.hover_large_file_protection;
                std::thread::spawn(move || {
                    // The panel may have gone by the time the file is read; a file the helper
                    // did not get through shows no panel.
                    if let Some(facts) = fileinfo::ask(&path, &kind, protect) {
                        let _ = sender.send(facts);
                    }
                    text::redraw_soon();
                });
                self.hover.reading = Some((item.path.clone(), receiver));
            }
        }
        if let Some((_, receiver)) = &self.hover.reading {
            match receiver.try_recv() {
                Ok(facts) => {
                    self.hover.reading = None;
                    if let Some((item, _)) = self
                        .hover
                        .resting
                        .clone()
                        .filter(|(item, _)| item.path == facts.path)
                    {
                        let dark = self.menu_bar_dark();
                        let ink = menubar::colors(dark).ink;
                        let waits = text::icon_waits();
                        let icon = stacks::kind_icon(&item, ICON, ink);
                        self.hover.shown = Some(Shown {
                            icon,
                            icon_waiting: text::icon_waits() != waits,
                            icon_read: stacks::picture_path(&item).map(|path| {
                                let size = ICON * text::picture_scale();
                                stacks::read_on_a_thread(path, Size::from((size, size)))
                            }),
                            note: Note {
                                text: facts.note.clone().unwrap_or_default(),
                                error: facts.note.clone().err(),
                                ..Note::default()
                            },
                            item,
                            facts,
                            anchor: pos.to_i32_round(),
                            picture: None,
                            drawn: None,
                            spots: Vec::new(),
                        });
                    }
                }
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => self.hover.reading = None,
            }
        }
        self.take_kept_notes();
        self.draw_hover();
    }

    /// How the panel is drawn as the settings say, with nothing held, hot or typed.
    fn hover_look(&self) -> Look {
        Look {
            dark: self.menu_bar_dark(),
            style: self.config.hover_style,
            hidden: self.config.hover_hide.clone(),
            locked: false,
            hot: None,
            copied: None,
            note: Note::default(),
            // FinderHover's ranges, whatever the file says.
            width: self.config.hover_width.clamp(300, 600),
            font_scale: self.config.hover_font_size.clamp(9.0, 14.0) / FONT_POINTS,
            compact: self.config.hover_compact,
            glass: self.config.hover_glass,
            opacity: self.config.hover_opacity.clamp(0.7, 1.0),
        }
    }

    /// `hover preview NAME`: the panel for the sample of the kind named, or of a plain file,
    /// drawn as it is now into a PNG for the settings. Answers where, and its width and
    /// height in points, by tabs.
    pub fn hover_preview(&self, name: &str) -> Option<String> {
        let mut samples = fileinfo::samples();
        let at = samples
            .iter()
            .position(|(facts, _)| facts.block.as_ref().is_some_and(|block| block.name == name))
            .unwrap_or(0);
        let (facts, kind) = samples.swap_remove(at);
        let look = self.hover_look();
        let ink = menubar::colors(look.dark).ink;
        let icon = gio::content_type_get_icon(kind)
            .downcast::<gio::ThemedIcon>()
            .ok()
            .and_then(|icon| {
                icon.names()
                    .iter()
                    .find_map(|name| text::named_icon(name, "", ICON, ink))
            });
        let (surface, _) = paint_panel(&facts, icon.as_ref(), &look)?;
        let path = PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR")?).join("nekoland-hover-preview.png");
        let written = std::fs::File::create(&path)
            .map_err(|err| err.to_string())
            .and_then(|mut file| surface.write_to_png(&mut file).map_err(|err| err.to_string()));
        if let Err(err) = written {
            tracing::warn!("hover preview {}: {err}", path.display());
            return None;
        }
        let scale = text::picture_scale();
        Some(format!(
            "{}\t{}\t{}\n",
            path.display(),
            surface.width() / scale,
            surface.height() / scale
        ))
    }

    fn draw_hover(&mut self) {
        let look = self.hover_look();
        let area = self.hover_area();
        let hover = &mut self.hover;
        if hover.candidates.as_ref() != hover.candidates_picture.as_ref().map(|(drawn, _)| drawn) {
            hover.candidates_picture = hover
                .candidates
                .as_ref()
                .and_then(|candidates| Some((candidates.clone(), draw_candidates(candidates)?)));
        }
        let Some(shown) = hover.shown.as_mut() else {
            return;
        };
        if shown.icon_waiting {
            let waits = text::icon_waits();
            shown.icon = stacks::kind_icon(&shown.item, ICON, menubar::colors(look.dark).ink);
            // Its thumbnail too, which GIO may not have told of when the panel came.
            if shown.icon_read.is_none() {
                shown.icon_read = stacks::picture_path(&shown.item).map(|path| {
                    let size = ICON * text::picture_scale();
                    stacks::read_on_a_thread(path, Size::from((size, size)))
                });
            }
            shown.icon_waiting = text::icon_waits() != waits;
            shown.drawn = None;
        }
        let read = shown.icon_read.as_ref().and_then(|read| read.lock().ok()?.take());
        if let Some(pixels) = read {
            shown.icon_read = None;
            if let Some(icon) = pixels.and_then(stacks::pixels_surface) {
                shown.icon = Some(icon);
                shown.icon_waiting = false;
                shown.drawn = None;
            }
        }
        let local = area.map(|area| hover.pointer - area.loc.to_f64());
        let hot = local.filter(|_| hover.locked).and_then(|local| {
            shown
                .spots
                .iter()
                .filter(|(_, spot)| matches!(spot, Spot::Copy(_)))
                .position(|(rect, _)| rect.contains(local))
        });
        let look = Look {
            locked: hover.locked,
            hot,
            copied: hover.copied.clone(),
            note: shown.note.clone(),
            ..look
        };
        if shown.drawn.as_ref() == Some(&look) {
            return;
        }
        let waits = text::icon_waits();
        let drawn = draw_panel(&shown.facts, shown.icon.as_ref(), &look);
        shown.picture = drawn.as_ref().map(|(picture, _)| picture.clone());
        shown.spots = drawn.map(|(_, spots)| spots).unwrap_or_default();
        shown.drawn = (text::icon_waits() == waits).then_some(look);
    }

    /// The panel on the menus' glass, and the input method's candidates for its note under
    /// it, over everything.
    pub fn hover_overlays(&self) -> Vec<Overlay<'_>> {
        let Some(area) = self.hover_area() else {
            return Vec::new();
        };
        let Some(picture) = self.hover.shown.as_ref().and_then(|shown| shown.picture.as_ref()) else {
            return Vec::new();
        };
        let candidates = self
            .hover
            .candidates_picture
            .as_ref()
            .map(|(_, picture)| Overlay {
                id: &self.hover.candidates_id,
                rect: Rectangle::new(area.loc + Point::from((0, area.size.h + 4)), picture.size),
                glass: None,
                alpha: 1.0,
                fade: 1.0,
                picture,
            });
        candidates
            .into_iter()
            .chain([Overlay {
                id: &self.hover.id,
                rect: area,
                glass: self.config.hover_glass.then_some((Tier::Menu, RADIUS)),
                alpha: 1.0,
                fade: 1.0,
                picture,
            }])
            .collect()
    }

    /// The panel goes, as on a press elsewhere: the file it was about is gone from view.
    pub fn hover_dismiss(&mut self) {
        self.hover.hide();
        self.hover.resting = None;
    }

    /// A press: in the panel while it takes the pointer, a click on the note types in it,
    /// and with Alt held, one on a value copies it; anywhere else, the panel goes. Returns
    /// whether it was in the panel.
    pub fn hover_press(&mut self, pos: Point<f64, Logical>) -> bool {
        let area = self
            .hover_area()
            .filter(|area| self.hover_keeps() && area.to_f64().contains(pos));
        let Some(area) = area else {
            self.hover_dismiss();
            return false;
        };
        let local = pos - area.loc.to_f64();
        let locked = self.hover.locked;
        let Some(shown) = self.hover.shown.as_mut() else {
            return false;
        };
        let spot = shown
            .spots
            .iter()
            .find(|(rect, spot)| rect.contains(local) && (locked || *spot == Spot::Note))
            .map(|(_, spot)| spot.clone());
        match spot {
            Some(Spot::Note) => {
                if shown.note.caret.is_none() {
                    shown.note.caret = Some(shown.note.text.len());
                }
            }
            Some(Spot::Copy(value)) => {
                self.copy_text(&value);
                self.hover.copied = Some(value);
            }
            None => self.end_note(),
        }
        true
    }

    /// Puts `text` on the clipboard, for Wayland and X11 programs both.
    fn copy_text(&mut self, text: &str) {
        let mime_types: Vec<String> = TEXT_TYPES.map(String::from).into();
        if let Some(xwm) = self.xwm.as_mut() {
            if let Err(err) = xwm.new_selection(SelectionTarget::Clipboard, Some(mime_types.clone())) {
                tracing::warn!("offering copied text to X11 programs: {err}");
            }
        }
        // The clipboard's own data is a list of paths, written out as text for text types;
        // one "path" that is the text gives the text.
        set_data_device_selection(
            &self.display_handle,
            &self.seat,
            mime_types,
            Some(vec![PathBuf::from(text)]),
        );
    }

    /// The note stops taking keys.
    fn end_note(&mut self) {
        if let Some(note) = self.hover.note_mut() {
            note.caret = None;
            note.preedit.clear();
            note.ime_focused = false;
        }
        self.hover.candidates = None;
    }

    /// A key while the note takes them: Escape ends typing, Return starts a new line.
    /// Returns whether the note took it.
    pub fn hover_key(&mut self, sym: Keysym, typed: Option<char>) -> bool {
        let Some(note) = self.hover.note_mut() else {
            return false;
        };
        if sym == Keysym::Escape {
            self.end_note();
            return true;
        }
        if !note.key(sym) {
            match typed.filter(|character| !character.is_control()) {
                Some(character) => note.insert(&character.to_string()),
                None => return true,
            }
        }
        self.save_note();
        true
    }

    /// Text the input method put in the note.
    pub fn hover_note_commit(&mut self, text: &str) {
        if let Some(note) = self.hover.note_mut() {
            note.insert(text);
            self.save_note();
        }
    }

    /// Hands the note as it is now to what keeps it; `take_kept_notes` hears how that went.
    fn save_note(&mut self) {
        let Some(shown) = self.hover.shown.as_ref() else {
            return;
        };
        let (path, note) = (shown.item.path.clone(), shown.note.text.clone());
        if self.hover.notes.is_none() {
            self.hover.notes = NoteKeeper::start();
        }
        let handed = self.hover.notes.as_ref().is_some_and(|notes| notes.typed.send((path.clone(), note)).is_ok());
        if !handed {
            // Nothing keeps them: said under the note, as a note that could not be kept is.
            self.hover.notes = None;
            self.note_kept(&path, true);
        }
    }

    /// Notes kept since the last frame: one that could not be is said so under it, and one
    /// kept after that takes the saying away.
    fn take_kept_notes(&mut self) {
        let kept: Vec<(PathBuf, bool)> =
            self.hover.notes.as_ref().map(|notes| notes.kept.try_iter().collect()).unwrap_or_default();
        for (path, failed) in kept {
            self.note_kept(&path, failed);
        }
    }

    fn note_kept(&mut self, path: &std::path::Path, failed: bool) {
        if let Some(shown) = self.hover.shown.as_mut().filter(|shown| shown.item.path == path) {
            shown.note.error = failed.then(|| "無法儲存備註。".to_string());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn typing(text: &str) -> Note {
        Note {
            text: text.into(),
            caret: Some(text.len()),
            ..Note::default()
        }
    }

    #[test]
    fn a_note_takes_keys_on_its_lines() {
        let mut note = typing("新潟");
        note.insert("花火");
        assert!(note.key(Keysym::Return));
        note.insert("8 月");
        assert!(note.key(Keysym::BackSpace));
        assert_eq!(note.text, "新潟花火\n8 ");
        assert!(note.key(Keysym::Home));
        assert_eq!(note.caret, Some("新潟花火\n".len()));
        assert!(note.key(Keysym::Left));
        assert!(note.key(Keysym::Delete));
        assert_eq!(note.text, "新潟花火8 ");
        assert!(!note.key(Keysym::a));
    }

    #[test]
    fn hidden_kinds_and_fields_are_left_out() {
        let (photo, _) = fileinfo::samples().swap_remove(1);
        let hidden = ["照片/焦距", "照片/拍攝", "file/模式"].map(String::from);
        let kept = without_hidden(&photo, &hidden);
        let labels: Vec<&str> = kept
            .block
            .iter()
            .flat_map(|block| &block.parts)
            .flat_map(|part| match part {
                Part::Specs(specs) => specs.iter().map(|spec| spec.label.as_str()).collect(),
                Part::Fields(fields, _) => fields.iter().map(|field| field.label.as_str()).collect(),
                _ => Vec::new(),
            })
            .collect();
        assert!(labels.contains(&"光圈") && labels.contains(&"位置"));
        assert!(!labels.contains(&"焦距") && !labels.contains(&"拍攝"));
        assert!(kept.file.iter().all(|field| field.label != "模式"));
        assert!(without_hidden(&photo, &["照片".into()]).block.is_none());
    }

    #[test]
    fn a_note_not_being_typed_takes_no_keys() {
        let mut note = Note {
            text: "x".into(),
            ..Note::default()
        };
        assert!(!note.key(Keysym::BackSpace));
        assert_eq!(note.text, "x");
    }

    #[test]
    fn note_keeper_coalesces_consecutive_same_path_writes_in_order() {
        let (typed, notes) = mpsc::channel();
        let (keeping, kept) = mpsc::channel();
        for n in ["1", "2", "3", "4", "5"] {
            typed.send((PathBuf::from("/tmp/a"), n.into())).unwrap();
        }
        typed.send((PathBuf::from("/tmp/b"), "b1".into())).unwrap();
        typed.send((PathBuf::from("/tmp/b"), "b2".into())).unwrap();
        typed.send((PathBuf::from("/tmp/a"), "a3".into())).unwrap();
        drop(typed);

        let mut writes = Vec::new();
        let mut redraws = 0usize;
        keep_notes(
            &notes,
            &keeping,
            |path, note| {
                writes.push((path.to_path_buf(), note.to_string()));
                if path == std::path::Path::new("/tmp/b") {
                    Err("disk error")
                } else {
                    Ok(())
                }
            },
            || redraws += 1,
        );

        assert_eq!(
            writes,
            vec![
                (PathBuf::from("/tmp/a"), "5".to_string()),
                (PathBuf::from("/tmp/b"), "b2".to_string()),
                (PathBuf::from("/tmp/a"), "a3".to_string()),
            ]
        );
        assert_eq!(redraws, 3);
        let outcomes: Vec<(PathBuf, bool)> = kept.try_iter().collect();
        assert_eq!(
            outcomes,
            vec![
                (PathBuf::from("/tmp/a"), false),
                (PathBuf::from("/tmp/b"), true),
                (PathBuf::from("/tmp/a"), false),
            ]
        );
    }
}
