//! The menu bar along the top, after the Mac's: the system menu, the menus of the active
//! application, the status items programs put there, the sound and the network, and the
//! clock.
//!
//! An application's own menus are shown when it exports them (Qt over KDE's appmenu
//! protocol, GTK over gtk_shell1). Otherwise its menus are built from the actions it
//! exports and what Nekoland can do for any window, as the Mac gives every application an
//! Edit and a Window menu. The Help menu searches all the others.
//!
//! The clock opens the Notification Center, as the control center's icon opens the control
//! center.
//!
//! A click opens a menu; after that the menus follow the pointer across the bar until one
//! is chosen or dismissed. A press dragged onto an entry and let go chooses it in one move.
//! Submenus open to the side, and a pointer on its way into one does not close it. The
//! keyboard works too: the arrows move, Return chooses, Escape closes, and Ctrl+F2 opens
//! the first menu.
//!
//! The icons left of the control center's, but for the recording's, are dragged into
//! another order with Ctrl held, the others sliding aside to make room.

use std::{
    collections::HashMap,
    sync::mpsc::{self, Receiver, TryRecvError},
    time::{Duration, Instant},
};

use cairo::{Context, Format, ImageSurface};
use smithay::{
    backend::renderer::element::Id,
    desktop::{Window, WindowSurface},
    output::Output,
    input::keyboard::Keysym,
    reexports::{
        wayland_protocols::xdg::shell::server::xdg_toplevel::State as ToplevelState,
        wayland_server::protocol::wl_surface::WlSurface,
    },
    utils::{IsAlive, Logical, Point, Rectangle, Size},
    wayland::seat::WaylandFocus,
};

use crate::{
    config,
    dbus::{AppMenuAddress, Bus, Event, MenuAction, MenuEntry, Request, StatusItem},
    clockbar::{Face, GLYPH_GAP, GLYPH_WIDTH},
    clockmenu::ClockPanel,
    control::{self, ease_out, ControlCenter, OPEN_TIME},
    desktop::DesktopCommand,
    dock::DockCommand,
    glass::Tier,
    notification_center::NotificationCenter,
    stats::View,
    system::{Battery, Network, Volume},
    text::{self, Picture},
    windows::{is_managed, window_names, LAUNCHER_APP_ID},
    Nekoland,
};

pub const MENU_BAR_HEIGHT: i32 = 30;
/// What 截圖 writes in the runtime folder while it records, as its process and its file.
const RECORDING_FILE: &str = "nekoland-record";
const TITLE_PADDING: i32 = 8;
/// How strongly a bar not in use, on another display, shows its content.
const INACTIVE_BAR_ALPHA: f32 = 0.5;
const TITLE_HIGHLIGHT_HEIGHT: i32 = 22;
/// How far the clock's highlight goes past its text, each side.
const CLOCK_PADDING: i32 = 8;
const CLOCK_FILL_ALPHA: f64 = 0.12;
const CLOCK_OUTLINE_ALPHA: f64 = 0.5;
const STATUS_ICON: i32 = 18;
/// What a status item shows when its own icon cannot be found or read.
const FALLBACK_STATUS_ICON: &str = "application-x-executable-symbolic";
const LOGO: f64 = 16.0;
// A menu's rows, separators and text are as GTK's popover menus are, so that every menu is
// one size.
use crate::menu_size::{
    CHECK_COLUMN, CHECK_INSET, CHECK_MARK, MIN_WIDTH as MENU_MIN_WIDTH, POINTS as MENU_POINTS, ROW_HEIGHT, SEPARATOR_HEIGHT,
    SUBMENU_OVERLAP,
};
/// The Help menu's search row: a field and room around it.
const SEARCH_HEIGHT: i32 = FIELD_HEIGHT + 6;
const MENU_PADDING: i32 = crate::radius::MENU_GAP;
pub(crate) const MENU_RADIUS: i32 = crate::radius::MENU;
pub(crate) const GAP_BELOW_BAR: i32 = 4;
const MAX_SEARCH_RESULTS: usize = 14;
/// How often the screen recorder's file is looked at.
const RECORDING_POLL: Duration = Duration::from_secs(3);
/// How long to wait before restarting a menu bar worker that exited unexpectedly.
const WORKER_RETRY: Duration = Duration::from_secs(5);

#[derive(Default)]
struct RecordingWatcher {
    updates: Option<Receiver<bool>>,
    retry_after: Option<Instant>,
}

impl RecordingWatcher {
    fn is_recording() -> bool {
        // The file names the recorder's process first; one that ended leaves the file behind.
        std::env::var_os("XDG_RUNTIME_DIR")
            .and_then(|dir| std::fs::read_to_string(std::path::Path::new(&dir).join(RECORDING_FILE)).ok())
            .and_then(|text| text.lines().next()?.trim().parse::<u32>().ok())
            .is_some_and(|pid| std::path::Path::new(&format!("/proc/{pid}")).exists())
    }

    fn spawn() -> Option<Receiver<bool>> {
        let (tx, rx) = mpsc::channel();
        std::thread::Builder::new()
            .name("nekoland-rec".into())
            .spawn(move || {
                let mut prev = None;
                loop {
                    let current = Self::is_recording();
                    if prev != Some(current) {
                        if tx.send(current).is_err() {
                            break;
                        }
                        if prev.is_some() || current {
                            crate::text::redraw_soon();
                        }
                        prev = Some(current);
                    }
                    std::thread::sleep(RECORDING_POLL);
                }
            })
            .inspect_err(|err| tracing::warn!("recording watcher: {err}"))
            .ok()?;
        Some(rx)
    }
}
/// How fast the bar's icons slide aside for one dragged among them.
const ICON_SLIDE_RATE: f64 = 16.0;

/// What Help menus are called, by the programs that bring their own.
const HELP_TITLES: [&str; 6] = ["help", "說明", "輔助說明", "幫助", "帮助", "ヘルプ"];

