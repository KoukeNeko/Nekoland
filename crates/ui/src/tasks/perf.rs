//! 效能: the processor, the memory, the disks, the network and the GPU, each with its last
//! minute and what the machine says of it. The curves are the meters' own, so they are
//! whole however late the page is opened; the rest is read only while it shows.

use std::{
    cell::{OnceCell, RefCell},
    collections::{BTreeMap, HashSet},
    path::{Path, PathBuf},
    rc::Rc,
    time::{Duration, Instant},
};

use gtk::{glib, prelude::*};

use super::{curve, gpu::Gpu, proc, proc::Machine, rate_text, History, GAP, MARGIN};

/// How high the chosen device's curve is.
const GRAPH_HEIGHT: i32 = 190;
/// How wide the list of devices is.
const SIDE_WIDTH: i32 = 248;
/// How high each core's bar is, and how far they stand apart.
const CORE_HEIGHT: f64 = 30.0;
const CORE_GAP: f64 = 4.0;
/// A reading older than this is not one to work a rate out from: the page was not showing.
const STALE: Duration = Duration::from_secs(3);

const CPU: usize = 0;
const MEMORY: usize = 1;
const DISK: usize = 2;
const NETWORK: usize = 3;
const GPU: usize = 4;
/// The devices by the names `NEKOLAND_TASKS_PAGE` knows them by, and their titles.
const DEVICES: [(&str, &str); 5] = [
    ("cpu", "CPU"),
    ("memory", "記憶體"),
    ("disk", "磁碟"),
    ("network", "網路"),
    ("gpu", "GPU"),
];

/// What /proc/cpuinfo says of the processor.
#[derive(Clone, Debug, Default, PartialEq)]
struct Cpu {
    model: Option<String>,
    /// The cores' speed now, averaged.
    mhz: Option<f64>,
    /// Cores, as against the processors the kernel counts; 0 where it does not tell them apart.
    cores: usize,
    virtualization: Option<&'static str>,
}

fn parse_cpuinfo(cpuinfo: &str) -> Cpu {
    let mut cpu = Cpu::default();
    let (mut speeds, mut counted) = (0.0, 0);
    let mut cores = HashSet::new();
    let mut package = "";
    for line in cpuinfo.lines() {
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let value = value.trim();
        match key.trim() {
            "model name" if cpu.model.is_none() => cpu.model = Some(value.to_string()),
            "cpu MHz" => {
                if let Ok(speed) = value.parse::<f64>() {
                    speeds += speed;
                    counted += 1;
                }
            }
            "physical id" => package = value,
            "core id" => {
                cores.insert((package, value));
            }
            "flags" if cpu.virtualization.is_none() => {
                cpu.virtualization = value.split(' ').find_map(|flag| match flag {
                    "vmx" => Some("VT-x"),
                    "svm" => Some("AMD-V"),
                    _ => None,
                });
            }
            _ => {}
        }
    }
    cpu.mhz = (counted > 0).then(|| speeds / counted as f64);
    cpu.cores = cores.len();
    cpu
}

/// Each processor's time in use and in all, in clock ticks, from /proc/stat.
fn parse_cores(stat: &str) -> Vec<(u64, u64)> {
    stat.lines()
        .filter(|line| line.starts_with("cpu") && line.as_bytes().get(3).is_some_and(u8::is_ascii_digit))
        .map(|line| {
            // user, nice, system, idle, iowait, irq, softirq, steal
            let times: Vec<u64> = line
                .split_whitespace()
                .skip(1)
                .take(8)
                .filter_map(|time| time.parse().ok())
                .collect();
            let total: u64 = times.iter().sum();
            (total - times.get(3).unwrap_or(&0) - times.get(4).unwrap_or(&0), total)
        })
        .collect()
}

/// How much of the time between two readings each processor was in use, 0 to 1.
fn core_shares(now: &[(u64, u64)], then: &[(u64, u64)]) -> Vec<f64> {
    now.iter()
        .zip(then)
        .map(|(now, then)| {
            now.0.saturating_sub(then.0) as f64 / now.1.saturating_sub(then.1).max(1) as f64
        })
        .collect()
}

/// One of /proc/meminfo's amounts, in bytes.
fn meminfo(meminfo: &str, key: &str) -> Option<u64> {
    let value = meminfo.lines().find_map(|line| line.strip_prefix(key)?.strip_prefix(':'))?;
    Some(value.split_whitespace().next()?.parse::<u64>().ok()? * 1024)
}

/// Bytes read from, and written to, the disks `counts` says to count, from their sectors
/// of 512.
fn parse_disk_io(diskstats: &str, counts: impl Fn(&str) -> bool) -> (u64, u64) {
    diskstats
        .lines()
        .filter_map(|line| {
            let fields: Vec<&str> = line.split_whitespace().collect();
            let sectors = |index: usize| fields.get(index)?.parse::<u64>().ok();
            counts(fields.get(2)?).then(|| (sectors(5).unwrap_or(0) * 512, sectors(9).unwrap_or(0) * 512))
        })
        .fold((0, 0), |sum, disk| (sum.0 + disk.0, sum.1 + disk.1))
}

