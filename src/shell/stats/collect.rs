use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::mpsc::{self, Receiver},
    time::{Duration, Instant},
};

use common::{gpu, proc};

use super::*;

// Reading, on the thread.

/// Counters that two readings turn into rates.
#[derive(Default)]
pub(super) struct Before {
    /// Each `cpu` line of /proc/stat: in use by programs, by the kernel, idle, and in all.
    pub(super) cpu: Vec<[u64; 4]>,
    pub(super) disk: Option<(u64, u64)>,
    pub(super) net: Option<(String, u64, u64)>,
    pub(super) ticks: HashMap<i32, u64>,
    pub(super) io: HashMap<i32, u64>,
    /// Each socket's bytes sent and received, by its addresses.
    pub(super) sockets: HashMap<String, (u64, u64)>,
    /// Each DRM client's reading of each engine, by its process.
    pub(super) engines: gpu::Engines,
    /// What lists the GPU's processes while its panel is open, where fdinfo does not: under
    /// WSL Windows' counters, else NVIDIA's own monitor.
    pub(super) gpu_host: Host,
    pub(super) pmon: Pmon,
    pub(super) nvidia: Nvidia,
    pub(super) public_ip: Option<(Instant, String, Option<(String, String)>)>,
    /// When each module, the processes and the sockets were read last.
    pub(super) at: HashMap<Module, Option<Instant>>,
    pub(super) processes_at: Option<Instant>,
    pub(super) sockets_at: Option<Instant>,
    pub(super) host: Host,
}

/// The seconds since `at`, which becomes now.
pub(super) fn lap(at: &mut Option<Instant>) -> Option<f64> {
    let now = Instant::now();
    at.replace(now).map(|then| now.duration_since(then).as_secs_f64())
}

pub(super) fn read(path: impl AsRef<Path>) -> String {
    std::fs::read_to_string(path).unwrap_or_default()
}

pub(super) fn read_number(path: impl AsRef<Path>) -> Option<f64> {
    read(path).trim().parse().ok()
}

