//! The GPU, as the task manager and the menu bar's readings both read it: AMD's from sysfs,
//! NVIDIA's from `nvidia-smi`, Intel's from what its clients say in fdinfo.

use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    process::Command,
};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Gpu {
    pub name: String,
    pub usage: f64,
    /// Its memory in use and in all, in bytes; its temperature, and its power in watts.
    pub memory: Option<(f64, f64)>,
    pub temperature: Option<f64>,
    pub power: Option<f64>,
    /// What NVIDIA's says besides: the most power it may draw, its core's and memory's clocks
    /// in MHz, its fan, its memory controller's use, its encoder's and decoder's, and its
    /// PCIe link's generation and width.
    pub power_limit: Option<f64>,
    pub clocks: Option<(f64, f64)>,
    pub fan: Option<f64>,
    pub memory_load: Option<f64>,
    pub video: Option<(f64, f64)>,
    pub pcie: Option<(u32, u32)>,
}

fn read_number(path: PathBuf) -> Option<f64> {
    std::fs::read_to_string(path).ok()?.trim().parse().ok()
}

/// `nvidia-smi`'s line for `NVIDIA_QUERY`.
pub fn parse_nvidia(line: &str) -> Option<Gpu> {
    let fields: Vec<&str> = line.split(',').map(str::trim).collect();
    let number = |index: usize| fields.get(index).and_then(|field| field.parse::<f64>().ok());
    const MIB: f64 = 1024.0 * 1024.0;
    Some(Gpu {
        name: fields.first().filter(|name| !name.is_empty())?.to_string(),
        usage: number(1)? / 100.0,
        memory: number(2).zip(number(3)).map(|(used, total)| (used * MIB, total * MIB)),
        temperature: number(4),
        power: number(5),
        power_limit: number(6),
        clocks: number(7).zip(number(8)),
        fan: number(9).map(|percent| percent / 100.0),
        memory_load: number(10).map(|percent| percent / 100.0),
        video: number(11).zip(number(12)).map(|(encoder, decoder)| (encoder / 100.0, decoder / 100.0)),
        pcie: number(13).zip(number(14)).map(|(generation, width)| (generation as u32, width as u32)),
    })
}

const NVIDIA_QUERY: &str = "--query-gpu=name,utilization.gpu,memory.used,memory.total,temperature.gpu,power.draw,\
    power.limit,clocks.gr,clocks.mem,fan.speed,utilization.memory,utilization.encoder,utilization.decoder,\
    pcie.link.gen.current,pcie.link.width.current";
/// What `nvidia-smi` is asked for a line `parse_nvidia` reads: one, or with `-l SECONDS`
/// after these one every so often for as long as it runs.
pub const NVIDIA_ARGS: [&str; 2] = [NVIDIA_QUERY, "--format=csv,noheader,nounits"];

/// AMD's, from sysfs.
pub fn read_amd() -> Option<Gpu> {
    let mut cards: Vec<PathBuf> = std::fs::read_dir("/sys/class/drm")
        .ok()?
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.file_name().and_then(|name| name.to_str()).is_some_and(|name| name.starts_with("card") && !name.contains('-')))
        .collect();
    cards.sort();
    cards.iter().find_map(|card| {
        let device = card.join("device");
        let usage = read_number(device.join("gpu_busy_percent"))? / 100.0;
        let memory = read_number(device.join("mem_info_vram_used")).zip(read_number(device.join("mem_info_vram_total")));
        let temperature = std::fs::read_dir(device.join("hwmon"))
            .into_iter()
            .flatten()
            .flatten()
            .find_map(|hwmon| read_number(hwmon.path().join("temp1_input")))
            .map(|milli| milli / 1000.0);
        Some(Gpu { name: "AMD Radeon".into(), usage, memory, temperature, ..Default::default() })
    })
}

/// NVIDIA's, from one `nvidia-smi` started for it.
// shortcut: a start each reading took a fifth of what the menu bar's readings cost at rest,
// which now keep one running (`stats::Nvidia`); the task manager, read only while it is
// open, still starts one each second. Keep one running there too if that shows.
pub fn read_nvidia() -> Option<Gpu> {
    let output = Command::new("nvidia-smi").args(NVIDIA_ARGS).output().ok().filter(|output| output.status.success())?;
    parse_nvidia(String::from_utf8_lossy(&output.stdout).lines().next()?)
}

