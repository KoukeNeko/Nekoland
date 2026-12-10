//! What a module's panel says, measured from the latest sample before it is drawn.

use super::*;

impl Stats {
    /// The sensors' block of the power drawn: in all, its parts one after another, and each
    /// part against the most it may draw.
    pub(in super::super) fn power_block(&self, power: &Power, progress: f64) -> Block {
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
    pub(in super::super) fn content(&self, module: Module, config: &Config, progress: f64, address: Option<String>) -> Option<Content> {
        let sample = self.sample.as_ref()?;
        match module {
            Module::Cpu => self.cpu_content(sample, config, progress),
            Module::Gpu => self.gpu_content(sample, config, progress),
            Module::Ram => self.ram_content(sample, progress),
            Module::Disk => self.disk_content(sample, config, progress),
            Module::Network => self.network_content(sample, config, address),
            Module::Sensors => self.sensors_content(sample, config, progress),
        }
    }

    /// A share as it eases from the reading before to this one, and the two it eases between.
    pub(in super::super) fn eased(&self, sample: &Sample, progress: f64, read: &dyn Fn(&Sample) -> Option<f64>) -> (f64, (f64, f64)) {
        let now = read(sample).unwrap_or(0.0);
        let before = self.previous.as_ref().and_then(read).unwrap_or(now);
        (lerp(before, now, progress), (before, now))
    }

    /// The module's level in the reading before and in this one.
    pub(in super::super) fn level_between(&self, sample: &Sample, module: Module) -> (f64, f64) {
        let now = sample.fraction(module).unwrap_or(0.0);
        (self.previous.as_ref().and_then(|previous| previous.fraction(module)).unwrap_or(now), now)
    }

    /// The module's shares, a reading each, for its chart.
    pub(in super::super) fn history_fractions(&self, module: Module) -> Vec<f64> {
        self.history(module).iter().map(|(value, _)| *value).collect::<Vec<_>>()
    }

    /// The two speeds' lines, and the peak their top stands for.
    pub(in super::super) fn speed_chart(&self, module: Module, config: &Config, scale: StatsScale, reverse: bool) -> ((Vec<f64>, Option<Vec<f64>>), String) {
        let bits = config.stats_network_bits && module == Module::Network;
        let rate = |bytes: f64| if bits { bits_text(bytes) } else { speed_text(bytes) };
        let history = self.history(module);
        let recent = &history[history.len().saturating_sub(module.history(config) + 1)..];
        let peak = recent.iter().fold(LEAST_SPEED, |most, (a, b)| most.max(*a).max(*b));
        let (first, second) = scaled(recent, scale);
        let (first, second) = if reverse { (second, first) } else { (first, second) };
        ((first, Some(second)), format!("峰值 {}", rate(peak)))
    }

    /// The CPU's panel.
    pub(in super::super) fn cpu_content(&self, sample: &Sample, config: &Config, progress: f64) -> Option<Content> {
        let module = Module::Cpu;
        let temperature = |celsius: f64| temperature_text(celsius, config.stats_fahrenheit, true);
        let eased = |read: &dyn Fn(&Sample) -> Option<f64>| self.eased(sample, progress, read);
        let level = || self.level_between(sample, module);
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
        usage.level = level();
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
        Some(Content {
            value: percent(self.fraction(module, progress)),
            value_level: Some(level()),
            second: None,
            meta,
            chart: (self.history_fractions(module), None),
            limit: "100%".into(),
            rails,
            blocks: vec![Block::facts(None, facts)],
            cards: Vec::new(),
            cores: config.stats_cpu_cores.then(|| (self.cores(progress), cores_said)),
            processes: process_rows("CPU", &sample.top_cpu, |amount| format!("{amount:.1}%"), 100.0),
            fans: Vec::new(),
        })
    }

    /// The GPU's panel, with the other GPUs' use under it.
    pub(in super::super) fn gpu_content(&self, sample: &Sample, config: &Config, progress: f64) -> Option<Content> {
        let module = Module::Gpu;
        let temperature = |celsius: f64| temperature_text(celsius, config.stats_fahrenheit, true);
        let eased = |read: &dyn Fn(&Sample) -> Option<f64>| self.eased(sample, progress, read);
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
        Some(Content {
            value: percent(self.fraction(module, progress)),
            value_level: Some(self.level_between(sample, module)),
            second: None,
            meta: [Some(gpu.name.clone()), gpu.temperature.map(temperature)].into_iter().flatten().collect::<Vec<_>>().join(" · "),
            chart: (self.history_fractions(module), None),
            limit: "100%".into(),
            rails,
            blocks: vec![Block::facts(None, facts), Block { title: None, rails: others, facts: Vec::new() }],
            cards: Vec::new(),
            cores: None,
            processes: process_rows("GPU", &sample.top_gpu, |amount| format!("{amount:.1}%"), 100.0),
            fans: Vec::new(),
        })
    }

    /// The memory's panel: what it is made of, the swap, and the programs that hold most.
    pub(in super::super) fn ram_content(&self, sample: &Sample, progress: f64) -> Option<Content> {
        let module = Module::Ram;
        let eased = |read: &dyn Fn(&Sample) -> Option<f64>| self.eased(sample, progress, read);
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
        Some(Content {
            value: percent(self.fraction(module, progress)),
            value_level: Some(self.level_between(sample, module)),
            second: None,
            meta: format!("{} / {}", size_text(ram.used), size_text(ram.total)),
            chart: (self.history_fractions(module), None),
            limit: size_text(ram.total),
            rails,
            blocks: vec![Block::facts(None, facts.into_iter().flatten().collect())],
            cards: Vec::new(),
            cores: None,
            processes: process_rows("記憶體", &sample.top_ram, size_text, ram.total.max(1.0)),
            fans: Vec::new(),
        })
    }

    /// The disks' panel: the speeds, and a card a drive, those that need attention first.
    pub(in super::super) fn disk_content(&self, sample: &Sample, config: &Config, progress: f64) -> Option<Content> {
        let module = Module::Disk;
        let disk = sample.disk.as_ref()?;
        let (chart, limit) = self.speed_chart(module, config, config.stats_disk_chart_scale, false);
        let mut cards: Vec<(u8, Card)> = disk.drives.iter().map(|drive| drive_card(drive, config)).collect();
        cards.sort_by_key(|(attention, _)| std::cmp::Reverse(*attention));
        let most = sample.top_disk.iter().fold(0.0_f64, |most, (_, amount)| most.max(*amount));
        Some(Content {
            value: percent(self.fraction(module, progress)),
            value_level: Some(self.level_between(sample, module)),
            second: None,
            meta: format!("{} / {}", size_text(disk.total - disk.free), size_text(disk.total)),
            chart,
            limit,
            rails: Vec::new(),
            blocks: vec![Block::facts(None, vec![("讀取", speed_text(disk.read)), ("寫入", speed_text(disk.write))])],
            cards: cards.into_iter().map(|(_, card)| card).collect(),
            cores: None,
            processes: process_rows("讀寫", &sample.top_disk, speed_text, most.max(1.0)),
            fans: Vec::new(),
        })
    }

    /// The network's panel: the speeds, the addresses, and the programs that move most.
    pub(in super::super) fn network_content(&self, sample: &Sample, config: &Config, address: Option<String>) -> Option<Content> {
        let module = Module::Network;
        let bits = config.stats_network_bits;
        let rate = |bytes: f64| if bits { bits_text(bytes) } else { speed_text(bytes) };
        let net = sample.network.as_ref()?;
        let reverse = config.stats_network_reverse;
        let (chart, limit) = self.speed_chart(module, config, config.stats_network_chart_scale, reverse);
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
        Some(Content {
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
        })
    }

    /// The sensors' panel: the temperatures, the hottest two measured to their limits, each
    /// chip's, the power, the battery, the voltages and the fans.
    pub(in super::super) fn sensors_content(&self, sample: &Sample, config: &Config, progress: f64) -> Option<Content> {
        let module = Module::Sensors;
        let fahrenheit = config.stats_fahrenheit;
        let temperature = |celsius: f64| temperature_text(celsius, fahrenheit, true);
        let eased = |read: &dyn Fn(&Sample) -> Option<f64>| self.eased(sample, progress, read);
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
        let mut blocks: Vec<Block> = std::iter::once(Block::facts(None, others)).chain(chips).chain(power).chain(battery).collect();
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
        Some(Content {
            value: text(shown.value),
            value_level: Some(self.level_between(sample, module)),
            second: None,
            meta: name,
            chart: (self.history_fractions(module), None),
            limit: shown.limit.map(text).unwrap_or_default(),
            rails,
            blocks,
            cards: Vec::new(),
            cores: None,
            processes: None,
            fans,
        })
    }
}

/// A rail's value: no words before it, its figure, and what follows it.
pub(in super::super) fn of(figure: String, rest: String) -> (String, String, String) {
    (String::new(), figure, rest)
}

/// The busiest processes' rows under `heading`, each `amount` written by `shown` and its
/// share of `whole`; none when there are none.
pub(in super::super) fn process_rows(
    heading: &'static str,
    list: &[(String, f64)],
    shown: fn(f64) -> String,
    whole: f64,
) -> Option<(&'static str, Vec<ProcessRow>)> {
    (!list.is_empty()).then(|| {
        let rows = list.iter().map(|(name, amount)| ProcessRow {
            name: name.clone(),
            amount: shown(*amount),
            share: (amount / whole).clamp(0.0, 1.0),
            icon: None,
        });
        (heading, rows.collect())
    })
}

/// A drive's card in the disks' panel: how full each of its mounts is, its health where
/// S.M.A.R.T. is read, and how much it needs attention, a failing or full disk the most.
pub(in super::super) fn drive_card(drive: &Drive, config: &Config) -> (u8, Card) {
    let temperature = |celsius: f64| temperature_text(celsius, config.stats_fahrenheit, true);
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
}