/// What choosing a menu entry does.
#[derive(Clone, PartialEq)]
pub enum Command {
    Settings,
    /// Settings, opened on the page named.
    SettingsPage(&'static str),
    Sleep,
    /// Low Power Mode turned on for good, or off.
    LowPower(bool),
    Restart,
    ShutDown,
    Lock,
    /// The login window, over this session locked, as macOS's fast user switching.
    SwitchUser,
    LogOut,
    /// One of the actions the active application exports, by name.
    Action(String),
    /// An entry of a menu a program exported.
    Invoke(MenuAction),
    /// An application action for the active window, by its ID in the shortcuts.
    AppAction(&'static str),
    Hide,
    HideOthers,
    ShowAll,
    Quit,
    CloseWindow,
    FullScreen,
    Minimize,
    Zoom,
    /// A window command, as the launcher's and the shortcuts' are named.
    Arrange(&'static str),
    MoveToDesktop(usize),
    MoveToNewDesktop,
    /// Shows the focused window on every desktop, or on the one shown alone again.
    ShowOnAllDesktops,
    /// What the desktops' menu in the overview offers.
    Workspace(crate::overview::WorkspaceCommand),
    BringAllToFront,
    /// What the Dock's menu for an application offers.
    Dock(DockCommand),
    Focus(Window),
    /// What the desktop's menus offer.
    Desktop(crate::desktop::DesktopCommand),
    /// What the applications' grid offers.
    Apps(crate::appgrid::AppsCommand),
    /// Starts a program, by the command line it is started with.
    Spawn(String),
    ShowDesktop,
}

#[derive(Clone)]
pub struct Entry {
    label: String,
    shortcut: String,
    enabled: bool,
    separator: bool,
    /// The Help menu's search field, whose label is what was typed.
    search: bool,
    checked: Option<bool>,
    command: Option<Command>,
    children: Vec<Entry>,
    /// The names of an icon drawn before the label, the first the themes have.
    icon: Vec<String>,
}

impl Entry {
    pub(crate) fn item(label: impl Into<String>, command: Command) -> Self {
        Self {
            label: label.into(),
            shortcut: String::new(),
            enabled: true,
            separator: false,
            search: false,
            checked: None,
            command: Some(command),
            children: Vec::new(),
            icon: Vec::new(),
        }
    }

    /// An entry opening a submenu of these.
    pub(crate) fn submenu(label: impl Into<String>, children: Vec<Entry>) -> Self {
        Self {
            command: None,
            children,
            ..Self::note(label)
        }
        .enabled(true)
    }

    pub(crate) fn with_icon(mut self, names: Vec<String>) -> Self {
        self.icon = names;
        self
    }

    /// A line of information, not something to choose.
    pub(crate) fn note(label: impl Into<String>) -> Self {
        Self {
            command: None,
            enabled: false,
            ..Self::item(label, Command::Sleep)
        }
    }

    pub(crate) fn separator() -> Self {
        Self {
            separator: true,
            ..Self::note("")
        }
    }

    fn search_field(query: &str) -> Self {
        Self {
            search: true,
            ..Self::note(query)
        }
    }

    pub(crate) fn shortcut(mut self, shortcut: &str) -> Self {
        self.shortcut = shortcut.to_string();
        self
    }

    pub(crate) fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    pub(crate) fn checked(mut self, checked: bool) -> Self {
        self.checked = Some(checked);
        self
    }

    fn from_menu(entry: &MenuEntry) -> Self {
        Self {
            label: entry.label.clone(),
            shortcut: entry.shortcut.clone(),
            enabled: entry.enabled,
            separator: entry.separator,
            search: false,
            checked: entry.checked,
            command: entry.action.clone().map(Command::Invoke),
            children: entry.children.iter().map(Entry::from_menu).collect(),
            icon: Vec::new(),
        }
    }

    /// Whether the pointer or the keyboard can land on it.
    fn reachable(&self) -> bool {
        self.enabled
            && !self.separator
            && !self.search
            && (self.command.is_some() || !self.children.is_empty())
    }
}

/// What a place on the bar opens.
#[derive(Clone, PartialEq)]
enum Source {
    System,
    App,
    /// One of the menus the application exported, by its place among them.
    AppMenu(usize),
    File,
    Edit,
    View,
    Window,
    Help,
    Status(String),
    Sound,
    Network,
    Vpn,
    Battery,
    Control,
    /// The button that stops 截圖's recording, while it records.
    Recording,
    /// The island: the capsule while a program uses the camera, the microphone, the screen
    /// or the keyboard and mouse, whose list says which.
    Island,
    /// The bell, which opens the Notification Center.
    Notifications,
    Clock,
    /// One of the system's readings, or them all as one item, which opens its panel.
    Stats(View),
}

impl Source {
    /// Whether a click on it opens the Notification Center.
    fn opens_notifications(&self) -> bool {
        matches!(self, Source::Notifications)
    }
}

struct Title {
    rect: Rectangle<i32, Logical>,
    source: Source,
}

/// One menu on screen: the one under the bar, or a submenu beside another.
struct Level {
    entries: Vec<Entry>,
    rect: Rectangle<i32, Logical>,
    rows: Vec<Rectangle<i32, Logical>>,
    highlighted: Option<usize>,
    picture: Option<Picture>,
    drawn: Option<(Option<usize>, bool)>,
}

pub struct OpenMenu {
    /// The bar's title it opened from; none for one opened elsewhere, as the Dock's.
    pub(crate) title: Option<usize>,
    levels: Vec<Level>,
    /// For a Help menu: what has been typed into its search field, and what it shows
    /// when nothing has.
    search: Option<(String, Vec<Entry>)>,
    /// Where the pointer last was over the menus, to tell a move into a submenu.
    last_pointer: Option<Point<i32, Logical>>,
}

/// What the bar has open.
pub(crate) enum Popup {
    Menu(OpenMenu),
    Control(ControlCenter),
    Notifications(NotificationCenter),
    Clock(ClockPanel),
    Stats(crate::stats::Panel),
    Sound(crate::sound::Panel),
    Island(crate::island::Panel),
}

/// The open popup as one kind, or none if another is open.
macro_rules! popup_as {
    ($name:ident, $name_mut:ident, $variant:ident, $ty:ty) => {
        pub(crate) fn $name(&self) -> Option<&$ty> {
            match &self.popup {
                Some(Popup::$variant(popup)) => Some(popup),
                _ => None,
            }
        }

        pub(crate) fn $name_mut(&mut self) -> Option<&mut $ty> {
            match &mut self.popup {
                Some(Popup::$variant(popup)) => Some(popup),
                _ => None,
            }
        }
    };
}

impl MenuBar {
    popup_as!(menu, menu_mut, Menu, OpenMenu);
    popup_as!(control, control_mut, Control, ControlCenter);
    popup_as!(notification_center, notification_center_mut, Notifications, NotificationCenter);
    popup_as!(clock_panel, clock_panel_mut, Clock, ClockPanel);
    popup_as!(stats_panel, stats_panel_mut, Stats, crate::stats::Panel);
    popup_as!(sound_panel, sound_panel_mut, Sound, crate::sound::Panel);
    popup_as!(island, island_mut, Island, crate::island::Panel);

    /// Opens `popup` in the place of the one open. One opened from nothing fades in; going
    /// from one to the next, as the pointer goes along the bar, it is there at once.
    pub(crate) fn show(&mut self, popup: Popup) {
        if self.popup.is_none() {
            self.popup_opened = Instant::now();
        }
        self.popup = Some(popup);
    }

    /// How far the open popup has faded in, from 0 to 1.
    pub(crate) fn popup_fade(&self, animations: bool) -> f32 {
        if !animations {
            return 1.0;
        }
        ease_out(self.popup_opened.elapsed().as_secs_f64() / OPEN_TIME) as f32
    }
}

/// An icon of the bar being dragged with Ctrl held to another place among those that move.
struct Reorder {
    name: String,
    /// Where in the icon it was taken, and where the pointer is, from the bar's right end.
    grab: f64,
    pointer: f64,
    /// The icons that move, by name, left to right, as they would be let go now.
    order: Vec<String>,
}

/// What the bar shows; it is drawn again when any of it changes.
#[derive(Clone, PartialEq)]
pub(crate) struct Drawn {
    width: i32,
    app: Option<(String, String)>,
    menus: u64,
    open: Option<usize>,
    control: bool,
    sound_panel: bool,
    island: bool,
    notification_center: bool,
    clock_panel: bool,
    /// How many readings of the system came, how far the last has come in, and whose panel is open.
    stats: (u64, u32, Option<View>),
    dark: bool,
    background: bool,
    minute: i64,
    items: u64,
    /// The widths of the other displays, whose bars are drawn alike, dimmed.
    others: Vec<i32>,
}

pub struct MenuBar {
    pub bus: Option<Bus>,
    pub(crate) dark: bool,
    /// The actions each application exports, as far as they are known.
    actions: HashMap<String, Vec<String>>,
    /// Where each window said its menus are, and the menus found there.
    addresses: HashMap<WlSurface, AppMenuAddress>,
    /// The same for X11 windows, by window ID, from the AppMenu registrar.
    x11_addresses: HashMap<u32, AppMenuAddress>,
    app_menus: HashMap<AppMenuAddress, Vec<MenuEntry>>,
    menus_revision: u64,
    items: Vec<StatusItem>,
    pub(crate) items_revision: u64,
    /// Whether 截圖 is recording the screen.
    pub(crate) recording: bool,
    pub(crate) sound: Option<Volume>,
    /// The sound as the server last told it, which the default output's volume above is of.
    pub(crate) mixer: Option<crate::sound::Mixer>,
    pub(crate) in_use: crate::privacy::InUse,
    /// The programs the watcher found using the hardware.
    pub(crate) users: Vec<crate::privacy::User>,
    /// The process that last captured the screen as a stream, and its name.
    pub(crate) screen_client: Option<(i32, String)>,
    /// The island's capsule: how wide it is drawn as it stretches, and when it last was.
    pub(crate) island_width: f64,
    pub(crate) island_stepped: Instant,
    /// What was in use when last looked at, to tell what is newly used.
    pub(crate) island_seen: crate::privacy::InUse,
    /// The island's list shrinking back once closed, or what is newly used, said for a
    /// moment; neither takes the pointer.
    pub(crate) island_aside: Option<crate::island::Panel>,
    pub(crate) network: Option<Network>,
    vpn: Option<Vec<crate::vpn::Tunnel>>,
    pub(crate) battery: Option<Battery>,
    /// Whether Low Power Mode is on now, as the configuration and the adapter say.
    pub(crate) low_power: bool,
    /// Why the battery is held below full on the adapter, for its menu.
    pub(crate) charge_note: Option<String>,
    recording_watch: RecordingWatcher,
    pub(crate) icons: HashMap<String, Option<ImageSurface>>,
    titles: Vec<Title>,
    /// The one menu or panel open, from the bar or elsewhere: opening one puts it in the
    /// place of the one before, so they never stand together.
    pub(crate) popup: Option<Popup>,
    /// When one opened with none open before it, which it fades in from.
    popup_opened: Instant,
    /// The day the panel had picked when it was last open, for it to open on again.
    pub(crate) clock_picked: Option<calendar_data::Date>,
    pub(crate) agenda: crate::agenda::Agenda,
    pub(crate) clock_bar: crate::clockbar::ClockBar,
    pub(crate) stats: crate::stats::Stats,
    /// What the bar shows, without its tint, which stays put as this slides with the desktops.
    picture: Option<Picture>,
    picture_hash: Option<u64>,
    /// The bar's tint over its glass, for the width, darkness and opacity it was made for.
    tint: Option<((i32, bool, u64), Picture)>,
    /// The bar as the other displays show it, by their width.
    other_pictures: Vec<(i32, Picture, Id)>,
    /// The display whose bar is the one to use, by name; None for the main one.
    display: Option<String>,
    /// The window the bar went to the display of when it was given the keyboard.
    followed: Option<Window>,
    pub(crate) drawn: Option<Drawn>,
    /// Whether the wallpaper is dark under the bar, for the wallpaper, how it is drawn and
    /// the output's size it was found for.
    wallpaper_dark: Option<(WallpaperKey, bool)>,
    /// The wallpaper being looked at on the pictures' thread: whether it is dark, if it
    /// could be read, once that is done.
    wallpaper_looked: Option<(WallpaperKey, std::sync::mpsc::Receiver<Option<bool>>)>,
    bar_id: Id,
    content_id: Id,
    menu_ids: Vec<Id>,
    reorder: Option<Reorder>,
    /// Where each icon that moves is drawn while they make room for one dragged, from the
    /// bar's right end, and how fast it goes; empty once they are all in place.
    slides: HashMap<String, (f64, f64)>,
    slid: Instant,
}

impl Default for MenuBar {
    fn default() -> Self {
        Self {
            bus: None,
            dark: true,
            actions: HashMap::new(),
            addresses: HashMap::new(),
            x11_addresses: HashMap::new(),
            app_menus: HashMap::new(),
            menus_revision: 0,
            items: Vec::new(),
            items_revision: 0,
            recording: false,
            sound: None,
            mixer: None,
            in_use: Default::default(),
            users: Vec::new(),
            screen_client: None,
            island_width: 0.0,
            island_stepped: Instant::now(),
            island_seen: Default::default(),
            island_aside: None,
            network: None,
            vpn: None,
            battery: None,
            low_power: false,
            charge_note: None,
            recording_watch: RecordingWatcher::default(),
            icons: HashMap::new(),
            titles: Vec::new(),
            popup: None,
            popup_opened: Instant::now(),
            clock_picked: None,
            agenda: Default::default(),
            clock_bar: Default::default(),
            stats: Default::default(),
            picture: None,
            picture_hash: None,
            tint: None,
            other_pictures: Vec::new(),
            display: None,
            followed: None,
            drawn: None,
            wallpaper_dark: None,
            wallpaper_looked: None,
            bar_id: Id::new(),
            content_id: Id::new(),
            menu_ids: Vec::new(),
            reorder: None,
            slides: HashMap::new(),
            slid: Instant::now(),
        }
    }
}

/// Something the compositor draws over everything, on glass.
pub struct Overlay<'a> {
    pub id: &'a Id,
    pub rect: Rectangle<i32, Logical>,
    /// The glass under it and its corner radius, or None for none.
    pub glass: Option<(Tier, i32)>,
    /// How opaque the picture is drawn.
    pub alpha: f32,
    /// How far it has come in, glass and all, as while it fades in or out.
    pub fade: f32,
    pub picture: &'a Picture,
}

type Rgb = (f64, f64, f64);

/// One of the bar's items right of the menus: what it is, its name, its icon's name and the
/// folder of its theme, and its pixels when it sends them.
type Icon = (Source, String, String, String, Option<(i32, i32, Vec<u8>)>);
/// An item placed on the bar: where it is, the battery's percentage shown before it, and how
/// wide what is shown before its icon is.
type Placed = (Icon, Rectangle<i32, Logical>, Option<String>, i32);

/// Lights `rect` of the bar, as an open menu's title is.
fn highlight(cr: &Context, rect: Rectangle<i32, Logical>, colors: &Colors) {
    let y = (MENU_BAR_HEIGHT - TITLE_HIGHLIGHT_HEIGHT) / 2;
    text::rounded_rectangle(
        cr,
        f64::from(rect.loc.x),
        f64::from(y),
        f64::from(rect.size.w),
        f64::from(TITLE_HIGHLIGHT_HEIGHT),
        f64::from(crate::radius::INNER),
    );
    cr.set_source_rgb(colors.ink.0, colors.ink.1, colors.ink.2);
    let _ = cr.fill();
}

pub(crate) struct Colors {
    pub(crate) ink: Rgb,
    pub(crate) ink_3: Rgb,
    pub(crate) on_ink: Rgb,
    pub(crate) sheet: Rgb,
    pub(crate) edge: (f64, f64, f64, f64),
}

/// The design language's field, as GTK's are in Nekoland's look.
pub(crate) const FIELD_HEIGHT: i32 = 36;
const FIELD_RADIUS: f64 = crate::radius::CONTROL as f64;

/// A field of the design language being typed into: sheet on 8px corners, with a line of
/// ink just inside its edge.
pub(crate) fn draw_field(cr: &Context, (x, y, width, height): (f64, f64, f64, f64), colors: &Colors) {
    text::rounded_rectangle(cr, x, y, width, height, FIELD_RADIUS);
    cr.set_source_rgb(colors.sheet.0, colors.sheet.1, colors.sheet.2);
    let _ = cr.fill();
    text::rounded_rectangle(cr, x + 0.75, y + 0.75, width - 1.5, height - 1.5, FIELD_RADIUS - 0.75);
    cr.set_source_rgb(colors.ink.0, colors.ink.1, colors.ink.2);
    cr.set_line_width(1.5);
    let _ = cr.stroke();
}

// The design language's ink, paper and glass, in both themes.
/// The wallpaper, how it is drawn, and the output it is drawn on.
type WallpaperKey = (Option<String>, config::WallpaperMode, Size<i32, Logical>);

/// Whether the strip of `output` the bar covers is dark on average, with `image`, a copy of
/// one `original` pixels in size, drawn as swaybg draws it in `mode`; what it leaves bare
/// is swaybg's black.
fn strip_is_dark(
    image: &gdk_pixbuf::Pixbuf,
    (width, height): (i32, i32),
    mode: config::WallpaperMode,
    output: Size<i32, Logical>,
) -> bool {
    let (w, h) = (f64::from(output.w), f64::from(output.h));
    let (iw, ih) = (f64::from(width), f64::from(height));
    // shortcut: centred images are taken at one pixel a point, which a scaled output is not.
    let scale = match mode {
        config::WallpaperMode::Fill => (w / iw).max(h / ih),
        config::WallpaperMode::Fit => (w / iw).min(h / ih),
        config::WallpaperMode::Center => 1.0,
    };
    let (left, top) = ((w - iw * scale) / 2.0, (h - ih * scale) / 2.0);
    let to_small = f64::from(image.width()) / iw;
    let pixels = image.read_pixel_bytes();
    let (stride, channels) = (image.rowstride() as usize, image.n_channels() as usize);
    let (columns, rows) = (64, 4);
    let mut sum = 0.0;
    for row in 0..rows {
        for column in 0..columns {
            let x = (f64::from(column) + 0.5) / f64::from(columns) * w;
            let y = (f64::from(row) + 0.5) / f64::from(rows) * f64::from(MENU_BAR_HEIGHT);
            let (ix, iy) = (((x - left) / scale * to_small), ((y - top) / scale * to_small));
            if ix < 0.0 || iy < 0.0 || ix >= f64::from(image.width()) || iy >= f64::from(image.height()) {
                continue;
            }
            let at = iy as usize * stride + ix as usize * channels;
            let [r, g, b] = [0, 1, 2].map(|c| f64::from(pixels[at + c]) / 255.0);
            sum += 0.2126 * r + 0.7152 * g + 0.0722 * b;
        }
    }
    sum / f64::from(columns * rows) < 0.5
}

pub(crate) fn colors(dark: bool) -> Colors {
    if dark {
        Colors {
            ink: (0.945, 0.937, 0.918),
            ink_3: (0.576, 0.569, 0.592),
            on_ink: (0.090, 0.090, 0.102),
            sheet: (0.133, 0.133, 0.149),
            edge: (1.0, 1.0, 1.0, 0.16),
        }
    } else {
        Colors {
            ink: (0.090, 0.090, 0.102),
            ink_3: (0.435, 0.427, 0.447),
            on_ink: (0.984, 0.980, 0.973),
            sheet: (0.984, 0.980, 0.973),
            edge: (0.0, 0.0, 0.0, 0.10),
        }
    }
}


pub(crate) fn font(weight: &str, points: f64) -> pango::FontDescription {
    text::font(&format!("{weight} {points}"))
}

fn text_layout(cr: &Context, text: &str, font: &pango::FontDescription) -> pango::Layout {
    let layout = text::new_layout(cr);
    layout.set_font_description(Some(font));
    layout.set_text(text);
    layout
}

pub(crate) fn text_size(text: &str, font: &pango::FontDescription) -> (i32, i32) {
    // The bar asks for the same words' sizes each time the display is looked at, ten times a
    // second at rest, and setting them took a fifth of that look: each is measured once.
    thread_local! {
        static MEASURED: std::cell::RefCell<HashMap<pango::FontDescription, HashMap<String, (i32, i32)>>> = Default::default();
    }
    const KEPT: usize = 2048;
    if let Some(size) = MEASURED.with_borrow(|measured| measured.get(font)?.get(text).copied()) {
        return size;
    }
    let Ok(surface) = ImageSurface::create(Format::ARgb32, 1, 1) else {
        return (0, 0);
    };
    let Ok(cr) = Context::new(&surface) else {
        return (0, 0);
    };
    let size = text_layout(&cr, text, font).pixel_size();
    MEASURED.with_borrow_mut(|measured| {
        // Words that keep changing, as a clock's, are not kept for ever.
        if measured.values().map(HashMap::len).sum::<usize>() >= KEPT {
            measured.clear();
        }
        measured.entry(font.clone()).or_default().insert(text.to_string(), size);
    });
    size
}

pub(crate) fn show_text(cr: &Context, text: &str, font: &pango::FontDescription, x: f64, center_y: f64, color: Rgb) {
    let layout = text_layout(cr, text, font);
    let (_, height) = layout.pixel_size();
    cr.set_source_rgb(color.0, color.1, color.2);
    cr.move_to(x, center_y - f64::from(height) / 2.0);
    pangocairo::functions::show_layout(cr, &layout);
}

/// Nekoland's mark: a cat's head, where the Mac has its apple.
fn draw_logo(cr: &Context, x: f64, y: f64, color: Rgb) {
    let s = LOGO / 16.0;
    cr.move_to(x + 2.0 * s, y + 6.5 * s);
    cr.line_to(x + 3.0 * s, y + 1.0 * s);
    cr.line_to(x + 6.5 * s, y + 4.0 * s);
    cr.line_to(x + 9.5 * s, y + 4.0 * s);
    cr.line_to(x + 13.0 * s, y + 1.0 * s);
    cr.line_to(x + 14.0 * s, y + 6.5 * s);
    cr.curve_to(
        x + 15.5 * s,
        y + 11.5 * s,
        x + 12.0 * s,
        y + 15.0 * s,
        x + 8.0 * s,
        y + 15.0 * s,
    );
    cr.curve_to(
        x + 4.0 * s,
        y + 15.0 * s,
        x + 0.5 * s,
        y + 11.5 * s,
        x + 2.0 * s,
        y + 6.5 * s,
    );
    cr.close_path();
    cr.set_source_rgb(color.0, color.1, color.2);
    let _ = cr.fill();
}

fn is_help(label: &str) -> bool {
    HELP_TITLES.contains(&label.trim().to_lowercase().as_str())
}

pub(crate) fn sound_icon(volume: Volume) -> &'static str {
    match (volume.muted, volume.percent) {
        (true, _) | (false, 0) => "audio-volume-muted-symbolic",
        (false, 1..=33) => "audio-volume-low-symbolic",
        (false, 34..=66) => "audio-volume-medium-symbolic",
        _ => "audio-volume-high-symbolic",
    }
}

/// How wide the battery is drawn in the bar, wider than an icon as the Mac's is, and its body.
const BATTERY_GLYPH: i32 = 27;
const BATTERY_BODY: (f64, f64) = (23.5, 11.5);
/// The charge at which the battery, running on it, is drawn red.
const BATTERY_LOW: u8 = 10;

/// How much of the battery's body is filled, and in which colour other than the bar's ink:
/// yellow in Low Power Mode and red when low, as the Mac's.
fn battery_fill(battery: Battery, low_power: bool) -> (f64, Option<Rgb>) {
    let color = if low_power {
        Some(crate::fileinfo::YELLOW)
    } else if battery.percent <= BATTERY_LOW && !battery.adapter {
        Some(crate::fileinfo::RED)
    } else {
        None
    };
    (f64::from(battery.percent.max(4)) / 100.0, color)
}

/// The Mac's battery: an outlined body with its terminal, filled to the charge, with a bolt
/// cut into it while it charges and a plug while it is on the adapter and not.
fn draw_battery(cr: &Context, x: f64, center: f64, battery: Battery, low_power: bool, ink: Rgb) {
    let (width, height) = BATTERY_BODY;
    let top = (center - height / 2.0).round();
    let (fill, color) = battery_fill(battery, low_power);
    cr.save().ok();
    cr.push_group();
    cr.set_source_rgba(ink.0, ink.1, ink.2, 0.45);
    cr.set_line_width(1.0);
    text::rounded_rectangle(cr, x + 0.5, top + 0.5, width - 1.0, height - 1.0, 3.5);
    let _ = cr.stroke();
    text::rounded_rectangle(cr, x + width + 0.5, top + height / 2.0 - 2.0, 1.75, 4.0, 0.9);
    let _ = cr.fill();
    let (r, g, b) = color.unwrap_or(ink);
    cr.set_source_rgb(r, g, b);
    text::rounded_rectangle(cr, x + 2.0, top + 2.0, (width - 4.0) * fill, height - 4.0, 1.75);
    let _ = cr.fill();
    let (mid_x, mid_y) = (x + width / 2.0, top + height / 2.0);
    let symbol: Option<fn(&Context, f64, f64)> = if battery.charging {
        Some(bolt_path)
    } else if battery.adapter {
        Some(plug_path)
    } else {
        None
    };
    if let Some(symbol) = symbol {
        // Cut out a little wider than drawn, so that it stands apart from the fill.
        cr.set_operator(cairo::Operator::Clear);
        symbol(cr, mid_x, mid_y);
        cr.set_line_width(2.5);
        cr.set_line_join(cairo::LineJoin::Round);
        let _ = cr.stroke_preserve();
        let _ = cr.fill();
        cr.set_operator(cairo::Operator::Over);
        cr.set_source_rgb(ink.0, ink.1, ink.2);
        symbol(cr, mid_x, mid_y);
        let _ = cr.fill();
    }
    let _ = cr.pop_group_to_source();
    let _ = cr.paint();
    cr.restore().ok();
}

/// A lightning bolt around (`x`, `y`), as the charging battery has.
fn bolt_path(cr: &Context, x: f64, y: f64) {
    cr.new_path();
    for (index, (dx, dy)) in [(1.4, -5.5), (-3.4, 0.9), (-0.3, 0.9), (-1.4, 5.5), (3.4, -0.9), (0.3, -0.9)].into_iter().enumerate() {
        if index == 0 {
            cr.move_to(x + dx, y + dy);
        } else {
            cr.line_to(x + dx, y + dy);
        }
    }
    cr.close_path();
}

/// A plug with its two pins around (`x`, `y`), as the battery has on the adapter, not charging.
fn plug_path(cr: &Context, x: f64, y: f64) {
    cr.new_path();
    text::rounded_rectangle(cr, x - 3.0, y - 2.0, 6.0, 4.0, 1.2);
    cr.rectangle(x - 2.25, y - 4.75, 1.2, 2.75);
    cr.rectangle(x + 1.05, y - 4.75, 1.2, 2.75);
    cr.rectangle(x - 0.6, y + 2.0, 1.2, 2.75);
}

pub(crate) fn network_icon(network: &Network) -> &'static str {
    match (network.connected, network.wireless) {
        (false, _) => "network-offline-symbolic",
        (true, true) => "network-wireless-signal-good-symbolic",
        (true, false) => "network-wired-symbolic",
    }
}

/// Is `point` inside the triangle `a`, `b`, `c`?
fn in_triangle(
    point: Point<i32, Logical>,
    a: Point<i32, Logical>,
    b: Point<i32, Logical>,
    c: Point<i32, Logical>,
) -> bool {
    let side = |p: Point<i32, Logical>, q: Point<i32, Logical>, r: Point<i32, Logical>| {
        i64::from(p.x - r.x) * i64::from(q.y - r.y) - i64::from(q.x - r.x) * i64::from(p.y - r.y)
    };
    let (d1, d2, d3) = (side(point, a, b), side(point, b, c), side(point, c, a));
    let negative = d1 < 0 || d2 < 0 || d3 < 0;
    let positive = d1 > 0 || d2 > 0 || d3 > 0;
    !(negative && positive)
}

/// Every entry that can be chosen, with the way to it, for the Help menu's search.
fn searchable(menus: &[(String, Vec<Entry>)]) -> Vec<Entry> {
    fn walk(entries: &[Entry], path: &str, found: &mut Vec<Entry>) {
        for entry in entries {
            if entry.separator || entry.search {
                continue;
            }
            let here = format!("{path} › {}", entry.label);
            if entry.children.is_empty() {
                if entry.command.is_some() {
                    found.push(Entry {
                        label: here,
                        ..entry.clone()
                    });
                }
            } else {
                walk(&entry.children, &here, found);
            }
        }
    }
    let mut found = Vec::new();
    for (title, entries) in menus {
        walk(entries, title, &mut found);
    }
    found
}