/// One engine of a DRM client's: its name, and its busy time in nanoseconds over how many of
/// that engine there are, or, as xe counts and as is marked, its cycles over all there were.
type Engine = (String, u64, u64, bool);
/// The DRM clients by process and client, each with its driver, and what each engine read
/// before, by process, client and engine.
type Clients = HashMap<(i32, String), (String, Vec<Engine>)>;
pub type Engines = HashMap<(i32, String, String), (u64, u64)>;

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
            let fdinfo = std::fs::read_to_string(process.path().join("fdinfo").join(fd.file_name())).unwrap_or_default();
            if let Some((driver, client, engines)) = parse_fdinfo(&fdinfo) {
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

/// What a GPU whose driver says how busy it is nowhere but in its clients' fdinfo is called;
/// None for AMD's, whose sysfs says it. nouveau, lima, vc4, etnaviv, PowerVR, virtio and
/// NVIDIA's own driver write no engines there, and Mali's only with its `profiling` on.
fn gpu_name(driver: &str) -> Option<&str> {
    match driver {
        "i915" | "xe" => Some("Intel Graphics"),
        "msm" => Some("Qualcomm Adreno"),
        "v3d" => Some("Broadcom V3D"),
        "panfrost" | "panthor" => Some("Arm Mali"),
        "amdgpu" => None,
        other => Some(other),
    }
}

/// How busy the GPUs were kept over the `seconds` since `previous`, from 0 to 1 of an engine:
/// each GPU `gpu_name` names by its busiest engine, each client counted once whichever
/// processes have it; and each process by the engine it kept busiest, its clients' added up.
fn drm_busy(previous: &Engines, clients: &Clients, seconds: f64) -> (Vec<(String, f64)>, Vec<(i32, f64)>) {
    let mut counted = HashSet::new();
    let (mut by_gpu, mut by_process): (HashMap<(&str, &str), f64>, HashMap<(i32, &str), f64>) = Default::default();
    let mut gpus: HashMap<&str, f64> = HashMap::new();
    for ((pid, client), (driver, engines)) in clients {
        // A driver that writes no engines tells nothing of how busy its GPU is.
        let gpu = gpu_name(driver).filter(|_| !engines.is_empty());
        if let Some(gpu) = gpu {
            gpus.entry(gpu).or_default();
        }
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
            if let Some(gpu) = gpu.filter(|_| counted.insert((client.as_str(), engine.as_str()))) {
                *by_gpu.entry((gpu, engine.as_str())).or_default() += share;
            }
        }
    }
    for ((gpu, _), share) in by_gpu {
        let most = gpus.entry(gpu).or_default();
        *most = most.max(share);
    }
    let mut busiest: HashMap<i32, f64> = HashMap::new();
    for ((pid, _), share) in by_process {
        let most = busiest.entry(pid).or_default();
        *most = most.max(share.min(1.0));
    }
    let mut gpus: Vec<(String, f64)> = gpus.into_iter().map(|(gpu, usage)| (gpu.to_string(), usage.clamp(0.0, 1.0))).collect();
    gpus.sort_by(|a, b| a.0.cmp(&b.0));
    (gpus, busiest.into_iter().collect())
}

/// What fdinfo tells over the `seconds` since `before`, which is brought up to now: the GPUs
/// that say how busy they are nowhere else, and each process's share of whichever GPU it
/// draws on. Nothing the first time, with no reading to count from.
pub fn read_drm(before: &mut Engines, seconds: f64) -> (Vec<Gpu>, Vec<(i32, f64)>) {
    let clients = read_clients();
    let previous = std::mem::replace(before, engine_readings(&clients));
    if seconds <= 0.0 {
        return (Vec::new(), Vec::new());
    }
    let (gpus, by_process) = drm_busy(&previous, &clients, seconds);
    (gpus.into_iter().map(|(name, usage)| Gpu { name, usage, ..Default::default() }).collect(), by_process)
}

