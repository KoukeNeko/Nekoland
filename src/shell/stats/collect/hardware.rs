//! What the disks, the drives, the power and the sensors read.

use super::*;

/// Sectors read and written by the disks themselves, not their partitions, loop devices or
/// what is mapped over them.
pub(in super::super) fn parse_disk_sectors(diskstats: &str, is_disk: impl Fn(&str) -> bool) -> (u64, u64) {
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
pub(in super::super) fn room(mount: &str) -> Option<(f64, f64)> {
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
pub(in super::super) fn read_disk(before: &mut Before, elapsed: Option<f64>, mount: &str) -> Option<Disk> {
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
pub(in super::super) fn parse_mounts(mounts: &str) -> Vec<(&str, String)> {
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
pub(in super::super) fn disk_of(device: &Path) -> Option<String> {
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
pub(in super::super) fn read_drives(sensors: &Path) -> Vec<Drive> {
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
pub(in super::super) fn parse_host_mounts(mounts: &str) -> Vec<&str> {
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
pub(in super::super) fn drive_temperature(device: &Path) -> Option<f64> {
    [device.to_path_buf(), device.join("hwmon")].into_iter().find_map(|parent| {
        std::fs::read_dir(parent).ok()?.flatten().find_map(|entry| {
            let is_hwmon = entry.file_name().to_str().is_some_and(|name| name.starts_with("hwmon"));
            read_number(entry.path().join("temp1_input")).filter(|milli| is_hwmon && *milli > 0.0).map(|milli| milli / 1000.0)
        })
    })
}

/// smartctl's JSON for one disk, where it has an answer of the disk's.
pub(in super::super) fn parse_smart(json: &str) -> Option<Smart> {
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
pub(in super::super) fn parse_rapl(published: &str) -> Vec<(String, f64)> {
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
pub(in super::super) fn battery_power() -> Option<f64> {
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
pub(in super::super) fn power_of(rapl: &[(String, f64)], battery: Option<f64>, cpu_limit: Option<f64>, gpu: Option<&Gpu>) -> Option<Power> {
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

/// What a chip is called among the temperatures, by its hwmon name.
pub(in super::super) fn chip_name(name: &str) -> String {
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
pub(in super::super) fn voltage_name(chip: &str, board: &str, index: u32) -> Option<(&'static str, f64)> {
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
pub(in super::super) fn numbered(found: &[(String, f64)], name: &str) -> String {
    let same = found.iter().filter(|(found, _)| found.starts_with(name)).count();
    if same == 0 { name.to_string() } else { format!("{name} {}", same + 1) }
}

/// The thermal zones' temperatures by what they are of, for a machine whose chips are not
/// in hwmon, as many an ARM board's are not.
pub(in super::super) fn read_thermal_zones(thermal: &Path) -> Vec<(String, f64)> {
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
pub(in super::super) fn read_battery(supplies: &Path) -> Option<Battery> {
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
pub(in super::super) fn read_sensors(hwmon: &Path) -> (Vec<(String, f64)>, Vec<Fan>, Vec<(String, f64)>, Vec<(String, f64)>, Vec<(String, Vec<(String, f64)>)>) {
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
