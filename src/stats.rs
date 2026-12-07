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
    path::{Path, PathBuf},
    io::Write,
    process::{Child, Command, Stdio},
    sync::{
        mpsc::{self, Receiver, Sender},
        Mutex,
    },
    time::{Duration, Instant},
};

use cairo::{Context, ImageSurface, LinearGradient};
use smithay::{
    backend::renderer::element::Id,
    utils::{Logical, Point, Rectangle},
};

use crate::{
    clockmenu::show_right,
    config::{self, Config, StatsColor, StatsFrame, StatsRows, StatsScale, StatsSymbols, StatsWidget, StatsWidgetKind},
    control::{draw_chevron, draw_list_row, draw_panel, draw_slider, draw_well, ease_out, rect, show_line, to_f64, OPEN_TIME},
    fileinfo::{RED, YELLOW},
    glass::Tier,
    menubar::{colors, font, show_text, Colors, text_size, MenuBar, Overlay, Popup, GAP_BELOW_BAR, MENU_BAR_HEIGHT, MENU_RADIUS},
    text::{self, Picture},
    Nekoland,
};

#[allow(dead_code)]
#[path = "../ui/src/tasks/proc.rs"]
mod proc;
#[allow(dead_code)]
#[path = "../ui/src/tasks/gpu.rs"]
mod gpu;
pub use gpu::Gpu;

type Rgb = (f64, f64, f64);

/// The most readings a panel's line holds, as its setting may ask.
const HISTORY: usize = 300;
/// How long a new reading takes to slide in and the bars to grow to it.
const SETTLE: f64 = 0.4;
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
const PADDING: i32 = 12;
const GAP: i32 = 8;
const INSET: i32 = 4;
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

// Reading, on the thread.

/// Counters that two readings turn into rates.
#[derive(Default)]
struct Before {
    /// Each `cpu` line of /proc/stat: in use by programs, by the kernel, idle, and in all.
    cpu: Vec<[u64; 4]>,
    disk: Option<(u64, u64)>,
    net: Option<(String, u64, u64)>,
    ticks: HashMap<i32, u64>,
    io: HashMap<i32, u64>,
    /// Each socket's bytes sent and received, by its addresses.
    sockets: HashMap<String, (u64, u64)>,
    /// Each DRM client's reading of each engine, by its process.
    engines: Engines,
    /// What lists the GPU's processes while its panel is open, where fdinfo does not: under
    /// WSL Windows' counters, else NVIDIA's own monitor.
    gpu_host: Host,
    pmon: Pmon,
    nvidia: Nvidia,
    public_ip: Option<(Instant, String, Option<(String, String)>)>,
    /// When each module, the processes and the sockets were read last.
    at: HashMap<Module, Option<Instant>>,
    processes_at: Option<Instant>,
    sockets_at: Option<Instant>,
    host: Host,
}

/// The seconds since `at`, which becomes now.
fn lap(at: &mut Option<Instant>) -> Option<f64> {
    let now = Instant::now();
    at.replace(now).map(|then| now.duration_since(then).as_secs_f64())
}

fn read(path: impl AsRef<Path>) -> String {
    std::fs::read_to_string(path).unwrap_or_default()
}

fn read_number(path: impl AsRef<Path>) -> Option<f64> {
    read(path).trim().parse().ok()
}

/// Each `cpu` line's times: user and nice, system, irq and softirq, idle and iowait, all.
fn parse_cpu_times(stat: &str) -> Vec<[u64; 4]> {
    stat.lines()
        .take_while(|line| line.starts_with("cpu"))
        .map(|line| {
            let times: Vec<u64> = line.split_whitespace().skip(1).take(8).filter_map(|time| time.parse().ok()).collect();
            let at = |index: usize| times.get(index).copied().unwrap_or(0);
            [at(0) + at(1), at(2) + at(5) + at(6), at(3) + at(4), times.iter().sum()]
        })
        .collect()
}

/// The share of the time between two readings spent in use, by programs, and by the kernel.
fn cpu_share(before: &[u64; 4], now: &[u64; 4]) -> (f64, f64, f64) {
    let total = now[3].saturating_sub(before[3]) as f64;
    if total <= 0.0 {
        return (0.0, 0.0, 0.0);
    }
    let part = |index: usize| now[index].saturating_sub(before[index]) as f64 / total;
    ((1.0 - part(2)).clamp(0.0, 1.0), part(0), part(1))
}

/// Each core's clock in MHz as cpufreq has it, a policy a core, in the cores' order.
fn read_clocks(cpufreq: &Path) -> Vec<f64> {
    let mut clocks: Vec<(u32, f64)> = std::fs::read_dir(cpufreq)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|policy| {
            let index = policy.file_name().to_str()?.strip_prefix("policy")?.parse().ok()?;
            Some((index, read_number(policy.path().join("scaling_cur_freq"))? / 1000.0))
        })
        .collect();
    clocks.sort_by_key(|(index, _)| *index);
    clocks.into_iter().map(|(_, mhz)| mhz).collect()
}

/// The CPU's reading, with its package's power from `rapl` and its cores' `clocks`.
fn read_cpu(before: &mut Before, temperatures: &[(String, f64)], rapl: &[(String, f64)], clocks: Vec<f64>) -> Option<Cpu> {
    let times = parse_cpu_times(&read("/proc/stat"));
    let previous = std::mem::replace(&mut before.cpu, times.clone());
    if previous.len() != times.len() || times.is_empty() {
        return None;
    }
    let shares: Vec<_> = previous.iter().zip(&times).map(|(before, now)| cpu_share(before, now)).collect();
    let (usage, user, system) = shares[0];
    let load: Vec<f64> = read("/proc/loadavg").split_whitespace().take(3).filter_map(|load| load.parse().ok()).collect();
    let threads = read("/proc/loadavg").split_whitespace().nth(3).and_then(|running| running.split_once('/')?.1.parse().ok());
    let processes = std::fs::read_dir("/proc")
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.file_name().to_str().is_some_and(|name| name.bytes().all(|byte| byte.is_ascii_digit())))
        .count();
    let power = rapl.iter().find(|(name, _)| name.starts_with("package")).map(|(_, watts)| *watts);
    Some(Cpu {
        power,
        tasks: threads.map(|threads| (processes, threads)),
        usage,
        user,
        system,
        cores: shares[1..].iter().map(|share| share.0).collect(),
        load: [0, 1, 2].map(|index| load.get(index).copied().unwrap_or(0.0)),
        uptime: read("/proc/uptime").split('.').next().and_then(|seconds| seconds.parse().ok()).unwrap_or(0),
        mhz: (!clocks.is_empty()).then(|| clocks.iter().sum::<f64>() / clocks.len() as f64),
        clocks,
        temperature: temperatures.iter().find(|(name, _)| name == "CPU").map(|(_, celsius)| *celsius),
    })
}

/// A value of /proc/meminfo, in bytes.
fn meminfo_bytes(meminfo: &str, key: &str) -> f64 {
    meminfo
        .lines()
        .find_map(|line| line.strip_prefix(key)?.strip_prefix(':'))
        .and_then(|value| value.split_whitespace().next()?.parse::<f64>().ok())
        .unwrap_or(0.0)
        * 1024.0
}

fn read_ram() -> Option<Ram> {
    parse_ram(&read("/proc/meminfo"), &read("/proc/pressure/memory"))
}

/// The memory as /proc/meminfo counts it, with /proc/pressure/memory's ten seconds.
fn parse_ram(meminfo: &str, pressure: &str) -> Option<Ram> {
    let bytes = |key| meminfo_bytes(meminfo, key);
    let total = bytes("MemTotal");
    if total <= 0.0 {
        return None;
    }
    let pressure = pressure
        .lines()
        .find_map(|line| line.strip_prefix("some "))
        .and_then(|line| line.split_whitespace().find_map(|field| field.strip_prefix("avg10=")))
        .and_then(|avg| avg.parse::<f64>().ok())
        .map(|percent| percent / 100.0);
    Some(Ram {
        apps: bytes("AnonPages"),
        kernel: bytes("Slab") + bytes("KernelStack") + bytes("PageTables"),
        shared: bytes("Shmem"),
        free: bytes("MemFree"),
        dirty: bytes("Dirty") + bytes("Writeback"),
        compressed: bytes("Zswapped"),
        total,
        used: total - bytes("MemAvailable"),
        cached: bytes("Cached") + bytes("Buffers") + bytes("SReclaimable"),
        swap: (bytes("SwapTotal") - bytes("SwapFree"), bytes("SwapTotal")),
        pressure,
        committed: bytes("Committed_AS"),
    })
}

/// Sectors read and written by the disks themselves, not their partitions, loop devices or
/// what is mapped over them.
fn parse_disk_sectors(diskstats: &str, is_disk: impl Fn(&str) -> bool) -> (u64, u64) {
    diskstats
        .lines()
        .filter_map(|line| {
            let fields: Vec<&str> = line.split_whitespace().collect();
            let sectors = |index: usize| fields.get(index).and_then(|field| field.parse::<u64>().ok()).unwrap_or(0);
            is_disk(fields.get(2)?).then(|| (sectors(5), sectors(9)))
        })
        .fold((0, 0), |(read, written), (r, w)| (read + r, written + w))
}

/// The size and free bytes of the filesystem mounted at `mount`.
fn room(mount: &str) -> Option<(f64, f64)> {
    let mount = std::ffi::CString::new(mount).ok()?;
    // SAFETY: statvfs fills the struct it is given, which lives through the call.
    unsafe {
        let mut stat: libc::statvfs = std::mem::zeroed();
        if libc::statvfs(mount.as_ptr(), &mut stat) != 0 {
            return None;
        }
        let block = stat.f_frsize as f64;
        Some((stat.f_blocks as f64 * block, stat.f_bavail as f64 * block))
    }
}

/// The room of the filesystem mounted at `mount`, the root's when empty, all the disks'
/// reading and writing, and each disk.
fn read_disk(before: &mut Before, elapsed: Option<f64>, mount: &str) -> Option<Disk> {
    let (total, free) = room(if mount.is_empty() { "/" } else { mount })?;
    let sectors = parse_disk_sectors(&read("/proc/diskstats"), |name| {
        Path::new("/sys/block").join(name).join("device").exists()
    });
    let rate = |now: u64, then: u64| match elapsed {
        Some(seconds) if seconds > 0.0 => now.saturating_sub(then) as f64 * 512.0 / seconds,
        _ => 0.0,
    };
    let (read_rate, write_rate) = before
        .disk
        .replace(sectors)
        .map_or((0.0, 0.0), |(read, written)| (rate(sectors.0, read), rate(sectors.1, written)));
    Some(Disk { total, free, read: read_rate, write: write_rate, drives: read_drives(Path::new(SENSORS)) })
}

/// /proc/mounts' filesystems that are on a device, by their device and mount point, the boot
/// partitions left out; a mount point's spaces and the like are written there in octal.
fn parse_mounts(mounts: &str) -> Vec<(&str, String)> {
    let unescape = |path: &str| {
        let mut bytes = Vec::new();
        let mut rest = path.as_bytes();
        while let Some((&first, after)) = rest.split_first() {
            let octal = after.get(..3).and_then(|digits| u8::from_str_radix(std::str::from_utf8(digits).ok()?, 8).ok());
            match octal.filter(|_| first == b'\\') {
                Some(byte) => {
                    bytes.push(byte);
                    rest = &after[3..];
                }
                None => {
                    bytes.push(first);
                    rest = after;
                }
            }
        }
        String::from_utf8_lossy(&bytes).into_owned()
    };
    mounts
        .lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            let (source, target) = (fields.next()?, unescape(fields.next()?));
            (source.starts_with("/dev/") && target != "/boot" && !target.starts_with("/boot/")).then_some((source, target))
        })
        .collect()
}

/// The disk a device is on: a partition's, or under what is mapped over it (an encrypted or a
/// logical volume), the disk of the first it is made of.
fn disk_of(device: &Path) -> Option<String> {
    let mut name = std::fs::canonicalize(device).ok()?.file_name()?.to_str()?.to_string();
    for _ in 0..8 {
        let block = Path::new("/sys/class/block").join(&name);
        let made_of = std::fs::read_dir(block.join("slaves")).into_iter().flatten().flatten().next();
        if let Some(slave) = made_of {
            name = slave.file_name().to_str()?.to_string();
        } else if block.join("partition").exists() {
            return Some(std::fs::canonicalize(&block).ok()?.parent()?.file_name()?.to_str()?.to_string());
        } else {
            return Some(name);
        }
    }
    None
}

/// The disks with a device behind them, not loop devices nor a card reader's empty slot, each
/// with what is mounted from it; a filesystem mounted twice, as a Btrfs subvolume or a bind
/// mount is, once, at its first mount point.
fn read_drives(sensors: &Path) -> Vec<Drive> {
    let mut names: Vec<String> = std::fs::read_dir("/sys/block")
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| {
            let block = Path::new("/sys/block").join(name);
            block.join("device").exists() && read_number(block.join("size")).is_some_and(|sectors| sectors > 0.0)
        })
        .collect();
    names.sort();
    let mut drives: Vec<(String, Drive)> = names
        .into_iter()
        .map(|name| {
            let block = Path::new("/sys/block").join(&name);
            let smart = parse_smart(&read(sensors.join(format!("smart-{name}.json"))));
            let model = read(block.join("device/model")).trim().to_string();
            let model = if !model.is_empty() {
                model
            } else {
                smart.as_ref().map(|smart| smart.model.clone()).filter(|model| !model.is_empty()).unwrap_or_else(|| name.clone())
            };
            // As the Disks app tells them: removable, or on USB.
            let usb = std::fs::canonicalize(&block).is_ok_and(|path| path.to_string_lossy().contains("/usb"));
            let external = usb || read(block.join("removable")).trim() == "1";
            let temperature = drive_temperature(&block.join("device")).or(smart.as_ref().and_then(|smart| smart.temperature));
            (name, Drive { model, external, smart, temperature, mounts: Vec::new() })
        })
        .collect();
    let mut seen = HashSet::new();
    for (source, target) in parse_mounts(&read("/proc/self/mounts")) {
        let Some(disk) = disk_of(Path::new(source)) else {
            continue;
        };
        let Some((_, drive)) = drives.iter_mut().find(|(name, _)| *name == disk) else {
            continue;
        };
        if !seen.insert(source.to_string()) {
            continue;
        }
        if let Some((total, free)) = room(&target) {
            drive.mounts.push((target, total, free));
        }
    }
    // Under WSL the disks above are the virtual ones; the host's own drives come after them.
    let host: Vec<(String, f64, f64)> = parse_host_mounts(&read("/proc/self/mounts"))
        .into_iter()
        .filter_map(|target| room(target).map(|(total, free)| (target.to_string(), total, free)))
        .collect();
    let host = (!host.is_empty()).then(|| Drive { model: "Windows".into(), mounts: host, ..Default::default() });
    drives.into_iter().map(|(_, drive)| drive).chain(host).collect()
}

/// Where WSL mounts the Windows drives, which /proc/mounts lists by their letters.
fn parse_host_mounts(mounts: &str) -> Vec<&str> {
    mounts
        .lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            let (source, target, kind) = (fields.next()?, fields.next()?, fields.next()?);
            let letter = source.as_bytes().first().is_some_and(u8::is_ascii_alphabetic) && source[1..].starts_with(":\\");
            (kind == "9p" && letter).then_some(target)
        })
        .collect()
}

/// A disk's temperature in °C from the hwmon its driver registers under its device: NVMe's
/// own, or drivetemp's for one on SATA.
fn drive_temperature(device: &Path) -> Option<f64> {
    [device.to_path_buf(), device.join("hwmon")].into_iter().find_map(|parent| {
        std::fs::read_dir(parent).ok()?.flatten().find_map(|entry| {
            let is_hwmon = entry.file_name().to_str().is_some_and(|name| name.starts_with("hwmon"));
            read_number(entry.path().join("temp1_input")).filter(|milli| is_hwmon && *milli > 0.0).map(|milli| milli / 1000.0)
        })
    })
}

/// smartctl's JSON for one disk, where it has an answer of the disk's.
fn parse_smart(json: &str) -> Option<Smart> {
    let value: serde_json::Value = serde_json::from_str(json).ok()?;
    let passed = value.get("smart_status")?.get("passed")?.as_bool()?;
    let health = value.get("nvme_smart_health_information_log");
    let number = |key: &str| health.and_then(|health| health.get(key)?.as_f64());
    Some(Smart {
        model: value.get("model_name").and_then(|model| model.as_str()).unwrap_or_default().trim().to_string(),
        passed,
        used: number("percentage_used").map(|percent| percent / 100.0),
        // NVMe counts in thousands of 512-byte units.
        written: number("data_units_written").map(|units| units * 512_000.0),
        temperature: value.get("temperature").and_then(|temperature| temperature.get("current")?.as_f64()),
        hours: value.get("power_on_time").and_then(|time| time.get("hours")?.as_f64()),
    })
}

/// nekoland-sensors' `power`: each RAPL domain's name and watts, from its milliwatts.
fn parse_rapl(published: &str) -> Vec<(String, f64)> {
    published
        .lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace().skip(1);
            let name = fields.next()?.to_string();
            Some((name, fields.next()?.parse::<f64>().ok()? / 1000.0))
        })
        .collect()
}

/// A battery's power in watts while the machine runs on it, which is the whole machine's.
fn battery_power() -> Option<f64> {
    std::fs::read_dir("/sys/class/power_supply").ok()?.flatten().find_map(|supply| {
        let path = supply.path();
        if read(path.join("type")).trim() != "Battery" || read(path.join("status")).trim() != "Discharging" {
            return None;
        }
        let micro = read_number(path.join("power_now"))
            .or_else(|| Some(read_number(path.join("current_now"))? * read_number(path.join("voltage_now"))? / 1e6))?;
        Some(micro / 1e6)
    })
}

/// The power from RAPL's domains, a battery and the discrete GPU, as `Power` takes them.
fn power_of(rapl: &[(String, f64)], battery: Option<f64>, cpu_limit: Option<f64>, gpu: Option<&Gpu>) -> Option<Power> {
    let mut parts: Vec<(String, f64, Option<f64>)> = Vec::new();
    let packages = rapl.iter().filter(|(name, _)| name.starts_with("package")).count();
    for (name, watts) in rapl {
        let shown = match name.as_str() {
            "core" => "CPU 核心".to_string(),
            "uncore" => "內顯".to_string(),
            "dram" => "記憶體".to_string(),
            "psys" => continue,
            package if packages > 1 => format!("CPU {}", package.trim_start_matches("package-")),
            _ => "CPU".to_string(),
        };
        let limit = (shown == "CPU").then_some(cpu_limit).flatten();
        parts.push((shown, *watts, limit));
    }
    let gpu_power = gpu.and_then(|gpu| Some((gpu.power?, gpu.power_limit)));
    if let Some((watts, limit)) = gpu_power {
        parts.push(("GPU".into(), watts, limit));
    }
    let measured: f64 = rapl.iter().filter(|(name, _)| name.starts_with("package")).map(|(_, watts)| watts).sum::<f64>()
        + gpu_power.map_or(0.0, |(watts, _)| watts);
    let platform = rapl.iter().find(|(name, _)| name == "psys").map(|(_, watts)| *watts);
    let (total, whole) = match platform.or(battery) {
        Some(watts) => (watts, true),
        None if !parts.is_empty() => (measured, false),
        None => return None,
    };
    let limit = cpu_limit.zip(gpu_power.map_or(Some(0.0), |(_, limit)| limit)).map(|(cpu, gpu)| cpu + gpu);
    Some(Power { total, whole, parts, limit: limit.filter(|limit| *limit > 0.0) })
}

/// The interface the default route goes out of, from /proc/net/route.
fn default_interface(route: &str) -> Option<String> {
    route.lines().skip(1).find_map(|line| {
        let mut fields = line.split_whitespace();
        let interface = fields.next()?;
        (fields.next()? == "00000000").then(|| interface.to_string())
    })
}

/// Where the default route out of `interface` goes, from /proc/net/route, which writes an
/// address as the machine holds it: its bytes backwards.
fn default_gateway(route: &str, interface: &str) -> Option<String> {
    route.lines().skip(1).find_map(|line| {
        let mut fields = line.split_whitespace();
        if fields.next()? != interface || fields.next()? != "00000000" {
            return None;
        }
        let address = u32::from_str_radix(fields.next()?, 16).ok().filter(|address| *address != 0)?;
        Some(std::net::Ipv4Addr::from(address.swap_bytes()).to_string())
    })
}

/// The first server a resolv.conf names.
fn first_nameserver(resolv: &str) -> Option<String> {
    resolv.lines().find_map(|line| line.strip_prefix("nameserver")?.split_whitespace().next().map(str::to_string))
}

