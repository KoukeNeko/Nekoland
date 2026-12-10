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

    /// The two speeds, the network's under its threshold as none, and in the order asked.
    pub(super) fn speeds_shown(&self, module: Module, widget: &StatsWidget, config: &Config, progress: f64) -> (f64, f64) {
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

    pub(super) fn widget_width(&self, module: Module, widget: &StatsWidget, config: &Config) -> i32 {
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

    pub(super) fn draw_widget(&self, cr: &Context, module: Module, widget: &StatsWidget, (x, width): (f64, f64), ink: Rgb, config: &Config) {
        let Some(sample) = &self.sample else {
            return;
        };
        let progress = self.progress(config.animations);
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
                self.draw_speeds(cr, module, widget, (x, width), ink, config);
                return;
            }
            StatsWidgetKind::Sensors => {
                self.draw_sensors(cr, widget, x, ink, config);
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
        self.draw_chart(cr, module, widget, (x, width), ink, config);
    }

    /// A speed widget: the network's or the disk's speeds, down and up, after their symbols,
    /// in two rows or side by side.
    pub(super) fn draw_speeds(&self, cr: &Context, module: Module, widget: &StatsWidget, (x, width): (f64, f64), ink: Rgb, config: &Config) {
        let progress = self.progress(config.animations);
        let center = f64::from(MENU_BAR_HEIGHT) / 2.0;
        let small = font("Medium", 8.0);
        let bits = config.stats_network_bits && module == Module::Network;
        let rate = |bytes: f64| if bits { bits_text(bytes) } else { speed_text(bytes) };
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
    }

    /// A sensors widget: the readings chosen, in columns of two or in a row, each colored by
    /// how near its limit it is where the widget is colored so.
    pub(super) fn draw_sensors(&self, cr: &Context, widget: &StatsWidget, x: f64, ink: Rgb, config: &Config) {
        let center = f64::from(MENU_BAR_HEIGHT) / 2.0;
        let small = font("Medium", 8.0);
        let colored = |value: f64| if widget.color == StatsColor::Alert { level_color(value, ink) } else { ink };
        let reading_text = |reading: &Reading| reading.text(reading.value, config.stats_fahrenheit, false);
        let reading_color = |reading: &Reading| reading.fraction().map_or(ink, colored);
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
    }

    /// A chart widget, with the name stood on end before it where the widget is labelled.
    pub(super) fn draw_chart(&self, cr: &Context, module: Module, widget: &StatsWidget, (x, width): (f64, f64), ink: Rgb, config: &Config) {
        let progress = self.progress(config.animations);
        let slide = self.slide(module, progress);
        let center = f64::from(MENU_BAR_HEIGHT) / 2.0;
        let fraction = self.fraction(module, progress);
        let colored = |value: f64| if widget.color == StatsColor::Alert { level_color(value, ink) } else { ink };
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
        let dual = matches!(module, Module::Network | Module::Disk);
        match widget.kind {
            StatsWidgetKind::PieChart | StatsWidgetKind::Ring | StatsWidgetKind::Tachometer => {
                self.draw_gauge(cr, module, widget.kind, (left, center), (fraction, progress), (colored(fraction), ink));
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

    /// A round chart from `left`, around the bar's `center`: a pie of the module's parts, a
    /// ring filled to `fraction`, or a tachometer pointing at it, in `color` on `ink`.
    pub(super) fn draw_gauge(
        &self,
        cr: &Context,
        module: Module,
        kind: StatsWidgetKind,
        (left, center): (f64, f64),
        (fraction, progress): (f64, f64),
        (color, ink): (Rgb, Rgb),
    ) {
        use std::f64::consts::{FRAC_PI_2, PI, TAU};
        let arc = |cr: &Context, (cx, cy, radius): (f64, f64, f64), (from, to): (f64, f64), color: Rgb, alpha: f64| {
            cr.new_sub_path();
            cr.arc(cx, cy, radius, from, to);
            cr.set_source_rgba(color.0, color.1, color.2, alpha);
            cr.set_line_width(ARC_WIDTH);
            cr.set_line_cap(cairo::LineCap::Round);
            let _ = cr.stroke();
        };
        match kind {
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
                    let (color, alpha) = if index == 0 { (color, 1.0) } else { (ink, 0.55) };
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
                    arc(cr, circle, (-FRAC_PI_2, -FRAC_PI_2 + TAU * fraction), color, 1.0);
                }
            }
            StatsWidgetKind::Tachometer => {
                let radius = GAUGE.0 / 2.0 - ARC_WIDTH / 2.0;
                let (cx, cy) = (left + GAUGE.0 / 2.0, center + GAUGE.1 / 2.0 - ARC_WIDTH / 2.0);
                arc(cr, (cx, cy, radius), (PI, TAU), ink, 0.15);
                if fraction > 0.0 {
                    arc(cr, (cx, cy, radius), (PI, PI + PI * fraction), color, 1.0);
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
            _ => {}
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
        gpus.chain(temperatures).chain(fans).chain(voltages).chain(power).fold(String::new(), |mut names, (kind, name)| {
            use std::fmt::Write;
            let _ = writeln!(names, "{kind}\t{name}");
            names
        })
    }

    /// The sensors' block of the power drawn: in all, its parts one after another, and each
    /// part against the most it may draw.
    pub(super) fn power_block(&self, power: &Power, progress: f64) -> Block {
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
    pub(super) fn content(&self, module: Module, config: &Config, progress: f64, address: Option<String>) -> Option<Content> {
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
    pub(super) fn eased(&self, sample: &Sample, progress: f64, read: &dyn Fn(&Sample) -> Option<f64>) -> (f64, (f64, f64)) {
        let now = read(sample).unwrap_or(0.0);
        let before = self.previous.as_ref().and_then(read).unwrap_or(now);
        (lerp(before, now, progress), (before, now))
    }

    /// The module's level in the reading before and in this one.
    pub(super) fn level_between(&self, sample: &Sample, module: Module) -> (f64, f64) {
        let now = sample.fraction(module).unwrap_or(0.0);
        (self.previous.as_ref().and_then(|previous| previous.fraction(module)).unwrap_or(now), now)
    }

    /// The module's shares, a reading each, for its chart.
    pub(super) fn history_fractions(&self, module: Module) -> Vec<f64> {
        self.history(module).iter().map(|(value, _)| *value).collect::<Vec<_>>()
    }

    /// The two speeds' lines, and the peak their top stands for.
    pub(super) fn speed_chart(&self, module: Module, config: &Config, scale: StatsScale, reverse: bool) -> ((Vec<f64>, Option<Vec<f64>>), String) {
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
    pub(super) fn cpu_content(&self, sample: &Sample, config: &Config, progress: f64) -> Option<Content> {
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
    pub(super) fn gpu_content(&self, sample: &Sample, config: &Config, progress: f64) -> Option<Content> {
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
    pub(super) fn ram_content(&self, sample: &Sample, progress: f64) -> Option<Content> {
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
    pub(super) fn disk_content(&self, sample: &Sample, config: &Config, progress: f64) -> Option<Content> {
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
    pub(super) fn network_content(&self, sample: &Sample, config: &Config, address: Option<String>) -> Option<Content> {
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
    pub(super) fn sensors_content(&self, sample: &Sample, config: &Config, progress: f64) -> Option<Content> {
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
pub(super) fn of(figure: String, rest: String) -> (String, String, String) {
    (String::new(), figure, rest)
}

/// The busiest processes' rows under `heading`, each `amount` written by `shown` and its
/// share of `whole`; none when there are none.
pub(super) fn process_rows(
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
pub(super) fn drive_card(drive: &Drive, config: &Config) -> (u8, Card) {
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

pub(super) fn label_font() -> pango::FontDescription {
    font("Bold", 6.5)
}

/// A name stood on end beside a line or bars, a letter a line.
pub(super) fn standing_font() -> pango::FontDescription {
    font("Bold", 6.0)
}

/// Where the text in a well starts, its padding in from its left edge.
pub(super) fn text_left(well: Rectangle<i32, Logical>) -> f64 {
    f64::from(well.loc.x + PADDING)
}

/// Where the text in a well ends, its padding in from its right edge.
pub(super) fn text_right(well: Rectangle<i32, Logical>) -> f64 {
    f64::from(well.loc.x + well.size.w - PADDING)
}

/// A well's title: words at its left and at its right, small and faint.
pub(super) fn well_title(cr: &Context, colors: &Colors, well: Rectangle<i32, Logical>, left: &str, right: &str) {
    let small = font("", 9.0);
    let center = f64::from(well.loc.y + 18);
    show_text(cr, left, &small, text_left(well), center, colors.ink_3);
    show_right(cr, right, &small, (text_right(well), center), colors.ink_3);
}

/// The readings without a most, a name over its value, `columns` to a row from `left`, in
/// cells across `width`.
pub(super) fn draw_cells(cr: &Context, colors: &Colors, facts: &[(String, String)], columns: usize, (left, top): (f64, f64), width: f64) {
    let (small, label) = (font("", 9.0), font("", 10.0));
    let cell = width / columns as f64;
    for (index, (name, value)) in facts.iter().enumerate() {
        let at = left + cell * (index % columns) as f64;
        let top = top + f64::from(FACT_ROW) * (index / columns) as f64;
        show_line(cr, name, &small, (at, top + 11.0, cell - 8.0), colors.ink_3);
        show_line(cr, value, &label, (at, top + 27.0, cell - 8.0), colors.ink);
    }
}

/// A module's panel's first well: its title, its value, its line under the most it may be,
/// sliding as far as `slide` and holding `capacity` readings, and its rails.
pub(super) fn draw_hero(cr: &Context, colors: &Colors, module: Module, content: &Content, hero: Rectangle<i32, Logical>, (slide, capacity): (f64, usize)) {
    let inner = WIDTH - PADDING * 2;
    let (small, label, big) = (font("", 9.0), font("", 10.0), font("600", 20.0));
    draw_well(cr, colors, hero, f64::from(radius::WELL));
    well_title(cr, colors, hero, module.title(), &content.meta);
    let value_center = f64::from(hero.loc.y + TITLE_ROW + 14);
    let value_color = content.value_level.map_or(colors.ink, |level| level_mix(level, slide, colors.ink));
    show_text(cr, &content.value, &big, text_left(hero), value_center, value_color);
    if let Some(second) = &content.second {
        let at = text_left(hero) + f64::from(text_size(&content.value, &big).0) + 12.0;
        show_text(cr, second, &label, at, value_center + 3.0, colors.ink_3);
    }
    // The line's top is the most it may be, said over it, as the rails under it are measured.
    let chart = rect(hero.loc.x + PADDING, hero.loc.y + TITLE_ROW + 32 + LIMIT_ROW, inner - PADDING * 2, HERO_CHART);
    let (x, cy, w, h) = to_f64(chart);
    show_text(cr, &content.limit, &small, x, cy - 8.0, colors.ink_3);
    cr.set_source_rgba(colors.ink.0, colors.ink.1, colors.ink.2, 0.2);
    cr.set_line_width(1.0);
    cr.set_dash(&[2.0, 3.0], 0.0);
    cr.move_to(x, cy + 0.5);
    cr.line_to(x + w, cy + 0.5);
    let _ = cr.stroke();
    cr.set_dash(&[], 0.0);
    let area = (x, cy + 2.0, w, h - 2.0);
    if let Some(second) = &content.chart.1 {
        draw_line(cr, area, second, capacity, slide, colors.ink_3, 1.5, false);
    }
    draw_line(cr, area, &content.chart.0, capacity, slide, colors.ink, 1.5, true);
    let mut rail_y = cy + h + f64::from(GAP);
    for rail in &content.rails {
        draw_rail(cr, colors, rail, (x, rail_y, w), slide);
        rail_y += f64::from(rail.height());
    }
}

/// A block's well: its title, its rails as far as `slide`, and its readings in cells across
/// `cell_width`.
pub(super) fn draw_block(cr: &Context, colors: &Colors, block: &Block, well: Rectangle<i32, Logical>, (slide, cell_width): (f64, f64)) {
    let label = font("", 10.0);
    draw_well(cr, colors, well, f64::from(radius::WELL));
    if let Some((left, right)) = &block.title {
        well_title(cr, colors, well, left, right);
    }
    let mut block_y = f64::from(well.loc.y + if block.title.is_some() { TITLE_ROW } else { 6 });
    for rail in &block.rails {
        draw_rail(cr, colors, rail, (text_left(well), block_y, cell_width), slide);
        block_y += f64::from(rail.height());
    }
    draw_cells(cr, colors, &block.facts, block.columns(cell_width, &label), (text_left(well), block_y), cell_width);
}

/// A drive's card: its icon and name, its state and health at the right, colored when it
/// needs attention, its mounts' rails as far as `slide`, and its readings.
pub(super) fn draw_card(cr: &Context, colors: &Colors, card: &Card, well: Rectangle<i32, Logical>, (slide, cell_width): (f64, f64)) {
    let small = font("", 9.0);
    draw_well(cr, colors, well, f64::from(radius::WELL));
    let center = f64::from(well.loc.y + 18);
    let (words, figure) = &card.state;
    let figure_color = if card.level >= WARN { level_color(card.level, colors.ink) } else { colors.ink_3 };
    let mut right = text_right(well);
    show_right(cr, figure, &small, (right, center), figure_color);
    right -= f64::from(text_size(figure, &small).0);
    show_right(cr, words, &small, (right, center), colors.ink_3);
    right -= f64::from(text_size(words, &small).0);
    let icon_size = f64::from(DRIVE_ICON);
    if let Some(icon) = text::named_icon(card.icon, "", DRIVE_ICON, colors.ink_3) {
        cr.save().ok();
        cr.translate(text_left(well), center - icon_size / 2.0);
        crate::stacks::paint_fitted(cr, &icon, icon_size, 1.0);
        cr.restore().ok();
    }
    let name_left = text_left(well) + icon_size + 6.0;
    show_line(cr, &card.name, &small, (name_left, center, right - name_left - 8.0), colors.ink_3);
    let mut rail_y = f64::from(well.loc.y + TITLE_ROW);
    for rail in &card.rails {
        draw_rail(cr, colors, rail, (text_left(well), rail_y, cell_width), slide);
        rail_y += f64::from(rail.height());
    }
    draw_cells(cr, colors, &card.facts, 3, (text_left(well), rail_y), cell_width);
}

/// The busiest processes' well under `heading`: each one's icon, name and amount, its share
/// drawn as the row's length, as the task manager draws it.
pub(super) fn draw_process_rows(cr: &Context, colors: &Colors, well: Rectangle<i32, Logical>, heading: &str, rows: &[ProcessRow]) {
    let inner = WIDTH - PADDING * 2;
    let label = font("", 10.0);
    draw_well(cr, colors, well, f64::from(radius::WELL));
    well_title(cr, colors, well, "程序", heading);
    for (index, row) in rows.iter().enumerate() {
        let ProcessRow { name, amount: value, share, icon } = row;
        let row = rect(well.loc.x + INSET, well.loc.y + TITLE_ROW + DETAIL_ROW * index as i32 + 1, inner - INSET * 2, DETAIL_ROW - 2);
        let (x, top, w, h) = to_f64(row);
        let length = w * share;
        if length >= 1.0 {
            text::rounded_rectangle(cr, x, top, length, h, f64::from(radius::INNER).min(length / 2.0));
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
            crate::stacks::paint_fitted(cr, &icon, icon_size, 1.0);
            cr.restore().ok();
        }
        let name_left = text_left(well) + icon_size + 8.0;
        let value_width = f64::from(text_size(value, &label).0);
        show_line(cr, name, &label, (name_left, center, text_right(well) - name_left - value_width - 8.0), colors.ink);
        show_right(cr, value, &label, (text_right(well), center), colors.ink_3);
    }
}

impl Panel {
    /// Under `anchor`, kept on the output.
    pub(super) fn under(anchor: Rectangle<i32, Logical>, output_width: i32) -> i32 {
        (anchor.loc.x + anchor.size.w / 2 - WIDTH / 2).min(output_width - WIDTH - 6).max(6)
    }

    pub(super) fn new(view: View, x: i32) -> Self {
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
    pub(super) fn draw(&mut self, module: Module, content: &Content, shown: &Shown, (slide, capacity): (f64, usize)) {
        let colors = colors(shown.dark);
        let inner = WIDTH - PADDING * 2;
        let label = font("", 10.0);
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
        self.place_fan_rows(content, fans);
        let processes = content.processes.as_ref().map(|(_, rows)| {
            let well = rect(PADDING, y, inner, TITLE_ROW + DETAIL_ROW * rows.len() as i32 + INSET);
            y += well.size.h + GAP;
            well
        });
        // Kept to the screen under the bar by scrolling from the disks, else the processes,
        // else all under the line, down to the footer.
        let below_hero = hero.loc.y + hero.size.h + GAP;
        let top = cards.first().map(|(_, well)| well.loc.y).or_else(|| processes.map(|well| well.loc.y)).unwrap_or(below_hero);
        let bottom = (y - GAP).max(top);
        let cut = (self.footer_at(y) - shown.room).clamp(0, (bottom - top - LIST_ROW * 2).max(0));
        self.scroll = self.scroll.clamp(0, cut);
        let scrolled = Scrolled { top, bottom, view: bottom - top - cut, scroll: self.scroll };
        let height = self.footer_at(y - cut);
        let Some((surface, cr)) = draw_panel(WIDTH, height, shown.dark, radius::PANEL) else {
            return;
        };
        draw_hero(&cr, &colors, module, content, hero, (slide, capacity));
        for (block, well) in &blocks {
            paint_well(&cr, scrolled, well.loc.y, || draw_block(&cr, &colors, block, *well, (slide, cell_width)));
        }
        for (card, well) in &cards {
            paint_well(&cr, scrolled, well.loc.y, || draw_card(&cr, &colors, card, *well, (slide, cell_width)));
        }
        if let (Some(well), Some((values, said))) = (cores, &content.cores) {
            paint_well(&cr, scrolled, well.loc.y, || {
                draw_well(&cr, &colors, well, f64::from(radius::WELL));
                well_title(&cr, &colors, well, "核心", said);
                let area = rect(well.loc.x + PADDING, well.loc.y + TITLE_ROW, inner - PADDING * 2, CORES_HEIGHT);
                draw_columns(&cr, to_f64(area), values, 2.0, colors.ink, true);
            });
        }
        if let Some(well) = fans {
            paint_well(&cr, scrolled, well.loc.y, || self.draw_fan_rows(&cr, &colors, content, well, shown));
        }
        if let (Some(well), Some((heading, rows))) = (processes, &content.processes) {
            paint_well(&cr, scrolled, well.loc.y, || draw_process_rows(&cr, &colors, well, heading, rows));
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

    /// Puts the fans' rows among the parts, in the fans' `well` where there is one: each fan's
    /// row, and under it its slider as far as it has opened.
    pub(super) fn place_fan_rows(&mut self, content: &Content, fans: Option<Rectangle<i32, Logical>>) {
        let inner = WIDTH - PADDING * 2;
        let slider_height = |reveal: f64| (f64::from(LIST_ROW) * reveal).round() as i32;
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
    }

    /// The fans' well: each fan's row, which sets it by hand or lets it be, and under one set by
    /// hand its slider, grown open from under its row.
    pub(super) fn draw_fan_rows(&self, cr: &Context, colors: &Colors, content: &Content, well: Rectangle<i32, Logical>, shown: &Shown) {
        let label = font("", 10.0);
        draw_well(cr, colors, well, f64::from(radius::WELL));
        well_title(cr, colors, well, "風扇", "");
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
                show_right(cr, &value, &label, (right, center), colors.ink_3);
                let track = right - value_width - 12.0 - f64::from(FAN_KNOB) - left - f64::from(FAN_KNOB);
                draw_slider(cr, colors, shown.dark, (left + f64::from(FAN_KNOB), center, track), *duty);
                let _ = cr.pop_group_to_source();
                let _ = cr.paint_with_alpha(*reveal);
                cr.restore().ok();
                continue;
            }
            let color = draw_list_row(cr, colors, *area, manual.is_some() && shown.hovered == Some(*part));
            show_text(cr, name, &label, left, center, color);
            let shown_speed = match manual {
                Some(true) => format!("{speed} · 手動"),
                Some(false) => format!("{speed} · 自動"),
                None => speed.clone(),
            };
            show_right(cr, &shown_speed, &label, (right, center), color);
        }
    }

    /// The footer's two actions side by side at `y`, put among the parts, and the panel's
    /// height with them.
    pub(super) fn footer_at(&mut self, y: i32) -> i32 {
        let half = (WIDTH - PADDING * 2) / 2;
        let action = |index: i32| rect(PADDING + half * index, y, half, LIST_ROW);
        self.parts.retain(|(part, _)| matches!(part, Part::Row(_) | Part::FanMode(_) | Part::FanSpeed(_)));
        self.parts.extend([(Part::Tasks, action(0)), (Part::Settings, action(1))]);
        y + LIST_ROW + PADDING
    }

    pub(super) fn draw_footer(&self, cr: &Context, shown: &Shown) {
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
    pub(super) fn draw_summary(&mut self, stats: &Stats, modules: &[Module], shown: &Shown, (progress, config): (f64, &Config)) {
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
        let Some((surface, cr)) = draw_panel(WIDTH, height, shown.dark, radius::PANEL) else {
            return;
        };
        draw_well(&cr, &colors, well, f64::from(radius::WELL));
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

