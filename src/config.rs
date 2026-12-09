//! Settings read once at startup from `$XDG_CONFIG_HOME/nekoland/config.toml`.

use std::{collections::HashMap, path::PathBuf, process::Command};

use serde::{Deserialize, Serialize};

// Not `deny_unknown_fields`: a setting an update takes out would leave the whole file unread;
// `unknown_keys` says which are passed over.
#[derive(Debug, Deserialize, Serialize)]
#[serde(default)]
pub struct Config {
    /// The display mode to ask for, as `WIDTHxHEIGHT`, at its fastest rate, or as
    /// `WIDTHxHEIGHT@HZ`; the display's preferred one otherwise.
    pub mode: Option<String>,
    /// The mode of single displays, by name, in place of `mode` for those.
    pub display_modes: std::collections::BTreeMap<String, String>,
    /// How many pixels a point is drawn with; worked out from the display's density otherwise.
    pub scale: Option<f64>,
    /// The scale of single displays, by name, in place of `scale` for those.
    pub display_scales: std::collections::BTreeMap<String, f64>,
    /// How far the picture is turned on the displays, clockwise, for one stood on its side.
    pub rotation: Rotation,
    /// The rotation of single displays, by name, in place of `rotation` for those.
    pub display_rotations: std::collections::BTreeMap<String, Rotation>,
    /// How many bits each colour is sent to the displays with, 8 or 10; a display or card
    /// that cannot take 10 keeps 8.
    pub color_depth: u32,
    /// The colour depth of single displays, by name, in place of `color_depth` for those.
    pub display_color_depths: std::collections::BTreeMap<String, u32>,
    /// Whether the displays that can follow the frames drawn with their refresh do.
    pub variable_refresh: bool,
    /// Variable refresh of single displays, by name, in place of `variable_refresh` for those.
    pub display_variable_refresh: std::collections::BTreeMap<String, bool>,
    /// Where single displays' top left corners are, in points, by name; one without a place
    /// goes to the right of the others.
    pub display_positions: std::collections::BTreeMap<String, [i32; 2]>,
    /// Which displays show the desktop, as Windows' Win+P offers: all of them side by side,
    /// all the same, the main one alone, or all but the main one.
    pub projection: Projection,
    /// The displays' names, as the connectors are, from left to right: the first is the main
    /// display, which has the menu bar and the Dock. Displays it leaves out follow in the
    /// order they were found.
    pub display_order: Vec<String>,
    /// The same as `projection = "duplicate"`, as it was written before there was a choice.
    pub mirror_displays: bool,
    /// Whether the frames drawn each second are counted in a corner of the screen.
    pub show_fps: bool,
    /// Whether Night Shift is on, off, or on from `night_shift_from` to `night_shift_to`, and
    /// how warm it is, from 0 to 1.
    pub night_shift: NightShift,
    pub night_shift_from: TimeOfDay,
    pub night_shift_to: TimeOfDay,
    pub night_shift_warmth: f64,
    /// The ICC profile whose calibration curves the displays' gamma ramps take, by its path.
    pub color_profile: Option<String>,
    /// Shell commands started once the compositor is up: the panel, the wallpaper, and so on.
    pub autostart: Vec<String>,
    pub terminal: String,
    pub launcher: String,
    /// What the launcher takes before the text to start searching with.
    pub launcher_search: String,
    pub volume_up: String,
    pub volume_down: String,
    pub volume_mute: String,
    pub brightness_up: String,
    pub brightness_down: String,
    /// The locker the screen is locked with.
    pub lock: String,
    /// The family of Nekoland's own text; Noto Sans CJK TC sets what it lacks.
    pub font: String,
    /// Seconds without input after which the screen locks; 0 for never.
    pub lock_after: u64,
    /// Whether nekoland-lock shows the wallpaper, and blurs it, rather than the paper alone.
    pub lock_wallpaper: bool,
    pub lock_blur: bool,
    /// How nekoland-lock looks, read by it alone; see lock/src/main.rs.
    pub lock_style: String,
    pub lock_clock_color: String,
    pub lock_clock_weight: String,
    pub lock_widgets: Vec<String>,
    pub lock_notices: String,
    pub lock_message: String,
    pub lock_show_name: bool,
    pub lock_power_buttons: bool,
    /// The apps at the lock's foot, left then right, by their desktop entries' IDs, and
    /// whether they open over the lock without the password, each alone above it.
    pub lock_shortcuts: Vec<String>,
    pub lock_shortcuts_unlocked: bool,
    pub lock_shortcuts_layout: String,
    pub lock_clock_font: String,
    pub lock_clock_size: String,
    pub lock_clock_align: String,
    pub lock_clock_seconds: bool,
    pub lock_show_date: bool,
    pub lock_world_clock: String,
    pub lock_world_clock_name: String,
    pub lock_weather_at: Vec<f64>,
    /// The wallpaper's subject cut out, which the lock draws over the time.
    pub lock_wallpaper_subject: String,
    pub lock_weather_name: String,
    /// Whether the locked screen dims to the time rather than going dark.
    pub lock_always_on: bool,
    pub lock_fingerprint: bool,
    pub lock_wallpaper_file: String,
    pub lock_dim: u32,
    pub lock_show_lock_icon: bool,
    pub lock_unlock_effect: String,
    pub lock_unlock_duration: u64,
    pub lock_sticker: String,
    pub lock_sticker_at: Vec<f64>,
    pub lock_sticker_size: u32,
    /// The rest of Good Lock's LockStar and ClockFace; see lock/src/main.rs and the README.
    pub lock_stickers: Vec<toml::Table>,
    pub lock_wallpaper_folder: String,
    pub lock_lock_icon: String,
    pub lock_lock_icon_file: String,
    pub lock_lock_icon_color: String,
    pub lock_unlock_color: String,
    pub lock_unlock_direction: String,
    pub lock_unlock_easing: String,
    pub lock_clock_text: String,
    pub lock_clock_image: String,
    pub lock_dial_numerals: String,
    pub lock_dial_hands: String,
    pub lock_clock_at: Vec<f64>,
    pub lock_notices_at: Vec<f64>,
    pub lock_message_at: Vec<f64>,
    pub lock_message_size: u32,
    pub lock_message_color: String,
    pub lock_message_opacity: u32,
    pub lock_always_on_widgets: bool,
    pub lock_always_on_stickers: bool,
    pub lock_always_on_brightness: u32,
    pub lock_fingerprint_effect: String,
    /// Seconds without input while locked after which the displays go dark; 0 to go by
    /// `screen_off_after` alone.
    pub lock_screen_off_after: u64,
    /// Seconds without input after which the displays go dark, and after which the
    /// computer sleeps; 0 for never.
    pub screen_off_after: u64,
    pub sleep_after: u64,
    /// The same two while a computer with a battery runs on it, as the Mac sets them apart;
    /// the two above hold on the power adapter.
    pub screen_off_after_battery: u64,
    pub sleep_after_battery: u64,
    /// When the computer saves energy, as the Mac's Low Power Mode: with power-profiles-daemon's
    /// power-saver profile, the battery drawn yellow.
    pub low_power_mode: LowPowerMode,
    /// Whether the built-in display dims a little on battery, as the Mac's does.
    pub dim_on_battery: bool,
    /// How far the battery charges, where its driver takes a limit that this user may set.
    pub charging: Charging,
    /// How many seconds a notification's banner stays when its program leaves it to Nekoland.
    pub notification_seconds: u64,
    /// Whether a notification's banner shows its text, or its title alone.
    pub notification_previews: bool,
    /// Whether Do Not Disturb also holds from `quiet_from` to `quiet_to` each day.
    pub quiet_scheduled: bool,
    pub quiet_from: TimeOfDay,
    pub quiet_to: TimeOfDay,
    /// The programs, by the name they send notifications under, whose banners never show.
    pub notifications_off: Vec<String>,
    /// Whether the keyboard goes to the window the pointer moves into, as GNOME's sloppy
    /// focus, instead of the one clicked.
    pub focus_follows_pointer: bool,
    /// Whether a window dragged to the display's edge fills the part of it that edge stands
    /// for: a side its half, a corner its quarter, the top all of it, the bottom a third.
    pub edge_tiling: bool,
    /// Whether windows, desktops and menus move to where they go, rather than jump there.
    pub animations: bool,
    /// The points left between windows the window commands put side by side, and around
    /// them; up to 64.
    pub window_gap: u32,
    /// What pointing into each corner of a display does, as the Mac's hot corners.
    pub hot_corner_top_left: HotCorner,
    pub hot_corner_top_right: HotCorner,
    pub hot_corner_bottom_left: HotCorner,
    pub hot_corner_bottom_right: HotCorner,
    /// What the power button does, and what closing the lid does with no other display.
    pub power_button: PowerAction,
    pub lid_close: PowerAction,
    /// Layer surfaces and windows drawn on glass, by the namespace or application ID they
    /// give, with the corner radius they draw themselves with.
    pub glass: HashMap<String, i32>,
    /// The applications kept in the Dock, by desktop entry name or application ID.
    pub dock: Vec<String>,
    /// The folders kept at the Dock's right end, before the Trash.
    pub stacks: Vec<Stack>,
    /// How the applications are shown: Super+A and the Dock's first button.
    pub apps_view: AppsView,
    /// The picture on the desktop, drawn by swaybg, and how it fills the output.
    pub wallpaper: Option<String>,
    pub wallpaper_mode: WallpaperMode,
    /// Whether the files in the Desktop folder show on the desktop, and in what order, from
    /// the top right corner down.
    pub desktop_icons: bool,
    pub desktop_sort: Sort,
    /// Whether the files stay where they are dragged on the desktop instead of in order.
    pub desktop_free: bool,
    /// How many minutes the launcher's clipboard history keeps what was copied: 0 keeps
    /// nothing, and a negative number keeps it without end.
    pub clipboard_history: i64,
    /// Programs, by the name of their executable, that asked to read the clipboard in the
    /// background as a clipboard manager does, and whether they may.
    pub clipboard_readers: std::collections::BTreeMap<String, bool>,
    /// Whether resting the pointer on a file on the desktop or in a Dock folder shows a
    /// panel of what it is and holds, after how many seconds, and in which style.
    pub hover_info: bool,
    pub hover_delay: f64,
    pub hover_style: HoverStyle,
    /// Whether the panel moves with the pointer over its file, and how far from the
    /// pointer it is.
    pub hover_follow: bool,
    pub hover_offset_x: i32,
    pub hover_offset_y: i32,
    /// The panel's sections left out: `icon`, `type`, `source`, `dates`, `file`,
    /// `location`, `notes` and `tags`; a kind by its name, or a field as `name/label`.
    pub hover_hide: Vec<String>,
    /// Whether the panel goes as soon as the pointer leaves its file, rather than when it
    /// rests on another; and whether large text is left unread, as FinderHover has them.
    pub hover_auto_hide: bool,
    pub hover_large_file_protection: bool,
    /// The panel on glass, or a plain one this opaque; its width, its text's size in
    /// points, and its spacing made tighter.
    pub hover_glass: bool,
    pub hover_opacity: f64,
    pub hover_width: i32,
    pub hover_font_size: f64,
    pub hover_compact: bool,
    pub clock_24h: bool,
    pub clock_weekday: bool,
    pub clock_seconds: bool,
    pub clock_date: bool,
    /// Whether the colon between the clock's hours and minutes flashes each second.
    pub clock_flash: bool,
    /// Whether the menu bar shows the network's and the sound's icons.
    pub menu_bar_network: bool,
    /// Whether the menu bar shows the VPN helper's profiles.
    pub menu_bar_vpn: bool,
    pub menu_bar_sound: bool,
    /// The battery in the menu bar, where there is one, and its percentage beside it.
    pub menu_bar_battery: bool,
    pub menu_bar_battery_percent: bool,
    /// The order of the menu bar's icons that Ctrl and a drag move, left to right: `battery`,
    /// `network`, `vpn`, `sound`, and `item:` before an application's item's ID. Ones not
    /// named go on the left.
    pub menu_bar_order: Vec<String>,
    /// The room between the menu bar's icons on its right, in pixels; up to 32.
    pub menu_bar_spacing: u32,
    /// Which of the system's readings the menu bar shows, each opening its panel: the CPU, the
    /// GPU, the memory, the disk, the network's speed, and the sensors' temperatures and power.
    pub stats_cpu: bool,
    pub stats_gpu: bool,
    pub stats_ram: bool,
    pub stats_disk: bool,
    pub stats_network: bool,
    pub stats_sensors: bool,
    /// What each reading shows in the bar, left to right, each with its own options.
    pub stats_cpu_widgets: Vec<StatsWidget>,
    pub stats_gpu_widgets: Vec<StatsWidget>,
    pub stats_ram_widgets: Vec<StatsWidget>,
    pub stats_disk_widgets: Vec<StatsWidget>,
    pub stats_network_widgets: Vec<StatsWidget>,
    pub stats_sensors_widgets: Vec<StatsWidget>,
    /// How many seconds apart each reading is read, 1 to 10.
    pub stats_cpu_interval: u32,
    pub stats_gpu_interval: u32,
    pub stats_ram_interval: u32,
    pub stats_disk_interval: u32,
    pub stats_network_interval: u32,
    pub stats_sensors_interval: u32,
    /// How many of the busiest processes the panels list, none for 0.
    pub stats_cpu_processes: u32,
    pub stats_gpu_processes: u32,
    pub stats_ram_processes: u32,
    pub stats_disk_processes: u32,
    pub stats_network_processes: u32,
    /// How many readings each panel's chart shows.
    pub stats_cpu_history: u32,
    pub stats_gpu_history: u32,
    pub stats_ram_history: u32,
    pub stats_disk_history: u32,
    pub stats_network_history: u32,
    pub stats_sensors_history: u32,
    /// The percent of use past which a notification tells of it, 0 for none: in all, and the
    /// CPU's by the kernel and by programs; the memory's free below its percent, its swap used
    /// and its pressure past theirs.
    pub stats_cpu_alert: u32,
    pub stats_cpu_alert_system: u32,
    pub stats_cpu_alert_user: u32,
    pub stats_gpu_alert: u32,
    pub stats_ram_alert: u32,
    pub stats_ram_alert_free: u32,
    pub stats_ram_alert_swap: u32,
    pub stats_ram_alert_pressure: u32,
    pub stats_disk_alert: u32,
    /// Whether the CPU's panel has a bar a core.
    pub stats_cpu_cores: bool,
    /// The GPU shown, by its name, the first found when empty or not found.
    pub stats_gpu_shown: String,
    /// The disk shown, by where it is mounted, and whether its panel shows the disks' SMART.
    pub stats_disk_mount: String,
    pub stats_disk_smart: bool,
    /// How the disk's and the network's panels scale their two speeds' lines to their peak.
    pub stats_disk_chart_scale: StatsScale,
    pub stats_network_chart_scale: StatsScale,
    /// The network's interface, the default route's when empty; its speeds in bits rather
    /// than bytes; the public address, which asks a service for it; the speed in KB/s under
    /// which the bar shows none; and whether its panel puts the upload first.
    pub stats_network_interface: String,
    pub stats_network_bits: bool,
    pub stats_network_public_ip: bool,
    pub stats_network_threshold: u32,
    pub stats_network_reverse: bool,
    /// Whether a notification tells of the network lost or back, of another interface, and of
    /// a new local or public address.
    pub stats_network_alert_connection: bool,
    pub stats_network_alert_interface: bool,
    pub stats_network_alert_address: bool,
    pub stats_network_alert_public_ip: bool,
    /// The sensors' readings the bar shows, by name: `hottest`, `power`, or a temperature's, a
    /// fan's or a voltage's; and past what each tells of it, in °C, or in W for `power`.
    pub stats_sensors_shown: Vec<String>,
    pub stats_sensors_alerts: std::collections::BTreeMap<String, u32>,
    /// Whether the readings are one item, opening a panel of them all, and whether
    /// temperatures are in Fahrenheit.
    pub stats_combined: bool,
    pub stats_fahrenheit: bool,
    /// Text the readings show as one item in place of their own looks, `$cpu`, `$gpu`, `$ram`,
    /// `$disk`, `$temp`, `$down`, `$up` and `$power` in it replaced by theirs; none unless set.
    pub stats_text: String,
    /// Whether the sensors' panel sets the speed of the fans that can be set, through
    /// `nekoland-fan` as root.
    pub stats_fan_control: bool,
    /// Whether the menu bar has its glass and tint, or shows the desktop through it, its text
    /// as dark or light as the wallpaper there needs.
    pub menu_bar_background: bool,
    /// The clock: Calendar's icon before it, the lunar date after it, its text as a format
    /// (empty for the one the options above make; `HH:mm | HH:mm@GMT+2 'LT'` also shows
    /// another zone), and what its place in the bar looks like.
    pub clock_icon: bool,
    pub clock_lunar: bool,
    pub clock_format: String,
    pub clock_style: ClockStyle,
    /// The next event beside the clock, with its title, and how it asks for attention when it
    /// is this many minutes away: by flashing, with a sound, or over the whole screen.
    pub clock_next_event: bool,
    pub clock_next_event_title: bool,
    pub clock_attention: bool,
    pub clock_attention_sound: bool,
    pub clock_attention_minutes: i32,
    pub clock_fullscreen_alert: bool,
    /// Whether resting the pointer on the clock opens its panel, as a click does.
    pub clock_open_on_hover: bool,
    /// The clock's panel: week numbers, the days of the months either side, the lunar date and
    /// the holidays, what marks a day that has events, how many weeks are shown and which
    /// weekday they begin on, whether the day picked stays picked once it closes, and whether
    /// resting the pointer on a day shows what is on it.
    pub calendar_week_numbers: bool,
    pub calendar_month_outline: bool,
    pub calendar_lunar: bool,
    pub calendar_holidays: bool,
    pub calendar_event_dots: EventDots,
    pub calendar_weeks: i32,
    pub calendar_first_weekday: i32,
    pub calendar_preserve_date: bool,
    pub calendar_peek: bool,
    /// What the list under the month holds: those that are over, those still to come, how
    /// many there are, a mark on those that repeat, the reminders that are late, and the
    /// events that take the whole day, with their details.
    pub calendar_show_finished: bool,
    pub calendar_show_future: bool,
    pub calendar_show_summary: bool,
    pub calendar_show_recurrence: bool,
    pub calendar_show_overdue: bool,
    pub calendar_show_all_day: bool,
    pub calendar_show_all_day_details: bool,
    /// Whether the Dock is drawn on glass, or on its tint alone.
    pub dock_glass: bool,
    /// How big the Dock's icons are, in logical pixels; the rest of the Dock grows with them.
    pub dock_size: i32,
    /// Whether the Dock slides off its edge until the pointer reaches it.
    pub dock_autohide: bool,
    /// The edge of the output the Dock is at.
    pub dock_position: DockPosition,
    /// Whether the Dock's icons grow as the pointer passes over them, as the Mac's do, and
    /// how big the one under it grows, as a multiple of their size.
    pub dock_magnify: bool,
    pub dock_magnify_scale: f64,
    /// Whether a dot under an icon says its application runs, and whether an icon bounces
    /// when clicked.
    pub dock_indicators: bool,
    pub dock_bounce: bool,
    /// Whether a minimized window goes into its application's icon, as the Mac's can, instead
    /// of a tile of its own.
    pub dock_minimize_into_app: bool,
    /// How a window goes into the Dock and comes back out.
    pub dock_minimize_effect: MinimizeEffect,
    /// Whether applications not kept stay in the Dock a while after they quit.
    pub dock_recents: bool,
    /// Whether the Dock shows only the windows of the desktop shown, as Windows' taskbar
    /// can, rather than those of every desktop.
    pub dock_this_desktop: bool,
    /// How solid the glass's tint is, from 0 to 1, and how strong its blur, from 0, none, to
    /// 1: of the menu bar and the Dock themselves, and of all other glass, menus,
    /// notifications and what shows behind windows, as through GTK's sidebars, whose tint
    /// and that of GTK's menus Settings gives GTK's look.
    pub bar_opacity: f64,
    pub bar_blur: f64,
    pub glass_opacity: f64,
    pub glass_blur: f64,
    /// How Nekoland's look draws window buttons, in GTK's programs and on the bars of X11
    /// windows.
    pub window_buttons: WindowButtons,
    pub natural_scroll: bool,
    pub tap_to_click: bool,
    /// From -1, slowest, to 1, fastest.
    pub pointer_speed: f64,
    /// How far scrolling goes, times what the mouse or touchpad sends.
    pub scroll_speed: f64,
    /// How many points across the cursor is drawn.
    pub cursor_size: i32,
    /// How many times the whole screen is magnified around the pointer; 1 is not at all.
    pub zoom: f64,
    /// The cursor theme and icon theme Nekoland draws with, by folder name; its own choice
    /// of common ones when empty.
    pub cursor_theme: String,
    pub icon_theme: String,
    /// Whether the pointer goes further the faster it is moved, as libinput's adaptive
    /// profile does, instead of as far however fast.
    pub pointer_acceleration: bool,
    /// Whether the buttons are swapped, for the left hand.
    pub left_handed: bool,
    /// Whether a touchpad ignores touches while keys are typed, and for a moment after.
    pub disable_while_typing: bool,
    /// Whether the computer's own display stays as it is, rather than turning as it is held.
    pub rotation_lock: bool,
    /// Whether touchpads are on, as the touchpad key turns them off and on again.
    pub touchpad: bool,
    /// The touchpad's gestures, as the Mac's: how many fingers swiping left or right go
    /// from desktop to desktop, up show every window, and down the windows of the
    /// application in front; and whether the thumb and three fingers pinched show the
    /// applications, and spread the desktop.
    pub swipe_desktops: Fingers,
    pub swipe_overview: Fingers,
    pub swipe_app_windows: Fingers,
    pub pinch_apps: bool,
    pub spread_desktop: bool,
    /// Whether three fingers drag what is under the pointer, as the Mac's accessibility
    /// setting has them; the swipes set to three fingers then take four.
    pub three_finger_drag: bool,
    /// Whether two fingers swiping in from the touchpad's right edge open the Notification Center.
    pub swipe_notification_center: bool,
    /// What starts dictation, or stops it, for Windows' Super+H.
    pub dictation: String,
    /// The XKB layout keys are read with, and its variant and options, as setxkbmap takes
    /// them: `us`, `dvorak`, `ctrl:nocaps`.
    pub keyboard_layout: String,
    pub keyboard_variant: String,
    pub keyboard_options: String,
    /// Whether a held key repeats; milliseconds it is held before it does, and how many
    /// times a second it then does.
    pub key_repeat: bool,
    pub repeat_delay: i32,
    pub repeat_rate: i32,
    /// Milliseconds after a key is let go within which pressing it again is taken for a
    /// bounce and ignored, for a hand that cannot keep still; 0 for every press.
    pub bounce_keys_ms: u32,
    /// Whether a modifier key let go on its own stays on for the next key pressed.
    pub sticky_keys: bool,
    /// Milliseconds a key is held before it counts, for a hand that brushes keys; a key held
    /// that long is sent when it is let go. 0 for every press.
    pub slow_keys_ms: u32,
    /// Keys of the configuration's own for actions, by action: `{ lock = ["Ctrl+Super+Q"] }`;
    /// an empty list leaves the action without keys. See the shortcuts crate.
    pub shortcuts: shortcuts::Custom,
    /// The keys an application does actions with where they are not the usual ones, by
    /// application ID: `{ emacs = { copy = "Alt+W" } }`; an empty string for none.
    pub app_shortcuts: shortcuts::AppKeys,
    /// Whether the displays' colours are inverted, through their gamma ramps, so that it takes
    /// a display whose gamma can be set.
    pub invert_colors: bool,
    /// A filter the displays' colour matrix applies: `grayscale`, or the correction for
    /// `protanopia`, `deuteranopia` or `tritanopia`; `none` for none. It takes a display
    /// that has a colour matrix.
    pub color_filter: String,
}

