//! Readings that come from a program kept running: the Windows host's under WSL, and
//! nvidia-smi's of the GPU and of what uses it.

use super::*;

/// What the host's counters said last: RAPL's domains in watts, as `parse_rapl` names them,
/// each thermal zone in °C, each core's clock in MHz, and each process that keeps a GPU busy,
/// by name, with its busiest engine in percent.
#[derive(Clone, Debug, Default, PartialEq)]
pub(in super::super) struct HostReading {
    pub(in super::super) rapl: Vec<(String, f64)>,
    pub(in super::super) zones: Vec<(String, f64)>,
    pub(in super::super) clocks: Vec<f64>,
    pub(in super::super) gpu: Vec<(String, f64)>,
}

/// typeperf's first line: the counters' paths, a column each, without the machine's name.
pub(in super::super) fn parse_host_columns(line: &str) -> Option<Vec<String>> {
    let columns = line.strip_prefix("\"(PDH-CSV")?.split("\",\"").skip(1);
    Some(columns.map(|path| path.trim_end_matches('"').trim_start_matches('\\').split_once('\\').map_or("", |(_, counter)| counter).to_string()).collect())
}

/// One of typeperf's lines of readings, by the `columns` its first line named.
pub(in super::super) fn parse_host_row(columns: &[String], line: &str) -> Option<HostReading> {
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
pub(in super::super) fn is_wsl() -> bool {
    std::env::var_os("WSL_DISTRO_NAME").is_some()
        || ["WSLInterop", "WSLInterop-late"].iter().any(|name| Path::new("/proc/sys/fs/binfmt_misc").join(name).exists())
}

/// A program kept running that writes a line now and then, read here without waiting for one.
#[derive(Default)]
pub(in super::super) struct Helper {
    pub(in super::super) child: Option<Child>,
    /// Whether it was started since it was last wanted, so that one that ends is not started
    /// over and over.
    pub(in super::super) tried: bool,
    /// What was read of a line not yet whole.
    pub(in super::super) pending: Vec<u8>,
}

impl Helper {
    /// Starts the first of `programs` there is, with `args`, when `wanted`, and stops it when not.
    pub(in super::super) fn keep(&mut self, wanted: bool, programs: &[&str], args: &[&str]) {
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
    pub(in super::super) fn poll(&mut self) -> (Vec<String>, bool) {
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
    pub(in super::super) fn lines(&mut self, bytes: &[u8]) -> Vec<String> {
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
pub(in super::super) struct Host {
    pub(in super::super) wsl: Option<bool>,
    pub(in super::super) helper: Helper,
    /// The columns the first line named.
    pub(in super::super) columns: Vec<String>,
    /// Each zone's first reading, and the zones that have read anything else since: a board
    /// without a zone of its own gives one that never moves, which is no temperature.
    pub(in super::super) first: HashMap<String, f64>,
    pub(in super::super) moved: HashSet<String>,
    pub(in super::super) reading: HostReading,
}

impl Host {
    /// Starts `counters` when `wanted` and stops them when not.
    pub(in super::super) fn keep(&mut self, wanted: bool, counters: &[&str]) {
        if !wanted {
            self.helper.keep(false, &[], &[]);
            *self = Self { wsl: self.wsl, ..Default::default() };
        } else if *self.wsl.get_or_insert_with(is_wsl) {
            self.helper.keep(true, &["typeperf.exe", HOST_TYPEPERF], &[counters, &["-si", HOST_EVERY][..]].concat());
        }
    }

    /// Takes in what the counters wrote since the last time.
    pub(in super::super) fn poll(&mut self) {
        let (lines, ended) = self.helper.poll();
        self.take(lines);
        if ended {
            // It ended: Windows has none of the counters, or was told to stop it.
            self.reading = HostReading::default();
        }
    }

    pub(in super::super) fn take(&mut self, lines: Vec<String>) {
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
pub(in super::super) fn parse_pmon_columns(line: &str) -> Option<Vec<String>> {
    let names: Vec<String> = line.strip_prefix('#')?.split_whitespace().map(str::to_string).collect();
    names.iter().any(|name| name == "pid").then_some(names)
}

/// One of pmon's lines by its `columns`: its time, and its process's ID with how busy the
/// process keeps the GPU's busiest part, from 0 to 1. A line of no process, or of one the
/// driver does not say it of, has its time alone.
pub(in super::super) fn parse_pmon_row(columns: &[String], line: &str) -> Option<(String, Option<(i32, f64)>)> {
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
pub(in super::super) struct Pmon {
    pub(in super::super) helper: Helper,
    pub(in super::super) columns: Vec<String>,
    /// The time of the lines it wrote last, and their processes.
    pub(in super::super) time: String,
    pub(in super::super) busy: Vec<(i32, f64)>,
}

impl Pmon {
    pub(in super::super) fn keep(&mut self, wanted: bool) {
        self.helper.keep(wanted, &["nvidia-smi"], &["pmon", "-d", HOST_EVERY, "-o", "T"]);
        if !wanted {
            self.busy.clear();
        }
    }

    pub(in super::super) fn poll(&mut self) {
        let (lines, ended) = self.helper.poll();
        self.take(lines);
        if ended {
            self.busy.clear();
        }
    }

    pub(in super::super) fn take(&mut self, lines: Vec<String>) {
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
pub(in super::super) struct Nvidia {
    pub(in super::super) helper: Helper,
    /// The seconds between its lines it was started with.
    pub(in super::super) seconds: u32,
    /// Its last line; none before its first, and once it has ended.
    pub(in super::super) reading: Option<Gpu>,
}

impl Nvidia {
    /// Starts it, to write every `seconds`, when `wanted`, and stops it when not.
    pub(in super::super) fn keep(&mut self, wanted: bool, seconds: u32) {
        if !wanted || seconds != self.seconds {
            self.helper.keep(false, &[], &[]);
            *self = Self { seconds, ..Default::default() };
        }
        if wanted {
            let seconds = seconds.to_string();
            self.helper.keep(true, &["nvidia-smi"], &[&gpu::NVIDIA_ARGS[..], &["-l", &seconds]].concat());
        }
    }

    pub(in super::super) fn read(&mut self) -> Option<Gpu> {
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

/// The discrete GPU's reading: NVIDIA's, asked for every `seconds`, else AMD's. NVIDIA's
/// comes first, as an AMD processor's own GPU reads just like an AMD card.
pub(in super::super) fn read_discrete(before: &mut Before, seconds: u32) -> Option<Gpu> {
    before.nvidia.keep(true, seconds);
    before.nvidia.read().or_else(gpu::read_amd)
}