/// The interface named, or the default route's without one.
fn read_network(before: &mut Before, elapsed: Option<f64>, named: &str) -> Option<Net> {
    let route = read("/proc/net/route");
    let interface = if named.is_empty() { default_interface(&route)? } else { named.to_string() };
    let statistics = PathBuf::from("/sys/class/net").join(&interface).join("statistics");
    let received = read_number(statistics.join("rx_bytes"))? as u64;
    let sent = read_number(statistics.join("tx_bytes"))? as u64;
    let rate = |now: u64, then: u64| match elapsed {
        Some(seconds) if seconds > 0.0 => now.saturating_sub(then) as f64 / seconds,
        _ => 0.0,
    };
    // Another interface starts again from nothing.
    let (received_rate, sent_rate) = match before.net.replace((interface.clone(), received, sent)) {
        Some((was, then_received, then_sent)) if was == interface => (rate(received, then_received), rate(sent, then_sent)),
        _ => (0.0, 0.0),
    };
    let device = PathBuf::from("/sys/class/net").join(&interface);
    let mac = read(device.join("address")).trim().to_string();
    let link = read_number(device.join("speed")).filter(|megabits| *megabits > 0.0);
    Some(Net {
        mac,
        link,
        gateway: default_gateway(&route, &interface),
        // systemd-resolved's own list names the servers; /etc/resolv.conf only its stub.
        dns: first_nameserver(&read("/run/systemd/resolve/resolv.conf")).or_else(|| first_nameserver(&read("/etc/resolv.conf"))),
        interface,
        received: received_rate,
        sent: sent_rate,
        received_total: received as f64,
        sent_total: sent as f64,
    })
}

/// One engine of a DRM client's: its name, and its busy time in nanoseconds over how many of
/// that engine there are, or, as xe counts and as is marked, its cycles over all there were.
type Engine = (String, u64, u64, bool);
/// The DRM clients by process and client, each with its driver, and what each engine read
/// before, by process, client and engine.
type Clients = HashMap<(i32, String), (String, Vec<Engine>)>;
type Engines = HashMap<(i32, String, String), (u64, u64)>;

/// A DRM client's fdinfo, as every driver that keeps count writes it: its driver, its
/// device's address with its ID, which no other client has, and its engines.
fn parse_fdinfo(fdinfo: &str) -> Option<(String, String, Vec<Engine>)> {
    let field = |key: &str| fdinfo.lines().find_map(|line| line.strip_prefix(key)?.strip_prefix(':')).map(str::trim);
    let number = |key: String| field(&key)?.parse::<u64>().ok();
    let driver = field("drm-driver")?;
    let engines = fdinfo
        .lines()
        .filter_map(|line| {
            let (key, value) = line.split_once(':')?;
            if let Some(engine) = key.strip_prefix("drm-cycles-") {
                return Some((engine.to_string(), value.trim().parse().ok()?, number(format!("drm-total-cycles-{engine}"))?, true));
            }
            let engine = key.strip_prefix("drm-engine-").filter(|engine| !engine.starts_with("capacity-"))?;
            let nanoseconds = value.trim().strip_suffix(" ns")?.parse().ok()?;
            Some((engine.to_string(), nanoseconds, number(format!("drm-engine-capacity-{engine}")).unwrap_or(1), false))
        })
        .collect();
    Some((driver.to_string(), format!("{} {}", field("drm-pdev").unwrap_or(driver), field("drm-client-id")?), engines))
}

/// The DRM clients of the processes that can be read, which are the user's own: a client
/// once a process, however many files the process has open on it.
fn read_clients() -> Clients {
    let mut clients = Clients::new();
    for process in std::fs::read_dir("/proc").into_iter().flatten().flatten() {
        let Some(pid) = process.file_name().to_str().and_then(|name| name.parse().ok()) else {
            continue;
        };
        for fd in std::fs::read_dir(process.path().join("fd")).into_iter().flatten().flatten() {
            let is_gpu = std::fs::read_link(fd.path()).is_ok_and(|target| target.starts_with("/dev/dri"));
            if !is_gpu {
                continue;
            }
            if let Some((driver, client, engines)) = parse_fdinfo(&read(process.path().join("fdinfo").join(fd.file_name()))) {
                clients.insert((pid, client), (driver, engines));
            }
        }
    }
    clients
}

/// What the clients' engines read, to count the next reading from.
fn engine_readings(clients: &Clients) -> Engines {
    let mut readings = Engines::new();
    for ((pid, client), (_, engines)) in clients {
        for (engine, busy, of, _) in engines {
            readings.insert((*pid, client.clone(), engine.clone()), (*busy, *of));
        }
    }
    readings
}

/// How busy the GPUs were kept over the `seconds` since `previous`, from 0 to 1 of an engine:
/// Intel's by its busiest engine, each client counted once whichever processes have it,
/// where there is one; and each process by the engine it kept busiest, its clients' added up.
// shortcut: Intel's own figure is still i915's alone, as its GPU's row is; xe's wants it too
// once one is seen.
fn drm_busy(previous: &Engines, clients: &Clients, seconds: f64) -> (Option<f64>, Vec<(i32, f64)>) {
    let mut counted = HashSet::new();
    let (mut intel, mut by_process): (HashMap<&str, f64>, HashMap<(i32, &str), f64>) = Default::default();
    for ((pid, client), (driver, engines)) in clients {
        for (engine, busy, of, cycles) in engines {
            let Some((then_busy, then_of)) = previous.get(&(*pid, client.clone(), engine.clone())) else {
                continue;
            };
            let busy = busy.saturating_sub(*then_busy) as f64;
            let share = match cycles {
                true => busy / of.saturating_sub(*then_of).max(1) as f64,
                false => busy / 1e9 / seconds / (*of).max(1) as f64,
            };
            *by_process.entry((*pid, engine.as_str())).or_default() += share;
            if driver == "i915" && counted.insert((client.as_str(), engine.as_str())) {
                *intel.entry(engine.as_str()).or_default() += share;
            }
        }
    }
    let mut busiest: HashMap<i32, f64> = HashMap::new();
    for ((pid, _), share) in by_process {
        let most = busiest.entry(pid).or_default();
        *most = most.max(share.min(1.0));
    }
    let has_intel = clients.values().any(|(driver, _)| driver == "i915");
    (has_intel.then(|| intel.values().copied().fold(0.0, f64::max).clamp(0.0, 1.0)), busiest.into_iter().collect())
}

/// Every GPU that has a busy figure: AMD's, NVIDIA's, then Intel's, the discrete ones first;
/// and how busy each process that says so in fdinfo keeps one, from 0 to 1.
fn read_gpus(before: &mut Before, elapsed: Option<f64>, every: u32) -> (Vec<Gpu>, Vec<(i32, f64)>) {
    let mut gpus: Vec<Gpu> = read_discrete(before, every).into_iter().collect();
    let clients = read_clients();
    let previous = std::mem::replace(&mut before.engines, engine_readings(&clients));
    let Some(seconds) = elapsed.filter(|seconds| *seconds > 0.0) else {
        return (gpus, Vec::new());
    };
    let (intel, by_process) = drm_busy(&previous, &clients, seconds);
    gpus.extend(intel.map(|usage| Gpu { name: "Intel Graphics".into(), usage, ..Default::default() }));
    (gpus, by_process)
}

/// What a chip is called among the temperatures, by its hwmon name.
fn chip_name(name: &str) -> String {
    match name {
        "coretemp" | "k10temp" | "zenpower" | "cpu_thermal" | "cpu-thermal" | "x86_pkg_temp" => "CPU".into(),
        "nvme" => "SSD".into(),
        "amdgpu" | "nouveau" | "radeon" => "GPU".into(),
        "acpitz" => "ACPI".into(),
        name if name.starts_with("iwlwifi") => "Wi-Fi".into(),
        name => name.split('_').next().unwrap_or(name).to_string(),
    }
}

/// The name and the divider of a voltage a chip does not label: the pins Nuvoton's NCT6796D
/// to NCT6799D give one use, and, on a board whose dividers are known, the others it adds.
// shortcut: only the PRIME B760M-A's dividers are known, as LibreHardwareMonitor gives its
// siblings' and as its own readings bear out; another board's need its table's entry.
fn voltage_name(chip: &str, board: &str, index: u32) -> Option<(&'static str, f64)> {
    if !chip.starts_with("nct679") {
        return None;
    }
    match (index, board) {
        (2, _) => Some(("AVSB", 1.0)),
        (3, _) => Some(("+3.3V", 1.0)),
        (7, _) => Some(("+3.3V 待機", 1.0)),
        (8, _) => Some(("CMOS 電池", 1.0)),
        (1, "PRIME B760M-A") => Some(("+5V", 5.0)),
        (4, "PRIME B760M-A") => Some(("+12V", 12.0)),
        _ => None,
    }
}

/// `name`, numbered from the second of its kind among the temperatures `found`.
fn numbered(found: &[(String, f64)], name: &str) -> String {
    let same = found.iter().filter(|(found, _)| found.starts_with(name)).count();
    if same == 0 { name.to_string() } else { format!("{name} {}", same + 1) }
}

/// The thermal zones' temperatures by what they are of, for a machine whose chips are not
/// in hwmon, as many an ARM board's are not.
fn read_thermal_zones(thermal: &Path) -> Vec<(String, f64)> {
    let mut zones: Vec<PathBuf> = std::fs::read_dir(thermal)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.file_name().and_then(|name| name.to_str()).is_some_and(|name| name.starts_with("thermal_zone")))
        .collect();
    zones.sort_by_key(|path| (path.as_os_str().len(), path.clone()));
    let mut temperatures = Vec::new();
    for zone in zones {
        if let Some(milli) = read_number(zone.join("temp")).filter(|milli| *milli > 0.0) {
            let name = numbered(&temperatures, &chip_name(read(zone.join("type")).trim()));
            temperatures.push((name, milli / 1000.0));
        }
    }
    temperatures
}

/// The first battery in `supplies`, by its charge where it counts that and by its energy
/// where it counts that.
fn read_battery(supplies: &Path) -> Option<Battery> {
    std::fs::read_dir(supplies).ok()?.flatten().find_map(|supply| {
        let path = supply.path();
        if read(path.join("type")).trim() != "Battery" {
            return None;
        }
        let number = |file: &str| read_number(path.join(file));
        let either = |kind: &str| number(&format!("energy_{kind}")).or_else(|| number(&format!("charge_{kind}")));
        let level = number("capacity").map(|percent| percent / 100.0).or_else(|| Some(either("now")? / either("full")?))?;
        let status = match read(path.join("status")).trim() {
            "Charging" => "充電中",
            "Discharging" => "放電中",
            "Full" => "已充滿",
            "Not charging" => "未充電",
            _ => "",
        };
        Some(Battery {
            level: level.clamp(0.0, 1.0),
            status,
            health: either("full").zip(either("full_design")).filter(|(_, design)| *design > 0.0).map(|(full, design)| full / design),
            cycles: number("cycle_count").filter(|cycles| *cycles > 0.0).map(|cycles| cycles as u32),
            volts: number("voltage_now").map(|micro| micro / 1e6),
        })
    })
}

/// Each chip's first temperature, which is its package's or composite's, each fan, the
/// voltages known by name, the critical temperatures, and the chips' other temperatures, of
/// the chips in `hwmon`.
#[allow(clippy::type_complexity)]
fn read_sensors(hwmon: &Path) -> (Vec<(String, f64)>, Vec<Fan>, Vec<(String, f64)>, Vec<(String, f64)>, Vec<(String, Vec<(String, f64)>)>) {
    let board = read("/sys/class/dmi/id/board_name").trim().to_string();
    let mut chips: Vec<PathBuf> = std::fs::read_dir(hwmon)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .collect();
    chips.sort_by_key(|path| {
        let name = path.file_name().and_then(|name| name.to_str()).unwrap_or_default().to_string();
        (name.len(), name)
    });
    let (mut temperatures, mut fans, mut voltages, mut critical, mut others) = (Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new());
    for chip in chips {
        let chip_type = read(chip.join("name")).trim().to_string();
        let name = chip_name(&chip_type);
        let mut inputs: Vec<(u32, String)> = std::fs::read_dir(&chip)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|entry| entry.file_name().into_string().ok())
            .filter_map(|file| {
                let stem = file.strip_suffix("_input")?;
                let index = stem.trim_start_matches(|c: char| c.is_ascii_alphabetic()).parse().ok()?;
                Some((index, stem.to_string()))
            })
            .collect();
        inputs.sort();
        if let Some((_, stem)) = inputs.iter().find(|(_, stem)| stem.starts_with("temp")) {
            if let Some(milli) = read_number(chip.join(format!("{stem}_input"))).filter(|milli| *milli > 0.0) {
                let shown = numbered(&temperatures, &name);
                if let Some(limit) = read_number(chip.join(format!("{stem}_crit"))).filter(|milli| *milli > 0.0) {
                    critical.push((shown.clone(), limit / 1000.0));
                }
                // The rest that say what they are; an input nothing is wired to has no name,
                // or reads what no part could be at.
                let rest: Vec<(String, f64)> = inputs
                    .iter()
                    .filter(|(_, other)| other.starts_with("temp") && other != stem)
                    .filter_map(|(_, other)| {
                        let label = read(chip.join(format!("{other}_label"))).trim().to_string();
                        let celsius = read_number(chip.join(format!("{other}_input")))? / 1000.0;
                        (!label.is_empty() && celsius > 0.0 && celsius < 125.0).then_some((label, celsius))
                    })
                    .collect();
                if !rest.is_empty() {
                    others.push((shown.clone(), rest));
                }
                temperatures.push((shown, milli / 1000.0));
            }
        }
        for (index, stem) in inputs.iter().filter(|(_, stem)| stem.starts_with("fan")) {
            if let Some(rpm) = read_number(chip.join(format!("{stem}_input"))) {
                let label = read(chip.join(format!("{stem}_label"))).trim().to_string();
                // shortcut: fanN is taken to be driven by pwmN, as most chips have it; a chip
                // that maps them otherwise needs its pwmN_auto_channels read.
                let pwm = chip.join(format!("pwm{index}"));
                let control = read_number(&pwm).zip(read_number(chip.join(format!("pwm{index}_enable"))));
                fans.push(Fan {
                    name: if label.is_empty() { format!("風扇 {index}") } else { label },
                    rpm,
                    pwm: control.map(|(duty, enable)| (pwm, duty / 255.0, enable as u8)),
                });
            }
        }
        for (index, stem) in inputs.iter().filter(|(_, stem)| stem.starts_with("in")) {
            let Some(milli) = read_number(chip.join(format!("{stem}_input"))) else {
                continue;
            };
            let label = read(chip.join(format!("{stem}_label"))).trim().to_string();
            let named = if label.is_empty() { voltage_name(&chip_type, &board, *index) } else { Some(("", 1.0)) };
            if let Some((known, divider)) = named {
                let shown = if label.is_empty() { known.to_string() } else { label };
                voltages.push((shown, milli / 1000.0 * divider));
            }
        }
    }
    (temperatures, fans, voltages, critical, others)
}

/// What Windows' performance counters are asked under WSL, where Linux is shown none of the
/// machine's sensors: the power RAPL measures, the firmware's thermal zones in tenths of a
/// kelvin, and the processor's nominal clock with how far each core runs from it. All are
/// read without an administrator's rights; what needs a driver in the kernel, as the board's
/// voltages, its fans and the cores' temperatures do, is not to be had this way.
// shortcut: the counters are asked for by their English names, which a Windows in another
// language does not know; ask by their indices in the registry once one is met.
const HOST_COUNTERS: [&str; 4] = [
    r"\Energy Meter(*)\Power",
    r"\Thermal Zone Information(*)\High Precision Temperature",
    r"\Processor Information(_Total)\Processor Frequency",
    r"\Processor Information(*)\% Processor Performance",
];
/// What they are asked for the GPU's processes, which under WSL are Windows' own: how busy
/// each keeps each engine, and each process's ID under its name.
// shortcut: of the engines only those that draw and that decode and encode video, and from a
// typeperf of its own kept only while the GPU's panel is open, started anew each time: it
// lists nothing for 6 to 12 seconds, takes 2 to 4% of a core of Windows' for these thousand
// columns, every engine several times that, and knows only the processes there were when it
// started. Read the counters through PDH itself, from a helper of Nekoland's own, once the
// list is wanted at once.
const HOST_GPU_COUNTERS: [&str; 4] = [
    r"\GPU Engine(*engtype_3D)\Utilization Percentage",
    r"\GPU Engine(*engtype_VideoDecode)\Utilization Percentage",
    r"\GPU Engine(*engtype_VideoEncode)\Utilization Percentage",
    r"\Process(*)\ID Process",
];
/// The seconds between the host's readings, and where its typeperf is when it is not on the path.
const HOST_EVERY: &str = "2";
const HOST_TYPEPERF: &str = "/mnt/c/Windows/System32/typeperf.exe";

/// What the host's counters said last: RAPL's domains in watts, as `parse_rapl` names them,
/// each thermal zone in °C, each core's clock in MHz, and each process that keeps a GPU busy,
/// by name, with its busiest engine in percent.
#[derive(Clone, Debug, Default, PartialEq)]
struct HostReading {
    rapl: Vec<(String, f64)>,
    zones: Vec<(String, f64)>,
    clocks: Vec<f64>,
    gpu: Vec<(String, f64)>,
}

/// typeperf's first line: the counters' paths, a column each, without the machine's name.
fn parse_host_columns(line: &str) -> Option<Vec<String>> {
    let columns = line.strip_prefix("\"(PDH-CSV")?.split("\",\"").skip(1);
    Some(columns.map(|path| path.trim_end_matches('"').trim_start_matches('\\').split_once('\\').map_or("", |(_, counter)| counter).to_string()).collect())
}

/// One of typeperf's lines of readings, by the `columns` its first line named.
fn parse_host_row(columns: &[String], line: &str) -> Option<HostReading> {
    // A Windows that writes its decimals with a comma writes them so here too.
    let values: Vec<Option<f64>> = line.split("\",\"").skip(1).map(|value| value.trim_matches('"').trim().replace(',', ".").parse().ok()).collect();
    if values.len() != columns.len() || columns.is_empty() {
        return None;
    }
    let mut reading = HostReading::default();
    let (mut nominal, mut cores) = (None, Vec::new());
    let (mut engines, mut names): (HashMap<(u32, &str), f64>, HashMap<u32, &str>) = Default::default();
    for (column, value) in columns.iter().zip(values) {
        let named = column.split_once(")\\").and_then(|(of, counter)| Some((of.split_once('(')?, counter)));
        let Some((((set, instance), counter), value)) = named.zip(value) else {
            continue;
        };
        match (set.to_ascii_lowercase().as_str(), counter) {
            // In milliwatts. A domain the processor has not reads nothing.
            ("energy meter", _) if value > 0.0 => {
                let (package, domain) = instance.strip_prefix("RAPL_Package").and_then(|rest| rest.split_once('_')).unwrap_or_default();
                let name = match domain {
                    "PKG" => format!("package-{package}"),
                    "PP0" => "core".into(),
                    "PP1" => "uncore".into(),
                    "DRAM" => "dram".into(),
                    _ => continue,
                };
                reading.rapl.push((name, value / 1000.0));
            }
            ("thermal zone information", _) if value > 0.0 => reading.zones.push((instance.to_string(), value / 10.0 - 273.15)),
            ("processor information", "Processor Frequency") => nominal = Some(value),
            // A core's place, as `socket,core`; the sums of a socket's and of them all are
            // left out.
            ("processor information", _) => {
                let place = instance.split_once(',').and_then(|(socket, core)| Some((socket.parse::<u32>().ok()?, core.parse::<u32>().ok()?)));
                cores.extend(place.map(|place| (place, value)));
            }
            // An engine as `pid_<ID>_luid_<adapter>_phys_0_eng_<index>_engtype_<kind>`, and a
            // process by its name; a second of either of one name is numbered after a `#`.
            ("gpu engine", _) => {
                let of = instance.strip_prefix("pid_").and_then(|rest| rest.split_once('_'));
                if let Some((pid, engine)) = of.and_then(|(pid, engine)| Some((pid.parse().ok()?, engine))) {
                    *engines.entry((pid, engine.split('#').next().unwrap_or(engine))).or_default() += value;
                }
            }
            ("process", "ID Process") => {
                names.insert(value as u32, instance.split('#').next().unwrap_or(instance));
            }
            _ => {}
        }
    }
    cores.sort_by_key(|(place, _)| *place);
    reading.clocks = cores.into_iter().filter_map(|(_, percent)| Some(nominal? * percent / 100.0)).collect();
    let mut busiest: HashMap<u32, f64> = HashMap::new();
    for ((pid, _), percent) in engines {
        let most = busiest.entry(pid).or_default();
        *most = most.max(percent);
    }
    reading.gpu = busiest.into_iter().filter_map(|(pid, percent)| Some((names.get(&pid)?.to_string(), percent))).collect();
    Some(reading)
}

/// Whether this Linux runs under WSL, where Windows' programs can be run.
fn is_wsl() -> bool {
    std::env::var_os("WSL_DISTRO_NAME").is_some()
        || ["WSLInterop", "WSLInterop-late"].iter().any(|name| Path::new("/proc/sys/fs/binfmt_misc").join(name).exists())
}

/// A program kept running that writes a line now and then, read here without waiting for one.
#[derive(Default)]
struct Helper {
    child: Option<Child>,
    /// Whether it was started since it was last wanted, so that one that ends is not started
    /// over and over.
    tried: bool,
    /// What was read of a line not yet whole.
    pending: Vec<u8>,
}