/// The ways the applications can be shown.
#[derive(Debug, Deserialize, Serialize, Clone, Copy, PartialEq, Default)]
#[serde(rename_all = "lowercase")]
pub enum AppsView {
    /// In the overview, under the desktops' bar, as GNOME does.
    #[default]
    Overview,
    /// Full screen pages of icons, as the Mac's Launchpad.
    Launchpad,
    /// Grouped by kind on one long page.
    Shelf,
    /// A list of kinds beside the icons of the one chosen.
    Sidebar,
}

/// Which displays show the desktop, and how, as Windows' four choices.
#[derive(Debug, Deserialize, Serialize, Clone, Copy, PartialEq, Default)]
#[serde(rename_all = "kebab-case")]
pub enum Projection {
    #[default]
    Extend,
    Duplicate,
    MainOnly,
    SecondOnly,
}

impl Projection {
    pub const ALL: [Projection; 4] = [Projection::MainOnly, Projection::Duplicate, Projection::Extend, Projection::SecondOnly];
}

/// A quarter turn of the picture, written as its degrees: 0, 90, 180 or 270.
#[derive(Debug, Deserialize, Serialize, Clone, Copy, PartialEq, Default)]
#[serde(try_from = "u16", into = "u16")]
pub struct Rotation(u16);