#[cfg(test)]
mod tests {
    use super::*;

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
        // The client two processes share is counted once for the GPU, and for each of them;
        // xe's engine, at 0.3, is the busiest of Intel's; AMD's is left to sysfs.
        assert_eq!(usage.len(), 1);
        assert!(usage[0].0 == "Intel Graphics" && near(usage[0].1, 0.3));
        assert_eq!(busy.iter().map(|(pid, _)| *pid).collect::<Vec<_>>(), vec![10, 20, 30, 40]);
        // Decoding is the busiest of 10's: 0.05 and 0.8 of the time.
        assert!(near(busy[0].1, 0.85) && near(busy[1].1, 0.2) && near(busy[2].1, 0.2) && near(busy[3].1, 0.3));
        // Without xe's, i915's render engine alone: 0.2.
        let mut i915 = clients(2);
        i915.retain(|(pid, _), _| *pid != 40);
        assert!(near(drm_busy(&engine_readings(&clients(1)), &i915, 2.0).0[0].1, 0.2));
        // A client not read before has nothing to count from, and AMD's alone gives no figure.
        let (none, new) = drm_busy(&Engines::new(), &HashMap::from([((10, "a 1".to_string()), ("amdgpu".to_string(), amd(1, 5, 5).2))]), 2.0);
        assert_eq!((none, new), (Vec::new(), Vec::new()));
    }

    #[test]
    fn other_gpus_are_counted_where_their_drivers_write_engines() {
        // v3d puts a space before the tab; msm's cycles have no total to go with them.
        let v3d = |ns: u64| parse_fdinfo(&format!("drm-driver:\tv3d\ndrm-client-id:\t3\ndrm-engine-bin: \t{ns} ns\ndrm-engine-render: \t{} ns\nv3d-jobs-bin: \t4 jobs\n", ns * 2)).unwrap();
        let msm = |ns: u64| parse_fdinfo(&format!("drm-driver:\tmsm\ndrm-client-id:\t9\ndrm-engine-gpu:\t{ns} ns\ndrm-cycles-gpu:\t{ns}\ndrm-maxfreq-gpu:\t900000000 Hz\n")).unwrap();
        assert_eq!(msm(5).2, vec![("gpu".to_string(), 5, 1, false)]);
        // lima writes its driver's name and nothing else.
        let lima = parse_fdinfo("drm-driver:\tlima\ndrm-client-id:\t2\n").unwrap();
        let clients = |at: u64| -> Clients {
            let of = |pid: i32, (driver, client, engines): (String, String, Vec<Engine>)| ((pid, client), (driver, engines));
            HashMap::from([of(1, v3d(at * 250_000_000)), of(2, msm(at * 100_000_000)), of(3, lima.clone())])
        };
        let (gpus, _) = drm_busy(&engine_readings(&clients(1)), &clients(2), 1.0);
        let names: Vec<&str> = gpus.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(names, vec!["Broadcom V3D", "Qualcomm Adreno"]);
        assert!((gpus[0].1 - 0.5).abs() < 1e-9 && (gpus[1].1 - 0.1).abs() < 1e-9);
    }

    #[test]
    fn nvidia_smi_line_is_read() {
        let gpu = parse_nvidia("NVIDIA GeForce RTX 3060, 37, 1024, 12288, 51, 35.20, 285.00, 1155, 5001, 30, 13, 0, 4, 4, 16").unwrap();
        assert_eq!(gpu.name, "NVIDIA GeForce RTX 3060");
        assert!((gpu.usage - 0.37).abs() < 1e-9);
        assert_eq!(gpu.memory, Some((1024.0 * 1048576.0, 12288.0 * 1048576.0)));
        assert_eq!((gpu.temperature, gpu.power, gpu.power_limit), (Some(51.0), Some(35.2), Some(285.0)));
        assert_eq!((gpu.clocks, gpu.fan, gpu.pcie), (Some((1155.0, 5001.0)), Some(0.3), Some((4, 16))));
        assert_eq!(gpu.video, Some((0.0, 0.04)));
        // Without a power reading, as on some cards.
        assert_eq!(parse_nvidia("Tesla, 5, 1, 2, 40, [N/A]").unwrap().power, None);
        assert!(parse_nvidia("").is_none());
    }
}