impl Helper {
    /// Starts the first of `programs` there is, with `args`, when `wanted`, and stops it when not.
    fn keep(&mut self, wanted: bool, programs: &[&str], args: &[&str]) {
        if !wanted {
            if let Some(mut child) = self.child.take() {
                let _ = child.kill();
                let _ = child.wait();
            }
            *self = Self::default();
            return;
        }
        if self.tried {
            return;
        }
        self.tried = true;
        let start = |program: &&str| {
            crate::config::ends_with_us(Command::new(program).args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null())).spawn().ok()
        };
        let Some(child) = programs.iter().find_map(start) else {
            return;
        };
        if let Some(out) = &child.stdout {
            // SAFETY: the descriptor is the child's pipe, open as long as `child` is kept.
            unsafe { libc::fcntl(std::os::fd::AsRawFd::as_raw_fd(out), libc::F_SETFL, libc::O_NONBLOCK) };
        }
        self.child = Some(child);
    }

    /// The whole lines it wrote since the last time, and whether it ended.
    fn poll(&mut self) -> (Vec<String>, bool) {
        let Some(out) = self.child.as_mut().and_then(|child| child.stdout.as_mut()) else {
            return (Vec::new(), false);
        };
        let mut bytes = [0; 4096];
        let mut read = Vec::new();
        let ended = loop {
            match std::io::Read::read(out, &mut bytes) {
                Ok(0) => break true,
                Ok(count) => read.extend_from_slice(&bytes[..count]),
                Err(err) => break err.kind() != std::io::ErrorKind::WouldBlock,
            }
        };
        if ended {
            if let Some(mut child) = self.child.take() {
                let _ = child.wait();
            }
        }
        (self.lines(&read), ended)
    }

    /// The whole lines among `bytes` and what was pending before them.
    fn lines(&mut self, bytes: &[u8]) -> Vec<String> {
        self.pending.extend_from_slice(bytes);
        let mut lines = Vec::new();
        while let Some(end) = self.pending.iter().position(|byte| *byte == b'\n') {
            let line: Vec<u8> = self.pending.drain(..=end).collect();
            lines.push(String::from_utf8_lossy(&line).trim().to_string());
        }
        lines
    }
}

/// The host's counters under WSL: one typeperf kept running while a reading of its is shown,
/// which writes a line every `HOST_EVERY` seconds.
#[derive(Default)]
struct Host {
    wsl: Option<bool>,
    helper: Helper,
    /// The columns the first line named.
    columns: Vec<String>,
    /// Each zone's first reading, and the zones that have read anything else since: a board
    /// without a zone of its own gives one that never moves, which is no temperature.
    first: HashMap<String, f64>,
    moved: HashSet<String>,
    reading: HostReading,
}

impl Host {
    /// Starts `counters` when `wanted` and stops them when not.
    fn keep(&mut self, wanted: bool, counters: &[&str]) {
        if !wanted {
            self.helper.keep(false, &[], &[]);
            *self = Self { wsl: self.wsl, ..Default::default() };
        } else if *self.wsl.get_or_insert_with(is_wsl) {
            self.helper.keep(true, &["typeperf.exe", HOST_TYPEPERF], &[counters, &["-si", HOST_EVERY][..]].concat());
        }
    }

    /// Takes in what the counters wrote since the last time.
    fn poll(&mut self) {
        let (lines, ended) = self.helper.poll();
        self.take(lines);
        if ended {
            // It ended: Windows has none of the counters, or was told to stop it.
            self.reading = HostReading::default();
        }
    }

    fn take(&mut self, lines: Vec<String>) {
        for line in lines {
            if let Some(columns) = parse_host_columns(&line) {
                self.columns = columns;
            } else if let Some(mut reading) = parse_host_row(&self.columns, &line) {
                for (zone, celsius) in &reading.zones {
                    if *self.first.entry(zone.clone()).or_insert(*celsius) != *celsius {
                        self.moved.insert(zone.clone());
                    }
                }
                reading.zones.retain(|(zone, _)| self.moved.contains(zone));
                self.reading = reading;
            }
        }
    }
}

/// `nvidia-smi pmon`'s line of its columns' names, the time's first as `-o T` adds it.
fn parse_pmon_columns(line: &str) -> Option<Vec<String>> {
    let names: Vec<String> = line.strip_prefix('#')?.split_whitespace().map(str::to_string).collect();
    names.iter().any(|name| name == "pid").then_some(names)
}

/// One of pmon's lines by its `columns`: its time, and its process's ID with how busy the
/// process keeps the GPU's busiest part, from 0 to 1. A line of no process, or of one the
/// driver does not say it of, has its time alone.
fn parse_pmon_row(columns: &[String], line: &str) -> Option<(String, Option<(i32, f64)>)> {
    if line.starts_with('#') {
        return None;
    }
    let fields: Vec<&str> = line.split_whitespace().collect();
    let field = |name: &str| fields.get(columns.iter().position(|column| column == name)?).copied();
    // The memory's controller is no part that works for a process: left out.
    let parts = ["sm", "enc", "dec", "jpg", "ofa"].into_iter().filter_map(|part| field(part)?.parse::<f64>().ok());
    let busiest = parts.reduce(f64::max).map(|percent| percent / 100.0);
    Some((field("Time")?.to_string(), field("pid").and_then(|pid| pid.parse().ok()).zip(busiest)))
}

/// NVIDIA's own monitor of its processes, whose driver has no fdinfo: kept running while
/// the GPU's panel is open, it writes a line a process every `HOST_EVERY` seconds.
// shortcut: what it costs on Linux is not measured (on Windows 28% of a core, where it is
// not run); it is kept to the open panel for that, and wants measuring before it is kept on.
#[derive(Default)]
struct Pmon {
    helper: Helper,
    columns: Vec<String>,
    /// The time of the lines it wrote last, and their processes.
    time: String,
    busy: Vec<(i32, f64)>,
}

impl Pmon {
    fn keep(&mut self, wanted: bool) {
        self.helper.keep(wanted, &["nvidia-smi"], &["pmon", "-d", HOST_EVERY, "-o", "T"]);
        if !wanted {
            self.busy.clear();
        }
    }

    fn poll(&mut self) {
        let (lines, ended) = self.helper.poll();
        self.take(lines);
        if ended {
            self.busy.clear();
        }
    }

    fn take(&mut self, lines: Vec<String>) {
        for line in lines {
            if let Some(columns) = parse_pmon_columns(&line) {
                self.columns = columns;
            } else if let Some((time, process)) = parse_pmon_row(&self.columns, &line) {
                // Lines of one time are one reading; the next takes its place.
                if time != self.time {
                    self.time = time;
                    self.busy.clear();
                }
                self.busy.extend(process);
            }
        }
    }
}

/// NVIDIA's own reading of its card, whose driver tells of it nowhere else: one `nvidia-smi`
/// kept running while the reading is shown, which writes a line every so many seconds. One
/// started for each reading took a quarter of everything the readings cost at rest.
#[derive(Default)]
struct Nvidia {
    helper: Helper,
    /// The seconds between its lines it was started with.
    seconds: u32,
    /// Its last line; none before its first, and once it has ended.
    reading: Option<Gpu>,
}

impl Nvidia {
    /// Starts it, to write every `seconds`, when `wanted`, and stops it when not.
    fn keep(&mut self, wanted: bool, seconds: u32) {
        if !wanted || seconds != self.seconds {
            self.helper.keep(false, &[], &[]);
            *self = Self { seconds, ..Default::default() };
        }
        if wanted {
            let seconds = seconds.to_string();
            self.helper.keep(true, &["nvidia-smi"], &[&gpu::NVIDIA_ARGS[..], &["-l", &seconds]].concat());
        }
    }

    fn read(&mut self) -> Option<Gpu> {
        let (lines, ended) = self.helper.poll();
        if let Some(reading) = lines.iter().rev().find_map(|line| gpu::parse_nvidia(line)) {
            self.reading = Some(reading);
        }
        if ended {
            self.reading = None;
        }
        match (&self.reading, &self.helper.child) {
            // Running and yet to write its first line: a reading asked for by itself
            // meanwhile, for the bar not to wait for it.
            (None, Some(_)) => gpu::read_nvidia(),
            (reading, _) => reading.clone(),
        }
    }
}

/// The discrete GPU's reading: AMD's, else NVIDIA's, asked for every `seconds`.
fn read_discrete(before: &mut Before, seconds: u32) -> Option<Gpu> {
    gpu::read_amd().or_else(|| {
        before.nvidia.keep(true, seconds);
        before.nvidia.read()
    })
}

/// The `count` busiest, the processes of one name, as a program's many are, taken together.
fn busiest(amounts: Vec<(String, f64)>, count: usize) -> Vec<(String, f64)> {
    let mut by_name: HashMap<String, f64> = HashMap::new();
    for (name, amount) in amounts {
        *by_name.entry(name).or_default() += amount;
    }
    let mut amounts: Vec<(String, f64)> = by_name.into_iter().collect();
    amounts.sort_by(|a, b| b.1.total_cmp(&a.1));
    amounts.truncate(count);
    amounts
}

/// The busiest processes by CPU, by memory and by disk, `count` of each, those of an
/// application in `owners` taken together under its ID. Only the user's own processes say what
/// they read and write.
fn read_processes(
    before: &mut Before,
    elapsed: Option<f64>,
    count: usize,
    (procs, owners): (&[proc::Proc], &HashMap<i32, &str>),
) -> [Vec<(String, f64)>; 3] {
    let name = |proc: &proc::Proc| owners.get(&proc.pid).map_or_else(|| proc.name.clone(), |app| app.to_string());
    let io: HashMap<i32, u64> = procs.iter().filter_map(|proc| Some((proc.pid, proc.io?))).collect();
    let previous_io = std::mem::replace(&mut before.io, io);
    let by_disk: Vec<(String, f64)> = match elapsed {
        Some(seconds) if seconds > 0.0 => procs
            .iter()
            .filter_map(|proc| Some((name(proc), proc.io?.saturating_sub(*previous_io.get(&proc.pid)?) as f64 / seconds)))
            .filter(|(_, rate)| *rate > 0.0)
            .collect(),
        _ => Vec::new(),
    };
    // SAFETY: sysconf only reads a value of the system's.
    let ticks_per_second = unsafe { libc::sysconf(libc::_SC_CLK_TCK) }.max(1) as f64;
    let ticks: HashMap<i32, u64> = procs.iter().map(|proc| (proc.pid, proc.ticks)).collect();
    let previous = std::mem::replace(&mut before.ticks, ticks);
    let by_cpu: Vec<(String, f64)> = match elapsed {
        Some(seconds) if seconds > 0.0 => procs
            .iter()
            .filter_map(|proc| {
                let used = proc.ticks.saturating_sub(*previous.get(&proc.pid)?) as f64;
                Some((name(proc), used / ticks_per_second / seconds * 100.0))
            })
            .collect(),
        _ => Vec::new(),
    };
    let by_memory = procs.iter().filter_map(|proc| Some((name(proc), proc.memory? as f64))).collect();
    [busiest(by_cpu, count), busiest(by_memory, count), busiest(by_disk, count)]
}

/// Each TCP socket of `ss -tinpH` with its process's name: its addresses, and its bytes sent
/// and received. A socket whose process is not the user's has no name and is left out.
fn parse_ss(ss: &str) -> Vec<(String, String, u64, u64)> {
    let mut sockets = Vec::new();
    let mut lines = ss.lines().peekable();
    while let Some(line) = lines.next() {
        let details = match lines.peek() {
            Some(next) if next.starts_with(char::is_whitespace) => lines.next().unwrap_or_default(),
            _ => "",
        };
        let fields: Vec<&str> = line.split_whitespace().collect();
        let Some(name) = line.split("((\"").nth(1).and_then(|rest| rest.split('"').next()) else {
            continue;
        };
        let counter = |key: &str| {
            details.split_whitespace().find_map(|field| field.strip_prefix(key)?.parse::<u64>().ok()).unwrap_or(0)
        };
        let addresses = format!("{} {}", fields.get(3).unwrap_or(&""), fields.get(4).unwrap_or(&""));
        sockets.push((name.to_string(), addresses, counter("bytes_sent:"), counter("bytes_received:")));
    }
    sockets
}

/// The processes that send and receive the most over TCP, in and out in bytes a second, those
/// named in `apps` taken together under their application's ID.
fn read_network_processes(before: &mut Before, elapsed: Option<f64>, count: usize, apps: &HashMap<&str, &str>) -> Vec<(String, f64, f64)> {
    let Ok(output) = Command::new("ss").args(["-tinpH"]).output() else {
        return Vec::new();
    };
    let sockets = parse_ss(&String::from_utf8_lossy(&output.stdout));
    let previous = std::mem::replace(
        &mut before.sockets,
        sockets.iter().map(|(_, addresses, sent, received)| (addresses.clone(), (*sent, *received))).collect(),
    );
    let Some(seconds) = elapsed.filter(|seconds| *seconds > 0.0) else {
        return Vec::new();
    };
    let mut by_name: HashMap<String, (f64, f64)> = HashMap::new();
    for (name, addresses, sent, received) in &sockets {
        if let Some((then_sent, then_received)) = previous.get(addresses) {
            let rates = by_name.entry(apps.get(name.as_str()).map_or_else(|| name.clone(), |app| app.to_string())).or_default();
            rates.0 += received.saturating_sub(*then_received) as f64 / seconds;
            rates.1 += sent.saturating_sub(*then_sent) as f64 / seconds;
        }
    }
    let mut busiest: Vec<(String, f64, f64)> =
        by_name.into_iter().filter(|(_, (down, up))| down + up > 0.0).map(|(name, (down, up))| (name, down, up)).collect();
    busiest.sort_by(|a, b| (b.1 + b.2).total_cmp(&(a.1 + a.2)));
    busiest.truncate(count);
    busiest
}

/// The address and country Stats' own service sees, as `{"ipv4": …, "country": …}`.
fn parse_public_ip(json: &str) -> Option<(String, String)> {
    let value: serde_json::Value = serde_json::from_str(json).ok()?;
    let address = value.get("ipv4").or_else(|| value.get("ipv6"))?.as_str()?.to_string();
    let country = value.get("country").and_then(|country| country.as_str()).unwrap_or_default().to_string();
    Some((address, country))
}

fn fetch_public_ip() -> Option<(String, String)> {
    ["-4", "-6"].into_iter().find_map(|family| {
        let output = Command::new("curl").args(["-s", "--max-time", "5", family, PUBLIC_IP_SERVICE]).output().ok()?;
        parse_public_ip(&String::from_utf8_lossy(&output.stdout))
    })
}

/// The public address, asked for again every `PUBLIC_IP_EVERY` and when the interface changes.
fn read_public_ip(before: &mut Before, interface: &str) -> Option<(String, String)> {
    let fresh = before
        .public_ip
        .as_ref()
        .is_some_and(|(at, was, _)| was == interface && at.elapsed() < PUBLIC_IP_EVERY);
    if !fresh {
        before.public_ip = Some((Instant::now(), interface.to_string(), fetch_public_ip()));
    }
    before.public_ip.as_ref().and_then(|(_, _, found)| found.clone())
}

/// Reads into `sample` the modules `due` names, and drops what is no longer asked for.
fn read_sample(before: &mut Before, sample: &mut Sample, due: u32, asked: &Asked) {
    let reads = |module: Module| due & module.bit() != 0;
    let wants = |module: Module| asked.wanted & module.bit() != 0;
    let count = |module: Module| asked.processes[module as usize].min(MAX_PROCESSES);
    let every = |module: Module| asked.intervals[module as usize].clamp(1, 10);
    sample.fresh = due;
    sample.sensor.clone_from(&asked.sensor);
    let mut rapl = Vec::new();
    if reads(Module::Sensors) || reads(Module::Cpu) {
        before.host.poll();
        let host = before.host.reading.clone();
        let (mut temperatures, fans, voltages, critical, chips) = read_sensors(Path::new(HWMON));
        if temperatures.is_empty() {
            temperatures = read_thermal_zones(Path::new("/sys/class/thermal"));
        }
        for (_, celsius) in &host.zones {
            let name = numbered(&temperatures, "ACPI");
            temperatures.push((name, *celsius));
        }
        // What nekoland-sensors publishes, or under WSL what the host's counters say.
        rapl = parse_rapl(&read(Path::new(SENSORS).join("power")));
        if rapl.is_empty() {
            rapl = host.rapl;
        }
        if reads(Module::Cpu) {
            let clocks = read_clocks(Path::new("/sys/devices/system/cpu/cpufreq"));
            sample.cpu = read_cpu(before, &temperatures, &rapl, if clocks.is_empty() { host.clocks } else { clocks });
        }
        if reads(Module::Sensors) {
            (sample.temperatures, sample.fans, sample.voltages, sample.critical, sample.chips) = (temperatures, fans, voltages, critical, chips);
        }
    }
    // How busy each process keeps a GPU, from 0 to 1: fdinfo's, and NVIDIA's monitor's.
    let mut gpu_busy = Vec::new();
    if reads(Module::Gpu) {
        let elapsed = lap(before.at.entry(Module::Gpu).or_default());
        let (mut gpus, by_process) = read_gpus(before, elapsed, every(Module::Gpu));
        before.pmon.poll();
        before.gpu_host.poll();
        gpu_busy = by_process.into_iter().chain(before.pmon.busy.iter().copied()).filter(|(_, share)| *share > 0.0).collect();
        // The one asked for first.
        if let Some(at) = gpus.iter().position(|gpu| gpu.name == asked.gpu) {
            let asked = gpus.remove(at);
            gpus.insert(0, asked);
        }
        let mut gpus = gpus.into_iter();
        sample.gpu = gpus.next();
        sample.other_gpus = gpus.collect();
    }
    if reads(Module::Sensors) {
        // The GPU's own reading where it is shown, else one for its power alone.
        let discrete = if wants(Module::Gpu) { None } else { read_discrete(before, every(Module::Sensors)) };
        // NVIDIA's own driver registers no hwmon chip: its temperature comes with its reading.
        let gpu_temperature = sample.gpu.iter().chain(&sample.other_gpus).chain(&discrete).find_map(|gpu| gpu.temperature);
        if let Some(celsius) = gpu_temperature.filter(|_| !sample.temperatures.iter().any(|(name, _)| name.starts_with("GPU"))) {
            sample.temperatures.push(("GPU".into(), celsius));
        }
        let gpu = sample.gpu.iter().chain(&sample.other_gpus).find(|gpu| gpu.power.is_some()).or(discrete.as_ref());
        let cpu_limit = read_number(Path::new(RAPL).join("constraint_0_power_limit_uw")).map(|micro| micro / 1e6);
        sample.power = power_of(&rapl, battery_power(), cpu_limit, gpu);
        sample.battery = read_battery(Path::new("/sys/class/power_supply"));
    }
    if reads(Module::Ram) {
        sample.ram = read_ram();
    }
    if reads(Module::Disk) {
        let elapsed = lap(before.at.entry(Module::Disk).or_default());
        sample.disk = read_disk(before, elapsed, &asked.mount);
    }
    if reads(Module::Network) {
        let elapsed = lap(before.at.entry(Module::Network).or_default());
        sample.network = read_network(before, elapsed, &asked.interface);
        sample.public_ip = match sample.network.as_ref().filter(|_| asked.public_ip) {
            Some(net) => read_public_ip(before, &net.interface),
            None => None,
        };
    }
    // Every process's files are a long walk, and `ss` a program to start: behind a closed
    // panel the busiest are read only every `LISTS_EVERY`, so that one opened has its lists at
    // once, no older than that, and reads them with every reading from then on.
    let listed = |at: Option<Instant>| asked.listing || at.is_none_or(|at| at.elapsed() >= LISTS_EVERY);
    let by_process =
        listed(before.processes_at) && [Module::Cpu, Module::Ram, Module::Disk].into_iter().any(|module| reads(module) && count(module) > 0);
    let by_network = listed(before.sockets_at) && reads(Module::Network) && count(Module::Network) > 0;
    let by_gpu = reads(Module::Gpu) && count(Module::Gpu) > 0;
    // Under WSL the GPU's processes are Windows' own, which none of Linux's stands for.
    let mut top_gpu = before.gpu_host.reading.gpu.clone();
    // The processes are read for the GPU only when one keeps it busy: at rest none does.
    if by_process || by_network || (by_gpu && !gpu_busy.is_empty()) {
        let procs = proc::read_procs();
        let windows: HashMap<i32, String> = WINDOWS.lock().map(|windows| windows.iter().cloned().collect()).unwrap_or_default();
        let owners = proc::owners(&procs, &windows);
        sample.apps = owners.values().map(|app| app.to_string()).collect();
        let named = |(pid, share): (i32, f64)| {
            let name = owners.get(&pid).map(|app| app.to_string()).or_else(|| Some(procs.iter().find(|proc| proc.pid == pid)?.name.clone()))?;
            Some((name, share * 100.0))
        };
        top_gpu.extend(gpu_busy.into_iter().filter_map(named));
        if by_process {
            let most = [Module::Cpu, Module::Ram, Module::Disk].map(count).into_iter().max().unwrap_or(0);
            let elapsed = lap(&mut before.processes_at);
            let [mut cpu, mut ram, mut disk] = read_processes(before, elapsed, most, (&procs, &owners));
            cpu.truncate(count(Module::Cpu));
            ram.truncate(count(Module::Ram));
            disk.truncate(count(Module::Disk));
            [sample.top_cpu, sample.top_ram, sample.top_disk] = [cpu, ram, disk];
        }
        if by_network {
            let apps = procs.iter().filter_map(|proc| Some((proc.name.as_str(), *owners.get(&proc.pid)?))).collect();
            let elapsed = lap(&mut before.sockets_at);
            sample.top_network = read_network_processes(before, elapsed, count(Module::Network), &apps);
        }
    }
    if by_gpu {
        // What would be written as nothing is left out.
        top_gpu.retain(|(_, percent)| *percent >= 0.05);
        sample.top_gpu = busiest(top_gpu, count(Module::Gpu));
    }
    // What is no longer asked for goes.
    for module in Module::ALL.into_iter().filter(|module| count(*module) == 0) {
        match module {
            Module::Cpu => sample.top_cpu.clear(),
            Module::Gpu => sample.top_gpu.clear(),
            Module::Ram => sample.top_ram.clear(),
            Module::Disk => sample.top_disk.clear(),
            Module::Network => sample.top_network.clear(),
            Module::Sensors => {}
        }
    }
    for module in Module::ALL.into_iter().filter(|module| !wants(*module)) {
        before.at.remove(&module);
        match module {
            Module::Cpu => sample.cpu = None,
            Module::Gpu => (sample.gpu, sample.other_gpus) = (None, Vec::new()),
            Module::Ram => sample.ram = None,
            Module::Disk => sample.disk = None,
            Module::Network => (sample.network, sample.public_ip) = (None, None),
            Module::Sensors => {
                sample.temperatures.clear();
                sample.chips.clear();
                sample.battery = None;
                sample.fans.clear();
                sample.voltages.clear();
                sample.critical.clear();
                sample.power = None;
            }
        }
    }
}