const QUARTER_TURN: u16 = 90;
const FULL_TURN: u16 = 360;

impl TryFrom<u16> for Rotation {
    type Error = String;

    fn try_from(degrees: u16) -> Result<Self, String> {
        (degrees.is_multiple_of(QUARTER_TURN) && degrees < FULL_TURN)
            .then_some(Rotation(degrees))
            .ok_or_else(|| format!("{degrees} is not 0, 90, 180 or 270"))
    }
}

impl From<Rotation> for u16 {
    fn from(rotation: Rotation) -> u16 {
        rotation.0
    }
}

impl Rotation {
    /// The output transform that turns the picture this far clockwise; Wayland's turn the
    /// other way.
    pub fn transform(self) -> smithay::utils::Transform {
        use smithay::utils::Transform;
        match self.0 {
            90 => Transform::_270,
            180 => Transform::_180,
            270 => Transform::_90,
            _ => Transform::Normal,
        }
    }
}

#[derive(Debug, Deserialize, Serialize, Clone, Copy, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum NightShift {
    Off,
    On,
    /// From the sun's setting to its rising where the time zone is.
    Sunset,
    Scheduled,
}

/// A time of day, in minutes since midnight, written as `HH:MM`.
#[derive(Debug, Deserialize, Serialize, Clone, Copy, PartialEq)]
#[serde(try_from = "String", into = "String")]
pub struct TimeOfDay(pub u16);

impl TryFrom<String> for TimeOfDay {
    type Error = String;

    fn try_from(text: String) -> Result<Self, String> {
        let parsed = text.split_once(':').and_then(|(hours, minutes)| {
            let (hours, minutes) = (hours.parse::<u16>().ok()?, minutes.parse::<u16>().ok()?);
            (hours < 24 && minutes < 60).then_some(hours * 60 + minutes)
        });
        parsed.map(TimeOfDay).ok_or_else(|| format!("{text:?} is not a time as HH:MM"))
    }
}

impl From<TimeOfDay> for String {
    fn from(time: TimeOfDay) -> String {
        format!("{:02}:{:02}", time.0 / 60, time.0 % 60)
    }
}

/// How the hover panel shows a file: all it holds, as the Mac's FinderHover, or its kind,
/// size and date alone, as Windows' tooltip.
#[derive(Debug, Deserialize, Serialize, Clone, Copy, PartialEq, Default)]
#[serde(rename_all = "lowercase")]
pub enum HoverStyle {
    #[default]
    Full,
    Tooltip,
}

/// One thing a reading shows in the menu bar, with its options; which of them a kind uses is
/// as GNOME-Stats has them.
#[derive(Debug, Deserialize, Serialize, Clone, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct StatsWidget {
    pub kind: StatsWidgetKind,
    /// The reading's name beside it.
    pub label: bool,
    pub color: StatsColor,
    /// What a chart is drawn on.
    pub frame: StatsFrame,
    /// A line chart's value over it.
    pub value: bool,
    /// How many readings a chart shows.
    pub history: u32,
    /// How a chart of two speeds scales them to their peak.
    pub scale: StatsScale,
    /// Two speeds the other way round; the memory's free in place of its use.
    pub reverse: bool,
    /// Speeds and the sensors' readings on two rows or one.
    pub rows: StatsRows,
    /// What tells two speeds apart.
    pub symbols: StatsSymbols,
    /// A text widget's text, filled in as `stats_text` is.
    pub text: String,
}