impl MenuBar {
    fn icon(
        &mut self,
        key: &str,
        name: &str,
        theme_path: &str,
        pixmap: Option<&(i32, i32, Vec<u8>)>,
        tint: Rgb,
    ) -> Option<ImageSurface> {
        let cache_key = format!("{key}|{name}|{tint:?}|{}", text::picture_scale());
        if let Some(icon) = self.icons.get(&cache_key) {
            return icon.clone();
        }
        let waits = text::icon_waits();
        let icon = (!name.is_empty())
            .then(|| text::named_icon(name, theme_path, STATUS_ICON, tint))
            .flatten()
            .or_else(|| {
                let (width, height, argb) = pixmap?;
                text::pixmap_icon(*width, *height, argb)
            });
        // One not found is looked for again as the bar is next drawn, rather than left out
        // until the program changes it, which an input method may never do.
        let found = text::icon_waits() == waits;
        if icon.is_some() && found {
            self.icons.insert(cache_key, icon.clone());
        }
        // Still a place to click for its menu, not a gap, while its own cannot be shown.
        icon.or_else(|| found.then(|| text::named_icon(FALLBACK_STATUS_ICON, "", STATUS_ICON, tint)).flatten())
    }

    /// The network item's menu: what the connection is, and its address.
    fn network_entries(&self) -> Vec<Entry> {
        match &self.network {
            Some(network) => {
                let kind = if network.wireless { "Wi-Fi" } else { "乙太網路" };
                let state = if network.connected {
                    "已連線"
                } else {
                    "未連線"
                };
                let mut entries = vec![
                    Entry::note(format!("{kind}：{state}")),
                    Entry::note(network.interface.clone()),
                ];
                if let Some(address) = network.address {
                    entries.push(Entry::note(format!("IP 位址 {address}")));
                }
                entries
            }
            None => Vec::new(),
        }
    }

    /// The battery item's menu, as the Mac's: its charge, the power source and the time left,
    /// Low Power Mode, the applications using significant energy, and the battery's settings.
    fn battery_entries(&self) -> Vec<Entry> {
        let Some(battery) = self.battery else {
            return Vec::new();
        };
        let source = if battery.adapter { "電源轉接器" } else { "電池" };
        // Held below full on the adapter, it says so, and until when, as the Mac's does.
        let held = self.charge_note.as_ref().filter(|_| battery.adapter && !battery.charging);
        let time = if held.is_some() { "已暫停充電".to_string() } else { crate::power::time_left_text(&battery) };
        let mut entries = vec![
            Entry::note("電池").shortcut(&format!("{}%", battery.percent)),
            Entry::note(format!("電源：{source}")),
            Entry::note(time),
        ];
        entries.extend(self.charge_note.clone().filter(|_| battery.adapter).map(Entry::note));
        entries.extend([
            Entry::separator(),
            Entry::item("低耗電模式", Command::LowPower(!self.low_power)).checked(self.low_power),
            Entry::separator(),
            Entry::note("大量耗用電量的 App"),
        ]);
        let busy = crate::power::busy_apps();
        if busy.is_empty() {
            entries.push(Entry::note("沒有大量耗用電量的 App"));
        }
        // Each opens 工作管理員, as the Mac's opens Activity Monitor.
        entries.extend(busy.into_iter().map(|app| Entry::item(app, Command::Spawn("nekoland-tasks".into()))));
        entries.extend([Entry::separator(), Entry::item("電池設定⋯", Command::SettingsPage("電源"))]);
        entries
    }

    /// Collects screen-recording state updated by the background watcher every `RECORDING_POLL`.
    fn poll_recording(&mut self) {
        let now = Instant::now();
        if self.recording_watch.updates.is_none()
            && self.recording_watch.retry_after.is_none_or(|at| now >= at)
        {
            match RecordingWatcher::spawn() {
                Some(rx) => {
                    self.recording_watch.updates = Some(rx);
                    self.recording_watch.retry_after = None;
                }
                None => self.recording_watch.retry_after = Some(now + WORKER_RETRY),
            }
        }
        let mut disconnected = false;
        if let Some(updates) = self.recording_watch.updates.as_ref() {
            loop {
                match updates.try_recv() {
                    Ok(recording) => {
                        if recording != self.recording {
                            self.recording = recording;
                            self.items_revision += 1;
                        }
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        disconnected = true;
                        break;
                    }
                }
            }
        }
        if disconnected {
            self.recording_watch.updates = None;
            self.recording_watch.retry_after = Some(now + WORKER_RETRY);
        }
    }

    /// Asks again for the menus of each program on the bus named `bus_name`, which changed.
    fn ask_menus_again(&self, bus_name: &str) {
        let addresses: Vec<AppMenuAddress> = self
            .addresses
            .values()
            .chain(self.x11_addresses.values())
            .filter(|address| match address {
                AppMenuAddress::Dbusmenu { bus, .. } | AppMenuAddress::Gtk { bus, .. } => *bus == bus_name,
            })
            .cloned()
            .collect();
        if let Some(bus) = &self.bus {
            for address in addresses {
                bus.send(Request::AppMenus(address));
            }
        }
    }

    /// Lays the bar out and draws it, its text for a `dark` background, on glass when it has
    /// a `background`.
    fn draw_bar(
        &mut self,
        width: i32,
        titles: Vec<(Source, Option<String>)>,
        clock: &Face,
        (dark, background): (bool, bool),
        config: &config::Config,
    ) {
        let colors = colors(dark);
        let open = self.menu().and_then(|open| open.title);

        let Ok(mut surface) = text::canvas(width.max(1), MENU_BAR_HEIGHT) else {
            return;
        };
        let Ok(cr) = Context::new(&surface) else {
            return;
        };
        if background {
            let (r, g, b, a) = crate::glass::tint(dark, Tier::Bar);
            cr.set_source_rgba(r, g, b, a);
            let _ = cr.paint();
        }

        self.draw_titles(&cr, titles, open, &colors);
        let mut right = self.draw_clock_side(&cr, (width, open), clock, dark, &colors, config);

        let clock_font = font("Medium", 10.0);
        let slot = STATUS_ICON + config.menu_bar_spacing.min(32) as i32;
        let icons = self.status_icons(config);
        // Those that move go in the order they were left in, the ones not in it on the left.
        let order = self.reorder.as_ref().map_or(&config.menu_bar_order, |drag| &drag.order);
        let (fixed, mut moving): (Vec<Icon>, Vec<Icon>) =
            icons.into_iter().partition(|icon| self.order_name(&icon.0).is_none());
        moving.sort_by_key(|icon| {
            let name = self.order_name(&icon.0);
            let rank = name.as_ref().and_then(|name| order.iter().position(|placed| placed == name));
            // An input method not yet placed starts at the right, by the control centre, where
            // Windows and the Mac have theirs.
            let input_method = name.is_some_and(|name| {
                let name = name.to_ascii_lowercase();
                name.starts_with("item:fcitx") || name.starts_with("item:ibus")
            });
            (if rank.is_some() { 1 } else if input_method { 0 } else { 2 }, std::cmp::Reverse(rank))
        });
        let fixed_count = fixed.len();
        // The left and right ends of the icons that move.
        let mut region = (right, right);
        let mut placed = Vec::new();
        for (index, icon) in fixed.into_iter().chain(moving).enumerate() {
            if index == fixed_count {
                region.1 = right;
            }
            // The battery's percentage, when shown, goes before its icon, in the clock's type.
            let percent = self
                .battery
                .filter(|_| icon.0 == Source::Battery && config.menu_bar_battery_percent)
                .map(|battery| format!("{}%", battery.percent));
            let label_width = match &icon.0 {
                Source::Stats(View::Module(module)) => self.stats.item_width(*module, config) - STATUS_ICON,
                Source::Stats(View::Summary) => self.stats.combined_width(config) - STATUS_ICON,
                // The battery is wider than an icon, and the room for it goes with its percentage.
                Source::Battery => {
                    BATTERY_GLYPH - STATUS_ICON + percent.as_ref().map_or(0, |percent| text_size(percent, &clock_font).0 + 4)
                }
                _ => percent.as_ref().map_or(0, |percent| text_size(percent, &clock_font).0 + 4),
            };
            let rect = Rectangle::new(
                (right - slot - label_width, 0).into(),
                (slot + label_width, MENU_BAR_HEIGHT).into(),
            );
            right = rect.loc.x;
            placed.push((icon, rect, percent, label_width));
        }
        region.0 = right;

        self.draw_status_icons(&cr, placed, (width, region, slot), open, &colors, config);
        drop(cr);
        // A reading that slides in asks for the bar many times a second, and most of those
        // come out as the picture before: that one stays, and the display has nothing new.
        let hash = text::pixels_hash(&mut surface);
        if hash.is_some() && hash == self.picture_hash && self.picture.is_some() {
            return;
        }
        self.picture_hash = hash;
        self.picture = text::picture(surface);
    }

    /// Draws the bar's left side, the mark and then the application's menus, the one `open`
    /// lit, and keeps where each is.
    fn draw_titles(
        &mut self,
        cr: &Context,
        titles: Vec<(Source, Option<String>)>,
        open: Option<usize>,
        colors: &Colors,
    ) {
        let title_font = font("Medium", 10.0);
        let app_font = font("Bold", 10.0);
        let center = f64::from(MENU_BAR_HEIGHT) / 2.0;
        // Left: the mark, then the application's menus.
        self.titles.clear();
        let mut x = 8;
        for (source, label) in titles {
            let font = if source == Source::App {
                &app_font
            } else {
                &title_font
            };
            let content = label
                .as_deref()
                .map_or(LOGO as i32, |label| text_size(label, font).0);
            let rect = Rectangle::new(
                (x, 0).into(),
                (content + TITLE_PADDING * 2, MENU_BAR_HEIGHT).into(),
            );
            let lit = open == Some(self.titles.len());
            if lit {
                highlight(cr, rect, colors);
            }
            let color = if lit { colors.on_ink } else { colors.ink };
            match &label {
                None => draw_logo(cr, f64::from(x + TITLE_PADDING), center - LOGO / 2.0, color),
                Some(label) => show_text(cr, label, font, f64::from(x + TITLE_PADDING), center, color),
            }
            self.titles.push(Title { rect, source });
            x += rect.size.w;
        }
    }

    /// Draws the bar's right end, from the edge in: the bell, the clock and the island, and
    /// keeps where each is. Returns where the system's items begin, on their right.
    fn draw_clock_side(
        &mut self,
        cr: &Context,
        (width, open): (i32, Option<usize>),
        clock: &Face,
        dark: bool,
        colors: &Colors,
        config: &config::Config,
    ) -> i32 {
        let center = f64::from(MENU_BAR_HEIGHT) / 2.0;
        // Right, from the edge in: the bell, the clock, the system's items, then the programs'.
        let slot = STATUS_ICON + config.menu_bar_spacing.min(32) as i32;
        let icon_at = |side| f64::from(side - STATUS_ICON) / 2.0;
        // The bell is what lights while the Notification Center is open, not the clock.
        let bell_rect = Rectangle::new((width - CLOCK_PADDING - slot, 0).into(), (slot, MENU_BAR_HEIGHT).into());
        let bell_lit = self.notification_center().is_some();
        if bell_lit {
            highlight(cr, bell_rect, colors);
        }
        crate::notification_center::draw_bar_icon(
            cr,
            f64::from(bell_rect.loc.x) + icon_at(slot),
            icon_at(MENU_BAR_HEIGHT),
            f64::from(STATUS_ICON),
            if bell_lit { colors.on_ink } else { colors.ink },
        );
        self.titles.push(Title {
            rect: bell_rect,
            source: Source::Notifications,
        });
        let clock_font = font("Medium", 10.0);
        let glyph_room = clock.glyph_day.map_or(0, |_| GLYPH_WIDTH + GLYPH_GAP);
        let clock_width = glyph_room + text_size(&clock.text, &clock_font).0;
        let mut right = bell_rect.loc.x - CLOCK_PADDING - clock_width;
        let clock_rect = Rectangle::new(
            (right - CLOCK_PADDING, 0).into(),
            (clock_width + CLOCK_PADDING * 2, MENU_BAR_HEIGHT).into(),
        );
        // The flash lights the clock as an open menu's title is lit.
        let clock_lit = open == Some(self.titles.len()) || self.clock_panel().is_some() || clock.flash;
        if clock_lit {
            highlight(cr, clock_rect, colors);
        } else if config.clock_style != config::ClockStyle::Plain {
            let y = f64::from((MENU_BAR_HEIGHT - TITLE_HIGHLIGHT_HEIGHT) / 2);
            let (x, w, h) = (f64::from(clock_rect.loc.x), f64::from(clock_rect.size.w), f64::from(TITLE_HIGHLIGHT_HEIGHT));
            if config.clock_style == config::ClockStyle::Opaque {
                text::rounded_rectangle(cr, x, y, w, h, f64::from(crate::radius::INNER));
                cr.set_source_rgba(colors.ink.0, colors.ink.1, colors.ink.2, CLOCK_FILL_ALPHA);
                let _ = cr.fill();
            } else {
                text::rounded_rectangle(cr, x + 0.5, y + 0.5, w - 1.0, h - 1.0, f64::from(crate::radius::INNER) - 0.5);
                cr.set_source_rgba(colors.ink.0, colors.ink.1, colors.ink.2, CLOCK_OUTLINE_ALPHA);
                cr.set_line_width(1.0);
                let _ = cr.stroke();
            }
        }
        let clock_ink = if clock_lit { colors.on_ink } else { colors.ink };
        if let Some(day) = clock.glyph_day {
            crate::clockbar::draw_glyph(cr, f64::from(right), center, day, clock_ink);
        }
        show_text(cr, &clock.text, &clock_font, f64::from(right + glyph_room), center, clock_ink);
        self.titles.push(Title {
            rect: clock_rect,
            source: Source::Clock,
        });
        right -= CLOCK_PADDING;
        let island = self.stretch_island(config.animations);
        if island >= 1.0 {
            let rect = crate::island::pill(right, island);
            crate::island::draw_pill(cr, rect, self.island_uses(), (self.island().is_some(), dark));
            self.titles.push(Title { rect, source: Source::Island });
            right = rect.loc.x;
        }
        right
    }

    /// The items the bar shows right of the menus, the system's first and the programs' after.
    fn status_icons(&self, config: &config::Config) -> Vec<Icon> {
        let mut icons: Vec<Icon> = vec![(Source::Control, String::new(), String::new(), String::new(), None)];
        if self.recording {
            icons.push((
                Source::Recording,
                "recording".into(),
                "media-playback-stop-symbolic".into(),
                String::new(),
                None,
            ));
        }
        if self.battery.is_some() && config.menu_bar_battery {
            icons.push((Source::Battery, "battery".into(), String::new(), String::new(), None));
        }
        if let Some(network) = self.network.as_ref().filter(|_| config.menu_bar_network) {
            icons.push((
                Source::Network,
                "network".into(),
                network_icon(network).into(),
                String::new(),
                None,
            ));
        }
        if let Some(tunnels) = self.vpn.as_ref().filter(|tunnels| config.menu_bar_vpn && !tunnels.is_empty()) {
            icons.push((Source::Vpn, "vpn".into(), crate::vpn::icon(tunnels).into(), String::new(), None));
        }
        if let Some(volume) = self.sound.filter(|_| config.menu_bar_sound) {
            icons.push((
                Source::Sound,
                "sound".into(),
                sound_icon(volume).into(),
                String::new(),
                None,
            ));
        }
        // Placed from the right, so the first reading ends up leftmost, as Stats has them.
        let modules = self.stats.shown(config);
        let views: Vec<View> = if (config.stats_combined || !config.stats_text.is_empty()) && !modules.is_empty() {
            vec![View::Summary]
        } else {
            modules.into_iter().map(View::Module).collect()
        };
        for view in views.into_iter().rev() {
            icons.push((Source::Stats(view), view.order_name().into(), String::new(), String::new(), None));
        }
        icons.extend(self.items.iter().filter(|item| !item.passive).cloned().map(|item| {
            (
                Source::Status(item.key.clone()),
                item.key,
                item.icon_name,
                item.icon_theme_path,
                item.pixmap,
            )
        }));
        icons
    }