/// Each `cpu` line's times: user and nice, system, irq and softirq, idle and iowait, all.
pub(super) fn parse_cpu_times(stat: &str) -> Vec<[u64; 4]> {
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
pub(super) fn cpu_share(before: &[u64; 4], now: &[u64; 4]) -> (f64, f64, f64) {
    let total = now[3].saturating_sub(before[3]) as f64;
    if total <= 0.0 {
        return (0.0, 0.0, 0.0);
    }
    let part = |index: usize| now[index].saturating_sub(before[index]) as f64 / total;
    ((1.0 - part(2)).clamp(0.0, 1.0), part(0), part(1))
}

/// Each core's clock in MHz as cpufreq has it, a policy a core, in the cores' order.
pub(super) fn read_clocks(cpufreq: &Path) -> Vec<f64> {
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
pub(super) fn read_cpu(before: &mut Before, temperatures: &[(String, f64)], rapl: &[(String, f64)], clocks: Vec<f64>) -> Option<Cpu> {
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
pub(super) fn meminfo_bytes(meminfo: &str, key: &str) -> f64 {
    meminfo
        .lines()
        .find_map(|line| line.strip_prefix(key)?.strip_prefix(':'))
        .and_then(|value| value.split_whitespace().next()?.parse::<f64>().ok())
        .unwrap_or(0.0)
        * 1024.0
}

pub(super) fn read_ram() -> Option<Ram> {
    parse_ram(&read("/proc/meminfo"), &read("/proc/pressure/memory"))
}

/// The memory as /proc/meminfo counts it, with /proc/pressure/memory's ten seconds.
pub(super) fn parse_ram(meminfo: &str, pressure: &str) -> Option<Ram> {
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
pub(super) fn parse_disk_sectors(diskstats: &str, is_disk: impl Fn(&str) -> bool) -> (u64, u64) {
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
pub(super) fn room(mount: &str) -> Option<(f64, f64)> {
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
pub(super) fn read_disk(before: &mut Before, elapsed: Option<f64>, mount: &str) -> Option<Disk> {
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
pub(super) fn parse_mounts(mounts: &str) -> Vec<(&str, String)> {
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
pub(super) fn disk_of(device: &Path) -> Option<String> {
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
pub(super) fn read_drives(sensors: &Path) -> Vec<Drive> {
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
            let temperature = drive_temperature(&block.join("device")).or_else(|| smart.as_ref().and_then(|smart| smart.temperature));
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
pub(super) fn parse_host_mounts(mounts: &str) -> Vec<&str> {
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
pub(super) fn drive_temperature(device: &Path) -> Option<f64> {
    [device.to_path_buf(), device.join("hwmon")].into_iter().find_map(|parent| {
        std::fs::read_dir(parent).ok()?.flatten().find_map(|entry| {
            let is_hwmon = entry.file_name().to_str().is_some_and(|name| name.starts_with("hwmon"));
            read_number(entry.path().join("temp1_input")).filter(|milli| is_hwmon && *milli > 0.0).map(|milli| milli / 1000.0)
        })
    })
}

/// smartctl's JSON for one disk, where it has an answer of the disk's.
pub(super) fn parse_smart(json: &str) -> Option<Smart> {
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
pub(super) fn parse_rapl(published: &str) -> Vec<(String, f64)> {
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
pub(super) fn battery_power() -> Option<f64> {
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
pub(super) fn power_of(rapl: &[(String, f64)], battery: Option<f64>, cpu_limit: Option<f64>, gpu: Option<&Gpu>) -> Option<Power> {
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
pub(super) fn default_interface(route: &str) -> Option<String> {
    route.lines().skip(1).find_map(|line| {
        let mut fields = line.split_whitespace();
        let interface = fields.next()?;
        (fields.next()? == "00000000").then(|| interface.to_string())
    })
}

/// Where the default route out of `interface` goes, from /proc/net/route, which writes an
/// address as the machine holds it: its bytes backwards.
pub(super) fn default_gateway(route: &str, interface: &str) -> Option<String> {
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
pub(super) fn first_nameserver(resolv: &str) -> Option<String> {
    resolv.lines().find_map(|line| line.strip_prefix("nameserver")?.split_whitespace().next().map(str::to_string))
}

/// The interface named, or the default route's without one.
pub(super) fn read_network(before: &mut Before, elapsed: Option<f64>, named: &str) -> Option<Net> {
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

/// Every GPU that has a busy figure: AMD's, NVIDIA's, then Intel's, the discrete ones first;
/// and how busy each process that says so in fdinfo keeps one, from 0 to 1.
pub(super) fn read_gpus(before: &mut Before, elapsed: Option<f64>, every: u32) -> (Vec<Gpu>, Vec<(i32, f64)>) {
    let mut gpus: Vec<Gpu> = read_discrete(before, every).into_iter().collect();
    let (others, by_process) = gpu::read_drm(&mut before.engines, elapsed.unwrap_or(0.0));
    gpus.extend(others);
    (gpus, by_process)
}

/// What a chip is called among the temperatures, by its hwmon name.
pub(super) fn chip_name(name: &str) -> String {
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
pub(super) fn voltage_name(chip: &str, board: &str, index: u32) -> Option<(&'static str, f64)> {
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
pub(super) fn numbered(found: &[(String, f64)], name: &str) -> String {
    let same = found.iter().filter(|(found, _)| found.starts_with(name)).count();
    if same == 0 { name.to_string() } else { format!("{name} {}", same + 1) }
}

/// The thermal zones' temperatures by what they are of, for a machine whose chips are not
/// in hwmon, as many an ARM board's are not.
pub(super) fn read_thermal_zones(thermal: &Path) -> Vec<(String, f64)> {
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
pub(super) fn read_battery(supplies: &Path) -> Option<Battery> {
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
pub(super) fn read_sensors(hwmon: &Path) -> (Vec<(String, f64)>, Vec<Fan>, Vec<(String, f64)>, Vec<(String, f64)>, Vec<(String, Vec<(String, f64)>)>) {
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
pub(super) const HOST_COUNTERS: [&str; 4] = [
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
pub(super) const HOST_GPU_COUNTERS: [&str; 4] = [
    r"\GPU Engine(*engtype_3D)\Utilization Percentage",
    r"\GPU Engine(*engtype_VideoDecode)\Utilization Percentage",
    r"\GPU Engine(*engtype_VideoEncode)\Utilization Percentage",
    r"\Process(*)\ID Process",
];
/// The seconds between the host's readings, and where its typeperf is when it is not on the path.
pub(super) const HOST_EVERY: &str = "2";
pub(super) const HOST_TYPEPERF: &str = "/mnt/c/Windows/System32/typeperf.exe";

/// What the host's counters said last: RAPL's domains in watts, as `parse_rapl` names them,
/// each thermal zone in °C, each core's clock in MHz, and each process that keeps a GPU busy,
/// by name, with its busiest engine in percent.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct HostReading {
    pub(super) rapl: Vec<(String, f64)>,
    pub(super) zones: Vec<(String, f64)>,
    pub(super) clocks: Vec<f64>,
    pub(super) gpu: Vec<(String, f64)>,
}

/// typeperf's first line: the counters' paths, a column each, without the machine's name.
pub(super) fn parse_host_columns(line: &str) -> Option<Vec<String>> {
    let columns = line.strip_prefix("\"(PDH-CSV")?.split("\",\"").skip(1);
    Some(columns.map(|path| path.trim_end_matches('"').trim_start_matches('\\').split_once('\\').map_or("", |(_, counter)| counter).to_string()).collect())
}

/// One of typeperf's lines of readings, by the `columns` its first line named.
pub(super) fn parse_host_row(columns: &[String], line: &str) -> Option<HostReading> {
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
pub(super) fn is_wsl() -> bool {
    std::env::var_os("WSL_DISTRO_NAME").is_some()
        || ["WSLInterop", "WSLInterop-late"].iter().any(|name| Path::new("/proc/sys/fs/binfmt_misc").join(name).exists())
}

/// A program kept running that writes a line now and then, read here without waiting for one.
#[derive(Default)]
pub(super) struct Helper {
    pub(super) child: Option<Child>,
    /// Whether it was started since it was last wanted, so that one that ends is not started
    /// over and over.
    pub(super) tried: bool,
    /// What was read of a line not yet whole.
    pub(super) pending: Vec<u8>,
}

impl Helper {
    /// Starts the first of `programs` there is, with `args`, when `wanted`, and stops it when not.
    pub(super) fn keep(&mut self, wanted: bool, programs: &[&str], args: &[&str]) {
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
    pub(super) fn poll(&mut self) -> (Vec<String>, bool) {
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
    pub(super) fn lines(&mut self, bytes: &[u8]) -> Vec<String> {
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
pub(super) struct Host {
    pub(super) wsl: Option<bool>,
    pub(super) helper: Helper,
    /// The columns the first line named.
    pub(super) columns: Vec<String>,
    /// Each zone's first reading, and the zones that have read anything else since: a board
    /// without a zone of its own gives one that never moves, which is no temperature.
    pub(super) first: HashMap<String, f64>,
    pub(super) moved: HashSet<String>,
    pub(super) reading: HostReading,
}

impl Host {
    /// Starts `counters` when `wanted` and stops them when not.
    pub(super) fn keep(&mut self, wanted: bool, counters: &[&str]) {
        if !wanted {
            self.helper.keep(false, &[], &[]);
            *self = Self { wsl: self.wsl, ..Default::default() };
        } else if *self.wsl.get_or_insert_with(is_wsl) {
            self.helper.keep(true, &["typeperf.exe", HOST_TYPEPERF], &[counters, &["-si", HOST_EVERY][..]].concat());
        }
    }

    /// Takes in what the counters wrote since the last time.
    pub(super) fn poll(&mut self) {
        let (lines, ended) = self.helper.poll();
        self.take(lines);
        if ended {
            // It ended: Windows has none of the counters, or was told to stop it.
            self.reading = HostReading::default();
        }
    }

    pub(super) fn take(&mut self, lines: Vec<String>) {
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
pub(super) fn parse_pmon_columns(line: &str) -> Option<Vec<String>> {
    let names: Vec<String> = line.strip_prefix('#')?.split_whitespace().map(str::to_string).collect();
    names.iter().any(|name| name == "pid").then_some(names)
}

/// One of pmon's lines by its `columns`: its time, and its process's ID with how busy the
/// process keeps the GPU's busiest part, from 0 to 1. A line of no process, or of one the
/// driver does not say it of, has its time alone.
pub(super) fn parse_pmon_row(columns: &[String], line: &str) -> Option<(String, Option<(i32, f64)>)> {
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
pub(super) struct Pmon {
    pub(super) helper: Helper,
    pub(super) columns: Vec<String>,
    /// The time of the lines it wrote last, and their processes.
    pub(super) time: String,
    pub(super) busy: Vec<(i32, f64)>,
}

impl Pmon {
    pub(super) fn keep(&mut self, wanted: bool) {
        self.helper.keep(wanted, &["nvidia-smi"], &["pmon", "-d", HOST_EVERY, "-o", "T"]);
        if !wanted {
            self.busy.clear();
        }
    }

    pub(super) fn poll(&mut self) {
        let (lines, ended) = self.helper.poll();
        self.take(lines);
        if ended {
            self.busy.clear();
        }
    }

    pub(super) fn take(&mut self, lines: Vec<String>) {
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
pub(super) struct Nvidia {
    pub(super) helper: Helper,
    /// The seconds between its lines it was started with.
    pub(super) seconds: u32,
    /// Its last line; none before its first, and once it has ended.
    pub(super) reading: Option<Gpu>,
}

impl Nvidia {
    /// Starts it, to write every `seconds`, when `wanted`, and stops it when not.
    pub(super) fn keep(&mut self, wanted: bool, seconds: u32) {
        if !wanted || seconds != self.seconds {
            self.helper.keep(false, &[], &[]);
            *self = Self { seconds, ..Default::default() };
        }
        if wanted {
            let seconds = seconds.to_string();
            self.helper.keep(true, &["nvidia-smi"], &[&gpu::NVIDIA_ARGS[..], &["-l", &seconds]].concat());
        }
    }

    pub(super) fn read(&mut self) -> Option<Gpu> {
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
pub(super) fn read_discrete(before: &mut Before, seconds: u32) -> Option<Gpu> {
    gpu::read_amd().or_else(|| {
        before.nvidia.keep(true, seconds);
        before.nvidia.read()
    })
}

/// The `count` busiest, the processes of one name, as a program's many are, taken together.
pub(super) fn busiest(amounts: Vec<(String, f64)>, count: usize) -> Vec<(String, f64)> {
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
pub(super) fn read_processes(
    before: &mut Before,
    elapsed: Option<f64>,
    count: usize,
    (procs, owners): (&[proc::Proc], &HashMap<i32, &str>),
) -> [Vec<(String, f64)>; 3] {
    let name = |proc: &proc::Proc| owners.get(&proc.pid).map_or_else(|| proc.name.clone(), std::string::ToString::to_string);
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

/// The applications, by their windows' names and busiest first, that kept past `share`
/// percent of a core busy over the `seconds` since `before` was taken, which it is now; as
/// the Mac lists the apps using significant energy.
pub(crate) fn busy_apps(before: &mut HashMap<i32, u64>, seconds: f64, share: f64) -> Vec<String> {
    let procs = proc::read_procs();
    let windows: HashMap<i32, String> = WINDOWS.lock().map(|windows| windows.iter().cloned().collect()).unwrap_or_default();
    let owners = proc::owners(&procs, &windows);
    let ticks: HashMap<i32, u64> =
        procs.iter().filter(|proc| owners.contains_key(&proc.pid)).map(|proc| (proc.pid, proc.ticks)).collect();
    let previous = std::mem::replace(before, ticks);
    if seconds <= 0.0 {
        return Vec::new();
    }
    // SAFETY: sysconf only reads a value of the system's.
    let ticks_per_second = unsafe { libc::sysconf(libc::_SC_CLK_TCK) }.max(1) as f64;
    let used = before
        .iter()
        .filter_map(|(pid, ticks)| {
            let used = ticks.saturating_sub(*previous.get(pid)?) as f64 / ticks_per_second / seconds * 100.0;
            Some(((*owners.get(pid)?).to_string(), used))
        })
        .collect();
    busiest(used, 5).into_iter().filter(|(_, used)| *used >= share).map(|(name, _)| name).collect()
}

/// Each TCP socket of `ss -tinpH` with its process's name: its addresses, and its bytes sent
/// and received. A socket whose process is not the user's has no name and is left out.
pub(super) fn parse_ss(ss: &str) -> Vec<(String, String, u64, u64)> {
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
pub(super) fn read_network_processes(before: &mut Before, elapsed: Option<f64>, count: usize, apps: &HashMap<&str, &str>) -> Vec<(String, f64, f64)> {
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
            let rates = by_name.entry(apps.get(name.as_str()).map_or_else(|| name.clone(), std::string::ToString::to_string)).or_default();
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
pub(super) fn parse_public_ip(json: &str) -> Option<(String, String)> {
    let value: serde_json::Value = serde_json::from_str(json).ok()?;
    let address = value.get("ipv4").or_else(|| value.get("ipv6"))?.as_str()?.to_string();
    let country = value.get("country").and_then(|country| country.as_str()).unwrap_or_default().to_string();
    Some((address, country))
}

pub(super) fn fetch_public_ip() -> Option<(String, String)> {
    ["-4", "-6"].into_iter().find_map(|family| {
        let output = Command::new("curl").args(["-s", "--max-time", "5", family, PUBLIC_IP_SERVICE]).output().ok()?;
        parse_public_ip(&String::from_utf8_lossy(&output.stdout))
    })
}

/// The public address, asked for again every `PUBLIC_IP_EVERY` and when the interface changes.
pub(super) fn read_public_ip(before: &mut Before, interface: &str) -> Option<(String, String)> {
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
pub(super) fn read_sample(before: &mut Before, sample: &mut Sample, due: u32, asked: &Asked) {
    let reads = |module: Module| due & module.bit() != 0;
    let wants = |module: Module| asked.wanted & module.bit() != 0;
    let count = |module: Module| asked.processes[module as usize].min(MAX_PROCESSES);
    let every = |module: Module| asked.intervals[module as usize].clamp(1, 10);
    sample.fresh = due;
    sample.sensor.clone_from(&asked.sensor);
    let rapl = if reads(Module::Sensors) || reads(Module::Cpu) {
        read_sensors_and_cpu(before, sample, reads(Module::Sensors), reads(Module::Cpu))
    } else {
        Vec::new()
    };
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
        sample.apps = owners.values().map(std::string::ToString::to_string).collect();
        let named = |(pid, share): (i32, f64)| {
            let name = owners.get(&pid).map(std::string::ToString::to_string).or_else(|| Some(procs.iter().find(|proc| proc.pid == pid)?.name.clone()))?;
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
    drop_unasked(before, sample, asked);
}

/// Reads the sensors, the CPU, or both, into `sample`, as `sensors` and `cpu` say; returns
/// the power RAPL reads, which both go by.
pub(super) fn read_sensors_and_cpu(before: &mut Before, sample: &mut Sample, sensors: bool, cpu: bool) -> Vec<(String, f64)> {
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
    let mut rapl = parse_rapl(&read(Path::new(SENSORS).join("power")));
    if rapl.is_empty() {
        rapl = host.rapl;
    }
    if cpu {
        let clocks = read_clocks(Path::new("/sys/devices/system/cpu/cpufreq"));
        sample.cpu = read_cpu(before, &temperatures, &rapl, if clocks.is_empty() { host.clocks } else { clocks });
    }
    if sensors {
        (sample.temperatures, sample.fans, sample.voltages, sample.critical, sample.chips) = (temperatures, fans, voltages, critical, chips);
    }
    rapl
}

/// Drops from `sample` what is no longer asked for: the lists of the busiest not asked for,
/// and the readings of the modules not wanted, with when each was read last.
pub(super) fn drop_unasked(before: &mut Before, sample: &mut Sample, asked: &Asked) {
    let wants = |module: Module| asked.wanted & module.bit() != 0;
    let count = |module: Module| asked.processes[module as usize].min(MAX_PROCESSES);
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
pub(super) fn until_shared_tick(since: Duration, seconds: u64) -> Duration {
    let every = Duration::from_secs(seconds.max(1));
    let left = every - Duration::from_nanos((since.as_nanos() % every.as_nanos()) as u64);
    if left < every / 2 {
        left + every
    } else {
        left
    }
}

/// Reads each module `ASKED` wants every its seconds, until nobody takes the readings.
pub(super) fn spawn_reader() -> Option<Receiver<Sample>> {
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