impl Default for StatsWidget {
    fn default() -> Self {
        Self {
            kind: StatsWidgetKind::Mini,
            label: true,
            color: StatsColor::Alert,
            frame: StatsFrame::Box,
            value: false,
            history: 24,
            scale: StatsScale::Linear,
            reverse: false,
            rows: StatsRows::Two,
            symbols: StatsSymbols::Arrows,
            text: String::new(),
        }
    }
}

#[derive(Debug, Deserialize, Serialize, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum StatsWidgetKind {
    /// The reading's name alone.
    Label,
    /// Its value as a number.
    #[default]
    Mini,
    /// Its last readings as a line; the disk's and the network's two speeds as two.
    LineChart,
    /// Its value as a bar; the network's two speeds as two.
    BarChart,
    /// The CPU's use, a bar a core.
    Cores,
    /// Its parts as a filled donut: the CPU's by the kernel and by programs, the memory's in
    /// use and cached.
    PieChart,
    /// Its value as a half circle with a needle.
    Tachometer,
    /// Its value as a ring.
    Ring,
    /// The memory's or the disk's use over its size.
    Memory,
    /// The network's or the disk's two speeds as numbers.
    Speed,
    /// Two speeds as two lines.
    NetworkChart,
    /// The sensors' readings `stats_sensors_shown` names.
    Sensors,
    /// Text with the readings in it.
    Text,
    /// A dot: the memory's pressure, the network connected.
    State,
    /// The reading's icon.
    Icon,
}

/// Ink, yellow and red past 80% and 90% as the bar's other readings; or ink alone.
#[derive(Debug, Deserialize, Serialize, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum StatsColor {
    #[default]
    Alert,
    Mono,
}

#[derive(Debug, Deserialize, Serialize, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum StatsFrame {
    None,
    /// A faint fill.
    #[default]
    Box,
    /// A faint outline.
    Frame,
}

#[derive(Debug, Deserialize, Serialize, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum StatsScale {
    #[default]
    Linear,
    Square,
    Cube,
    Log,
}

#[derive(Debug, Deserialize, Serialize, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum StatsRows {
    One,
    #[default]
    Two,
}

#[derive(Debug, Deserialize, Serialize, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum StatsSymbols {
    #[default]
    Arrows,
    Dots,
    Letters,
    None,
}

/// What the clock's place in the bar looks like.
#[derive(Debug, Deserialize, Serialize, Clone, Copy, PartialEq, Default)]
#[serde(rename_all = "lowercase")]
pub enum ClockStyle {
    /// As the bar's other items are, lit only when its panel is open.
    #[default]
    Plain,
    /// On a well of its own.
    Opaque,
    /// Drawn round with a line.
    Outline,
}

/// How Nekoland's look draws window buttons; the traffic lights' colours are those of
/// shell/gtk/window-buttons-soft.css and window-buttons-standard.css.
#[derive(Debug, Deserialize, Serialize, Clone, Copy, PartialEq, Default)]
#[serde(rename_all = "lowercase")]
pub enum WindowButtons {
    /// Glyphs on circles of the button fill.
    #[default]
    Plain,
    /// Traffic lights at half the Mac's saturation.
    Soft,
    /// Traffic lights in the Mac's colours.
    Standard,
}

/// What marks a day that has events, in the clock's panel.
#[derive(Debug, Deserialize, Serialize, Clone, Copy, PartialEq, Default)]
#[serde(rename_all = "lowercase")]
pub enum EventDots {
    None,
    /// One dot, in the text's colour.
    Neutral,
    /// One dot, in the colour of the calendar of the day's first event.
    #[default]
    Highlighted,
    /// A dot for each calendar that has events that day, up to three.
    Multiple,
}

/// How many fingers a touchpad gesture takes, or whether it is off.
#[derive(Debug, Deserialize, Serialize, Clone, Copy, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Fingers {
    Off,
    Three,
    Four,
}

impl Fingers {
    pub fn takes(self, fingers: u32) -> bool {
        matches!((self, fingers), (Self::Three, 3) | (Self::Four, 4))
    }
}

impl Config {
    /// Whether `gesture`'s swipe is of `fingers`: one of three takes four while three drag.
    pub fn swipe_takes(&self, gesture: Fingers, fingers: u32) -> bool {
        match gesture {
            Fingers::Three if self.three_finger_drag => fingers == 4,
            _ => gesture.takes(fingers),
        }
    }
}

#[derive(Debug, Deserialize, Serialize, Clone, Copy, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum HotCorner {
    None,
    /// The windows spread apart, as Super does.
    Overview,
    Apps,
    Lock,
}

/// What the power button or closing the lid does.
#[derive(Debug, Deserialize, Serialize, Clone, Copy, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum PowerAction {
    Sleep,
    /// Asks first, as the menu's 關機⋯ does.
    ShutDown,
    Lock,
    Ignore,
}

/// When Low Power Mode is on, as the Mac offers it.
#[derive(Debug, Deserialize, Serialize, Clone, Copy, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum LowPowerMode {
    Never,
    Always,
    /// Only while running on the battery.
    Battery,
    /// Only on the power adapter.
    Adapter,
}

/// How far the battery charges, as the Mac's Optimized Battery Charging and the 80% limit.
#[derive(Debug, Deserialize, Serialize, Clone, Copy, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Charging {
    Full,
    /// Held at 80% on the adapter until a little before it is usually pulled.
    Optimized,
    /// Never past 80%.
    Limit,
}

impl LowPowerMode {
    /// Whether it is on, on the adapter or not.
    pub fn on(self, adapter: bool) -> bool {
        match self {
            Self::Never => false,
            Self::Always => true,
            Self::Battery => !adapter,
            Self::Adapter => adapter,
        }
    }
}

impl AppsView {
    /// Whether the applications are on one long page, not pages of a grid.
    pub fn is_list(self) -> bool {
        matches!(self, AppsView::Shelf | AppsView::Sidebar)
    }
}

#[derive(Debug, Deserialize, Serialize, Clone, Copy, PartialEq, Default)]
#[serde(rename_all = "lowercase")]
pub enum WallpaperMode {
    #[default]
    Fill,
    Fit,
    Center,
}

impl WallpaperMode {
    pub fn name(self) -> &'static str {
        match self {
            WallpaperMode::Fill => "fill",
            WallpaperMode::Fit => "fit",
            WallpaperMode::Center => "center",
        }
    }
}

/// A folder in the Dock, and how it shows what is in it, as the Mac's stacks do.
#[derive(Debug, Deserialize, Serialize, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Stack {
    /// Where the folder is; `~` stands for the home folder.
    pub path: String,
    #[serde(default)]
    pub sort: Sort,
    #[serde(default)]
    pub show: Show,
    #[serde(default)]
    pub view: View,
}

#[derive(Debug, Deserialize, Serialize, Clone, Copy, PartialEq, Default)]
#[serde(rename_all = "lowercase")]
pub enum Sort {
    Name,
    #[default]
    Added,
    Modified,
    Created,
    Kind,
}

/// What the Dock shows for the folder: the folder's own icon, or its newest items piled up.
#[derive(Debug, Deserialize, Serialize, Clone, Copy, PartialEq, Default)]
#[serde(rename_all = "lowercase")]
pub enum Show {
    Folder,
    #[default]
    Stack,
}

/// The edge of the output the Dock is at.
#[derive(Debug, Deserialize, Serialize, Clone, Copy, PartialEq, Default)]
#[serde(rename_all = "lowercase")]
pub enum DockPosition {
    Left,
    #[default]
    Bottom,
    Right,
}

impl DockPosition {
    pub fn name(self) -> &'static str {
        match self {
            DockPosition::Left => "left",
            DockPosition::Bottom => "bottom",
            DockPosition::Right => "right",
        }
    }
}

/// How a window goes into the Dock: bent down into it as the Mac's Genie, or shrunk.
#[derive(Debug, Deserialize, Serialize, Clone, Copy, PartialEq, Default)]
#[serde(rename_all = "lowercase")]
pub enum MinimizeEffect {
    #[default]
    Genie,
    Scale,
}

impl MinimizeEffect {
    pub fn name(self) -> &'static str {
        match self {
            MinimizeEffect::Genie => "genie",
            MinimizeEffect::Scale => "scale",
        }
    }
}

/// How the folder's items open from the Dock.
#[derive(Debug, Deserialize, Serialize, Clone, Copy, PartialEq, Default)]
#[serde(rename_all = "lowercase")]
pub enum View {
    #[default]
    Fan,
    Grid,
    List,
    Auto,
}

impl Sort {
    pub fn name(self) -> &'static str {
        match self {
            Sort::Name => "name",
            Sort::Added => "added",
            Sort::Modified => "modified",
            Sort::Created => "created",
            Sort::Kind => "kind",
        }
    }
}

impl Show {
    fn name(self) -> &'static str {
        match self {
            Show::Folder => "folder",
            Show::Stack => "stack",
        }
    }
}

impl View {
    fn name(self) -> &'static str {
        match self {
            View::Fan => "fan",
            View::Grid => "grid",
            View::List => "list",
            View::Auto => "auto",
        }
    }
}

impl Stack {
    pub fn new(path: String) -> Self {
        Self {
            path,
            sort: Sort::default(),
            show: Show::default(),
            view: View::default(),
        }
    }