/// How long until a module read every `seconds` is read next, `since` the reading began: on
/// the seconds every module shares, so that their readings come together and the bar is drawn
/// once for them all. Each on a second of its own, as when one was turned on later than the
/// rest, had the bar drawn up to six times a second with nothing else on the screen moving.
/// A wait of under half its time is left out, for no rate to be counted over a moment.
fn until_shared_tick(since: Duration, seconds: u64) -> Duration {
    let every = Duration::from_secs(seconds.max(1));
    let left = every - Duration::from_nanos((since.as_nanos() % every.as_nanos()) as u64);
    if left < every / 2 {
        left + every
    } else {
        left
    }
}

/// Reads each module `ASKED` wants every its seconds, until nobody takes the readings.
fn spawn_reader() -> Option<Receiver<Sample>> {
    let (send, found) = mpsc::channel();
    let spawned = std::thread::Builder::new().name("nekoland-stats".into()).spawn(move || {
        let mut before = Before::default();
        let mut sample = Sample::default();
        // When each module is read next.
        let mut next: HashMap<Module, Instant> = HashMap::new();
        let started = Instant::now();
        loop {
            let asked = ASKED.lock().map(|asked| asked.clone()).unwrap_or_default();
            next.retain(|module, _| asked.wanted & module.bit() != 0);
            before.host.keep(asked.wanted & (Module::Cpu.bit() | Module::Sensors.bit()) != 0, &HOST_COUNTERS);
            let listed = asked.gpu_shown && asked.wanted & Module::Gpu.bit() != 0 && asked.processes[Module::Gpu as usize] > 0;
            before.gpu_host.keep(listed, &HOST_GPU_COUNTERS);
            before.pmon.keep(listed && before.gpu_host.wsl == Some(false));
            // Started by the first reading that finds no other card.
            if asked.wanted & (Module::Gpu.bit() | Module::Sensors.bit()) == 0 {
                before.nvidia.keep(false, 0);
            }
            let now = Instant::now();
            let due = Module::ALL
                .into_iter()
                .filter(|module| asked.wanted & module.bit() != 0 && next.get(module).is_none_or(|at| *at <= now))
                .fold(0, |bits, module| bits | module.bit());
            if due != 0 {
                for module in Module::ALL.into_iter().filter(|module| due & module.bit() != 0) {
                    // What was just asked for has nothing to count from; it is read again soon.
                    let wait = match next.contains_key(&module) {
                        true => until_shared_tick(now.duration_since(started), asked.intervals[module as usize].clamp(1, 10).into()),
                        false => Duration::from_millis(500),
                    };
                    next.insert(module, now + wait);
                }
                read_sample(&mut before, &mut sample, due, &asked);
                if send.send(sample.clone()).is_err() {
                    return;
                }
            }
            // Asked again at least each second, for what the settings change.
            let soonest = next.values().min().map_or(Duration::from_secs(1), |at| at.saturating_duration_since(Instant::now()));
            std::thread::sleep(soonest.clamp(Duration::from_millis(100), Duration::from_secs(1)));
        }
    });
    match spawned {
        Ok(_) => Some(found),
        Err(err) => {
            tracing::warn!("no system readings: {err}");
            None
        }
    }
}

// Words.

fn percent(value: f64) -> String {
    format!("{:.0}%", value * 100.0)
}

