use std::path::Path;

use cairo::{Context, ImageSurface};
use smithay::utils::{Logical, Rectangle};

use crate::{
    clockmenu::show_right,
    config::{Config, StatsColor, StatsFrame, StatsRows, StatsScale, StatsSymbols, StatsWidget, StatsWidgetKind},
    control::{draw_chevron, draw_list_row, draw_panel, draw_slider, draw_well, ease_out, rect, show_line, to_f64, OPEN_TIME},
    fileinfo::{RED, YELLOW},
    menubar::{colors, font, show_text, text_size, Colors, MENU_BAR_HEIGHT},
    text,
};

use super::collect::read_sensors;
use super::format::*;
use super::*;

mod widgets;
mod content;
mod draw;

pub(super) use draw::*;

/// Where the parts of a panel are, and what it says, measured before it is drawn.
pub(super) struct Content {
    pub(super) value: String,
    /// How full the value was before and is now, which colours it past the thresholds.
    pub(super) value_level: Option<(f64, f64)>,
    pub(super) second: Option<String>,
    pub(super) meta: String,
    /// The line or the two lines of its history, and what their top stands for.
    pub(super) chart: (Vec<f64>, Option<Vec<f64>>),
    pub(super) limit: String,
    /// The readings that have a most they may be, under the line.
    pub(super) rails: Vec<Rail>,
    pub(super) blocks: Vec<Block>,
    /// Each disk's well, under the blocks.
    pub(super) cards: Vec<Card>,
    /// Each core's use, and what is said of them all: how many, and the clocks they run between.
    pub(super) cores: Option<(Vec<f64>, String)>,
    pub(super) processes: Option<(&'static str, Vec<ProcessRow>)>,
    /// The fans, where one can be set, by their place among the sample's: each one's name,
    /// its speed, whether it is set by hand (none where it cannot be set), and how fast it is
    /// driven.
    pub(super) fans: Vec<(usize, String, String, Option<bool>, f64, f64)>,
}

/// One of the busiest: its name, how much it uses, its share of the row's length, and its
/// application's icon where it is one.
pub(super) struct ProcessRow {
    pub(super) name: String,
    pub(super) amount: String,
    pub(super) share: f64,
    pub(super) icon: Option<ImageSurface>,
}

/// A reading measured against the most it may be, as a rail filled by one part or two.
#[derive(Default)]
pub(super) struct Rail {
    pub(super) name: String,
    /// What it reads: words before, its figure, and words after, as "50" and " / 190 W".
    pub(super) value: (String, String, String),
    /// Each part's share of the rail, eased from the reading before; how full it was before
    /// and is now, which colours it past the thresholds.
    pub(super) parts: Vec<f64>,
    pub(super) level: (f64, f64),
    /// What each part is, under it, or a line said of it.
    pub(super) legend: Vec<String>,
    pub(super) note: Option<String>,
}

impl Rail {
    pub(super) fn new(name: &str, value: (String, String, String)) -> Self {
        Self { name: name.to_string(), value, ..Default::default() }
    }

    pub(super) fn filled(self, part: f64, level: (f64, f64)) -> Self {
        Self { parts: vec![part], level, ..self }
    }

