//! The system's readings in the menu bar, after Stats on the Mac: the CPU, the GPU, the
//! memory, the disk, the network's speed and the sensors' temperatures and power, each as the
//! widgets its settings list, and each opening a panel in the control center's glass with its
//! history, what makes it up and the processes that use the most of it.
//!
//! A thread reads /proc and sysfs while any is shown, each reading as often as its settings
//! ask, so that nothing is read on the compositor's thread. A new reading slides into the lines, the bars
//! grow to it, and a panel fades in, out, and into another's as the pointer moves along.
//!
//! Under WSL, where Linux is shown none of the machine's sensors, the same thread reads what
//! Windows' performance counters tell without an administrator's rights (`Host`).

use std::{
    collections::{HashMap, HashSet, VecDeque},
    path::PathBuf,
    sync::{
        mpsc::{self, Receiver, Sender},
        Mutex,
    },
    time::{Duration, Instant},
};

use cairo::{Context, LinearGradient};
use smithay::{backend::renderer::element::Id, utils::{Logical, Point, Rectangle}};

use crate::{
    config::{Config, StatsWidget},
    menubar::{font, text_size},
    radius,
    text::Picture,
};

use common::gpu;
pub use gpu::Gpu;

type Rgb = (f64, f64, f64);

mod bar;
mod collect;
mod format;
mod panel;

pub(crate) use collect::busy_apps;
use format::temperature_text;

/// The most readings a panel's line holds, as its setting may ask.
const HISTORY: usize = 300;
/// How long a new reading takes to slide in and the bars to grow to it.
const SETTLE: f64 = 0.4;
const SETTLE_STEPS: f64 = 4.0;
const MAX_PROCESSES: usize = 10;
/// How long apart the busiest processes are read behind a closed panel: every fifth reading
/// at one a second, a little under five seconds so that the fifth is not a moment early.
const LISTS_EVERY: Duration = Duration::from_millis(4500);
/// Where a value turns yellow, and red, as in Stats.
const WARN: f64 = 0.8;
const ALERT: f64 = 0.9;
/// The least a line of speeds is scaled to, so that a quiet network is not drawn as a busy one.
const LEAST_SPEED: f64 = 64.0 * 1024.0;

const WIDTH: i32 = 320;
const PADDING: i32 = radius::PANEL_GAP;
const GAP: i32 = 8;
const INSET: i32 = radius::WELL_GAP;
const TITLE_ROW: i32 = 26;
const DETAIL_ROW: i32 = 26;
const LIST_ROW: i32 = 30;
const HERO_CHART: i32 = 52;
const CORES_HEIGHT: i32 = 40;
/// A rail's row, its track's thickness and the gap between its parts, a line under it, a row
/// of cells, and the line's limit over it.
const RAIL_ROW: i32 = 34;
const RAIL: f64 = 4.0;
const RAIL_GAP: f64 = 2.0;
const NOTE_ROW: i32 = 16;
const FACT_ROW: i32 = 38;
const LIMIT_ROW: i32 = 14;
const PROCESS_ICON: i32 = 16;
const PROCESS_SYMBOL: &str = "nekoland-process-symbolic";
const DRIVE_ICON: i32 = 14;
/// How far the part of a panel that scrolls fades out at an edge more is past.
const SCROLL_FADE: f64 = 20.0;
/// The bar's line and bars, and the gap after a name stood on end beside them.
const BAR_CHART: (f64, f64) = (32.0, 18.0);
const BAR_LABEL_GAP: f64 = 3.0;
const STANDING_LINE: f64 = 7.0;
/// The most bars the CPU has in the bar, its cores grouped to fit.
const MOST_BARS: usize = 16;
const SETTINGS_PAGE: &str = "系統監控";
/// The room between the readings when they are one item, and a row of the panel listing them.
const COMBINED_GAP: i32 = 6;
/// Between the widgets of one reading in the bar.
const WIDGET_GAP: i32 = 4;
const BAR_ICON: i32 = 14;
const STATE_DOT: f64 = 3.5;
const SUMMARY_ROW: i32 = 44;
const SUMMARY_CHART: (i32, i32) = (96, 24);
/// The ring's and the gauge's size in the bar, and the width of their arcs.
const RING: f64 = 18.0;
const GAUGE: (f64, f64) = (26.0, 15.0);
const ARC_WIDTH: f64 = 3.0;
/// Readings past a threshold in a row before it is told, as Stats waits for two.
const ALERT_AFTER: u32 = 2;
const ALERT_APP: &str = "系統監控";
const ALERT_ICON: &str = "utilities-system-monitor";
const TASKS_COMMAND: &str = "nekoland-tasks";

/// One of the readings the bar can show.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Module {
    Cpu,
    Gpu,
    Ram,
    Disk,
    Network,
    Sensors,
}

impl Module {
    /// Left to right, as Stats puts them.
    pub const ALL: [Module; 6] = [Module::Cpu, Module::Gpu, Module::Ram, Module::Disk, Module::Network, Module::Sensors];

    fn bit(self) -> u32 {
        1 << self as u32
    }

    pub fn enabled(self, config: &Config) -> bool {
        match self {
            Module::Cpu => config.stats_cpu,
            Module::Gpu => config.stats_gpu,
            Module::Ram => config.stats_ram,
            Module::Disk => config.stats_disk,
            Module::Network => config.stats_network,
            Module::Sensors => config.stats_sensors,
        }
    }

    /// What it shows in the bar, left to right.
    fn widgets(self, config: &Config) -> &[StatsWidget] {
        match self {
            Module::Cpu => &config.stats_cpu_widgets,
            Module::Gpu => &config.stats_gpu_widgets,
            Module::Ram => &config.stats_ram_widgets,
            Module::Disk => &config.stats_disk_widgets,
            Module::Network => &config.stats_network_widgets,
            Module::Sensors => &config.stats_sensors_widgets,
        }
    }

    fn interval(self, config: &Config) -> u32 {
        match self {
            Module::Cpu => config.stats_cpu_interval,
            Module::Gpu => config.stats_gpu_interval,
            Module::Ram => config.stats_ram_interval,
            Module::Disk => config.stats_disk_interval,
            Module::Network => config.stats_network_interval,
            Module::Sensors => config.stats_sensors_interval,
        }
    }

    /// How many of its busiest processes its panel lists; the sensors' none.
    fn processes(self, config: &Config) -> u32 {
        match self {
            Module::Cpu => config.stats_cpu_processes,
            Module::Gpu => config.stats_gpu_processes,
            Module::Ram => config.stats_ram_processes,
            Module::Disk => config.stats_disk_processes,
            Module::Network => config.stats_network_processes,
            Module::Sensors => 0,
        }
    }

    /// How many readings its panel's line holds.
    fn history(self, config: &Config) -> usize {
        let count = match self {
            Module::Cpu => config.stats_cpu_history,
            Module::Gpu => config.stats_gpu_history,
            Module::Ram => config.stats_ram_history,
            Module::Disk => config.stats_disk_history,
            Module::Network => config.stats_network_history,
            Module::Sensors => config.stats_sensors_history,
        };
        (count as usize).clamp(2, HISTORY)
    }