    /// Draws the system's and the programs' items where they were `placed`, those that move
    /// sliding within `region` to their places, and keeps where each is.
    fn draw_status_icons(
        &mut self,
        cr: &Context,
        placed: Vec<Placed>,
        (width, region, slot): (i32, (i32, i32), i32),
        open: Option<usize>,
        colors: &Colors,
        config: &config::Config,
    ) {
        let center = f64::from(MENU_BAR_HEIGHT) / 2.0;
        let clock_font = font("Medium", 10.0);
        let icon_at = |side| f64::from(side - STATUS_ICON) / 2.0;
        let now = Instant::now();
        // A frame late by much is not taken as a jump.
        let seconds = now.duration_since(self.slid).as_secs_f64().min(0.05);
        self.slid = now;
        let sliding = self.reorder.is_some() || !self.slides.is_empty();
        let mut moved = false;
        let first = self.titles.len();
        self.titles
            .extend(placed.iter().map(|((source, ..), rect, ..)| Title { rect: *rect, source: source.clone() }));
        // The one dragged goes over those it passes.
        let dragged = self.reorder.as_ref().map(|drag| drag.name.clone());
        let mut placed: Vec<_> = placed.into_iter().enumerate().collect();
        placed.sort_by_key(|(_, ((source, ..), ..))| dragged.is_some() && self.order_name(source) == dragged);
        for (index, ((source, key, name, theme_path, pixmap), rect, percent, label_width)) in placed {
            let shift = match self.order_name(&source).filter(|_| sliding) {
                Some(order_name) => self.slide(order_name, rect, width, region, seconds, config.animations),
                None => 0.0,
            };
            moved |= shift != 0.0;
            cr.save().ok();
            cr.translate(shift, 0.0);
            let base = slot;
            let lit = open == Some(first + index)
                || (source == Source::Control && self.control().is_some())
                || (source == Source::Sound && self.sound_panel().is_some())
                || matches!(source, Source::Stats(view) if self.stats_panel().is_some_and(|open| view.owns(open.view)));
            if lit {
                highlight(cr, rect, colors);
            }
            let tint = if lit { colors.on_ink } else { colors.ink };
            if let Some(percent) = &percent {
                let at = f64::from(rect.loc.x + (base - STATUS_ICON) / 2);
                show_text(cr, percent, &clock_font, at, center, tint);
            }
            let (icon_x, icon_y) = (f64::from(rect.loc.x) + icon_at(rect.size.w), icon_at(MENU_BAR_HEIGHT));
            if source == Source::Control {
                control::draw_bar_icon(cr, icon_x, icon_y, f64::from(STATUS_ICON), tint);
            } else if let Source::Stats(View::Module(module)) = source {
                self.stats.draw_item(cr, module, rect, tint, config);
            } else if source == Source::Stats(View::Summary) {
                self.stats.draw_combined(cr, rect, tint, config);
            } else if let Some(battery) = self.battery.filter(|_| source == Source::Battery) {
                let x = rect.loc.x + rect.size.w - (base - STATUS_ICON) / 2 - BATTERY_GLYPH;
                draw_battery(cr, f64::from(x), center, battery, self.low_power, tint);
            } else if let Some(icon) = self.icon(&key, &name, &theme_path, pixmap.as_ref(), tint) {
                let (w, h) = text::points(&icon);
                let scale = f64::from(STATUS_ICON) / w.max(h).max(1.0);
                cr.save().ok();
                cr.translate(
                    f64::from(rect.loc.x + label_width + (base - STATUS_ICON) / 2),
                    f64::from((MENU_BAR_HEIGHT - STATUS_ICON) / 2),
                );
                cr.scale(scale, scale);
                let _ = cr.set_source_surface(&icon, 0.0, 0.0);
                let _ = cr.paint();
                cr.restore().ok();
            }
            cr.restore().ok();
        }
        if self.reorder.is_none() && !moved {
            self.slides.clear();
        }
    }

    /// What the order of the bar's icons calls one that Ctrl and a drag move; none for one
    /// that stays put.
    fn order_name(&self, source: &Source) -> Option<String> {
        Some(match source {
            Source::Battery => "battery".into(),
            Source::Network => "network".into(),
            Source::Vpn => "vpn".into(),
            Source::Sound => "sound".into(),
            Source::Stats(view) => view.order_name().into(),
            // Its key names it only while the program runs.
            Source::Status(key) => match self.items.iter().find(|item| item.key == *key && !item.id.is_empty()) {
                Some(item) => format!("item:{}", item.id),
                None => key.clone(),
            },
            _ => return None,
        })
    }

    /// The icons that move, by name, left to right, where the bar last put them.
    fn movable_titles(&self) -> Vec<(String, Rectangle<i32, Logical>)> {
        let mut found: Vec<_> = self
            .titles
            .iter()
            .filter_map(|title| Some((self.order_name(&title.source)?, title.rect)))
            .collect();
        found.sort_by_key(|(_, rect)| rect.loc.x);
        found
    }

    /// How far from its place at `rect` the icon `name` is drawn, `seconds` on: the one
    /// dragged under the pointer, kept within the `region` of those that move, and the others
    /// sliding to where they now go.
    fn slide(
        &mut self,
        name: String,
        rect: Rectangle<i32, Logical>,
        width: i32,
        region: (i32, i32),
        seconds: f64,
        animate: bool,
    ) -> f64 {
        let goal = f64::from(rect.loc.x - width);
        let held = self.reorder.as_ref().filter(|drag| drag.name == name);
        let (x, speed) = self.slides.entry(name).or_insert((goal, 0.0));
        if let Some(drag) = held {
            let (left, right) = (f64::from(region.0 - width), f64::from(region.1 - rect.size.w - width));
            *x = (drag.pointer - drag.grab).clamp(left, right);
            *speed = 0.0;
        } else {
            if animate {
                crate::motion::settle(x, speed, goal, ICON_SLIDE_RATE, seconds);
            }
            if !animate || ((*x - goal).abs() < 0.3 && speed.abs() < 1.0) {
                (*x, *speed) = (goal, 0.0);
            }
        }
        *x - goal
    }

    /// The pointer dragging an icon is at `x` on a bar `width` wide: the icon follows it, and
    /// goes to the place among the others nearest where it is.
    fn reorder_to(&mut self, x: f64, width: i32) {
        let titles = self.movable_titles();
        let Some(drag) = self.reorder.as_mut() else {
            return;
        };
        drag.pointer = x - f64::from(width);
        let Some(dragged) = titles.iter().find(|(name, _)| *name == drag.name).map(|(_, rect)| rect.size.w) else {
            return;
        };
        let right = titles.iter().map(|(_, rect)| rect.loc.x + rect.size.w).max().unwrap_or(0);
        let others: Vec<&(String, Rectangle<i32, Logical>)> =
            titles.iter().filter(|(name, _)| *name != drag.name).collect();
        let widths: Vec<i32> = others.iter().map(|(_, rect)| rect.size.w).collect();
        let slot = reorder_slot(&widths, dragged, right, x - drag.grab);
        let mut order: Vec<String> = others.into_iter().map(|(name, _)| name.clone()).collect();
        order.insert(slot, drag.name.clone());
        drag.order = order;
    }

    /// Where a menu of these entries goes and where each entry is in it: under a title of
    /// the bar, or beside the row of another menu.
    fn place_menu(
        entries: &[Entry],
        anchor: Rectangle<i32, Logical>,
        beside: bool,
        output: Size<i32, Logical>,
    ) -> (Rectangle<i32, Logical>, Vec<Rectangle<i32, Logical>>) {
        let label_font = font("", MENU_POINTS);
        let widest = entries
            .iter()
            .map(|entry| {
                let label = text_size(&entry.label, &label_font).0;
                let trailing = if !entry.children.is_empty() {
                    24
                } else if entry.shortcut.is_empty() {
                    0
                } else {
                    24 + text_size(&entry.shortcut, &label_font).0
                };
                label + trailing
            })
            .max()
            .unwrap_or(0);
        let width = (widest + CHECK_COLUMN + MENU_PADDING * 2 + 16).max(MENU_MIN_WIDTH);

        let mut rows = Vec::with_capacity(entries.len());
        let mut y = MENU_PADDING;
        for entry in entries {
            let height = match (entry.separator, entry.search) {
                (true, _) => SEPARATOR_HEIGHT,
                (_, true) => SEARCH_HEIGHT,
                _ => ROW_HEIGHT,
            };
            rows.push(Rectangle::new(
                (MENU_PADDING, y).into(),
                (width - MENU_PADDING * 2, height).into(),
            ));
            y += height;
        }
        let height = y + MENU_PADDING;
        let (x, top) = if beside {
            let right = anchor.loc.x + anchor.size.w + MENU_PADDING - SUBMENU_OVERLAP;
            // On the right if it fits there, else on the left.
            let x = if right + width <= output.w - 6 {
                right
            } else {
                anchor.loc.x - MENU_PADDING + SUBMENU_OVERLAP - width
            };
            (x, anchor.loc.y - MENU_PADDING)
        } else {
            (anchor.loc.x, MENU_BAR_HEIGHT + GAP_BELOW_BAR)
        };
        let x = x.min(output.w - width - 6).max(6);
        let top = top
            .min(output.h - height - 6)
            .max(MENU_BAR_HEIGHT + GAP_BELOW_BAR);
        let rect = Rectangle::new((x, top).into(), (width, height).into());
        let rows = rows
            .into_iter()
            .map(|row| Rectangle::new(row.loc + rect.loc, row.size))
            .collect();
        (rect, rows)
    }

    fn draw_menu(dark: bool, level: &mut Level) {
        let colors = colors(dark);
        let key = (level.highlighted, dark);
        if level.drawn == Some(key) && level.picture.is_some() {
            return;
        }
        level.drawn = Some(key);
        let waits = text::icon_waits();
        let size: Size<i32, Logical> = level.rect.size;
        let Some((surface, cr)) = crate::control::draw_panel(size.w, size.h, dark, MENU_RADIUS) else {
            return;
        };

        let label_font = font("", MENU_POINTS);
        let indent = f64::from(CHECK_COLUMN);
        for (index, (entry, row)) in level.entries.iter().zip(&level.rows).enumerate() {
            let local = Rectangle::<i32, Logical>::new(row.loc - level.rect.loc, row.size);
            let (x, y, w, h) = (
                f64::from(local.loc.x),
                f64::from(local.loc.y),
                f64::from(local.size.w),
                f64::from(local.size.h),
            );
            let center = y + h / 2.0;
            if entry.separator {
                cr.set_source_rgba(colors.ink.0, colors.ink.1, colors.ink.2, 0.12);
                cr.rectangle(x + 4.0, center, w - 8.0, 1.0);
                let _ = cr.fill();
                continue;
            }
            if entry.search {
                let field = f64::from(FIELD_HEIGHT);
                draw_field(&cr, (x, y + 2.0, w, field), &colors);
                let center = y + 2.0 + field / 2.0;
                let (text, color) = if entry.label.is_empty() {
                    ("搜尋", colors.ink_3)
                } else {
                    (entry.label.as_str(), colors.ink)
                };
                show_text(&cr, text, &label_font, x + 12.0, center, color);
                if !entry.label.is_empty() {
                    // The caret, after what was typed.
                    let typed = text_size(&entry.label, &label_font).0;
                    cr.set_source_rgb(colors.ink.0, colors.ink.1, colors.ink.2);
                    cr.rectangle(x + 13.0 + f64::from(typed), center - 8.0, 1.0, 16.0);
                    let _ = cr.fill();
                }
                continue;
            }
            let lit = level.highlighted == Some(index);
            if lit {
                text::rounded_rectangle(&cr, x, y, w, h, f64::from(crate::radius::INNER));
                cr.set_source_rgb(colors.ink.0, colors.ink.1, colors.ink.2);
                let _ = cr.fill();
            }
            let color = match (lit, entry.enabled) {
                (true, _) => colors.on_ink,
                (false, true) => colors.ink,
                (false, false) => colors.ink_3,
            };
            if entry.checked == Some(true) {
                // The same mark GTK's menus show, from shell/gtk/nekoland.css.
                if let Some(mark) = text::named_icon("nekoland-check-symbolic", "", CHECK_MARK, color) {
                    let _ = cr.set_source_surface(&mark, x + f64::from(CHECK_INSET), center - f64::from(CHECK_MARK) / 2.0);
                    let _ = cr.paint();
                }
            } else if let Some(icon) = entry
                .icon
                .iter()
                .find_map(|name| text::named_icon(name, "", 16, color))
            {
                let _ = cr.set_source_surface(&icon, x + 3.0, center - 8.0);
                let _ = cr.paint();
            }
            show_text(&cr, &entry.label, &label_font, x + indent, center, color);
            let trailing_color = if lit { colors.on_ink } else { colors.ink_3 };
            if !entry.children.is_empty() {
                // The same arrow GTK's menus show, from shell/gtk/nekoland.css.
                if let Some(arrow) = text::named_icon("nekoland-submenu-symbolic", "", 16, trailing_color) {
                    let _ = cr.set_source_surface(&arrow, x + w - 22.0, center - 8.0);
                    let _ = cr.paint();
                }
            } else if !entry.shortcut.is_empty() {
                let width = text_size(&entry.shortcut, &label_font).0;
                show_text(
                    &cr,
                    &entry.shortcut,
                    &label_font,
                    x + w - 10.0 - f64::from(width),
                    center,
                    trailing_color,
                );
            }
        }
        drop(cr);
        level.picture = text::picture(surface);
        if text::icon_waits() != waits {
            level.drawn = None;
        }
    }
}

impl Nekoland {
    /// The main display, where the Dock, the desktop's icons and the overview are.
    pub(crate) fn output_area(&self) -> Option<Rectangle<i32, Logical>> {
        let output = self.space.outputs().next()?;
        self.space.output_geometry(output)
    }

    /// The display whose bar is the one to use, as on the Mac: that of the window last given
    /// the keyboard, or of the bar last clicked. Its menus and panels open there.
    fn bar_output(&self) -> Option<Output> {
        let named = self.menu_bar.display.as_deref();
        self.space
            .outputs()
            .find(|output| Some(output.name().as_str()) == named)
            .or_else(|| self.space.outputs().next())
            .cloned()
    }

    pub(crate) fn bar_area(&self) -> Option<Rectangle<i32, Logical>> {
        self.space.output_geometry(&self.bar_output()?)
    }

    /// Makes the bar of the display clicked at `pos` the one to use, if it is another's.
    pub fn menu_bar_claim(&mut self, pos: Point<f64, Logical>) {
        let Some(output) = self.space.output_under(pos).next().cloned() else {
            return;
        };
        let Some(area) = self.space.output_geometry(&output) else {
            return;
        };
        if pos.y >= f64::from(area.loc.y + MENU_BAR_HEIGHT) || Some(&output) == self.bar_output().as_ref() {
            return;
        }
        self.close_menu();
        self.menu_bar.display = Some(output.name());
        self.refresh_menu_bar();
    }