    /// The folder's path with `~` and `$HOME` put in.
    pub fn folder(&self) -> PathBuf {
        let home = std::env::var("HOME").unwrap_or_default();
        let path = match self.path.strip_prefix('~') {
            Some(rest) => format!("{home}{rest}"),
            None => self.path.replace("$HOME", &home),
        };
        PathBuf::from(path)
    }
}

/// The user's downloads folder, as `xdg-user-dirs` names it, written with `~`.
fn downloads() -> String {
    let home = std::env::var("HOME").unwrap_or_default();
    let named = std::fs::read_to_string(format!("{home}/.config/user-dirs.dirs"))
        .ok()
        .and_then(|text| {
            text.lines().find_map(|line| {
                let value = line.trim().strip_prefix("XDG_DOWNLOAD_DIR=")?;
                Some(value.trim_matches('"').replace("$HOME", "~"))
            })
        });
    named.unwrap_or_else(|| "~/Downloads".into())
}

impl Default for Config {
    // One field per setting: the length is the settings', and split it would scatter the defaults.
    #[allow(clippy::too_many_lines)]
    fn default() -> Self {
        Self {
            mode: None,
            scale: None,
            display_modes: Default::default(),
            display_scales: Default::default(),
            rotation: Rotation::default(),
            display_rotations: Default::default(),
            color_depth: 8,
            display_color_depths: Default::default(),
            variable_refresh: false,
            display_variable_refresh: Default::default(),
            display_positions: Default::default(),
            projection: Projection::default(),
            display_order: Vec::new(),
            mirror_displays: false,
            show_fps: false,
            autostart: Vec::new(),
            terminal: "foot".into(),
            launcher: "nekoland-launcher".into(),
            launcher_search: "--search=".into(),
            volume_up: "wpctl set-volume -l 1.0 @DEFAULT_AUDIO_SINK@ 5%+".into(),
            volume_down: "wpctl set-volume @DEFAULT_AUDIO_SINK@ 5%-".into(),
            volume_mute: "wpctl set-mute @DEFAULT_AUDIO_SINK@ toggle".into(),
            brightness_up: "brightnessctl set 5%+".into(),
            brightness_down: "brightnessctl set 5%-".into(),
            lock: "nekoland-lock".into(),
            font: "Ubuntu Sans".into(),
            lock_after: 0,
            lock_wallpaper: true,
            lock_blur: true,
            lock_style: "quiet".into(),
            lock_clock_color: String::new(),
            lock_clock_weight: String::new(),
            lock_widgets: vec!["battery".into(), "playing".into()],
            lock_notices: "count".into(),
            lock_message: String::new(),
            lock_show_name: true,
            lock_power_buttons: true,
            lock_shortcuts: Vec::new(),
            lock_shortcuts_unlocked: false,
            lock_shortcuts_layout: "corners".into(),
            lock_clock_font: String::new(),
            lock_clock_size: "medium".into(),
            lock_clock_align: "center".into(),
            lock_clock_seconds: false,
            lock_show_date: true,
            lock_world_clock: String::new(),
            lock_world_clock_name: String::new(),
            lock_weather_at: Vec::new(),
            lock_wallpaper_subject: String::new(),
            lock_weather_name: String::new(),
            lock_always_on: false,
            lock_fingerprint: true,
            lock_wallpaper_file: String::new(),
            lock_dim: 0,
            lock_show_lock_icon: false,
            lock_unlock_effect: "lift".into(),
            lock_unlock_duration: 560,
            lock_sticker: String::new(),
            lock_sticker_at: vec![0.78, 0.3],
            lock_sticker_size: 160,
            lock_stickers: Vec::new(),
            lock_wallpaper_folder: String::new(),
            lock_lock_icon: String::new(),
            lock_lock_icon_file: String::new(),
            lock_lock_icon_color: String::new(),
            lock_unlock_color: String::new(),
            lock_unlock_direction: String::new(),
            lock_unlock_easing: String::new(),
            lock_clock_text: String::new(),
            lock_clock_image: String::new(),
            lock_dial_numerals: String::new(),
            lock_dial_hands: String::new(),
            lock_clock_at: Vec::new(),
            lock_notices_at: Vec::new(),
            lock_message_at: Vec::new(),
            lock_message_size: 13,
            lock_message_color: String::new(),
            lock_message_opacity: 100,
            lock_always_on_widgets: false,
            lock_always_on_stickers: false,
            lock_always_on_brightness: 100,
            lock_fingerprint_effect: "ripple".into(),
            lock_screen_off_after: 0,
            screen_off_after: 0,
            sleep_after: 0,
            // The Mac's: the display off after two minutes on battery, and asleep soon after.
            screen_off_after_battery: 120,
            sleep_after_battery: 600,
            low_power_mode: LowPowerMode::Never,
            dim_on_battery: true,
            charging: Charging::Full,
            // logind's own: it powers off, which Nekoland asks about first.
            power_button: PowerAction::ShutDown,
            lid_close: PowerAction::Sleep,
            hot_corner_top_left: HotCorner::None,
            hot_corner_top_right: HotCorner::None,
            hot_corner_bottom_left: HotCorner::None,
            hot_corner_bottom_right: HotCorner::None,
            notification_seconds: 5,
            notification_previews: true,
            quiet_scheduled: false,
            quiet_from: TimeOfDay(22 * 60),
            quiet_to: TimeOfDay(7 * 60),
            notifications_off: Vec::new(),
            focus_follows_pointer: false,
            edge_tiling: true,
            animations: true,
            window_gap: 0,
            night_shift: NightShift::Off,
            // The Mac's custom schedule.
            night_shift_from: TimeOfDay(22 * 60),
            night_shift_to: TimeOfDay(7 * 60),
            night_shift_warmth: 0.7,
            color_profile: None,
            glass: HashMap::new(),
            dock: [
                "org.gnome.Nautilus",
                "org.gnome.TextEditor",
                "org.gnome.Calculator",
                "foot",
                "io.github.koukeneko.Nekoland.Store",
            ]
            .map(String::from)
            .to_vec(),
            stacks: vec![Stack::new(downloads())],
            apps_view: AppsView::default(),
            wallpaper: None,
            wallpaper_mode: WallpaperMode::default(),
            desktop_icons: true,
            desktop_sort: Sort::Name,
            desktop_free: false,
            clipboard_history: -1,
            clipboard_readers: Default::default(),
            hover_info: true,
            // FinderHover's own, after the pointer stops.
            hover_delay: 0.1,
            hover_style: HoverStyle::Full,
            hover_follow: false,
            hover_offset_x: 15,
            hover_offset_y: 15,
            // FinderHover leaves the attribute change date out until it is asked for.
            hover_hide: vec!["file/屬性修改日期".into()],
            hover_auto_hide: true,
            hover_large_file_protection: true,
            hover_glass: true,
            // FinderHover's own defaults, but for the width, which it starts at 400.
            hover_opacity: 0.98,
            hover_width: 300,
            hover_font_size: 11.0,
            hover_compact: false,
            clock_24h: true,
            clock_weekday: true,
            clock_seconds: false,
            clock_flash: false,
            menu_bar_network: true,
            menu_bar_vpn: true,
            menu_bar_sound: true,
            menu_bar_battery: true,
            menu_bar_battery_percent: false,
            menu_bar_order: Vec::new(),
            menu_bar_spacing: 8,
            stats_cpu: false,
            stats_gpu: false,
            stats_ram: false,
            stats_disk: false,
            stats_network: false,
            stats_sensors: false,
            stats_cpu_widgets: vec![StatsWidget::default()],
            stats_gpu_widgets: vec![StatsWidget::default()],
            stats_ram_widgets: vec![StatsWidget::default()],
            stats_disk_widgets: vec![StatsWidget::default()],
            stats_network_widgets: vec![StatsWidget { kind: StatsWidgetKind::Speed, ..StatsWidget::default() }],
            stats_sensors_widgets: vec![StatsWidget::default()],
            stats_cpu_interval: 2,
            stats_gpu_interval: 2,
            stats_ram_interval: 2,
            stats_disk_interval: 2,
            stats_network_interval: 2,
            stats_sensors_interval: 2,
            stats_cpu_processes: 5,
            stats_gpu_processes: 5,
            stats_ram_processes: 5,
            stats_disk_processes: 5,
            stats_network_processes: 5,
            stats_cpu_history: 60,
            stats_gpu_history: 60,
            stats_ram_history: 60,
            stats_disk_history: 60,
            stats_network_history: 60,
            stats_sensors_history: 60,
            stats_cpu_alert: 0,
            stats_cpu_alert_system: 0,
            stats_cpu_alert_user: 0,
            stats_gpu_alert: 0,
            stats_ram_alert: 0,
            stats_ram_alert_free: 0,
            stats_ram_alert_swap: 0,
            stats_ram_alert_pressure: 0,
            stats_disk_alert: 0,
            stats_cpu_cores: true,
            stats_gpu_shown: String::new(),
            stats_disk_mount: "/".into(),
            stats_disk_smart: true,
            stats_disk_chart_scale: StatsScale::Linear,
            stats_network_chart_scale: StatsScale::Linear,
            stats_network_interface: String::new(),
            stats_network_bits: false,
            stats_network_public_ip: false,
            stats_network_threshold: 0,
            stats_network_reverse: false,
            stats_network_alert_connection: false,
            stats_network_alert_interface: false,
            stats_network_alert_address: false,
            stats_network_alert_public_ip: false,
            stats_sensors_shown: vec!["hottest".into()],
            stats_sensors_alerts: std::collections::BTreeMap::new(),
            stats_combined: false,
            stats_fahrenheit: false,
            stats_text: String::new(),
            stats_fan_control: false,
            clock_date: true,
            menu_bar_background: true,
            clock_icon: false,
            clock_lunar: false,
            clock_format: String::new(),
            clock_style: ClockStyle::Plain,
            clock_next_event: false,
            clock_next_event_title: true,
            clock_attention: true,
            clock_attention_sound: false,
            clock_attention_minutes: 5,
            clock_fullscreen_alert: false,
            clock_open_on_hover: false,
            calendar_week_numbers: false,
            calendar_month_outline: true,
            calendar_lunar: true,
            calendar_holidays: true,
            calendar_event_dots: EventDots::Highlighted,
            calendar_weeks: 6,
            calendar_first_weekday: 0,
            calendar_preserve_date: false,
            calendar_peek: true,
            calendar_show_finished: true,
            calendar_show_future: true,
            calendar_show_summary: true,
            calendar_show_recurrence: true,
            calendar_show_overdue: true,
            calendar_show_all_day: true,
            calendar_show_all_day_details: true,
            dock_glass: true,
            dock_size: 40,
            dock_autohide: false,
            dock_position: DockPosition::Bottom,
            dock_magnify: true,
            dock_magnify_scale: 1.6,
            dock_indicators: true,
            dock_bounce: true,
            dock_minimize_into_app: false,
            dock_minimize_effect: MinimizeEffect::Genie,
            dock_recents: false,
            dock_this_desktop: false,
            bar_opacity: 0.5,
            bar_blur: 0.5,
            glass_opacity: 0.8,
            glass_blur: 0.5,
            window_buttons: WindowButtons::Plain,
            natural_scroll: false,
            tap_to_click: true,
            pointer_speed: 0.0,
            scroll_speed: 1.0,
            cursor_size: 24,
            zoom: 1.0,
            cursor_theme: String::new(),
            icon_theme: String::new(),
            pointer_acceleration: true,
            left_handed: false,
            disable_while_typing: true,
            // As the Mac comes: App Exposé off.
            swipe_desktops: Fingers::Three,
            swipe_overview: Fingers::Three,
            swipe_app_windows: Fingers::Off,
            pinch_apps: true,
            spread_desktop: true,
            three_finger_drag: false,
            swipe_notification_center: true,
            rotation_lock: false,
            touchpad: true,
            dictation: DICTATION.into(),
            keyboard_layout: "us".into(),
            keyboard_variant: String::new(),
            keyboard_options: String::new(),
            key_repeat: true,
            repeat_delay: 200,
            repeat_rate: 25,
            bounce_keys_ms: 0,
            sticky_keys: false,
            slow_keys_ms: 0,
            shortcuts: shortcuts::Custom::new(),
            app_shortcuts: shortcuts::AppKeys::new(),
            invert_colors: false,
            color_filter: "none".into(),
        }
    }
}