    /// What the order of the bar's icons calls it.
    pub fn order_name(self) -> &'static str {
        match self {
            Module::Cpu => "stats:cpu",
            Module::Gpu => "stats:gpu",
            Module::Ram => "stats:ram",
            Module::Disk => "stats:disk",
            Module::Network => "stats:network",
            Module::Sensors => "stats:sensors",
        }
    }

    /// Its name in the bar, as Stats writes it there; the sensors' is their reading's.
    fn label(self) -> &'static str {
        match self {
            Module::Cpu => "CPU",
            Module::Gpu => "GPU",
            Module::Ram => "RAM",
            Module::Disk => "SSD",
            Module::Network => "NET",
            Module::Sensors => "TMP",
        }
    }

    /// Its icon, drawn for Nekoland.
    fn icon(self) -> &'static str {
        match self {
            Module::Cpu => "nekoland-stats-cpu-symbolic",
            Module::Gpu => "nekoland-stats-gpu-symbolic",
            Module::Ram => "nekoland-stats-memory-symbolic",
            Module::Disk => "nekoland-stats-disk-symbolic",
            Module::Network => "nekoland-stats-network-symbolic",
            Module::Sensors => "nekoland-stats-sensors-symbolic",
        }
    }

    fn title(self) -> &'static str {
        match self {
            Module::Cpu => "CPU",
            Module::Gpu => "GPU",
            Module::Ram => "記憶體",
            Module::Disk => "磁碟",
            Module::Network => "網路",
            Module::Sensors => "感應器",
        }
    }
}

/// What the reading thread is asked for, set from the compositor's settings: the modules,
/// and by `Module as usize` each one's seconds between readings and how many of its busiest
/// processes; then the network's public address and interface, the GPU, the disk's mount and
/// the sensor the bar shows, by name.
#[derive(Clone, Default, PartialEq)]
struct Asked {
    wanted: u32,
    intervals: [u32; 6],
    processes: [usize; 6],
    /// Whether the GPU's panel is open: what lists its processes where fdinfo does not costs
    /// too much to be kept running behind a closed one.
    gpu_shown: bool,
    /// Whether any panel is open: the busiest processes are read with every reading for
    /// one, and seldom behind a closed bar.
    listing: bool,
    public_ip: bool,
    interface: String,
    gpu: String,
    mount: String,
    sensor: String,
}

static ASKED: Mutex<Asked> = Mutex::new(Asked {
    wanted: 0,
    intervals: [2; 6],
    processes: [0; 6],
    gpu_shown: false,
    listing: false,
    public_ip: false,
    interface: String::new(),
    gpu: String::new(),
    mount: String::new(),
    sensor: String::new(),
});
/// The windows' processes and their applications' IDs, which a process run under one is
/// counted with, as the task manager counts it.
static WINDOWS: Mutex<Vec<(i32, String)>> = Mutex::new(Vec::new());
/// How long the public address is kept before it is asked for again, while the interface stays.
const HWMON: &str = "/sys/class/hwmon";
/// The helper that sets a fan as root, through pkexec, and how slow the panel lets a fan be
/// set: never stopped, as Stats asks before it stops one.
const FAN_HELPER: &str = "/usr/local/libexec/nekoland-fan";
const LEAST_FAN: f64 = 0.2;
/// The slider's knob's radius, as the control center's.
const FAN_KNOB: i32 = 7;
/// The `pwm_enable` the chip drives a fan itself with, unless it had another.
const FAN_AUTOMATIC: u8 = 2;
const PUBLIC_IP_EVERY: Duration = Duration::from_secs(600);
/// What nekoland-sensors.service publishes as root: RAPL's power, a second's average, and the
/// disks' SMART.
const SENSORS: &str = "/run/nekoland-sensors";
const RAPL: &str = "/sys/class/powercap/intel-rapl:0";
/// What the power is taken as a share of where no limit is read.
const POWER_SCALE: f64 = 500.0;
const PUBLIC_IP_SERVICE: &str = "https://ip.mac-stats.com";

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Cpu {
    /// In use, by programs and by the kernel, from 0 to 1; each core's, and the load averages.
    pub usage: f64,
    pub user: f64,
    pub system: f64,
    pub cores: Vec<f64>,
    pub load: [f64; 3],
    pub uptime: u64,
    /// Its clock in MHz, the cores' average, and each core's where they are told apart.
    pub mhz: Option<f64>,
    pub clocks: Vec<f64>,
    pub temperature: Option<f64>,
    /// Its package's power in watts, and how many processes and threads there are.
    pub power: Option<f64>,
    pub tasks: Option<(usize, usize)>,
}

/// A fan's speed in RPM, and, when it can be set, its `pwm` file, how fast it is driven from
/// 0 to 1, and its `pwm_enable`: 1 when set by hand.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Fan {
    pub name: String,
    pub rpm: f64,
    pub pwm: Option<(PathBuf, f64, u8)>,
}

/// In bytes, and the pressure: how much of the last ten seconds something waited for memory.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Ram {
    pub total: f64,
    pub used: f64,
    pub cached: f64,
    pub swap: (f64, f64),
    pub pressure: Option<f64>,
    /// What programs were promised. Linux promises more than it has unless told not to, so the
    /// limit it gives is not one.
    pub committed: f64,
    /// What the used is made of and what is left: the programs' own, the kernel's, what is
    /// shared, what nothing uses, what waits to be written, and what zswap holds compressed.
    pub apps: f64,
    pub kernel: f64,
    pub shared: f64,
    pub free: f64,
    pub dirty: f64,
    pub compressed: f64,
}

/// The root filesystem's room in bytes, the disks' reading and writing in bytes a second, and
/// each disk.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Disk {
    pub total: f64,
    pub free: f64,
    pub read: f64,
    pub write: f64,
    pub drives: Vec<Drive>,
}

/// A disk: its model, whether it is plugged in from outside, its SMART where smartctl
/// answered, its temperature in °C where its driver or its SMART tells it, and each filesystem
/// mounted from it, with its mount point, size and free bytes.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Drive {
    pub model: String,
    pub external: bool,
    pub smart: Option<Smart>,
    pub temperature: Option<f64>,
    pub mounts: Vec<(String, f64, f64)>,
}

/// A disk's SMART, as smartctl gives it: its model, whether it passes, and on NVMe how much of
/// its endurance is used and how many bytes were written; its temperature in °C and the hours
/// it has been powered.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Smart {
    pub model: String,
    pub passed: bool,
    pub used: Option<f64>,
    pub written: Option<f64>,
    pub temperature: Option<f64>,
    pub hours: Option<f64>,
}

/// A battery: how full it is from 0 to 1, what it is doing, how much of the charge it was
/// made for it still holds, how often it was charged, and its voltage.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Battery {
    pub level: f64,
    pub status: &'static str,
    pub health: Option<f64>,
    pub cycles: Option<u32>,
    pub volts: Option<f64>,
}

/// The power drawn in watts: the whole machine's where the platform's RAPL domain or a battery
/// running it says, else the CPU's and the discrete GPU's added; each part, with the most it
/// may draw where that is known; and the most they may draw together.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Power {
    pub total: f64,
    pub whole: bool,
    pub parts: Vec<(String, f64, Option<f64>)>,
    pub limit: Option<f64>,
}

/// The interface of the default route, in bytes a second and in all since it came up.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Net {
    pub interface: String,
    pub received: f64,
    pub sent: f64,
    pub received_total: f64,
    pub sent_total: f64,
    /// Its hardware address, and its link's speed in megabits a second.
    pub mac: String,
    pub link: Option<f64>,
    /// Where the default route goes, and the first server names are asked of.
    // shortcut: no IPv6 address, which a cell of the panel is too narrow for; it wants a
    // row of its own once one is asked for.
    pub gateway: Option<String>,
    pub dns: Option<String>,
}