    /// The active application: its ID and the name it goes by.
    fn active_app(&mut self) -> Option<(String, String)> {
        let window = self.focused_window().filter(is_managed)?;
        let (_, app_id) = window_names(&window);
        // The launcher is the system's, not an application of its own.
        if app_id.is_empty() || app_id == LAUNCHER_APP_ID {
            return None;
        }
        let name = self
            .apps
            .info(&app_id)
            .name
            .clone()
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| app_id.rsplit('.').next().unwrap_or(&app_id).to_string());
        Some((app_id, name))
    }

    /// Where the active window's own menus are, if it said; for a dialog that did not,
    /// where another window of its program said, as the Mac keeps an application's menus.
    fn active_address(&self) -> Option<AppMenuAddress> {
        let focused = self.focused_window()?;
        let address_of = |window: &Window| match window.x11_surface() {
            Some(surface) => self.menu_bar.x11_addresses.get(&surface.window_id()).cloned(),
            None => window
                .wl_surface()
                .and_then(|surface| self.menu_bar.addresses.get(&*surface).cloned()),
        };
        address_of(&focused).or_else(|| {
            let app_id = window_names(&focused).1;
            self.space
                .elements()
                .filter(|window| *window != &focused && window_names(window).1 == app_id)
                .find_map(address_of)
        })
    }

    /// The active window's own menus, if it has any.
    fn active_menus(&self) -> Vec<MenuEntry> {
        self.active_address()
            .and_then(|address| self.menu_bar.app_menus.get(&address).cloned())
            .unwrap_or_default()
    }

    pub(crate) fn app_windows(&self, app_id: &str) -> Vec<Window> {
        self.space
            .elements()
            .filter(|window| is_managed(window) && window_names(window).1 == app_id)
            .cloned()
            .collect()
    }

    /// A window said where its menus are.
    pub fn set_app_menu_address(&mut self, surface: &WlSurface, address: AppMenuAddress) {
        self.menu_bar.addresses.retain(|surface, _| surface.alive());
        self.menu_bar.addresses.insert(surface.clone(), address.clone());
        // The menus of windows gone go with them, or each program started leaves its own.
        let bar = &mut self.menu_bar;
        bar.app_menus.retain(|kept, _| {
            bar.addresses.values().chain(bar.x11_addresses.values()).any(|known| known == kept)
        });
        if let Some(bus) = &self.menu_bar.bus {
            bus.send(Request::AppMenus(address));
        }
    }

    /// Whether the desktop is dark, as the menu bar learned it.
    pub fn menu_bar_dark(&self) -> bool {
        self.menu_bar.dark
    }

    /// The bar as it was last drawn, for the overview to slide its content away.
    pub fn menu_bar_picture(&self) -> Option<&Picture> {
        self.menu_bar.picture.as_ref()
    }

    /// The bar's tint, which its content does not bring, when it has a background.
    pub fn menu_bar_tint(&self) -> Option<&Picture> {
        self.menu_bar.tint.as_ref().map(|(_, tint)| tint)
    }

    /// Whether the bar is there to see: not in the overview, nor over a fullscreen window.
    pub fn menu_bar_shown(&self) -> bool {
        self.overview.is_none() && self.fullscreen_window().is_none()
    }

    /// Whether the bar or an open menu is at a position, so that it is not a window's. A
    /// menu opened by a right click is there in the overview too, where the bar is not.
    pub fn menu_bar_covers(&self, pos: Point<f64, Logical>) -> bool {
        let Some(output) = self.bar_area() else {
            return false;
        };
        // A pinned panel only takes what is on it, so the windows under it keep working.
        let panel_takes_all = self.menu_bar.clock_panel().is_some() && !self.clock_panel_pinned();
        let on_pinned_panel = self.clock_panel_pinned()
            && self.local(pos).is_some_and(|local| self.clock_panel_holds(local));
        self.alert_shown()
            || self.menu_bar.menu().is_some()
            || (self.menu_bar_shown()
                && (self.menu_bar_panel_open()
                    || panel_takes_all
                    || on_pinned_panel
                    || pos.y < f64::from(output.loc.y + MENU_BAR_HEIGHT)))
    }

    /// Whether the control center, the Notification Center or a reading's panel is open.
    pub(crate) fn menu_bar_panel_open(&self) -> bool {
        self.menu_bar.control().is_some()
            || self.menu_bar.sound_panel().is_some()
            || self.menu_bar.island().is_some()
            || self.menu_bar.notification_center().is_some()
            || self.stats_panel_view().is_some()
    }

    /// Opens the clock's panel when the pointer comes to the clock, if the settings ask for it.
    fn open_clock_on_hover(&mut self, pos: Point<f64, Logical>) {
        if !(self.config.clock_open_on_hover && self.menu_bar.popup.is_none() && self.menu_bar_shown()) {
            return;
        }
        let Some(local) = self.local(pos) else {
            return;
        };
        if let Some(clock) = self.clock_title_rect().filter(|clock| clock.contains(local)) {
            self.toggle_clock_panel(clock);
        }
    }

    /// Where the clock is in the bar.
    pub(crate) fn clock_title_rect(&self) -> Option<Rectangle<i32, Logical>> {
        self.menu_bar
            .titles
            .iter()
            .find(|title| title.source == Source::Clock)
            .map(|title| title.rect)
    }

    /// The titles of the bar's left side for the active application.
    fn left_titles(&mut self) -> Vec<(Source, Option<String>)> {
        let mut titles = vec![(Source::System, None)];
        let Some((app_id, name)) = self.active_app() else {
            // The desktop in front, as the Finder: its Edit menu copies and pastes its files.
            if self.desktop_edit_targets().is_some() {
                titles.push((Source::Edit, Some("編輯".into())));
            }
            return titles;
        };
        titles.push((Source::App, Some(name)));
        let menus = self.active_menus();
        if menus.is_empty() {
            let actions = self.menu_bar.actions.get(&app_id).cloned().unwrap_or_default();
            if actions.iter().any(|action| action == "new-window") || self.focused_window().is_some() {
                titles.push((Source::File, Some("檔案".into())));
            }
            titles.push((Source::Edit, Some("編輯".into())));
            titles.push((Source::View, Some("顯示方式".into())));
            titles.push((Source::Window, Some("視窗".into())));
            titles.push((Source::Help, Some("輔助說明".into())));
            return titles;
        }
        // The program's menus, with Nekoland's Window menu before its Help, as on the Mac.
        let help = menus.iter().position(|menu| is_help(&menu.label));
        for (index, menu) in menus.iter().enumerate() {
            if Some(index) != help && !menu.separator {
                titles.push((Source::AppMenu(index), Some(menu.label.clone())));
            }
        }
        titles.push((Source::Window, Some("視窗".into())));
        match help {
            Some(index) => titles.push((Source::AppMenu(index), Some(menus[index].label.clone()))),
            None => titles.push((Source::Help, Some("輔助說明".into()))),
        }
        titles
    }

    /// Brings the bar and any open menu up to date before a frame.
    /// Whether the wallpaper is dark where the bar is over it, found again only when the
    /// wallpaper, how it is drawn or the output changes. Without a wallpaper, swaybg's black.
    fn wallpaper_dark_under_bar(&mut self, output: Size<i32, Logical>) -> bool {
        let key = (self.config.wallpaper.clone(), self.config.wallpaper_mode, output);
        if let Some((found, dark)) = &self.menu_bar.wallpaper_dark {
            if *found == key {
                return *dark;
            }
        }
        // Until the wallpaper is read, the bar stays as it was.
        let before = self.menu_bar.wallpaper_dark.as_ref().map_or(self.menu_bar.dark, |(_, dark)| *dark);
        let Some(path) = key.0.clone() else {
            self.menu_bar.wallpaper_dark = Some((key, true));
            return true;
        };
        let looked = match self.menu_bar.wallpaper_looked.take() {
            Some((looking, looked)) if looking == key => looked,
            _ => {
                let (send, looked) = std::sync::mpsc::channel();
                let mode = key.1;
                crate::stacks::on_the_picture_thread(move || {
                    let home = std::env::var("HOME").unwrap_or_default();
                    let path = path.replacen('~', &home, 1);
                    // A smaller copy is enough to tell light from dark.
                    let image = gdk_pixbuf::Pixbuf::file_info(&path).and_then(|(_, width, height)| {
                        let small = gdk_pixbuf::Pixbuf::from_file_at_scale(&path, 512, -1, true).ok()?;
                        Some((small, (width, height)))
                    });
                    let dark = image.map(|(image, original)| strip_is_dark(&image, original, mode, output));
                    if dark.is_none() {
                        tracing::warn!("{path}: could not read the wallpaper");
                    }
                    let _ = send.send(dark);
                });
                looked
            }
        };
        let dark = match looked.try_recv() {
            Ok(dark) => dark.unwrap_or(self.menu_bar.dark),
            Err(std::sync::mpsc::TryRecvError::Empty) => {
                self.menu_bar.wallpaper_looked = Some((key, looked));
                return before;
            }
            // Without the pictures' thread, it is never looked at.
            Err(std::sync::mpsc::TryRecvError::Disconnected) => before,
        };
        self.menu_bar.wallpaper_dark = Some((key, dark));
        dark
    }

    pub fn refresh_menu_bar(&mut self) {
        self.refresh_sharing();
        // The bar goes to the display of a window given the keyboard.
        let focused = self.focused_window().filter(is_managed);
        if focused != self.menu_bar.followed {
            if let Some(output) = focused.as_ref().and_then(|window| self.output_of(window)) {
                if self.menu_bar.display.as_ref() != Some(&output.name()) {
                    self.close_menu();
                    self.menu_bar.display = Some(output.name());
                }
            }
            self.menu_bar.followed = focused;
        }
        let Some(output) = self.bar_area() else {
            return;
        };
        let others: Vec<i32> = self
            .space
            .outputs()
            .filter_map(|other| self.space.output_geometry(other))
            .filter(|other| *other != output)
            .map(|other| other.size.w)
            .collect();
        let app = self.active_app();
        if let (Some((app_id, _)), Some(bus)) = (&app, &self.menu_bar.bus) {
            if !self.menu_bar.actions.contains_key(app_id) {
                self.menu_bar.actions.insert(app_id.clone(), Vec::new());
                bus.send(Request::Actions(app_id.clone()));
            }
        }
        self.menu_bar.poll_recording();

        self.refresh_stats();
        let clock = self.clock_face();
        let background = self.config.menu_bar_background;
        let dark = if background {
            self.menu_bar.dark
        } else {
            self.wallpaper_dark_under_bar(output.size)
        };
        let drawn = Drawn {
            width: output.size.w,
            app,
            menus: self.menu_bar.menus_revision,
            open: self.menu_bar.menu().and_then(|open| open.title),
            control: self.menu_bar.control().is_some(),
            sound_panel: self.menu_bar.sound_panel().is_some(),
            island: self.menu_bar.island().is_some(),
            notification_center: self.menu_bar.notification_center().is_some(),
            clock_panel: self.menu_bar.clock_panel().is_some(),
            stats: (
                self.menu_bar.stats.count,
                self.menu_bar.stats.settling(self.config.animations),
                self.stats_panel_view(),
            ),
            dark,
            background,
            minute: clock.key,
            items: self.menu_bar.items_revision,
            others,
        };
        if self.menu_bar.drawn.as_ref() != Some(&drawn)
            || self.menu_bar.picture.is_none()
            || self.menu_bar.reorder.is_some()
            || !self.menu_bar.slides.is_empty()
            || self.menu_bar.island_stretching()
        {
            self.redraw_bar(drawn, &clock, output.size.w);
        }
        let tint = background.then(|| crate::glass::tint(dark, Tier::Bar));
        let key = tint.map(|tint| (output.size.w, dark, tint.3.to_bits()));
        if self.menu_bar.tint.as_ref().map(|(made, _)| *made) != key {
            self.menu_bar.tint = key.zip(tint).and_then(|(key, (r, g, b, a))| {
                let surface = text::canvas(output.size.w.max(1), MENU_BAR_HEIGHT).ok()?;
                let cr = Context::new(&surface).ok()?;
                cr.set_source_rgba(r, g, b, a);
                cr.paint().ok()?;
                drop(cr);
                Some((key, text::picture(surface)?))
            });
        }

        let dark = self.menu_bar.dark;
        let levels = self.menu_bar.menu().map_or(0, |open| open.levels.len());
        while self.menu_bar.menu_ids.len() < levels {
            self.menu_bar.menu_ids.push(Id::new());
        }
        if let Some(open) = self.menu_bar.menu_mut() {
            for level in &mut open.levels {
                MenuBar::draw_menu(dark, level);
            }
        }
        self.refresh_control_center();
        self.refresh_sound_panel();
        self.refresh_island();
        self.refresh_notification_center();
        self.menu_bar.agenda.refresh();
        self.refresh_clock_panel();
        self.refresh_alert();
        self.refresh_switcher();
        self.refresh_snap_layouts();
        self.refresh_snap_assist();
        self.refresh_divider();
        self.refresh_widgets();
    }

    /// Draws the bar again as `drawn` describes it, `own_width` wide, and once for each other
    /// display's width, as those bars are drawn.
    fn redraw_bar(&mut self, drawn: Drawn, clock: &Face, own_width: i32) {
        let (dark, background) = (drawn.dark, drawn.background);
        // A menu of an application that is no longer active goes with it.
        if self
            .menu_bar
            .drawn
            .as_ref()
            .is_some_and(|before| before.app != drawn.app)
            && self.menu_bar.menu().is_some()
        {
            self.menu_bar.popup = None;
        }
        let titles = self.left_titles();
        // Drawn first, as drawing the bar keeps where its titles are, and without the
        // open menu's title lit, which is the bar in use's.
        let open = self.menu_bar.popup.take();
        let waits = text::icon_waits();
        let mut others = Vec::new();
        for &width in &drawn.others {
            if others.iter().any(|(drawn, _, _)| *drawn == width) {
                continue;
            }
            self.menu_bar.draw_bar(width, titles.clone(), clock, (dark, background), &self.config);
            if let Some(picture) = self.menu_bar.picture.take() {
                others.push((width, picture, Id::new()));
            }
        }
        self.menu_bar.other_pictures = others;
        self.menu_bar.popup = open;
        self.menu_bar.draw_bar(own_width, titles, clock, (dark, false), &self.config);
        self.menu_bar.drawn = (text::icon_waits() == waits).then(|| Drawn {
            open: self.menu_bar.menu().and_then(|open| open.title),
            ..drawn
        });
    }

    /// What the bar and its open menus put on screen, front first.
    pub fn menu_bar_overlays(&self) -> Vec<Overlay<'_>> {
        let Some(output) = self.bar_area() else {
            return Vec::new();
        };
        let bar = &self.menu_bar;
        let mut overlays = Vec::new();
        if let Some(open) = bar.menu() {
            for (level, id) in open.levels.iter().zip(&bar.menu_ids).rev() {
                if let Some(picture) = &level.picture {
                    overlays.push(Overlay {
                        fade: bar.popup_fade(self.config.animations),
                        id,
                        rect: Rectangle::new(level.rect.loc + output.loc, level.rect.size),
                        glass: Some((Tier::Menu, MENU_RADIUS)),
                        alpha: 1.0,
                        picture,
                    });
                }
            }
        }
        // Over a fullscreen window too, as the bar is not.
        if let Some(switcher) = self.switcher_overlay() {
            overlays.insert(0, switcher);
        }
        overlays.extend(self.snap_layouts_overlay());
        overlays.extend(self.snap_assist_overlay());
        overlays.extend(self.divider_overlay());
        overlays.extend(self.widgets_overlay());
        if !self.menu_bar_shown() {
            return overlays;
        }
        overlays.extend(self.control_center_overlay());
        overlays.extend(self.sound_panel_overlay());
        overlays.extend(self.island_overlays());
        overlays.extend(self.stats_overlay());
        overlays.extend(self.notification_center_overlay());
        overlays.extend(self.clock_panel_overlay());
        // An alert is over everything, so it is first.
        if let Some(alert) = self.alert_overlay() {
            overlays.insert(0, alert);
        }
        let rect = Rectangle::new(output.loc, (output.size.w, MENU_BAR_HEIGHT).into());
        // While the desktops slide, the content slides over the glass and tint, which stay.
        if let Some(picture) = bar.picture.as_ref().filter(|_| self.menu_bar_slide(output.size.w).is_none()) {
            overlays.push(Overlay {
                fade: 1.0,
                id: &bar.content_id,
                rect,
                glass: None,
                alpha: 1.0,
                picture,
            });
        }
        if let Some(picture) = self.menu_bar_tint() {
            overlays.push(Overlay {
                fade: 1.0,
                id: &bar.bar_id,
                rect,
                glass: Some((Tier::Bar, 0)),
                alpha: 1.0,
                picture,
            });
        }
        // The other displays' bars are dimmed, as on the Mac.
        for other in self.space.outputs().filter_map(|other| self.space.output_geometry(other)) {
            let Some((_, picture, id)) = bar.other_pictures.iter().find(|(width, _, _)| *width == other.size.w) else {
                continue;
            };
            if other == output {
                continue;
            }
            overlays.push(Overlay {
                fade: 1.0,
                id,
                rect: Rectangle::new(other.loc, (other.size.w, MENU_BAR_HEIGHT).into()),
                glass: self.config.menu_bar_background.then_some((Tier::Bar, 0)),
                alpha: INACTIVE_BAR_ALPHA,
                picture,
            });
        }
        overlays
    }

    /// Takes in what the D-Bus thread and the sound watcher learned.
    pub fn menu_bar_event(&mut self, event: Event) {
        // A slider of the sound being dragged is ahead of what was read of it, which would
        // pull it back: the sound is read again once it is let go.
        if matches!(event, Event::Sound(_)) && self.sound_dragging() {
            return;
        }
        let bar = &mut self.menu_bar;
        match event {
            Event::Actions { app_id, actions } => {
                bar.actions.insert(app_id, actions);
                bar.menus_revision += 1;
            }
            Event::AppMenus { address, menus } => {
                if bar.app_menus.get(&address) == Some(&menus) {
                    return;
                }
                bar.app_menus.insert(address.clone(), menus);
                bar.menus_revision += 1;
                // An open menu of the program shows what it says now, unless a submenu
                // is open, which would lose its place.
                if self.active_address() == Some(address) {
                    self.reopen_app_menu();
                }
            }
            Event::X11Menu { window, address } => {
                match address {
                    Some(address) => {
                        bar.x11_addresses.insert(window, address.clone());
                        if let Some(bus) = &bar.bus {
                            bus.send(Request::AppMenus(address));
                        }
                    }
                    None => {
                        bar.x11_addresses.remove(&window);
                    }
                }
                bar.menus_revision += 1;
            }
            Event::MenusChanged(bus_name) => bar.ask_menus_again(&bus_name),
            Event::Item(item) => {
                match bar.items.iter_mut().find(|known| known.key == item.key) {
                    Some(known) => *known = item,
                    None => bar.items.push(item),
                }
                bar.items_revision += 1;
                bar.icons.clear();
            }
            Event::ItemGone(key) => {
                bar.items.retain(|item| item.key != key);
                bar.items_revision += 1;
                if bar.menu().is_some() {
                    bar.popup = None;
                }
            }
            Event::Dark(dark) => {
                bar.dark = dark;
                // X11 programs are told to be dark too.
                crate::xsettings::sync();
            }
            // Banners and the Notification Center's list, which the notices take.
            Event::Notify(_) | Event::CloseNotification(_) => {}
            // What is typed into the applications' search field.
            Event::Ime(event) => self.ime_event(event),
            Event::Launcher { sender, app_id, update } => self.dock_launcher(sender, &app_id, &update),
            Event::LauncherGone(sender) => self.dock_launcher_gone(&sender),
            Event::Orientation(orientation) => self.orientation_changed(orientation),
            Event::Sleeping(sleeping) => {
                self.lighting.sleeping(sleeping);
                self.prepare_for_sleep(sleeping)
            }
            Event::Sound(mixer) => self.sound_event(mixer),
            Event::Network(network) => {
                bar.network = network;
                bar.items_revision += 1;
            }
            Event::Battery(battery) => {
                let before = std::mem::replace(&mut bar.battery, battery);
                bar.items_revision += 1;
                self.battery_changed(before);
            }
            Event::Vpn(tunnels) => self.vpn_event(tunnels),
            Event::InUse(devices, users) => {
                bar.in_use = crate::privacy::InUse { screen: bar.in_use.screen, ..devices };
                bar.users = users;
                bar.items_revision += 1;
            }
        }
    }

    /// Takes in what the sound watcher read of the mixer: the volume the bar shows, and
    /// whether the microphone is muted or recorded from.
    fn sound_event(&mut self, mixer: Option<crate::sound::Mixer>) {
        let volume = mixer.as_ref().and_then(|mixer| mixer.output()).map(|device| device.volume);
        let muted = mixer.as_ref().and_then(|mixer| mixer.input()).is_some_and(|input| input.volume.muted);
        self.lighting.muted(muted);
        let bar = &mut self.menu_bar;
        let recording = |mixer: &Option<crate::sound::Mixer>| mixer.as_ref().is_some_and(|mixer| !mixer.recorders.is_empty());
        if recording(&bar.mixer) != recording(&mixer) {
            bar.items_revision += 1;
        }
        bar.mixer = mixer;
        // The bar shows the default output's volume only.
        if bar.sound != volume {
            bar.sound = volume;
            bar.items_revision += 1;
        }
    }

    /// Takes in the VPN helper's profiles, and asks in Settings about one that came to ask
    /// for a password.
    fn vpn_event(&mut self, tunnels: Option<Vec<crate::vpn::Tunnel>>) {
        let bar = &mut self.menu_bar;
        // A profile that comes to ask for a password is asked about in Settings, as
        // Plaitway's app opened its window; Settings open already asks by itself.
        let newly_asks = tunnels.iter().flatten().any(|tunnel| {
            tunnel.asks_for_password()
                && !bar.vpn.iter().flatten().any(|old| old.id == tunnel.id && old.asks_for_password())
        });
        bar.vpn = tunnels;
        bar.items_revision += 1;
        if newly_asks && self.app_windows(crate::vpn::SETTINGS_APP_ID).is_empty() {
            self.run_menu_command(Command::SettingsPage(crate::vpn::SETTINGS_PAGE));
        }
    }

    fn reopen_app_menu(&mut self) {
        let Some((open, title)) = self
            .menu_bar
            .menu()
            .and_then(|open| Some((open, open.title?)))
        else {
            return;
        };
        let source = self.menu_bar.titles.get(title).map(|title| title.source.clone());
        if open.levels.len() == 1 && matches!(source, Some(Source::AppMenu(_))) {
            let highlighted = open.levels[0].highlighted;
            let search = open.search.as_ref().map(|(query, _)| query.clone());
            self.open_menu(title, false);
            if let Some(open) = self.menu_bar.menu_mut() {
                if let Some(query) = search {
                    if let Some((typed, _)) = open.search.as_mut() {
                        *typed = query;
                    }
                }
                if let Some(level) = open.levels.first_mut() {
                    level.highlighted =
                        highlighted.filter(|&index| level.entries.get(index).is_some_and(Entry::reachable));
                }
            }
            self.update_search();
        }
    }

    pub(crate) fn local(&self, pos: Point<f64, Logical>) -> Option<Point<i32, Logical>> {
        let output = self.bar_area()?;
        Some(pos.to_i32_floor() - output.loc)
    }

    fn title_at(&self, local: Point<i32, Logical>) -> Option<usize> {
        if !self.menu_bar_shown() {
            return None;
        }
        self.menu_bar
            .titles
            .iter()
            .position(|title| title.rect.contains(local))
    }

    /// The deepest open menu at a position, and the entry there if one can be landed on.
    fn level_at(&self, local: Point<i32, Logical>) -> Option<(usize, Option<usize>)> {
        let open = self.menu_bar.menu()?;
        open.levels.iter().enumerate().rev().find_map(|(index, level)| {
            level.rect.contains(local).then(|| {
                let row = level
                    .rows
                    .iter()
                    .position(|row| row.contains(local))
                    .filter(|&row| level.entries[row].reachable());
                (index, row)
            })
        })
    }

    /// Closes whatever menu or panel the bar has open, the one place each of them is closed
    /// from, so one opening closes all the others.
    pub fn close_menu(&mut self) {
        // The island's list goes back into its capsule.
        if let Some(Popup::Island(panel)) = self.menu_bar.popup.take() {
            self.menu_bar.island_aside = Some(panel.leave());
        }
    }

    /// The main display's size.
    pub(crate) fn output_size(&self) -> Size<i32, Logical> {
        self.output_area().map(|area| area.size).unwrap_or_default()
    }

    /// The size of the display whose bar is the one to use.
    pub(crate) fn bar_size(&self) -> Size<i32, Logical> {
        self.bar_area().map(|area| area.size).unwrap_or_default()
    }

    /// Where the control center's icon is in the bar, which the control center opens under.
    pub(crate) fn control_center_anchor(&self) -> Option<Rectangle<i32, Logical>> {
        let title = self.menu_bar.titles.iter().find(|title| matches!(title.source, Source::Control))?;
        Some(title.rect)
    }

    /// Opens the panel of the system reading the bar's order calls `name`, as pressing its
    /// item does, or closes it when open; false where the bar shows no such reading.
    pub(crate) fn toggle_stats_item(&mut self, name: &str) -> bool {
        let found = self.menu_bar.titles.iter().position(|title| matches!(&title.source, Source::Stats(view) if view.order_name() == name));
        found.map(|title| self.open_menu(title, false)).is_some()
    }

    /// Where the sound's panel opens under: the bar's sound item, or with that left out of
    /// the bar, the control center's icon.
    pub(crate) fn sound_anchor(&self) -> Option<Rectangle<i32, Logical>> {
        let find = |source| self.menu_bar.titles.iter().find(|title| title.source == source).map(|title| title.rect);
        find(Source::Sound).or_else(|| find(Source::Control))
    }

    /// Where the island's capsule is in the bar, while it shows.
    pub(crate) fn island_anchor(&self) -> Option<Rectangle<i32, Logical>> {
        self.menu_bar.titles.iter().find(|title| title.source == Source::Island).map(|title| title.rect)
    }

    /// Opens the menu of a title, or for a status item without one, activates it.
    fn open_menu(&mut self, title: usize, highlight_first: bool) {
        let Some(source) = self.menu_bar.titles.get(title).map(|title| title.source.clone()) else {
            return;
        };
        match source {
            Source::Stats(view) => {
                self.toggle_stats_panel(view, self.menu_bar.titles[title].rect);
                return;
            }
            Source::Control => {
                self.toggle_control_center(self.menu_bar.titles[title].rect);
                return;
            }
            Source::Sound => {
                self.toggle_sound_panel();
                return;
            }
            Source::Island => {
                self.toggle_island();
                return;
            }
            Source::Clock => {
                self.toggle_clock_panel(self.menu_bar.titles[title].rect);
                return;
            }
            Source::Recording => {
                self.close_menu();
                config::spawn("nekoland-shot record-stop");
                return;
            }
            _ => {}
        }
        if source.opens_notifications() {
            self.toggle_notification_center();
            return;
        }
        let help = match &source {
            Source::Help => true,
            Source::AppMenu(index) => self
                .active_menus()
                .get(*index)
                .is_some_and(|menu| is_help(&menu.label)),
            _ => false,
        };
        let mut entries = self.menu_entries(&source);
        // Help holds the search of every menu, so it opens even with nothing else in it.
        if entries.is_empty() && !help {
            self.close_menu();
            if let (Source::Status(item), Some(bus)) = (&source, &self.menu_bar.bus) {
                let rect = self.menu_bar.titles[title].rect;
                bus.send(Request::ItemActivate {
                    item: item.clone(),
                    x: rect.loc.x,
                    y: MENU_BAR_HEIGHT,
                });
            }
            return;
        }
        // Programs' menus are asked for again on opening, for entries that come and go.
        if matches!(source, Source::AppMenu(_)) {
            if let (Some(address), Some(bus)) = (self.active_address(), &self.menu_bar.bus) {
                bus.send(Request::AppMenus(address));
            }
        }
        let search = help.then(|| {
            let base = entries.clone();
            entries.insert(0, Entry::search_field(""));
            (String::new(), base)
        });
        let anchor = self.menu_bar.titles[title].rect;
        let (rect, rows) = MenuBar::place_menu(&entries, anchor, false, self.bar_size());
        let highlighted = highlight_first
            .then(|| entries.iter().position(Entry::reachable))
            .flatten();
        self.menu_bar.show(Popup::Menu(OpenMenu {
            title: Some(title),
            levels: vec![Level {
                entries,
                rect,
                rows,
                highlighted,
                picture: None,
                drawn: None,
            }],
            search,
            last_pointer: None,
        }));
    }

    /// Opens a menu of these entries beside `anchor`, the strip across the Dock at an icon,
    /// on the side away from the Dock's edge.
    pub fn open_dock_menu(&mut self, entries: Vec<Entry>, anchor: Rectangle<i32, Logical>, gap: i32) {
        let output = self.bar_size();
        let (rect, rows) = MenuBar::place_menu(&entries, anchor, false, output);
        let loc = crate::dock::beside(
            self.config.dock_position,
            Rectangle::from_size(output),
            anchor,
            rect.size,
            gap,
        );
        let shift = loc - rect.loc;
        self.menu_bar.show(Popup::Menu(OpenMenu {
            title: None,
            levels: vec![Level {
                entries,
                rect: Rectangle::new(loc, rect.size),
                rows: rows
                    .into_iter()
                    .map(|row| Rectangle::new(row.loc + shift, row.size))
                    .collect(),
                highlighted: None,
                picture: None,
                drawn: None,
            }],
            search: None,
            last_pointer: None,
        }));
    }

    /// Opens the 視窗 menu at the top left of the window in front, with moving, resizing and
    /// closing it too, as Alt+Space does on Windows.
    pub(crate) fn open_window_menu(&mut self) {
        let Some(window) = self.focused_window().filter(is_managed) else {
            return;
        };
        let Some(at) = self.space.element_location(&window).and_then(|at| self.local(at.to_f64())) else {
            return;
        };
        let mut entries = self.menu_entries(&Source::Window);
        entries.extend([
            Entry::separator(),
            Entry::item("關閉視窗", Command::CloseWindow).shortcut(&self.shortcut_label("close-window")),
        ]);
        self.open_menu_at(entries, at);
        self.highlight_first_entry();
    }

    /// Highlights the first entry that can be chosen in a menu opened from the keyboard,
    /// for the arrow keys to go on from.
    pub(crate) fn highlight_first_entry(&mut self) {
        if let Some(level) = self.menu_bar.menu_mut().and_then(|open| open.levels.first_mut()) {
            level.highlighted = level
                .entries
                .iter()
                .position(|entry| entry.enabled && (entry.command.is_some() || !entry.children.is_empty()));
        }
    }

    /// Opens a menu of these entries with a corner at `point`, as a right click on the
    /// desktop does: its top left one, or, where it would not fit, the one on the other
    /// side, as the Mac's menus turn.
    pub fn open_menu_at(&mut self, entries: Vec<Entry>, point: Point<i32, Logical>) {
        let output = self.bar_size();
        let (rect, rows) =
            MenuBar::place_menu(&entries, Rectangle::new(point, Size::default()), false, output);
        let loc = Point::from((
            menu_side(point.x, rect.size.w, 6, output.w - 6),
            menu_side(point.y, rect.size.h, MENU_BAR_HEIGHT, output.h - 6),
        ));
        let shift = loc - rect.loc;
        self.menu_bar.show(Popup::Menu(OpenMenu {
            title: None,
            levels: vec![Level {
                entries,
                rect: Rectangle::new(loc, rect.size),
                rows: rows
                    .into_iter()
                    .map(|row| Rectangle::new(row.loc + shift, row.size))
                    .collect(),
                highlighted: None,
                picture: None,
                drawn: None,
            }],
            search: None,
            last_pointer: None,
        }));
    }

    /// Opens the submenu of a row of a level beside it, closing any deeper one.
    fn open_submenu(&mut self, level: usize, row: usize, highlight_first: bool) {
        let size = self.bar_size();
        let Some(open) = self.menu_bar.menu_mut() else {
            return;
        };
        open.levels.truncate(level + 1);
        let parent = &open.levels[level];
        let entries = parent.entries[row].children.clone();
        if entries.is_empty() {
            return;
        }
        let (rect, rows) = MenuBar::place_menu(&entries, parent.rows[row], true, size);
        let highlighted = highlight_first
            .then(|| entries.iter().position(Entry::reachable))
            .flatten();
        open.levels.push(Level {
            entries,
            rect,
            rows,
            highlighted,
            picture: None,
            drawn: None,
        });
    }

    /// Every menu of the active application but Help, with its title, for searching.
    fn all_menus(&mut self) -> Vec<(String, Vec<Entry>)> {
        let titles = self.left_titles();
        titles
            .into_iter()
            .filter(|(source, _)| !matches!(source, Source::System | Source::Help))
            .filter_map(|(source, label)| {
                let label = label?;
                if matches!(source, Source::AppMenu(index) if self.active_menus().get(index).is_some_and(|menu| is_help(&menu.label)))
                {
                    return None;
                }
                Some((label, self.menu_entries(&source)))
            })
            .collect()
    }

    /// Shows what the Help menu's search finds for what was typed.
    fn update_search(&mut self) {
        let Some((query, base)) = self.menu_bar.menu().and_then(|open| open.search.clone()) else {
            return;
        };
        let mut entries = vec![Entry::search_field(&query)];
        if query.is_empty() {
            entries.extend(base);
        } else {
            let wanted = query.to_lowercase();
            let found: Vec<Entry> = searchable(&self.all_menus())
                .into_iter()
                .filter(|entry| entry.label.to_lowercase().contains(&wanted))
                .take(MAX_SEARCH_RESULTS)
                .collect();
            if found.is_empty() {
                entries.push(Entry::note("沒有相符的項目"));
            } else {
                entries.extend(found);
            }
        }
        let size = self.bar_size();
        let Some(anchor) = (self.menu_bar.menu())
            .and_then(|open| open.title)
            .and_then(|title| self.menu_bar.titles.get(title))
            .map(|title| title.rect)
        else {
            return;
        };
        let (rect, rows) = MenuBar::place_menu(&entries, anchor, false, size);
        let highlighted = (!query.is_empty())
            .then(|| entries.iter().position(Entry::reachable))
            .flatten();
        if let Some(open) = self.menu_bar.menu_mut() {
            open.levels = vec![Level {
                entries,
                rect,
                rows,
                highlighted,
                picture: None,
                drawn: None,
            }];
        }
    }

    fn menu_entries(&mut self, source: &Source) -> Vec<Entry> {
        let app = self.active_app();
        let actions = app
            .as_ref()
            .and_then(|(app_id, _)| self.menu_bar.actions.get(app_id))
            .cloned()
            .unwrap_or_default();
        let has = |action: &str| actions.iter().any(|known| known == action);
        let name = app.as_ref().map(|(_, name)| name.clone()).unwrap_or_default();
        let focused = self.focused_window().filter(is_managed);
        let has_window = focused.is_some();

        match source {
            Source::System => vec![
                Entry::item("系統設定⋯", Command::Settings),
                Entry::separator(),
                // From an xrdp session, asleep would end the session; see Nekoland::sleep.
                Entry::item("睡眠", Command::Sleep).enabled(!self.remote),
                Entry::item("重新開機⋯", Command::Restart),
                Entry::item("關機⋯", Command::ShutDown),
                Entry::separator(),
                Entry::item("鎖定螢幕", Command::Lock).shortcut(&self.shortcut_label("lock")),
                // Only where there is a login window to switch to.
                Entry::item("切換使用者⋯", Command::SwitchUser).enabled(!self.remote && crate::login::can_switch_user()),
                Entry::item(crate::login::log_out_label(), Command::LogOut),
            ],
            Source::App => self.app_entries(&actions, &name),
            Source::AppMenu(index) => self
                .active_menus()
                .get(*index)
                .map(|menu| menu.children.iter().map(Entry::from_menu).collect())
                .unwrap_or_default(),
            Source::File => {
                let mut entries = Vec::new();
                if has("new-window") {
                    entries.push(Entry::item("新增視窗", Command::Action("new-window".into())));
                }
                entries.push(
                    Entry::item("關閉視窗", Command::CloseWindow)
                        .shortcut(&self.shortcut_label("close-window"))
                        .enabled(has_window),
                );
                entries
            }
            Source::Edit => self.edit_entries(has_window),
            Source::View => {
                let fullscreen = focused.as_ref().is_some_and(|window| self.is_fullscreen(window));
                let label = if fullscreen {
                    "結束全螢幕"
                } else {
                    "進入全螢幕"
                };
                vec![Entry::item(label, Command::FullScreen)
                    .shortcut(&self.shortcut_label("fullscreen"))
                    .enabled(has_window)]
            }
            Source::Window => {
                let app_id = app.as_ref().map(|(app_id, _)| app_id.as_str());
                self.window_entries(app_id, &name, focused.as_ref())
            }
            Source::Help => {
                if has("help") {
                    vec![Entry::item(
                        format!("「{name}」輔助說明"),
                        Command::Action("help".into()),
                    )]
                } else {
                    Vec::new()
                }
            }
            Source::Status(key) => self
                .menu_bar
                .items
                .iter()
                .find(|item| item.key == *key)
                .map(|item| item.menu.iter().map(Entry::from_menu).collect())
                .unwrap_or_default(),
            Source::Network => self.menu_bar.network_entries(),
            Source::Vpn => self.menu_bar.vpn.as_deref().map(crate::vpn::menu).unwrap_or_default(),
            Source::Battery => self.menu_bar.battery_entries(),
            Source::Island
            | Source::Control
            | Source::Sound
            | Source::Notifications
            | Source::Clock
            | Source::Recording
            | Source::Stats(_) => Vec::new(),
        }
    }

    /// The application's menu, named `name`, with the actions it exports.
    fn app_entries(&self, actions: &[String], name: &str) -> Vec<Entry> {
        let has = |action: &str| actions.iter().any(|known| known == action);
        let mut entries = Vec::new();
        if has("about") {
            entries.push(Entry::item(
                format!("關於「{name}」"),
                Command::Action("about".into()),
            ));
            entries.push(Entry::separator());
        }
        if has("preferences") {
            entries.push(Entry::item("設定⋯", Command::Action("preferences".into())));
        }
        if has("shortcuts") {
            entries.push(Entry::item("鍵盤快速鍵", Command::Action("shortcuts".into())));
        }
        if has("preferences") || has("shortcuts") {
            entries.push(Entry::separator());
        }
        entries.push(Entry::item(format!("隱藏「{name}」"), Command::Hide).shortcut(&self.shortcut_label("hide-app")));
        entries.push(Entry::item("隱藏其他", Command::HideOthers).shortcut(&self.shortcut_label("hide-others")));
        entries.push(
            Entry::item("顯示全部", Command::ShowAll)
                .enabled(!self.minimized.is_empty())
                .shortcut(&self.shortcut_label("show-all")),
        );
        entries.push(Entry::separator());
        entries.push(Entry::item(format!("結束「{name}」"), Command::Quit).shortcut(&self.shortcut_label("quit-app")));
        entries
    }

    /// The Edit menu, for the window in front when there is one.
    fn edit_entries(&self, has_window: bool) -> Vec<Entry> {
        // With no window in front, copying, pasting and choosing all act on the
        // desktop's files, as the Finder's do.
        let desktop = self.desktop_edit_targets().filter(|_| !has_window);
        let chosen = desktop.map(<[_]>::to_vec).unwrap_or_default();
        let on_desktop = |id, command| match desktop {
            Some(_) => Command::Desktop(command),
            None => Command::AppAction(id),
        };
        let copy = on_desktop("copy", DesktopCommand::Copy(chosen.clone()));
        let paste = on_desktop("paste", DesktopCommand::Paste);
        let all = on_desktop("select-all", DesktopCommand::SelectAll);
        let label = |id| self.shortcut_label(id);
        vec![
            Entry::item("還原", Command::AppAction("undo"))
                .shortcut(&label("undo"))
                .enabled(has_window),
            Entry::item("重做", Command::AppAction("redo"))
                .shortcut(&label("redo"))
                .enabled(has_window),
            Entry::separator(),
            Entry::item("剪下", Command::AppAction("cut"))
                .shortcut(&label("cut"))
                .enabled(has_window),
            Entry::item("拷貝", copy)
                .shortcut(&label("copy"))
                .enabled(has_window || !chosen.is_empty()),
            Entry::item("貼上", paste)
                .shortcut(&label("paste"))
                .enabled(has_window || desktop.is_some()),
            Entry::item("全選", all)
                .shortcut(&label("select-all"))
                .enabled(has_window || desktop.is_some()),
        ]
    }

    /// The Window menu, for the `focused` window, listing the windows of the application
    /// `app_id`, named `name`.
    fn window_entries(&self, app_id: Option<&str>, name: &str, focused: Option<&Window>) -> Vec<Entry> {
        let has_window = focused.is_some();
        let mut entries = vec![
            Entry::item("縮到最小", Command::Minimize)
                .shortcut(&self.shortcut_label("minimize"))
                .enabled(has_window),
            Entry::item("縮放", Command::Zoom)
                .shortcut(&self.shortcut_label("arrange-maximize"))
                .enabled(has_window),
            Entry {
                children: self.arrange_entries(),
                ..Entry::note("移動與調整大小").enabled(has_window)
            },
        ];
        let desktops = self.workspaces.count();
        let active = self.workspaces.active;
        let mut targets: Vec<Entry> = (0..desktops)
            .filter(|&index| index != active)
            .map(|index| Entry::item(self.workspaces.name(index), Command::MoveToDesktop(index)))
            .collect();
        if !targets.is_empty() {
            targets.push(Entry::separator());
        }
        targets.push(Entry::item("新桌面", Command::MoveToNewDesktop));
        entries.push(Entry {
            children: targets,
            ..Entry::note("移到").enabled(has_window)
        });
        let sticky = focused.is_some_and(|window| self.workspaces.is_sticky(window));
        entries.push(
            Entry::item("在所有桌面上顯示", Command::ShowOnAllDesktops)
                .checked(sticky)
                .enabled(has_window),
        );
        entries.push(Entry::separator());
        entries.push(Entry::item("全部移到最前面", Command::BringAllToFront));
        if let Some(app_id) = app_id {
            // Minimized ones too, as the Mac's Window menu lists them.
            let windows: Vec<Window> = self
                .all_windows()
                .filter(|window| is_managed(window) && window_names(window).1 == app_id)
                .cloned()
                .collect();
            if !windows.is_empty() {
                entries.push(Entry::separator());
            }
            for window in windows {
                let title = crate::windows::title_without_app(&window_names(&window).0, name);
                let title = if title.is_empty() { name.to_string() } else { title };
                let current = focused == Some(&window);
                entries.push(Entry::item(title, Command::Focus(window)).checked(current));
            }
        }
        entries
    }

    /// Whether the open popup is the one of the bar's title at `title`.
    fn popup_is_of(&self, title: usize) -> bool {
        let Some(source) = self.menu_bar.titles.get(title).map(|title| &title.source) else {
            return false;
        };
        match &self.menu_bar.popup {
            Some(Popup::Menu(open)) => open.title == Some(title),
            Some(Popup::Control(_)) => *source == Source::Control,
            Some(Popup::Sound(_)) => *source == Source::Sound,
            Some(Popup::Island(_)) => *source == Source::Island,
            Some(Popup::Notifications(_)) => source.opens_notifications(),
            Some(Popup::Clock(_)) => *source == Source::Clock,
            Some(Popup::Stats(panel)) => matches!(source, Source::Stats(view) if view.owns(panel.view)),
            None => false,
        }
    }

    /// Whether the open popup gives way to the title the pointer comes to: not one opened
    /// away from the bar, as the Dock's menus, nor while something on it is dragged.
    fn popup_follows_pointer(&self) -> bool {
        match &self.menu_bar.popup {
            Some(Popup::Menu(open)) => open.title.is_some(),
            Some(Popup::Control(control)) => !control.dragging(),
            Some(Popup::Sound(panel)) => !panel.dragging(),
            Some(Popup::Stats(_)) => !self.menu_bar.stats.dragging(),
            Some(_) => true,
            None => false,
        }
    }

    /// A button went down, `secondary` for the right one. Returns whether the bar took it.
    pub fn menu_bar_press(&mut self, pos: Point<f64, Logical>, secondary: bool) -> bool {
        if !self.menu_bar_covers(pos) {
            return false;
        }
        if self.alert_shown() {
            self.dismiss_alert();
            return true;
        }
        let Some(local) = self.local(pos) else {
            return false;
        };
        if let Some(title) = self.title_at(local) {
            let ctrl = self
                .seat
                .get_keyboard()
                .is_some_and(|keyboard| keyboard.modifier_state().ctrl);
            if let Some(name) = self.menu_bar.order_name(&self.menu_bar.titles[title].source).filter(|_| ctrl) {
                self.close_menu();
                let rect = self.menu_bar.titles[title].rect;
                self.menu_bar.reorder = Some(Reorder {
                    name,
                    grab: f64::from(local.x - rect.loc.x),
                    pointer: f64::from(local.x - self.bar_size().w),
                    order: self.menu_bar.movable_titles().into_iter().map(|(name, _)| name).collect(),
                });
                self.menu_bar.slid = Instant::now();
                return true;
            }
            if let Source::Status(key) = &self.menu_bar.titles[title].source {
                if crate::xtray::is_icon(key) {
                    let key = key.clone();
                    let rect = self.menu_bar.titles[title].rect;
                    let Some(area) = self.bar_area() else {
                        return true;
                    };
                    self.close_menu();
                    let under = Point::from((
                        f64::from(area.loc.x + rect.loc.x) + f64::from(rect.size.w) / 2.0,
                        f64::from(area.loc.y + MENU_BAR_HEIGHT),
                    ));
                    crate::xtray::click(&key, if secondary { 3 } else { 1 }, under, self.display_scale());
                    return true;
                }
            }
            if self.popup_is_of(title) {
                self.close_menu();
            } else {
                self.open_menu(title, false);
            }
            return true;
        }
        let taken = match &self.menu_bar.popup {
            Some(Popup::Control(_)) => self.control_press(local),
            Some(Popup::Sound(_)) => self.sound_press(local),
            Some(Popup::Island(_)) => self.island_press(local),
            Some(Popup::Stats(_)) => self.stats_press(local),
            Some(Popup::Notifications(_)) => self.notification_center_press(local),
            Some(Popup::Clock(_)) => self.clock_panel_press(local) || self.clock_panel_pinned(),
            // A click anywhere else only dismisses the menus; it does not reach a window.
            Some(Popup::Menu(_)) | None => self.level_at(local).is_some(),
        };
        if !taken {
            self.close_menu();
        }
        true
    }

    /// The pointer moved: open menus follow it across the bar, light the entry under it,
    /// and open the submenu of that entry.
    pub fn menu_bar_motion(&mut self, pos: Point<f64, Logical>) {
        if self.menu_bar.reorder.is_some() {
            if let Some(area) = self.bar_area() {
                self.menu_bar.reorder_to(pos.x - f64::from(area.loc.x), area.size.w);
            }
            return;
        }
        if self.menu_bar.popup.is_none() {
            self.open_clock_on_hover(pos);
            return;
        }
        let menu = self.menu_bar.menu().is_some();
        if !menu && !self.menu_bar_shown() {
            return;
        }
        let Some(local) = self.local(pos) else {
            return;
        };
        // As from one menu to the next on the Mac, the pointer going along the bar opens what
        // is under it in the place of what was open.
        let over = self.title_at(local);
        if let Some(title) = over.filter(|&title| self.popup_follows_pointer() && !self.popup_is_of(title)) {
            self.open_menu(title, false);
            return;
        }
        match &self.menu_bar.popup {
            Some(Popup::Control(_)) => return self.control_motion(local),
            Some(Popup::Sound(_)) => return self.sound_motion(local),
            Some(Popup::Island(_)) => return self.island_motion(local),
            Some(Popup::Stats(_)) => return self.stats_motion(local),
            Some(Popup::Notifications(_)) => return self.notification_center_motion(local),
            Some(Popup::Clock(_)) => return self.clock_panel_motion(local),
            Some(Popup::Menu(_)) | None => {}
        }
        if over.is_some() {
            return;
        }
        let Some((level, row)) = self.level_at(local) else {
            return;
        };
        let Some(open) = self.menu_bar.menu_mut() else {
            return;
        };
        let previous = open.last_pointer.replace(local);

        // On the way from a row into its submenu, the pointer may cross other rows; while it
        // heads for the submenu, they do not take over.
        if let (Some(child), Some(from)) = (open.levels.get(level + 1), previous) {
            let parent_row = open.levels[level].highlighted;
            if row != parent_row {
                let edge_x = if child.rect.loc.x > open.levels[level].rect.loc.x {
                    child.rect.loc.x
                } else {
                    child.rect.loc.x + child.rect.size.w
                };
                let top = Point::from((edge_x, child.rect.loc.y));
                let bottom = Point::from((edge_x, child.rect.loc.y + child.rect.size.h));
                if in_triangle(local, from, top, bottom) {
                    return;
                }
            }
        }

        open.levels.truncate(level + 1);
        open.levels[level].highlighted = row;
        let has_children = row.is_some_and(|row| !open.levels[level].entries[row].children.is_empty());
        if let (Some(row), true) = (row, has_children) {
            self.open_submenu(level, row, false);
        }
    }

    /// A button came up: over an entry, that entry is chosen, whether it was clicked or
    /// the press that opened the menu was dragged onto it.
    pub fn menu_bar_release(&mut self, pos: Point<f64, Logical>) {
        if let Some(drag) = self.menu_bar.reorder.take() {
            let order = merged_order(&self.config.menu_bar_order, drag.order);
            if order != self.config.menu_bar_order {
                self.config.menu_bar_order = order;
                config::save_menu_bar_order(&self.config.menu_bar_order);
            }
            return;
        }
        let Some(local) = self.local(pos) else {
            return;
        };
        match &self.menu_bar.popup {
            Some(Popup::Control(_)) => return self.control_release(local),
            Some(Popup::Sound(_)) => return self.sound_release(local),
            Some(Popup::Island(_)) => return self.island_release(local),
            Some(Popup::Stats(_)) => return self.stats_release(local),
            Some(Popup::Notifications(_)) => return self.notification_center_release(local),
            Some(Popup::Clock(_)) => return self.clock_panel_release(local),
            Some(Popup::Menu(_)) => {}
            None => return,
        }
        if let Some((level, Some(row))) = self.level_at(local) {
            self.choose(level, row);
        }
    }

    /// A key while a menu is open. Every key goes to the menus then; in a Help menu,
    /// typing searches.
    pub fn menu_bar_key(&mut self, sym: Keysym, typed: Option<char>) {
        let Some(open) = self.menu_bar.menu() else {
            return;
        };
        let title = open.title;
        let titles = self.menu_bar.titles.len();
        let depth = open.levels.len() - 1;
        let searching = open.search.is_some() && depth == 0;

        if searching {
            let edit = match (sym, typed) {
                (Keysym::BackSpace, _) => Some(None),
                (Keysym::Return | Keysym::KP_Enter | Keysym::Escape | Keysym::Up | Keysym::Down, _) => None,
                (_, Some(character)) if !character.is_control() => Some(Some(character)),
                _ => None,
            };
            if let Some(edit) = edit {
                if let Some((query, _)) = self.menu_bar.menu_mut().and_then(|open| open.search.as_mut()) {
                    match edit {
                        Some(character) => query.push(character),
                        None => {
                            query.pop();
                        }
                    }
                }
                self.update_search();
                return;
            }
        }

        let step = |level: &Level, forward: bool| {
            let count = level.entries.len();
            let mut index = level.highlighted;
            for _ in 0..count {
                let next = match (index, forward) {
                    (None, true) => 0,
                    (None, false) => count - 1,
                    (Some(at), true) => (at + 1) % count,
                    (Some(at), false) => (at + count - 1) % count,
                };
                if level.entries[next].reachable() {
                    return Some(next);
                }
                index = Some(next);
            }
            level.highlighted
        };
        let current = &open.levels[depth];
        let highlighted = current.highlighted;
        let opens_submenu = highlighted.is_some_and(|row| !current.entries[row].children.is_empty());

        match sym {
            Keysym::Escape | Keysym::Left if depth > 0 => {
                if let Some(open) = self.menu_bar.menu_mut() {
                    open.levels.truncate(depth);
                }
            }
            Keysym::Escape => self.close_menu(),
            Keysym::Left => {
                if let Some(title) = title {
                    self.open_menu((title + titles - 1) % titles, true);
                }
            }
            Keysym::Right if opens_submenu => {
                if let Some(row) = highlighted {
                    self.open_submenu(depth, row, true);
                }
            }
            Keysym::Right => {
                if let Some(title) = title {
                    self.open_menu((title + 1) % titles, true);
                }
            }
            Keysym::Down | Keysym::Up => {
                if let Some(open) = self.menu_bar.menu_mut() {
                    let level = &mut open.levels[depth];
                    level.highlighted = step(level, sym == Keysym::Down);
                }
            }
            Keysym::Return | Keysym::KP_Enter | Keysym::space => {
                if let Some(row) = highlighted {
                    if opens_submenu {
                        self.open_submenu(depth, row, true);
                    } else {
                        self.choose(depth, row);
                    }
                }
            }
            _ => {}
        }
    }

    /// Puts what `change` gives in place of entries of the open menu, by their commands,
    /// without closing it. The menu keeps the width it opened with.
    pub fn change_open_menu(&mut self, change: impl Fn(Option<&Command>) -> Option<Entry>) {
        let Some(level) = self.menu_bar.menu_mut().and_then(|open| open.levels.first_mut()) else {
            return;
        };
        for entry in &mut level.entries {
            if let Some(changed) = change(entry.command.as_ref()) {
                *entry = changed;
                level.drawn = None;
            }
        }
    }

    /// Ctrl+F2: the first menu, its first entry lit, for the keyboard.
    pub fn open_first_menu(&mut self) {
        if self.menu_bar_shown() && !self.menu_bar.titles.is_empty() {
            self.open_menu(0, true);
        }
    }

    fn choose(&mut self, level: usize, row: usize) {
        let command = self
            .menu_bar
            .menu()
            .and_then(|open| open.levels.get(level))
            .and_then(|level| level.entries.get(row))
            .filter(|entry| entry.children.is_empty())
            .and_then(|entry| entry.command.clone());
        let Some(command) = command else {
            return;
        };
        self.close_menu();
        self.run_menu_command(command);
    }

    /// Pastes into the active window what the launcher put on the clipboard.
    pub(crate) fn paste_into_active(&mut self) {
        if let Some(paste) = shortcuts::action("paste") {
            self.app_action(paste, false);
        }
    }

    /// Opens the Help menu's search over the active application's menus, with `query`
    /// typed in it.
    pub(crate) fn search_menus(&mut self, query: &str) {
        self.refresh_menu_bar();
        let menus = self.active_menus();
        let help = self.menu_bar.titles.iter().rposition(|title| match title.source {
            Source::Help => true,
            Source::AppMenu(index) => menus.get(index).is_some_and(|menu| is_help(&menu.label)),
            _ => false,
        });
        let Some(help) = help else {
            return;
        };
        self.open_menu(help, false);
        if let Some((typed, _)) = self.menu_bar.menu_mut().and_then(|open| open.search.as_mut()) {
            *typed = query.to_string();
        }
        self.update_search();
    }

    /// Ends an application: through its quit action if it exports one, else by closing
    /// every window it has, which is how such a program ends.
    pub(crate) fn quit_app(&self, app_id: &str) {
        let quits = self
            .menu_bar
            .actions
            .get(app_id)
            .is_some_and(|actions| actions.iter().any(|action| action == "quit"));
        match &self.menu_bar.bus {
            Some(bus) if quits => bus.send(Request::Activate {
                app_id: app_id.to_string(),
                action: "quit".into(),
            }),
            _ => self
                .all_windows()
                .filter(|window| is_managed(window) && window_names(window).1 == app_id)
                .for_each(close),
        }
    }

    /// The process behind a window.
    pub(crate) fn window_pid(&self, window: &Window) -> Option<i32> {
        match window.underlying_surface() {
            WindowSurface::Wayland(toplevel) => {
                smithay::reexports::wayland_server::Resource::client(toplevel.wl_surface())?
                    .get_credentials(&self.display_handle)
                    .ok()
                    .map(|credentials| credentials.pid)
            }
            WindowSurface::X11(surface) => surface.pid().and_then(|pid| i32::try_from(pid).ok()),
        }
    }

    /// Ends an application at once, whether it answers or not: the processes behind its
    /// windows are killed.
    pub(crate) fn force_quit_app(&self, app_id: &str) {
        let mut pids: Vec<i32> = self
            .all_windows()
            .filter(|window| is_managed(window) && window_names(window).1 == app_id)
            .filter_map(|window| self.window_pid(window))
            .collect();
        pids.sort_unstable();
        pids.dedup();
        // Never the compositor itself, whose own windows are not an application's.
        let own = i32::try_from(std::process::id()).unwrap_or_default();
        for pid in pids.into_iter().filter(|pid| *pid > 1 && *pid != own) {
            // SAFETY: kill only sends a signal; a process that is already gone is an error
            // it reports, not undefined behaviour.
            if unsafe { libc::kill(pid, libc::SIGKILL) } != 0 {
                tracing::warn!("{app_id}: could not end {pid}: {}", std::io::Error::last_os_error());
            }
        }
    }

    pub(crate) fn run_menu_command(&mut self, command: Command) {
        let app = self.active_app();
        let focused = self.focused_window().filter(is_managed);
        let send = |bar: &MenuBar, request: Request| {
            if let Some(bus) = &bar.bus {
                bus.send(request);
            }
        };
        match command {
            Command::Sleep => self.sleep(),
            Command::LowPower(on) => self.set_low_power(on),
            Command::Lock => self.lock_screen(),
            Command::SwitchUser => self.switch_user(),
            // Asked first, in a dialog of its own: these lose what is not saved.
            Command::Settings => config::spawn_asked("nekoland-settings"),
            Command::SettingsPage(page) => config::spawn_asked(&format!("NEKOLAND_SETTINGS_PAGE={page} nekoland-settings")),
            Command::Restart => config::spawn("nekoland-confirm restart"),
            Command::ShutDown => config::spawn("nekoland-confirm shutdown"),
            Command::LogOut => config::spawn("nekoland-confirm logout"),
            Command::Action(action) => {
                if let Some((app_id, _)) = app {
                    send(&self.menu_bar, Request::Activate { app_id, action });
                }
            }
            Command::Invoke(action) => send(&self.menu_bar, Request::Invoke(action)),
            Command::AppAction(id) => {
                if let Some(action) = shortcuts::action(id) {
                    self.app_action(action, false);
                }
            }
            Command::Hide => {
                if let Some((app_id, _)) = app {
                    for window in self.app_windows(&app_id) {
                        self.minimize(&window);
                    }
                }
            }
            Command::HideOthers => {
                let app_id = app.map(|(app_id, _)| app_id).unwrap_or_default();
                let others: Vec<Window> = self
                    .space
                    .elements()
                    .filter(|window| is_managed(window) && window_names(window).1 != app_id)
                    .cloned()
                    .collect();
                for window in others {
                    self.minimize(&window);
                }
                if let Some(window) = focused {
                    self.focus_window(&window);
                }
            }
            Command::ShowAll => {
                let minimized: Vec<Window> =
                    self.minimized.iter().map(|(window, _)| window.clone()).collect();
                for window in minimized {
                    self.unminimize(&window);
                }
            }
            Command::Quit => {
                if let Some((app_id, _)) = app {
                    self.quit_app(&app_id);
                }
            }
            command => self.run_window_menu_command(command, app, focused),
        }
    }

    /// Does what `run_menu_command` leaves to it: the window, desktop and Dock commands, for
    /// `focused` or the windows of `app`.
    fn run_window_menu_command(
        &mut self,
        command: Command,
        app: Option<(String, String)>,
        focused: Option<Window>,
    ) {
        match command {
            Command::CloseWindow => {
                if let Some(window) = focused {
                    close(&window);
                }
            }
            Command::FullScreen => {
                if let Some(window) = focused {
                    self.toggle_fullscreen(&window);
                }
            }
            Command::Minimize => {
                if let Some(window) = focused {
                    self.minimize(&window);
                }
            }
            Command::Zoom => {
                if let Some(window) = focused {
                    if is_maximized(&window) {
                        self.restore(&window);
                    } else {
                        self.maximize(&window);
                    }
                }
            }
            Command::Arrange(command) => {
                self.window_command(command);
            }
            Command::MoveToDesktop(index) => {
                if let Some(window) = focused {
                    self.move_to_workspace(&window, index);
                }
            }
            Command::MoveToNewDesktop => {
                if let Some(window) = focused {
                    self.move_to_new_workspace(&window);
                }
            }
            Command::ShowOnAllDesktops => {
                if let Some(window) = focused {
                    self.toggle_sticky(&window);
                }
            }
            Command::Workspace(command) => self.workspace_command(command),
            Command::BringAllToFront => {
                if let Some((app_id, _)) = app {
                    for window in self.app_windows(&app_id).iter().rev() {
                        self.space.raise_element(window, false);
                    }
                }
                if let Some(window) = focused {
                    self.focus_window(&window);
                }
            }
            Command::Focus(window) => self.restore_from_dock(&window),
            Command::Dock(command) => self.run_dock_command(command),
            Command::Desktop(command) => self.run_desktop_command(command),
            Command::Apps(command) => self.run_apps_command(&command),
            Command::Spawn(command) => config::spawn_asked(&command),
            Command::ShowDesktop => self.toggle_show_desktop(),
            // `run_menu_command` does these itself.
            Command::Sleep
            | Command::LowPower(_)
            | Command::Lock
            | Command::SwitchUser
            | Command::Settings
            | Command::SettingsPage(_)
            | Command::Restart
            | Command::ShutDown
            | Command::LogOut
            | Command::Action(_)
            | Command::Invoke(_)
            | Command::AppAction(_)
            | Command::Hide
            | Command::HideOthers
            | Command::ShowAll
            | Command::Quit => {}
        }
    }
}