impl Config {
    /// The configuration file read, the defaults where there is none; an error for one that
    /// cannot be read or has a setting it cannot take.
    pub fn load() -> Result<Self, String> {
        let Some(path) = config_path() else {
            return Ok(Self::default());
        };
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(err) => return Err(format!("{}: {err}", path.display())),
        };
        let config: Self = toml::from_str(&text).map_err(|err| format!("{}: {err}", path.display()))?;
        for key in unknown_keys(&text, &config) {
            tracing::warn!("{}: no setting {key}, passed over", path.display());
        }
        Ok(config)
    }

    /// The scale the display named `display` is set to, if it is one it can be drawn at.
    pub fn scale_of(&self, display: &str) -> Option<f64> {
        self.display_scales.get(display).copied().or(self.scale).filter(|scale| usable_scale(*scale))
    }

    /// Gives each glass the look the configuration says, and says whether any changed.
    pub fn set_glass_look(&self) -> bool {
        use crate::glass::{set_look, Tier};
        // Not `||`: both are set, whichever changed.
        set_look(Tier::Bar, self.bar_opacity, self.bar_blur)
            | set_look(Tier::Menu, self.glass_opacity, self.glass_blur)
    }

    /// The keyboard's repeat delay and rate, as Wayland takes them: a rate of 0 repeats none.
    pub fn repeat(&self) -> (i32, i32) {
        (self.repeat_delay, if self.key_repeat { self.repeat_rate } else { 0 })
    }

    /// The keyboard's layout, variant and options, as XKB is given them.
    pub fn rotation_of(&self, display: &str) -> Rotation {
        self.display_rotations.get(display).copied().unwrap_or(self.rotation)
    }

    pub fn color_depth_of(&self, display: &str) -> u32 {
        self.display_color_depths.get(display).copied().unwrap_or(self.color_depth)
    }

    pub fn variable_refresh_of(&self, display: &str) -> bool {
        self.display_variable_refresh.get(display).copied().unwrap_or(self.variable_refresh)
    }

    /// Which displays show the desktop, `mirror_displays` read as duplicating.
    pub fn projection(&self) -> Projection {
        match self.projection {
            Projection::Extend if self.mirror_displays => Projection::Duplicate,
            projection => projection,
        }
    }

    pub fn keyboard(&self) -> [String; 3] {
        [&self.keyboard_layout, &self.keyboard_variant, &self.keyboard_options].map(String::clone)
    }

    /// The size the display named `display` is asked for, and the rate in hertz if one is
    /// named.
    pub fn wanted_mode(&self, display: &str) -> Option<((u16, u16), Option<u32>)> {
        parse_mode(self.display_modes.get(display).or(self.mode.as_ref())?)
    }
}

/// Whether a display can be drawn at `scale`: a 0, a negative or a NaN one leaves it no size.
pub fn usable_scale(scale: f64) -> bool {
    (0.5..=4.0).contains(&scale)
}

/// The top-level keys of `text` that are no setting of `config`, which was read from it: a
/// setting it has, even an optional one, is written back once read.
fn unknown_keys(text: &str, config: &Config) -> Vec<String> {
    let (Ok(table), Ok(toml::Value::Table(known))) = (text.parse::<toml::Table>(), toml::Value::try_from(config)) else {
        return Vec::new();
    };
    table.into_iter().map(|(key, _)| key).filter(|key| !known.contains_key(key)).collect()
}

/// `WIDTHxHEIGHT` or `WIDTHxHEIGHT@HZ`: the size, and the rate in hertz if one is named;
/// none for a size or rate of 0, which no display has.
pub fn parse_mode(mode: &str) -> Option<((u16, u16), Option<u32>)> {
    let (size, rate) = match mode.split_once('@') {
        Some((size, rate)) => (size, Some(rate.trim().parse().ok().filter(|rate| *rate > 0)?)),
        None => (mode, None),
    };
    let (width, height) = size.split_once('x')?;
    let size: (u16, u16) = (width.trim().parse().ok()?, height.trim().parse().ok()?);
    (size.0 > 0 && size.1 > 0).then_some((size, rate))
}

pub fn xkb([layout, variant, options]: &[String; 3]) -> smithay::input::keyboard::XkbConfig<'_> {
    smithay::input::keyboard::XkbConfig {
        layout,
        variant,
        options: Some(options.clone()).filter(|options| !options.is_empty()),
        ..Default::default()
    }
}

fn config_path() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(".config")))?;
    Some(base.join("nekoland/config.toml"))
}

/// A file beside the configuration, for what Nekoland keeps between sessions.
pub fn config_file(name: &str) -> Option<PathBuf> {
    config_path().map(|path| path.with_file_name(name))
}

/// Writes the Dock's kept applications back to the configuration file.
pub fn save_dock(dock: &[String]) {
    let quoted: Vec<String> = dock.iter().map(|app_id| format!("{app_id:?}")).collect();
    if let Err(err) = save_setting("dock", &format!("dock = [{}]", quoted.join(", "))) {
        tracing::warn!("{err}");
    }
}

/// Writes the order of the menu bar's icons back to the configuration file.
pub fn save_menu_bar_order(order: &[String]) {
    let quoted: Vec<String> = order.iter().map(|name| format!("{name:?}")).collect();
    if let Err(err) = save_setting("menu_bar_order", &format!("menu_bar_order = [{}]", quoted.join(", "))) {
        tracing::warn!("{err}");
    }
}

/// Writes what starts at login back to the configuration file.
pub fn save_autostart(autostart: &[String]) {
    let quoted: Vec<String> = autostart.iter().map(|command| format!("{command:?}")).collect();
    if let Err(err) = save_setting("autostart", &format!("autostart = [{}]", quoted.join(", "))) {
        tracing::warn!("{err}");
    }
}

/// Writes the Dock's folders back to the configuration file.
pub fn save_stacks(stacks: &[Stack]) {
    if let Err(err) = save_setting("stacks", &stacks_line(stacks)) {
        tracing::warn!("{err}");
    }
}

fn stacks_line(stacks: &[Stack]) -> String {
    let tables: Vec<String> = stacks
        .iter()
        .map(|stack| {
            format!(
                "{{ path = {:?}, sort = {:?}, show = {:?}, view = {:?} }}",
                stack.path,
                stack.sort.name(),
                stack.show.name(),
                stack.view.name()
            )
        })
        .collect();
    format!("stacks = [{}]", tables.join(", "))
}