/// Bytes received, and sent, by every interface but the loopback.
fn parse_net_io(dev: &str) -> (u64, u64) {
    dev.lines()
        .filter_map(|line| line.split_once(':'))
        .filter(|(name, _)| name.trim() != "lo")
        .map(|(_, counters)| {
            let fields: Vec<u64> = counters
                .split_whitespace()
                .filter_map(|field| field.parse().ok())
                .collect();
            (*fields.first().unwrap_or(&0), *fields.get(8).unwrap_or(&0))
        })
        .fold((0, 0), |sum, interface| (sum.0 + interface.0, sum.1 + interface.1))
}

/// The interface the machine reaches the rest of the network through, from /proc/net/route.
fn default_interface(route: &str) -> Option<&str> {
    route.lines().skip(1).find_map(|line| {
        let mut fields = line.split_whitespace();
        let name = fields.next()?;
        (fields.next()? == "00000000").then_some(name)
    })
}

/// What is mounted at `/`, and its file system, from /proc/mounts; the last, as a later
/// mount covers an earlier one.
fn root_mount(mounts: &str) -> Option<(&str, &str)> {
    mounts.lines().rev().find_map(|line| {
        let mut fields = line.split(' ');
        let device = fields.next()?;
        (fields.next()? == "/").then_some((device, fields.next()?))
    })
}

/// The load averages, and how many threads there are, from /proc/loadavg.
fn parse_loadavg(loadavg: &str) -> Option<(String, u64)> {
    let fields: Vec<&str> = loadavg.split_whitespace().collect();
    let threads = fields.get(3)?.split_once('/')?.1.parse().ok()?;
    Some((fields[..3].join(" · "), threads))
}

/// The share of the last ten seconds something waited for memory, in percent, from
/// /proc/pressure/memory.
fn parse_pressure(pressure: &str) -> Option<f64> {
    let some = pressure.lines().find_map(|line| line.strip_prefix("some "))?;
    some.split(' ').find_map(|field| field.strip_prefix("avg10="))?.parse().ok()
}

/// A cache's size as sysfs writes it, `512K` or `30M`, in bytes.
fn cache_size(size: &str) -> Option<u64> {
    let (number, unit) = size.split_at(size.len().checked_sub(1)?);
    let unit = match unit {
        "K" => 1 << 10,
        "M" => 1 << 20,
        _ => return None,
    };
    Some(number.parse::<u64>().ok()? * unit)
}

/// Days, hours, minutes and seconds, as `4:03:12:47`.
fn clock_text(seconds: u64) -> String {
    format!(
        "{}:{:02}:{:02}:{:02}",
        seconds / 86_400,
        seconds / 3_600 % 24,
        seconds / 60 % 60,
        seconds % 60
    )
}

/// A link's speed, from megabits a second.
fn speed_text(mbps: u64) -> String {
    match mbps {
        0..=999 => format!("{mbps} Mbps"),
        _ if mbps.is_multiple_of(1000) => format!("{} Gbps", mbps / 1000),
        _ => format!("{:.1} Gbps", mbps as f64 / 1000.0),
    }
}

fn read(path: impl AsRef<Path>) -> String {
    std::fs::read_to_string(path).unwrap_or_default()
}

fn read_word(path: impl AsRef<Path>) -> Option<String> {
    let text = std::fs::read_to_string(path).ok()?;
    Some(text.trim().to_string()).filter(|word| !word.is_empty())
}

/// The second- and third-level caches, each counted once however many cores share it.
fn caches() -> Option<String> {
    let mut counted = HashSet::new();
    let mut levels: BTreeMap<String, u64> = BTreeMap::new();
    for cpu in std::fs::read_dir("/sys/devices/system/cpu").ok()?.flatten() {
        for index in std::fs::read_dir(cpu.path().join("cache")).into_iter().flatten().flatten() {
            let word = |file: &str| read_word(index.path().join(file));
            let (Some(level), Some(size), Some(shared)) = (word("level"), word("size"), word("shared_cpu_map")) else {
                continue;
            };
            if level != "1" && counted.insert((level.clone(), shared)) {
                *levels.entry(level).or_default() += cache_size(&size).unwrap_or(0);
            }
        }
    }
    let texts: Vec<String> = levels
        .iter()
        .map(|(level, size)| {
            format!(
                "L{level} {}",
                glib::format_size_full(*size, glib::FormatSizeFlags::IEC_UNITS)
            )
        })
        .collect();
    (!texts.is_empty()).then(|| texts.join(" · "))
}

/// A temperature a sensor in `folder` gives, in degrees: the sensors of a device are in its
/// folder, or in a folder named hwmon there.
fn sensor(folder: &Path) -> Option<f64> {
    let sensors = |folder: &Path| -> Vec<PathBuf> {
        std::fs::read_dir(folder)
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| {
                path.file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.starts_with("hwmon"))
            })
            .collect()
    };
    sensors(folder)
        .into_iter()
        .chain(sensors(&folder.join("hwmon")))
        .find_map(|sensor| read_word(sensor.join("temp1_input"))?.parse::<f64>().ok())
        .map(|milli| milli / 1000.0)
}