/// The Window menu's 移動與調整大小, in groups: each entry's label, window command and shortcut.
const ARRANGEMENTS: [&[(&str, &str)]; 5] = [
    &[
        ("左半邊", "left"),
        ("右半邊", "right"),
        ("上半部", "top"),
        ("下半部", "bottom"),
    ],
    &[
        ("左上角", "top-left"),
        ("右上角", "top-right"),
        ("左下角", "bottom-left"),
        ("右下角", "bottom-right"),
    ],
    &[
        ("左邊三分之一", "first-third"),
        ("中間三分之一", "center-third"),
        ("右邊三分之一", "last-third"),
        ("左邊三分之二", "first-two-thirds"),
        ("右邊三分之二", "last-two-thirds"),
    ],
    &[
        ("最大化高度", "maximize-height"),
        ("置中", "center"),
        ("加大", "larger"),
        ("縮小", "smaller"),
    ],
    &[("回到先前的大小", "restore")],
];

impl Nekoland {
    fn arrange_entries(&self) -> Vec<Entry> {
        let mut entries = Vec::new();
        for (index, group) in ARRANGEMENTS.iter().enumerate() {
            if index > 0 {
                entries.push(Entry::separator());
            }
            entries.extend(group.iter().map(|&(label, command)| {
                Entry::item(label, Command::Arrange(command)).shortcut(&self.shortcut_label(&format!("arrange-{command}")))
            }));
        }
        // Moving and sizing with the arrow keys, as Windows' and GNOME's window menus offer.
        entries.extend([
            Entry::separator(),
            Entry::item("以方向鍵移動", Command::Arrange("move")).shortcut(&self.shortcut_label("move-window")),
            Entry::item("以方向鍵調整大小", Command::Arrange("resize")).shortcut(&self.shortcut_label("resize-window")),
        ]);
        entries
    }
}