/// What one reading found; a module not asked for, or with nothing to read, is None.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Sample {
    pub cpu: Option<Cpu>,
    pub gpu: Option<Gpu>,
    pub ram: Option<Ram>,
    pub disk: Option<Disk>,
    pub network: Option<Net>,
    /// Each chip's temperature in °C, and each fan's speed in RPM.
    pub temperatures: Vec<(String, f64)>,
    /// A chip's other temperatures that say what they are, as a core's or a second sensor's,
    /// by the chip's name among the temperatures.
    pub chips: Vec<(String, Vec<(String, f64)>)>,
    pub fans: Vec<Fan>,
    pub battery: Option<Battery>,
    /// The temperatures a chip says must not be passed, by the names of the temperatures.
    pub critical: Vec<(String, f64)>,
    /// The board's voltages that are known by name, in volts.
    pub voltages: Vec<(String, f64)>,
    pub power: Option<Power>,
    /// The busiest processes: by CPU, in percent of one core, and by memory, in bytes; by
    /// disk, read and written, and by network, in and out, in bytes a second; and by GPU, in
    /// percent of the engine each keeps busiest.
    pub top_cpu: Vec<(String, f64)>,
    pub top_gpu: Vec<(String, f64)>,
    pub top_ram: Vec<(String, f64)>,
    pub top_disk: Vec<(String, f64)>,
    pub top_network: Vec<(String, f64, f64)>,
    /// Which of the busiest are applications, by their IDs, rather than processes by name.
    pub apps: HashSet<String>,
    /// The GPUs besides the one shown, as Intel's beside a discrete one.
    pub other_gpus: Vec<Gpu>,
    /// The address the internet sees, with its country's code, when asked for.
    pub public_ip: Option<(String, String)>,
    /// The modules this reading read, the others kept from the readings before; and the
    /// sensor the bar shows, by name.
    pub fresh: u32,
    pub sensor: String,
}

/// What a sensor's reading is in.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Unit {
    Celsius,
    Watts,
    Rpm,
    Volts,
}

/// One of the sensors' readings, with the most it may be where that is known.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Reading {
    unit: Unit,
    value: f64,
    limit: Option<f64>,
}

impl Reading {
    fn fraction(self) -> Option<f64> {
        Some((self.value / self.limit?).clamp(0.0, 1.0))
    }

    /// `value` as this reading's are written: spaced from its unit in the panels, close in the bar.
    fn text(self, value: f64, fahrenheit: bool, spaced: bool) -> String {
        let space = if spaced { " " } else { "" };
        match self.unit {
            Unit::Celsius => temperature_text(value, fahrenheit, spaced),
            Unit::Watts => format!("{value:.0}{space}W"),
            Unit::Rpm => format!("{value:.0}{space}RPM"),
            Unit::Volts => format!("{value:.2}{space}V"),
        }
    }

    /// The widest the bar writes one of its kind.
    fn widest(self) -> &'static str {
        match self.unit {
            Unit::Celsius => "100°",
            Unit::Watts => "999W",
            Unit::Rpm => "9999RPM",
            Unit::Volts => "12.00V",
        }
    }

    /// Its name in the bar, as Stats writes it there.
    fn label(self) -> &'static str {
        match self.unit {
            Unit::Celsius => "TMP",
            Unit::Watts => "PWR",
            Unit::Rpm => "FAN",
            Unit::Volts => "VLT",
        }
    }
}

impl Sample {
    /// The module's value from 0 to 1, as its bar and its number show it.
    fn fraction(&self, module: Module) -> Option<f64> {
        match module {
            Module::Cpu => self.cpu.as_ref().map(|cpu| cpu.usage),
            Module::Gpu => self.gpu.as_ref().map(|gpu| gpu.usage),
            Module::Ram => self.ram.as_ref().map(|ram| ram.used / ram.total.max(1.0)),
            Module::Disk => self.disk.as_ref().map(|disk| 1.0 - disk.free / disk.total.max(1.0)),
            Module::Sensors => self.bar_reading().and_then(|(_, reading)| reading.fraction()),
            Module::Network => None,
        }
        .map(|value| value.clamp(0.0, 1.0))
    }

    /// The two speeds a module has, in bytes a second: the network's in and out, the disk's
    /// reading and writing.
    fn speeds(&self, module: Module) -> Option<(f64, f64)> {
        match module {
            Module::Network => self.network.as_ref().map(|net| (net.received, net.sent)),
            Module::Disk => self.disk.as_ref().map(|disk| (disk.read, disk.write)),
            _ => None,
        }
    }

    fn hottest(&self) -> Option<&(String, f64)> {
        self.temperatures.iter().max_by(|a, b| a.1.total_cmp(&b.1))
    }

    fn critical(&self, name: &str) -> Option<f64> {
        self.critical.iter().find(|(found, _)| found == name).map(|(_, celsius)| *celsius)
    }

    /// A sensor's reading by its setting's name, `hottest`, `power` or its own, with what it
    /// is called; a temperature is measured to the point its chip says it must not pass.
    fn reading(&self, name: &str) -> Option<(String, Reading)> {
        let temperature = |(name, celsius): &(String, f64)| {
            (name.clone(), Reading { unit: Unit::Celsius, value: *celsius, limit: Some(self.critical(name).unwrap_or(100.0)) })
        };
        match name {
            "hottest" => self.hottest().map(temperature),
            "power" => self.power.as_ref().map(|power| {
                ("功耗".to_string(), Reading { unit: Unit::Watts, value: power.total, limit: Some(power.limit.unwrap_or(POWER_SCALE)) })
            }),
            _ => self
                .temperatures
                .iter()
                .find(|(found, _)| found == name)
                .map(temperature)
                .or_else(|| {
                    // One of a chip's others, by the chip's name and its own.
                    self.chips.iter().find_map(|(chip, others)| {
                        let label = name.strip_prefix(chip.as_str())?.strip_prefix(' ')?;
                        let (_, celsius) = others.iter().find(|(found, _)| found == label)?;
                        let limit = Some(self.critical(chip).unwrap_or(100.0));
                        Some((name.to_string(), Reading { unit: Unit::Celsius, value: *celsius, limit }))
                    })
                })
                .or_else(|| {
                    let fan = self.fans.iter().find(|fan| fan.name == name)?;
                    Some((name.to_string(), Reading { unit: Unit::Rpm, value: fan.rpm, limit: None }))
                })
                .or_else(|| {
                    let (_, volts) = self.voltages.iter().find(|(found, _)| found == name)?;
                    Some((name.to_string(), Reading { unit: Unit::Volts, value: *volts, limit: None }))
                }),
        }
    }

    /// The reading the bar shows for the sensors: the one asked for, or, on a machine that
    /// has not that one, the hottest it has, or its power.
    fn bar_reading(&self) -> Option<(String, Reading)> {
        self.reading(&self.sensor).or_else(|| self.reading("hottest")).or_else(|| self.reading("power"))
    }

    /// Whether the bar has anything to show for it.
    fn has(&self, module: Module) -> bool {
        match module {
            Module::Network => self.network.is_some(),
            Module::Sensors => self.bar_reading().is_some(),
            _ => self.fraction(module).is_some(),
        }
    }
}


// The compositor's side.