/// The processor's temperature, from the kernel's sensor for the whole of it.
fn cpu_temperature() -> Option<f64> {
    std::fs::read_dir("/sys/class/hwmon").ok()?.flatten().find_map(|sensor| {
        let name = read_word(sensor.path().join("name"))?;
        ["coretemp", "k10temp", "zenpower", "cpu_thermal"]
            .contains(&name.as_str())
            .then(|| read_word(sensor.path().join("temp1_input"))?.parse::<f64>().ok())
            .flatten()
            .map(|milli| milli / 1000.0)
    })
}

/// Bytes in use, and in all, on the file system at `/`.
fn root_space() -> Option<(u64, u64)> {
    let mut stat = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: the path is a C string, and `stat` is room for what statvfs writes, read
    // only once it has said that it wrote it.
    let stat = unsafe {
        if libc::statvfs(c"/".as_ptr(), stat.as_mut_ptr()) != 0 {
            return None;
        }
        stat.assume_init()
    };
    let block = stat.f_frsize as u64;
    Some(((stat.f_blocks as u64 - stat.f_bfree as u64) * block, stat.f_blocks as u64 * block))
}

/// The address this machine sends from on its way out, by asking where a socket to `to`
/// would send from; nothing is sent.
fn local_address(from: &str, to: &str) -> Option<String> {
    let socket = std::net::UdpSocket::bind(from).ok()?;
    socket.connect(to).ok()?;
    Some(socket.local_addr().ok()?.ip().to_string())
}

/// The disks themselves, not their partitions, loop devices or what is mapped over them.
fn is_disk(name: &str) -> bool {
    Path::new("/sys/block").join(name).join("device").exists()
}

/// The disk the system is on, and what it says of itself.
struct Disk {
    name: String,
    model: Option<String>,
    kind: Option<&'static str>,
}

impl Disk {
    /// The disk under what is mounted at `/`, or the only disk there is.
    fn system(root: Option<&str>) -> Option<Self> {
        let under_root = root.and_then(|device| {
            let path = std::fs::canonicalize(Path::new("/sys/class/block").join(device.strip_prefix("/dev/")?)).ok()?;
            // A partition's folder is in its disk's.
            let disk = if path.join("partition").exists() {
                path.parent()?
            } else {
                &path
            };
            Some(disk.file_name()?.to_str()?.to_string())
        });
        let mut disks = std::fs::read_dir("/sys/block")
            .ok()?
            .flatten()
            .filter_map(|entry| entry.file_name().into_string().ok())
            .filter(|name| is_disk(name));
        let name = under_root
            .filter(|name| is_disk(name))
            .or_else(|| disks.next().filter(|_| disks.next().is_none()))?;
        let folder = Path::new("/sys/block").join(&name);
        let kind = match (read_word(folder.join("queue/rotational")).as_deref(), name.starts_with("nvme")) {
            (Some("1"), _) => Some("HDD"),
            (Some("0"), true) => Some("SSD（NVMe）"),
            (Some("0"), false) => Some("SSD"),
            _ => None,
        };
        Some(Self {
            model: read_word(folder.join("device/model")),
            kind,
            name,
        })
    }
}

/// What two readings a second apart turn into rates.
#[derive(Clone, Default)]
struct Counters {
    cores: Vec<(u64, u64)>,
    /// Bytes read and written by the disks, and received and sent by the network.
    disk: (u64, u64),
    network: (u64, u64),
}

/// What the page shows, as last read.
#[derive(Default)]
struct Now {
    machine: Machine,
    gpu: Option<Gpu>,
    cpu: Cpu,
    counters: Counters,
    /// Bytes a second.
    disk: (f64, f64),
    network: (f64, f64),
    interface: Option<String>,
}

/// A title over a value, for each thing known of a device; what the machine does not say
/// is left out.
struct Facts {
    root: gtk::FlowBox,
    shown: RefCell<Vec<(&'static str, gtk::Label)>>,
}

impl Facts {
    fn new() -> Self {
        let root = gtk::FlowBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .homogeneous(true)
            .min_children_per_line(2)
            .max_children_per_line(4)
            .column_spacing(MARGIN as u32)
            .row_spacing(MARGIN as u32)
            .margin_top(GAP / 2)
            .valign(gtk::Align::Start)
            .css_classes(["tm-facts"])
            .build();
        Self {
            root,
            shown: RefCell::default(),
        }
    }