pub(crate) fn is_maximized(window: &Window) -> bool {
    match window.underlying_surface() {
        WindowSurface::Wayland(toplevel) => {
            crate::windows::committed_states(toplevel).contains(ToplevelState::Maximized)
        }
        WindowSurface::X11(surface) => surface.is_maximized(),
    }
}

pub(crate) fn close(window: &Window) {
    match window.underlying_surface() {
        WindowSurface::Wayland(toplevel) => toplevel.send_close(),
        WindowSurface::X11(surface) => {
            let _ = surface.close();
        }
    }
}

/// Where a menu `length` long starts along one axis to have its edge at `point`: after it,
/// or before it where it would pass `end`, kept from `start`.
/// Where among icons `widths` wide, left to right and ending at `right`, one `width` wide
/// whose left side is at `left` goes: the place that puts it nearest there.
fn reorder_slot(widths: &[i32], width: i32, right: i32, left: f64) -> usize {
    let mut at = right - width - widths.iter().sum::<i32>();
    let mut nearest = (0, f64::MAX);
    for slot in 0..=widths.len() {
        let distance = (f64::from(at) - left).abs();
        if distance < nearest.1 {
            nearest = (slot, distance);
        }
        at += widths.get(slot).copied().unwrap_or(0);
    }
    nearest.0
}

