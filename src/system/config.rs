//! Settings read once at startup from `$XDG_CONFIG_HOME/nekoland/config.toml`.

use std::{collections::HashMap, path::PathBuf, process::Command};

use serde::{Deserialize, Serialize};

mod kinds;
mod defaults;
mod save;
mod programs;

pub(crate) use kinds::*;
pub(crate) use save::*;
pub(crate) use programs::*;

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
    /// How nekoland-lock looks, read by it alone; see crates/lock/src/main.rs.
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
    /// The rest of Good Lock's LockStar and ClockFace; see crates/lock/src/main.rs and the README.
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
    /// Programs, by the name of their executable, that asked to control windows in the
    /// background as an AI agent, and whether they may.
    pub agent_clients: std::collections::BTreeMap<String, bool>,
    /// Whether the target window shows an independent Agent cursor and highlight ring while an
    /// agent operates in the background.
    pub agent_visual_overlay: bool,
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
    /// The shortcuts applications were allowed through the GlobalShortcuts portal, by
    /// application ID: `{ "org.example.App" = { mute = { description = "靜音", keys =
    /// ["Ctrl+Alt+M"] } } }`.
    pub global_shortcuts: shortcuts::Grants,
    /// Whether the displays' colours are inverted, through their gamma ramps, so that it takes
    /// a display whose gamma can be set.
    pub invert_colors: bool,
    /// A filter the displays' colour matrix applies: `grayscale`, or the correction for
    /// `protanopia`, `deuteranopia` or `tritanopia`; `none` for none. It takes a display
    /// that has a colour matrix.
    pub color_filter: String,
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