/// What the panel shows, which it is drawn again when any of changes.
#[derive(Clone, PartialEq)]
struct Shown {
    count: u64,
    slide: u32,
    dark: bool,
    hovered: Option<Part>,
    fahrenheit: bool,
    /// The fan being set by its slider, and how fast, in thousandths.
    fan_drag: Option<(usize, u32)>,
    fan_reveal: u32,
    scroll: i32,
    /// How tall the panel may be, for the screen under the bar.
    room: i32,
}

#[derive(Clone, Copy, PartialEq)]
enum Part {
    /// A reading in the panel of them all, which opens its own.
    Row(Module),
    /// A fan that can be set, which turns between the chip setting it and set by hand, and
    /// its slider while set by hand.
    FanMode(usize),
    FanSpeed(usize),
    Tasks,
    Settings,
}

/// What a panel shows: one reading, or all of them, as the one item they make opens.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum View {
    Module(Module),
    Summary,
}

impl View {
    /// Whether the item for this is lit and keeps the pointer while `open` shows: the one item
    /// of them all stays so as a reading's panel takes the place of theirs.
    pub(crate) fn owns(self, open: View) -> bool {
        self == open || self == View::Summary
    }

    pub(crate) fn order_name(self) -> &'static str {
        match self {
            View::Module(module) => module.order_name(),
            View::Summary => "stats:combined",
        }
    }
}

/// Tells of a reading once when it has stayed past its threshold `ALERT_AFTER` times, and
/// again only after it has come back.
#[derive(Default)]
struct Alerts(HashMap<String, (u32, bool)>);

impl Alerts {
    /// Whether to tell of the reading called `name` now, it being `past` its threshold, or
    /// None without one.
    fn check(&mut self, name: &str, past: Option<bool>) -> bool {
        if past != Some(true) {
            self.0.remove(name);
            return false;
        }
        let (count, told) = self.0.entry(name.to_string()).or_default();
        *count += 1;
        if *count >= ALERT_AFTER && !*told {
            *told = true;
            return true;
        }
        false
    }
}

pub struct Panel {
    pub(crate) view: View,
    /// Its left edge, from the output's.
    x: i32,
    hovered: Option<Part>,
    pressed: Option<Part>,
    parts: Vec<(Part, Rectangle<i32, Logical>)>,
    /// How far its part that scrolls is scrolled, and where that shows the fans when they are
    /// in it, which they are pressed only within.
    scroll: i32,
    fans_view: Option<Rectangle<i32, Logical>>,
    shown: Option<Shown>,
    picture: Option<Picture>,
    id: Id,
}

/// The part of a panel that scrolls when the panel is too tall for the screen: from `top` to
/// `bottom` of what it holds, shown `view` tall and scrolled by `scroll`.
#[derive(Clone, Copy, Default)]
struct Scrolled {
    top: i32,
    bottom: i32,
    view: i32,
    scroll: i32,
}

impl Scrolled {
    /// How much of it is out of view.
    fn cut(self) -> i32 {
        self.bottom - self.top - self.view
    }

    /// How far up a well at `y` of what the panel holds is drawn.
    fn shift(self, y: i32) -> i32 {
        if y < self.top {
            0
        } else if y < self.bottom {
            self.scroll
        } else {
            self.cut()
        }
    }

    fn holds(self, y: i32) -> bool {
        self.cut() > 0 && (self.top..self.bottom).contains(&y)
    }
}

/// Draws what `draw` draws of the well at `y` where the panel shows it: moved up past the part
/// that scrolls, or in it, cut off at its edges and faded at an edge more is past.
fn paint_well(cr: &Context, scrolled: Scrolled, y: i32, draw: impl FnOnce()) {
    cr.save().ok();
    let held = scrolled.holds(y);
    let view = f64::from(scrolled.view);
    if held {
        cr.rectangle(0.0, f64::from(scrolled.top), f64::from(WIDTH), view);
        cr.clip();
    }
    cr.translate(0.0, -f64::from(scrolled.shift(y)));
    if !held {
        draw();
        cr.restore().ok();
        return;
    }
    cr.push_group();
    draw();
    let _ = cr.pop_group_to_source();
    // The view's top, where the well is drawn.
    let top = f64::from(scrolled.top + scrolled.scroll);
    let fade = (SCROLL_FADE / view).min(0.5);
    let edge = |past: bool| if past { 0.0 } else { 1.0 };
    let gradient = LinearGradient::new(0.0, top, 0.0, top + view);
    gradient.add_color_stop_rgba(0.0, 0.0, 0.0, 0.0, edge(scrolled.scroll > 0));
    gradient.add_color_stop_rgba(fade, 0.0, 0.0, 0.0, 1.0);
    gradient.add_color_stop_rgba(1.0 - fade, 0.0, 0.0, 0.0, 1.0);
    gradient.add_color_stop_rgba(1.0, 0.0, 0.0, 0.0, edge(scrolled.scroll < scrolled.cut()));
    let _ = cr.mask(&gradient);
    cr.restore().ok();
}

impl Panel {
    /// How fast the fan's slider asks at `at`, kept from stopping it.
    fn fan_level(&self, index: usize, at: Point<i32, Logical>) -> f64 {
        let Some((_, area)) = self.parts.iter().find(|(part, _)| *part == Part::FanSpeed(index)) else {
            return LEAST_FAN;
        };
        let left = f64::from(area.loc.x + PADDING - INSET + FAN_KNOB);
        let right = f64::from(area.loc.x + area.size.w - PADDING + INSET);
        let track = right - f64::from(text_size("100%", &font("", 10.0)).0) - 12.0 - f64::from(FAN_KNOB) - left;
        ((f64::from(at.x) - left) / track.max(1.0)).clamp(LEAST_FAN, 1.0)
    }

    fn part_at(&self, at: Point<i32, Logical>) -> Option<Part> {
        let shown = |part: &Part| match part {
            Part::FanMode(_) | Part::FanSpeed(_) => self.fans_view.is_none_or(|view| view.contains(at)),
            _ => true,
        };
        self.parts.iter().find(|(part, area)| area.contains(at) && shown(part)).map(|(part, _)| *part)
    }
}

#[derive(Default)]
pub struct Stats {
    found: Option<Receiver<Sample>>,
    reader_retry_after: Option<Instant>,
    sample: Option<Sample>,
    /// The reading before, which the bars grow from.
    previous: Option<Sample>,
    /// Each module's readings, oldest first: its fraction, or its two speeds.
    history: HashMap<Module, VecDeque<(f64, f64)>>,
    arrived: Option<Instant>,
    /// How many readings came, which the bar and the panels are drawn again for.
    pub(crate) count: u64,
    wanted: u32,
    alerts: Alerts,
    /// The network's interface, local address and public address last read, which a
    /// notification tells a change of.
    network_seen: Option<(Option<String>, Option<String>, Option<String>)>,
    fan_control: bool,
    animations: bool,
    fan_drag: Option<(usize, f64)>,
    /// Each fan's slider shown or hidden last, and when, which it grows open or closed from.
    fan_reveal: HashMap<usize, (bool, Instant)>,
    /// Each fan's `pwm_enable` before it was set by hand, to give it back.
    automatic: HashMap<PathBuf, u8>,
    fan_helper: Option<Sender<String>>,
}

