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

use cairo::ImageSurface;
use smithay::{
    backend::renderer::element::Id,
    desktop::{Window, WindowSurface},
    reexports::{
        wayland_protocols::xdg::shell::server::xdg_toplevel::State as ToplevelState,
        wayland_server::protocol::wl_surface::WlSurface,
    },
    utils::{Logical, Point, Rectangle, Size},
};

use crate::{
    config,
    dbus::{AppMenuAddress, Bus, MenuAction, MenuEntry, Request, StatusItem},
    clockbar::Face,
    clockmenu::ClockPanel,
    control::{ease_out, ControlCenter, OPEN_TIME},
    dock::DockCommand,
    glass::Tier,
    notification_center::NotificationCenter,
    stats::View,
    system::{Battery, Network, Volume},
    text::Picture,
    windows::is_managed,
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
// Menu layout sizes from common::menu_size; individual submodules import the subset they draw with.
use crate::menu_size::SUBMENU_OVERLAP;
/// The Help menu's search row: a field and room around it.
const SEARCH_HEIGHT: i32 = FIELD_HEIGHT + 6;
const MENU_PADDING: i32 = crate::radius::MENU_GAP;
pub(crate) const MENU_RADIUS: i32 = crate::radius::MENU;
pub(crate) const GAP_BELOW_BAR: i32 = 4;
const MAX_SEARCH_RESULTS: usize = 14;
/// How often the screen recorder's file is looked at.
const RECORDING_POLL: Duration = Duration::from_secs(1);
/// How long to wait before restarting a menu bar worker that exited unexpectedly.
const WORKER_RETRY: Duration = Duration::from_secs(5);

/// What 截圖's recording file says.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct RecordingState {
    on: bool,
    paused: bool,
    /// Whether clicks are shown in it.
    clicks: bool,
    /// Whether it takes sound.
    sound: bool,
}

#[derive(Default)]
struct RecordingWatcher {
    updates: Option<Receiver<RecordingState>>,
    retry_after: Option<Instant>,
}

impl RecordingWatcher {
    fn state() -> RecordingState {
        let Some(text) = std::env::var_os("XDG_RUNTIME_DIR")
            .and_then(|dir| std::fs::read_to_string(std::path::Path::new(&dir).join(RECORDING_FILE)).ok())
        else {
            return RecordingState::default();
        };
        // The file names the recorder's process first, or that it is paused; one that ended
        // leaves the file behind.
        let first = text.lines().next().unwrap_or_default().trim();
        let paused = first == "paused";
        let alive = first
            .parse::<u32>()
            .is_ok_and(|pid| std::path::Path::new(&format!("/proc/{pid}")).exists());
        RecordingState {
            on: paused || alive,
            paused,
            clicks: text.lines().any(|line| line == "clicks"),
            sound: text.lines().any(|line| line.starts_with("arg\t--audio=")),
        }
    }

    fn spawn() -> Option<Receiver<RecordingState>> {
        let (tx, rx) = mpsc::channel();
        std::thread::Builder::new()
            .name("nekoland-rec".into())
            .spawn(move || {
                let mut prev = None;
                loop {
                    let current = Self::state();
                    if prev != Some(current) {
                        if tx.send(current).is_err() {
                            break;
                        }
                        if prev.is_some() || current.on {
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
    /// One of Nekoland's actions, as its keys would do it, by its ID in the shortcuts.
    Shortcut(&'static str),
    /// A program's shortcut, as its keys would set it off: the program's application ID and
    /// its own ID for the shortcut.
    GlobalShortcut(String, String),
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
    /// The button that pauses 截圖's recording, or goes on with it.
    RecordingPause,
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
    Network(crate::network::Panel),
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
    popup_as!(network_panel, network_panel_mut, Network, crate::network::Panel);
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
    network_panel: bool,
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
    pub(crate) recording_paused: bool,
    /// Whether the recording shows clicks.
    pub(crate) recording_clicks: bool,
    /// Whether the recording takes sound.
    pub(crate) recording_sound: bool,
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
    /// The Notification Center going back out to the right once closed; it takes no pointer.
    pub(crate) notifications_aside: Option<NotificationCenter>,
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
            recording_paused: false,
            recording_clicks: false,
            recording_sound: false,
            sound: None,
            mixer: None,
            in_use: Default::default(),
            users: Vec::new(),
            screen_client: None,
            island_width: 0.0,
            island_stepped: Instant::now(),
            island_seen: Default::default(),
            island_aside: None,
            notifications_aside: None,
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

type WallpaperKey = (Option<String>, config::WallpaperMode, Size<i32, Logical>);


mod draw;
mod input;
mod menus;

pub(crate) use draw::{colors, draw_field, font, network_icon, show_text, sound_icon, text_size};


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
    use crate::menu_size::{ROW_HEIGHT, SEPARATOR_HEIGHT};
    use super::draw::{battery_fill, in_triangle, searchable, strip_is_dark};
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