    pub(super) fn height(&self) -> i32 {
        RAIL_ROW + NOTE_ROW * (i32::from(!self.legend.is_empty()) + i32::from(self.note.is_some()))
    }
}

/// A disk's well: its icon and model, what it says of it on the right (the words, and the
/// figure coloured past the thresholds by `level`), and a rail for each filesystem on it.
pub(super) struct Card {
    pub(super) icon: &'static str,
    pub(super) name: String,
    pub(super) state: (String, String),
    pub(super) level: f64,
    pub(super) rails: Vec<Rail>,
    /// What else is known of the disk, a row of cells under its rails.
    pub(super) facts: Vec<(String, String)>,
}

impl Card {
    /// As tall as its rails, with as much room under the last one's track as over its name;
    /// or as its rails and its row of cells, which ends as a block's does.
    pub(super) fn height(&self) -> i32 {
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
pub(super) struct Block {
    pub(super) title: Option<(String, String)>,
    pub(super) rails: Vec<Rail>,
    pub(super) facts: Vec<(String, String)>,
}

impl Block {
    pub(super) fn facts<N: Into<String>>(title: Option<(&str, &str)>, facts: Vec<(N, String)>) -> Self {
        let title = title.map(|(left, right)| (left.to_string(), right.to_string()));
        Self { title, rails: Vec::new(), facts: facts.into_iter().map(|(name, value)| (name.into(), value)).collect() }
    }

    pub(super) fn is_empty(&self) -> bool {
        self.rails.is_empty() && self.facts.is_empty()
    }

    /// How many cells a row of its facts holds: three, or two where a value would not fit.
    pub(super) fn columns(&self, width: f64, value_font: &pango::FontDescription) -> usize {
        let fits = |columns: f64| self.facts.iter().all(|(_, value)| f64::from(text_size(value, value_font).0) <= width / columns - 8.0);
        if fits(3.0) {
            3
        } else {
            2
        }
    }

    pub(super) fn height(&self, width: f64, value_font: &pango::FontDescription) -> i32 {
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
    pub(super) fn alerts(&mut self, config: &Config, address: Option<&str>) -> Vec<(String, String)> {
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

    /// How far the fan's slider is shown, from 0 to 1, as it grows open or closed.
    pub(super) fn fan_reveal(&self, index: usize, manual: bool) -> f64 {
        match self.fan_reveal.get(&index) {
            Some((shown, at)) if self.animations => {
                let progress = ease_out(at.elapsed().as_secs_f64() / OPEN_TIME);
                if *shown { progress } else { 1.0 - progress }
            }
            _ => f64::from(u8::from(manual)),
        }
    }

    /// The fans' sliders' showing, in thousandths, which the panel is drawn again for.
    pub(super) fn fan_reveals(&self) -> u32 {
        self.fan_reveal.keys().map(|index| {
            let manual = self.fan_reveal[index].0;
            (self.fan_reveal(*index, manual) * 1000.0) as u32
        }).sum()
    }

    /// The settings' text with the newest readings in it, or None without one.
    pub(super) fn text(&self, config: &Config) -> Option<String> {
        let sample = self.sample.as_ref().filter(|_| !config.stats_text.is_empty())?;
        Some(fill_text(&config.stats_text, sample, config.stats_fahrenheit))
    }

    /// The parts of the module's use, eased in as `fraction` is: those the pie shows.
    pub(super) fn parts(&self, module: Module, progress: f64) -> Vec<f64> {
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

    /// How far the newest reading has come in, from 0 to 1, in `SETTLE_STEPS` steps: the bar
    /// and its panel are drawn again at each, not at every frame of each second's reading.
    pub(super) fn progress(&self, animations: bool) -> f64 {
        match self.arrived {
            Some(arrived) if animations => {
                let along = (arrived.elapsed().as_secs_f64() / SETTLE).min(1.0);
                ease_out((along * SETTLE_STEPS).ceil() / SETTLE_STEPS)
            }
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

    pub(super) fn fraction(&self, module: Module, progress: f64) -> f64 {
        let now = self.sample.as_ref().and_then(|sample| sample.fraction(module)).unwrap_or(0.0);
        let before = self.previous.as_ref().and_then(|sample| sample.fraction(module)).unwrap_or(now);
        lerp(before, now, progress)
    }

    pub(super) fn cores(&self, progress: f64) -> Vec<f64> {
        let now = self.sample.as_ref().and_then(|sample| sample.cpu.as_ref()).map(|cpu| cpu.cores.clone()).unwrap_or_default();
        let before = self.previous.as_ref().and_then(|sample| sample.cpu.as_ref()).map(|cpu| cpu.cores.clone());
        match before.filter(|before| before.len() == now.len()) {
            Some(before) => before.iter().zip(&now).map(|(from, to)| lerp(*from, *to, progress)).collect(),
            None => now,
        }
    }

    pub(super) fn history(&self, module: Module) -> Vec<(f64, f64)> {
        self.history.get(&module).map(|history| history.iter().copied().collect()).unwrap_or_default()
    }

    pub(super) fn take(&mut self, sample: Sample) {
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
    pub(super) fn slide(&self, module: Module, progress: f64) -> f64 {
        if self.sample.as_ref().is_some_and(|sample| sample.fresh & module.bit() != 0) { progress } else { 1.0 }
    }

    /// The module's name in the bar: the sensors' that of the reading they show.
    pub(super) fn bar_label(&self, module: Module) -> &'static str {
        match self.sample.as_ref().filter(|_| module == Module::Sensors).and_then(Sample::bar_reading) {
            Some((_, reading)) => reading.label(),
            None => module.label(),
        }
    }

    /// The sensors' readings `stats_sensors_shown` names that there are, or, where there is
    /// none of them, the one the bar falls back on.
    pub(super) fn sensor_readings(&self, config: &Config) -> Vec<Reading> {
        let Some(sample) = &self.sample else {
            return Vec::new();
        };
        let named: Vec<Reading> = config.stats_sensors_shown.iter().filter_map(|name| Some(sample.reading(name)?.1)).collect();
        if named.is_empty() { sample.bar_reading().map(|(_, reading)| reading).into_iter().collect() } else { named }
    }

}