impl Stats {
    /// Lazily spawns/restarts the stats reader worker and collects queued samples without blocking.
    fn poll_samples(&mut self, wanted: u32) -> Vec<Sample> {
        let now = Instant::now();
        if wanted != 0
            && self.found.is_none()
            && self.reader_retry_after.is_none_or(|at| now >= at)
        {
            self.found = collect::spawn_reader();
            self.reader_retry_after = self.found.is_none().then(|| now + Duration::from_secs(5));
        }
        if wanted != self.wanted {
            // What is turned off starts again from nothing when it is turned back on.
            self.history.retain(|module, _| wanted & module.bit() != 0);
            self.wanted = wanted;
        }
        let mut found = Vec::new();
        let mut reader_disconnected = false;
        if let Some(rx) = self.found.as_ref() {
            loop {
                match rx.try_recv() {
                    Ok(sample) => found.push(sample),
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        reader_disconnected = true;
                        break;
                    }
                }
            }
        }
        if reader_disconnected {
            tracing::warn!("nekoland-stats worker exited unexpectedly; restarting in 5s");
            self.found = None;
            self.reader_retry_after = Some(now + Duration::from_secs(5));
        }
        found
    }
}


#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::collect::*;
    use super::format::*;
    use super::*;

    #[test]
    fn cpu_share_counts_what_is_not_idle() {
        let stat = "cpu  100 0 50 800 50 0 0 0 0 0\ncpu0 100 0 50 800 50 0 0 0 0 0\nintr 1";
        let before = parse_cpu_times(stat);
        assert_eq!(before, vec![[100, 50, 850, 1000]; 2]);
        let now = parse_cpu_times("cpu  160 0 70 900 70 0 0 0 0 0\n");
        let (usage, user, system) = cpu_share(&before[0], &now[0]);
        assert!((usage - 0.4).abs() < 1e-9);
        assert!((user - 0.3).abs() < 1e-9);
        assert!((system - 0.1).abs() < 1e-9);
        assert_eq!(cpu_share(&now[0], &now[0]), (0.0, 0.0, 0.0));
    }

    #[test]
    fn disks_are_counted_without_their_partitions() {
        let diskstats = "259 0 nvme0n1 10 0 200 0 5 0 100 0\n259 1 nvme0n1p1 10 0 200 0 5 0 100 0\n7 0 loop0 1 0 8 0 0 0 0 0";
        assert_eq!(parse_disk_sectors(diskstats, |name| name == "nvme0n1"), (200, 100));
    }

    #[test]
    fn mounted_filesystems_are_read_with_their_mount_points() {
        let mounts = "/dev/nvme0n1p5 / ext4 rw 0 0\n/dev/nvme0n1p1 /boot/efi vfat rw 0 0\nproc /proc proc rw 0 0\n\
            /dev/sda1 /run/media/me/My\\040Disk exfat rw 0 0";
        assert_eq!(parse_mounts(mounts), vec![("/dev/nvme0n1p5", "/".to_string()), ("/dev/sda1", "/run/media/me/My Disk".to_string())]);
    }

    #[test]
    fn default_route_names_its_interface() {
        let route = "Iface\tDestination\tGateway\nwg0\t0000080A\t00000000\nenp5s0\t00000000\t0101A8C0\n";
        assert_eq!(default_interface(route).as_deref(), Some("enp5s0"));
        assert_eq!(default_interface("Iface\tDestination\n"), None);
    }

    #[test]
    fn sizes_read_as_people_write_them() {
        assert_eq!(size_text(512.0), "512 B");
        assert_eq!(size_text(1536.0), "1.5 KB");
        assert_eq!(size_text(999.0 * 1024.0), "999 KB");
        assert_eq!(size_text(3.0 * 1024.0 * 1024.0 * 1024.0), "3.0 GB");
        assert_eq!(temperature_text(100.0, true, true), "212 °F");
        assert_eq!(uptime_text(90_061), "1 天 1 小時");
    }

    #[test]
    fn an_alert_is_told_once_after_two_readings_past_it() {
        let mut alerts = Alerts::default();
        assert!(!alerts.check("CPU 使用率", Some(true)));
        assert!(alerts.check("CPU 使用率", Some(true)));
        assert!(!alerts.check("CPU 使用率", Some(true)));
        // Back under, then past again: told again.
        assert!(!alerts.check("CPU 使用率", Some(false)));
        assert!(!alerts.check("CPU 使用率", Some(true)));
        assert!(alerts.check("CPU 使用率", Some(true)));
        // Without a threshold, never.
        assert!(!alerts.check("記憶體使用量", None));
        assert!(!alerts.check("記憶體使用量", None));
    }

    #[test]
    fn sockets_are_read_with_their_processes() {
        let ss = "ESTAB 0 0 10.0.0.2:49178 10.1.0.1:445 users:((\"gvfsd-smb\",pid=1,fd=9))\n\t cubic bytes_sent:932242 bytes_acked:932243 bytes_received:2362735 segs_out:7\nESTAB 0 0 172.16.0.2:44214 91.189.95.56:443\n\t cubic bytes_sent:66569 bytes_received:5972\n";
        assert_eq!(
            parse_ss(ss),
            vec![("gvfsd-smb".to_string(), "10.0.0.2:49178 10.1.0.1:445".to_string(), 932242, 2362735)]
        );
    }

    #[test]
    fn public_address_is_read_with_its_country() {
        assert_eq!(parse_public_ip(r#"{"ipv4":"1.2.3.4","country":"TW"}"#), Some(("1.2.3.4".into(), "TW".into())));
        assert_eq!(parse_public_ip(r#"{"ipv6":"::1"}"#), Some(("::1".into(), String::new())));
        assert_eq!(parse_public_ip("<html>"), None);
    }

    #[test]
    fn fans_are_read_with_what_sets_them() {
        let hwmon = std::env::temp_dir().join(format!("nekoland-hwmon-{}", std::process::id()));
        let chip = hwmon.join("hwmon3");
        std::fs::create_dir_all(&chip).unwrap();
        for (file, value) in [("name", "nct6798"), ("fan1_input", "1200"), ("pwm1", "128"), ("pwm1_enable", "5"), ("fan2_input", "800")] {
            std::fs::write(chip.join(file), format!("{value}\n")).unwrap();
        }
        let (_, fans, ..) = read_sensors(&hwmon);
        std::fs::remove_dir_all(&hwmon).unwrap();
        assert_eq!(fans.len(), 2);
        assert_eq!((fans[0].name.as_str(), fans[0].rpm), ("風扇 1", 1200.0));
        assert_eq!(fans[0].pwm, Some((chip.join("pwm1"), 128.0 / 255.0, 5)));
        assert_eq!(fans[1].pwm, None);
        assert_eq!(fan_command("speed", "/sys/class/hwmon/hwmon3/pwm1", 128), "speed /sys/class/hwmon/hwmon3/pwm1 128\n");
    }

    #[test]
    fn power_is_the_whole_machines_where_it_is_measured() {
        let rapl = parse_rapl("intel-rapl:0 package-0 31438\nintel-rapl:0:0 core 21078\nintel-rapl:0:1 uncore 0\n");
        assert_eq!(rapl[0], ("package-0".to_string(), 31.438));
        let gpu = Gpu { power: Some(38.0), power_limit: Some(285.0), ..Default::default() };
        let desktop = power_of(&rapl, None, Some(190.0), Some(&gpu)).unwrap();
        assert!(!desktop.whole);
        assert!((desktop.total - 69.438).abs() < 1e-9);
        assert_eq!(desktop.limit, Some(475.0));
        assert_eq!(desktop.parts[0], ("CPU".to_string(), 31.438, Some(190.0)));
        assert_eq!(desktop.parts.last().unwrap(), &("GPU".to_string(), 38.0, Some(285.0)));
        // Intel's platform domain, or a battery running the machine, is all of it.
        let mut laptop = rapl;
        laptop.push(("psys".into(), 12.5));
        assert_eq!(power_of(&laptop, Some(9.0), None, None).map(|power| (power.total, power.whole)), Some((12.5, true)));
        assert_eq!(power_of(&[], Some(9.0), None, None).map(|power| (power.total, power.whole)), Some((9.0, true)));
        assert_eq!(power_of(&[], None, None, None), None);
    }

    #[test]
    fn smart_is_read_where_the_disk_answered() {
        let nvme = r#"{"model_name":"CT1000T500SSD8","smart_status":{"passed":true},
            "nvme_smart_health_information_log":{"percentage_used":5,"data_units_written":1000}}"#;
        let smart = parse_smart(nvme).unwrap();
        assert_eq!((smart.model.as_str(), smart.passed, smart.used, smart.written), ("CT1000T500SSD8", true, Some(0.05), Some(512_000_000.0)));
        assert_eq!((smart.temperature, smart.hours), (None, None));
        let sata = parse_smart(r#"{"smart_status":{"passed":true},"temperature":{"current":34},"power_on_time":{"hours":1204}}"#).unwrap();
        assert_eq!((sata.temperature, sata.hours, sata.used), (Some(34.0), Some(1204.0), None));
        // A USB bridge smartctl could not ask has no status.
        assert_eq!(parse_smart(r#"{"smartctl":{"exit_status":1}}"#), None);
    }

    /// A folder of files as sysfs has them, each `(path, contents)`, under a name of the test's.
    fn sysfs(test: &str, files: &[(&str, &str)]) -> PathBuf {
        let root = std::env::temp_dir().join(format!("nekoland-{test}-{}", std::process::id()));
        for (file, value) in files {
            let path = root.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, format!("{value}\n")).unwrap();
        }
        root
    }

    #[test]
    fn cores_clocks_are_read_in_the_cores_order() {
        let cpufreq = sysfs("cpufreq", &[
            ("policy0/scaling_cur_freq", "4700000"),
            ("policy10/scaling_cur_freq", "3600000"),
            ("policy2/scaling_cur_freq", "800000"),
            ("boost", "1"),
        ]);
        let clocks = read_clocks(&cpufreq);
        std::fs::remove_dir_all(&cpufreq).unwrap();
        assert_eq!(clocks, vec![4700.0, 800.0, 3600.0]);
        assert!(read_clocks(Path::new("/nonexistent")).is_empty());
    }

    #[test]
    fn memory_is_read_with_what_it_is_made_of() {
        let meminfo = "MemTotal:       16000000 kB\nMemFree:         2000000 kB\nMemAvailable:    9000000 kB\nBuffers:          100000 kB\n\
            Cached:          5000000 kB\nSwapTotal:       4000000 kB\nSwapFree:        3000000 kB\nDirty:              1000 kB\nWriteback:            24 kB\n\
            AnonPages:       6000000 kB\nShmem:            400000 kB\nSlab:             700000 kB\nSReclaimable:     300000 kB\n\
            KernelStack:       20000 kB\nPageTables:        80000 kB\nCommitted_AS:   12000000 kB\n";
        let ram = parse_ram(meminfo, "some avg10=1.50 avg60=0.00 avg300=0.00 total=1\nfull avg10=0.00\n").unwrap();
        let kb = 1024.0;
        assert_eq!((ram.total, ram.used, ram.cached), (16_000_000.0 * kb, 7_000_000.0 * kb, 5_400_000.0 * kb));
        assert_eq!((ram.apps, ram.kernel, ram.shared, ram.free), (6_000_000.0 * kb, 800_000.0 * kb, 400_000.0 * kb, 2_000_000.0 * kb));
        assert_eq!((ram.dirty, ram.compressed, ram.swap), (1024.0 * kb, 0.0, (1_000_000.0 * kb, 4_000_000.0 * kb)));
        assert_eq!(ram.pressure, Some(0.015));
        assert_eq!(parse_ram("", ""), None);
    }

    #[test]
    fn a_disk_tells_its_temperature_and_wsl_its_hosts_drives() {
        let nvme = sysfs("nvme", &[("hwmon1/temp1_input", "38850"), ("model", "CT1000T500SSD8")]);
        let sata = sysfs("sata", &[("hwmon/hwmon4/temp1_input", "31000")]);
        let silent = sysfs("silent", &[("model", "Virtual Disk")]);
        let read: Vec<Option<f64>> = [&nvme, &sata, &silent].map(|device| drive_temperature(device)).into();
        for device in [nvme, sata, silent] {
            std::fs::remove_dir_all(device).unwrap();
        }
        assert_eq!(read, vec![Some(38.85), Some(31.0), None]);
        let mounts = "/dev/sdc / ext4 rw 0 0\ndrivers /usr/lib/wsl/drivers 9p ro,aname=drivers 0 0\n\
            C:\\134 /mnt/c 9p rw,noatime,aname=drvfs;path=C:\\ 0 0\nD:\\134 /mnt/d 9p rw,aname=drvfs 0 0\n";
        assert_eq!(parse_host_mounts(mounts), vec!["/mnt/c", "/mnt/d"]);
    }

    #[test]
    fn the_route_names_its_gateway_and_resolv_conf_its_server() {
        let route = "Iface\tDestination\tGateway\nwg0\t0000080A\t00000000\nenp5s0\t00000000\t0101A8C0\nenp5s0\t0001A8C0\t00000000\n";
        assert_eq!(default_gateway(route, "enp5s0").as_deref(), Some("192.168.1.1"));
        assert_eq!(default_gateway(route, "wg0"), None);
        assert_eq!(first_nameserver("# made by hand\nsearch lan\nnameserver 10.255.255.254\nnameserver 1.1.1.1\n").as_deref(), Some("10.255.255.254"));
        assert_eq!(first_nameserver("search lan\n"), None);
    }

    #[test]
    fn a_chips_other_temperatures_are_read_by_their_names() {
        let hwmon = sysfs("coretemp", &[
            ("hwmon2/name", "coretemp"),
            ("hwmon2/temp1_input", "61000"),
            ("hwmon2/temp1_label", "Package id 0"),
            ("hwmon2/temp1_crit", "100000"),
            ("hwmon2/temp2_input", "58000"),
            ("hwmon2/temp2_label", "Core 0"),
            ("hwmon2/temp3_input", "57000"),
            // Nothing wired to it: no name, or a reading no part could be at.
            ("hwmon2/temp4_input", "127500"),
            ("hwmon2/temp4_label", "AUXTIN"),
        ]);
        let (temperatures, _, _, critical, chips) = read_sensors(&hwmon);
        std::fs::remove_dir_all(&hwmon).unwrap();
        assert_eq!(temperatures, vec![("CPU".to_string(), 61.0)]);
        assert_eq!(chips, vec![("CPU".to_string(), vec![("Core 0".to_string(), 58.0)])]);
        let sample = Sample { temperatures, critical, chips, sensor: "CPU Core 0".into(), ..Default::default() };
        assert_eq!(sample.reading("CPU Core 0").map(|(name, reading)| (name, reading.value, reading.limit)), Some(("CPU Core 0".into(), 58.0, Some(100.0))));
        assert!(sample.reading("CPU Core 1").is_none());
        assert_eq!(sample.bar_reading().map(|(name, _)| name).as_deref(), Some("CPU Core 0"));
        // A machine without the reading asked for shows the hottest it has, or its power.
        let other = Sample { sensor: "CPU Core 0".into(), temperatures: vec![("GPU".into(), 52.0)], ..Default::default() };
        assert_eq!(other.bar_reading().map(|(name, _)| name).as_deref(), Some("GPU"));
        let cold = Sample { power: Some(Power { total: 90.0, ..Default::default() }), ..Default::default() };
        assert_eq!(cold.bar_reading().map(|(_, reading)| reading.unit), Some(Unit::Watts));
        assert!(Sample::default().bar_reading().is_none());
    }

    #[test]
    fn thermal_zones_are_read_where_hwmon_has_no_chip() {
        let thermal = sysfs("thermal", &[
            ("thermal_zone0/type", "cpu-thermal"),
            ("thermal_zone0/temp", "47250"),
            ("thermal_zone1/type", "cpu-thermal"),
            ("thermal_zone1/temp", "45000"),
            ("thermal_zone2/type", "acpitz"),
            ("thermal_zone2/temp", "0"),
            ("cooling_device0/type", "Processor"),
        ]);
        let zones = read_thermal_zones(&thermal);
        std::fs::remove_dir_all(&thermal).unwrap();
        assert_eq!(zones, vec![("CPU".to_string(), 47.25), ("CPU 2".to_string(), 45.0)]);
    }

    #[test]
    fn a_battery_is_read_by_its_energy_or_its_charge() {
        let supplies = sysfs("battery", &[
            ("AC/type", "Mains"),
            ("BAT0/type", "Battery"),
            ("BAT0/status", "Discharging"),
            ("BAT0/capacity", "72"),
            ("BAT0/charge_full", "4550000"),
            ("BAT0/charge_full_design", "5000000"),
            ("BAT0/cycle_count", "214"),
            ("BAT0/voltage_now", "11520000"),
        ]);
        let battery = read_battery(&supplies);
        std::fs::remove_dir_all(&supplies).unwrap();
        let battery = battery.unwrap();
        assert_eq!((battery.level, battery.status, battery.cycles, battery.volts), (0.72, "放電中", Some(214), Some(11.52)));
        assert_eq!(battery.health, Some(0.91));
        assert_eq!(read_battery(Path::new("/nonexistent")), None);
    }

    #[test]
    fn modules_are_read_on_the_seconds_they_share() {
        let milliseconds = |since: u64, every: u64| until_shared_tick(Duration::from_millis(since), every).as_millis();
        // Woken a moment after a second, the next is the one after it: for every module the same.
        assert_eq!(milliseconds(3_001, 1), 999);
        assert_eq!(milliseconds(3_090, 1), 910);
        assert_eq!(milliseconds(4_001, 2), 1_999);
        // One first read between two seconds joins the rest, not after a wait cut short.
        assert_eq!(milliseconds(3_400, 1), 600);
        assert_eq!(milliseconds(3_700, 1), 1_300);
    }

    #[test]
    fn the_hosts_counters_are_read_as_typeperf_writes_them() {
        let header = r#""(PDH-CSV 4.0)","\\DESKTOP-S8J3VVO\Energy Meter(RAPL_Package0_DRAM)\Power","\\DESKTOP-S8J3VVO\Energy Meter(RAPL_Package0_PKG)\Power","\\DESKTOP-S8J3VVO\Energy Meter(RAPL_Package0_PP0)\Power","\\DESKTOP-S8J3VVO\Energy Meter(RAPL_Package0_PP1)\Power","\\DESKTOP-S8J3VVO\Energy Meter(_Total)\Power","\\DESKTOP-S8J3VVO\Thermal Zone Information(\_TZ.TZ00)\High Precision Temperature","\\DESKTOP-S8J3VVO\Processor Information(_Total)\Processor Frequency","\\DESKTOP-S8J3VVO\Processor Information(0,0)\% Processor Performance","\\DESKTOP-S8J3VVO\Processor Information(0,10)\% Processor Performance","\\DESKTOP-S8J3VVO\Processor Information(0,2)\% Processor Performance","\\DESKTOP-S8J3VVO\Processor Information(0,_Total)\% Processor Performance","\\DESKTOP-S8J3VVO\Processor Information(_Total)\% Processor Performance""#;
        let row = |zone: &str| {
            format!(r#""12/08/2026 01:27:39.879","0.000000","142711.963524","126077.814987","95.764926","0.000000","{zone}","3600.000000","129.283691","99.912326","125.000000","123.012655","123.015271""#)
        };
        let columns = parse_host_columns(header).unwrap();
        assert_eq!(columns.len(), 12);
        assert_eq!(columns[1], r"Energy Meter(RAPL_Package0_PKG)\Power");
        assert!(parse_host_columns(&row("3010.000000")).is_none());
        let reading = parse_host_row(&columns, &row("3010.000000")).unwrap();
        // The domain the processor has not, which reads nothing, is left out.
        let rapl: Vec<(&str, i64)> = reading.rapl.iter().map(|(name, watts)| (name.as_str(), (watts * 1000.0).round() as i64)).collect();
        assert_eq!(rapl, vec![("package-0", 142_712), ("core", 126_078), ("uncore", 96)]);
        assert_eq!(reading.zones.len(), 1);
        assert!((reading.zones[0].1 - 27.85).abs() < 1e-9);
        // The cores in their own order, not the one their names sort in.
        let clocks: Vec<i64> = reading.clocks.iter().map(|mhz| mhz.round() as i64).collect();
        assert_eq!(clocks, vec![4654, 4500, 3597]);
        assert!(parse_host_row(&columns, "Exiting, please wait...").is_none());

        // Taken in as it arrives, a line in pieces; a zone that never moves is the board's
        // stand-in for one, and is no temperature until it reads something else.
        let mut host = Host::default();
        let text = format!("\r\n{header}\r\n{}\r\n{}\r\n", row("3010.000000"), row("3010.000000"));
        let (first, rest) = text.as_bytes().split_at(text.len() - 40);
        let lines = host.helper.lines(first);
        host.take(lines);
        let lines = host.helper.lines(rest);
        host.take(lines);
        assert_eq!(host.reading.rapl.len(), 3);
        assert!(host.reading.zones.is_empty());
        host.take(vec![row("3020.000000")]);
        assert_eq!(host.reading.zones.len(), 1);
        assert!((host.reading.zones[0].1 - 28.85).abs() < 1e-9);
    }

    #[test]
    fn windows_processes_are_listed_by_the_engine_each_keeps_busiest() {
        let engine = |of: &str| format!(r#""\\PC\GPU Engine(pid_{of})\Utilization Percentage""#);
        let header = [
            r#""(PDH-CSV 4.0)""#.to_string(),
            engine("10608_luid_0x00000000_0x0000E912_phys_0_eng_0_engtype_3D"),
            engine("36880_luid_0x00000000_0x000117D4_phys_0_eng_0_engtype_3D"),
            // A second engine of one name, as a process with two devices has.
            engine("36880_luid_0x00000000_0x000117D4_phys_0_eng_0_engtype_3D#1"),
            engine("36880_luid_0x00000000_0x000117D4_phys_0_eng_2_engtype_VideoDecode"),
            // A process that started after the names were read has none, and is left out.
            engine("99_luid_0x00000000_0x0000E912_phys_0_eng_0_engtype_3D"),
            r#""\\PC\Process(python)\ID Process""#.to_string(),
            r#""\\PC\Process(T3 Code (Beta)#2)\ID Process""#.to_string(),
        ]
        .join(",");
        let row = r#""12/08/2026 02:25:30.296","88.810000","2.740000","3.270000","9.000000","5.000000","10608.000000","36880.000000""#;
        let mut gpu = parse_host_row(&parse_host_columns(&header).unwrap(), row).unwrap().gpu;
        gpu.sort_by(|a, b| b.1.total_cmp(&a.1));
        assert_eq!(gpu.len(), 2);
        assert_eq!((gpu[0].0.as_str(), gpu[1].0.as_str()), ("python", "T3 Code (Beta)"));
        assert!((gpu[0].1 - 88.81).abs() < 1e-9 && (gpu[1].1 - 9.0).abs() < 1e-9);
    }

    #[test]
    fn nvidias_monitor_is_read_a_time_a_reading() {
        let text = "#Time        gpu         pid   type     sm    mem    enc    dec    jpg    ofa    command \n\
            #HH:MM:SS    Idx           #    C/G      %      %      %      %      %      %    name \n \
            02:33:01      0       1848   C+G      -      -      -      -      -      -    SnippingTool.ex\n \
            02:33:01      0      10608     C     97     83      -      -      -      -    python.exe     \n \
            02:33:01      0       4242     G      3      1      -     40      -      -    T3 Code (Beta).\n \
            02:33:04      0      10608     C     90     77      -      -      -      -    python.exe     \n";
        let mut pmon = Pmon::default();
        let (first, rest) = text.split_at(text.rfind(" 02:33:04").unwrap());
        let lines = pmon.helper.lines(first.as_bytes());
        pmon.take(lines);
        // What the driver says nothing of is no row; the busiest part is what counts.
        assert_eq!(pmon.busy, vec![(10608, 0.97), (4242, 0.4)]);
        let lines = pmon.helper.lines(rest.as_bytes());
        pmon.take(lines);
        assert_eq!(pmon.busy, vec![(10608, 0.9)]);
        // Nothing on the GPU is a line of dashes.
        pmon.take(vec!["02:33:07      0          -     -      -      -      -      -      -      -    -".into()]);
        assert!(pmon.busy.is_empty());
    }

    #[test]
    fn a_boards_voltages_are_named_only_where_known() {
        assert_eq!(voltage_name("nct6798", "PRIME B760M-A", 4), Some(("+12V", 12.0)));
        assert_eq!(voltage_name("nct6798", "OTHER BOARD", 4), None);
        assert_eq!(voltage_name("nct6798", "OTHER BOARD", 3), Some(("+3.3V", 1.0)));
        assert_eq!(voltage_name("nct6798", "PRIME B760M-A", 0), None);
        assert_eq!(voltage_name("it8689", "PRIME B760M-A", 3), None);
    }

    #[test]
    fn text_has_the_readings_in_it() {
        let sample = Sample {
            cpu: Some(Cpu { usage: 0.42, ..Default::default() }),
            temperatures: vec![("CPU".into(), 61.0)],
            ..Default::default()
        };
        assert_eq!(fill_text("C $cpu G $gpu $temp", &sample, false), "C 42% G – 61°");
    }

    #[test]
    fn processes_of_one_name_are_taken_together() {
        let amounts = vec![("Discord".into(), 1.0), ("bun".into(), 2.5), ("Discord".into(), 2.0), ("sh".into(), 0.5)];
        assert_eq!(busiest(amounts, 2), vec![("Discord".to_string(), 3.0), ("bun".to_string(), 2.5)]);
    }

    #[test]
    fn many_cores_are_shown_in_groups() {
        assert_eq!(grouped_cores(&[0.0, 1.0, 0.5, 0.5], 2), vec![0.5, 0.5]);
        assert_eq!(grouped_cores(&[0.2; 3], 16).len(), 3);
    }

    #[test]
    fn each_reading_notifies_as_its_settings_ask() {
        let mut config = Config::default();
        (config.stats_ram, config.stats_ram_alert_free) = (true, 10);
        config.stats_sensors = true;
        config.stats_sensors_alerts.insert("power".into(), 100);
        (config.stats_network, config.stats_network_alert_interface) = (true, true);
        let sample = |interface: &str| Sample {
            ram: Some(Ram { total: 100.0, used: 95.0, ..Default::default() }),
            power: Some(Power { total: 150.0, ..Default::default() }),
            network: Some(Net { interface: interface.into(), ..Default::default() }),
            ..Default::default()
        };
        let mut stats = Stats::default();
        stats.take(sample("eth0"));
        assert!(stats.alerts(&config, None).is_empty());
        stats.take(sample("wlan0"));
        let told = stats.alerts(&config, None);
        assert!(told.contains(&("可用記憶體 5%".into(), "低於 10%".into())));
        assert!(told.contains(&("功耗 150 W".into(), "超過 100 W".into())));
        assert!(told.contains(&("網路介面已變更".into(), "eth0 → wlan0".into())));
    }

    #[test]
    fn a_sensor_is_read_by_its_name_and_the_power_with_its_limit() {
        let sample = Sample {
            temperatures: vec![("CPU".into(), 60.0), ("SSD".into(), 40.0)],
            critical: vec![("SSD".into(), 80.0)],
            fans: vec![Fan { name: "Fan 1".into(), rpm: 1200.0, pwm: None }],
            power: Some(Power { total: 125.0, whole: false, parts: Vec::new(), limit: Some(250.0) }),
            ..Default::default()
        };
        assert_eq!(sample.reading("hottest").map(|(name, reading)| (name, reading.fraction())), Some(("CPU".into(), Some(0.6))));
        assert_eq!(sample.reading("SSD").and_then(|(_, reading)| reading.fraction()), Some(0.5));
        assert_eq!(sample.reading("power").and_then(|(_, reading)| reading.fraction()), Some(0.5));
        assert_eq!(sample.reading("Fan 1").map(|(_, reading)| (reading.unit, reading.fraction())), Some((Unit::Rpm, None)));
        assert!(sample.reading("Fan 2").is_none());
    }

    #[test]
    fn a_new_reading_joins_the_history() {
        let mut stats = Stats::default();
        let sample = |usage| Sample { cpu: Some(Cpu { usage, ..Default::default() }), fresh: Module::Cpu.bit(), ..Default::default() };
        stats.take(sample(0.2));
        stats.take(sample(0.6));
        assert_eq!(stats.history(Module::Cpu), vec![(0.2, 0.0), (0.6, 0.0)]);
        assert!((stats.fraction(Module::Cpu, 0.5) - 0.4).abs() < 1e-9);
        // A reading of the others keeps the CPU's line as it was.
        stats.take(Sample { fresh: Module::Ram.bit(), ..sample(0.6) });
        assert_eq!(stats.history(Module::Cpu).len(), 2);
        assert!(stats.history(Module::Gpu).is_empty());
        for _ in 0..HISTORY * 2 {
            stats.take(sample(0.1));
        }
        assert_eq!(stats.history(Module::Cpu).len(), HISTORY + 1);
    }
}