/// Changes one setting, given as a line of TOML, for the settings application.
pub fn set(line: &str) -> Result<(), String> {
    let table: toml::Table = toml::from_str(line).map_err(|err| err.to_string())?;
    let mut keys = table.keys();
    match (keys.next(), keys.next()) {
        (Some(key), None) => {
            let Config { scale, display_scales, .. } = toml::from_str(line).map_err(|err| format!("{line}: {err}"))?;
            if !scale.into_iter().chain(display_scales.into_values()).all(usable_scale) {
                return Err(format!("{line}: a scale is from 0.5 to 4"));
            }
            save_setting(key, line)
        }
        _ => Err(format!("not one setting: {line}")),
    }
}

/// Takes the setting `key` out of the configuration file, back to its default.
pub fn unset(key: &str) -> Result<(), String> {
    save_setting(key.trim(), "")
}

/// Whether `changed`, which `with_setting` made line by line from `text`, differs from it in
/// `key` alone, set as `line` says; a file that was not TOML before is not compared.
fn changes_only(text: &str, changed: &str, key: &str, line: &str) -> bool {
    let (Ok(mut old), Ok(mut new)) = (text.parse::<toml::Table>(), changed.parse::<toml::Table>()) else {
        return true;
    };
    let wanted = line.parse::<toml::Table>().ok().and_then(|mut table| table.remove(key));
    old.remove(key);
    new.remove(key) == wanted && old == new
}

/// Puts `line` in the configuration file in place of the setting `key`, or before its
/// first table, if the file still reads as a configuration with it.
// shortcut: edits the file as text, so a setting written across several lines other than
// one item per line is left as it is; a TOML writer if that comes up.
fn save_setting(key: &str, line: &str) -> Result<(), String> {
    let path = config_path().ok_or("no home folder")?;
    let failed = |err: std::io::Error| format!("{}: {err}", path.display());
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(err) => return Err(failed(err)),
    };
    let changed = with_setting(&text, key, line);
    let config = toml::from_str::<Config>(&changed).map_err(|err| format!("{line}: {err}"))?;
    if !line.is_empty() && unknown_keys(&changed, &config).iter().any(|unknown| unknown == key) {
        return Err(format!("{line}: no such setting"));
    }
    if !changes_only(&text, &changed, key, line) {
        return Err(format!("{line}: the configuration file could not be changed for it alone"));
    }
    write_whole(&path, &changed).map_err(failed)
}

/// Writes a file whole or not at all, to the file a link there points to, as one linked from
/// a dotfiles folder.
pub fn write_whole(path: &std::path::Path, text: &str) -> std::io::Result<()> {
    use std::io::Write;
    let target = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let mut partial = target.clone().into_os_string();
    partial.push(".partial");
    std::fs::create_dir_all(path.parent().unwrap_or(path))?;
    let mut file = std::fs::File::create(&partial)?;
    file.write_all(text.as_bytes())?;
    // The one there keeps who may read it.
    if let Ok(old) = std::fs::metadata(&target) {
        file.set_permissions(old.permissions())?;
    }
    std::fs::rename(&partial, &target)?;
    // Written to the disk on a thread, as a slow disk would hold up the frame each setting
    // changes in; ext4 and Btrfs put a file renamed over another on the disk before the
    // rename, for a power cut in between. The rename itself is there once its folder is.
    let folder = std::fs::File::open(target.parent().unwrap_or(&target))?;
    let spawned = std::thread::Builder::new().name("nekoland-sync".into()).spawn(move || {
        if let Err(err) = file.sync_all().and_then(|()| folder.sync_all()) {
            tracing::warn!("{}: {err}", target.display());
        }
    });
    if let Err(err) = spawned {
        tracing::warn!("not written to the disk yet: {err}");
    }
    Ok(())
}

/// The configuration text with its `key = [...]` setting, on one line or several, replaced,
/// or taken out for an empty `line`.
fn with_setting(text: &str, key: &str, line: &str) -> String {
    let new = (!line.is_empty()).then(|| line.to_string());
    let mut out = Vec::new();
    let mut lines = text.lines();
    let mut replaced = false;
    while let Some(current) = lines.next() {
        // Top-level settings end where the first table starts.
        if !replaced && current.trim_start().starts_with('[') {
            out.extend(new.clone());
            replaced = true;
        }
        let (name, value) = current.split_once('=').unwrap_or((current, ""));
        if name.trim() == key && !replaced {
            // An array that goes on past this line ends at the line closing it: where what
            // was taken reads as a whole setting, with a comment after it or not.
            let mut setting = current.to_string();
            while value.trim_start().starts_with('[') && setting.parse::<toml::Table>().is_err() {
                match lines.next() {
                    Some(next) => {
                        setting.push('\n');
                        setting.push_str(next);
                    }
                    None => break,
                }
            }
            out.extend(new.clone());
            replaced = true;
        } else {
            out.push(current.to_string());
        }
    }
    if !replaced {
        out.extend(new);
    }
    out.join("\n") + "\n"
}

/// Text quoted for a shell, as one word.
pub fn quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

/// Draws a wallpaper with swaybg, if there is one; the program is returned, to be stopped
/// when the wallpaper changes.
pub fn start_wallpaper(path: Option<&str>, mode: WallpaperMode) -> Option<std::process::Child> {
    let path = expand_home(path?);
    Command::new("swaybg")
        .args(["-m", mode.name(), "-i", &path])
        .spawn()
        .inspect_err(|err| tracing::warn!("swaybg: {err}"))
        .ok()
}

/// A path with `~` at its start made the home folder's.
pub fn expand_home(path: &str) -> String {
    let home = std::env::var("HOME").unwrap_or_default();
    path.replacen('~', &home, 1)
}

/// nerd-dictation, offline: started by the key, ended by it again.
// It types through wtype, which reaches Wayland windows by the virtual keyboard protocol;
// the cookie it leaves in the temporary folder holds the process listening, if one still is.
const DICTATION: &str = "if ! command -v nerd-dictation >/dev/null || ! command -v wtype >/dev/null; then \
    notify-send -i audio-input-microphone-symbolic '無法語音輸入' '需要 nerd-dictation 與 wtype'; \
    elif kill -0 \"$(cat \"${TMPDIR:-/tmp}/nerd-dictation.cookie\" 2>/dev/null)\" 2>/dev/null; then nerd-dictation end; \
    else exec nerd-dictation begin --simulate-input-tool=WTYPE; fi";

/// Does what GIO does for a launcher or a file manager on a thread of its own: GIO forks and
/// waits, tens of milliseconds, more for applications started over D-Bus, and a file on a
/// network folder answers at the network's pace.
fn gio_on_a_thread(what: &str, work: impl FnOnce() -> Result<(), gio::glib::Error> + Send + 'static) {
    let named = what.to_string();
    let spawned = std::thread::Builder::new()
        .name("nekoland-gio".into())
        .spawn(move || {
            if let Err(err) = work() {
                tracing::warn!("{named}: {err}");
            }
        });
    if let Err(err) = spawned {
        tracing::warn!("could not start a thread for {what}: {err}");
    }
}

/// Starts the application of a desktop entry, as `org.gnome.Calculator.desktop`, with
/// `files` to open, if any.
pub fn launch(desktop_id: &str, files: Vec<PathBuf>) {
    use gio::prelude::*;
    mark_started();
    let id = desktop_id.to_string();
    gio_on_a_thread(desktop_id, move || {
        let app = gio::DesktopAppInfo::new(&id)
            .ok_or_else(|| gio::glib::Error::new(gio::IOErrorEnum::NotFound, "no such desktop entry"))?;
        let files: Vec<gio::File> = files.iter().map(gio::File::for_path).collect();
        app.launch(&files, None::<&gio::AppLaunchContext>)
    });
}

/// Opens `uri` with the application chosen for its kind.
pub fn open_uri(uri: &str) {
    mark_started();
    let owned = uri.to_string();
    gio_on_a_thread(uri, move || {
        gio::AppInfo::launch_default_for_uri(&owned, None::<&gio::AppLaunchContext>)
    });
}

/// Moves each of `paths` to the trash.
pub fn trash(paths: Vec<PathBuf>) {
    use gio::prelude::*;
    gio_on_a_thread("trash", move || {
        for path in &paths {
            if let Err(err) = gio::File::for_path(path).trash(gio::Cancellable::NONE) {
                tracing::warn!("{}: {err}", path.display());
            }
        }
        Ok(())
    });
}

/// Has a helper that is only listened to end when the thread starting it does, and so when
/// this compositor does however it ends: one with nothing more to write never finds its
/// pipe closed, and stayed behind.
pub fn ends_with_us(command: &mut Command) -> &mut Command {
    // SAFETY: prctl is all that runs between the fork and the exec, and may there.
    unsafe {
        std::os::unix::process::CommandExt::pre_exec(command, || {
            libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
            Ok(())
        })
    }
}

/// Starts a shell command as a client of this compositor.
pub fn spawn(command: &str) {
    spawned(command);
}

/// Starts a shell command the user asked to see something with, as Settings for a page: one
/// already running that it asks may then come forward.
pub fn spawn_asked(command: &str) {
    mark_started();
    spawned(command);
}

/// Runs `command` with `sh`, as `spawn` does, and gives the shell's process id.
pub fn spawned(command: &str) -> Option<u32> {
    let mut shell = Command::new("sh");
    shell.arg("-c").arg(command);
    crate::xsettings::set_qt_style(&mut shell);
    reaped(&mut shell).inspect_err(|err| tracing::warn!("{command}: {err}")).ok()
}

/// Starts `command` and gives its process id, waited for off the compositor's thread, or it
/// would stay a zombie, which a check such as dictation's `kill -0` takes for still running.
pub fn reaped(command: &mut Command) -> std::io::Result<u32> {
    let mut child = command.spawn()?;
    let pid = child.id();
    let waited = std::thread::Builder::new()
        .name("nekoland-spawn".into())
        .spawn(move || child.wait());
    if let Err(err) = waited {
        tracing::warn!("process {pid} not waited for: {err}");
    }
    Ok(pid)
}

