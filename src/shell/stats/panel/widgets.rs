//! The modules as the menu bar shows them: how wide each widget is and how it is drawn, as
//! a figure, speeds, sensors, a chart or a gauge.

use super::*;

impl Stats {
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

    /// The two speeds, the network's under its threshold as none, and in the order asked.
    pub(in super::super) fn speeds_shown(&self, module: Module, widget: &StatsWidget, config: &Config, progress: f64) -> (f64, f64) {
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

    pub(in super::super) fn widget_width(&self, module: Module, widget: &StatsWidget, config: &Config) -> i32 {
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

    pub(in super::super) fn draw_widget(&self, cr: &Context, module: Module, widget: &StatsWidget, (x, width): (f64, f64), ink: Rgb, config: &Config) {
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
    pub(in super::super) fn draw_speeds(&self, cr: &Context, module: Module, widget: &StatsWidget, (x, width): (f64, f64), ink: Rgb, config: &Config) {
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
    pub(in super::super) fn draw_sensors(&self, cr: &Context, widget: &StatsWidget, x: f64, ink: Rgb, config: &Config) {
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
    pub(in super::super) fn draw_chart(&self, cr: &Context, module: Module, widget: &StatsWidget, (x, width): (f64, f64), ink: Rgb, config: &Config) {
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
    pub(in super::super) fn draw_gauge(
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
}