/// Bytes in the binary units, with a decimal under ten.
fn size_text(bytes: f64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes.max(0.0);
    let mut unit = 0;
    while value >= 1000.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 || value >= 10.0 {
        format!("{value:.0} {}", UNITS[unit])
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

fn speed_text(bytes: f64) -> String {
    format!("{}/s", size_text(bytes))
}

/// Bytes a second as bits, in the decimal units networks are sold in.
fn bits_text(bytes: f64) -> String {
    const UNITS: [&str; 4] = ["b/s", "Kb/s", "Mb/s", "Gb/s"];
    let mut value = (bytes * 8.0).max(0.0);
    let mut unit = 0;
    while value >= 1000.0 && unit < UNITS.len() - 1 {
        value /= 1000.0;
        unit += 1;
    }
    if unit == 0 || value >= 10.0 {
        format!("{value:.0} {}", UNITS[unit])
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

/// What the helper is told to set the fan at `pwm`: `mode`, its `pwm_enable`, or `speed`,
/// how fast from 0 to 255.
fn fan_command(command: &str, pwm: &str, value: u32) -> String {
    format!("{command} {pwm} {value}\n")
}

/// Where the fans are set from: a thread handing each command to the helper, started once
/// as root through pkexec and kept until the compositor exits and its input closes, so the
/// password is asked once a login. Started again, asking again, if it was refused or ended.
fn fan_helper() -> Option<Sender<String>> {
    let (sender, commands) = mpsc::channel::<String>();
    let spawned = std::thread::Builder::new().name("nekoland-fan".into()).spawn(move || {
        let mut helper: Option<Child> = None;
        for command in commands {
            if let Some(mut ended) = helper.take_if(|child| !matches!(child.try_wait(), Ok(None))) {
                let _ = ended.wait();
            }
            if helper.is_none() {
                match Command::new("pkexec").args([FAN_HELPER, "serve"]).stdin(Stdio::piped()).spawn() {
                    Ok(child) => helper = Some(child),
                    Err(err) => {
                        tracing::warn!("pkexec {FAN_HELPER} serve: {err}");
                        continue;
                    }
                }
            }
            let child = helper.as_mut().expect("started above");
            let written = child.stdin.as_mut().expect("piped").write_all(command.as_bytes());
            if let Err(err) = written {
                tracing::warn!("{FAN_HELPER}: {err}");
                let _ = child.kill();
                let _ = child.wait();
                helper = None;
            }
        }
    });
    match spawned {
        Ok(_) => Some(sender),
        Err(err) => {
            tracing::warn!("nekoland-fan: {err}");
            None
        }
    }
}

/// `template` with each reading's name, `$cpu` and the like, replaced by its value, or by – for
/// one not read.
fn fill_text(template: &str, sample: &Sample, fahrenheit: bool) -> String {
    let usage = |module| sample.fraction(module).map(percent);
    let net = sample.network.as_ref();
    [
        ("$cpu", usage(Module::Cpu)),
        ("$gpu", usage(Module::Gpu)),
        ("$ram", usage(Module::Ram)),
        ("$disk", usage(Module::Disk)),
        ("$temp", sample.hottest().map(|(_, celsius)| temperature_text(*celsius, fahrenheit, false))),
        ("$down", net.map(|net| speed_text(net.received))),
        ("$up", net.map(|net| speed_text(net.sent))),
        ("$power", sample.power.as_ref().map(|power| watts_text(power.total))),
    ]
    .into_iter()
    .fold(template.to_string(), |text, (name, value)| text.replace(name, value.as_deref().unwrap_or("–")))
}

fn watts_text(watts: f64) -> String {
    format!("{watts:.0} W")
}

fn temperature_text(celsius: f64, fahrenheit: bool, unit: bool) -> String {
    let (value, symbol) = if fahrenheit { (celsius * 9.0 / 5.0 + 32.0, "°F") } else { (celsius, "°C") };
    if unit {
        format!("{value:.0} {symbol}")
    } else {
        format!("{value:.0}°")
    }
}

fn uptime_text(seconds: u64) -> String {
    let (days, hours, minutes) = (seconds / 86_400, seconds / 3600 % 24, seconds / 60 % 60);
    if days > 0 {
        format!("{days} 天 {hours} 小時")
    } else if hours > 0 {
        format!("{hours} 小時 {minutes} 分")
    } else {
        format!("{minutes} 分")
    }
}

/// Ink, or yellow and red where a value needs attention.
fn level_color(value: f64, ink: Rgb) -> Rgb {
    if value >= ALERT {
        RED
    } else if value >= WARN {
        YELLOW
    } else {
        ink
    }
}

fn lerp(from: f64, to: f64, progress: f64) -> f64 {
    from + (to - from) * progress
}

/// The colour of a reading eased from how full it was `before` to how full it is `now`:
/// ink, turning to yellow and to red past the thresholds over the same time.
fn level_mix((before, now): (f64, f64), progress: f64, ink: Rgb) -> Rgb {
    let (from, to) = (level_color(before, ink), level_color(now, ink));
    (lerp(from.0, to.0, progress), lerp(from.1, to.1, progress), lerp(from.2, to.2, progress))
}

/// A rail at `y` across `width`: its name, what it reads, its parts filling the track, the
/// second at half strength, and what each part is or a line of it under them.
fn draw_rail(cr: &Context, colors: &Colors, rail: &Rail, (x, y, width): (f64, f64, f64), progress: f64) {
    let label = font("", 10.0);
    let strong = font("Medium", 10.0);
    let small = font("", 9.0);
    let color = level_mix(rail.level, progress, colors.ink);
    let center = y + 10.0;
    let (before, figure, after) = &rail.value;
    let mut right = x + width;
    for (text, font, color) in [(after, &label, colors.ink_3), (figure, &strong, color), (before, &label, colors.ink_3)] {
        show_right(cr, text, font, (right, center), color);
        right -= f64::from(text_size(text, font).0);
    }
    show_line(cr, &rail.name, &label, (x, center, right - x - 8.0), colors.ink);

    let track = y + 20.0;
    text::rounded_rectangle(cr, x, track, width, RAIL, RAIL / 2.0);
    cr.set_source_rgba(colors.ink.0, colors.ink.1, colors.ink.2, 0.12);
    let _ = cr.fill();
    let (mut at, mut room) = (x, 1.0);
    for (index, part) in rail.parts.iter().enumerate() {
        let part = part.clamp(0.0, room);
        room -= part;
        // Parts side by side are kept apart, so that two are told apart in so thin a rail.
        let gap = if rail.parts.get(index + 1).is_some_and(|next| *next > 0.0) { RAIL_GAP } else { 0.0 };
        let length = part * width - gap;
        if length >= 1.0 {
            text::rounded_rectangle(cr, at, track, length, RAIL, (RAIL / 2.0).min(length / 2.0));
            cr.set_source_rgba(color.0, color.1, color.2, if index == 0 { 1.0 } else { 0.5 });
            let _ = cr.fill();
        }
        at += part * width;
    }

    let mut below = y + f64::from(RAIL_ROW) + 4.0;
    if !rail.legend.is_empty() {
        let mut at = x;
        for (index, name) in rail.legend.iter().enumerate() {
            cr.new_sub_path();
            cr.arc(at + 3.0, below, 3.0, 0.0, std::f64::consts::TAU);
            cr.set_source_rgba(color.0, color.1, color.2, if index == 0 { 1.0 } else { 0.5 });
            let _ = cr.fill();
            show_text(cr, name, &small, at + 10.0, below, colors.ink_3);
            at += 10.0 + f64::from(text_size(name, &small).0) + 12.0;
        }
        below += f64::from(NOTE_ROW);
    }
    if let Some(note) = &rail.note {
        show_line(cr, note, &small, (x, below, width), colors.ink_3);
    }
}

// Drawing, shared by the bar and the panels.

/// A line of `values` from 0 to 1, oldest first, across `capacity` places of `area`, the
/// newest `slide` of the way in from the right, over a fill that fades down from it.
fn draw_line(cr: &Context, (x, y, w, h): (f64, f64, f64, f64), values: &[f64], capacity: usize, slide: f64, color: Rgb, width: f64, fill: bool) {
    if values.len() < 2 {
        return;
    }
    let step = w / (capacity.max(2) - 1) as f64;
    let last = values.len() - 1;
    let point = |index: usize, value: f64| {
        (
            x + w - (last - index) as f64 * step + (1.0 - slide) * step,
            y + h - value.clamp(0.0, 1.0) * (h - width) - width / 2.0,
        )
    };
    cr.save().ok();
    cr.rectangle(x, y, w, h);
    cr.clip();
    let first = values.len().saturating_sub(capacity + 1);
    let trace = |cr: &Context| {
        for (index, value) in values.iter().enumerate().skip(first) {
            let (px, py) = point(index, *value);
            if index == first {
                cr.move_to(px, py);
            } else {
                cr.line_to(px, py);
            }
        }
    };
    if fill {
        trace(cr);
        cr.line_to(point(last, 0.0).0, y + h);
        cr.line_to(point(first, 0.0).0, y + h);
        cr.close_path();
        let gradient = LinearGradient::new(0.0, y, 0.0, y + h);
        gradient.add_color_stop_rgba(0.0, color.0, color.1, color.2, 0.3);
        gradient.add_color_stop_rgba(1.0, color.0, color.1, color.2, 0.02);
        let _ = cr.set_source(&gradient);
        let _ = cr.fill();
    }
    trace(cr);
    cr.set_source_rgb(color.0, color.1, color.2);
    cr.set_line_width(width);
    cr.set_line_join(cairo::LineJoin::Round);
    let _ = cr.stroke();
    cr.restore().ok();
}

/// Bars from 0 to 1 side by side across `area`, each on a track, and with `alert` yellow or red
/// when high.
fn draw_columns(cr: &Context, (x, y, w, h): (f64, f64, f64, f64), values: &[f64], gap: f64, ink: Rgb, alert: bool) {
    if values.is_empty() {
        return;
    }
    let count = values.len() as f64;
    let width = ((w - gap * (count - 1.0)) / count).max(1.0);
    let radius = (width / 2.0).min(2.0);
    for (index, value) in values.iter().enumerate() {
        let left = x + index as f64 * (width + gap);
        text::rounded_rectangle(cr, left, y, width, h, radius);
        cr.set_source_rgba(ink.0, ink.1, ink.2, 0.15);
        let _ = cr.fill();
        let filled = (value.clamp(0.0, 1.0) * h).max(if *value > 0.0 { 1.0 } else { 0.0 });
        if filled > 0.0 {
            text::rounded_rectangle(cr, left, y + h - filled, width, filled, radius.min(filled / 2.0));
            let (r, g, b) = if alert { level_color(*value, ink) } else { ink };
            cr.set_source_rgb(r, g, b);
            let _ = cr.fill();
        }
    }
}

/// So many cores that their bars would crowd the bar are shown as pairs, each the two's mean.
fn grouped_cores(cores: &[f64], most: usize) -> Vec<f64> {
    let size = cores.len().div_ceil(most.max(1)).max(1);
    cores.chunks(size).map(|chunk| chunk.iter().sum::<f64>() / chunk.len() as f64).collect()
}

/// Speeds as fractions of the most of them, or of `LEAST_SPEED`, the slower drawn taller
/// as `scale` asks.
fn scaled(pairs: &[(f64, f64)], scale: StatsScale) -> (Vec<f64>, Vec<f64>) {
    let most = pairs.iter().fold(LEAST_SPEED, |most, (a, b)| most.max(*a).max(*b));
    let shown = |speed: f64| match scale {
        StatsScale::Linear => speed / most,
        StatsScale::Square => (speed / most).sqrt(),
        StatsScale::Cube => (speed / most).cbrt(),
        StatsScale::Log => speed.ln_1p() / most.ln_1p(),
    };
    (pairs.iter().map(|(a, _)| shown(*a)).collect(), pairs.iter().map(|(_, b)| shown(*b)).collect())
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

/// Where the parts of a panel are, and what it says, measured before it is drawn.
struct Content {
    value: String,
    /// How full the value was before and is now, which colours it past the thresholds.
    value_level: Option<(f64, f64)>,
    second: Option<String>,
    meta: String,
    /// The line or the two lines of its history, and what their top stands for.
    chart: (Vec<f64>, Option<Vec<f64>>),
    limit: String,
    /// The readings that have a most they may be, under the line.
    rails: Vec<Rail>,
    blocks: Vec<Block>,
    /// Each disk's well, under the blocks.
    cards: Vec<Card>,
    /// Each core's use, and what is said of them all: how many, and the clocks they run between.
    cores: Option<(Vec<f64>, String)>,
    processes: Option<(&'static str, Vec<ProcessRow>)>,
    /// The fans, where one can be set, by their place among the sample's: each one's name,
    /// its speed, whether it is set by hand (none where it cannot be set), and how fast it is
    /// driven.
    fans: Vec<(usize, String, String, Option<bool>, f64, f64)>,
}

/// One of the busiest: its name, how much it uses, its share of the row's length, and its
/// application's icon where it is one.
struct ProcessRow {
    name: String,
    amount: String,
    share: f64,
    icon: Option<ImageSurface>,
}

/// A reading measured against the most it may be, as a rail filled by one part or two.
#[derive(Default)]
struct Rail {
    name: String,
    /// What it reads: words before, its figure, and words after, as "50" and " / 190 W".
    value: (String, String, String),
    /// Each part's share of the rail, eased from the reading before; how full it was before
    /// and is now, which colours it past the thresholds.
    parts: Vec<f64>,
    level: (f64, f64),
    /// What each part is, under it, or a line said of it.
    legend: Vec<String>,
    note: Option<String>,
}

impl Rail {
    fn new(name: &str, value: (String, String, String)) -> Self {
        Self { name: name.to_string(), value, ..Default::default() }
    }

    fn filled(self, part: f64, level: (f64, f64)) -> Self {
        Self { parts: vec![part], level, ..self }
    }

    fn height(&self) -> i32 {
        RAIL_ROW + NOTE_ROW * (i32::from(!self.legend.is_empty()) + i32::from(self.note.is_some()))
    }
}

/// A disk's well: its icon and model, what it says of it on the right (the words, and the
/// figure coloured past the thresholds by `level`), and a rail for each filesystem on it.
struct Card {
    icon: &'static str,
    name: String,
    state: (String, String),
    level: f64,
    rails: Vec<Rail>,
    /// What else is known of the disk, a row of cells under its rails.
    facts: Vec<(String, String)>,
}

impl Card {
    /// As tall as its rails, with as much room under the last one's track as over its name;
    /// or as its rails and its row of cells, which ends as a block's does.
    fn height(&self) -> i32 {
        if !self.facts.is_empty() {
            return TITLE_ROW + RAIL_ROW * self.rails.len() as i32 + FACT_ROW + 6;
        }
        if self.rails.is_empty() {
            return TITLE_ROW + 10;
        }
        // Each rail's track ends this far under its top.
        let track_end = 20 + RAIL as i32;
        TITLE_ROW + RAIL_ROW * (self.rails.len() as i32 - 1) + track_end + PADDING
    }
}

/// A well of rails and of the readings without a most, in cells.
struct Block {
    title: Option<(String, String)>,
    rails: Vec<Rail>,
    facts: Vec<(String, String)>,
}

impl Block {
    fn facts<N: Into<String>>(title: Option<(&str, &str)>, facts: Vec<(N, String)>) -> Self {
        let title = title.map(|(left, right)| (left.to_string(), right.to_string()));
        Self { title, rails: Vec::new(), facts: facts.into_iter().map(|(name, value)| (name.into(), value)).collect() }
    }

    fn is_empty(&self) -> bool {
        self.rails.is_empty() && self.facts.is_empty()
    }

    /// How many cells a row of its facts holds: three, or two where a value would not fit.
    fn columns(&self, width: f64, value_font: &pango::FontDescription) -> usize {
        let fits = |columns: f64| self.facts.iter().all(|(_, value)| f64::from(text_size(value, value_font).0) <= width / columns - 8.0);
        if fits(3.0) {
            3
        } else {
            2
        }
    }

    fn height(&self, width: f64, value_font: &pango::FontDescription) -> i32 {
        let rows = self.facts.len().div_ceil(self.columns(width, value_font)) as i32;
        let top = if self.title.is_some() { TITLE_ROW } else { 6 };
        top + self.rails.iter().map(Rail::height).sum::<i32>() + FACT_ROW * rows + 6
    }
}

impl Stats {
    /// Whether a fan's slider is being dragged.
    pub(crate) fn dragging(&self) -> bool {
        self.fan_drag.is_some()
    }

    /// What to tell of the newest reading: each title and body past its threshold, and of the
    /// network what changed, `address` being the local one.
    fn alerts(&mut self, config: &Config, address: Option<&str>) -> Vec<(String, String)> {
        let Some(sample) = self.sample.clone() else {
            return Vec::new();
        };
        let mut told = Vec::new();
        let (cpu, ram) = (sample.cpu.as_ref(), sample.ram.as_ref());
        // Each one's name, its module, its value from 0 to 1, its limit in percent, and
        // whether it is passed going down.
        let percents = [
            ("CPU 使用率", Module::Cpu, cpu.map(|cpu| cpu.usage), config.stats_cpu_alert, false),
            ("CPU 系統使用率", Module::Cpu, cpu.map(|cpu| cpu.system), config.stats_cpu_alert_system, false),
            ("CPU 使用者使用率", Module::Cpu, cpu.map(|cpu| cpu.user), config.stats_cpu_alert_user, false),
            ("GPU 使用率", Module::Gpu, sample.fraction(Module::Gpu), config.stats_gpu_alert, false),
            ("記憶體使用量", Module::Ram, sample.fraction(Module::Ram), config.stats_ram_alert, false),
            ("可用記憶體", Module::Ram, sample.fraction(Module::Ram).map(|used| 1.0 - used), config.stats_ram_alert_free, true),
            ("置換空間", Module::Ram, ram.filter(|ram| ram.swap.1 > 0.0).map(|ram| ram.swap.0 / ram.swap.1), config.stats_ram_alert_swap, false),
            ("記憶體壓力", Module::Ram, ram.and_then(|ram| ram.pressure), config.stats_ram_alert_pressure, false),
            ("磁碟使用量", Module::Disk, sample.fraction(Module::Disk), config.stats_disk_alert, false),
        ];
        for (name, module, value, limit, below) in percents {
            let limit = f64::from(limit) / 100.0;
            let value = value.filter(|_| module.enabled(config) && limit > 0.0);
            let passed = value.map(|value| if below { value <= limit } else { value >= limit });
            if let Some(value) = value.filter(|_| self.alerts.check(name, passed)) {
                told.push((format!("{name} {}", percent(value)), format!("{} {}", if below { "低於" } else { "超過" }, percent(limit))));
            }
        }
        for (name, limit) in config.stats_sensors_alerts.iter().filter(|_| Module::Sensors.enabled(config)) {
            let reading = sample.reading(name).filter(|_| *limit > 0);
            let limit = f64::from(*limit);
            let passed = reading.as_ref().map(|(_, reading)| reading.value >= limit);
            if let Some((called, reading)) = reading.filter(|_| self.alerts.check(name, passed)) {
                let text = |value| reading.text(value, config.stats_fahrenheit, true);
                let what = if reading.unit == Unit::Celsius { format!("{called} 溫度") } else { called };
                told.push((format!("{what} {}", text(reading.value)), format!("超過 {}", text(limit))));
            }
        }
        if !Module::Network.enabled(config) {
            self.network_seen = None;
            return told;
        }
        let interface = sample.network.as_ref().map(|net| net.interface.clone());
        let now = (interface, address.map(str::to_string), sample.public_ip.as_ref().map(|(public, _)| public.clone()));
        // Told only of a change from what was seen before.
        let Some((was, was_address, was_public)) = self.network_seen.replace(now.clone()) else {
            return told;
        };
        let (interface, address, public) = now;
        match (&was, &interface) {
            (Some(was), None) if config.stats_network_alert_connection => told.push(("網路已中斷".into(), was.clone())),
            (None, Some(now)) if config.stats_network_alert_connection => told.push(("網路已連線".into(), now.clone())),
            (Some(was), Some(now)) if was != now && config.stats_network_alert_interface => {
                told.push(("網路介面已變更".into(), format!("{was} → {now}")));
            }
            _ => {}
        }
        let changed = |was: Option<String>, now: Option<String>| now.filter(|now| was.is_some_and(|was| was != *now));
        if let Some(address) = changed(was_address, address).filter(|_| config.stats_network_alert_address) {
            told.push(("本機 IP 已變更".into(), address));
        }
        if let Some(public) = changed(was_public, public).filter(|_| config.stats_network_alert_public_ip) {
            told.push(("公用 IP 已變更".into(), public));
        }
        told
    }

    /// How wide all the shown readings are as one item.
    pub(crate) fn combined_width(&self, config: &Config) -> i32 {
        if let Some(text) = self.text(config) {
            return text_size(&text, &font("Medium", 10.0)).0;
        }
        let modules = self.shown(config);
        let gaps = COMBINED_GAP * (modules.len() as i32 - 1).max(0);
        modules.iter().map(|module| self.item_width(*module, config)).sum::<i32>() + gaps
    }

    /// Draws all the shown readings side by side in `area`, as one item.
    pub(crate) fn draw_combined(&self, cr: &Context, area: Rectangle<i32, Logical>, ink: Rgb, config: &Config) {
        let mut x = area.loc.x + (area.size.w - self.combined_width(config)) / 2;
        if let Some(text) = self.text(config) {
            show_text(cr, &text, &font("Medium", 10.0), f64::from(x), f64::from(MENU_BAR_HEIGHT) / 2.0, ink);
            return;
        }
        for module in self.shown(config) {
            let width = self.item_width(module, config);
            self.draw_item(cr, module, rect(x, area.loc.y, width, area.size.h), ink, config);
            x += width + COMBINED_GAP;
        }
    }

    /// How far the fan's slider is shown, from 0 to 1, as it grows open or closed.
    fn fan_reveal(&self, index: usize, manual: bool) -> f64 {
        match self.fan_reveal.get(&index) {
            Some((shown, at)) if self.animations => {
                let progress = ease_out(at.elapsed().as_secs_f64() / OPEN_TIME);
                if *shown { progress } else { 1.0 - progress }
            }
            _ => f64::from(u8::from(manual)),
        }
    }

    /// The fans' sliders' showing, in thousandths, which the panel is drawn again for.
    fn fan_reveals(&self) -> u32 {
        self.fan_reveal.keys().map(|index| {
            let manual = self.fan_reveal[index].0;
            (self.fan_reveal(*index, manual) * 1000.0) as u32
        }).sum()
    }

    /// The settings' text with the newest readings in it, or None without one.
    fn text(&self, config: &Config) -> Option<String> {
        let sample = self.sample.as_ref().filter(|_| !config.stats_text.is_empty())?;
        Some(fill_text(&config.stats_text, sample, config.stats_fahrenheit))
    }

    /// The parts of the module's use, eased in as `fraction` is: those the pie shows.
    fn parts(&self, module: Module, progress: f64) -> Vec<f64> {
        let parts = |sample: &Sample| -> Option<Vec<f64>> {
            match module {
                Module::Cpu => sample.cpu.as_ref().map(|cpu| vec![cpu.system, cpu.user]),
                Module::Ram => sample.ram.as_ref().filter(|ram| ram.total > 0.0).map(|ram| vec![ram.used / ram.total, ram.cached / ram.total]),
                _ => sample.fraction(module).map(|value| vec![value]),
            }
        };
        let now = self.sample.as_ref().and_then(parts).unwrap_or_default();
        match self.previous.as_ref().and_then(parts).filter(|before| before.len() == now.len()) {
            Some(before) => before.iter().zip(&now).map(|(from, to)| lerp(*from, *to, progress)).collect(),
            None => now,
        }
    }

    /// How far the newest reading has come in, from 0 to 1.
    fn progress(&self, animations: bool) -> f64 {
        match self.arrived {
            Some(arrived) if animations => ease_out(arrived.elapsed().as_secs_f64() / SETTLE),
            _ => 1.0,
        }
    }

    /// Whether a new reading is still sliding in, and how far, in thousandths.
    pub(crate) fn settling(&self, animations: bool) -> u32 {
        (self.progress(animations) * 1000.0).round() as u32
    }

    /// The modules the bar shows, left to right as their readings have them.
    pub(crate) fn shown(&self, config: &Config) -> Vec<Module> {
        let Some(sample) = &self.sample else {
            return Vec::new();
        };
        Module::ALL
            .into_iter()
            .filter(|module| module.enabled(config) && !module.widgets(config).is_empty() && sample.has(*module))
            .collect()
    }

    fn fraction(&self, module: Module, progress: f64) -> f64 {
        let now = self.sample.as_ref().and_then(|sample| sample.fraction(module)).unwrap_or(0.0);
        let before = self.previous.as_ref().and_then(|sample| sample.fraction(module)).unwrap_or(now);
        lerp(before, now, progress)
    }

    fn cores(&self, progress: f64) -> Vec<f64> {
        let now = self.sample.as_ref().and_then(|sample| sample.cpu.as_ref()).map(|cpu| cpu.cores.clone()).unwrap_or_default();
        let before = self.previous.as_ref().and_then(|sample| sample.cpu.as_ref()).map(|cpu| cpu.cores.clone());
        match before.filter(|before| before.len() == now.len()) {
            Some(before) => before.iter().zip(&now).map(|(from, to)| lerp(*from, *to, progress)).collect(),
            None => now,
        }
    }

    fn history(&self, module: Module) -> Vec<(f64, f64)> {
        self.history.get(&module).map(|history| history.iter().copied().collect()).unwrap_or_default()
    }

    fn take(&mut self, sample: Sample) {
        for module in Module::ALL {
            let point = match module {
                Module::Network | Module::Disk => sample.speeds(module),
                _ => sample.fraction(module).map(|value| (value, 0.0)),
            };
            let history = self.history.entry(module).or_default();
            match point {
                // A module this reading did not read keeps the line it had.
                Some(_) if sample.fresh & module.bit() == 0 => {}
                Some(point) => {
                    history.push_back(point);
                    while history.len() > HISTORY + 1 {
                        history.pop_front();
                    }
                }
                None => history.clear(),
            }
        }
        self.previous = self.sample.replace(sample);
        self.arrived = Some(Instant::now());
        self.count += 1;
    }

    /// How far the module's line has slid to its newest reading: all the way for one the
    /// newest reading did not read.
    fn slide(&self, module: Module, progress: f64) -> f64 {
        if self.sample.as_ref().is_some_and(|sample| sample.fresh & module.bit() != 0) { progress } else { 1.0 }
    }

    /// The module's name in the bar: the sensors' that of the reading they show.
    fn bar_label(&self, module: Module) -> &'static str {
        match self.sample.as_ref().filter(|_| module == Module::Sensors).and_then(Sample::bar_reading) {
            Some((_, reading)) => reading.label(),
            None => module.label(),
        }
    }

    /// The sensors' readings `stats_sensors_shown` names that there are, or, where there is
    /// none of them, the one the bar falls back on.
    fn sensor_readings(&self, config: &Config) -> Vec<Reading> {
        let Some(sample) = &self.sample else {
            return Vec::new();
        };
        let named: Vec<Reading> = config.stats_sensors_shown.iter().filter_map(|name| Some(sample.reading(name)?.1)).collect();
        if named.is_empty() { sample.bar_reading().map(|(_, reading)| reading).into_iter().collect() } else { named }
    }

    /// The two speeds, the network's under its threshold as none, and in the order asked.
    fn speeds_shown(&self, module: Module, widget: &StatsWidget, config: &Config, progress: f64) -> (f64, f64) {
        let now = self.sample.as_ref().and_then(|sample| sample.speeds(module)).unwrap_or_default();
        let before = self.previous.as_ref().and_then(|sample| sample.speeds(module)).unwrap_or(now);
        let least = if module == Module::Network { f64::from(config.stats_network_threshold) * 1024.0 } else { 0.0 };
        let shown = |from: f64, to: f64| Some(lerp(from, to, progress)).filter(|speed| *speed >= least).unwrap_or(0.0);
        let (down, up) = (shown(before.0, now.0), shown(before.1, now.1));
        if widget.reverse { (up, down) } else { (down, up) }
    }

    /// How wide the module is in the bar: its widgets side by side.
    pub(crate) fn item_width(&self, module: Module, config: &Config) -> i32 {
        let widths: Vec<i32> = module.widgets(config).iter().map(|widget| self.widget_width(module, widget, config)).collect();
        widths.iter().sum::<i32>() + WIDGET_GAP * (widths.len() as i32 - 1).max(0)
    }

    fn widget_width(&self, module: Module, widget: &StatsWidget, config: &Config) -> i32 {
        let standing = if widget.label { f64::from(text_size("W", &standing_font()).0) + BAR_LABEL_GAP } else { 0.0 };
        let small = font("Medium", 8.0);
        let width = |text: &str, font: &pango::FontDescription| f64::from(text_size(text, font).0);
        let speed = if config.stats_network_bits && module == Module::Network { "999 Kb/s" } else { "999 KB/s" };
        let symbol = match widget.symbols {
            StatsSymbols::Arrows => width("↓ ", &small),
            StatsSymbols::Letters => width("O ", &small),
            StatsSymbols::Dots => STATE_DOT * 2.0 + 3.0,
            StatsSymbols::None => 0.0,
        };
        let shown = match widget.kind {
            StatsWidgetKind::Label => width(self.bar_label(module), &font("Bold", 8.0)),
            StatsWidgetKind::Mini => {
                let widest = match module {
                    Module::Sensors => self.sensor_readings(config).first().map_or("100°", |reading| reading.widest()),
                    Module::Network => speed,
                    _ => "100%",
                };
                let value = width(widest, &font("Medium", if widget.label { 9.0 } else { 10.0 }));
                if widget.label { value.max(width(self.bar_label(module), &label_font())) } else { value }
            }
            StatsWidgetKind::LineChart | StatsWidgetKind::NetworkChart => standing + BAR_CHART.0,
            StatsWidgetKind::BarChart if module == Module::Network => standing + 13.0,
            StatsWidgetKind::Cores if module == Module::Cpu => {
                let count = grouped_cores(&self.cores(1.0), MOST_BARS).len() as f64;
                standing + count * 3.0 + (count - 1.0).max(0.0)
            }
            StatsWidgetKind::BarChart | StatsWidgetKind::Cores => standing + 6.0,
            StatsWidgetKind::PieChart | StatsWidgetKind::Ring => standing + RING,
            StatsWidgetKind::Tachometer => standing + GAUGE.0,
            StatsWidgetKind::Memory => width("99.9 GB", &small),
            StatsWidgetKind::Speed => match widget.rows {
                StatsRows::Two => symbol + width(speed, &small),
                StatsRows::One => (symbol + width(speed, &font("Medium", 9.0))) * 2.0 + 6.0,
            },
            StatsWidgetKind::Sensors => {
                let readings = self.sensor_readings(config);
                match widget.rows {
                    // Two to a column.
                    StatsRows::Two => readings
                        .chunks(2)
                        .map(|column| column.iter().map(|reading| width(reading.widest(), &small)).fold(0.0, f64::max))
                        .sum::<f64>()
                        + 6.0 * (readings.len().div_ceil(2) as f64 - 1.0).max(0.0),
                    StatsRows::One => {
                        readings.iter().map(|reading| width(reading.widest(), &font("Medium", 10.0))).sum::<f64>()
                            + 6.0 * (readings.len() as f64 - 1.0).max(0.0)
                    }
                }
            }
            StatsWidgetKind::Text => match &self.sample {
                Some(sample) => width(&fill_text(&widget.text, sample, config.stats_fahrenheit), &font("Medium", 10.0)),
                None => 0.0,
            },
            StatsWidgetKind::State => STATE_DOT * 2.0,
            StatsWidgetKind::Icon => f64::from(BAR_ICON),
        };
        shown.ceil() as i32
    }

    /// Draws the module in the bar, in `area`, its text in `ink`.
    pub(crate) fn draw_item(&self, cr: &Context, module: Module, area: Rectangle<i32, Logical>, ink: Rgb, config: &Config) {
        let mut x = area.loc.x + (area.size.w - self.item_width(module, config)) / 2;
        for widget in module.widgets(config) {
            let width = self.widget_width(module, widget, config);
            self.draw_widget(cr, module, widget, (f64::from(x), f64::from(width)), ink, config);
            x += width + WIDGET_GAP;
        }
    }

    fn draw_widget(&self, cr: &Context, module: Module, widget: &StatsWidget, (x, width): (f64, f64), ink: Rgb, config: &Config) {
        let Some(sample) = &self.sample else {
            return;
        };
        let progress = self.progress(config.animations);
        let slide = self.slide(module, progress);
        let center = f64::from(MENU_BAR_HEIGHT) / 2.0;
        let fraction = self.fraction(module, progress);
        let colored = |value: f64| if widget.color == StatsColor::Alert { level_color(value, ink) } else { ink };
        let small = font("Medium", 8.0);
        let bits = config.stats_network_bits && module == Module::Network;
        let rate = |bytes: f64| if bits { bits_text(bytes) } else { speed_text(bytes) };
        let reading_text = |reading: &Reading| reading.text(reading.value, config.stats_fahrenheit, false);
        // A reading's color: by how near its limit it is, where it has one.
        let reading_color = |reading: &Reading| reading.fraction().map_or(ink, colored);
        match widget.kind {
            StatsWidgetKind::Label => {
                show_text(cr, self.bar_label(module), &font("Bold", 8.0), x, center, ink);
                return;
            }
            StatsWidgetKind::Mini => {
                let first = self.sensor_readings(config).first().copied();
                let (value, color) = match module {
                    Module::Sensors => (first.as_ref().map(reading_text).unwrap_or_default(), first.as_ref().map_or(ink, reading_color)),
                    Module::Network => (rate(self.speeds_shown(module, widget, config, progress).0), ink),
                    _ => (percent(fraction), colored(fraction)),
                };
                if widget.label {
                    show_text(cr, self.bar_label(module), &label_font(), x, center - 6.0, ink);
                    show_text(cr, &value, &font("Medium", 9.0), x, center + 4.5, color);
                } else {
                    show_text(cr, &value, &font("Medium", 10.0), x, center, color);
                }
                return;
            }
            StatsWidgetKind::Memory => {
                let used_total = match module {
                    Module::Ram => sample.ram.as_ref().map(|ram| (ram.used, ram.total)),
                    Module::Disk => sample.disk.as_ref().map(|disk| (disk.total - disk.free, disk.total)),
                    _ => None,
                };
                if let Some((used, total)) = used_total {
                    let shown = if widget.reverse { total - used } else { used };
                    show_text(cr, &size_text(shown), &small, x, center - 5.5, colored(fraction));
                    show_text(cr, &size_text(total), &small, x, center + 5.5, ink);
                }
                return;
            }
            StatsWidgetKind::Speed => {
                let (down, up) = self.speeds_shown(module, widget, config, progress);
                let (first, second) = if widget.reverse { ("↑", "↓") } else { ("↓", "↑") };
                let (first_letter, second_letter) = if widget.reverse { ("O", "I") } else { ("I", "O") };
                let symbol_width = |font: &pango::FontDescription| match widget.symbols {
                    StatsSymbols::Arrows => f64::from(text_size("↓ ", font).0),
                    StatsSymbols::Letters => f64::from(text_size("O ", font).0),
                    StatsSymbols::Dots => STATE_DOT * 2.0 + 3.0,
                    StatsSymbols::None => 0.0,
                };
                // A dot is full while it moves.
                let symbol = |(left, y): (f64, f64), font: &pango::FontDescription, (arrow, letter): (&str, &str), speed: f64| match widget.symbols {
                    StatsSymbols::Arrows => show_text(cr, arrow, font, left, y, ink),
                    StatsSymbols::Letters => show_text(cr, letter, font, left, y, ink),
                    StatsSymbols::Dots => {
                        cr.arc(left + STATE_DOT, y, STATE_DOT - 0.5, 0.0, std::f64::consts::TAU);
                        cr.set_source_rgba(ink.0, ink.1, ink.2, if speed > 0.0 { 1.0 } else { 0.3 });
                        let _ = cr.fill();
                    }
                    StatsSymbols::None => {}
                };
                match widget.rows {
                    StatsRows::Two => {
                        let offset = symbol_width(&small);
                        // The upload over the download, as Stats has them.
                        for ((arrow, letter, speed), y) in [(second, second_letter, up), (first, first_letter, down)].into_iter().zip([center - 5.5, center + 5.5]) {
                            symbol((x, y), &small, (arrow, letter), speed);
                            show_text(cr, &rate(speed), &small, x + offset, y, ink);
                        }
                    }
                    StatsRows::One => {
                        let one = font("Medium", 9.0);
                        let offset = symbol_width(&one);
                        let half = (width - 6.0) / 2.0;
                        for ((arrow, letter, speed), left) in [(first, first_letter, down), (second, second_letter, up)].into_iter().zip([x, x + half + 6.0]) {
                            symbol((left, center), &one, (arrow, letter), speed);
                            show_text(cr, &rate(speed), &one, left + offset, center, ink);
                        }
                    }
                }
                return;
            }
            StatsWidgetKind::Sensors => {
                let readings = self.sensor_readings(config);
                let mut left = x;
                match widget.rows {
                    StatsRows::Two => {
                        for column in readings.chunks(2) {
                            let rows: &[f64] = if column.len() == 2 { &[center - 5.5, center + 5.5] } else { &[center] };
                            for (reading, y) in column.iter().zip(rows) {
                                show_text(cr, &reading_text(reading), &small, left, *y, reading_color(reading));
                            }
                            left += column.iter().map(|reading| f64::from(text_size(reading.widest(), &small).0)).fold(0.0, f64::max) + 6.0;
                        }
                    }
                    StatsRows::One => {
                        let one = font("Medium", 10.0);
                        for reading in &readings {
                            show_text(cr, &reading_text(reading), &one, left, center, reading_color(reading));
                            left += f64::from(text_size(reading.widest(), &one).0) + 6.0;
                        }
                    }
                }
                return;
            }
            StatsWidgetKind::Text => {
                show_text(cr, &fill_text(&widget.text, sample, config.stats_fahrenheit), &font("Medium", 10.0), x, center, ink);
                return;
            }
            StatsWidgetKind::State => {
                // The memory's pressure; the network, connected.
                let color = match module {
                    Module::Ram => match sample.ram.as_ref().and_then(|ram| ram.pressure).unwrap_or(0.0) {
                        pressure if pressure >= 0.3 => RED,
                        pressure if pressure >= 0.1 => YELLOW,
                        _ => ink,
                    },
                    Module::Network => ink,
                    _ => colored(fraction),
                };
                cr.arc(x + STATE_DOT, center, STATE_DOT, 0.0, std::f64::consts::TAU);
                cr.set_source_rgb(color.0, color.1, color.2);
                let _ = cr.fill();
                return;
            }
            StatsWidgetKind::Icon => {
                if let Some(icon) = text::named_icon(module.icon(), "", BAR_ICON, ink) {
                    let _ = cr.set_source_surface(&icon, x, center - f64::from(BAR_ICON) / 2.0);
                    let _ = cr.paint();
                }
                return;
            }
            _ => {}
        }
        // The charts, with the name stood on end before them.
        let mut left = x;
        if widget.label {
            let label = standing_font();
            let letters: Vec<String> = self.bar_label(module).chars().map(String::from).collect();
            let top = center - STANDING_LINE * (letters.len() as f64 - 1.0) / 2.0;
            let column = f64::from(text_size("W", &label).0);
            for (index, letter) in letters.iter().enumerate() {
                let letter_width = f64::from(text_size(letter, &label).0);
                show_text(cr, letter, &label, x + (column - letter_width) / 2.0, top + STANDING_LINE * index as f64, ink);
            }
            left += column + BAR_LABEL_GAP;
        }
        let (w, h) = (x + width - left, BAR_CHART.1);
        let top = center - h / 2.0;
        let arc = |cr: &Context, (cx, cy, radius): (f64, f64, f64), (from, to): (f64, f64), color: Rgb, alpha: f64| {
            cr.new_sub_path();
            cr.arc(cx, cy, radius, from, to);
            cr.set_source_rgba(color.0, color.1, color.2, alpha);
            cr.set_line_width(ARC_WIDTH);
            cr.set_line_cap(cairo::LineCap::Round);
            let _ = cr.stroke();
        };
        // What a chart is drawn on.
        let backing = |cr: &Context| match widget.frame {
            StatsFrame::None => {}
            StatsFrame::Box => {
                text::rounded_rectangle(cr, left, top, w, h, 3.0);
                cr.set_source_rgba(ink.0, ink.1, ink.2, 0.12);
                let _ = cr.fill();
            }
            StatsFrame::Frame => {
                text::rounded_rectangle(cr, left + 0.5, top + 0.5, w - 1.0, h - 1.0, 3.0);
                cr.set_source_rgba(ink.0, ink.1, ink.2, 0.35);
                cr.set_line_width(1.0);
                let _ = cr.stroke();
            }
        };
        use std::f64::consts::{FRAC_PI_2, PI, TAU};
        let dual = matches!(module, Module::Network | Module::Disk);
        match widget.kind {
            StatsWidgetKind::PieChart => {
                // A thick ring, its parts one after another from the top, the first colored by
                // the whole's level and the rest fainter.
                let thickness = RING * 0.3;
                let (cx, radius) = (left + RING / 2.0, (RING - thickness) / 2.0);
                cr.set_line_width(thickness);
                cr.set_line_cap(cairo::LineCap::Butt);
                cr.new_sub_path();
                cr.arc(cx, center, radius, 0.0, TAU);
                cr.set_source_rgba(ink.0, ink.1, ink.2, 0.15);
                let _ = cr.stroke();
                let mut angle = -FRAC_PI_2;
                for (index, part) in self.parts(module, progress).into_iter().enumerate() {
                    let sweep = TAU * part.clamp(0.0, 1.0 - (angle + FRAC_PI_2) / TAU);
                    if sweep <= 0.0 {
                        continue;
                    }
                    let (color, alpha) = if index == 0 { (colored(fraction), 1.0) } else { (ink, 0.55) };
                    cr.new_sub_path();
                    cr.arc(cx, center, radius, angle, angle + sweep);
                    cr.set_source_rgba(color.0, color.1, color.2, alpha);
                    let _ = cr.stroke();
                    angle += sweep;
                }
            }
            StatsWidgetKind::Ring => {
                let circle = (left + RING / 2.0, center, (RING - ARC_WIDTH) / 2.0);
                arc(cr, circle, (0.0, TAU), ink, 0.15);
                if fraction > 0.0 {
                    arc(cr, circle, (-FRAC_PI_2, -FRAC_PI_2 + TAU * fraction), colored(fraction), 1.0);
                }
            }
            StatsWidgetKind::Tachometer => {
                let radius = GAUGE.0 / 2.0 - ARC_WIDTH / 2.0;
                let (cx, cy) = (left + GAUGE.0 / 2.0, center + GAUGE.1 / 2.0 - ARC_WIDTH / 2.0);
                arc(cr, (cx, cy, radius), (PI, TAU), ink, 0.15);
                if fraction > 0.0 {
                    arc(cr, (cx, cy, radius), (PI, PI + PI * fraction), colored(fraction), 1.0);
                }
                // The needle points at the value.
                let angle = PI + PI * fraction;
                cr.move_to(cx, cy);
                cr.line_to(cx + angle.cos() * (radius - 3.0), cy + angle.sin() * (radius - 3.0));
                cr.set_source_rgb(ink.0, ink.1, ink.2);
                cr.set_line_width(1.5);
                let _ = cr.stroke();
                cr.arc(cx, cy, 1.75, 0.0, TAU);
                let _ = cr.fill();
            }
            StatsWidgetKind::LineChart | StatsWidgetKind::NetworkChart => {
                backing(cr);
                let history = self.history(module);
                let count = (widget.history as usize).clamp(2, HISTORY);
                let inner = (left + 1.0, top + 1.0, w - 2.0, h - 2.0);
                if dual {
                    let recent = &history[history.len().saturating_sub(count + 1)..];
                    let (mut first, mut second) = scaled(recent, widget.scale);
                    if widget.reverse {
                        std::mem::swap(&mut first, &mut second);
                    }
                    // The second speed is the fainter line.
                    cr.push_group();
                    draw_line(cr, inner, &second, count, slide, ink, 1.0, false);
                    let _ = cr.pop_group_to_source();
                    let _ = cr.paint_with_alpha(0.5);
                    draw_line(cr, inner, &first, count, slide, ink, 1.0, true);
                } else {
                    let values: Vec<f64> = history.iter().map(|(value, _)| *value).collect();
                    draw_line(cr, inner, &values, count, slide, colored(fraction), 1.0, true);
                    if widget.value {
                        show_text(cr, &percent(fraction), &font("Bold", 6.0), left + 2.0, top + 4.5, ink);
                    }
                }
            }
            _ => {
                let area = (left, top, w, h);
                let alert = widget.color == StatsColor::Alert;
                match module {
                    Module::Cpu if widget.kind == StatsWidgetKind::Cores => {
                        draw_columns(cr, area, &grouped_cores(&self.cores(progress), MOST_BARS), 1.0, ink, alert);
                    }
                    Module::Network => {
                        let (down, up) = self.speeds_shown(module, widget, config, progress);
                        let most = self.history(module).iter().fold(LEAST_SPEED, |most, (a, b)| most.max(*a).max(*b));
                        draw_columns(cr, area, &[down / most, up / most], 1.0, ink, false);
                    }
                    _ => draw_columns(cr, area, &[fraction], 0.0, ink, alert),
                }
            }
        }
    }

    /// The names the settings choose readings by, a line each, after its kind and a tab:
    /// `gpu`, and `temperature`, `fan`, `voltage` and `power` for the sensors, read now where
    /// they are not shown.
    pub(crate) fn names(&self) -> String {
        let read;
        let sample = match self.sample.as_ref().filter(|sample| !sample.temperatures.is_empty() || !sample.fans.is_empty()) {
            Some(sample) => sample,
            None => {
                let (temperatures, fans, voltages, _, chips) = read_sensors(Path::new(HWMON));
                read = Sample { temperatures, fans, voltages, chips, ..self.sample.clone().unwrap_or_default() };
                &read
            }
        };
        let others: Vec<String> =
            sample.chips.iter().flat_map(|(chip, others)| others.iter().map(move |(label, _)| format!("{chip} {label}"))).collect();
        let gpus = sample.gpu.iter().chain(&sample.other_gpus).map(|gpu| ("gpu", gpu.name.as_str()));
        let temperatures = sample.temperatures.iter().map(|(name, _)| name.as_str()).chain(others.iter().map(String::as_str)).map(|name| ("temperature", name));
        let fans = sample.fans.iter().map(|fan| ("fan", fan.name.as_str()));
        let voltages = sample.voltages.iter().map(|(name, _)| ("voltage", name.as_str()));
        let power = sample.power.iter().map(|_| ("power", "power"));
        gpus.chain(temperatures).chain(fans).chain(voltages).chain(power).map(|(kind, name)| format!("{kind}\t{name}\n")).collect()
    }

    /// The sensors' block of the power drawn: in all, its parts one after another, and each
    /// part against the most it may draw.
    fn power_block(&self, power: &Power, progress: f64) -> Block {
        let eased = |read: &dyn Fn(&Power) -> Option<f64>| {
            let power_of = |sample: &Sample| sample.power.as_ref().and_then(read);
            let now = self.sample.as_ref().and_then(power_of).unwrap_or(0.0);
            let before = self.previous.as_ref().and_then(power_of).unwrap_or(now);
            (lerp(before, now, progress), (before, now))
        };
        let whole = power.limit.unwrap_or(POWER_SCALE);
        let watts = |value: f64, limit: f64| (String::new(), format!("{value:.0}"), format!(" / {}", watts_text(limit)));
        // The parts that make up the sum: the packages and the GPU; the rest are in them.
        let summed: Vec<&(String, f64, Option<f64>)> =
            power.parts.iter().filter(|(name, ..)| name.starts_with("CPU") && name != "CPU 核心" || name == "GPU").collect();
        let (total, level) = eased(&|power| Some(power.total / whole));
        let mut sum = Rail::new(if power.whole { "整機" } else { "合計" }, watts(power.total, whole));
        sum.level = level;
        if power.whole {
            sum.parts = vec![total];
        } else {
            sum.parts = summed.iter().map(|(name, ..)| eased(&|power| Some(power.parts.iter().find(|part| part.0 == *name)?.1 / whole)).0).collect();
            sum.legend = summed.iter().map(|(name, watts, _)| format!("{name} {}", watts_text(*watts))).collect();
        }
        let mut rails = vec![sum];
        rails.extend(power.parts.iter().filter_map(|(name, value, limit)| {
            let limit = (*limit)?;
            let (shown, levels) = eased(&|power| Some(power.parts.iter().find(|part| &part.0 == name)?.1 / limit));
            Some(Rail::new(name, watts(*value, limit)).filled(shown, levels))
        }));
        let facts: Vec<(String, String)> =
            power.parts.iter().filter(|(.., limit)| limit.is_none()).map(|(name, value, _)| (name.clone(), watts_text(*value))).collect();
        Block { rails, ..Block::facts(Some(("功耗", "")), facts) }
    }

    /// What the module's panel says.
    fn content(&self, module: Module, config: &Config, progress: f64, address: Option<String>) -> Option<Content> {
        let sample = self.sample.as_ref()?;
        let fahrenheit = config.stats_fahrenheit;
        let bits = config.stats_network_bits && module == Module::Network;
        let rate = |bytes: f64| if bits { bits_text(bytes) } else { speed_text(bytes) };
        let temperature = |celsius: f64| temperature_text(celsius, fahrenheit, true);
        // A share as it eases from the reading before to this one, and the two it eases between.
        let eased = |read: &dyn Fn(&Sample) -> Option<f64>| {
            let now = read(sample).unwrap_or(0.0);
            let before = self.previous.as_ref().and_then(read).unwrap_or(now);
            (lerp(before, now, progress), (before, now))
        };
        let fractions = || self.history(module).iter().map(|(value, _)| *value).collect::<Vec<_>>();
        // The two speeds' lines, and the peak their top stands for.
        let speeds = |scale: StatsScale, reverse: bool| {
            let history = self.history(module);
            let recent = &history[history.len().saturating_sub(module.history(config) + 1)..];
            let peak = recent.iter().fold(LEAST_SPEED, |most, (a, b)| most.max(*a).max(*b));
            let (first, second) = scaled(recent, scale);
            let (first, second) = if reverse { (second, first) } else { (first, second) };
            ((first, Some(second)), format!("峰值 {}", rate(peak)))
        };
        let level = || {
            let now = sample.fraction(module).unwrap_or(0.0);
            Some((self.previous.as_ref().and_then(|previous| previous.fraction(module)).unwrap_or(now), now))
        };
        let processes = |heading: &'static str, list: &[(String, f64)], shown: fn(f64) -> String, whole: f64| {
            (!list.is_empty()).then(|| {
                let rows = list.iter().map(|(name, amount)| ProcessRow {
                    name: name.clone(),
                    amount: shown(*amount),
                    share: (amount / whole).clamp(0.0, 1.0),
                    icon: None,
                });
                (heading, rows.collect())
            })
        };
        let of = |figure: String, rest: String| (String::new(), figure, rest);
        Some(match module {
            Module::Cpu => {
                let cpu = sample.cpu.as_ref()?;
                let meta = [cpu.mhz.map(|mhz| format!("{:.1} GHz", mhz / 1000.0)), cpu.temperature.map(temperature)]
                    .into_iter()
                    .flatten()
                    .collect::<Vec<_>>()
                    .join(" · ");
                let (system, _) = eased(&|sample| Some(sample.cpu.as_ref()?.system));
                let (user, _) = eased(&|sample| Some(sample.cpu.as_ref()?.user));
                let mut usage = Rail::new("使用率", (format!("系統 {} · 使用者 ", percent(cpu.system)), percent(cpu.user), String::new()));
                usage.parts = vec![system, user];
                usage.level = level().unwrap_or_default();
                let mut rails = vec![usage];
                let mut facts = vec![("平均負載", format!("{:.2}", cpu.load[0]))];
                // Its limit comes with the power's reading; without it, the power is only a number.
                match (cpu.power, sample.power.as_ref().and_then(|power| power.parts.iter().find(|part| part.0 == "CPU")?.2)) {
                    (Some(watts), Some(limit)) => {
                        let (shown, levels) = eased(&|sample| Some(sample.cpu.as_ref()?.power? / limit));
                        rails.push(Rail::new("功耗", of(format!("{watts:.0}"), format!(" / {}", watts_text(limit)))).filled(shown, levels));
                    }
                    (Some(watts), None) => facts.push(("功耗", watts_text(watts))),
                    _ => {}
                }
                if let Some((processes, threads)) = cpu.tasks {
                    facts.extend([("程序", processes.to_string()), ("執行緒", threads.to_string())]);
                }
                facts.push(("運作時間", uptime_text(cpu.uptime)));
                let slowest = cpu.clocks.iter().copied().fold(f64::INFINITY, f64::min) / 1000.0;
                let fastest = cpu.clocks.iter().copied().fold(0.0, f64::max) / 1000.0;
                let cores_said = match cpu.clocks.len() {
                    0 => cpu.cores.len().to_string(),
                    _ => format!("{} · {slowest:.1}–{fastest:.1} GHz", cpu.cores.len()),
                };
                Content {
                    value: percent(self.fraction(module, progress)),
                    value_level: level(),
                    second: None,
                    meta,
                    chart: (fractions(), None),
                    limit: "100%".into(),
                    rails,
                    blocks: vec![Block::facts(None, facts)],
                    cards: Vec::new(),
                    cores: config.stats_cpu_cores.then(|| (self.cores(progress), cores_said)),
                    processes: processes("CPU", &sample.top_cpu, |amount| format!("{amount:.1}%"), 100.0),
                    fans: Vec::new(),
                }
            }
            Module::Gpu => {
                let gpu = sample.gpu.as_ref()?;
                let mut rails = Vec::new();
                if let Some((used, total)) = gpu.memory {
                    let (shown, levels) = eased(&|sample| sample.gpu.as_ref()?.memory.map(|(used, total)| used / total.max(1.0)));
                    rails.push(Rail::new("顯示記憶體", of(size_text(used), format!(" / {}", size_text(total)))).filled(shown, levels));
                }
                let mut facts = Vec::new();
                match (gpu.power, gpu.power_limit) {
                    (Some(watts), Some(limit)) => {
                        let (shown, levels) = eased(&|sample| Some(sample.gpu.as_ref()?.power? / limit));
                        rails.push(Rail::new("功耗", of(format!("{watts:.0}"), format!(" / {}", watts_text(limit)))).filled(shown, levels));
                    }
                    (Some(watts), None) => facts.push(("功耗", watts_text(watts))),
                    _ => {}
                }
                if let Some((core, memory)) = gpu.clocks {
                    facts.push(("核心時脈", format!("{core:.0} MHz")));
                    facts.push(("記憶體時脈", format!("{memory:.0} MHz")));
                }
                if let Some(fan) = gpu.fan {
                    facts.push(("風扇", percent(fan)));
                }
                if let Some(load) = gpu.memory_load {
                    facts.push(("記憶體控制器", percent(load)));
                }
                if let Some((encoder, decoder)) = gpu.video {
                    facts.push(("編碼 · 解碼", format!("{} · {}", percent(encoder), percent(decoder))));
                }
                if let Some((generation, width)) = gpu.pcie {
                    facts.push(("PCIe", format!("Gen {generation} ×{width}")));
                }
                let others = sample
                    .other_gpus
                    .iter()
                    .enumerate()
                    .map(|(index, other)| {
                        let (shown, levels) = eased(&|sample| Some(sample.other_gpus.get(index)?.usage));
                        Rail::new(&other.name, of(percent(other.usage), String::new())).filled(shown, levels)
                    })
                    .collect();
                Content {
                    value: percent(self.fraction(module, progress)),
                    value_level: level(),
                    second: None,
                    meta: [Some(gpu.name.clone()), gpu.temperature.map(temperature)].into_iter().flatten().collect::<Vec<_>>().join(" · "),
                    chart: (fractions(), None),
                    limit: "100%".into(),
                    rails,
                    blocks: vec![Block::facts(None, facts), Block { title: None, rails: others, facts: Vec::new() }],
                    cards: Vec::new(),
                    cores: None,
                    processes: processes("GPU", &sample.top_gpu, |amount| format!("{amount:.1}%"), 100.0),
                    fans: Vec::new(),
                }
            }
            Module::Ram => {
                let ram = sample.ram.as_ref()?;
                let share = |read: fn(&Ram) -> f64| eased(&move |sample| sample.ram.as_ref().map(|ram| read(ram) / ram.total.max(1.0)));
                let ((used, levels), (cached, _)) = (share(|ram| ram.used), share(|ram| ram.cached));
                let mut made_of = Rail::new("組成", ("可用 ".into(), size_text(ram.total - ram.used), String::new()));
                made_of.parts = vec![used, cached];
                made_of.level = levels;
                made_of.legend = vec![format!("已使用 {}", size_text(ram.used)), format!("快取 {}", size_text(ram.cached))];
                let mut rails = vec![made_of];
                if ram.swap.1 > 0.0 {
                    let (shown, levels) = eased(&|sample| sample.ram.as_ref().map(|ram| ram.swap.0 / ram.swap.1.max(1.0)));
                    rails.push(Rail::new("置換空間", of(size_text(ram.swap.0), format!(" / {}", size_text(ram.swap.1)))).filled(shown, levels));
                }
                let sized = |name: &'static str, bytes: f64| (bytes > 0.0).then(|| (name, size_text(bytes)));
                let facts = [
                    sized("應用程式", ram.apps),
                    sized("核心", ram.kernel),
                    sized("共享", ram.shared),
                    sized("未使用", ram.free),
                    sized("待寫入", ram.dirty),
                    sized("已壓縮", ram.compressed),
                    ram.pressure.map(|pressure| ("記憶體壓力", percent(pressure))),
                    sized("已認可", ram.committed),
                ];
                Content {
                    value: percent(self.fraction(module, progress)),
                    value_level: level(),
                    second: None,
                    meta: format!("{} / {}", size_text(ram.used), size_text(ram.total)),
                    chart: (fractions(), None),
                    limit: size_text(ram.total),
                    rails,
                    blocks: vec![Block::facts(None, facts.into_iter().flatten().collect())],
                    cards: Vec::new(),
                    cores: None,
                    processes: processes("記憶體", &sample.top_ram, size_text, ram.total.max(1.0)),
                    fans: Vec::new(),
                }
            }
            Module::Disk => {
                let disk = sample.disk.as_ref()?;
                let (chart, limit) = speeds(config.stats_disk_chart_scale, false);
                let mut cards: Vec<(u8, Card)> = disk
                    .drives
                    .iter()
                    .map(|drive| {
                        let rails: Vec<Rail> = drive
                            .mounts
                            .iter()
                            .map(|(mount, total, free)| {
                                let used = 1.0 - free / total.max(1.0);
                                Rail::new(mount, (String::new(), size_text(*free), String::new())).filled(used, (used, used))
                            })
                            .collect();
                        let health = drive.smart.as_ref().filter(|_| config.stats_disk_smart).map(|smart| match (smart.passed, smart.used) {
                            (false, _) => ("異常".to_string(), 1.0),
                            (true, Some(used)) => (percent(1.0 - used), used),
                            (true, None) => ("正常".to_string(), 0.0),
                        });
                        let unmounted = if rails.is_empty() { "未掛載" } else { "" };
                        let (state, level) = match health {
                            Some((health, level)) => {
                                let words = if unmounted.is_empty() { "健康 ".to_string() } else { format!("{unmounted} · 健康 ") };
                                ((words, health), level)
                            }
                            None => ((unmounted.to_string(), String::new()), 0.0),
                        };
                        // A disk that is failing or full comes first.
                        let worst = rails.iter().map(|rail| rail.level.1).fold(level, f64::max);
                        let attention = u8::from(worst >= WARN) + u8::from(worst >= ALERT);
                        let icon = if drive.external { "drive-removable-media-symbolic" } else { "drive-harddisk-symbolic" };
                        let smart = drive.smart.as_ref().filter(|_| config.stats_disk_smart);
                        let facts = [
                            drive.temperature.map(|celsius| ("溫度", temperature(celsius))),
                            smart.and_then(|smart| smart.hours).map(|hours| ("通電時間", format!("{hours:.0} 小時"))),
                            smart.and_then(|smart| smart.written).map(|bytes| ("已寫入", size_text(bytes))),
                        ];
                        let facts = facts.into_iter().flatten().map(|(name, value)| (name.to_string(), value)).collect();
                        (attention, Card { icon, name: drive.model.clone(), state, level, rails, facts })
                    })
                    .collect();
                cards.sort_by_key(|(attention, _)| std::cmp::Reverse(*attention));
                let most = sample.top_disk.iter().fold(0.0_f64, |most, (_, amount)| most.max(*amount));
                Content {
                    value: percent(self.fraction(module, progress)),
                    value_level: level(),
                    second: None,
                    meta: format!("{} / {}", size_text(disk.total - disk.free), size_text(disk.total)),
                    chart,
                    limit,
                    rails: Vec::new(),
                    blocks: vec![Block::facts(None, vec![("讀取", speed_text(disk.read)), ("寫入", speed_text(disk.write))])],
                    cards: cards.into_iter().map(|(_, card)| card).collect(),
                    cores: None,
                    processes: processes("讀寫", &sample.top_disk, speed_text, most.max(1.0)),
                    fans: Vec::new(),
                }
            }
            Module::Network => {
                let net = sample.network.as_ref()?;
                let reverse = config.stats_network_reverse;
                let (chart, limit) = speeds(config.stats_network_chart_scale, reverse);
                let (down, up) = (format!("↓ {}", rate(net.received)), format!("↑ {}", rate(net.sent)));
                let (value, second) = if reverse { (up, down) } else { (down, up) };
                let link = net.link.map(|megabits| if megabits >= 1000.0 { format!("{} Gbps", megabits / 1000.0) } else { format!("{megabits:.0} Mbps") });
                let facts = [
                    address.map(|address| ("本機 IP", address)),
                    sample.public_ip.as_ref().map(|(address, country)| {
                        ("公用 IP", if country.is_empty() { address.clone() } else { format!("{address} · {country}") })
                    }),
                    Some(("已下載", size_text(net.received_total))),
                    Some(("已上傳", size_text(net.sent_total))),
                    (!net.mac.is_empty()).then(|| ("實體位址", net.mac.clone())),
                    net.gateway.clone().map(|gateway| ("閘道", gateway)),
                    net.dns.clone().map(|dns| ("DNS", dns)),
                ];
                Content {
                    value,
                    value_level: None,
                    second: Some(second),
                    meta: [Some(net.interface.clone()), link].into_iter().flatten().collect::<Vec<_>>().join(" · "),
                    chart,
                    limit,
                    rails: Vec::new(),
                    blocks: vec![Block::facts(None, facts.into_iter().flatten().collect())],
                    cards: Vec::new(),
                    cores: None,
                    // Only the way more goes, which is the one that matters.
                    processes: (!sample.top_network.is_empty()).then(|| {
                        let shown = sample
                            .top_network
                            .iter()
                            .map(|(name, down, up)| {
                                let shown = if up > down { format!("↑ {}", rate(*up)) } else { format!("↓ {}", rate(*down)) };
                                ProcessRow { name: name.clone(), amount: shown, share: 0.0, icon: None }
                            })
                            .collect();
                        ("流量", shown)
                    }),
                    fans: Vec::new(),
                }
            }
            Module::Sensors => {
                let (name, shown) = sample.bar_reading()?;
                let critical = |name: &str| sample.critical(name);
                // The two hottest that have a point they must not pass are measured to it.
                let mut measured: Vec<&(String, f64)> = sample.temperatures.iter().filter(|(name, _)| critical(name).is_some()).collect();
                measured.sort_by(|a, b| b.1.total_cmp(&a.1));
                measured.truncate(2);
                let rails = measured
                    .iter()
                    .map(|(name, celsius)| {
                        let limit = critical(name).unwrap_or(100.0);
                        let (shown, levels) = eased(&|sample| Some(sample.temperatures.iter().find(|(found, _)| found == name)?.1 / limit));
                        Rail::new(name, of(temperature(*celsius), format!(" / {}", temperature(limit)))).filled(shown, levels)
                    })
                    .collect();
                let others = sample
                    .temperatures
                    .iter()
                    .filter(|(name, _)| !measured.iter().any(|(found, _)| found == name))
                    .map(|(name, celsius)| (name.clone(), temperature(*celsius)))
                    .collect();
                let voltages = sample.voltages.iter().map(|(name, volts)| (name.clone(), format!("{volts:.3} V"))).collect();
                let power = sample.power.as_ref().map(|power| self.power_block(power, progress));
                let settable = self.fan_control && sample.fans.iter().any(|fan| fan.pwm.is_some());
                let speed = |fan: &Fan| format!("{:.0} RPM", fan.rpm);
                // With a fan that can be set, they are all kept together in the fans' list.
                let mut fans = Vec::new();
                // Each chip's other temperatures in a well of the chip's.
                let chips = sample.chips.iter().map(|(chip, others)| {
                    Block::facts(Some((chip.as_str(), "溫度")), others.iter().map(|(label, celsius)| (label.clone(), temperature(*celsius))).collect())
                });
                let battery = sample.battery.as_ref().map(|battery| {
                    let (level, _) = eased(&|sample| Some(sample.battery.as_ref()?.level));
                    let facts = [
                        battery.health.map(|health| ("健康度", percent(health))),
                        battery.cycles.map(|cycles| ("循環次數", cycles.to_string())),
                        battery.volts.map(|volts| ("電壓", format!("{volts:.2} V"))),
                    ];
                    // Full is no warning: the rail is not coloured by how full it is.
                    let rail = Rail::new("電量", of(percent(battery.level), String::new())).filled(level, (0.0, 0.0));
                    Block { rails: vec![rail], ..Block::facts(Some(("電池", battery.status)), facts.into_iter().flatten().collect()) }
                });
                let mut blocks: Vec<Block> = [Block::facts(None, others)].into_iter().chain(chips).chain(power).chain(battery).collect();
                blocks.push(Block::facts(Some(("電壓", "")), voltages));
                if settable {
                    for (index, fan) in sample.fans.iter().enumerate() {
                        fans.push(match &fan.pwm {
                            Some((_, duty, enable)) => {
                                let duty = self.fan_drag.filter(|(dragged, _)| *dragged == index).map_or(*duty, |(_, level)| level);
                                let manual = *enable == 1;
                                (index, fan.name.clone(), speed(fan), Some(manual), duty, self.fan_reveal(index, manual))
                            }
                            None => (index, fan.name.clone(), speed(fan), None, 0.0, 0.0),
                        });
                    }
                } else {
                    blocks.push(Block::facts(Some(("風扇", "")), sample.fans.iter().map(|fan| (fan.name.clone(), speed(fan))).collect()));
                }
                let text = |value| shown.text(value, fahrenheit, true);
                Content {
                    value: text(shown.value),
                    value_level: level(),
                    second: None,
                    meta: name,
                    chart: (fractions(), None),
                    limit: shown.limit.map(text).unwrap_or_default(),
                    rails,
                    blocks,
                    cards: Vec::new(),
                    cores: None,
                    processes: None,
                    fans,
                }
            }
        })
    }
}

fn label_font() -> pango::FontDescription {
    font("Bold", 6.5)
}

/// A name stood on end beside a line or bars, a letter a line.
fn standing_font() -> pango::FontDescription {
    font("Bold", 6.0)
}

impl Panel {
    /// Under `anchor`, kept on the output.
    fn under(anchor: Rectangle<i32, Logical>, output_width: i32) -> i32 {
        (anchor.loc.x + anchor.size.w / 2 - WIDTH / 2).min(output_width - WIDTH - 6).max(6)
    }

    fn new(view: View, x: i32) -> Self {
        Self {
            view,
            x,
            hovered: None,
            pressed: None,
            parts: Vec::new(),
            scroll: 0,
            fans_view: None,
            shown: None,
            picture: None,
            id: Id::new(),
        }
    }

    /// Draws the module's panel, its line sliding as far as `slide` and holding `capacity`
    /// readings.
    fn draw(&mut self, module: Module, content: &Content, shown: &Shown, (slide, capacity): (f64, usize)) {
        let colors = colors(shown.dark);
        let inner = WIDTH - PADDING * 2;
        let small = font("", 9.0);
        let label = font("", 10.0);
        let big = font("600", 20.0);
        let cell_width = f64::from(inner - PADDING * 2);

        // Measured first: each well's place.
        let mut y = PADDING;
        let rails: i32 = content.rails.iter().map(Rail::height).sum();
        let below_chart = if rails > 0 { GAP + rails + 6 } else { PADDING };
        let hero = rect(PADDING, y, inner, TITLE_ROW + 32 + LIMIT_ROW + HERO_CHART + below_chart);
        y += hero.size.h + GAP;
        let blocks: Vec<(&Block, Rectangle<i32, Logical>)> = content
            .blocks
            .iter()
            .filter(|block| !block.is_empty())
            .map(|block| {
                let well = rect(PADDING, y, inner, block.height(cell_width, &label));
                y += well.size.h + GAP;
                (block, well)
            })
            .collect();
        let cards: Vec<(&Card, Rectangle<i32, Logical>)> = content
            .cards
            .iter()
            .map(|card| {
                let well = rect(PADDING, y, inner, card.height());
                y += well.size.h + GAP;
                (card, well)
            })
            .collect();
        let cores = content.cores.as_ref().map(|_| {
            let well = rect(PADDING, y, inner, TITLE_ROW + CORES_HEIGHT + PADDING);
            y += well.size.h + GAP;
            well
        });
        let slider_height = |reveal: f64| (f64::from(LIST_ROW) * reveal).round() as i32;
        let fan_rows: i32 = content.fans.iter().map(|fan| LIST_ROW + slider_height(fan.5)).sum();
        let fans = (!content.fans.is_empty()).then(|| {
            let well = rect(PADDING, y, inner, TITLE_ROW + fan_rows + INSET);
            y += well.size.h + GAP;
            well
        });
        self.parts.retain(|(part, _)| !matches!(part, Part::FanMode(_) | Part::FanSpeed(_)));
        if let Some(well) = fans {
            let mut row_y = well.loc.y + TITLE_ROW;
            for (index, .., reveal) in &content.fans {
                let row = |at: i32, height: i32| rect(well.loc.x + INSET, at, inner - INSET * 2, height);
                self.parts.push((Part::FanMode(*index), row(row_y, LIST_ROW)));
                row_y += LIST_ROW;
                let height = slider_height(*reveal);
                if height > 0 {
                    self.parts.push((Part::FanSpeed(*index), row(row_y, height)));
                    row_y += height;
                }
            }
        }
        let processes = content.processes.as_ref().map(|(_, rows)| {
            let well = rect(PADDING, y, inner, TITLE_ROW + DETAIL_ROW * rows.len() as i32 + INSET);
            y += well.size.h + GAP;
            well
        });
        // Kept to the screen under the bar by scrolling from the disks, else the processes,
        // else all under the line, down to the footer.
        let below_hero = hero.loc.y + hero.size.h + GAP;
        let top = cards.first().map(|(_, well)| well.loc.y).or(processes.map(|well| well.loc.y)).unwrap_or(below_hero);
        let bottom = (y - GAP).max(top);
        let cut = (self.footer_at(y) - shown.room).clamp(0, (bottom - top - LIST_ROW * 2).max(0));
        self.scroll = self.scroll.clamp(0, cut);
        let scrolled = Scrolled { top, bottom, view: bottom - top - cut, scroll: self.scroll };
        let height = self.footer_at(y - cut);
        let Some((surface, cr)) = draw_panel(WIDTH, height, shown.dark, &colors) else {
            return;
        };
        let text_left = |well: Rectangle<i32, Logical>| f64::from(well.loc.x + PADDING);
        let text_right = |well: Rectangle<i32, Logical>| f64::from(well.loc.x + well.size.w - PADDING);
        let title = |well: Rectangle<i32, Logical>, left: &str, right: &str| {
            let center = f64::from(well.loc.y + 18);
            show_text(&cr, left, &small, text_left(well), center, colors.ink_3);
            show_right(&cr, right, &small, (text_right(well), center), colors.ink_3);
        };
        // The readings without a most, a name over its value, `columns` to a row from `left`.
        let cells = |facts: &[(String, String)], columns: usize, left: f64, top: f64| {
            let cell = cell_width / columns as f64;
            for (index, (name, value)) in facts.iter().enumerate() {
                let at = left + cell * (index % columns) as f64;
                let top = top + f64::from(FACT_ROW) * (index / columns) as f64;
                show_line(&cr, name, &small, (at, top + 11.0, cell - 8.0), colors.ink_3);
                show_line(&cr, value, &label, (at, top + 27.0, cell - 8.0), colors.ink);
            }
        };

        draw_well(&cr, &colors, hero, 8.0);
        title(hero, module.title(), &content.meta);
        let value_center = f64::from(hero.loc.y + TITLE_ROW + 14);
        let value_color = content.value_level.map_or(colors.ink, |level| level_mix(level, slide, colors.ink));
        show_text(&cr, &content.value, &big, text_left(hero), value_center, value_color);
        if let Some(second) = &content.second {
            let at = text_left(hero) + f64::from(text_size(&content.value, &big).0) + 12.0;
            show_text(&cr, second, &label, at, value_center + 3.0, colors.ink_3);
        }
        // The line's top is the most it may be, said over it, as the rails under it are measured.
        let chart = rect(hero.loc.x + PADDING, hero.loc.y + TITLE_ROW + 32 + LIMIT_ROW, inner - PADDING * 2, HERO_CHART);
        let (x, cy, w, h) = to_f64(chart);
        show_text(&cr, &content.limit, &small, x, cy - 8.0, colors.ink_3);
        cr.set_source_rgba(colors.ink.0, colors.ink.1, colors.ink.2, 0.2);
        cr.set_line_width(1.0);
        cr.set_dash(&[2.0, 3.0], 0.0);
        cr.move_to(x, cy + 0.5);
        cr.line_to(x + w, cy + 0.5);
        let _ = cr.stroke();
        cr.set_dash(&[], 0.0);
        let area = (x, cy + 2.0, w, h - 2.0);
        if let Some(second) = &content.chart.1 {
            draw_line(&cr, area, second, capacity, slide, colors.ink_3, 1.5, false);
        }
        draw_line(&cr, area, &content.chart.0, capacity, slide, colors.ink, 1.5, true);
        let mut rail_y = cy + h + f64::from(GAP);
        for rail in &content.rails {
            draw_rail(&cr, &colors, rail, (x, rail_y, w), slide);
            rail_y += f64::from(rail.height());
        }

        for (block, well) in &blocks {
            paint_well(&cr, scrolled, well.loc.y, || {
                draw_well(&cr, &colors, *well, 8.0);
                if let Some((left, right)) = &block.title {
                    title(*well, left, right);
                }
                let mut block_y = f64::from(well.loc.y + if block.title.is_some() { TITLE_ROW } else { 6 });
                for rail in &block.rails {
                    draw_rail(&cr, &colors, rail, (text_left(*well), block_y, cell_width), slide);
                    block_y += f64::from(rail.height());
                }
                cells(&block.facts, block.columns(cell_width, &label), text_left(*well), block_y);
            });
        }
        for (card, well) in &cards {
            paint_well(&cr, scrolled, well.loc.y, || {
                draw_well(&cr, &colors, *well, 8.0);
                let center = f64::from(well.loc.y + 18);
                let (words, figure) = &card.state;
                let figure_color = if card.level >= WARN { level_color(card.level, colors.ink) } else { colors.ink_3 };
                let mut right = text_right(*well);
                show_right(&cr, figure, &small, (right, center), figure_color);
                right -= f64::from(text_size(figure, &small).0);
                show_right(&cr, words, &small, (right, center), colors.ink_3);
                right -= f64::from(text_size(words, &small).0);
                let icon_size = f64::from(DRIVE_ICON);
                if let Some(icon) = text::named_icon(card.icon, "", DRIVE_ICON, colors.ink_3) {
                    cr.save().ok();
                    cr.translate(text_left(*well), center - icon_size / 2.0);
                    crate::stacks::paint_fitted(&cr, &icon, icon_size, 1.0);
                    cr.restore().ok();
                }
                let name_left = text_left(*well) + icon_size + 6.0;
                show_line(&cr, &card.name, &small, (name_left, center, right - name_left - 8.0), colors.ink_3);
                let mut rail_y = f64::from(well.loc.y + TITLE_ROW);
                for rail in &card.rails {
                    draw_rail(&cr, &colors, rail, (text_left(*well), rail_y, cell_width), slide);
                    rail_y += f64::from(rail.height());
                }
                cells(&card.facts, 3, text_left(*well), rail_y);
            });
        }
        if let (Some(well), Some((values, said))) = (cores, &content.cores) {
            paint_well(&cr, scrolled, well.loc.y, || {
                draw_well(&cr, &colors, well, 8.0);
                title(well, "核心", said);
                let area = rect(well.loc.x + PADDING, well.loc.y + TITLE_ROW, inner - PADDING * 2, CORES_HEIGHT);
                draw_columns(&cr, to_f64(area), values, 2.0, colors.ink, true);
            });
        }
        if let Some(well) = fans {
            paint_well(&cr, scrolled, well.loc.y, || {
                draw_well(&cr, &colors, well, 8.0);
                title(well, "風扇", "");
                for (part, area) in &self.parts {
                    let (index, center) = (match part {
                        Part::FanMode(index) | Part::FanSpeed(index) => *index,
                        _ => continue,
                    }, f64::from(area.loc.y + area.size.h / 2));
                    let Some((_, name, speed, manual, duty, reveal)) = content.fans.iter().find(|fan| fan.0 == index) else {
                        continue;
                    };
                    let left = f64::from(area.loc.x + PADDING - INSET);
                    let right = f64::from(area.loc.x + area.size.w - PADDING + INSET);
                    if let Part::FanSpeed(_) = part {
                        // Grown open from under its fan's row, clipped to how far it has come and
                        // fading in with it.
                        let (x, top, w, h) = to_f64(*area);
                        let center = top + f64::from(LIST_ROW) / 2.0 - f64::from(LIST_ROW) * (1.0 - reveal) / 2.0;
                        cr.save().ok();
                        cr.rectangle(x, top, w, h);
                        cr.clip();
                        cr.push_group();
                        let value = percent(*duty);
                        let value_width = f64::from(text_size("100%", &label).0);
                        show_right(&cr, &value, &label, (right, center), colors.ink_3);
                        let track = right - value_width - 12.0 - f64::from(FAN_KNOB) - left - f64::from(FAN_KNOB);
                        draw_slider(&cr, &colors, shown.dark, (left + f64::from(FAN_KNOB), center, track), *duty);
                        let _ = cr.pop_group_to_source();
                        let _ = cr.paint_with_alpha(*reveal);
                        cr.restore().ok();
                        continue;
                    }
                    let color = draw_list_row(&cr, &colors, *area, manual.is_some() && shown.hovered == Some(*part));
                    show_text(&cr, name, &label, left, center, color);
                    let shown_speed = match manual {
                        Some(true) => format!("{speed} · 手動"),
                        Some(false) => format!("{speed} · 自動"),
                        None => speed.clone(),
                    };
                    show_right(&cr, &shown_speed, &label, (right, center), color);
                }
            });
        }
        if let (Some(well), Some((heading, rows))) = (processes, &content.processes) {
            paint_well(&cr, scrolled, well.loc.y, || {
                draw_well(&cr, &colors, well, 8.0);
                title(well, "程序", heading);
                // Each one's share drawn as the row's length, as the task manager draws it.
                for (index, row) in rows.iter().enumerate() {
                    let ProcessRow { name, amount: value, share, icon } = row;
                    let row = rect(well.loc.x + INSET, well.loc.y + TITLE_ROW + DETAIL_ROW * index as i32 + 1, inner - INSET * 2, DETAIL_ROW - 2);
                    let (x, top, w, h) = to_f64(row);
                    let length = w * share;
                    if length >= 1.0 {
                        text::rounded_rectangle(&cr, x, top, length, h, 6.0_f64.min(length / 2.0));
                        cr.set_source_rgba(colors.ink.0, colors.ink.1, colors.ink.2, 0.08);
                        let _ = cr.fill();
                    }
                    let center = top + h / 2.0;
                    let icon_size = f64::from(PROCESS_ICON);
                    // An application's icon, as the Dock draws it; a process of none, the task
                    // manager's icon for a process.
                    let process = || text::named_icon(PROCESS_SYMBOL, "", PROCESS_ICON, colors.ink_3);
                    if let Some(icon) = icon.clone().or_else(process) {
                        cr.save().ok();
                        cr.translate(text_left(well), center - icon_size / 2.0);
                        crate::stacks::paint_fitted(&cr, &icon, icon_size, 1.0);
                        cr.restore().ok();
                    }
                    let name_left = text_left(well) + icon_size + 8.0;
                    let value_width = f64::from(text_size(value, &label).0);
                    show_line(&cr, name, &label, (name_left, center, text_right(well) - name_left - value_width - 8.0), colors.ink);
                    show_right(&cr, value, &label, (text_right(well), center), colors.ink_3);
                }
            });
        }
        if scrolled.cut() > 0 {
            let (length, view) = (f64::from(bottom - top), f64::from(scrolled.view));
            let at = f64::from(top) + f64::from(scrolled.scroll) * view / length;
            let x = f64::from(WIDTH - PADDING / 2) - 1.5;
            text::rounded_rectangle(&cr, x, at, 3.0, view * view / length, 1.5);
            cr.set_source_rgba(colors.ink.0, colors.ink.1, colors.ink.2, 0.3);
            let _ = cr.fill();
        }
        // The fans' rows, found where they are drawn.
        if let Some(well) = fans {
            let shift = scrolled.shift(well.loc.y);
            for (part, area) in &mut self.parts {
                if matches!(part, Part::FanMode(_) | Part::FanSpeed(_)) {
                    area.loc.y -= shift;
                }
            }
            self.fans_view = scrolled.holds(well.loc.y).then(|| rect(0, top, WIDTH, scrolled.view));
        }

        self.draw_footer(&cr, shown);
        drop(cr);
        self.picture = text::picture(surface);
    }

    /// The footer's two actions side by side at `y`, put among the parts, and the panel's
    /// height with them.
    fn footer_at(&mut self, y: i32) -> i32 {
        let half = (WIDTH - PADDING * 2) / 2;
        let action = |index: i32| rect(PADDING + half * index, y, half, LIST_ROW);
        self.parts.retain(|(part, _)| matches!(part, Part::Row(_) | Part::FanMode(_) | Part::FanSpeed(_)));
        self.parts.extend([(Part::Tasks, action(0)), (Part::Settings, action(1))]);
        y + LIST_ROW + PADDING
    }

    fn draw_footer(&self, cr: &Context, shown: &Shown) {
        let colors = colors(shown.dark);
        let label = font("", 10.0);
        for (part, area) in &self.parts {
            let text = match part {
                Part::Tasks => "開啟工作管理員",
                Part::Settings => "系統監控設定⋯",
                Part::Row(_) | Part::FanMode(_) | Part::FanSpeed(_) => continue,
            };
            let color = draw_list_row(cr, &colors, *area, shown.hovered == Some(*part));
            let (x, y, w, h) = to_f64(*area);
            show_text(cr, text, &label, x + (w - f64::from(text_size(text, &label).0)) / 2.0, y + h / 2.0, color);
        }
    }

    /// The panel of all the readings: a row each, with its value and its last minute, which
    /// opens its own panel.
    fn draw_summary(&mut self, stats: &Stats, modules: &[Module], shown: &Shown, (progress, config): (f64, &Config)) {
        let fahrenheit = config.stats_fahrenheit;
        let colors = colors(shown.dark);
        let inner = WIDTH - PADDING * 2;
        let value_font = font("Medium", 11.0);
        let small = font("", 9.0);
        let well = rect(PADDING, PADDING, inner, INSET * 2 + SUMMARY_ROW * modules.len() as i32);
        self.parts = modules
            .iter()
            .enumerate()
            .map(|(index, module)| {
                (Part::Row(*module), rect(PADDING + INSET, PADDING + INSET + SUMMARY_ROW * index as i32, inner - INSET * 2, SUMMARY_ROW))
            })
            .collect();
        let height = self.footer_at(well.loc.y + well.size.h + GAP);
        let Some((surface, cr)) = draw_panel(WIDTH, height, shown.dark, &colors) else {
            return;
        };
        draw_well(&cr, &colors, well, 8.0);
        for (part, area) in &self.parts {
            let Part::Row(module) = *part else {
                continue;
            };
            let color = draw_list_row(&cr, &colors, *area, shown.hovered == Some(*part));
            let (x, y, w, h) = to_f64(*area);
            let center = y + h / 2.0;
            let text_x = x + f64::from(PADDING - INSET);
            // The name over its value, which is what is looked for.
            cr.push_group();
            show_text(&cr, module.title(), &small, text_x, center - 9.0, color);
            let _ = cr.pop_group_to_source();
            let _ = cr.paint_with_alpha(0.6);
            let value = match (module, stats.sample.as_ref()) {
                (Module::Network, Some(sample)) => {
                    let rate = |bytes: f64| if config.stats_network_bits { bits_text(bytes) } else { speed_text(bytes) };
                    sample.network.as_ref().map(|net| format!("↓ {} ↑ {}", rate(net.received), rate(net.sent))).unwrap_or_default()
                }
                (Module::Sensors, Some(sample)) => {
                    sample.bar_reading().map(|(_, reading)| reading.text(reading.value, fahrenheit, true)).unwrap_or_default()
                }
                _ => percent(stats.fraction(module, progress)),
            };
            show_text(&cr, &value, &value_font, text_x, center + 8.0, color);
            let chevron = x + w - 14.0;
            draw_chevron(&cr, chevron, center, 0.0, color);
            let (chart_w, chart_h) = (f64::from(SUMMARY_CHART.0), f64::from(SUMMARY_CHART.1));
            let chart = (chevron - 10.0 - chart_w, center - chart_h / 2.0, chart_w, chart_h);
            let history = stats.history(module);
            let (capacity, slide) = (module.history(config), stats.slide(module, progress));
            match module {
                Module::Network | Module::Disk => {
                    let scale = if module == Module::Disk { config.stats_disk_chart_scale } else { config.stats_network_chart_scale };
                    let (first, second) = scaled(&history[history.len().saturating_sub(capacity + 1)..], scale);
                    cr.push_group();
                    draw_line(&cr, chart, &second, capacity, slide, color, 1.0, false);
                    let _ = cr.pop_group_to_source();
                    let _ = cr.paint_with_alpha(0.5);
                    draw_line(&cr, chart, &first, capacity, slide, color, 1.0, true);
                }
                _ => {
                    let values: Vec<f64> = history.iter().map(|(value, _)| *value).collect();
                    draw_line(&cr, chart, &values, capacity, slide, color, 1.0, true);
                }
            }
        }
        self.draw_footer(&cr, shown);
        drop(cr);
        self.picture = text::picture(surface);
    }
}

impl Nekoland {
    /// Passes the settings to the reading thread, takes in what it read, and draws the open
    /// panel again when anything it shows changed.
    pub(crate) fn refresh_stats(&mut self) {
        let config = &self.config;
        let wanted = Module::ALL.into_iter().filter(|module| module.enabled(config)).fold(0, |bits, module| bits | module.bit());
        let asked = Asked {
            wanted,
            intervals: Module::ALL.map(|module| module.interval(config)),
            processes: Module::ALL.map(|module| module.processes(config) as usize),
            gpu_shown: self.stats_panel_view() == Some(View::Module(Module::Gpu)),
            listing: self.stats_panel_view().is_some(),
            public_ip: config.stats_network_public_ip,
            interface: config.stats_network_interface.clone(),
            gpu: config.stats_gpu_shown.clone(),
            mount: config.stats_disk_mount.clone(),
            sensor: config.stats_sensors_shown.first().cloned().unwrap_or_else(|| "hottest".into()),
        };
        if let Ok(mut shared) = ASKED.lock() {
            if *shared != asked {
                *shared = asked;
            }
        }
        let combined = config.stats_combined || !config.stats_text.is_empty();
        let animations = config.animations;
        let fahrenheit = config.stats_fahrenheit;
        let fan_control = config.stats_fan_control;
        let stats = &mut self.menu_bar.stats;
        stats.fan_control = fan_control;
        stats.animations = animations;
        if wanted != 0 && stats.found.is_none() {
            stats.found = spawn_reader();
        }
        if wanted != stats.wanted {
            // What is turned off starts again from nothing when it is turned back on.
            stats.history.retain(|module, _| wanted & module.bit() != 0);
            stats.wanted = wanted;
        }
        let found: Vec<Sample> = stats.found.as_ref().map(|found| found.try_iter().collect()).unwrap_or_default();
        if !found.is_empty() && Module::ALL.into_iter().any(|module| module.processes(config) > 0) {
            let windows = self
                .all_windows()
                .filter(|window| crate::windows::is_managed(window))
                .filter_map(|window| Some((self.window_pid(window)?, crate::windows::window_names(window).1)))
                .collect();
            if let Ok(mut shared) = WINDOWS.lock() {
                *shared = windows;
            }
        }
        let address = self.menu_bar.network.as_ref().and_then(|network| network.address).map(|address| address.to_string());
        let stats = &mut self.menu_bar.stats;
        let mut told = Vec::new();
        for sample in found {
            stats.take(sample);
            told.extend(stats.alerts(&self.config, address.as_deref()));
        }
        for (title, body) in told {
            crate::clockbar::notify(ALERT_APP, ALERT_ICON, &title, &body);
        }
        let gone = self.menu_bar.stats_panel().is_some_and(|panel| match panel.view {
            View::Module(module) => wanted & module.bit() == 0,
            View::Summary => !combined || wanted == 0,
        });
        if gone {
            self.close_menu();
        }
        let modules = self.menu_bar.stats.shown(&self.config);
        let dark = self.menu_bar.dark;
        let room = self.bar_size().h - (MENU_BAR_HEIGHT + GAP_BELOW_BAR) - crate::notices::MARGIN;
        let Some((hovered, scroll)) = self.menu_bar.stats_panel().map(|panel| (panel.hovered, panel.scroll)) else {
            return;
        };
        let stats = &mut self.menu_bar.stats;
        let progress = stats.progress(animations);
        let shown = Shown {
            count: stats.count,
            slide: stats.settling(animations),
            dark,
            hovered,
            fahrenheit,
            fan_drag: stats.fan_drag.map(|(index, level)| (index, (level * 1000.0) as u32)),
            fan_reveal: stats.fan_reveals(),
            scroll,
            room,
        };
        if self.menu_bar.stats_panel().is_some_and(|panel| panel.shown.as_ref() == Some(&shown) && panel.picture.is_some()) {
            return;
        }
        // Taken out to be drawn, the bar's other parts lending it what it shows.
        let Some(Popup::Stats(mut panel)) = self.menu_bar.popup.take() else {
            return;
        };
        let stats = &mut self.menu_bar.stats;
        let waits = text::icon_waits();
        match panel.view {
            View::Module(module) => {
                let apps = stats.sample.as_ref().map(|sample| sample.apps.clone()).unwrap_or_default();
                let line = (stats.slide(module, progress), module.history(&self.config));
                if let Some(mut content) = stats.content(module, &self.config, progress, address) {
                    for row in content.processes.iter_mut().flat_map(|(_, rows)| rows).filter(|row| apps.contains(&row.name)) {
                        let info = self.apps.info(&row.name).clone();
                        row.icon = info.icon_name.as_deref().and_then(|icon| self.dock_icon(icon, PROCESS_ICON, dark));
                        if let Some(name) = info.name.filter(|name| !name.is_empty()) {
                            row.name = name;
                        }
                    }
                    panel.draw(module, &content, &shown, line);
                }
            }
            View::Summary => panel.draw_summary(stats, &modules, &shown, (progress, &self.config)),
        }
        // As far as it scrolls, which drawing it found.
        let shown = Shown { scroll: panel.scroll, ..shown };
        panel.shown = (text::icon_waits() == waits).then_some(shown);
        self.menu_bar.popup = Some(Popup::Stats(panel));
    }

    /// Opens a panel under its place in the bar, or closes it if it is open.
    pub(crate) fn toggle_stats_panel(&mut self, view: View, anchor: Rectangle<i32, Logical>) {
        if self.stats_panel_view() == Some(view) {
            self.close_menu();
            return;
        }
        let width = self.bar_area().map_or(0, |area| area.size.w);
        self.menu_bar.show(Popup::Stats(Panel::new(view, Panel::under(anchor, width))));
        self.refresh_stats();
    }

    /// What the open panel shows.
    pub(crate) fn stats_panel_view(&self) -> Option<View> {
        self.menu_bar.stats_panel().map(|panel| panel.view)
    }

    /// The open panel on screen.
    pub(crate) fn stats_overlay(&self) -> Option<Overlay<'_>> {
        let output = self.bar_area()?;
        let panel = self.menu_bar.stats_panel()?;
        let picture = panel.picture.as_ref()?;
        Some(Overlay {
            id: &panel.id,
            rect: Rectangle::new(output.loc + Point::from((panel.x, MENU_BAR_HEIGHT + GAP_BELOW_BAR)), picture.size),
            glass: Some((Tier::Menu, MENU_RADIUS)),
            alpha: 1.0,
            fade: self.menu_bar.popup_fade(self.config.animations),
            picture,
        })
    }

    /// Where a point of the output is on the open panel, if it is on it.
    fn stats_local(&self, local: Point<i32, Logical>) -> Option<Point<i32, Logical>> {
        let panel = self.menu_bar.stats_panel()?;
        let at = local - Point::from((panel.x, MENU_BAR_HEIGHT + GAP_BELOW_BAR));
        Rectangle::new((0, 0).into(), panel.picture.as_ref()?.size).contains(at).then_some(at)
    }

    /// The wheel over the panel scrolls the part of it that scrolls. Returns whether it was
    /// over it.
    pub fn stats_scroll(&mut self, pos: Point<f64, Logical>, amount: f64) -> bool {
        let Some(local) = self.local(pos) else {
            return false;
        };
        if self.stats_local(local).is_none() {
            return false;
        }
        // It is kept within what there is to scroll when the panel is drawn next.
        if let Some(Popup::Stats(panel)) = &mut self.menu_bar.popup {
            panel.scroll += amount.round() as i32;
        }
        true
    }

    /// A press on the output, at `local`. Returns whether it was on the panel.
    pub(crate) fn stats_press(&mut self, local: Point<i32, Logical>) -> bool {
        let Some(at) = self.stats_local(local) else {
            return false;
        };
        let MenuBar { stats, popup, .. } = &mut self.menu_bar;
        if let Some(Popup::Stats(panel)) = popup {
            panel.pressed = panel.part_at(at);
            if let Some(Part::FanSpeed(index)) = panel.pressed {
                stats.fan_drag = Some((index, panel.fan_level(index, at)));
            }
        }
        true
    }

    pub(crate) fn stats_motion(&mut self, local: Point<i32, Logical>) {
        let at = self.stats_local(local);
        let MenuBar { stats, popup, .. } = &mut self.menu_bar;
        if let Some(Popup::Stats(panel)) = popup {
            panel.hovered = at.and_then(|at| panel.part_at(at));
            if let (Some(Part::FanSpeed(index)), Some(at)) = (panel.pressed, at) {
                stats.fan_drag = Some((index, panel.fan_level(index, at)));
            }
        }
    }

    /// Sets a fan as the panel asks: driven at `level`, or given back to its chip or set by
    /// hand at the speed it runs at.
    fn set_fan(&mut self, index: usize, level: Option<f64>) {
        let stats = &mut self.menu_bar.stats;
        let Some(fan) = stats.sample.as_mut().and_then(|sample| sample.fans.get_mut(index)) else {
            return;
        };
        let Some((pwm, duty, enable)) = fan.pwm.as_mut() else {
            return;
        };
        let path = pwm.display().to_string();
        let command = match level {
            Some(level) => {
                *duty = level;
                *enable = 1;
                fan_command("speed", &path, (level * 255.0).round() as u32)
            }
            None if *enable == 1 => {
                *enable = stats.automatic.get(pwm).copied().unwrap_or(FAN_AUTOMATIC);
                fan_command("mode", &path, u32::from(*enable))
            }
            None => {
                stats.automatic.insert(pwm.clone(), *enable);
                *enable = 1;
                *duty = duty.max(LEAST_FAN);
                fan_command("speed", &path, (*duty * 255.0).round() as u32)
            }
        };
        let manual = *enable == 1;
        if stats.fan_reveal.get(&index).is_none_or(|(shown, _)| *shown != manual) && fan.pwm.is_some() {
            stats.fan_reveal.insert(index, (manual, Instant::now()));
        }
        if stats.fan_helper.is_none() {
            stats.fan_helper = fan_helper();
        }
        if stats.fan_helper.as_ref().is_some_and(|helper| helper.send(command).is_err()) {
            stats.fan_helper = None;
        }
        // Drawn again at once as asked, the next reading saying whether it took.
        if let Some(panel) = self.menu_bar.stats_panel_mut() {
            panel.shown = None;
        }
    }

    pub(crate) fn stats_release(&mut self, local: Point<i32, Logical>) {
        let under = self.stats_local(local);
        let Some(panel) = self.menu_bar.stats_panel_mut() else {
            return;
        };
        let pressed = panel.pressed.take();
        if let Some(Part::FanSpeed(index)) = pressed {
            let level = self.menu_bar.stats.fan_drag.take().map(|(_, level)| level);
            self.set_fan(index, level);
            return;
        }
        let part = pressed.filter(|part| under.and_then(|at| panel.part_at(at)) == Some(*part));
        match part {
            Some(Part::FanMode(index)) => {
                self.set_fan(index, None);
                return;
            }
            Some(Part::FanSpeed(_)) => return,
            // The reading's own panel takes the place of them all's.
            Some(Part::Row(module)) => {
                let x = panel.x;
                self.menu_bar.show(Popup::Stats(Panel::new(View::Module(module), x)));
                self.refresh_stats();
                return;
            }
            Some(Part::Tasks) => config::spawn(TASKS_COMMAND),
            Some(Part::Settings) => config::spawn(&format!("NEKOLAND_SETTINGS_PAGE={SETTINGS_PAGE} nekoland-settings")),
            None => return,
        }
        self.close_menu();
    }
}

#[cfg(test)]
mod tests {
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
    fn drm_clients_are_read_from_fdinfo() {
        let fdinfo = "drm-driver:\ti915\ndrm-client-id:\t1149\ndrm-engine-render:\t2000 ns\ndrm-engine-video:\t500 ns\ndrm-engine-capacity-video:\t2\n";
        let (driver, client, engines) = parse_fdinfo(fdinfo).unwrap();
        assert_eq!((driver.as_str(), client.as_str()), ("i915", "i915 1149"));
        assert_eq!(engines, vec![("render".to_string(), 2000, 1, false), ("video".to_string(), 500, 2, false)]);
        // xe counts cycles, of all there were.
        let xe = "drm-driver:\txe\ndrm-client-id:\t7\ndrm-pdev:\t0000:00:02.0\ndrm-cycles-rcs:\t300\ndrm-total-cycles-rcs:\t1000\ndrm-engine-capacity-rcs:\t1\n";
        let (_, client, engines) = parse_fdinfo(xe).unwrap();
        assert_eq!((client.as_str(), engines), ("0000:00:02.0 7", vec![("rcs".to_string(), 300, 1000, true)]));
        assert_eq!(parse_fdinfo("drm-driver:\tamdgpu\ndrm-client-id:\t1\n").unwrap().2, vec![]);
        assert!(parse_fdinfo("pos:\t0\nflags:\t02\n").is_none());
    }

    #[test]
    fn gpu_processes_are_counted_by_the_engine_each_keeps_busiest() {
        let amd = |client: u32, gfx: u64, dec: u64| {
            let fdinfo = format!("drm-driver:\tamdgpu\ndrm-pdev:\t0000:03:00.0\ndrm-client-id:\t{client}\ndrm-engine-gfx:\t{gfx} ns\ndrm-engine-dec:\t{dec} ns\n");
            parse_fdinfo(&fdinfo).unwrap()
        };
        let intel = |render: u64| parse_fdinfo(&format!("drm-driver:\ti915\ndrm-client-id:\t5\ndrm-engine-render:\t{render} ns\n")).unwrap();
        let xe = |cycles: u64, total: u64| parse_fdinfo(&format!("drm-driver:\txe\ndrm-client-id:\t5\ndrm-cycles-rcs:\t{cycles}\ndrm-total-cycles-rcs:\t{total}\n")).unwrap();
        // Process 10 has two clients of AMD's; 20 and 30 share one of Intel's; 40 is on xe.
        let clients = |at: u64| -> Clients {
            let of = |pid: i32, (driver, client, engines): (String, String, Vec<Engine>)| ((pid, client), (driver, engines));
            HashMap::from([
                of(10, amd(1, at * 500_000_000, at * 100_000_000)),
                of(10, amd(2, at * 250_000_000, at * 1_600_000_000)),
                of(20, intel(at * 400_000_000)),
                of(30, intel(at * 400_000_000)),
                of(40, xe(at * 300, at * 1000)),
            ])
        };
        let (usage, mut busy) = drm_busy(&engine_readings(&clients(1)), &clients(2), 2.0);
        busy.sort_by_key(|(pid, _)| *pid);
        let near = |share: f64, wanted: f64| (share - wanted).abs() < 1e-9;
        // The client two processes share is counted once for the GPU, and for each of them.
        assert!(near(usage.unwrap(), 0.2));
        assert_eq!(busy.iter().map(|(pid, _)| *pid).collect::<Vec<_>>(), vec![10, 20, 30, 40]);
        // Decoding is the busiest of 10's: 0.05 and 0.8 of the time.
        assert!(near(busy[0].1, 0.85) && near(busy[1].1, 0.2) && near(busy[2].1, 0.2) && near(busy[3].1, 0.3));
        // A client not read before has nothing to count from, and no Intel means no figure.
        let (none, new) = drm_busy(&Engines::new(), &HashMap::from([((10, "a 1".to_string()), ("amdgpu".to_string(), amd(1, 5, 5).2))]), 2.0);
        assert_eq!((none, new), (None, Vec::new()));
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
        let mut laptop = rapl.clone();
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