/// When the user last had Nekoland start a program or ask one to show something, not yet
/// spent on a window that came forward.
static STARTED: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);

/// Marks that the user just had Nekoland ask a program, which may already be running, to show
/// something. Only for what the user asked to see: what Nekoland starts on its own, as a
/// reminder's sound, would let any program in the background come forward.
pub fn mark_started() {
    if let Ok(mut started) = STARTED.lock() {
        *started = Some(std::time::Instant::now());
    }
}

/// Whether the user had Nekoland ask a program to show something less than `secs` seconds
/// ago, as Settings for a page or a browser for a link: one already running comes forward with
/// a token it made itself, from no input of the user's. One window may come forward for it,
/// so a true answer spends it.
// shortcut: Nekoland cannot tell which client it asked, so the first one not holding the
// keyboard to ask within `secs` is let in, even a program in the background that was not
// asked; making a token with XdgActivationState::create_external_token and handing it on as
// XDG_ACTIVATION_TOKEN and DESKTOP_STARTUP_ID, and through GIO's AppLaunchContext, ties it to
// the program started, and this can then go.
pub fn take_started(secs: u64) -> bool {
    let Ok(mut started) = STARTED.lock() else {
        return false;
    };
    let lately = started.is_some_and(|at| at.elapsed().as_secs() < secs);
    if lately {
        *started = None;
    }
    lately
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_helper_ends_with_the_thread_that_started_it() {
        let started = std::thread::spawn(|| ends_with_us(Command::new("sleep").arg("30")).spawn().unwrap());
        let ended = started.join().unwrap().wait().unwrap();
        assert_eq!(std::os::unix::process::ExitStatusExt::signal(&ended), Some(libc::SIGTERM));
    }

    #[test]
    fn what_the_user_asked_to_see_lets_one_window_forward() {
        mark_started();
        assert!(take_started(10));
        assert!(!take_started(10));
        mark_started();
        assert!(!take_started(0));
    }

    #[test]
    fn a_program_started_leaves_no_zombie() {
        let pid = reaped(&mut Command::new("true")).unwrap() as libc::pid_t;
        // A zombie still answers a signal of 0; one waited for is gone.
        let gone = (0..100).any(|_| {
            std::thread::sleep(std::time::Duration::from_millis(50));
            (unsafe { libc::kill(pid, 0) }) != 0
        });
        assert!(gone);
    }

    #[test]
    fn a_setting_written_in_another_text_is_not_taken_for_one() {
        let text = "note = \"\"\"\ndock = [\"a\"]\n\"\"\"\n";
        let changed = with_setting(text, "dock", "dock = [\"b\"]");
        assert!(!changes_only(text, &changed, "dock", "dock = [\"b\"]"));
        let text = "dock = [\"a\"]\nterminal = \"foot\"\n";
        let changed = with_setting(text, "dock", "dock = [\"b\"]");
        assert!(changes_only(text, &changed, "dock", "dock = [\"b\"]"));
        assert!(changes_only(text, &with_setting(text, "dock", ""), "dock", ""));
    }

    #[test]
    fn the_dock_line_is_replaced_where_it_is() {
        let text = "terminal = \"foot\"\ndock = [\n    \"a\",\n    \"b\",\n]\nmode = \"1920x1080\"\n";
        assert_eq!(
            with_setting(text, "dock", "dock = [\"b\"]"),
            "terminal = \"foot\"\ndock = [\"b\"]\nmode = \"1920x1080\"\n"
        );
        assert_eq!(
            with_setting("terminal = \"foot\"\n", "dock", "dock = []"),
            "terminal = \"foot\"\ndock = []\n"
        );
    }

    #[test]
    fn a_comment_after_an_array_keeps_the_lines_after_it() {
        let text = "dock = [\"a\"]  # kept\nlock_after = 300\n";
        assert_eq!(
            with_setting(text, "dock", "dock = [\"b\"]"),
            "dock = [\"b\"]\nlock_after = 300\n"
        );
        let text = "autostart = [\n    \"a\",\n    # the input method\n    \"b\",\n]  # login\nscale = 2\n";
        assert_eq!(
            with_setting(text, "autostart", "autostart = []"),
            "autostart = []\nscale = 2\n"
        );
    }

    #[test]
    fn a_plain_setting_is_replaced_alone_and_added_before_tables() {
        let text = "clock_24h = true\ndock = [\n    \"a\",\n]\n[glass]\nwaybar = 12\n";
        assert_eq!(
            with_setting(text, "clock_24h", "clock_24h = false"),
            "clock_24h = false\ndock = [\n    \"a\",\n]\n[glass]\nwaybar = 12\n"
        );
        assert_eq!(
            with_setting(text, "dock_glass", "dock_glass = false"),
            "clock_24h = true\ndock = [\n    \"a\",\n]\ndock_glass = false\n[glass]\nwaybar = 12\n"
        );
    }

    #[test]
    fn times_of_day_are_read_and_written_as_hours_and_minutes() {
        assert_eq!(TimeOfDay::try_from("07:30".to_string()), Ok(TimeOfDay(450)));
        assert_eq!(String::from(TimeOfDay(22 * 60)), "22:00");
        for bad in ["24:00", "7:60", "7", "noon"] {
            assert!(TimeOfDay::try_from(bad.to_string()).is_err(), "{bad}");
        }
    }

    #[test]
    fn an_unset_setting_is_taken_out() {
        let text = "scale = 1.5\ndock = [\n    \"a\",\n]\n[glass]\nwaybar = 12\n";
        assert_eq!(
            with_setting(text, "dock", ""),
            "scale = 1.5\n[glass]\nwaybar = 12\n"
        );
        assert_eq!(with_setting(text, "mode", ""), text);
    }

    #[test]
    fn stacks_are_written_back_as_they_are_read() {
        let stack = Stack {
            path: "~/下載".into(),
            sort: Sort::Kind,
            show: Show::Folder,
            view: View::Grid,
        };
        let stacks = vec![stack, Stack::new("~/Downloads".into())];
        let config: Config = toml::from_str(&stacks_line(&stacks)).unwrap();
        assert_eq!(config.stacks, stacks);
    }

    #[test]
    fn wanted_mode_parses_width_height_and_rate() {
        let wanted = |mode: &str| {
            Config {
                mode: Some(mode.into()),
                ..Config::default()
            }
            .wanted_mode("HDMI-A-1")
        };
        assert_eq!(wanted("1920x1080"), Some(((1920, 1080), None)));
        assert_eq!(wanted("2560x1440@144"), Some(((2560, 1440), Some(144))));
        // A display's own mode goes before the one all share.
        let config = Config {
            mode: Some("1920x1080".into()),
            display_modes: [("DP-1".to_string(), "2560x1440@144".to_string())].into(),
            ..Config::default()
        };
        assert_eq!(config.wanted_mode("DP-1"), Some(((2560, 1440), Some(144))));
        assert_eq!(config.wanted_mode("HDMI-A-1"), Some(((1920, 1080), None)));
    }

    #[test]
    fn wanted_mode_rejects_malformed_values() {
        for mode in ["1920", "x1080", "widexhigh", "1920x1080@", "1920x1080@fast"] {
            let config = Config {
                mode: Some(mode.into()),
                ..Config::default()
            };
            assert_eq!(config.wanted_mode("HDMI-A-1"), None, "{mode}");
        }
    }

    #[test]
    fn glass_names_layers_with_their_corner_radius() {
        let config: Config = toml::from_str("[glass]\npanel = 0\ndock = 18").unwrap();
        assert_eq!(
            config.glass,
            HashMap::from([("panel".into(), 0), ("dock".into(), 18)])
        );
    }

    #[test]
    fn modes_are_read_with_or_without_a_rate() {
        for (mode, read) in [
            ("1920x1080", Some(((1920, 1080), None))),
            (" 2560 x 1440 @ 144 ", Some(((2560, 1440), Some(144)))),
            ("1920x1080@", None),
            ("0x1080", None),
            ("1920x0@60", None),
            ("1920x1080@0", None),
            ("1920x1080x60", None),
            ("", None),
            ("big", None),
        ] {
            assert_eq!(parse_mode(mode), read, "{mode:?}");
        }
    }

    #[test]
    fn an_unknown_key_is_passed_over_and_a_bad_value_refused() {
        let text = "moed = \"1x1\"\nscale = 2.0\nterminal = \"foot\"\n";
        let config: Config = toml::from_str(text).unwrap();
        assert_eq!(config.scale, Some(2.0));
        assert_eq!(unknown_keys(text, &config), ["moed"]);
        assert!(toml::from_str::<Config>("scale = \"big\"\nterminal = \"foot\"\n").is_err());
    }

    #[test]
    fn a_scale_a_display_cannot_be_drawn_at_is_not_used() {
        for (scale, used) in [(1.5, Some(1.5)), (0.0, None), (-1.0, None), (f64::NAN, None), (1e9, None)] {
            let config = Config { scale: Some(scale), ..Config::default() };
            assert_eq!(config.scale_of("DP-1"), used, "{scale}");
        }
        let config = Config {
            scale: Some(2.0),
            display_scales: [("DP-1".to_string(), 0.0)].into(),
            ..Config::default()
        };
        assert_eq!(config.scale_of("DP-1"), None);
        assert_eq!(config.scale_of("HDMI-A-1"), Some(2.0));
    }
}