/// The order of the bar's icons after a drag left those on it `moved`: the ones `before`
/// named that are not on the bar now, as a VPN with nothing turned on, keep their place after
/// the one they followed.
fn merged_order(before: &[String], moved: Vec<String>) -> Vec<String> {
    let mut order = moved;
    for (index, name) in before.iter().enumerate() {
        if !order.contains(name) {
            let at = index
                .checked_sub(1)
                .and_then(|previous| order.iter().position(|placed| *placed == before[previous]))
                .map_or(0, |position| position + 1);
            order.insert(at, name.clone());
        }
    }
    order
}

fn menu_side(point: i32, length: i32, start: i32, end: i32) -> i32 {
    let at = if point + length <= end { point } else { point - length };
    at.max(start).min((end - length).max(start))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dragged_icon_goes_to_the_place_nearest_it() {
        // Three others 30 wide end at 200; the one dragged is 40 wide.
        let widths = [30, 30, 30];
        assert_eq!(reorder_slot(&widths, 40, 200, 0.0), 0);
        assert_eq!(reorder_slot(&widths, 40, 200, 70.0), 0);
        assert_eq!(reorder_slot(&widths, 40, 200, 90.0), 1);
        assert_eq!(reorder_slot(&widths, 40, 200, 160.0), 3);
        assert_eq!(reorder_slot(&[], 40, 200, 0.0), 0);
    }

    #[test]
    fn icons_not_on_the_bar_keep_their_place_in_the_order() {
        let names = |names: &[&str]| names.iter().map(std::string::ToString::to_string).collect::<Vec<_>>();
        let before = names(&["vpn", "sound", "network", "battery"]);
        assert_eq!(
            merged_order(&before, names(&["network", "sound", "battery"])),
            names(&["vpn", "network", "sound", "battery"])
        );
        let before = names(&["sound", "vpn", "battery"]);
        assert_eq!(
            merged_order(&before, names(&["battery", "sound"])),
            names(&["battery", "sound", "vpn"])
        );
        assert_eq!(merged_order(&[], names(&["sound"])), names(&["sound"]));
    }

    #[test]
    fn the_battery_is_filled_and_coloured_as_the_macs() {
        let battery = |percent, adapter| Battery { percent, charging: adapter, plugged_full: false, adapter, minutes: None };
        assert_eq!(battery_fill(battery(57, false), false), (0.57, None));
        // Low only on the battery, Low Power Mode before it, and never drawn empty.
        assert_eq!(battery_fill(battery(8, false), false), (0.08, Some(crate::fileinfo::RED)));
        assert_eq!(battery_fill(battery(8, true), false), (0.08, None));
        assert_eq!(battery_fill(battery(8, false), true), (0.08, Some(crate::fileinfo::YELLOW)));
        assert_eq!(battery_fill(battery(0, true), false).0, 0.04);
    }

    #[test]
    fn a_menu_turns_to_keep_its_corner_at_the_pointer() {
        // Room after the pointer: it starts there.
        assert_eq!(menu_side(100, 200, 6, 1914), 100);
        // None: it ends there.
        assert_eq!(menu_side(1850, 200, 6, 1914), 1650);
        // Room on neither side: kept on the output.
        assert_eq!(menu_side(150, 200, 6, 300), 6);
    }

    fn output() -> Size<i32, Logical> {
        Size::from((1920, 1080))
    }

    /// The bar reads the strip of wallpaper under it, wherever the way it is drawn puts it.
    #[test]
    fn the_wallpaper_under_the_bar_is_told_light_or_dark() {
        // Light along its top tenth, dark below, at the output's shape.
        let image = gdk_pixbuf::Pixbuf::new(gdk_pixbuf::Colorspace::Rgb, false, 8, 192, 108).unwrap();
        image.fill(0x101010ff);
        image.new_subpixbuf(0, 0, 192, 10).fill(0xf0f0f0ff);
        let original = (1920, 1080);
        assert!(!strip_is_dark(&image, original, config::WallpaperMode::Fill, output()));
        assert!(!strip_is_dark(&image, original, config::WallpaperMode::Fit, output()));
        // Centred on a taller output, its light top is below the bar, which is over black.
        let tall = Size::from((1920, 1600));
        assert!(strip_is_dark(&image, original, config::WallpaperMode::Center, tall));
    }

    fn entries() -> Vec<Entry> {
        vec![
            Entry::item("一", Command::Sleep),
            Entry::separator(),
            Entry::item("二", Command::Sleep).shortcut("Super+H"),
        ]
    }

    #[test]
    fn menus_stay_on_the_output() {
        let title = Rectangle::new((1880, 0).into(), (30, MENU_BAR_HEIGHT).into());
        let (rect, _) = MenuBar::place_menu(&entries(), title, false, output());
        assert!(rect.loc.x + rect.size.w <= 1920 - 6);
        assert_eq!(rect.loc.y, MENU_BAR_HEIGHT + GAP_BELOW_BAR);
    }

    #[test]
    fn rows_are_stacked_with_thin_separators() {
        let title = Rectangle::new((8, 0).into(), (36, MENU_BAR_HEIGHT).into());
        let (rect, rows) = MenuBar::place_menu(&entries(), title, false, output());
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[1].size.h, SEPARATOR_HEIGHT);
        assert_eq!(rows[2].loc.y, rows[1].loc.y + SEPARATOR_HEIGHT);
        assert_eq!(rect.size.h, MENU_PADDING * 2 + ROW_HEIGHT * 2 + SEPARATOR_HEIGHT);
    }

    #[test]
    fn submenus_open_beside_their_row_and_flip_at_the_edge() {
        let row = Rectangle::new((100, 200).into(), (208, ROW_HEIGHT).into());
        let (rect, _) = MenuBar::place_menu(&entries(), row, true, output());
        assert!(rect.loc.x > row.loc.x + row.size.w - SUBMENU_OVERLAP * 2);
        assert_eq!(rect.loc.y, row.loc.y - MENU_PADDING);

        let at_edge = Rectangle::new((1700, 200).into(), (208, ROW_HEIGHT).into());
        let (rect, _) = MenuBar::place_menu(&entries(), at_edge, true, output());
        assert!(rect.loc.x + rect.size.w <= at_edge.loc.x);
    }

    #[test]
    fn only_entries_that_do_something_can_be_reached() {
        let entries = entries();
        assert!(entries[0].reachable());
        assert!(!entries[1].reachable());
        assert!(!Entry::item("三", Command::Sleep).enabled(false).reachable());
        assert!(!Entry::note("音量 40%").reachable());
        assert!(!Entry::search_field("").reachable());
    }

    #[test]
    fn search_finds_entries_in_submenus_by_their_way_there() {
        let menus = vec![(
            "視窗".to_string(),
            vec![Entry {
                children: vec![Entry::item("左半邊", Command::Arrange("left"))],
                ..Entry::note("移動與調整大小")
            }],
        )];
        let found = searchable(&menus);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].label, "視窗 › 移動與調整大小 › 左半邊");
    }

    #[test]
    fn a_point_on_the_way_to_a_submenu_is_in_the_triangle() {
        let from = Point::from((100, 100));
        let top = Point::from((200, 50));
        let bottom = Point::from((200, 250));
        assert!(in_triangle(Point::from((150, 110)), from, top, bottom));
        assert!(!in_triangle(Point::from((150, 30)), from, top, bottom));
    }
}