    fn show(&self, facts: Vec<(&'static str, Option<String>)>) {
        let facts: Vec<(&'static str, String)> = facts
            .into_iter()
            .filter_map(|(title, value)| Some((title, value?)))
            .collect();
        let mut shown = self.shown.borrow_mut();
        // Built again only when a fact comes or goes, as a sensor may.
        if !shown.iter().map(|(title, _)| *title).eq(facts.iter().map(|(title, _)| *title)) {
            self.root.remove_all();
            shown.clear();
            for (title, _) in &facts {
                let value = gtk::Label::builder()
                    .xalign(0.0)
                    .ellipsize(gtk::pango::EllipsizeMode::End)
                    .css_classes(["title-4", "numeric"])
                    .build();
                let fact = gtk::Box::new(gtk::Orientation::Vertical, 2);
                fact.append(
                    &gtk::Label::builder()
                        .label(*title)
                        .xalign(0.0)
                        .css_classes(["caption", "dim-label"])
                        .build(),
                );
                fact.append(&value);
                self.root
                    .append(&gtk::FlowBoxChild::builder().focusable(false).child(&fact).build());
                shown.push((title, value));
            }
        }
        for ((_, label), (_, value)) in shown.iter().zip(&facts) {
            label.set_label(value);
        }
    }
}

/// A device in the list, and its page once it has been chosen.
struct Device {
    row: gtk::ListBoxRow,
    title: gtk::Label,
    reading: gtk::Label,
    graph: gtk::DrawingArea,
    history: History,
    full: Option<f64>,
    detail: OnceCell<Detail>,
}

struct Detail {
    title: gtk::Label,
    /// What the device is called, the caption of its curve, and the amount at its top.
    name: gtk::Label,
    caption: gtk::Label,
    top: gtk::Label,
    graph: gtk::DrawingArea,
    facts: Facts,
}

pub struct Performance {
    pub root: gtk::Box,
    list: gtk::ListBox,
    stack: gtk::Stack,
    devices: Vec<Device>,
    /// Each processor's share in use, as the bars under the CPU's curve draw it.
    cores: Rc<RefCell<Vec<f64>>>,
    core_bars: gtk::DrawingArea,
    caches: Option<String>,
    disk: Option<Disk>,
    disks: usize,
    file_system: Option<String>,
    before: RefCell<Option<(Counters, Instant)>>,
    now: RefCell<Now>,
}

impl Performance {
    /// `curves` are the meters' histories and the amount at the top of each, in the order
    /// of DEVICES.
    pub fn new(curves: Vec<(History, Option<f64>)>) -> Rc<Self> {
        let list = gtk::ListBox::builder()
            .selection_mode(gtk::SelectionMode::Browse)
            .css_classes(["navigation-sidebar"])
            .build();
        let devices: Vec<Device> = curves
            .into_iter()
            .zip(DEVICES)
            .map(|((history, full), (_, name))| {
                let graph = curve(&history, full, 36, true);
                graph.set_content_width(64);
                let title = gtk::Label::builder()
                    .label(name)
                    .xalign(0.0)
                    .ellipsize(gtk::pango::EllipsizeMode::End)
                    .build();
                let reading = gtk::Label::builder()
                    .xalign(0.0)
                    .ellipsize(gtk::pango::EllipsizeMode::End)
                    .css_classes(["caption", "dim-label", "numeric"])
                    .build();
                let text = gtk::Box::builder()
                    .orientation(gtk::Orientation::Vertical)
                    .spacing(2)
                    .valign(gtk::Align::Center)
                    .build();
                text.append(&title);
                text.append(&reading);
                let line = gtk::Box::builder()
                    .spacing(GAP)
                    .margin_top(GAP)
                    .margin_bottom(GAP)
                    .build();
                line.append(&framed(&graph));
                line.append(&text);
                let row = gtk::ListBoxRow::builder().child(&line).build();
                list.append(&row);
                Device {
                    row,
                    title,
                    reading,
                    graph,
                    history,
                    full,
                    detail: OnceCell::new(),
                }
            })
            .collect();
        // Hidden until a reading says there is one.
        devices[GPU].row.set_visible(false);
        let (cores, core_bars) = Self::core_bars();

        let stack = gtk::Stack::builder().hexpand(true).build();
        let side = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .width_request(SIDE_WIDTH)
            .child(&list)
            .build();
        let root = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        root.append(&side);
        root.append(&gtk::Separator::new(gtk::Orientation::Vertical));
        root.append(&stack);

        let mounts = read("/proc/mounts");
        let root_mount = root_mount(&mounts);
        let performance = Rc::new(Self {
            root,
            list,
            stack,
            devices,
            cores,
            core_bars,
            caches: caches(),
            disk: Disk::system(root_mount.map(|(device, _)| device)),
            disks: std::fs::read_dir("/sys/block")
                .into_iter()
                .flatten()
                .flatten()
                .filter(|entry| entry.file_name().to_str().is_some_and(is_disk))
                .count(),
            file_system: root_mount.map(|(_, file_system)| file_system.to_string()),
            before: RefCell::new(None),
            now: RefCell::default(),
        });
        performance.list.connect_row_selected(glib::clone!(
            #[weak]
            performance,
            move |_, row| {
                if let Some(row) = row {
                    performance.choose(row.index() as usize);
                }
            }
        ));
        performance
    }

    /// The bars under the CPU's curve, one for each processor, and the shares they draw.
    fn core_bars() -> (Rc<RefCell<Vec<f64>>>, gtk::DrawingArea) {
        let cores: Rc<RefCell<Vec<f64>>> = Rc::default();
        let core_bars = gtk::DrawingArea::new();
        core_bars.set_draw_func(glib::clone!(
            #[strong]
            cores,
            move |bars, cr, width, _| {
                let cores = cores.borrow();
                let per_row = cores_per_row(cores.len());
                let wide = (width as f64 - CORE_GAP * (per_row - 1) as f64) / per_row as f64;
                let ink = bars.color();
                let (red, green, blue) = (ink.red().into(), ink.green().into(), ink.blue().into());
                for (index, share) in cores.iter().enumerate() {
                    let x = (index % per_row) as f64 * (wide + CORE_GAP);
                    let y = (index / per_row) as f64 * (CORE_HEIGHT + CORE_GAP);
                    let used = CORE_HEIGHT * share.clamp(0.0, 1.0);
                    for (top, height, opacity) in [(y, CORE_HEIGHT, 0.1), (y + CORE_HEIGHT - used, used, 0.55)] {
                        cr.set_source_rgba(red, green, blue, ink.alpha() as f64 * opacity);
                        cr.rectangle(x, top, wide, height);
                        // A failed fill leaves the bar out, with nothing better to show.
                        let _ = cr.fill();
                    }
                }
            }
        ));
        (cores, core_bars)
    }

    /// Chooses the device `NEKOLAND_TASKS_PAGE` names after the page; the CPU otherwise.
    pub fn choose_named(&self, name: &str) {
        let index = DEVICES.iter().position(|(known, _)| *known == name).unwrap_or(CPU);
        self.list.select_row(Some(&self.devices[index].row));
    }

    fn choose(&self, index: usize) {
        let name = index.to_string();
        self.devices[index].detail.get_or_init(|| {
            let device = &self.devices[index];
            let title = gtk::Label::builder()
                .xalign(0.0)
                .hexpand(true)
                .css_classes(["title-2"])
                .build();
            let name_label = gtk::Label::builder()
                .xalign(1.0)
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .css_classes(["dim-label"])
                .build();
            let heading = gtk::Box::new(gtk::Orientation::Horizontal, MARGIN);
            heading.append(&title);
            heading.append(&name_label);
            let caption = gtk::Label::builder()
                .xalign(0.0)
                .hexpand(true)
                .css_classes(["caption", "dim-label"])
                .build();
            let top = gtk::Label::builder()
                .css_classes(["caption", "dim-label", "numeric"])
                .build();
            let axis = gtk::Box::new(gtk::Orientation::Horizontal, MARGIN);
            axis.append(&caption);
            axis.append(&top);
            let facts = Facts::new();
            let page = gtk::Box::builder()
                .orientation(gtk::Orientation::Vertical)
                .spacing(GAP)
                .margin_top(MARGIN)
                .margin_bottom(MARGIN)
                .margin_start(MARGIN)
                .margin_end(MARGIN)
                .build();
            page.append(&heading);
            page.append(&axis);
            let graph = curve(&device.history, device.full, GRAPH_HEIGHT, true);
            page.append(&framed(&graph));
            if index == CPU {
                page.append(&self.core_bars);
            }
            page.append(&facts.root);
            self.stack.add_named(
                &gtk::ScrolledWindow::builder()
                    .hscrollbar_policy(gtk::PolicyType::Never)
                    .child(&page)
                    .build(),
                Some(&name),
            );
            Detail {
                title,
                name: name_label,
                caption,
                top,
                graph,
                facts,
            }
        });
        self.stack.set_visible_child_name(&name);
        self.show();
    }

    /// Reads what only this page shows, and shows it with the machine's and the GPU's
    /// readings.
    pub fn refresh(&self, machine: &Machine, gpu: Option<&Gpu>) {
        let counters = Counters {
            cores: parse_cores(&read("/proc/stat")),
            disk: parse_disk_io(&read("/proc/diskstats"), is_disk),
            network: parse_net_io(&read("/proc/net/dev")),
        };
        let at = Instant::now();
        let before = self.before.replace(Some((counters.clone(), at)));
        {
            let mut now = self.now.borrow_mut();
            match before.filter(|(_, then)| at.duration_since(*then) < STALE) {
                Some((before, then)) => {
                    let seconds = at.duration_since(then).as_secs_f64().max(0.001);
                    let rate = |now: u64, then: u64| now.saturating_sub(then) as f64 / seconds;
                    now.disk = (rate(counters.disk.0, before.disk.0), rate(counters.disk.1, before.disk.1));
                    now.network = (
                        rate(counters.network.0, before.network.0),
                        rate(counters.network.1, before.network.1),
                    );
                    self.cores.replace(core_shares(&counters.cores, &before.cores));
                }
                None => (now.disk, now.network) = ((0.0, 0.0), (0.0, 0.0)),
            }
            now.machine = machine.clone();
            now.gpu = gpu.cloned();
            now.cpu = parse_cpuinfo(&read("/proc/cpuinfo"));
            now.interface = default_interface(&read("/proc/net/route")).map(String::from);
            now.counters = counters;
        }
        self.show();
    }

    /// Each device's line in the list, and the page of the one chosen.
    fn show(&self) {
        let now = self.now.borrow();
        let chosen = self.list.selected_row().map(|row| row.index() as usize);
        let page = |index: usize| self.devices[index].detail.get().filter(|_| chosen == Some(index));
        // The curves are the meters', which do not know of these drawings of them.
        for device in &self.devices {
            device.graph.queue_draw();
            if let Some(detail) = device.detail.get() {
                detail.graph.queue_draw();
            }
        }
        self.show_cpu(&now, page(CPU));
        self.show_memory(&now, page(MEMORY));
        self.show_disk(&now, page(DISK));
        self.show_network(&now, page(NETWORK));
        self.show_gpu(&now, page(GPU));
    }

    /// The latest reading of the device at `index`.
    fn last(&self, index: usize) -> f64 {
        self.devices[index].history.borrow().back().copied().unwrap_or(0.0)
    }

    /// The highest reading the device at `index` has in its curve, and 1 at least.
    fn peak(&self, index: usize) -> f64 {
        self.devices[index].history.borrow().iter().copied().fold(1.0, f64::max)
    }

    /// The CPU's line in the list, and its page when it is the one chosen.
    fn show_cpu(&self, now: &Now, page: Option<&Detail>) {
        let machine = &now.machine;
        let speed = now.cpu.mhz.map(|mhz| format!("{:.2} GHz", mhz / 1000.0));
        let line: Vec<String> =
            [Some(format!("{:.0}%", self.last(CPU))), speed.clone()].into_iter().flatten().collect();
        self.devices[CPU].reading.set_label(&line.join(" · "));
        if let Some(detail) = page {
            detail.title.set_label("CPU");
            detail.name.set_label(now.cpu.model.as_deref().unwrap_or_default());
            detail.caption.set_label("60 秒內的使用率");
            detail.top.set_label("100%");
            let rows = now.counters.cores.len().div_ceil(cores_per_row(now.counters.cores.len()));
            self.core_bars
                .set_content_height((rows as f64 * (CORE_HEIGHT + CORE_GAP) - CORE_GAP).max(0.0) as i32);
            self.core_bars.queue_draw();
            let load = parse_loadavg(&read("/proc/loadavg"));
            let processes = std::fs::read_dir("/proc").map(|entries| {
                entries
                    .flatten()
                    .filter(|entry| entry.file_name().to_str().is_some_and(|name| name.parse::<u32>().is_ok()))
                    .count()
            });
            detail.facts.show(vec![
                ("使用率", Some(format!("{:.0}%", self.last(CPU)))),
                ("速度", speed),
                ("處理程序", processes.ok().map(|count| count.to_string())),
                ("執行緒", load.as_ref().map(|(_, threads)| threads.to_string())),
                ("運作時間", proc::uptime().map(clock_text)),
                ("平均負載", load.map(|(load, _)| load)),
                ("溫度", cpu_temperature().map(|degrees| format!("{degrees:.0} °C"))),
                ("核心", (now.cpu.cores > 0).then(|| now.cpu.cores.to_string())),
                ("邏輯處理器", Some(machine.cores.to_string())),
                ("快取", self.caches.clone()),
                ("虛擬化", now.cpu.virtualization.map(String::from)),
            ]);
        }
    }

    /// The memory's line in the list, and its page when it is the one chosen.
    fn show_memory(&self, now: &Now, page: Option<&Detail>) {
        let size = |bytes: u64| Some(glib::format_size(bytes).to_string());
        let machine = &now.machine;
        let used = machine.memory_total.saturating_sub(machine.memory_available);
        self.devices[MEMORY]
            .reading
            .set_label(&format!("{}（{:.0}%）", glib::format_size(used), self.last(MEMORY)));
        if let Some(detail) = page {
            let text = read("/proc/meminfo");
            let amount = |key: &str| meminfo(&text, key);
            let pair = |used: u64, total: u64| format!("{} / {}", glib::format_size(used), glib::format_size(total));
            detail.title.set_label("記憶體");
            detail.name.set_label(&glib::format_size(machine.memory_total));
            detail.caption.set_label("60 秒內的使用量");
            detail.top.set_label(&glib::format_size(machine.memory_total));
            detail.facts.show(vec![
                ("使用中", size(used)),
                ("可用", size(machine.memory_available)),
                (
                    "快取",
                    amount("Cached").map(|cached| glib::format_size(cached + amount("SReclaimable").unwrap_or(0)).to_string()),
                ),
                (
                    "交換",
                    amount("SwapTotal")
                        .filter(|total| *total > 0)
                        .map(|total| pair(total.saturating_sub(amount("SwapFree").unwrap_or(0)), total)),
                ),
                ("緩衝區", amount("Buffers").and_then(size)),
                ("共享", amount("Shmem").and_then(size)),
                (
                    "已認可",
                    amount("Committed_AS")
                        .zip(amount("CommitLimit"))
                        .map(|(committed, limit)| pair(committed, limit)),
                ),
                (
                    "壓力（10 秒）",
                    parse_pressure(&read("/proc/pressure/memory")).map(|share| format!("{share:.1}%")),
                ),
            ]);
        }
    }

    /// The disk's line in the list, and its page when it is the one chosen.
    fn show_disk(&self, now: &Now, page: Option<&Detail>) {
        let disk_title = match &self.disk {
            Some(disk) => format!("磁碟（{}）", disk.name),
            None => "磁碟".to_string(),
        };
        let kind = self.disk.as_ref().and_then(|disk| disk.kind);
        let line: Vec<String> =
            [kind.map(String::from), Some(rate_text(self.last(DISK)))].into_iter().flatten().collect();
        self.devices[DISK].title.set_label(&disk_title);
        self.devices[DISK].reading.set_label(&line.join(" · "));
        if let Some(detail) = page {
            detail.title.set_label(&disk_title);
            detail
                .name
                .set_label(self.disk.as_ref().and_then(|disk| disk.model.as_deref()).unwrap_or_default());
            // The curve is of every disk, as the meter's is.
            detail.caption.set_label(&if self.disks > 1 {
                format!("60 秒內的讀寫（{} 個磁碟合計）", self.disks)
            } else {
                "60 秒內的讀寫".to_string()
            });
            detail.top.set_label(&rate_text(self.peak(DISK)));
            let temperature = self
                .disk
                .as_ref()
                .and_then(|disk| sensor(&Path::new("/sys/block").join(&disk.name).join("device")));
            detail.facts.show(vec![
                ("讀取", Some(rate_text(now.disk.0))),
                ("寫入", Some(rate_text(now.disk.1))),
                (
                    "已使用",
                    root_space().map(|(used, total)| format!("{} / {}", glib::format_size(used), glib::format_size(total))),
                ),
                ("溫度", temperature.map(|degrees| format!("{degrees:.0} °C"))),
                ("類型", kind.map(String::from)),
                ("掛載點", Some("/".to_string())),
                ("檔案系統", self.file_system.clone()),
            ]);
        }
    }

    /// The network's line in the list, and its page when it is the one chosen.
    fn show_network(&self, now: &Now, page: Option<&Detail>) {
        let size = |bytes: u64| Some(glib::format_size(bytes).to_string());
        let folder = now.interface.as_ref().map(|name| Path::new("/sys/class/net").join(name));
        let network_title = match (&now.interface, &folder) {
            (Some(name), Some(folder)) if folder.join("wireless").exists() => format!("Wi-Fi（{name}）"),
            (Some(name), Some(folder)) if read_word(folder.join("type")).as_deref() == Some("1") => {
                format!("乙太網路（{name}）")
            }
            (Some(name), _) => format!("網路（{name}）"),
            _ => "網路".to_string(),
        };
        self.devices[NETWORK].title.set_label(&network_title);
        self.devices[NETWORK]
            .reading
            .set_label(&format!("↓ {} ↑ {}", rate_text(now.network.0), rate_text(now.network.1)));
        if let Some(detail) = page {
            let word = |file: &str| folder.as_ref().and_then(|folder| read_word(folder.join(file)));
            detail.title.set_label(&network_title);
            detail.caption.set_label("60 秒內的傳輸");
            detail.top.set_label(&rate_text(self.peak(NETWORK)));
            detail.facts.show(vec![
                ("接收", Some(rate_text(now.network.0))),
                ("傳送", Some(rate_text(now.network.1))),
                ("已接收", size(now.counters.network.0)),
                ("已傳送", size(now.counters.network.1)),
                ("IPv4", local_address("0.0.0.0:0", "192.0.2.1:9")),
                ("IPv6", local_address("[::]:0", "[2001:db8::1]:9")),
                ("MAC", word("address")),
                (
                    "連線速度",
                    word("speed").and_then(|speed| speed.parse::<u64>().ok()).map(speed_text),
                ),
            ]);
        }
    }

    /// The GPU's line in the list, shown once a reading finds one, and its page when it is
    /// the one chosen.
    fn show_gpu(&self, now: &Now, page: Option<&Detail>) {
        self.devices[GPU].row.set_visible(now.gpu.is_some());
        let Some(gpu) = &now.gpu else { return };
        let percent = |share: f64| format!("{:.0}%", share * 100.0);
        let temperature = gpu.temperature.map(|degrees| format!("{degrees:.0} °C"));
        let line: Vec<String> = [Some(percent(gpu.usage)), temperature.clone()].into_iter().flatten().collect();
        self.devices[GPU].reading.set_label(&line.join(" · "));
        if let Some(detail) = page {
            detail.title.set_label("GPU");
            detail.name.set_label(&gpu.name);
            detail.caption.set_label("60 秒內的使用率");
            detail.top.set_label("100%");
            detail.facts.show(vec![
                ("使用率", Some(percent(gpu.usage))),
                (
                    "顯示記憶體",
                    gpu.memory
                        .map(|(used, total)| format!("{} / {}", glib::format_size(used as u64), glib::format_size(total as u64))),
                ),
                ("溫度", temperature),
                (
                    "功耗",
                    gpu.power.map(|power| match gpu.power_limit {
                        Some(limit) => format!("{power:.0} / {limit:.0} W"),
                        None => format!("{power:.0} W"),
                    }),
                ),
                ("核心時脈", gpu.clocks.map(|(core, _)| format!("{core:.0} MHz"))),
                ("記憶體時脈", gpu.clocks.map(|(_, memory)| format!("{memory:.0} MHz"))),
                ("風扇", gpu.fan.map(percent)),
                (
                    "編碼 · 解碼",
                    gpu.video
                        .map(|(encoder, decoder)| format!("{} · {}", percent(encoder), percent(decoder))),
                ),
                ("記憶體控制器", gpu.memory_load.map(percent)),
                (
                    "PCIe",
                    gpu.pcie
                        .map(|(generation, width)| format!("第 {generation} 代 ×{width}")),
                ),
            ]);
        }
    }
}

/// How many of the processors' bars go in a row: eight at most, sixteen on a machine with
/// many, and the rows as even as they come, so that twenty are 7, 7 and 6.
fn cores_per_row(cores: usize) -> usize {
    let most = if cores > 32 { 16 } else { 8 };
    cores.div_ceil(cores.div_ceil(most).max(1)).max(1)
}

/// A curve in the frame the theme draws.
fn framed(graph: &gtk::DrawingArea) -> gtk::Frame {
    gtk::Frame::builder()
        .child(graph)
        .valign(gtk::Align::Center)
        .overflow(gtk::Overflow::Hidden)
        .build()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_processors_bars_go_in_even_rows() {
        let per_row = [20, 8, 12, 64, 0].map(cores_per_row);
        assert_eq!(per_row, [7, 8, 6, 16, 1]);
    }

    #[test]
    fn the_processor_is_read_from_cpuinfo() {
        let cpuinfo = "processor\t: 0\nmodel name\t: Example CPU\ncpu MHz\t\t: 3000.000\nphysical id\t: 0\ncore id\t\t: 0\nflags\t\t: fpu vmx sse\n\n\
                       processor\t: 1\nmodel name\t: Example CPU\ncpu MHz\t\t: 4000.000\nphysical id\t: 0\ncore id\t\t: 0\nflags\t\t: fpu vmx sse\n\n\
                       processor\t: 2\nmodel name\t: Example CPU\ncpu MHz\t\t: 5000.000\nphysical id\t: 0\ncore id\t\t: 1\nflags\t\t: fpu vmx sse\n";
        assert_eq!(
            parse_cpuinfo(cpuinfo),
            Cpu {
                model: Some("Example CPU".into()),
                mhz: Some(4000.0),
                cores: 2,
                virtualization: Some("VT-x"),
            }
        );
        // An ARM board's says none of it.
        assert_eq!(parse_cpuinfo("processor\t: 0\nBogoMIPS\t: 108.00\n"), Cpu::default());
    }

    #[test]
    fn each_processors_share_is_worked_out_from_two_readings() {
        let then = parse_cores("cpu  20 0 0 180 0 0 0 0\ncpu0 10 0 0 90 0 0 0 0\ncpu1 10 0 0 90 0 0 0 0\nintr 5\n");
        let now = parse_cores("cpu  95 0 0 305 0 0 0 0\ncpu0 60 0 0 140 0 0 0 0\ncpu1 35 0 0 165 0 0 0 0\n");
        assert_eq!(then, [(10, 100), (10, 100)]);
        assert_eq!(core_shares(&now, &then), [0.5, 0.25]);
    }

    #[test]
    fn counters_are_told_apart_by_direction() {
        let disks = "   8       0 sda 10 0 4 0 5 0 6 0 0 0 0\n   8       1 sda1 10 0 4 0 5 0 6 0 0 0 0\n 259       0 nvme0n1 1 0 2 0 1 0 8 0\n";
        assert_eq!(parse_disk_io(disks, |name| !name.ends_with('1') || name == "nvme0n1"), (6 * 512, 14 * 512));
        let dev = "Inter-|   Receive\n face |bytes\n    lo: 999 1 0 0 0 0 0 0 999 1 0 0 0 0 0 0\n  eth0: 100 1 0 0 0 0 0 0 40 1 0 0 0 0 0 0\n wlan0: 7 1 0 0 0 0 0 0 3 1 0 0 0 0 0 0\n";
        assert_eq!(parse_net_io(dev), (107, 43));
    }

    #[test]
    fn the_way_out_and_the_root_are_found() {
        let route = "Iface\tDestination\tGateway \tFlags\neth0\t00F017AC\t00000000\t0001\nwlan0\t00000000\t01F017AC\t0003\n";
        assert_eq!(default_interface(route), Some("wlan0"));
        assert_eq!(default_interface("Iface\tDestination\n"), None);
        let mounts = "rootfs / rootfs rw 0 0\nproc /proc proc rw 0 0\n/dev/nvme0n1p2 / ext4 rw,relatime 0 0\n";
        assert_eq!(root_mount(mounts), Some(("/dev/nvme0n1p2", "ext4")));
    }

    #[test]
    fn the_small_files_are_read() {
        let memory = "MemTotal:       16000000 kB\nCached:          4000000 kB\nSwapCached:            8 kB\n";
        assert_eq!(meminfo(memory, "Cached"), Some(4_000_000 * 1024));
        assert_eq!(meminfo(memory, "Swap"), None);
        assert_eq!(
            parse_loadavg("2.14 1.80 1.52 3/4180 91234\n"),
            Some(("2.14 · 1.80 · 1.52".to_string(), 4180))
        );
        let pressure = "some avg10=0.54 avg60=0.15 avg300=0.08 total=1121564\nfull avg10=0.10 avg60=0.15 avg300=0.08 total=1\n";
        assert_eq!(parse_pressure(pressure), Some(0.54));
        assert_eq!((cache_size("1280K"), cache_size("30M"), cache_size("")), (Some(1280 << 10), Some(30 << 20), None));
    }

    #[test]
    fn times_and_speeds_are_written_out() {
        assert_eq!(clock_text(4 * 86_400 + 3 * 3_600 + 12 * 60 + 47), "4:03:12:47");
        assert_eq!(
            (speed_text(100), speed_text(2500), speed_text(10_000)),
            ("100 Mbps".to_string(), "2.5 Gbps".to_string(), "10 Gbps".to_string())
        );
    }
}
